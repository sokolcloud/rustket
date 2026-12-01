//! Restoring a saved account at start from its stored token: signing in
//! again, a signed-out or missing token, a secret store that cannot be read
//! yet, a token the server rejects. Each test runs two `Rustket` objects over
//! the same directories and the same host store, the first dropped before
//! the second starts.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::channel;

use rustket_core::ServerId;
use rustket_core::secrets::secret_key;
use rustket_ffi::{
    Account, AccountNotice, AccountPhase, AccountSnapshot, Connection, FfiError, HostDirs,
    LoginOptions, LoginOutcome, Rustket, SecretsBackend, SignedOutReason,
};
use support::account::*;
use support::mock_rc::{Gate, MockRc, Reply, TOKEN, UID, WAIT};
use support::{block_on_foreign, dirs, proxied};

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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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

/// The store passes its probe but the token read fails (a busy keystore).
#[test]
fn unreadable_token_waits_then_signs_in() {
    if proxied() {
        return;
    }
    let logs = logs();
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (dirs, sid) = signed_in_before(&mock, "restore-unreadable", &store);
    store.fail_token_get.store(true, Ordering::SeqCst);
    let (rk, account, rec) = second_run(&dirs, &store);
    rec.wait_state("waiting", phase(AccountPhase::WaitingForSecrets));
    // Still failing: the account reads again and keeps waiting.
    let gets = store.token_gets.load(Ordering::SeqCst);
    logs.flushed();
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
    let logs = logs();
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (dirs, sid) = signed_in_before(&mock, "restore-again", &store);
    store.fail_token_get.store(true, Ordering::SeqCst);
    let (rk, account, rec) = second_run(&dirs, &store);
    rec.wait_state("waiting", phase(AccountPhase::WaitingForSecrets));
    let gets = store.token_gets.load(Ordering::SeqCst);
    logs.flushed();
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
