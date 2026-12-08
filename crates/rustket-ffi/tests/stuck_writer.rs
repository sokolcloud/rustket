//! `Rustket.suspend` and `Rustket.resume` with a session whose close hangs
//! behind a DDP writer blocked on a full socket, against the mock server of
//! `support/mock_rc.rs`. A test binary of its own: its 8 MiB frames hold the
//! shared runtime's workers for seconds in a debug build, which slowed every
//! other test of `lifecycle.rs` when they ran there.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rustket_ffi::{AccountPhase, AccountSnapshot, Connection, FfiError, Rustket, SyncStatus};
use support::account::*;
use support::mock_rc::{UNREAD_PEEK, WAIT};
use support::proxied;
use support::rooms::*;

fn suspend(rk: &Arc<Rustket>) -> Result<(), FfiError> {
    let rk = rk.clone();
    call("suspend", async move { rk.suspend().await })
}

fn suspended(s: &AccountSnapshot) -> bool {
    s.phase == AccountPhase::Suspended
        && s.connection == Connection::Offline
        && s.sync == SyncStatus::Idle
}

/// The close of a dropped session that timed out (`session::stop`).
const CLOSE_TIMED_OUT: &str = "closing a dropped session timed out";

/// `suspend` stopped waiting for a close at its deadline
/// (`lifecycle::suspend_all`).
const STILL_CLOSING: &str = "a session was still closing when the app was suspended";

/// Whether [`stuck_writer`] can block the client's DDP writer here. It
/// needs loopback socket buffers smaller than its 8 MiB frame. Measured on
/// Linux only: macOS passed in CI with the earlier way to fill the socket
/// (`sub` frames of a room whose id was 8 MiB, refused since the protocol
/// bounds ids at 255 bytes), and is off until CI has shown this one there.
/// Windows takes such frames in, so the close never hangs there (both
/// Windows jobs failed in CI). The code under test has nothing specific to
/// a system.
fn writer_can_be_stuck() -> bool {
    cfg!(target_os = "linux")
}

/// Whether the close behind [`stuck_writer`] is sure to hang until it is
/// given up. On Linux the blocked write stays blocked. On macOS it nearly
/// always does, but in one CI run (2026-12-02) the timeout's line never
/// came. [`stuck_writer`] now waits until the writer is blocked, which was
/// not checked then; what is left is a blocked write that fails instead of
/// blocking, after which the connection closes without the timeout. Whether
/// macOS does that is not known, so there the tests also accept a failed
/// write (meteor-ddp's `websocket write failed` line).
fn close_surely_hangs() -> bool {
    cfg!(target_os = "linux")
}

/// The `ping` id the client echoes in [`stuck_writer`]: far more than the
/// loopback socket buffers of Linux take in from a reader that stopped.
const STUCK_PING_ID: usize = 8 << 20;

/// The mock with the test rooms, signed in; first a guard that keeps the
/// other test of this binary waiting (bind it first, so that it is dropped
/// last): in a debug build each holds the shared runtime's workers for
/// seconds with its 8 MiB frames. Their background work (the frames still
/// queued once the mock is gone) may still overlap.
fn stuck_setup(name: &str) -> (MutexGuard<'static, ()>, Setup) {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let guard = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    (guard, setup(name))
}

/// The mock sends a `ping` whose id is [`STUCK_PING_ID`] bytes and stops
/// reading: the client's DDP writer blocks on the full socket in the `pong`
/// that echoes it, and a close waits behind it until it is given up.
/// Returns once the writer is in that frame (bytes of it wait unread), so
/// that a close sent then queues behind it.
fn stuck_writer(s: &Setup) {
    s.mock.ping_then_freeze(STUCK_PING_ID);
    wait_slow("the writer in a frame never read", || {
        s.mock.unread_ddp_bytes(0) >= UNREAD_PEEK
    });
}

/// Polls `cond` until it holds, at most 30 s: on a slow or loaded machine
/// the 8 MiB frames of [`stuck_writer`] take longer than [`WAIT`].
fn wait_slow(what: &str, cond: impl Fn() -> bool) {
    let deadline = Instant::now() + 3 * WAIT;
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// `suspend` returns while the close still hangs behind the blocked write:
/// by one of its own limits, which a slow machine only reaches later.
#[test]
fn suspend_closes_within_timeout_when_socket_stuck() {
    if proxied() || !writer_can_be_stuck() {
        return;
    }
    // The trace-level sink, installed before the account starts.
    let _ = logs();
    let (_one_at_a_time, s) = stuck_setup("stuck-suspend");
    // Seen from here: the other test of this binary ran before this one
    // took the guard (its stuck writer's failed write names no server).
    let logs = logs();
    let sid = s.account.server_id();
    stuck_writer(&s);
    assert_eq!(suspend(&s.rk), Ok(()));
    // It returned through a limit of its own, not because the write ended:
    // the close was given up after `CLOSE_TIMEOUT`, or `suspend` stopped
    // waiting at its deadline. Either line is logged before it returns. How
    // long the limits are is pinned by the unit test
    // `suspend_limits_fit_the_bound` (`src/account/lifecycle.rs`).
    let server = format!("server={sid}");
    let lines = logs.flushed_since_start();
    let limited = lines
        .iter()
        .any(|l| l.contains(&server) && (l.contains(CLOSE_TIMED_OUT) || l.contains(STILL_CLOSING)));
    let write_failed = lines
        .iter()
        .filter(|l| l.contains("websocket write failed"))
        .count();
    if close_surely_hangs() {
        assert!(limited, "suspend returned before either limit");
        // The close did hang: it was given up after its timeout.
        wait_log(&logs, &sid, CLOSE_TIMED_OUT);
    } else {
        assert!(
            limited || write_failed > 0,
            "suspend returned before either limit, and no write failed"
        );
    }
    let state = s.account.state();
    assert!(suspended(&state), "{state:?}");
    assert!(s.account.info().signed_in);
    assert!(s.rk.accounts()[0].signed_in);
    s.mock.kill();
}

/// A close that hangs: the session the resume starts waits until the close
/// is given up. The close that finishes is `lifecycle.rs`'s
/// `resume_waits_for_the_old_session_to_close`.
#[test]
fn resume_waits_for_a_close_that_hangs() {
    if proxied() || !writer_can_be_stuck() {
        return;
    }
    let logs = logs();
    let (_one_at_a_time, s) = stuck_setup("stuck-resume");
    let sid = s.account.server_id();
    stuck_writer(&s);
    let rk = s.rk.clone();
    let suspending = std::thread::spawn(move || suspend(&rk));
    s.rec.wait_state("suspended", suspended);
    let from = s.rec.seen.lock().unwrap().states.len();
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
