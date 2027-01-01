//! The offline cache of an account: the rooms saved by one run show at the
//! next start before the server answers, the first load replaces them, and
//! every sign-out and the removal of the server delete them. Runs over the
//! same directories and host store use two `Rustket` objects, the first
//! dropped before the second starts.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustket_core::cache::{CacheDb, CachedState, FILE_NAME, TimelineKey};
use rustket_ffi::{
    Account, AccountPhase, AccountSnapshot, HostDirs, PresenceStatus, RoomListSnapshot, Rustket,
    SignedOutReason, SyncStatus,
};
use serde_json::{Value, json};
use support::account::*;
use support::block_on_foreign;
use support::mock_rc::{Gate, MockRc, Reply, UID, WAIT, fixture};
use support::rooms::{RoomRec, open, send, shown, sub};
use support::saved::*;

/// The room the second run's load no longer has.
const DROPPED: &str = "6aef4adcf7fd70825211750c";

/// Waits (at most [`WAIT`]) until the saved state of `sid` satisfies `cond`.
/// The database is opened anew for each look and closed at once, so that
/// nothing here holds the file across a facade call (Windows would refuse
/// its deletion).
fn wait_saved(dirs: &HostDirs, sid: &str, cond: impl Fn(&CachedState) -> bool) {
    wait_saved_db(dirs, sid, UID, |db| db.load_state().is_ok_and(|s| cond(&s)));
}

/// Waits (at most [`WAIT`]) until the saved data of `sid`, a complete cache
/// of user `uid` ([`complete_cache`], checked first on a read-only
/// connection that is closed before the open), opened with the core's
/// `CacheDb::open` satisfies `cond`. That open then creates, migrates and
/// writes nothing, so it never races the facade's own open; `cond` reads
/// only (`&CacheDb`). Opened anew for each look, as [`wait_saved`].
fn wait_saved_db(dirs: &HostDirs, sid: &str, uid: &str, cond: impl Fn(&CacheDb) -> bool) {
    wait_look(dirs, sid, |dir| {
        drop(complete_cache(dir, uid)?);
        let (db, _) = CacheDb::open(dir, uid).map_err(|e| format!("open failed: {e}"))?;
        if cond(&db) {
            Ok(())
        } else {
            Err("opened, condition not met".to_owned())
        }
    });
}

/// Waits (at most [`WAIT`]) until `file` is gone; on a timeout says which
/// files `dir` still holds and the log lines about the offline data of
/// `sid` (the sink of `logs` installed before they were logged).
fn wait_gone(logs: &Logs, sid: &str, dir: &Path, file: &Path, what: &str) {
    let deadline = Instant::now() + WAIT;
    while file.exists() {
        if Instant::now() >= deadline {
            let files: Vec<String> = std::fs::read_dir(dir)
                .map(|rd| {
                    rd.flatten()
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default();
            let server = format!("server={sid}");
            let lines: Vec<String> = logs
                .flushed_since_start()
                .into_iter()
                .filter(|l| {
                    l.contains("offline") && (l.contains(&server) || !l.contains("server="))
                })
                .collect();
            panic!(
                "timed out waiting for {what}; files left: {files:?}; offline data log lines: {lines:#?}"
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The saved state holds every subscription of the fixture.
fn rooms_saved(s: &CachedState) -> bool {
    s.me.is_some() && s.subscriptions.len() == 6
}

/// The rooms of a list.
fn rids(list: &RoomListSnapshot) -> Vec<String> {
    let mut rids: Vec<String> = list
        .sections
        .iter()
        .flat_map(|s| s.rooms.iter().map(|r| r.rid.clone()))
        .collect();
    rids.sort();
    rids
}

/// Signs in on new directories with secrets in `store`, waits until the
/// rooms are saved and drops the `Rustket`. Returns the directories, the
/// server id and the rooms the list showed.
fn first_run(mock: &MockRc, name: &str, store: &Arc<HostStore>) -> (HostDirs, String, Vec<String>) {
    let (rk, account, dirs) = account_with_store(mock, name, store);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let sid = account.server_id();
    wait_until("the stored token", || {
        store.entries().contains_key(&token_entry(&sid))
    });
    wait_saved(&dirs, &sid, rooms_saved);
    let shown = rids(&account.room_list());
    assert!(
        account.state().saved_data.is_none(),
        "live data shown as saved"
    );
    drop((rk, account));
    (dirs, sid, shown)
}

/// The second `Rustket` on `dirs`, with an observer on its only account.
fn second_run(
    dirs: &HostDirs,
    store: &Arc<HostStore>,
) -> (Arc<Rustket>, Arc<Account>, Arc<Recorder>) {
    let rk = start_with_store(dirs, store);
    let sid = rk.accounts()[0].server_id.clone();
    let account = rk.account(sid).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    (rk, account, rec)
}

fn showing_saved(s: &AccountSnapshot) -> bool {
    s.phase == AccountPhase::SignedIn && s.saved_data.is_some()
}

#[test]
fn saved_rooms_show_before_the_server_answers() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (dirs, _sid, shown) = first_run(&mock, "offline-show", &store);
    // The server is unreachable: nothing it sends can be what shows.
    mock.refuse(true);
    let (_rk, account, rec) = second_run(&dirs, &store);
    let state = rec.wait_state("saved data", showing_saved);
    let saved = state.saved_data.unwrap();
    assert!(saved.at_ms.is_some_and(|t| t > 0), "{saved:?}");
    let me = state.me.expect("the saved user");
    assert_eq!(me.user_id, UID);
    assert_eq!(me.status, PresenceStatus::Offline);
    let list = rec.wait_list("the saved rooms", |l| !l.sections.is_empty());
    assert!(!list.loaded && !list.caught_up);
    assert_eq!(rids(&list), shown);
    // The times are saved with the room.
    let rows = || list.sections.iter().flat_map(|s| &s.rooms);
    assert!(rows().any(|r| r.read && r.last_seen_ms.is_some() && r.last_message_ms.is_some()));
    assert!(account.state().saved_data.is_some());
}

#[test]
fn the_first_load_replaces_saved_rooms() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (dirs, _sid, shown) = first_run(&mock, "offline-replace", &store);
    assert!(shown.iter().any(|r| r == DROPPED));
    // The second run's load waits for the test, and lacks one room.
    let gate = Gate::new();
    let mut subs: Value = serde_json::from_str(&fixture("subscriptions_get.json")).unwrap();
    subs["update"]
        .as_array_mut()
        .unwrap()
        .retain(|s| s["rid"] != DROPPED);
    mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(200, subs).held(&gate),
    );
    let (_rk, _account, rec) = second_run(&dirs, &store);
    rec.wait_state("saved data", showing_saved);
    let saved = rec.wait_list("the saved rooms", |l| !l.sections.is_empty());
    assert!(!saved.loaded);
    assert_eq!(rids(&saved), shown);

    mock.wait_request(|r| r.is("GET", "/api/v1/subscriptions.get"));
    gate.open();
    let loaded = rec.wait_list("the loaded rooms", |l| l.loaded);
    let expected: Vec<String> = shown.iter().filter(|r| *r != DROPPED).cloned().collect();
    assert_eq!(rids(&loaded), expected);
    rec.wait_state("the saved data replaced", |s| {
        s.phase == AccountPhase::SignedIn && s.saved_data.is_none() && s.me.is_some()
    });
    // No list between the saved one and the loaded one was empty.
    let seen = rec.seen.lock().unwrap();
    let first = seen.lists.iter().position(|l| !rids(l).is_empty()).unwrap();
    assert!(
        seen.lists[first..].iter().all(|l| !rids(l).is_empty()),
        "an empty list between the saved and the loaded rooms"
    );
    // Once loaded, the state no longer says saved.
    let last = seen.states.last().unwrap();
    assert!(last.saved_data.is_none(), "{last:?}");
}

/// When the saved user becomes known.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Known {
    BeforeTheSession,
    WhileTheLoadRuns,
    WhileItsRetryWaits,
    /// As before, and the server told of a room first.
    AfterARoomEvent,
}

/// `/me` refused for asking too often holds nothing back, whenever the saved
/// data is read: the rooms load, a message leaves, and who had chosen "busy"
/// is busy, not offline. The record comes once the server allows it.
#[test]
fn a_rate_limited_user_holds_nothing_back() {
    const SEND: &str = "/api/v1/chat.sendMessage";
    const ROOMS: &str = "/api/v1/rooms.get";
    use Known::{AfterARoomEvent, BeforeTheSession, WhileItsRetryWaits, WhileTheLoadRuns};
    for known in [
        BeforeTheSession,
        WhileTheLoadRuns,
        WhileItsRetryWaits,
        AfterARoomEvent,
    ] {
        let mock = MockRc::start();
        let mut me: Value = serde_json::from_str(&fixture("me.json")).unwrap();
        me["status"] = json!("busy");
        me["statusDefault"] = json!("busy");
        mock.route("GET", "/api/v1/me", Reply::json(200, me));
        let store = Arc::new(HostStore::default());
        let (dirs, sid, shown) = first_run(&mock, "offline-limited", &store);
        let loads = || mock.requests_to("GET", ROOMS).len();
        let before = loads();
        mock.route("GET", "/api/v1/me", Reply::rate_limited(600_000));
        let gate = Gate::new();
        match known {
            BeforeTheSession => mock.hold_connected(&gate),
            WhileTheLoadRuns => {
                let rooms = Reply::fixture(200, "rooms_get.json");
                mock.route("GET", ROOMS, rooms.held(&gate));
            }
            WhileItsRetryWaits | AfterARoomEvent => {}
        }

        let rk = Rustket::with_host_secrets(dirs.clone(), store.clone()).unwrap();
        if known != BeforeTheSession {
            rk.hold_saved_data_for_tests(&sid);
        }
        let r = rk.clone();
        block_on_foreign(async move { r.start().await }).unwrap();
        let account = rk.account(sid.clone()).unwrap();
        let rec = Recorder::new();
        account.set_observer(Some(rec.clone()));
        match known {
            BeforeTheSession => {}
            WhileTheLoadRuns => wait_until("the load", || loads() > before),
            WhileItsRetryWaits | AfterARoomEvent => {
                let waits = |s: &AccountSnapshot| matches!(s.sync, SyncStatus::Retrying { .. });
                assert!(rec.wait_state("the waiting retry", waits).me.is_none());
                if known == AfterARoomEvent {
                    mock.stream(
                        "stream-notify-user",
                        &format!("{UID}/subscriptions-changed"),
                        json!(["updated", sub(DROPPED, "c", 0, None)]),
                    );
                    rec.wait_list("the room told of", |l| rids(l) == [DROPPED]);
                }
            }
        }
        rk.release_saved_data_for_tests(&sid);
        rec.wait_state("the saved user", |s| s.me.is_some());
        gate.open();

        wait_up_to_date(&account);
        let state = rec.wait_state("online", |s| online(s) && s.me.is_some());
        assert_eq!(state.me.unwrap().status, PresenceStatus::Busy, "{known:?}");
        let list = rec.wait_list("the loaded rooms", |l| l.loaded);
        assert_eq!(rids(&list), shown);
        let state = rec.wait_state("no saved data", |s| {
            online(s) && s.me.is_some() && s.saved_data.is_none()
        });
        let me = state.me.unwrap();
        assert_eq!(
            (me.user_id.as_str(), me.status),
            (UID, PresenceStatus::Busy)
        );
        let room = open(&account, DROPPED, &RoomRec::new()).unwrap();
        send(&room, "typed").unwrap();
        mock.wait_request(|r| r.is("POST", SEND));
        assert!(online(&account.state()));
        // The load that failed ran again once.
        let tries = if known == BeforeTheSession { 1 } else { 2 };
        assert_eq!(loads() - before, tries, "{known:?}");
    }
}

#[test]
fn logout_deletes_the_saved_data_before_it_returns() {
    let mock = MockRc::start();
    let (_rk, account, dirs) = account_on(&mock, "offline-logout");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let sid = account.server_id();
    wait_saved(&dirs, &sid, rooms_saved);
    let a = account.clone();
    assert_eq!(
        block_on_foreign(async move { a.logout(false).await }),
        Ok(())
    );
    // The reply waited for the deletion.
    assert!(!saved_dir(&dirs, &sid).exists());
    let state = account.state();
    assert!(state.saved_data.is_none(), "{state:?}");
}

#[test]
fn removing_a_server_deletes_its_saved_data() {
    let mock = MockRc::start();
    let (rk, account, dirs) = account_on(&mock, "offline-remove");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let sid = account.server_id();
    wait_saved(&dirs, &sid, rooms_saved);
    let (r, id) = (rk.clone(), sid.clone());
    assert_eq!(
        block_on_foreign(async move { r.remove_server(id).await }),
        Ok(())
    );
    assert!(!saved_dir(&dirs, &sid).exists());
}

#[test]
fn a_rejected_token_deletes_the_saved_data() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (dirs, sid, _shown) = first_run(&mock, "offline-rejected", &store);
    mock.accept_token(false);
    let (_rk, _account, rec) = second_run(&dirs, &store);
    rec.wait_state("signed out", signed_out(SignedOutReason::Rejected));
    let dir = saved_dir(&dirs, &sid);
    wait_until("the saved data deleted", || !dir.exists());
    // An open in flight at the sign-out does not bring it back.
    std::thread::sleep(Duration::from_millis(500));
    assert!(!dir.exists(), "the saved data came back");
    let state = rec.wait_state("signed out", signed_out(SignedOutReason::Rejected));
    assert!(state.saved_data.is_none());
}

#[test]
fn a_change_after_the_first_write_is_saved() {
    let mock = MockRc::start();
    let (_rk, account, dirs) = account_on(&mock, "offline-change");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let sid = account.server_id();
    wait_saved(&dirs, &sid, rooms_saved);
    let subs: Value = serde_json::from_str(&fixture("subscriptions_get.json")).unwrap();
    let mut sub = subs["update"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["rid"] == "GENERAL")
        .unwrap()
        .clone();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    sub["fname"] = json!("renamed while live");
    sub["_updatedAt"] = json!({ "$date": now });
    mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", sub]),
    );
    wait_saved(&dirs, &sid, |s| {
        s.subscriptions
            .iter()
            .any(|x| x.fname.as_deref() == Some("renamed while live"))
    });
}

/// The user another sign-in on the same server brings.
const OTHER_UID: &str = "u-other-user";

#[test]
fn another_user_never_sees_the_last_users_saved_data() {
    let logs = logs();
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (dirs, sid, _shown) = first_run(&mock, "offline-other", &store);
    let dir = saved_dir(&dirs, &sid);
    // A copy an earlier open moved aside holds the last user's data too.
    let aside = dir.join(format!("{FILE_NAME}.broken"));
    std::fs::write(&aside, b"the last user's rooms").unwrap();
    // Its token is gone: the next start shows the login and keeps the data.
    store.map.lock().unwrap().remove(&token_entry(&sid));
    let (_rk, account, rec) = second_run(&dirs, &store);
    rec.wait_state("the login", |s| {
        s.phase == AccountPhase::SignedOut { reason: None }
    });
    assert!(dir.join(FILE_NAME).exists() && aside.exists());

    mock.set_user(OTHER_UID);
    let a = account.clone();
    block_on_foreign(async move { a.reload_login_options().await }).unwrap();
    sign_in(&account, &rec);
    assert_eq!(account.state().me.unwrap().user_id, OTHER_UID);
    wait_gone(
        &logs,
        &sid,
        &dir,
        &aside,
        "the last user's saved data deleted",
    );
    wait_saved_db(&dirs, &sid, OTHER_UID, |db| {
        db.load_state().is_ok_and(|s| {
            s.me.as_ref().is_some_and(|m| m.id == OTHER_UID) && s.subscriptions.len() == 6
        })
    });
    let seen = rec.seen.lock().unwrap();
    let shown = seen.states.iter().find(|s| s.saved_data.is_some());
    assert!(
        shown.is_none(),
        "saved data shown to another user: {shown:?}"
    );
}

#[test]
fn saved_messages_never_reach_the_log() {
    use support::rooms::{
        MAIN, RoomRec, RoomsMock, T0, first_page, live_message, open, push_message, subscriptions,
    };

    const NAME: &str = "saved-room-name-3f9a";
    const BODY: &str = "saved-body-c41e";
    let logs = logs();
    let mock = MockRc::start();
    let rooms = RoomsMock::install(&mock);
    let subs: Vec<Value> = subscriptions()
        .into_iter()
        .map(|mut s| {
            if s["rid"] == MAIN {
                s["fname"] = json!(NAME);
                s["name"] = json!(NAME);
            }
            s
        })
        .collect();
    let subs = json!({"update": subs, "remove": [], "success": true});
    mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(200, subs.clone()),
    );
    let store = Arc::new(HostStore::default());
    let (rk, account, dirs) = account_with_store(&mock, "offline-logs", &store);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let sid = account.server_id();
    let obs = RoomRec::new();
    let room = open(&account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    push_message(&mock, live_message(MAIN, "m-saved", T0 + 500_000, BODY));
    obs.wait_timeline("the live message", |t| {
        t.rows.iter().any(|r| r.id == "m-saved")
    });
    let key = TimelineKey::room(MAIN);
    wait_saved_rows(&dirs, &sid, &key, "m-saved");
    drop((room, obs, rk, account));

    // The next start shows the saved data, then loads; then a sign-out.
    let gate = Gate::new();
    mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(200, subs).held(&gate),
    );
    let history = Gate::new();
    *rooms.history_gate.lock().unwrap() = Some(history.clone());
    let (_rk, account, rec) = second_run(&dirs, &store);
    rec.wait_state("saved data", showing_saved);
    // The room shows its saved rows, which are reported.
    let obs = RoomRec::new();
    let room = open(&account, MAIN, &obs).unwrap();
    let saved = obs.wait_timeline("the saved rows", |t| {
        t.saved_rows && t.rows.iter().any(|r| r.id == "m-saved")
    });
    room.set_visible(true);
    for r in &saved.rows {
        shown(&room, r.id.clone());
    }
    gate.open();
    history.open();
    rec.wait_list("the loaded rooms", |l| l.loaded);
    obs.wait_timeline("the first page", |t| first_page(t) && !t.saved_rows);
    let a = account.clone();
    assert_eq!(
        block_on_foreign(async move { a.logout(false).await }),
        Ok(())
    );
    let outputs = logs.flushed_since_start();
    assert!(!outputs.is_empty());
    // The reports of this account's saved rows went through their own line.
    let server = format!("server={sid}");
    assert!(
        outputs
            .iter()
            .any(|o| { o.contains("rooms row reported: saved rows shown") && o.contains(&server) })
    );
    for out in &outputs {
        for secret in [NAME, BODY, support::mock_rc::TOKEN] {
            assert!(!out.contains(secret), "{secret} in {out}");
        }
    }
}

/// A message that arrived live into an open room is on
/// disk when `suspend` returns, unless the flush ran out of its limit
/// (`suspend` logs that before it returns; then it is there a moment
/// later). The exact flush is the unit test `suspend_waits_for_the_saved_data`
/// (`src/account/lifecycle.rs`): the cache's thread writes at once by itself,
/// so a missing flush fails this one only part of the time.
#[test]
fn suspend_writes_what_is_shown() {
    use support::rooms::{
        MAIN, RoomRec, RoomsMock, T0, first_page, live_message, open, push_message,
    };

    let logs = logs();
    let mock = MockRc::start();
    let _rooms = RoomsMock::install(&mock);
    let (rk, account, dirs) = account_on(&mock, "offline-suspend");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let sid = account.server_id();
    // The cache is open (its schema written) before the test opens the file.
    wait_saved(&dirs, &sid, |s| s.me.is_some());
    let obs = RoomRec::new();
    let _room = open(&account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    push_message(&mock, live_message(MAIN, "m-shown", T0 + 500_000, "shown"));
    obs.wait_timeline("the live message", |t| {
        t.rows.iter().any(|r| r.id == "m-shown")
    });
    let r = rk.clone();
    assert_eq!(block_on_foreign(async move { r.suspend().await }), Ok(()));
    let key = TimelineKey::room(MAIN);
    let given_up = log_count(
        &logs,
        &sid,
        "the offline data may not be saved before the app is suspended",
    ) > 0;
    if given_up {
        wait_saved_rows(&dirs, &sid, &key, "m-shown");
    } else if let Err(seen) = saved_row(&saved_dir(&dirs, &sid), &key, "m-shown") {
        panic!("not on disk when suspend returned: {seen}");
    }
    let state = account.state();
    assert_eq!(state.phase, AccountPhase::Suspended, "{state:?}");
}

/// With the cache file locked by another connection (`BEGIN IMMEDIATE`, so
/// the cache's writes wait in their 5 s busy timeout), `suspend` still
/// returns within its bound and logs that the data may not be saved: the
/// flush is bounded. Meanwhile the account's actor answers other calls at
/// once: the flush does not run on the actor. Seen to catch: a flush
/// without its limit, a flush run by the actor.
#[test]
fn a_locked_cache_holds_up_neither_suspend_nor_the_account() {
    use support::rooms::{MAIN, RoomRec, RoomsMock, first_page, open, sub_event};

    let logs = logs();
    let mock = MockRc::start();
    let _rooms = RoomsMock::install(&mock);
    let (rk, account, dirs) = account_on(&mock, "offline-suspend-locked");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let sid = account.server_id();
    wait_saved(&dirs, &sid, |s| s.me.is_some());
    let obs = RoomRec::new();
    let room = open(&account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);

    let path = saved_dir(&dirs, &sid).join(FILE_NAME);
    let lock = rusqlite::Connection::open(&path).unwrap();
    lock.busy_timeout(Duration::from_secs(5)).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    // A change the cache now has to write, and cannot. A batch with a room
    // in it starts its transaction with a write, so the cache's thread waits
    // in the busy timeout (a transaction that reads first fails at once).
    let mut favourite = sub_event(MAIN);
    favourite["f"] = json!(true);
    mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", favourite]),
    );
    wait_until("the favourite", || {
        account
            .room_list()
            .sections
            .iter()
            .flat_map(|s| s.rooms.iter())
            .any(|r| r.rid == MAIN && r.favorite)
    });

    let started = Instant::now();
    let r = rk.clone();
    let suspend = std::thread::spawn(move || block_on_foreign(async move { r.suspend().await }));
    let mut slowest = Duration::ZERO;
    while !suspend.is_finished() {
        let asked = Instant::now();
        let r = room.clone();
        let _ = support::rooms::call("retry_send", async move {
            r.retry_send("none".into(), false).await
        });
        slowest = slowest.max(asked.elapsed());
        assert!(started.elapsed() < WAIT, "suspend did not return");
    }
    let took = started.elapsed();
    assert_eq!(suspend.join().unwrap(), Ok(()));
    // The documented bound of `suspend` (3 s) with slack, under the 5 s
    // that the cache's write waits for the lock.
    assert!(took < Duration::from_millis(4_000), "suspend took {took:?}");
    assert!(
        slowest < Duration::from_millis(600),
        "the account answered after {slowest:?} during the suspension"
    );
    assert!(
        log_count(
            &logs,
            &sid,
            "the offline data may not be saved before the app is suspended"
        ) > 0,
        "no line about the data that may not be saved"
    );
    // Released before anything can delete the account's directory.
    lock.execute_batch("ROLLBACK").unwrap();
    drop(lock);
    let state = account.state();
    assert_eq!(state.phase, AccountPhase::Suspended, "{state:?}");
}

// --- saved rows in rooms and threads ------------------------------------------

/// How long a read mark that must not come is waited for.
const NO_MARK: Duration = Duration::from_millis(500);

/// The ids of a timeline's rows.
fn row_ids(t: &rustket_ffi::TimelineSnapshot) -> Vec<String> {
    t.rows.iter().map(|r| r.id.clone()).collect()
}

/// The actor took every command sent through `room` before (its answer comes
/// after them and after their batch).
fn barrier(room: &Arc<rustket_ffi::room::Room>) {
    let r = room.clone();
    let b = support::rooms::call("retry_send", async move {
        r.retry_send("none".into(), false).await
    });
    assert!(matches!(
        b,
        Err(rustket_ffi::FfiError::InvalidArgument { .. })
    ));
}

/// After a barrier, `count()` stays at `n` for [`NO_MARK`].
fn no_mark(room: &Arc<rustket_ffi::room::Room>, n: usize, count: impl Fn() -> usize) {
    barrier(room);
    std::thread::sleep(NO_MARK);
    assert_eq!(count(), n, "an unexpected read mark");
}

/// The live session drops and its WebSocket stays refused while REST works
/// (the account is not the offline cache: it was live).
fn session_down(mock: &MockRc, rec: &Recorder) {
    let from = rec.seen.lock().unwrap().states.len();
    mock.refuse_websocket(true);
    mock.kill();
    rec.wait("the session down", |st| {
        st.states[from..]
            .iter()
            .find(|x| x.connection != rustket_ffi::Connection::Online)
            .cloned()
    });
}

/// The session that is down ([`session_down`]) comes back (the WebSocket
/// accepted again) and its resync is applied: the open rooms' catch-up (row
/// (a) of rule B) is over. The list tells, not the account's states: an
/// observer gets the newest one only and can miss a short `Loading`.
fn session_back(account: &Account, mock: &MockRc) {
    wait_until("the list behind the server", || {
        !account.room_list().caught_up
    });
    mock.refuse_websocket(false);
    account.reconnect();
    wait_until("the resync applied", || account.room_list().caught_up);
}

/// At a start without the server, a saved room opens
/// with its saved rows (`saved_rows`, no first page); the first page fails
/// and leaves them with the history error; "load older" answers an error
/// and leaves nothing loading; once the server is back the page replaces
/// them. Seen to catch: the seed not asked, `saved_rows` wrong after the
/// page.
#[test]
fn a_saved_room_opens_with_its_saved_rows() {
    use support::rooms::{MAIN, RoomRec, RoomsMock, first_page, mid, older, open};

    let mock = MockRc::start();
    let _rooms = RoomsMock::install(&mock);
    let store = Arc::new(HostStore::default());
    let (rk, account, dirs) = account_with_store(&mock, "offline-rows", &store);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let sid = account.server_id();
    let obs = RoomRec::new();
    let room = open(&account, MAIN, &obs).unwrap();
    let live = obs.wait_timeline("the first page", first_page);
    assert!(!live.saved_rows);
    let ids = row_ids(&live);
    let key = TimelineKey::room(MAIN);
    wait_saved_rows(&dirs, &sid, &key, &mid(MAIN, 119));
    drop((room, obs, rk, account));

    mock.refuse(true);
    let (_rk, account, rec) = second_run(&dirs, &store);
    rec.wait_state("saved data", showing_saved);
    let obs = RoomRec::new();
    let room = open(&account, MAIN, &obs).unwrap();
    let saved = obs.wait_timeline("the saved rows", |t| t.saved_rows);
    assert!(!saved.first_page_loaded);
    assert_eq!(row_ids(&saved), ids);
    // It may be encrypted by now: nothing typed is searched for yet.
    let unknown = Some(rustket_ffi::SearchBlock::Unknown);
    assert_eq!(saved.header.encryption.search, unknown);
    assert_eq!(
        support::search::search(&room, "x", 0).err(),
        Some(rustket_ffi::FfiError::Refused {
            refusal: rustket_ffi::Refusal::EncryptionUnknown
        })
    );
    let failed = obs.wait_timeline("the failed first page", |t| {
        t.history_error.is_some() && !t.loading_before
    });
    assert!(failed.saved_rows && !failed.first_page_loaded);
    assert_eq!(row_ids(&failed), ids);
    // "Load older" asks for the first page again: an error, nothing spins.
    assert!(older(&room).is_err());
    let after = room.snapshot();
    assert!(!after.loading_before, "load older left a page loading");
    assert!(after.saved_rows);
    assert_eq!(row_ids(&after), ids);

    mock.refuse(false);
    account.reconnect();
    let loaded = obs.wait_timeline("the first page", |t| t.first_page_loaded);
    assert!(!loaded.saved_rows, "saved rows after the first page");
    assert!(loaded.history_error.is_none());
    assert_eq!(row_ids(&loaded), ids);
    obs.wait_timeline("searched again", |t| t.header.encryption.search.is_none());
}

/// A live account under `rule_a` (`mark_read_on_open`) with `MAIN` saved
/// and closed again, its session down (REST works) and its next history
/// reply held: `MAIN` opened again shows its saved rows (made visible
/// straight after `open_room` when `visible`, before the saved rows came).
/// Returns the account's parts, the room, its observer and the gate of the
/// history.
struct DownRoom {
    mock: MockRc,
    _rk: Arc<Rustket>,
    account: Arc<Account>,
    rec: Arc<Recorder>,
    room: Arc<rustket_ffi::room::Room>,
    obs: Arc<support::rooms::RoomRec>,
    gate: Gate,
}

fn saved_room_while_down(name: &str, rule_a: bool, visible: bool) -> DownRoom {
    use support::rooms::{MAIN, RoomRec, RoomsMock, first_page, mid, open};

    let mock = MockRc::start();
    let rooms = RoomsMock::install(&mock);
    rooms.answer_syncs(&mock);
    let (rk, account, dirs) = account_on(&mock, name);
    rk.set_mark_read_on_open(rule_a);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    account.set_unexplained_grace_for_tests(Duration::ZERO);
    let sid = account.server_id();
    let obs = RoomRec::new();
    let room = open(&account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let key = TimelineKey::room(MAIN);
    wait_saved_rows(&dirs, &sid, &key, &mid(MAIN, 119));
    drop((room, obs));

    let gate = Gate::new();
    *rooms.history_gate.lock().unwrap() = Some(gate.clone());
    session_down(&mock, &rec);
    let obs = RoomRec::new();
    let room = open(&account, MAIN, &obs).unwrap();
    if visible {
        room.set_visible(true);
    }
    let saved = obs.wait_timeline("the saved rows", |t| t.saved_rows);
    assert!(!saved.first_page_loaded);
    assert!(!saved.rows.is_empty());
    let state = account.state();
    assert!(
        state.saved_data.is_none(),
        "the account was live: {state:?}"
    );
    DownRoom {
        mock,
        _rk: rk,
        account,
        rec,
        room,
        obs,
        gate,
    }
}

fn room_reads(mock: &MockRc) -> usize {
    mock.requests_to("POST", "/api/v1/subscriptions.read").len()
}

fn report_all(room: &Arc<rustket_ffi::room::Room>, t: &rustket_ffi::TimelineSnapshot) {
    for id in row_ids(t) {
        shown(room, id);
    }
}

/// Under rule B, a live account that lost its session
/// (so not the offline cache) shows saved rows. Reports of them mark
/// nothing, also once the first page replaced them, and also once the
/// session is back and its resync applied; then the rows reported again
/// mark the room. A report of the saved first unread row would be kept as
/// seen through the reconnect's new viewing: the window after the resync
/// pins the room's guard (`message_shown` with saved rows).
#[test]
fn saved_rows_are_never_read() {
    use rustket_ffi::RoomReading;

    let d = saved_room_while_down("offline-read-b", false, false);
    let saved = d.room.snapshot();
    assert!(saved.saved_rows);
    d.room.set_visible(true);
    report_all(&d.room, &saved);
    no_mark(&d.room, 0, || room_reads(&d.mock));

    d.gate.open();
    d.obs
        .wait_timeline("the first page", |t| t.first_page_loaded && !t.saved_rows);
    // What was reported of the saved rows does not count.
    no_mark(&d.room, 0, || room_reads(&d.mock));

    session_back(&d.account, &d.mock);
    let loaded = d.obs.wait_timeline("the room after the resync", |t| {
        t.first_page_loaded && !t.loading_before && t.reading != RoomReading::CatchingUp
    });
    assert!(!loaded.saved_rows);
    no_mark(&d.room, 0, || room_reads(&d.mock));
    report_all(&d.room, &loaded);
    wait_until("the read mark", || room_reads(&d.mock) == 1);
}

/// Under rule A, a visible room that shows saved rows is not marked
/// on show; the first page replacing them marks it. Seen to catch:
/// `readable` without the saved-rows guard.
#[test]
fn saved_rows_wait_for_the_page_under_rule_a() {
    let d = saved_room_while_down("offline-read-a", true, false);
    d.room.set_visible(true);
    no_mark(&d.room, 0, || room_reads(&d.mock));
    d.gate.open();
    d.obs
        .wait_timeline("the first page", |t| t.first_page_loaded && !t.saved_rows);
    wait_until("the read mark", || room_reads(&d.mock) == 1);
    let _ = (&d.account, &d.rec);
}

/// Under rule A, a room made visible straight after `open_room` (the
/// usual order, before its saved rows arrive) on a live account whose
/// session is down is not marked on show; once the session is back it is
/// marked by the usual rule A (connected: the resync's fresh timeline is
/// marked on show, and again when its page arrives, as the mock keeps the
/// room unread). Seen to catch: `readable` without the "first page not
/// loaded while not connected" guard.
#[test]
fn a_room_shown_before_its_saved_rows_waits_for_the_page_under_rule_a() {
    let d = saved_room_while_down("offline-read-a-early", true, true);
    no_mark(&d.room, 0, || room_reads(&d.mock));
    session_back(&d.account, &d.mock);
    d.gate.open();
    d.obs
        .wait_timeline("the first page", |t| t.first_page_loaded && !t.saved_rows);
    wait_until("the read mark", || room_reads(&d.mock) >= 1);
}

/// A listed unread thread opened again while the
/// session is down shows its saved replies; reports of them are ignored,
/// also once the first page replaced them; once the session is back, the
/// replies reported again mark the thread. The thread's evidence starts
/// again with each timeline and viewing, so the catch-up and the
/// reconnect's new viewing hide what the guard does here: the guard is
/// pinned by `thread_reports_of_saved_rows_change_nothing`.
#[test]
fn saved_thread_rows_are_never_read() {
    use support::rooms::{
        BOB, RoomRec, RoomsMock, T0, THREADS, ThreadRoutes, iso, message, open_thread,
        subscription, subscriptions_with,
    };

    let mock = MockRc::start();
    let rooms = RoomsMock::install(&mock);
    rooms.answer_syncs(&mock);
    let threads = ThreadRoutes::install(&mock, &rooms);
    // Parent p1 with two replies from bob; the thread is listed unread.
    let ts = T0 + 200_000;
    let mut p = message(THREADS, "p1", ts, (BOB, "bob"), "parent");
    p["tcount"] = json!(2);
    p["tlm"] = json!(iso(ts + 2_000));
    p["replies"] = json!([BOB]);
    let mut history = vec![(ts, p)];
    for i in 1..=2 {
        let mut r = message(
            THREADS,
            &format!("p1-r{i}"),
            ts + i * 1000,
            (BOB, "bob"),
            "reply",
        );
        r["tmid"] = json!("p1");
        history.push((ts + i * 1000, r));
    }
    rooms
        .history
        .lock()
        .unwrap()
        .entry(THREADS.to_owned())
        .or_default()
        .extend(history);
    let mut sub = subscription(THREADS);
    sub["tunread"] = json!(["p1"]);
    mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(
            200,
            json!({"update": subscriptions_with(sub), "remove": [], "success": true}),
        ),
    );
    let (_rk, account, dirs) = account_on(&mock, "offline-thread-read");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    account.set_unexplained_grace_for_tests(Duration::ZERO);
    let sid = account.server_id();
    // The cache is open: a thread loaded before is saved only at its next
    // change (a full write holds the rooms' timelines, not the threads').
    wait_saved(&dirs, &sid, |s| s.me.is_some());
    let loaded = |t: &rustket_ffi::TimelineSnapshot| t.first_page_loaded && !t.loading_before;
    let obs = RoomRec::new();
    let th = open_thread(&account, THREADS, "p1", &obs).unwrap();
    obs.wait_timeline("the thread's first page", loaded);
    let key = TimelineKey::thread(THREADS, "p1");
    wait_saved_rows(&dirs, &sid, &key, "p1-r2");
    drop((th, obs));

    let gate = Gate::new();
    *threads.page_gate.lock().unwrap() = Some(gate.clone());
    session_down(&mock, &rec);
    let marks = || mock.requests_to("POST", "/api/v1/chat.readThread").len();
    let obs = RoomRec::new();
    let th = open_thread(&account, THREADS, "p1", &obs).unwrap();
    let saved = obs.wait_timeline("the saved replies", |t| {
        t.saved_rows && t.rows.iter().any(|r| r.id == "p1-r2")
    });
    assert!(!saved.first_page_loaded);
    th.set_visible(true);
    report_all(&th, &saved);
    shown(&th, "p1");
    no_mark(&th, 0, marks);

    gate.open();
    obs.wait_timeline("the first page", |t| loaded(t) && !t.saved_rows);
    no_mark(&th, 0, marks);

    session_back(&account, &mock);
    let page = obs.wait_timeline("the thread after the resync", loaded);
    assert!(!page.saved_rows);
    report_all(&th, &page);
    shown(&th, "p1");
    wait_until("the thread mark", || marks() == 1);
}

/// An account signed in by an earlier run, on a server that answers the
/// syncs of its rooms.
fn signed_in_before(
    name: &str,
) -> (
    MockRc,
    Arc<support::rooms::RoomsMock>,
    HostDirs,
    Arc<HostStore>,
) {
    use support::rooms::{MAIN, RoomsMock};

    let mock = MockRc::start();
    let rooms = RoomsMock::install(&mock);
    rooms.answer_syncs(&mock);
    let store = Arc::new(HostStore::default());
    let (rk, account, dirs) = account_with_store(&mock, name, &store);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let sid = account.server_id();
    wait_until("the stored token", || {
        store.entries().contains_key(&token_entry(&sid))
    });
    wait_saved(&dirs, &sid, |s| {
        s.me.is_some() && s.subscriptions.iter().any(|s| s.rid == MAIN)
    });
    drop((rk, account));
    (mock, rooms, dirs, store)
}

fn wait_loaded(rec: &Recorder) {
    rec.wait_state("the full load", |s| {
        s.saved_data.is_none()
            && s.sync == rustket_ffi::SyncStatus::Idle
            && s.connection == rustket_ffi::Connection::Online
    });
}

/// Up to half a second for `done`: what must not happen has its time.
fn give_time(done: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_millis(500);
    while !done() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// When a room shown at the start gets the streams of its own.
#[derive(Debug, Clone, Copy, PartialEq)]
enum RoomStreams {
    AtOnce,
    AfterTheLoad,
    /// Refused for the rate limit as long as the test runs.
    Refused,
    Never,
}

/// What a person sees of a room opened before the session was there (a tapped
/// notification): its rows stay through the full load and the page asked
/// again after it, whenever the room's own streams come.
fn rows_shown_stay(streams: RoomStreams, load_late: bool) {
    use support::rooms::{MAIN, RoomRec, open, subscriptions};

    let case = format!("{streams:?}, load late {load_late}");
    let (mock, _rooms, dirs, store) = signed_in_before(&format!("stay-{streams:?}-{load_late}"));
    let history = || mock.requests_to("GET", "/api/v1/rooms.history").len();
    mock.refuse_websocket(true);
    let watch = Gate::new();
    let event = format!("{MAIN}/deleteMessage");
    match streams {
        RoomStreams::AtOnce => {}
        RoomStreams::Refused => mock.refuse_subs(|f| {
            let event = f["params"][0].as_str().unwrap_or_default();
            event.starts_with(&format!("{MAIN}/"))
        }),
        _ => mock.hold_ready(move |f| f["params"][0] == *event, &watch),
    }
    let load = Gate::new();
    if load_late {
        let subs = json!({"update": subscriptions(), "remove": [], "success": true});
        let reply = Reply::json(200, subs).held(&load);
        mock.route("GET", "/api/v1/subscriptions.get", reply);
    }
    let (_rk, account, rec) = second_run(&dirs, &store);
    rec.wait_state("saved data", showing_saved);
    let obs = RoomRec::new();
    let room = open(&account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", |t| t.first_page_loaded);
    mock.refuse_websocket(false);
    account.reconnect();
    if load_late {
        mock.wait_request(|r| r.is("GET", "/api/v1/subscriptions.get"));
        give_time(|| history() > 1);
        assert_eq!(history(), 1, "{case}: before the load");
        load.open();
    }
    wait_loaded(&rec);
    wait_until("the page after the load", || {
        let t = room.snapshot();
        history() == 2 && t.first_page_loaded && !t.saved_rows
    });
    watch.open();
    give_time(|| history() > 2);
    assert_eq!(history(), 2, "{case}");
    let seen = obs.seen.lock().unwrap();
    let rows: Vec<usize> = seen.timelines.iter().map(|t| t.rows.len()).collect();
    let first = rows.iter().position(|n| *n > 0).unwrap();
    assert!(rows[first..].iter().all(|n| *n == 50), "{case}: {rows:?}");
}

/// Seen red (50, 0, 50 rows) with a reload that drops the rows.
#[test]
fn rows_shown_at_the_start_stay() {
    use RoomStreams::{AfterTheLoad, AtOnce, Never, Refused};
    std::thread::scope(|s| {
        for streams in [AtOnce, AfterTheLoad, Refused, Never] {
            s.spawn(move || {
                for load_late in [false, true] {
                    rows_shown_stay(streams, load_late);
                }
            });
        }
    });
}

/// While the page of a reload is on its way the old rows show and nothing is
/// read from them; what is deleted, edited and written meanwhile is right
/// after the page, which the server read before. Seen red without
/// `changed_in_flight` (the edit) and without the guard of saved rows.
#[test]
fn changes_while_a_room_loads_again_stay_and_nothing_is_read() {
    use support::rooms::{BOB, MAIN, RoomRec, T0, message, mid, open, push_message, row};

    let (mock, rooms, dirs, store) = signed_in_before("reload-changes");
    let history = || mock.requests_to("GET", "/api/v1/rooms.history").len();
    mock.refuse_websocket(true);
    let (rk, account, rec) = second_run(&dirs, &store);
    rk.set_mark_read_on_open(true);
    rec.wait_state("saved data", showing_saved);
    let obs = RoomRec::new();
    let room = open(&account, MAIN, &obs).unwrap();
    room.set_visible(true);
    obs.wait_timeline("the first page", |t| t.first_page_loaded);
    let page = Gate::new();
    *rooms.history_gate.lock().unwrap() = Some(page.clone());
    mock.refuse_websocket(false);
    account.reconnect();
    wait_loaded(&rec);
    wait_until("the page asked again", || history() == 2);
    let kept = obs.wait_timeline("the kept rows", |t| t.saved_rows);
    assert_eq!(kept.rows.len(), 50);
    assert!(!kept.first_page_loaded);

    let (deleted, edited) = (mid(MAIN, 110), mid(MAIN, 111));
    mock.stream(
        "stream-notify-room",
        &format!("{MAIN}/deleteMessage"),
        json!([{"_id": deleted}]),
    );
    let mut edit = message(MAIN, &edited, T0 + 111_000, (BOB, "bob"), "edited now");
    let at = rocketchat::RcDate::now().to_iso();
    let ts = rooms.history.lock().unwrap()[MAIN][111].1["ts"].clone();
    edit["ts"] = ts;
    edit["_updatedAt"] = json!(at);
    edit["editedAt"] = json!(at);
    push_message(&mock, edit);
    let now = rocketchat::RcDate::now().timestamp_millis();
    push_message(&mock, message(MAIN, "m-new", now, (BOB, "bob"), "new"));
    let right = |t: &rustket_ffi::TimelineSnapshot| {
        let text = row(t, &edited)
            .map(|r| format!("{r:?}"))
            .unwrap_or_default();
        row(t, &deleted).is_none() && row(t, "m-new").is_some() && text.contains("edited now")
    };
    obs.wait_timeline("the changes", |t| t.saved_rows && right(t));
    give_time(|| room_reads(&mock) > 0);
    assert_eq!(room_reads(&mock), 0, "read from rows not trusted");
    page.open();
    wait_until("the page", || room.snapshot().first_page_loaded);
    let loaded = room.snapshot();
    assert!(
        !loaded.saved_rows && right(&loaded),
        "{:?}",
        row_ids(&loaded)
    );
    wait_until("the read mark", || room_reads(&mock) == 1);
}
