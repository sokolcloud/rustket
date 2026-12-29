//! Restoring a saved account at start from its stored token: signing in
//! again, a signed-out or missing token, a secret store that cannot be read
//! yet, a token the server rejects. Each test runs two `Rustket` objects over
//! the same directories and the same host store, the first dropped before
//! the second starts.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::time::Duration;

use rustket_core::ServerId;
use rustket_core::secrets::secret_key;
use rustket_ffi::{
    Account, AccountNotice, AccountPhase, AccountSnapshot, Connection, FfiError, HostDirs,
    LoginOptions, LoginOutcome, PushStatus, PushTokenKind, Rustket, SecretsBackend,
    SignedOutReason,
};
use serde_json::json;
use support::account::*;
use support::mock_rc::{Gate, MockRc, Reply, TOKEN, UID, WAIT};
use support::{block_on_foreign, dirs};

/// The debug line of a token read that found the store unavailable.
const UNREADABLE: &str = "the stored token cannot be read yet";

fn config(dirs: &HostDirs) -> Option<rustket_core::AppConfig> {
    rustket_core::AppConfig::load(Path::new(&dirs.config_dir)).ok()
}

/// Adds the mock server on new directories with secrets in `store`, signs in,
/// runs `then`, waits until the config holds the server as `saved` wants it and drops
/// the `Rustket`. Returns the directories and the server id.
fn first_run(
    mock: &MockRc,
    name: &str,
    store: &Arc<HostStore>,
    then: impl FnOnce(&Arc<Account>, &Recorder),
    saved: impl Fn(&rustket_core::AppConfig, &ServerId) -> bool,
) -> (HostDirs, String) {
    let (rk, account, dirs) = account_with_store(mock, name, store);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let sid = account.server_id();
    wait_until("the stored token", || {
        store.entries().contains_key(&token_entry(&sid))
    });
    then(&account, &rec);
    let id = ServerId(sid.clone());
    wait_until("the saved config", || {
        config(&dirs).is_some_and(|c| c.server(&id).is_some() && saved(&c, &id))
    });
    drop((rk, account));
    (dirs, sid)
}

/// [`first_run`] without anything more.
fn signed_in_before(mock: &MockRc, name: &str, store: &Arc<HostStore>) -> (HostDirs, String) {
    first_run(
        mock,
        name,
        store,
        |_, _| {},
        |c, id| c.server(id).and_then(|e| e.user_id.as_deref()) == Some(UID),
    )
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

fn status(rk: &Arc<Rustket>) -> SecretsBackend {
    let rk = rk.clone();
    block_on_foreign(async move { rk.secrets_status().await })
        .unwrap()
        .backend
}

fn phase(p: AccountPhase) -> impl Fn(&AccountSnapshot) -> bool {
    move |s| s.phase == p
}

fn options_loaded(s: &AccountSnapshot) -> bool {
    s.phase == (AccountPhase::SignedOut { reason: None })
        && s.login.as_ref().is_some_and(|l| l.options.is_some())
}

fn logins(mock: &MockRc) -> usize {
    mock.requests_to("POST", "/api/v1/login").len()
}

fn reload_options(account: &Arc<Account>) -> Result<LoginOptions, FfiError> {
    let a = account.clone();
    block_on_foreign(async move { a.reload_login_options().await })
}

/// No log line (the sink is at trace level) and nothing `rec` saw holds the
/// token.
fn assert_token_hidden(logs: &Logs, rec: &Recorder) {
    let logged = logs.flushed();
    let seen = rec.seen.lock().unwrap();
    let outputs = seen
        .states
        .iter()
        .map(|s| format!("{s:?}"))
        .chain(seen.lists.iter().map(|l| format!("{l:?}")))
        .chain(seen.notices.iter().map(|n| format!("{n:?}")))
        .chain(logged);
    for out in outputs {
        assert!(!out.contains(TOKEN), "token in {out}");
    }
}

#[test]
fn restart_restores_signed_in_account() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (dirs, sid) = signed_in_before(&mock, "restore", &store);
    let (logins_before, connections) = (logins(&mock), mock.ddp_connections());
    let (rk, account, rec) = second_run(&dirs, &store);
    assert_eq!(account.server_id(), sid);
    rec.wait_state("online", online);
    rec.wait_list("a room list", |l| !l.sections.is_empty());
    assert_eq!(logins(&mock), logins_before, "a password login");
    assert_eq!(mock.ddp_connections(), connections + 1);
    assert!(rk.accounts()[0].signed_in);
    assert!(account.info().signed_in);
    assert_eq!(account.state().login, None);
    assert!(account.state().me.is_some_and(|m| m.user_id == UID));
}

/// The server rejected the token before the restart and the store could not
/// delete it: the user is forgotten and the token's deletion stays pending,
/// so the token still in the store is not used.
#[test]
fn signed_out_account_is_not_restored() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    store.fail_delete.store(true, Ordering::SeqCst);
    let (dirs, sid) = first_run(
        &mock,
        "restore-signed-out",
        &store,
        |_, rec| {
            mock.accept_token(false);
            mock.kill();
            rec.wait_state(
                "signed out",
                phase(AccountPhase::SignedOut {
                    reason: Some(SignedOutReason::SessionExpired),
                }),
            );
        },
        |c, id| {
            c.is_secret_deletion_pending(&secret_key(id, UID))
                && c.server(id).is_some_and(|e| e.user_id.is_none())
        },
    );
    // The token would be accepted again.
    mock.accept_token(true);
    assert!(store.entries().contains_key(&token_entry(&sid)));
    let (gets, connections) = (
        store.token_gets.load(Ordering::SeqCst),
        mock.ddp_connections(),
    );
    let (_rk, account, rec) = second_run(&dirs, &store);
    rec.wait_state("the login options", options_loaded);
    assert!(!account.info().signed_in);
    assert_eq!(mock.ddp_connections(), connections, "a session opened");
    assert_eq!(
        store.token_gets.load(Ordering::SeqCst),
        gets,
        "a token read"
    );
}

/// A saved user whose token is marked for deletion (an earlier build kept
/// the user on signing out) is not restored, though the token is still in
/// the store: no token read, no session, the login.
#[test]
fn saved_user_with_pending_deletion_is_not_restored() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (dirs, sid) = signed_in_before(&mock, "restore-marked", &store);
    let id = ServerId(sid.clone());
    let mut c = config(&dirs).unwrap();
    assert!(c.mark_secret_deletion(&secret_key(&id, UID)));
    c.save(Path::new(&dirs.config_dir)).unwrap();
    // The purge at start cannot delete the token.
    store.fail_delete.store(true, Ordering::SeqCst);
    assert!(store.entries().contains_key(&token_entry(&sid)));
    let (gets, connections) = (
        store.token_gets.load(Ordering::SeqCst),
        mock.ddp_connections(),
    );
    let (_rk, account, rec) = second_run(&dirs, &store);
    rec.wait_state("the login options", options_loaded);
    assert!(!account.info().signed_in);
    assert!(store.entries().contains_key(&token_entry(&sid)));
    assert_eq!(mock.ddp_connections(), connections, "a session opened");
    assert_eq!(
        store.token_gets.load(Ordering::SeqCst),
        gets,
        "a token read"
    );
    assert!(
        !rec.seen
            .lock()
            .unwrap()
            .states
            .iter()
            .any(|s| s.phase == AccountPhase::Restoring),
        "the account restored"
    );
}

#[test]
fn missing_token_shows_login() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (dirs, _sid) = signed_in_before(&mock, "restore-missing", &store);
    store.map.lock().unwrap().clear();
    let (gets, connections) = (
        store.token_gets.load(Ordering::SeqCst),
        mock.ddp_connections(),
    );
    let (_rk, account, rec) = second_run(&dirs, &store);
    rec.wait_state("the login options", options_loaded);
    assert!(!account.info().signed_in);
    assert_eq!(mock.ddp_connections(), connections, "a session opened");
    assert_eq!(store.token_gets.load(Ordering::SeqCst), gets + 1);
}

/// The store fails its probe at start (iOS before the first unlock): the
/// account waits, and signs in once `secrets_status` finds the store.
#[test]
fn unavailable_store_waits_then_signs_in() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (dirs, _sid) = signed_in_before(&mock, "restore-unavailable", &store);
    store.unavailable.store(true, Ordering::SeqCst);
    let connections = mock.ddp_connections();
    let (rk, account, rec) = second_run(&dirs, &store);
    rec.wait_state("waiting", phase(AccountPhase::WaitingForSecrets));
    assert_eq!(status(&rk), SecretsBackend::Memory);
    assert_eq!(account.state().phase, AccountPhase::WaitingForSecrets);
    assert!(!account.info().signed_in);
    assert_eq!(mock.ddp_connections(), connections);
    store.unavailable.store(false, Ordering::SeqCst);
    assert_eq!(status(&rk), SecretsBackend::Platform);
    rec.wait_state("online", online);
    assert!(account.info().signed_in);
}

/// The caller of `secrets_status` stops waiting (Kotlin cancellation) while
/// the store's probe runs: the call completes anyway, and the waiting
/// account signs in with no further call.
#[test]
fn cancelled_secrets_status_still_wakes_waiting_accounts() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (dirs, _sid) = signed_in_before(&mock, "restore-status-cancelled", &store);
    store.unavailable.store(true, Ordering::SeqCst);
    let (rk, account, rec) = second_run(&dirs, &store);
    rec.wait_state("waiting", phase(AccountPhase::WaitingForSecrets));
    store.unavailable.store(false, Ordering::SeqCst);
    let (entered_tx, entered) = channel();
    let (release, release_rx) = channel();
    *store.set_gate.lock().unwrap() = Some((entered_tx, release_rx));
    let r = rk.clone();
    let caller = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(async move {
                let mut fut = Box::pin(async move { r.secrets_status().await });
                std::future::poll_fn(|cx| {
                    assert!(fut.as_mut().poll(cx).is_pending());
                    std::task::Poll::Ready(())
                })
                .await;
                // The probe writes its entry: drop the call there.
                entered.recv_timeout(WAIT).expect("the probe did not start");
            });
    });
    join_within(caller);
    release.send(()).unwrap();
    rec.wait_state("online", online);
    assert!(account.info().signed_in);
}

/// A push token given and cleared again before the stored login could be
/// read: an earlier process may have registered it under that login, so the
/// first session removes it, once. So does the session of a sign-in by hand
/// as the same user meanwhile. Seen red with a plain `reset_workspace` in
/// `sign_in` and in `logged_in`, and with `unsure` false at first.
#[test]
fn a_push_token_cleared_before_the_restore_is_removed() {
    push_token_cleared_before("restore-push", false);
    push_token_cleared_before("restore-push-by-hand", true);
}

fn push_token_cleared_before(name: &str, by_hand: bool) {
    const PUSH_TOKEN: &str = "/api/v1/push.token";
    let mock = MockRc::start();
    mock.route(
        "DELETE",
        PUSH_TOKEN,
        Reply::json(200, json!({"success": true})),
    );
    let store = Arc::new(HostStore::default());
    let (dirs, _) = signed_in_before(&mock, name, &store);
    store.fail_token_get.store(true, Ordering::SeqCst);
    let (rk, account, rec) = second_run(&dirs, &store);
    rec.wait_state("waiting", phase(AccountPhase::WaitingForSecrets));
    let r = rk.clone();
    block_on_foreign(async move {
        r.set_push_token(PushTokenKind::Fcm, "tok-a".into(), "app".into())
            .await
            .unwrap();
        r.clear_push_token().await;
    });
    assert_eq!(account.state().push.status, PushStatus::NoToken);
    assert!(mock.requests_to("DELETE", PUSH_TOKEN).is_empty());
    if by_hand {
        // The options are not loaded while waiting.
        let a = account.clone();
        block_on_foreign(async move { a.reload_login_options().await }).unwrap();
        assert_eq!(login(&account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
    } else {
        store.fail_token_get.store(false, Ordering::SeqCst);
        assert_eq!(status(&rk), SecretsBackend::Platform);
    }
    rec.wait_state("online", online);
    let sent = mock.wait_request(|r| r.is("DELETE", PUSH_TOKEN));
    assert_eq!(sent.json(), json!({"token": "tok-a"}));
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(mock.requests_to("DELETE", PUSH_TOKEN).len(), 1);
    assert!(mock.requests_to("POST", PUSH_TOKEN).is_empty());
}

/// The store passes its probe but the token read fails (a busy keystore).
#[test]
fn unreadable_token_waits_then_signs_in() {
    let logs = logs();
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (dirs, sid) = signed_in_before(&mock, "restore-unreadable", &store);
    store.fail_token_get.store(true, Ordering::SeqCst);
    let (rk, account, rec) = second_run(&dirs, &store);
    rec.wait_state("waiting", phase(AccountPhase::WaitingForSecrets));
    // Still failing: the account reads again and keeps waiting.
    let gets = store.token_gets.load(Ordering::SeqCst);
    let failed = log_count(&logs, &sid, UNREADABLE);
    assert_eq!(status(&rk), SecretsBackend::Platform);
    wait_until("the second read failed", || {
        log_count(&logs, &sid, UNREADABLE) == failed + 1
    });
    assert_eq!(store.token_gets.load(Ordering::SeqCst), gets + 1);
    assert_eq!(account.state().phase, AccountPhase::WaitingForSecrets);
    store.fail_token_get.store(false, Ordering::SeqCst);
    assert_eq!(status(&rk), SecretsBackend::Platform);
    rec.wait_state("online", online);
    assert!(account.info().signed_in);
}

#[test]
fn rejected_token_signs_out() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (dirs, _sid) = signed_in_before(&mock, "restore-rejected", &store);
    mock.accept_token(false);
    // The read waits until the observer is set, so it sees the notice.
    let (entered_tx, entered) = channel();
    let (release, release_rx) = channel();
    *store.get_gate.lock().unwrap() = Some((entered_tx, release_rx));
    let (_rk, account, rec) = second_run(&dirs, &store);
    entered.recv_timeout(WAIT).unwrap();
    assert_eq!(account.state().phase, AccountPhase::Restoring);
    release.send(()).unwrap();
    let state = rec.wait_state(
        "signed out",
        phase(AccountPhase::SignedOut {
            reason: Some(SignedOutReason::Rejected),
        }),
    );
    assert_eq!(state.connection, Connection::Offline);
    rec.wait("the notice", |s| {
        s.notices
            .contains(&AccountNotice::SignedOut {
                reason: SignedOutReason::Rejected,
            })
            .then_some(())
    });
    assert!(!account.info().signed_in);
    rec.wait_state("the login options", |s| {
        s.login.as_ref().is_some_and(|l| l.options.is_some())
    });
}

/// The user signs in by hand while the account waits for its token; the
/// token read that lands afterwards is dropped.
#[test]
fn login_while_waiting_for_secrets_wins_over_a_late_token() {
    let logs = logs();
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (dirs, sid) = signed_in_before(&mock, "restore-manual", &store);
    store.fail_token_get.store(true, Ordering::SeqCst);
    let (rk, account, rec) = second_run(&dirs, &store);
    rec.wait_state("waiting", phase(AccountPhase::WaitingForSecrets));
    // The options are not loaded while waiting.
    let a = account.clone();
    let options = block_on_foreign(async move { a.reload_login_options().await }).unwrap();
    assert!(options.form);
    // A read starts and is held.
    let (entered_tx, entered) = channel();
    let (release, release_rx) = channel();
    *store.get_gate.lock().unwrap() = Some((entered_tx, release_rx));
    store.fail_token_get.store(false, Ordering::SeqCst);
    assert_eq!(status(&rk), SecretsBackend::Platform);
    entered.recv_timeout(WAIT).unwrap();
    assert_eq!(login(&account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
    rec.wait_state("online", online);
    let connections = mock.ddp_connections();
    release.send(()).unwrap();
    wait_log(&logs, &sid, "dropping a stale token read");
    assert!(online(&account.state()));
    assert_eq!(mock.ddp_connections(), connections, "a second session");
    assert_token_hidden(&logs, &rec);
}

/// `SecretsAvailable` arrives while a read runs: when that read finds the
/// store unavailable, the account reads once more.
#[test]
fn secrets_available_during_a_read_reads_again() {
    let logs = logs();
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (dirs, sid) = signed_in_before(&mock, "restore-again", &store);
    store.fail_token_get.store(true, Ordering::SeqCst);
    let (rk, account, rec) = second_run(&dirs, &store);
    rec.wait_state("waiting", phase(AccountPhase::WaitingForSecrets));
    let gets = store.token_gets.load(Ordering::SeqCst);
    let failed = log_count(&logs, &sid, UNREADABLE);
    let (entered_tx, entered) = channel();
    let (release, release_rx) = channel();
    *store.get_gate.lock().unwrap() = Some((entered_tx, release_rx));
    assert_eq!(status(&rk), SecretsBackend::Platform);
    entered.recv_timeout(WAIT).unwrap();
    // During the read, which then fails.
    assert_eq!(status(&rk), SecretsBackend::Platform);
    release.send(()).unwrap();
    wait_until("the read again", || {
        store.token_gets.load(Ordering::SeqCst) == gets + 2
    });
    // The read again failed too: the account still waits.
    wait_until("the read again failed", || {
        log_count(&logs, &sid, UNREADABLE) == failed + 2
    });
    assert_eq!(account.state().phase, AccountPhase::WaitingForSecrets);
    store.fail_token_get.store(false, Ordering::SeqCst);
    assert_eq!(status(&rk), SecretsBackend::Platform);
    rec.wait_state("online", online);
}

/// `SecretsAvailable` arrives while the first read (in `Restoring`) runs:
/// when that read finds the store unavailable, the account reads once more.
#[test]
fn secrets_available_during_the_first_read_reads_again() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (dirs, _sid) = signed_in_before(&mock, "restore-first-again", &store);
    store.fail_token_get.store(true, Ordering::SeqCst);
    let gets = store.token_gets.load(Ordering::SeqCst);
    let (entered_tx, entered) = channel();
    let (release, release_rx) = channel();
    *store.get_gate.lock().unwrap() = Some((entered_tx, release_rx));
    let (rk, account, rec) = second_run(&dirs, &store);
    entered.recv_timeout(WAIT).unwrap();
    assert_eq!(account.state().phase, AccountPhase::Restoring);
    // During the first read, which then fails.
    assert_eq!(status(&rk), SecretsBackend::Platform);
    release.send(()).unwrap();
    wait_until("the read again", || {
        store.token_gets.load(Ordering::SeqCst) == gets + 2
    });
    rec.wait_state("waiting", phase(AccountPhase::WaitingForSecrets));
    store.fail_token_get.store(false, Ordering::SeqCst);
    assert_eq!(status(&rk), SecretsBackend::Platform);
    rec.wait_state("online", online);
}

/// While the account waits for its token, `Account.reconnect()` asks the
/// secret store again (no `secrets_status` call): once it is usable, the
/// account signs in.
#[test]
fn reconnect_while_waiting_for_secrets_retries_the_store() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (dirs, _sid) = signed_in_before(&mock, "restore-reconnect", &store);
    store.unavailable.store(true, Ordering::SeqCst);
    let (_rk, account, rec) = second_run(&dirs, &store);
    rec.wait_state("waiting", phase(AccountPhase::WaitingForSecrets));
    store.unavailable.store(false, Ordering::SeqCst);
    account.reconnect();
    rec.wait_state("online", online);
    assert!(account.info().signed_in);
}

/// Two saved accounts wait for a store that failed its probe. The store
/// works again with no `secrets_status` call; signing in to the first by
/// hand writes its token, which finds the store usable: the second signs in
/// from its stored token.
#[test]
fn token_write_that_finds_the_store_wakes_waiting_accounts() {
    let mocks = [MockRc::start(), MockRc::start()];
    let store = Arc::new(HostStore::default());
    let dirs = dirs("restore-two");
    let rk = start_with_store(&dirs, &store);
    let mut sids = Vec::new();
    for mock in &mocks {
        let account = rk.add_server(probe(&rk, mock.url()).unwrap()).unwrap();
        let rec = Recorder::new();
        account.set_observer(Some(rec.clone()));
        sign_in(&account, &rec);
        let sid = account.server_id();
        wait_until("the stored token", || {
            store.entries().contains_key(&token_entry(&sid))
        });
        sids.push(sid);
    }
    wait_until("the saved config", || {
        config(&dirs).is_some_and(|c| {
            sids.iter().all(|sid| {
                c.server(&ServerId(sid.clone()))
                    .and_then(|e| e.user_id.as_deref())
                    == Some(UID)
            })
        })
    });
    drop(rk);

    store.unavailable.store(true, Ordering::SeqCst);
    let rk = start_with_store(&dirs, &store);
    let accounts: Vec<Arc<Account>> = sids
        .iter()
        .map(|s| rk.account(s.clone()).unwrap())
        .collect();
    for a in &accounts {
        wait_until("waiting", || {
            a.state().phase == AccountPhase::WaitingForSecrets
        });
    }
    let rec = Recorder::new();
    accounts[1].set_observer(Some(rec.clone()));
    store.unavailable.store(false, Ordering::SeqCst);
    assert!(reload_options(&accounts[0]).is_ok_and(|o| o.form));
    let logins_before = logins(&mocks[1]);
    assert_eq!(
        login(&accounts[0], "alice", "pw"),
        Ok(LoginOutcome::SignedIn)
    );
    rec.wait_state("online", online);
    assert_eq!(logins(&mocks[1]), logins_before, "a password login");
}

/// The stored token is read while a password login and a wait for the
/// options are in flight: both callers get `Cancelled`, the account signs in
/// from the token, and the login that succeeds afterwards is revoked.
#[test]
fn restored_token_cancels_a_login_in_flight() {
    let logs = logs();
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (dirs, _sid) = signed_in_before(&mock, "restore-cancels", &store);
    store.fail_token_get.store(true, Ordering::SeqCst);
    let (rk, account, rec) = second_run(&dirs, &store);
    rec.wait_state("waiting", phase(AccountPhase::WaitingForSecrets));
    assert!(reload_options(&account).is_ok_and(|o| o.form));
    let connections = mock.ddp_connections();
    let logouts = || mock.requests_to("POST", "/api/v1/logout").len();
    let logouts_before = logouts();

    // A password login, held at the server.
    let login_gate = Gate::new();
    mock.push_login(Reply::fixture(200, "login_success.json").held(&login_gate));
    let before = logins(&mock);
    let a = account.clone();
    let pending_login = std::thread::spawn(move || login(&a, "alice", "pw"));
    wait_until("the login request", || logins(&mock) == before + 1);
    // A wait for the options, held at the server.
    let info_gate = Gate::new();
    mock.route(
        "GET",
        "/api/info",
        Reply::fixture(200, "info.json").held(&info_gate),
    );
    let infos = || mock.requests_to("GET", "/api/info").len();
    let before = infos();
    let a = account.clone();
    let pending_options = std::thread::spawn(move || reload_options(&a));
    wait_until("the options request", || infos() == before + 1);

    store.fail_token_get.store(false, Ordering::SeqCst);
    assert_eq!(status(&rk), SecretsBackend::Platform);
    assert_eq!(join_within(pending_login), Err(FfiError::Cancelled));
    assert_eq!(join_within(pending_options), Err(FfiError::Cancelled));
    // The session asks `/api/info` too.
    info_gate.open();
    rec.wait_state("online", online);
    login_gate.open();
    wait_until("the late login revoked", || logouts() == logouts_before + 1);
    let logout = mock.requests_to("POST", "/api/v1/logout").pop().unwrap();
    assert_eq!(logout.header("x-auth-token"), Some(TOKEN));
    assert!(online(&account.state()));
    assert_eq!(mock.ddp_connections(), connections + 1, "sessions");
    assert_token_hidden(&logs, &rec);
}

/// Bounds a window in which nothing may be asked of the server.
const QUIET_WINDOW: Duration = Duration::from_millis(400);

/// The requests without a login: the login options' (a request of the first
/// run that arrives late carries its token).
fn anonymous(mock: &MockRc) -> usize {
    mock.requests()
        .iter()
        .filter(|r| r.header("x-auth-token").is_none())
        .count()
}

/// The fetches of the login options (each reads `/api/info` once).
fn option_fetches(mock: &MockRc) -> usize {
    mock.requests_to("GET", "/api/info")
        .iter()
        .filter(|r| r.header("x-auth-token").is_none())
        .count()
}

fn suspend(rk: &Arc<Rustket>) {
    let rk = rk.clone();
    block_on_foreign(async move { rk.suspend().await }).unwrap();
}

/// [`second_run`] in a process started for a push (`begin_suspended` before
/// `start`).
fn second_run_suspended(
    dirs: &HostDirs,
    store: &Arc<HostStore>,
) -> (Arc<Rustket>, Arc<Account>, Arc<Recorder>) {
    let rk = Rustket::with_host_secrets(dirs.clone(), store.clone()).unwrap();
    rk.begin_suspended();
    let r = rk.clone();
    block_on_foreign(async move { r.start().await }).unwrap();
    let sid = rk.accounts()[0].server_id.clone();
    let account = rk.account(sid).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    (rk, account, rec)
}

/// Directories whose config has the mock server and no user.
fn added_before(mock: &MockRc, name: &str, store: &Arc<HostStore>) -> HostDirs {
    let (rk, account, dirs) = account_with_store(mock, name, store);
    let id = ServerId(account.server_id());
    wait_until("the saved config", || {
        config(&dirs).is_some_and(|c| c.server(&id).is_some())
    });
    drop((rk, account));
    dirs
}

/// The suspended login screen: signed out, no options and no error.
fn blank_login(s: &AccountSnapshot) -> bool {
    s.phase == (AccountPhase::SignedOut { reason: None })
        && s.login
            .as_ref()
            .is_some_and(|l| l.options.is_none() && l.options_error.is_none())
}

/// The account of a run started suspended asks its server for nothing until
/// `resume`, which fetches the options once; with them in, the next return to
/// the foreground asks for nothing.
fn assert_options_wait_for_the_resume(
    mock: &MockRc,
    (rk, account, rec): &(Arc<Rustket>, Arc<Account>, Arc<Recorder>),
    before: usize,
) {
    wait_until("signed out", || blank_login(&account.state()));
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(anonymous(mock), before, "asked while suspended");
    assert!(blank_login(&account.state()), "{:?}", account.state());
    let fetches = option_fetches(mock);
    rk.resume();
    rec.wait_state("the login options", options_loaded);
    let asked = anonymous(mock);
    assert_eq!(option_fetches(mock), fetches + 1);
    suspend(rk);
    rk.resume();
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(option_fetches(mock), fetches + 1, "fetched again");
    assert_eq!(anonymous(mock), asked, "asked again");
}

/// A saved server without a user is not asked for its login options while
/// the app is suspended; the resume fetches them. Seen red with the
/// suspension check left out of `restore::start`, (no options after the
/// resume) with the fetch left out of `lifecycle::resume`, and (one more at
/// the second resume) with it made whether they are missing or not.
#[test]
fn a_suspended_start_asks_no_login_options_until_the_resume() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let dirs = added_before(&mock, "restore-suspended", &store);
    let before = anonymous(&mock);
    let run = second_run_suspended(&dirs, &store);
    assert_options_wait_for_the_resume(&mock, &run, before);
}

/// Likewise an account whose stored token is missing. Seen red with the
/// suspension check left out of `restore::show_login`.
#[test]
fn a_missing_token_asks_no_login_options_while_suspended() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (dirs, _sid) = signed_in_before(&mock, "restore-suspended-missing", &store);
    store.map.lock().unwrap().clear();
    let before = anonymous(&mock);
    let run = second_run_suspended(&dirs, &store);
    assert_options_wait_for_the_resume(&mock, &run, before);
}

/// Started in the foreground, the options are fetched at once, and an
/// account that restores its token asks for none, also when the resume comes
/// while the token is still being read. Seen red with `restore::start`
/// never fetching, and with `lifecycle::resume` fetching in every phase that
/// is not signed in.
#[test]
fn the_options_are_fetched_only_for_a_login_screen() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let dirs = added_before(&mock, "restore-foreground", &store);
    let (_rk, _account, rec) = second_run(&dirs, &store);
    rec.wait_state("the login options", options_loaded);

    let store = Arc::new(HostStore::default());
    let (dirs, _sid) = signed_in_before(&mock, "restore-resume-reading", &store);
    let before = anonymous(&mock);
    let (entered_tx, entered) = channel();
    let (release, release_rx) = channel();
    *store.get_gate.lock().unwrap() = Some((entered_tx, release_rx));
    let (rk, account, rec) = second_run_suspended(&dirs, &store);
    entered.recv_timeout(WAIT).unwrap();
    rk.resume();
    // Answered once the account has handled the resume, sent before it.
    let r = rk.clone();
    block_on_foreign(async move { r.clear_push_token().await });
    assert_eq!(account.state().phase, AccountPhase::Restoring);
    release.send(()).unwrap();
    rec.wait_state("online", online);
    assert_eq!(
        anonymous(&mock),
        before,
        "asked for a login screen's options"
    );
}

/// A fetch that failed is made again by the next resume. Seen red with
/// `lifecycle::resume` fetching only without an error.
#[test]
fn a_resume_repeats_a_failed_fetch_of_the_login_options() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let dirs = added_before(&mock, "restore-resume-failed", &store);
    let (rk, account, rec) = second_run_suspended(&dirs, &store);
    wait_until("signed out", || blank_login(&account.state()));
    mock.route("GET", "/api/info", Reply::json(500, json!({})));
    rk.resume();
    rec.wait_state("the failed fetch", |s| {
        s.login.as_ref().is_some_and(|l| l.options_error.is_some())
    });
    suspend(&rk);
    mock.route("GET", "/api/info", Reply::fixture(200, "info.json"));
    rk.resume();
    rec.wait_state("the login options", options_loaded);
}

/// A server that is down when the app starts is found by itself once it is up
/// again; until then the error stands. Seen red without the pause's fetch.
#[test]
fn a_server_that_comes_back_is_found_without_a_retry() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let dirs = added_before(&mock, "restore-back-again", &store);
    let before = option_fetches(&mock);
    mock.close();
    let (_rk, account, rec) = second_run(&dirs, &store);
    rec.wait_state("the failed fetch", options_failed);
    mock.reopen();
    rec.wait_state("the login options", options_loaded);
    assert!(!options_failed(&account.state()), "{:?}", account.state());
    assert_eq!(option_fetches(&mock), before + 1);
    let seen = rec.seen.lock().unwrap();
    let failed = seen.states.iter().position(options_failed).unwrap();
    assert!(
        seen.states[failed..]
            .iter()
            .all(|s| options_failed(s) != options_loaded(s)),
        "{:?}",
        seen.states
    );
}

/// A fetch still running from before the suspension may hang on a dead
/// socket: the resume fetches again, and on a server that never answers two
/// fetches at most (the oldest and the newest) are open however often the
/// app returns. The newest one's success ends the oldest. Seen red with the
/// resume leaving a running fetch alone, with the fetch between not aborted,
/// and with the oldest left running after the success.
#[test]
fn a_resume_does_not_wait_for_a_fetch_from_before_the_suspension() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let dirs = added_before(&mock, "restore-resume-hung", &store);
    let before = option_fetches(&mock);
    mock.route("GET", "/api/info", Reply::hang());
    let (rk, _account, rec) = second_run(&dirs, &store);
    wait_until("the first fetch", || option_fetches(&mock) == before + 1);
    for returns in 1..=4 {
        suspend(&rk);
        rk.resume();
        wait_until("the resume's fetch", || {
            option_fetches(&mock) == before + 1 + returns
        });
        // All but the first and the newest are closed.
        wait_until("the fetch between closed", || {
            mock.abandoned() == returns - 1
        });
    }
    suspend(&rk);
    mock.route("GET", "/api/info", Reply::fixture(200, "info.json"));
    rk.resume();
    rec.wait_state("the login options", options_loaded);
    assert_eq!(option_fetches(&mock), before + 6);
    wait_until("the hung fetches closed", || mock.abandoned() == 5);
}

/// On a slow server the first fetch fills the login screen and answers a
/// waiting caller however often the app returns meanwhile, and the newest one
/// runs on: its options replace the first one's. Seen red with every resume
/// ending the running fetch, with the previous fetch kept instead of the
/// oldest, and with the first one's success ending the newest.
#[test]
fn a_slow_fetch_fills_the_login_screen_however_often_the_app_returns() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let dirs = added_before(&mock, "restore-resume-slow", &store);
    let before = option_fetches(&mock);
    let (first, newest) = (Gate::new(), Gate::new());
    let calls = AtomicUsize::new(0);
    let (g1, g2) = (first.clone(), newest.clone());
    let info = |version: &str| Reply::json(200, json!({"success": true, "version": version}));
    mock.route_fn("GET", "/api/info", move |_| {
        match calls.fetch_add(1, Ordering::SeqCst) {
            0 => info("8.1").held(&g1),
            3 => info("8.2").held(&g2),
            _ => Reply::hang(),
        }
    });
    let (rk, account, rec) = second_run(&dirs, &store);
    wait_until("the first fetch", || option_fetches(&mock) == before + 1);
    let a = account.clone();
    let reload = begun(async move { a.reload_login_options().await });
    for returns in 1..=3 {
        suspend(&rk);
        rk.resume();
        wait_until("the resume's fetch", || {
            option_fetches(&mock) == before + 1 + returns
        });
    }
    wait_until("the fetches between closed", || mock.abandoned() == 2);
    first.open();
    let options = join_within(reload);
    assert!(options.as_ref().is_ok_and(|o| o.form), "{options:?}");
    rec.wait_state("the first fetch's options", options_loaded);
    let version = || account.info().server_version;
    assert_eq!(version().as_deref(), Some("8.1"));
    newest.open();
    wait_until("the newest fetch's options", || {
        version().as_deref() == Some("8.2")
    });
    assert_eq!(option_fetches(&mock), before + 4);
}

/// `settings.public` with the password form off and LDAP on: not the
/// defaults of settings that are missing.
fn ldap_settings() -> Reply {
    let setting = |id: &str, value: bool| json!({"_id": id, "value": value});
    Reply::json(
        200,
        json!({"success": true, "settings": [
            setting("Accounts_ShowFormLogin", false),
            setting("LDAP_Enable", true),
        ]}),
    )
}

/// The options of [`ldap_settings`] are shown.
fn ldap_options(s: &AccountSnapshot) -> bool {
    options_of(s).is_some_and(|o| !o.form && o.ldap)
}

fn options_of(s: &AccountSnapshot) -> Option<&LoginOptions> {
    s.login.as_ref()?.options.as_ref()
}

fn options_failed(s: &AccountSnapshot) -> bool {
    s.login.as_ref().is_some_and(|l| l.options_error.is_some())
}

/// A run with two fetches of the options, the second one a resume's, each
/// held at `/api/info` until its gate opens; later ones are not held.
struct HeldFetches {
    rk: Arc<Rustket>,
    account: Arc<Account>,
    rec: Arc<Recorder>,
    oldest: Gate,
    newest: Gate,
    /// The fetches before the two.
    before: usize,
}

fn two_held_fetches(mock: &MockRc, name: &str) -> HeldFetches {
    let store = Arc::new(HostStore::default());
    let dirs = added_before(mock, name, &store);
    let before = option_fetches(mock);
    let (oldest, newest) = (Gate::new(), Gate::new());
    let (g1, g2) = (oldest.clone(), newest.clone());
    let calls = AtomicUsize::new(0);
    mock.route_fn("GET", "/api/info", move |_| {
        let info = Reply::fixture(200, "info.json");
        match calls.fetch_add(1, Ordering::SeqCst) {
            0 => info.held(&g1),
            1 => info.held(&g2),
            _ => info,
        }
    });
    let (rk, account, rec) = second_run(&dirs, &store);
    wait_until("the first fetch", || option_fetches(mock) == before + 1);
    suspend(&rk);
    rk.resume();
    wait_until("the resume's fetch", || option_fetches(mock) == before + 2);
    HeldFetches {
        rk,
        account,
        rec,
        oldest,
        newest,
        before,
    }
}

/// The newest fetch loses its connection after `/api/info`: the options of
/// the oldest one stay on the screen with the error beside them, and a retry
/// and the next return fetch again. Seen red with `fetch_meta` replacing the
/// lost half by the defaults (the form on, LDAP off, no error).
#[test]
fn a_half_failed_newest_fetch_keeps_the_oldest_ones_options_beside_its_error() {
    let mock = MockRc::start();
    mock.route("GET", "/api/v1/settings.public", ldap_settings());
    let HeldFetches {
        rk,
        account,
        rec,
        oldest,
        newest,
        before,
    } = two_held_fetches(&mock, "restore-half-newest");
    oldest.open();
    rec.wait_state("the oldest fetch's options", ldap_options);
    assert!(!options_failed(&account.state()), "{:?}", account.state());

    mock.route("GET", "/api/v1/settings.public", Reply::cut());
    newest.open();
    rec.wait_state("the newest fetch's error", options_failed);
    assert!(ldap_options(&account.state()), "{:?}", account.state());

    let retried = reload_options(&account);
    assert!(
        matches!(retried, Err(FfiError::Network { .. })),
        "{retried:?}"
    );
    assert_eq!(option_fetches(&mock), before + 3);
    let state = account.state();
    assert!(ldap_options(&state) && options_failed(&state), "{state:?}");

    suspend(&rk);
    mock.route("GET", "/api/v1/settings.public", ldap_settings());
    rk.resume();
    wait_until("the error gone", || !options_failed(&account.state()));
    assert!(ldap_options(&account.state()), "{:?}", account.state());
    assert_eq!(option_fetches(&mock), before + 4);
}

/// The oldest fetch loses its connection after `/api/info`: the screen stays
/// empty, without an error, until the newest one answers. Seen red with
/// `fetch_meta` replacing the lost half by the defaults (shown as options).
#[test]
fn a_half_failed_oldest_fetch_leaves_the_login_screen_to_the_newest() {
    let mock = MockRc::start();
    let settings = || mock.requests_to("GET", "/api/v1/settings.public").len();
    let HeldFetches {
        rk: _rk,
        account,
        rec,
        oldest,
        newest,
        before,
    } = two_held_fetches(&mock, "restore-half-oldest");
    mock.route("GET", "/api/v1/settings.public", Reply::cut());
    let asked = settings();
    oldest.open();
    wait_until("the settings' request", || settings() == asked + 1);
    std::thread::sleep(QUIET_WINDOW);
    assert!(blank_login(&account.state()), "{:?}", account.state());

    mock.route("GET", "/api/v1/settings.public", ldap_settings());
    newest.open();
    rec.wait_state("the newest fetch's options", ldap_options);
    assert_eq!(option_fetches(&mock), before + 2);
    let seen = rec.seen.lock().unwrap();
    assert!(!seen.states.iter().any(options_failed), "{:?}", seen.states);
    assert!(
        seen.states
            .iter()
            .all(|s| options_of(s).is_none() || ldap_options(s)),
        "{:?}",
        seen.states
    );
}

/// A caller waiting for the options stays when a resume starts another
/// fetch, and gets that one's answer when it comes first. Seen red with the
/// new fetch answering the waiting callers `Cancelled`.
#[test]
fn a_caller_waiting_for_the_options_gets_the_newer_fetchs_answer() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let dirs = added_before(&mock, "restore-resume-waiter", &store);
    let before = option_fetches(&mock);
    mock.route("GET", "/api/info", Reply::hang());
    let (rk, account, _rec) = second_run(&dirs, &store);
    wait_until("the first fetch", || option_fetches(&mock) == before + 1);
    let a = account.clone();
    let reload = begun(async move { a.reload_login_options().await });
    suspend(&rk);
    // It joined the running fetch.
    assert_eq!(option_fetches(&mock), before + 1);
    mock.route("GET", "/api/info", Reply::fixture(200, "info.json"));
    rk.resume();
    let options = join_within(reload);
    assert!(options.as_ref().is_ok_and(|o| o.form), "{options:?}");
    assert!(options_loaded(&account.state()), "{:?}", account.state());
    assert_eq!(option_fetches(&mock), before + 2);
    wait_until("the older fetch closed", || mock.abandoned() == 1);
}

/// The host's own request for the options is served while suspended. Seen
/// red with the suspension check moved into `login::reload_options`.
#[test]
fn a_host_reload_of_the_login_options_works_while_suspended() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let dirs = added_before(&mock, "restore-suspended-reload", &store);
    let (_rk, account, _rec) = second_run_suspended(&dirs, &store);
    wait_until("signed out", || blank_login(&account.state()));
    let a = account.clone();
    let reload = begun(async move { a.reload_login_options().await });
    assert!(join_within(reload).is_ok());
    assert!(options_loaded(&account.state()), "{:?}", account.state());
}
