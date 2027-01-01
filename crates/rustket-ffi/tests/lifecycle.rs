//! The app's lifecycle on a phone: `Rustket.suspend` (every session closes,
//! nothing connects until `resume`), `Rustket.resume` (a new session that
//! catches up with a delta) and `Rustket.network_changed`, against the mock
//! server of `support/mock_rc.rs`. The 24 h rule and the debounce intervals
//! are unit tests in `src/account/lifecycle.rs`; a close that hangs behind
//! a blocked socket is `stuck_writer.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::channel;
use std::time::Duration;

use rustket_core::ServerId;
use rustket_ffi::{
    Account, AccountPhase, AccountSnapshot, Connection, FfiError, LoginOutcome, Rustket, SyncStatus,
};
use serde_json::json;
use support::account::*;
use support::mock_rc::{Gate, MockRc, Reply, TOKEN, UID, WAIT};
use support::rooms::*;
use support::{block_on_foreign, dirs};

fn suspend(rk: &Arc<Rustket>) -> Result<(), FfiError> {
    let rk = rk.clone();
    call("suspend", async move { rk.suspend().await })
}

fn logout(account: &Arc<Account>) -> Result<(), FfiError> {
    let a = account.clone();
    call("logout", async move { a.logout(false).await })
}

fn suspended(s: &AccountSnapshot) -> bool {
    s.phase == AccountPhase::Suspended
        && s.connection == Connection::Offline
        && s.sync == SyncStatus::Idle
}

/// The number of states `rec` has seen so far.
fn seen(rec: &Recorder) -> usize {
    rec.seen.lock().unwrap().states.len()
}

/// The number of states `rec` has seen, once the last of them is the
/// suspension. A state published before `suspend` returned may still reach
/// the observer after it: the callback thread takes a snapshot, then calls
/// the observer.
fn seen_suspended(rec: &Recorder) -> usize {
    rec.wait("the suspension seen", |s| {
        s.states
            .last()
            .filter(|x| suspended(x))
            .map(|_| s.states.len())
    })
}

/// Waits for a state after the first `from` that satisfies `pred`.
fn wait_after(
    rec: &Recorder,
    from: usize,
    what: &str,
    pred: impl Fn(&AccountSnapshot) -> bool,
) -> AccountSnapshot {
    rec.wait(what, |s| s.states[from..].iter().find(|x| pred(x)).cloned())
}

/// `subscriptions.get` requests: the full loads, and the deltas
/// (`updatedSince`).
fn loads(mock: &MockRc) -> (usize, usize) {
    let all = mock.requests_to("GET", "/api/v1/subscriptions.get");
    let deltas = all
        .iter()
        .filter(|r| r.query_param("updatedSince").is_some())
        .count();
    (all.len() - deltas, deltas)
}

/// A start refused while the app is suspended (`lifecycle::start_refused`).
const START_REFUSED: &str = "no session while the app is suspended";

/// A started `Rustket` on the mock, signed in, with an observer.
fn signed_in(mock: &MockRc, name: &str) -> (Arc<Rustket>, Arc<Account>, Arc<Recorder>) {
    let (rk, account, _dirs) = account_on(mock, name);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    (rk, account, rec)
}

/// The flush part is a smoke check: the config writer saves at once by
/// itself, so a missing flush fails it only part of the time. The unit test
/// `suspend_flushes_the_config` (`src/account/lifecycle.rs`) fails every time.
#[test]
fn suspend_is_idempotent_and_flushes_the_config() {
    let logs = logs();
    let mock = MockRc::start();
    let (rk, account, _dirs) = account_on(&mock, "life-idempotent");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let dirs = rk.dirs();
    let mut prefs = rk.room_list_prefs();
    prefs.unread_on_top = !prefs.unread_on_top;
    prefs.group_by_type = !prefs.group_by_type;
    rk.set_room_list_prefs(prefs);
    assert_eq!(suspend(&rk), Ok(()));
    let on_disk = || {
        let saved = rustket_core::AppConfig::load(Path::new(&dirs.config_dir)).unwrap();
        (saved.ui.unread_on_top, saved.ui.group_by_type)
            == (prefs.unread_on_top, prefs.group_by_type)
    };
    // On disk when `suspend` returns, unless the flush was given up after
    // its limit (`FLUSH_LIMIT`, a writer slower than that): `suspend` says
    // so before it returns, and the writer still saves. The line names no
    // server; another test's suspension may log it too, which only makes
    // this run wait.
    let flush_given_up = logs
        .flushed_since_start()
        .iter()
        .any(|l| l.contains("the config may not be saved before the app is suspended"));
    if flush_given_up {
        wait_until("the config on disk", on_disk);
    } else {
        assert!(on_disk(), "not on disk when suspend returned");
    }
    let state = account.state();
    assert!(suspended(&state), "{state:?}");
    let connections = mock.ddp_connections();
    // Again: nothing more happens.
    assert_eq!(suspend(&rk), Ok(()));
    assert_eq!(account.state(), state);
    assert_eq!(mock.ddp_connections(), connections);
}

#[test]
fn suspend_before_start_is_not_initialized() {
    let rk = Rustket::with_memory_secrets(dirs("life-not-started")).unwrap();
    assert!(matches!(suspend(&rk), Err(FfiError::NotInitialized { .. })));
    // Neither does anything before `start`.
    rk.resume();
    rk.network_changed(true);
    assert!(rk.accounts().is_empty());
}

#[test]
fn resume_runs_delta_not_initial_load() {
    let mock = MockRc::start();
    let (rk, account, rec) = signed_in(&mock, "life-delta");
    assert_eq!(loads(&mock), (1, 0));
    let connections = mock.ddp_connections();
    assert_eq!(suspend(&rk), Ok(()));
    let from = seen_suspended(&rec);
    rk.resume();
    let delta = mock.wait_request(|r| {
        r.is("GET", "/api/v1/subscriptions.get") && r.query_param("updatedSince").is_some()
    });
    assert_eq!(delta.header("x-auth-token"), Some(TOKEN));
    wait_after(&rec, from, "online again", online);
    wait_up_to_date(&account);
    assert_eq!(loads(&mock).0, 1, "a full load after the resume");
    assert_eq!(mock.ddp_connections(), connections + 1);
    assert!(online(&account.state()));
}

/// `/me` is asked twice for a start (beside the connect, and with the full
/// load) and for a reconnect (by the delta and by the session), each of the
/// other lists once.
#[test]
fn what_a_start_and_a_reconnect_ask() {
    let mock = MockRc::start();
    let (rk, _account, _rec) = signed_in(&mock, "life-asks");
    let asked = |path: &str| mock.requests_to("GET", path).len();
    let counts = || {
        (
            asked("/api/v1/me"),
            asked("/api/v1/subscriptions.get"),
            asked("/api/v1/users.presence"),
        )
    };
    assert_eq!(counts(), (2, 1, 1), "the start");
    rk.network_changed(true);
    wait_until("the reconnect", || {
        let (me, subs, presence) = counts();
        me >= 4 && subs >= 2 && presence >= 2
    });
    // Whatever else would ask does so right after the reconnect.
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(counts(), (4, 2, 2), "the reconnect");
}

#[test]
fn resume_waits_for_the_old_session_to_close() {
    // A close that finishes: the old socket ends and one new one opens. The
    // order of the two is not asserted here: the mock records each socket's
    // times in its own task, which under load may see the old one end late.
    // The unit test `resume_waits_for_the_close_before_starting` and
    // `stuck_writer.rs` (a close that hangs) check the order on the client's
    // side.
    let mock = MockRc::start();
    let (rk, account, rec) = signed_in(&mock, "life-wait-close");
    // The socket answers nothing more, not even the close; the client's
    // close still ends at once (it does not wait for the answer).
    mock.mute();
    let r = rk.clone();
    let suspending = std::thread::spawn(move || suspend(&r));
    rec.wait_state("suspended", suspended);
    let from = seen(&rec);
    rk.resume();
    wait_after(&rec, from, "online again", online);
    mock.wait_ddp_end(0);
    let spans = mock.ddp_spans();
    assert_eq!(spans.len(), 2, "{spans:?}");
    assert_eq!(join_within(suspending), Ok(()));
    assert!(online(&account.state()));
}

#[test]
fn resume_without_suspend_reconnects_live_sessions() {
    let mock = MockRc::start();
    let (rk, account, rec) = signed_in(&mock, "life-foreground");
    let connections = mock.ddp_connections();
    let from = seen(&rec);
    rk.resume();
    wait_until("a new connection", || mock.ddp_connections() > connections);
    wait_after(&rec, from, "online again", online);
    // The same session resumed: no new full load.
    assert_eq!(loads(&mock).0, 1);
    assert_eq!(account.state().phase, AccountPhase::SignedIn);
}

#[test]
fn resume_rewatches_open_rooms() {
    let s = setup("life-rewatch");
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let watched = |i: usize, f: &serde_json::Value| {
        i == 0 && f["msg"] == "sub" && f["params"][0] == format!("{MAIN}/deleteMessage")
    };
    s.mock.wait_ddp(watched);
    assert_eq!(suspend(&s.rk), Ok(()));
    s.rk.resume();
    // The room streams again, on the new connection.
    s.mock.wait_ddp(|i, f| {
        i > 0 && f["msg"] == "sub" && f["params"][0] == format!("{MAIN}/deleteMessage")
    });
    // Live messages reach the room again.
    push_message(&s.mock, live_message(MAIN, "m-back", T0 + 900_000, "back"));
    obs.wait_timeline("the live message", |t| row(t, "m-back").is_some());
    assert!(obs.closed().is_empty());
    drop(room);
}

#[test]
fn visible_room_is_marked_read_after_resume() {
    let s = setup("life-read");
    let reads = || {
        s.mock
            .requests_to("POST", "/api/v1/subscriptions.read")
            .into_iter()
            .filter(|r| r.json()["rid"] == QUIET)
            .count()
    };
    let obs = RoomRec::new();
    let room = open(&s.account, QUIET, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    room.set_visible(true);
    assert_eq!(suspend(&s.rk), Ok(()));
    // Meanwhile bob wrote in the room on screen.
    let now = rocketchat::RcDate::now().timestamp_millis();
    let message = message(QUIET, "m-away", now, (BOB, "bob"), "while away");
    let mut sub = subscription(QUIET);
    sub["unread"] = json!(1);
    sub["alert"] = json!(true);
    sub["_updatedAt"] = json!(iso(now));
    s.mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(
            200,
            json!({"update": subscriptions_with(sub), "remove": [], "success": true}),
        ),
    );
    s.mock.route(
        "GET",
        "/api/v1/chat.syncMessages",
        Reply::json(
            200,
            json!({"result": {"updated": [message], "deleted": []}, "success": true}),
        ),
    );
    assert_eq!(reads(), 0);
    s.rk.resume();
    obs.wait_timeline("the message from the background", |t| {
        row(t, "m-away").is_some()
    });
    wait_until("the room marked read", || reads() == 1);
}

/// The path of the one request for every public setting.
const SETTINGS: &str = "/api/v1/method.call/public-settings:get";

fn sync_asked(mock: &MockRc) -> usize {
    mock.requests_to("GET", "/api/v1/chat.syncMessages").len()
}

/// `chat.syncMessages` answers "m-away", written while the app was away.
fn away_message(mock: &MockRc) {
    let m = message(MAIN, "m-away", T0 + 900_000, (BOB, "bob"), "while away");
    let result = json!({"updated": [m], "deleted": []});
    mock.route(
        "GET",
        "/api/v1/chat.syncMessages",
        Reply::json(200, json!({"result": result, "success": true})),
    );
}

/// The settings hang after a resume: the open room's missed messages are
/// asked beside them, and shown once the sync's bound for its optional parts
/// (`sync::OPTIONAL_WAIT`) is over.
#[test]
fn missed_messages_do_not_wait_for_the_settings() {
    let s = setup("life-optional");
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    assert_eq!(suspend(&s.rk), Ok(()));
    away_message(&s.mock);
    s.mock.route("POST", SETTINGS, Reply::hang());
    s.rk.resume();
    s.mock.wait_request(|r| r.is("POST", SETTINGS));
    s.mock
        .wait_request(|r| r.is("GET", "/api/v1/chat.syncMessages"));
    let shown = || {
        let seen = obs.seen.lock().unwrap();
        let last = seen.timelines.last();
        last.is_some_and(|t| row(t, "m-away").is_some())
    };
    // Longer than `WAIT`: half of that is the bound itself.
    let until = std::time::Instant::now() + 4 * WAIT;
    while !shown() {
        assert!(
            std::time::Instant::now() < until,
            "the message is not shown"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(room);
}

/// After a resume the room sync waits for the room's `deleteMessage`
/// stream: a deletion is in the one or on the other. Nothing else of the
/// catch-up waits.
#[test]
fn the_room_sync_waits_for_the_watch() {
    let s = setup("life-watch-first");
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    assert_eq!(suspend(&s.rk), Ok(()));
    let gate = Gate::new();
    s.mock
        .hold_ready(|f| f["params"][0] == format!("{MAIN}/deleteMessage"), &gate);
    let before = sync_asked(&s.mock);
    s.rk.resume();
    let delta = s.mock.wait_request(|r| {
        r.is("GET", "/api/v1/subscriptions.get") && r.query_param("updatedSince").is_some()
    });
    std::thread::sleep(Duration::from_millis(200));
    let opened = std::time::Instant::now();
    gate.open();
    wait_until("the room sync", || sync_asked(&s.mock) > before);
    let sync = s.mock.requests_to("GET", "/api/v1/chat.syncMessages")[before].at;
    // Or, on a machine that slow, after the bound of the wait.
    assert!(
        sync >= opened || sync.duration_since(delta.at) >= Duration::from_secs(1),
        "asked before the watch was up"
    );
    drop(room);
}

/// A room whose watch the server refused has none when the connection comes
/// back: it is asked before the room sync, which waits for it.
#[test]
fn the_room_sync_waits_for_a_watch_refused_before() {
    let logs = logs();
    let s = setup("life-watch-refused");
    let of_room = |f: &serde_json::Value| {
        let event = f["params"][0].as_str().unwrap_or_default();
        event.starts_with(&format!("{MAIN}/"))
    };
    s.mock.forbid_subs(of_room);
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    wait_log(&logs, &s.account.server_id(), "room watch failed");
    s.mock.refuse_subs(|_| false);
    let gate = Gate::new();
    s.mock
        .hold_ready(|f| f["params"][0] == format!("{MAIN}/deleteMessage"), &gate);
    let before = sync_asked(&s.mock);
    s.mock.kill();
    let delta = s.mock.wait_request(|r| {
        r.is("GET", "/api/v1/subscriptions.get") && r.query_param("updatedSince").is_some()
    });
    std::thread::sleep(Duration::from_millis(200));
    let opened = std::time::Instant::now();
    gate.open();
    wait_until("the room sync", || sync_asked(&s.mock) > before);
    let sync = s.mock.requests_to("GET", "/api/v1/chat.syncMessages")[before].at;
    // Or, on a machine that slow, after the bound of the wait.
    assert!(
        sync >= opened || sync.duration_since(delta.at) >= Duration::from_secs(1),
        "asked before the watch was up"
    );
    drop(room);
}

/// A room refused for the server's rate limit gets its streams by itself
/// once the server gives them, and what it missed comes with the resync; no
/// other room, and not itself, catches up while it waits (messages do not
/// come over a room's own streams).
#[test]
fn a_room_over_the_rate_limit_goes_live_by_itself() {
    let s = setup("life-watch-limited");
    s.rk.set_mark_read_on_open(false);
    let obs = RoomRec::new();
    let main = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let wants = |rid: &'static str| {
        move |f: &serde_json::Value| f["params"][0] == format!("{rid}/deleteMessage")
    };
    s.mock.wait_ddp(|_, f| f["msg"] == "sub" && wants(MAIN)(f));
    s.mock.refuse_subs(|f| {
        let event = f["params"][0].as_str().unwrap_or_default();
        event.starts_with(&format!("{QUIET}/"))
    });
    let quiet_obs = RoomRec::new();
    let quiet = open(&s.account, QUIET, &quiet_obs).unwrap();
    quiet_obs.wait_timeline("the first page", first_page);
    s.mock.wait_ddp(|_, f| f["msg"] == "sub" && wants(QUIET)(f));
    // The mock's `timeToReset` is a second.
    std::thread::sleep(Duration::from_millis(500));
    for (what, room) in [("the other room", &main), ("the room", &quiet)] {
        assert_ne!(
            room.snapshot().reading,
            rustket_ffi::RoomReading::CatchingUp,
            "{what} catches up"
        );
    }
    let before = sync_asked(&s.mock);
    s.mock.refuse_subs(|_| false);
    wait_until("the room sync", || {
        s.mock
            .requests_to("GET", "/api/v1/chat.syncMessages")
            .iter()
            .skip(before)
            .any(|r| r.query_param("roomId").as_deref() == Some(QUIET))
    });
    let asked = |f: &serde_json::Value| f["msg"] == "sub" && wants(QUIET)(f);
    assert!(s.mock.ddp_frames().iter().filter(|(_, f)| asked(f)).count() >= 2);
}

/// A watch that is never answered does not hold the missed messages.
#[test]
fn a_silent_watch_does_not_hold_the_room_sync() {
    let s = setup("life-watch-silent");
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    assert_eq!(suspend(&s.rk), Ok(()));
    away_message(&s.mock);
    let gate = Gate::new();
    s.mock
        .hold_ready(|f| f["params"][0] == format!("{MAIN}/deleteMessage"), &gate);
    s.rk.resume();
    obs.wait_timeline("the missed message", |t| row(t, "m-away").is_some());
    drop(room);
}

/// Permissions that fail with the first load are asked again by
/// themselves, in full, until they arrive; the load is not repeated.
#[test]
fn a_failed_part_is_asked_again_alone() {
    const PERMISSIONS: &str = "/api/v1/permissions.listAll";
    let mock = MockRc::start();
    mock.route("GET", PERMISSIONS, Reply::json(502, json!({})));
    let (_rk, account, _dirs) = account_on(&mock, "life-owed");
    account.set_sync_retry_delay_for_tests(Duration::from_millis(50));
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let asked = || mock.requests_to("GET", PERMISSIONS);
    wait_until("two retries", || asked().len() >= 3);
    mock.route(
        "GET",
        PERMISSIONS,
        Reply::fixture(200, "permissions_list_all.json"),
    );
    // Nothing asks any more once one was answered: a count that stays.
    let settled = || {
        let n = asked().len();
        std::thread::sleep(Duration::from_millis(500));
        asked().len() == n
    };
    wait_until("the end of the retries", settled);
    let asked = asked();
    assert!(
        asked
            .iter()
            .all(|r| r.query_param("updatedSince").is_none())
    );
    assert_eq!(loads(&mock), (1, 0));
    assert_eq!(account.state().sync, SyncStatus::Idle);
}

#[test]
fn late_sync_result_after_suspend_is_dropped() {
    let logs = logs();
    let mock = MockRc::start();
    let gate = Gate::new();
    let held = Reply::fixture(200, "subscriptions_get.json").held(&gate);
    let first = std::sync::atomic::AtomicBool::new(true);
    mock.route_fn("GET", "/api/v1/subscriptions.get", move |_| {
        if first.swap(false, Ordering::SeqCst) {
            held.clone()
        } else {
            Reply::fixture(200, "subscriptions_get.json")
        }
    });
    let (rk, account, _dirs) = account_on(&mock, "life-late-sync");
    let sid = account.server_id();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    assert_eq!(login(&account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
    // The initial load waits for its subscriptions.
    mock.wait_request(|r| r.is("GET", "/api/v1/subscriptions.get"));
    assert_eq!(suspend(&rk), Ok(()));
    gate.open();
    wait_log(&logs, &sid, "dropping the initial load of an old session");
    let state = account.state();
    assert!(suspended(&state), "{state:?}");
    assert!(account.room_list().sections.is_empty());
    // Nothing was loaded: the resumed session loads in full.
    let from = seen(&rec);
    rk.resume();
    wait_after(&rec, from, "online again", online);
    rec.wait_list("a room list", |l| !l.sections.is_empty());
    assert_eq!(loads(&mock), (2, 0));
}

#[test]
fn history_page_after_suspend_still_applies() {
    let s = setup("life-history");
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let gate = Gate::new();
    *s.rooms.history_gate.lock().unwrap() = Some(gate.clone());
    let r = room.clone();
    let paging = std::thread::spawn(move || older(&r));
    wait_until("the second page asked for", || {
        s.mock.requests_to("GET", "/api/v1/rooms.history").len() == 2
    });
    assert_eq!(suspend(&s.rk), Ok(()));
    gate.open();
    assert_eq!(join_within(paging), Ok(true));
    // Each page repeats the oldest message of the one before: 49 new ones.
    let t = room.snapshot();
    assert_eq!(t.rows.len(), 99);
    assert_eq!(t.rows[0].id, mid(MAIN, 21));
    assert!(suspended(&s.account.state()));
}

#[test]
fn send_after_suspend_still_settles() {
    let s = setup("life-send");
    let obs = RoomRec::new();
    let room = open(&s.account, QUIET, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let gate = Gate::new();
    *s.rooms.send_gate.lock().unwrap() = Some(gate.clone());
    let cut = send(&room, "cut by the background").unwrap();
    s.mock
        .wait_request(|r| r.is("POST", "/api/v1/chat.sendMessage"));
    assert_eq!(suspend(&s.rk), Ok(()));
    gate.open();
    obs.wait_timeline("the cut send settled", |t| is_sent(t, &cut));
    // A send while suspended goes out over REST too.
    let later = send(&room, "from the background task").unwrap();
    obs.wait_timeline("the later send settled", |t| is_sent(t, &later));
    assert!(suspended(&s.account.state()));
    assert_eq!(s.mock.ddp_connections(), 1);
}

#[test]
fn token_read_while_suspended_starts_no_session() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    // The first run signs in and saves the token.
    let (rk, account, dirs) = account_with_store(&mock, "life-token", &store);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let sid = account.server_id();
    wait_until("the stored token", || {
        store.entries().contains_key(&token_entry(&sid))
    });
    let id = ServerId(sid.clone());
    wait_until("the saved user", || {
        rustket_core::AppConfig::load(Path::new(&dirs.config_dir))
            .ok()
            .and_then(|c| c.server(&id).and_then(|e| e.user_id.clone()))
            .as_deref()
            == Some(UID)
    });
    drop((rk, account, rec));
    // The second run reads the token while the app goes to the background.
    let (entered_tx, entered) = channel();
    let (release, release_rx) = channel();
    *store.get_gate.lock().unwrap() = Some((entered_tx, release_rx));
    let rk = start_with_store(&dirs, &store);
    let account = rk.account(sid).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    entered.recv_timeout(WAIT).unwrap();
    let connections = mock.ddp_connections();
    assert_eq!(suspend(&rk), Ok(()));
    assert_eq!(account.state().phase, AccountPhase::Restoring);
    release.send(()).unwrap();
    rec.wait_state("signed in, suspended", suspended);
    assert_eq!(mock.ddp_connections(), connections);
    assert!(account.info().signed_in);
    // Back in the foreground: the session starts.
    rk.resume();
    rec.wait_state("online", online);
    assert_eq!(mock.ddp_connections(), connections + 1);
}

/// A saved, signed-in account of a second run on `name`: the first run
/// signs in and saves the token, then everything of it is dropped.
fn saved_account(mock: &MockRc, name: &str) -> (Arc<HostStore>, rustket_ffi::HostDirs, String) {
    let store = Arc::new(HostStore::default());
    let (rk, account, dirs) = account_with_store(mock, name, &store);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let sid = account.server_id();
    wait_until("the stored token", || {
        store.entries().contains_key(&token_entry(&sid))
    });
    let id = ServerId(sid.clone());
    wait_until("the saved user", || {
        rustket_core::AppConfig::load(Path::new(&dirs.config_dir))
            .ok()
            .and_then(|c| c.server(&id).and_then(|e| e.user_id.clone()))
            .as_deref()
            == Some(UID)
    });
    drop((rk, account, rec));
    (store, dirs, sid)
}

/// A process started for a push: `begin_suspended` before `start`, the
/// saved account restores its token and stays `Suspended` with no session
/// until `resume`, and a push finds it meanwhile. Seen red with
/// `begin_suspended` doing nothing.
#[test]
fn begin_suspended_starts_no_session_until_resume() {
    let mock = MockRc::start();
    let (store, dirs, sid) = saved_account(&mock, "life-begin");
    let connections = mock.ddp_connections();
    let rk = Rustket::with_host_secrets(dirs.clone(), store.clone()).unwrap();
    rk.begin_suspended();
    let r = rk.clone();
    block_on_foreign(async move { r.start().await }).unwrap();
    let account = rk.account(sid.clone()).unwrap();
    wait_until("signed in, suspended", || suspended(&account.state()));
    assert!(account.info().signed_in);
    let data = std::collections::HashMap::from([(
        "ejson".to_owned(),
        json!({"host": mock.url(), "rid": "r1", "messageId": "m1"}).to_string(),
    )]);
    assert_eq!(
        rk.push_note(data).and_then(|n| n.account_id),
        Some(sid.clone())
    );
    // A window in which no session may start.
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(mock.ddp_connections(), connections);
    assert!(suspended(&account.state()));
    rk.resume();
    wait_until("online", || online(&account.state()));
    assert_eq!(mock.ddp_connections(), connections + 1);
}

/// `resume` before `start` undoes `begin_suspended` (an activity that starts
/// while the core is still starting); after `start`, `begin_suspended`
/// changes nothing. Seen red with `resume` returning before it clears the
/// flag.
#[test]
fn resume_before_start_undoes_begin_suspended() {
    let mock = MockRc::start();
    let (store, dirs, sid) = saved_account(&mock, "life-begin-undo");
    let connections = mock.ddp_connections();
    let rk = Rustket::with_host_secrets(dirs.clone(), store.clone()).unwrap();
    rk.begin_suspended();
    rk.resume();
    let r = rk.clone();
    block_on_foreign(async move { r.start().await }).unwrap();
    let account = rk.account(sid).unwrap();
    wait_until("online", || online(&account.state()));
    assert_eq!(mock.ddp_connections(), connections + 1);
    rk.begin_suspended();
    std::thread::sleep(Duration::from_millis(300));
    assert!(online(&account.state()));
    assert_eq!(mock.ddp_connections(), connections + 1);
}

/// Once `start` has loaded the config, `begin_suspended` does nothing: a
/// server added after it (whose account reads the app's flag when it
/// starts) signs in and starts its session.
#[test]
fn begin_suspended_after_start_does_nothing() {
    let mock = MockRc::start();
    let rk = start(&dirs("life-begin-late"));
    rk.begin_suspended();
    let account = rk.add_server(probe(&rk, mock.url()).unwrap()).unwrap();
    assert_eq!(login(&account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
    wait_until("online", || online(&account.state()));
    assert_eq!(mock.ddp_connections(), 1);
}

#[test]
fn login_finishing_while_suspended_starts_no_session() {
    let mock = MockRc::start();
    let (rk, account, _dirs) = account_on(&mock, "life-login");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    let gate = Gate::new();
    mock.push_login(Reply::fixture(200, "login_success.json").held(&gate));
    let a = account.clone();
    let logging_in = std::thread::spawn(move || login(&a, "alice", "pw"));
    mock.wait_request(|r| r.is("POST", "/api/v1/login"));
    assert_eq!(suspend(&rk), Ok(()));
    gate.open();
    assert_eq!(join_within(logging_in), Ok(LoginOutcome::SignedIn));
    let state = account.state();
    assert!(suspended(&state), "{state:?}");
    assert_eq!(mock.ddp_connections(), 0);
    let from = seen(&rec);
    rk.resume();
    wait_after(&rec, from, "online", online);
    rec.wait_list("a room list", |l| !l.sections.is_empty());
    assert_eq!(mock.ddp_connections(), 1);
}

/// The line `suspend` logs when it stops waiting for a token write.
const TOKEN_GIVEN_UP: &str = "the sign-in may not be saved before the app is suspended";

/// A person signs in and leaves the app while the secret store still writes
/// the token: `suspend` returns with the token stored, so that a process
/// killed right after it finds the account signed in. Decided by cause: a
/// token missing at the return must be a wait that ran out of time, which
/// `suspend` logs. Seen red without the wait: it returns at once.
#[test]
fn suspend_waits_for_the_token_of_a_sign_in() {
    let logs = logs();
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (rk, account, _dirs) = account_with_store(&mock, "life-token-write", &store);
    let sid = account.server_id();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    let (entered_tx, entered) = channel();
    let (release, release_rx) = channel();
    *store.set_gate.lock().unwrap() = Some((entered_tx, release_rx));
    assert_eq!(login(&account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
    entered.recv_timeout(WAIT).unwrap();
    let (r, s, entry) = (rk.clone(), store.clone(), token_entry(&sid));
    let suspending = std::thread::spawn(move || {
        let result = suspend(&r);
        (result, s.entries().contains_key(&entry))
    });
    rec.wait_state("suspended", suspended);
    // A window for a `suspend` that does not wait to return in.
    std::thread::sleep(Duration::from_millis(300));
    release.send(()).unwrap();
    let (result, stored) = join_within(suspending);
    assert_eq!(result, Ok(()));
    if !stored {
        assert_eq!(
            log_count(&logs, &sid, TOKEN_GIVEN_UP),
            1,
            "suspend returned before the token was stored"
        );
    }
}

/// A store that hangs (a locked keychain) holds `suspend` up to its bound
/// only, and the account answers meanwhile; the write lands once the store
/// goes on.
#[test]
fn a_hung_token_write_ends_after_suspend_returned() {
    let logs = logs();
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (rk, account, _dirs) = account_with_store(&mock, "life-token-hung", &store);
    let sid = account.server_id();
    let (entered_tx, entered) = channel();
    let (release, release_rx) = channel();
    *store.set_gate.lock().unwrap() = Some((entered_tx, release_rx));
    assert_eq!(login(&account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
    entered.recv_timeout(WAIT).unwrap();
    // Returns while the store still hangs.
    assert_eq!(suspend(&rk), Ok(()));
    assert!(suspended(&account.state()));
    assert!(!store.entries().contains_key(&token_entry(&sid)));
    assert_eq!(log_count(&logs, &sid, TOKEN_GIVEN_UP), 1);
    release.send(()).unwrap();
    wait_until("the stored token", || {
        store.entries().contains_key(&token_entry(&sid))
    });
}

#[test]
fn reconnect_and_network_change_do_nothing_while_suspended() {
    let logs = logs();
    let mock = MockRc::start();
    let (rk, account, rec) = signed_in(&mock, "life-quiet");
    let sid = account.server_id();
    assert_eq!(suspend(&rk), Ok(()));
    let connections = mock.ddp_connections();
    account.reconnect();
    rk.network_changed(true);
    // A barrier: the actor took both before it answers this.
    assert_eq!(suspend(&rk), Ok(()));
    let state = account.state();
    assert!(suspended(&state), "{state:?}");
    assert_eq!(mock.ddp_connections(), connections);
    // The reconnect was refused, not started and dropped again before its
    // socket reached the mock.
    assert_eq!(log_count(&logs, &sid, START_REFUSED), 1);
    // One session after the resume, not two.
    let from = seen_suspended(&rec);
    rk.resume();
    wait_after(&rec, from, "online again", online);
    assert_eq!(mock.ddp_connections(), connections + 1);
}

/// A lost connection's attempt and whether it is waited for (else it runs).
fn lost(s: &AccountSnapshot) -> Option<(u32, bool)> {
    match s.connection {
        Connection::Reconnecting {
            attempt,
            retry_in_ms,
            ..
        } => Some((attempt, retry_in_ms.is_some())),
        _ => None,
    }
}

/// The tries of the states after the first `from`, from the first that is
/// not online to the last before the next that is; each must be lost.
fn tries(rec: &Recorder, from: usize) -> Vec<(u32, bool)> {
    let seen = rec.seen.lock().unwrap();
    let mut tries: Vec<_> = seen.states[from..]
        .iter()
        .skip_while(|s| s.connection == Connection::Online)
        .take_while(|s| s.connection != Connection::Online)
        .map(|s| lost(s).unwrap_or_else(|| panic!("left the row: {:?}", s.connection)))
        .collect();
    tries.dedup();
    tries
}

/// The DDP socket `idx` waits for its `connected`, then breaks off.
fn fail_try(mock: &MockRc, idx: usize) {
    mock.wait_ddp(|i, f| i == idx && f["msg"] == "connect");
    mock.kill();
}

/// A server that is away for several tries is one state from the loss to the
/// return: lost, with the next try waited for or running. "Retry now" does
/// not end it and leaves a running try alone; between two tries it starts one
/// at once, and the tries are counted anew once that one failed.
#[test]
fn a_lost_connection_stays_lost_until_it_is_back() {
    let mock = MockRc::start();
    let (_rk, account, rec) = signed_in(&mock, "life-row");
    let gate = Gate::new();
    mock.hold_connected(&gate);
    let from = seen(&rec);
    let wait = |tried: (u32, bool)| {
        wait_after(&rec, from, &format!("{tried:?}"), |s| {
            lost(s) == Some(tried)
        });
    };
    mock.kill();
    for attempt in 1..=3 {
        wait((attempt, true));
        wait((attempt, false));
        if attempt < 3 {
            fail_try(&mock, attempt as usize);
        }
    }
    mock.wait_ddp(|i, f| i == 3 && f["msg"] == "connect");
    // Were the try begun anew, its failure would be the first again.
    account.reconnect();
    fail_try(&mock, 3);
    wait((4, true));
    assert_eq!(mock.ddp_connections(), 4);
    account.reconnect();
    wait((4, false));
    let retried = seen(&rec);
    fail_try(&mock, 4);
    wait_after(&rec, retried, "counted anew", |s| {
        lost(s) == Some((1, true))
    });
    gate.open();
    wait_after(&rec, retried, "online again", online);
    let mut seen = tries(&rec, from);
    // The last try, which succeeds at once, may show or not.
    if seen.last() == Some(&(1, false)) {
        seen.pop();
    }
    assert_eq!(
        seen,
        [
            (1, true),
            (1, false),
            (2, true),
            (2, false),
            (3, true),
            (3, false),
            (4, true),
            (4, false),
            (1, true),
        ]
    );
}

/// "Retry now" once a second while the server takes longer than that to
/// answer: the try that runs is the one that gets through, for a session that
/// was lost and for one that starts.
#[test]
fn tapping_retry_again_and_again_does_not_keep_a_slow_server_away() {
    let taps = |account: &Arc<Account>, mock: &MockRc| {
        let connections = mock.ddp_connections();
        for _ in 0..3 {
            account.reconnect();
            // Only a window in which nothing may happen.
            std::thread::sleep(Duration::from_secs(1));
            assert_eq!(mock.ddp_connections(), connections);
        }
    };
    let gate = Gate::new();
    let mock = MockRc::start();
    let (_rk, account, rec) = signed_in(&mock, "life-taps");
    mock.hold_connected(&gate);
    let from = seen(&rec);
    mock.kill();
    wait_after(&rec, from, "the first try", |s| lost(s) == Some((1, false)));
    mock.wait_ddp(|i, f| i == 1 && f["msg"] == "connect");
    taps(&account, &mock);
    let tapped = seen(&rec);
    gate.open();
    wait_after(&rec, tapped, "online again", online);
    assert_eq!(mock.ddp_connections(), 2);

    let gate = Gate::new();
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "life-taps-start");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    mock.hold_connected(&gate);
    assert_eq!(login(&account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
    mock.wait_ddp(|i, f| i == 0 && f["msg"] == "connect");
    taps(&account, &mock);
    gate.open();
    wait_after(&rec, 0, "online", online);
    assert_eq!(mock.ddp_connections(), 1);
}

/// A try whose server never answers is not held on to: a network change
/// starts it anew, a suspension and a sign-out end it.
#[test]
fn a_hanging_try_ends_with_the_network_the_suspension_and_the_sign_out() {
    let mock = MockRc::start();
    let (rk, account, rec) = signed_in(&mock, "life-hang");
    let gate = Gate::new();
    mock.hold_connected(&gate);
    let from = seen(&rec);
    let hangs = |idx: usize| mock.wait_ddp(|i, f| i == idx && f["msg"] == "connect");
    mock.kill();
    wait_after(&rec, from, "the first try", |s| lost(s) == Some((1, false)));
    hangs(1);
    rk.network_changed(true);
    mock.wait_ddp_end(1);
    hangs(2);
    assert_eq!(suspend(&rk), Ok(()));
    mock.wait_ddp_end(2);
    rk.resume();
    hangs(3);
    assert_eq!(logout(&account), Ok(()));
    mock.wait_ddp_end(3);
    assert_eq!(mock.ddp_connections(), 4);
}

/// The same for a session that starts, its first try and one after a failed
/// one: the network change starts it anew at once and does not end the row.
#[test]
fn a_network_change_starts_a_hanging_start_anew() {
    let mock = MockRc::start();
    let gate = Gate::new();
    mock.hold_connected(&gate);
    let (rk, account, _dirs) = account_on(&mock, "life-hang-start");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    let hangs = |idx: usize| mock.wait_ddp(|i, f| i == idx && f["msg"] == "connect");
    assert_eq!(login(&account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
    hangs(0);
    rk.network_changed(true);
    mock.wait_ddp_end(0);
    hangs(1);
    assert_eq!(account.state().connection, Connection::Connecting);

    // The return forgets when the account last acted on a change.
    assert_eq!(suspend(&rk), Ok(()));
    let from = seen_suspended(&rec);
    rk.resume();
    hangs(2);
    mock.kill();
    wait_after(&rec, from, "its second try", |s| {
        lost(s) == Some((1, false))
    });
    hangs(3);
    let changed = seen(&rec);
    rk.network_changed(true);
    mock.wait_ddp_end(3);
    hangs(4);
    gate.open();
    wait_after(&rec, changed, "online", online);
    assert!(tries(&rec, changed).iter().all(|t| *t == (1, false)));
    assert_eq!(mock.ddp_connections(), 5);
}

/// The same for a session that does not come up: the sign-in's first try is
/// `Connecting`, each later one keeps the reason of the one before it, also
/// after "Retry now". A suspension ends the row.
#[test]
fn a_session_that_cannot_start_is_lost_from_its_first_failed_try_on() {
    let mock = MockRc::start();
    let (rk, account, _dirs) = account_on(&mock, "life-row-start");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    let gate = Gate::new();
    mock.hold_connected(&gate);
    assert_eq!(login(&account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
    mock.wait_ddp(|i, f| i == 0 && f["msg"] == "connect");
    assert_eq!(account.state().connection, Connection::Connecting);

    let from = seen(&rec);
    let wait = |from: usize, tried: (u32, bool)| {
        wait_after(&rec, from, &format!("{tried:?}"), |s| {
            lost(s) == Some(tried)
        })
        .connection
    };
    let reason = |c: Connection| match c {
        Connection::Reconnecting { reason, .. } => reason.expect("no reason"),
        other => panic!("{other:?}"),
    };
    fail_try(&mock, 0);
    let first = reason(wait(from, (1, true)));
    assert_eq!(reason(wait(from, (1, false))), first);
    fail_try(&mock, 1);
    wait(from, (2, true));
    account.reconnect();
    wait(from, (2, false));
    let retried = seen(&rec);
    fail_try(&mock, 2);
    wait(retried, (1, true));
    {
        let seen = rec.seen.lock().unwrap();
        let mut states = seen.states[from..]
            .iter()
            .skip_while(|s| s.connection == Connection::Connecting);
        assert!(states.all(|s| lost(s).is_some()));
    }

    assert_eq!(suspend(&rk), Ok(()));
    let from = seen_suspended(&rec);
    let connections = mock.ddp_connections();
    rk.resume();
    mock.wait_ddp(|i, f| i >= connections && f["msg"] == "connect");
    assert_eq!(account.state().connection, Connection::Connecting);
    gate.open();
    wait_after(&rec, from, "online", online);
    let states = &rec.seen.lock().unwrap().states;
    assert!(states[from..].iter().all(|s| lost(s).is_none()));
}

#[test]
fn network_change_restarts_a_backing_off_start_and_a_waiting_sync_retry() {
    // A start waiting in its backoff starts again: its attempts count anew.
    let mock = MockRc::start();
    let (rk, _account, rec) = signed_in(&mock, "life-net-start");
    assert_eq!(suspend(&rk), Ok(()));
    mock.refuse(true);
    let from = seen(&rec);
    rk.resume();
    let reconnecting = |attempt: u32| move |s: &AccountSnapshot| matches!(s.connection, Connection::Reconnecting { attempt: a, .. } if a == attempt);
    wait_after(&rec, from, "the second attempt waiting", reconnecting(2));
    let from = seen(&rec);
    rk.network_changed(true);
    wait_after(&rec, from, "a new first attempt", reconnecting(1));
    // Its first try did not leave the row.
    tries(&rec, from);
    mock.refuse(false);

    // A sync waiting for its retry runs now. Its timer waits an hour: only
    // the network change can run it.
    let logs = logs();
    let mock = MockRc::start();
    let (rk, account, rec) = signed_in(&mock, "life-net-sync");
    let sid = account.server_id();
    account.set_sync_retry_delay_for_tests(Duration::from_secs(3_600));
    mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(500, json!({"success": false, "error": "down"})),
    );
    let from = seen(&rec);
    mock.kill();
    wait_after(&rec, from, "a sync retry in an hour", |s| {
        matches!(
            s.sync,
            SyncStatus::Retrying {
                attempt: 1,
                retry_in_ms: 3_600_000,
                ..
            }
        )
    });
    let failed = mock
        .requests_to("GET", "/api/v1/subscriptions.get")
        .last()
        .unwrap()
        .clone();
    mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::fixture(200, "subscriptions_get.json"),
    );
    // The reconnect's new socket never becomes ready, so it cannot resync:
    // only the retry running now can.
    mock.stall(true);
    rk.network_changed(true);
    mock.wait_request(|r| r.is("GET", "/api/v1/subscriptions.get") && r.at > failed.at);
    wait_log(&logs, &sid, "retried=true");
    mock.stall(false);
    mock.kill();
}

#[test]
fn logout_while_suspended_revokes_over_rest() {
    let mock = MockRc::start();
    let (rk, account, _rec) = signed_in(&mock, "life-logout");
    assert_eq!(suspend(&rk), Ok(()));
    let connections = mock.ddp_connections();
    assert_eq!(logout(&account), Ok(()));
    let revoke = mock.wait_request(|r| r.is("POST", "/api/v1/logout"));
    assert_eq!(revoke.header("x-auth-token"), Some(TOKEN));
    assert_eq!(
        account.state().phase,
        AccountPhase::SignedOut { reason: None }
    );
    assert!(!account.info().signed_in);
    assert_eq!(mock.ddp_connections(), connections);
}

#[test]
fn remove_server_while_suspended() {
    let mock = MockRc::start();
    let (rk, account, _rec) = signed_in(&mock, "life-remove");
    assert_eq!(suspend(&rk), Ok(()));
    let sid = account.server_id();
    let r = rk.clone();
    assert_eq!(
        call("remove_server", async move { r.remove_server(sid).await }),
        Ok(())
    );
    mock.wait_request(|r| r.is("POST", "/api/v1/logout"));
    assert!(rk.accounts().is_empty());
    assert_eq!(
        account.state().phase,
        AccountPhase::SignedOut { reason: None }
    );
    assert_eq!(logout(&account), Err(FfiError::AccountStopped));
}

#[test]
fn shutdown_while_suspended_ends_cleanly() {
    let mock = MockRc::start();
    let (rk, account, _rec) = signed_in(&mock, "life-shutdown");
    // The socket stops reading; the actor ends without waiting for its
    // close.
    mock.freeze();
    assert_eq!(suspend(&rk), Ok(()));
    assert!(suspended(&account.state()));
    drop(rk);
    let obs = RoomRec::new();
    wait_until("the actor ends", || {
        matches!(open(&account, MAIN, &obs), Err(FfiError::AccountStopped))
    });
    assert!(suspended(&account.state()));
    assert_eq!(mock.ddp_connections(), 1);
    mock.kill();
}

const AWAY: &str = "UserPresence:away";

/// `/me` of the fixture with `status` as the status the person chose
/// (`"online"`: none chosen). The fixture's own is `offline` (invisible).
fn me_status(mock: &MockRc, status: &str) {
    let mut me: serde_json::Value =
        serde_json::from_str(&support::mock_rc::fixture("me.json")).unwrap();
    me["status"] = json!(status);
    me["statusDefault"] = json!(status);
    mock.route("GET", "/api/v1/me", Reply::json(200, me));
}

/// The DDP sockets of `mock` that sent `UserPresence:away`.
fn away_sockets(mock: &MockRc) -> Vec<usize> {
    mock.ddp_frames()
        .into_iter()
        .filter(|(_, f)| f["msg"] == "method" && f["method"] == AWAY)
        .map(|(idx, _)| idx)
        .collect()
}

/// Waits until DDP socket `idx` of `mock` has ended; whether it sent
/// `UserPresence:away` before its end.
fn away_before_end(mock: &MockRc, idx: usize) -> bool {
    mock.wait_ddp_end(idx);
    let frames = mock.ddp_frames();
    let of = |pred: &dyn Fn(&serde_json::Value) -> bool| {
        frames.iter().position(|(i, f)| *i == idx && pred(f))
    };
    let away = of(&|f| f["msg"] == "method" && f["method"] == AWAY);
    let end = of(&|f| f["msg"] == "closed");
    matches!((away, end), (Some(a), Some(e)) if a < e)
}

/// The app tells the server "away" before it closes the session of a
/// suspension (the server holds a push for 120 s while a connection says
/// online, and keeps a closed one for 15 s); the new session of the resume
/// says nothing (it starts online).
#[test]
fn suspend_says_away_before_the_close() {
    let mock = MockRc::start();
    me_status(&mock, "online");
    let (rk, _account, rec) = signed_in(&mock, "life-away");
    assert_eq!(suspend(&rk), Ok(()));
    assert!(away_before_end(&mock, 0), "{:?}", mock.ddp_frames());
    let from = seen(&rec);
    rk.resume();
    wait_after(&rec, from, "online again", online);
    assert_eq!(away_sockets(&mock), [0]);
}

/// A status the person chose (busy, away, invisible) is never touched.
#[test]
fn suspend_leaves_a_chosen_status_alone() {
    for status in ["busy", "away", "offline"] {
        let mock = MockRc::start();
        me_status(&mock, status);
        let (rk, _account, _rec) = signed_in(&mock, &format!("life-away-{status}"));
        assert_eq!(suspend(&rk), Ok(()));
        mock.wait_ddp_end(0);
        assert_eq!(away_sockets(&mock), Vec::<usize>::new(), "{status}");
    }
}

/// No away without a ready session: a session whose subscriptions the
/// server has not confirmed yet, a signed-out account.
#[test]
fn suspend_says_nothing_without_a_ready_session() {
    let mock = MockRc::start();
    me_status(&mock, "online");
    let gate = Gate::new();
    mock.hold_ready(|_| true, &gate);
    let (rk, account, _dirs) = account_on(&mock, "life-away-starting");
    assert_eq!(login(&account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
    mock.wait_ddp(|_, f| f["msg"] == "sub");
    assert_eq!(suspend(&rk), Ok(()));
    mock.wait_ddp_end(0);
    gate.open();
    assert_eq!(away_sockets(&mock), Vec::<usize>::new());

    let signed_out = MockRc::start();
    me_status(&signed_out, "online");
    let (rk, _account, _dirs) = account_on(&signed_out, "life-away-signed-out");
    assert_eq!(suspend(&rk), Ok(()));
    assert_eq!(signed_out.ddp_connections(), 0);
}

/// A session whose connection is being re-established when the app is
/// suspended says nothing, also once the server answers the reconnect: an
/// away queued for the next connection would be sent by a session that
/// connected again while the app is suspended. (Whether the old session gets
/// as far as its resume login before its close runs is the scheduler's.)
#[test]
fn suspend_while_reconnecting_says_nothing() {
    let mock = MockRc::start();
    me_status(&mock, "online");
    let (rk, _account, rec) = signed_in(&mock, "life-away-reconnecting");
    let gate = Gate::new();
    mock.hold_connected(&gate);
    let from = seen(&rec);
    mock.kill();
    mock.wait_ddp(|idx, f| idx == 1 && f["msg"] == "connect");
    wait_after(&rec, from, "not online", |s| {
        s.connection != Connection::Online
    });
    let rk2 = rk.clone();
    let suspending = std::thread::spawn(move || suspend(&rk2));
    // The decision is taken before the suspension is published.
    seen_suspended(&rec);
    gate.open();
    assert_eq!(join_within(suspending), Ok(()));
    mock.wait_ddp_end(1);
    assert_eq!(
        away_sockets(&mock),
        Vec::<usize>::new(),
        "{:?}",
        mock.ddp_frames()
    );
}

/// A reconnect asked just before the suspension: the account still shows
/// the old connection, the socket has left it. Its own state decides, so the
/// away is not queued for the new connection.
#[test]
fn suspend_right_after_a_reconnect_says_nothing() {
    let mock = MockRc::start();
    me_status(&mock, "online");
    let (rk, account, rec) = signed_in(&mock, "life-away-reconnect-now");
    let gate = Gate::new();
    mock.hold_connected(&gate);
    // Taken by the actor in this order: the reconnect, then the suspension,
    // sent at once so that it comes before the socket's news.
    account.reconnect();
    let rk2 = rk.clone();
    let suspending = begun(async move { rk2.suspend().await });
    seen_suspended(&rec);
    gate.open();
    assert_eq!(join_within(suspending), Ok(()));
    mock.wait_ddp_end(0);
    for idx in 1..mock.ddp_connections() {
        mock.wait_ddp_end(idx);
    }
    assert_eq!(
        away_sockets(&mock),
        Vec::<usize>::new(),
        "{:?}",
        mock.ddp_frames()
    );
}

/// The away's line when its bound ran out (`session::say_away`).
const AWAY_TIMED_OUT: &str = "away before the close timed out";
/// The line of a close given up at its own bound (`session::stop`).
const CLOSE_TIMED_OUT: &str = "closing a dropped session timed out";

/// A server that never answers the away: the close goes on after the
/// away's own bound, inside the close's (whose bound is not reached).
#[test]
fn an_unanswered_away_delays_the_close_by_its_bound_only() {
    let logs = logs();
    let mock = MockRc::start();
    me_status(&mock, "online");
    mock.never_answer(AWAY);
    let (rk, account, _rec) = signed_in(&mock, "life-away-unanswered");
    let sid = account.server_id();
    assert_eq!(suspend(&rk), Ok(()));
    assert!(away_before_end(&mock, 0), "{:?}", mock.ddp_frames());
    // The socket ended: the close task logged whichever bound ran out
    // before (a close given up drops the session, which ends the socket).
    wait_log(&logs, &sid, AWAY_TIMED_OUT);
    assert_eq!(log_count(&logs, &sid, CLOSE_TIMED_OUT), 0);
}

/// A reconnect, a sign-out and the end of the `Rustket` close a session
/// without a word (only `session::stop_for_suspend` says away).
#[test]
fn reconnect_sign_out_and_shutdown_say_no_away() {
    let mock = MockRc::start();
    me_status(&mock, "online");
    let (_rk, account, rec) = signed_in(&mock, "life-away-reconnect");
    let from = seen(&rec);
    account.reconnect();
    mock.wait_ddp_end(0);
    wait_after(&rec, from, "online again", online);
    assert_eq!(logout(&account), Ok(()));
    let last = mock.ddp_connections() - 1;
    mock.wait_ddp_end(last);
    assert_eq!(away_sockets(&mock), Vec::<usize>::new());

    // The actor's end closes the session through `session::stop`.
    let mock = MockRc::start();
    me_status(&mock, "online");
    let (rk, _account, _rec) = signed_in(&mock, "life-away-shutdown");
    drop(rk);
    mock.wait_ddp_end(0);
    assert_eq!(away_sockets(&mock), Vec::<usize>::new());
}

/// Several accounts: each decides by its own status, on its own session.
#[test]
fn two_accounts_each_say_their_own_away() {
    let (online_mock, busy_mock) = (MockRc::start(), MockRc::start());
    me_status(&online_mock, "online");
    me_status(&busy_mock, "busy");
    let (rk, _first, _rec) = signed_in(&online_mock, "life-away-two");
    let second = rk.add_server(probe(&rk, busy_mock.url()).unwrap()).unwrap();
    let rec2 = Recorder::new();
    second.set_observer(Some(rec2.clone()));
    sign_in(&second, &rec2);
    let third_mock = MockRc::start();
    me_status(&third_mock, "online");
    let third = rk
        .add_server(probe(&rk, third_mock.url()).unwrap())
        .unwrap();
    let rec3 = Recorder::new();
    third.set_observer(Some(rec3.clone()));
    sign_in(&third, &rec3);
    assert_eq!(suspend(&rk), Ok(()));
    assert!(away_before_end(&online_mock, 0));
    assert!(away_before_end(&third_mock, 0));
    busy_mock.wait_ddp_end(0);
    assert_eq!(away_sockets(&busy_mock), Vec::<usize>::new());
}
