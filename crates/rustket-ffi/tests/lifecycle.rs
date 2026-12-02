//! The app's lifecycle on a phone: `Rustket.suspend` (every session closes,
//! nothing connects until `resume`), `Rustket.resume` (a new session that
//! catches up with a delta) and `Rustket.network_changed`, against the mock
//! server of `support/mock_rc.rs`. The 24 h rule and the debounce intervals
//! are unit tests in `src/account/lifecycle.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rustket_core::ServerId;
use rustket_ffi::{
    Account, AccountPhase, AccountSnapshot, Connection, FfiError, LoginOutcome, Room, Rustket,
    SyncStatus,
};
use serde_json::json;
use support::account::*;
use support::mock_rc::{Gate, MockRc, Reply, TOKEN, UID, UNREAD_PEEK, WAIT};
use support::rooms::*;
use support::{dirs, proxied};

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

/// The close of a dropped session that timed out (`session::stop`).
const CLOSE_TIMED_OUT: &str = "closing a dropped session timed out";

/// Whether [`stuck_writer`] can block the client's DDP writer here. It
/// needs loopback socket buffers smaller than its 8 MiB frames: true on
/// Linux and macOS (both passed in CI); Windows takes them all in, so the
/// close never hangs there (both Windows jobs failed in CI). The code
/// under test has nothing specific to a system.
fn writer_can_be_stuck() -> bool {
    cfg!(any(target_os = "linux", target_os = "macos"))
}

/// Whether the close behind [`stuck_writer`] is sure to hang until it is
/// given up. On Linux the blocked write stays blocked. On macOS it nearly
/// always does, but in one CI run (2026-12-02) the timeout's line never
/// came. [`stuck_writer`] now waits until the writer is blocked, which was
/// not checked then; what is left is a blocked write that fails instead of
/// blocking, after which the connection closes without the timeout. Whether
/// macOS does that is not known, so there the tests check what they bound
/// and not that the close hung.
fn close_surely_hangs() -> bool {
    cfg!(target_os = "linux")
}

/// The mock with the test rooms plus one whose id (8 MiB) is too large for
/// the socket buffers, signed in; returns the id, and first a guard that
/// keeps other tests with such a room waiting (bind it first, so that it is
/// dropped last): in a debug build each holds the shared runtime's workers
/// for seconds with its frames. This reduces how much such tests overlap;
/// their frames still slow every other test of this binary.
fn big_room_setup(name: &str) -> (MutexGuard<'static, ()>, Setup, String) {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let guard = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let big = format!("r-{}", "x".repeat(8 << 20));
    let b = big.clone();
    let s = setup_with(name, move |mock| {
        let mut sub = subscription(QUIET);
        sub["rid"] = json!(b);
        sub["_id"] = json!("s-big");
        sub["name"] = json!("big");
        sub["fname"] = json!("big");
        let subs = vec![subscription(QUIET), subscription(MAIN), sub];
        mock.route(
            "GET",
            "/api/v1/subscriptions.get",
            Reply::json(200, json!({"update": subs, "remove": [], "success": true})),
        );
        let room = |rid: &str, name: &str| {
            json!({
                "_id": rid, "name": name, "fname": name, "t": "c", "msgs": 1, "usersCount": 2,
                "ro": false, "default": false, "sysMes": true,
                "ts": iso(T0 - 1_000_000), "_updatedAt": iso(T0 - 1_000_000),
                "u": {"_id": "u-admin", "username": "admin", "name": "Admin"},
            })
        };
        let rooms = [room(QUIET, "quiet"), room(MAIN, "main"), room(&b, "big")];
        mock.route(
            "GET",
            "/api/v1/rooms.get",
            Reply::json(200, json!({"update": rooms, "remove": [], "success": true})),
        );
    });
    (guard, s, big)
}

/// Opens the big room of [`big_room_setup`] with its socket's reading
/// stopped after the room's first stream: the client's DDP writer blocks on
/// the full socket with the other streams, and a close waits behind it until
/// it is given up. Returns once the writer is in a later stream's frame
/// (bytes of it wait unread), so that a close sent then queues behind it.
fn stuck_writer(s: &Setup, big: &str) -> Arc<Room> {
    let prefix = format!("{big}/");
    let is_big_sub = move |f: &serde_json::Value| {
        f["msg"] == "sub"
            && f["params"][0]
                .as_str()
                .is_some_and(|p| p.starts_with(&prefix))
    };
    s.mock.freeze_after(is_big_sub);
    let obs = RoomRec::new();
    let room = open(&s.account, big, &obs).unwrap();
    wait_slow("the writer in a frame never read", || {
        s.mock.unread_ddp_bytes(0) >= UNREAD_PEEK
    });
    room
}

/// A started `Rustket` on the mock, signed in, with an observer.
fn signed_in(mock: &MockRc, name: &str) -> (Arc<Rustket>, Arc<Account>, Arc<Recorder>) {
    let (rk, account, _dirs) = account_on(mock, name);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    (rk, account, rec)
}

#[test]
fn suspend_closes_within_timeout_when_socket_stuck() {
    if proxied() || !writer_can_be_stuck() {
        return;
    }
    let logs = logs();
    let (_one_at_a_time, s, big) = big_room_setup("life-stuck");
    let sid = s.account.server_id();
    let _room = stuck_writer(&s, &big);
    let started = Instant::now();
    assert_eq!(suspend(&s.rk), Ok(()));
    let took = started.elapsed();
    // Far below the socket's 60 s write timeout, with room for a slow,
    // loaded machine; the design's 3 s is pinned by the unit test
    // `suspend_limits_fit_the_bound` (`src/account/lifecycle.rs`).
    assert!(took < Duration::from_secs(8), "suspend took {took:?}");
    // The close did hang: it was given up after its timeout.
    if close_surely_hangs() {
        wait_log(&logs, &sid, CLOSE_TIMED_OUT);
    }
    let state = s.account.state();
    assert!(suspended(&state), "{state:?}");
    assert!(s.account.info().signed_in);
    assert!(s.rk.accounts()[0].signed_in);
    s.mock.kill();
}

/// The flush part is a smoke check: the config writer saves at once by
/// itself, so a missing flush fails it only part of the time. The unit test
/// `suspend_flushes_the_config` (`src/account/lifecycle.rs`) fails every time.
#[test]
fn suspend_is_idempotent_and_flushes_the_config() {
    if proxied() {
        return;
    }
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
    // On disk when `suspend` returns.
    let saved = rustket_core::AppConfig::load(Path::new(&dirs.config_dir)).unwrap();
    assert_eq!(saved.ui.unread_on_top, prefs.unread_on_top);
    assert_eq!(saved.ui.group_by_type, prefs.group_by_type);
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
    if proxied() {
        return;
    }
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
    assert_eq!(loads(&mock).0, 1, "a full load after the resume");
    assert_eq!(mock.ddp_connections(), connections + 1);
    assert!(online(&account.state()));
}

#[test]
fn resume_waits_for_the_old_session_to_close() {
    if proxied() {
        return;
    }
    // A close that finishes: the old socket ends and one new one opens. The
    // order of the two is not asserted here: the mock records each socket's
    // times in its own task, which under load may see the old one end late.
    // The unit test `resume_waits_for_the_close_before_starting` and the
    // second half below check the order on the client's side.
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
    wait_slow("online again", || {
        rec.seen.lock().unwrap().states[from..].iter().any(online)
    });
    mock.wait_ddp_end(0);
    let spans = mock.ddp_spans();
    assert_eq!(spans.len(), 2, "{spans:?}");
    assert_eq!(join_within(suspending), Ok(()));
    assert!(online(&account.state()));

    // A close that hangs: the new session waits until it is given up.
    if !writer_can_be_stuck() {
        return;
    }
    let logs = logs();
    let (_one_at_a_time, s, big) = big_room_setup("life-wait-stuck");
    let sid = s.account.server_id();
    let _room = stuck_writer(&s, &big);
    let rk = s.rk.clone();
    let suspending = std::thread::spawn(move || suspend(&rk));
    s.rec.wait_state("suspended", suspended);
    let from = seen(&s.rec);
    s.rk.resume();
    wait_slow("the second connection", || s.mock.ddp_connections() >= 2);
    // Logged before the close counts as done, so before the new session
    // could start (only what was logged before this point counts); never
    // twice.
    let timed_out = log_count(&logs, &sid, CLOSE_TIMED_OUT);
    if close_surely_hangs() {
        assert_eq!(timed_out, 1);
    } else {
        assert!(timed_out <= 1, "{timed_out}");
    }
    assert_eq!(join_within(suspending), Ok(()));
    wait_slow("online again", || {
        s.rec.seen.lock().unwrap().states[from..].iter().any(online)
    });
    s.mock.kill();
}

/// Polls `cond` until it holds, at most 30 s: on a slow or loaded machine
/// the 8 MiB room of [`big_room_setup`] takes longer than [`WAIT`].
fn wait_slow(what: &str, cond: impl Fn() -> bool) {
    let deadline = Instant::now() + 3 * WAIT;
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn resume_without_suspend_reconnects_live_sessions() {
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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

#[test]
fn late_sync_result_after_suspend_is_dropped() {
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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

#[test]
fn login_finishing_while_suspended_starts_no_session() {
    if proxied() {
        return;
    }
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

#[test]
fn reconnect_and_network_change_do_nothing_while_suspended() {
    if proxied() {
        return;
    }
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

#[test]
fn network_change_restarts_a_backing_off_start_and_a_waiting_sync_retry() {
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
