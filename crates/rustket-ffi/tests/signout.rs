//! Signing out on request (`Account.logout`), the purge of the secrets of
//! signed-out accounts, and removing a server (`Rustket.remove_server`).

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::channel;

use rustket_core::accounts::account_secret_keys;
use rustket_core::config::TokenKind;
use rustket_core::{AppConfig, ServerId};
use rustket_ffi::{
    Account, AccountNotice, AccountPhase, AccountSnapshot, Connection, FfiError, HostDirs,
    LoginOutcome, Rustket, SecretsBackend, SignedOutReason,
};
use serde_json::json;
use support::account::*;
use support::mock_rc::{Gate, MockRc, Reply, TOKEN, UID, WAIT};
use support::{block_on_foreign, dirs, proxied};

fn config(dirs: &HostDirs) -> Option<AppConfig> {
    AppConfig::load(Path::new(&dirs.config_dir)).ok()
}

/// The keys of the account of `sid` (its token first) that `config` marks
/// for deletion.
fn marked(config: &AppConfig, sid: &str) -> Vec<String> {
    account_secret_keys(&ServerId(sid.to_owned()), UID)
        .into_iter()
        .filter(|k| config.is_secret_deletion_pending(k))
        .collect()
}

/// Waits until the saved config satisfies `pred`.
fn wait_config(dirs: &HostDirs, what: &str, pred: impl Fn(&AppConfig) -> bool) {
    wait_until(what, || config(dirs).is_some_and(|c| pred(&c)));
}

fn logout(account: &Arc<Account>, everywhere: bool) -> Result<(), FfiError> {
    let a = account.clone();
    block_on_foreign(async move { a.logout(everywhere).await })
}

fn remove(rk: &Arc<Rustket>, sid: &str) -> Result<(), FfiError> {
    let (rk, sid) = (rk.clone(), sid.to_owned());
    block_on_foreign(async move { rk.remove_server(sid).await })
}

fn status(rk: &Arc<Rustket>) -> SecretsBackend {
    let rk = rk.clone();
    block_on_foreign(async move { rk.secrets_status().await })
        .unwrap()
        .backend
}

fn logouts(mock: &MockRc) -> usize {
    mock.requests_to("POST", "/api/v1/logout").len()
}

fn infos(mock: &MockRc) -> usize {
    mock.requests_to("GET", "/api/info").len()
}

/// DDP sockets that ended so far.
fn closed(mock: &MockRc) -> usize {
    mock.ddp_frames()
        .iter()
        .filter(|(_, f)| f["msg"] == "closed")
        .count()
}

fn wait_closed(mock: &MockRc, before: usize) {
    wait_until("the session closed", || closed(mock) > before);
}

fn signed_out_plain(s: &AccountSnapshot) -> bool {
    s.phase == AccountPhase::SignedOut { reason: None }
}

fn has_token(store: &HostStore, sid: &str) -> bool {
    store
        .entries()
        .get(&token_entry(sid))
        .is_some_and(|v| v == TOKEN.as_bytes())
}

fn secrets_not_deleted(rec: &Recorder) -> AccountNotice {
    rec.wait("SecretsNotDeleted", |s| {
        s.notices
            .iter()
            .find(|n| matches!(n, AccountNotice::SecretsNotDeleted { .. }))
            .cloned()
    })
}

fn signed_out_notices(rec: &Recorder) -> usize {
    rec.seen
        .lock()
        .unwrap()
        .notices
        .iter()
        .filter(|n| matches!(n, AccountNotice::SignedOut { .. }))
        .count()
}

/// A started `Rustket` on new directories with secrets in `store`, the mock
/// server added and signed in, its token stored and the user saved.
fn signed_in(
    mock: &MockRc,
    name: &str,
    store: &Arc<HostStore>,
) -> (Arc<Rustket>, Arc<Account>, Arc<Recorder>, HostDirs, String) {
    let (rk, account, dirs) = account_with_store(mock, name, store);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let sid = account.server_id();
    wait_until("the stored token", || has_token(store, &sid));
    let id = ServerId(sid.clone());
    wait_config(&dirs, "the saved user", |c| {
        c.server(&id).and_then(|e| e.user_id.as_deref()) == Some(UID)
    });
    (rk, account, rec, dirs, sid)
}

/// A second `Rustket` on `dirs`, with an observer on its only account.
fn restart_with(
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

/// Started on `dirs` after a sign-out: the login, with no token read and no
/// session.
fn restart_shows_login(mock: &MockRc, dirs: &HostDirs, store: &Arc<HostStore>) {
    let (gets, connections) = (
        store.token_gets.load(Ordering::SeqCst),
        mock.ddp_connections(),
    );
    let (_rk, account, rec) = restart_with(dirs, store);
    rec.wait_state("the login options", |s| {
        signed_out_plain(s) && s.login.as_ref().is_some_and(|l| l.options.is_some())
    });
    assert!(!account.info().signed_in);
    assert_eq!(mock.ddp_connections(), connections, "a session opened");
    assert_eq!(
        store.token_gets.load(Ordering::SeqCst),
        gets,
        "a token read"
    );
}

#[test]
fn logout_revokes_and_purges() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (rk, account, rec, dirs, sid) = signed_in(&mock, "logout", &store);
    let (before, info_before, closed_before) = (logouts(&mock), infos(&mock), closed(&mock));

    assert_eq!(logout(&account, false), Ok(()));
    // The session revoked the token.
    assert_eq!(logouts(&mock), before + 1);
    let request = mock.requests_to("POST", "/api/v1/logout").pop().unwrap();
    assert_eq!(request.header("x-auth-token"), Some(TOKEN));
    wait_closed(&mock, closed_before);
    let state = account.state();
    assert!(signed_out_plain(&state), "{state:?}");
    assert_eq!(state.connection, Connection::Offline);
    assert_eq!(state.me, None);
    assert!(!account.info().signed_in);
    wait_until("the token deleted", || {
        !store.entries().contains_key(&token_entry(&sid))
    });
    // The user is forgotten with the marks.
    wait_config(&dirs, "the marks cleared", |c| {
        marked(c, &sid).is_empty()
            && c.server(&ServerId(sid.clone()))
                .is_some_and(|e| e.user_id.is_none())
    });
    wait_until("the login options fetched", || infos(&mock) > info_before);
    rec.wait_state("the login options", |s| {
        signed_out_plain(s) && s.login.as_ref().is_some_and(|l| l.options.is_some())
    });
    assert_eq!(signed_out_notices(&rec), 0, "a SignedOut notice");
    drop((rk, account));
    restart_shows_login(&mock, &dirs, &store);
}

#[test]
fn logout_answers_after_the_state_is_published() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (_rk, account, rec, _dirs, _sid) = signed_in(&mock, "logout-order", &store);
    let gate = Gate::new();
    mock.route(
        "POST",
        "/api/v1/logout",
        Reply::json(200, json!({"status": "success"})).held(&gate),
    );
    let before = logouts(&mock);
    let a = account.clone();
    let pending = std::thread::spawn(move || logout(&a, false));
    // Signed out locally while the server has not answered yet.
    rec.wait_state("signed out", signed_out_plain);
    wait_until("the revoke request", || logouts(&mock) == before + 1);
    assert!(signed_out_plain(&account.state()));
    assert!(!pending.is_finished(), "answered before the revoke");
    gate.open();
    assert_eq!(join_within(pending), Ok(()));
    assert!(signed_out_plain(&account.state()));
}

/// The session never comes up (the socket is never read): the token is
/// revoked over REST with the account's credentials.
#[test]
fn logout_without_a_session_revokes_over_rest() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "logout-rest");
    mock.stall(true);
    let connections = mock.ddp_connections();
    assert_eq!(login(&account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
    wait_until("the stalled socket", || {
        mock.ddp_connections() == connections + 1
    });
    assert_eq!(account.state().connection, Connection::Connecting);
    let before = logouts(&mock);
    assert_eq!(logout(&account, false), Ok(()));
    assert_eq!(logouts(&mock), before + 1);
    let request = mock.requests_to("POST", "/api/v1/logout").pop().unwrap();
    assert_eq!(request.header("x-auth-token"), Some(TOKEN));
    assert_eq!(request.header("x-user-id"), Some(UID));
    assert!(signed_out_plain(&account.state()));
}

/// Signs in on new directories, then marks the stored token as a personal
/// access token and restarts: the account restores from it.
fn restored_with_pat(
    mock: &MockRc,
    name: &str,
    store: &Arc<HostStore>,
) -> (Arc<Rustket>, Arc<Account>, Arc<Recorder>, HostDirs, String) {
    let (rk, account, _rec, dirs, sid) = signed_in(mock, name, store);
    drop((rk, account));
    let mut c = config(&dirs).unwrap();
    c.server_mut(&ServerId(sid.clone())).unwrap().token_kind = Some(TokenKind::Pat);
    c.save(Path::new(&dirs.config_dir)).unwrap();
    let (rk, account, rec) = restart_with(&dirs, store);
    rec.wait_state("online", online);
    (rk, account, rec, dirs, sid)
}

#[test]
fn logout_of_another_token_kind_only_forgets_it() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (_rk, account, _rec, _dirs, sid) = restored_with_pat(&mock, "logout-pat", &store);
    let (before, closed_before) = (logouts(&mock), closed(&mock));
    assert_eq!(logout(&account, false), Ok(()));
    // The session is closed, the token stays valid on the server.
    wait_closed(&mock, closed_before);
    assert_eq!(
        logouts(&mock),
        before,
        "a personal access token was revoked"
    );
    assert!(signed_out_plain(&account.state()));
    wait_until("the token deleted", || {
        !store.entries().contains_key(&token_entry(&sid))
    });

    // "Everywhere" revokes it.
    let store = Arc::new(HostStore::default());
    let (_rk, account, _rec, _dirs, _sid) = restored_with_pat(&mock, "logout-pat-all", &store);
    let before = logouts(&mock);
    assert_eq!(logout(&account, true), Ok(()));
    assert_eq!(logouts(&mock), before + 1);
    assert!(signed_out_plain(&account.state()));
}

#[test]
fn revoke_failure_is_returned_and_the_account_is_signed_out() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (_rk, account, _rec, dirs, sid) = signed_in(&mock, "logout-fails", &store);
    mock.route(
        "POST",
        "/api/v1/logout",
        Reply::json(500, json!({"success": false, "error": "logout broke"})),
    );
    let result = logout(&account, false);
    assert!(
        matches!(
            &result,
            Err(FfiError::Server { .. } | FfiError::Internal { .. })
        ),
        "{result:?}"
    );
    let state = account.state();
    assert!(signed_out_plain(&state), "{state:?}");
    assert!(!account.info().signed_in);
    wait_until("the token deleted", || {
        !store.entries().contains_key(&token_entry(&sid))
    });
    wait_config(&dirs, "the marks cleared", |c| marked(c, &sid).is_empty());
}

/// A token the server no longer knows is revoked already: no error.
#[test]
fn revoke_of_a_token_the_server_forgot_is_ok() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (_rk, account, _rec, _dirs, _sid) = signed_in(&mock, "logout-forgotten", &store);
    mock.route(
        "POST",
        "/api/v1/logout",
        Reply::fixture(401, "login_unauthorized.json"),
    );
    assert_eq!(logout(&account, false), Ok(()));
    assert_eq!(
        mock.requests_to("POST", "/api/v1/logout").len(),
        1,
        "the revoke was sent"
    );
    let state = account.state();
    assert!(signed_out_plain(&state), "{state:?}");
}

#[test]
fn logout_with_failing_store_keeps_pending_deletion() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (rk, account, rec, dirs, sid) = signed_in(&mock, "logout-store-fails", &store);
    store.fail_delete.store(true, Ordering::SeqCst);
    assert_eq!(logout(&account, false), Ok(()));
    let AccountNotice::SecretsNotDeleted { error } = secrets_not_deleted(&rec) else {
        unreachable!()
    };
    assert!(
        error
            .reason
            .as_deref()
            .is_some_and(|r| r.contains("keystore delete failed")),
        "{error:?}"
    );
    wait_config(&dirs, "the marks", |c| marked(c, &sid).len() == 2);
    assert!(has_token(&store, &sid));
    drop((rk, account));

    // Still failing: the restart shows the login without reading the token,
    // and its purge fails too.
    let failed = store.failed_deletes.load(Ordering::SeqCst);
    let (gets, connections) = (
        store.token_gets.load(Ordering::SeqCst),
        mock.ddp_connections(),
    );
    let (rk, account, rec) = restart_with(&dirs, &store);
    rec.wait_state("the login", signed_out_plain);
    wait_until("the purge at start failed", || {
        store.failed_deletes.load(Ordering::SeqCst) >= failed + 2
    });
    assert!(has_token(&store, &sid));
    assert_eq!(marked(&config(&dirs).unwrap(), &sid).len(), 2);
    assert!(!account.info().signed_in);
    assert_eq!(mock.ddp_connections(), connections, "a session opened");
    assert_eq!(
        store.token_gets.load(Ordering::SeqCst),
        gets,
        "a token read"
    );

    // The store works again: `secrets_status` retries the delete.
    store.fail_delete.store(false, Ordering::SeqCst);
    assert_eq!(status(&rk), SecretsBackend::Platform);
    wait_until("the token deleted", || !has_token(&store, &sid));
    wait_config(&dirs, "the marks cleared", |c| marked(c, &sid).is_empty());
}

/// The store cannot be read at start: the waiting account is signed out
/// (its token is unknown, so nothing is revoked) and its token is deleted
/// once the store works.
#[test]
fn logout_while_waiting_for_secrets_forgets_the_account() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (rk, account, _rec, dirs, sid) = signed_in(&mock, "logout-waiting", &store);
    drop((rk, account));
    store.unavailable.store(true, Ordering::SeqCst);
    let (rk, account, rec) = restart_with(&dirs, &store);
    rec.wait_state("waiting", |s| s.phase == AccountPhase::WaitingForSecrets);
    let (before, connections) = (logouts(&mock), mock.ddp_connections());
    assert_eq!(logout(&account, false), Ok(()));
    assert!(signed_out_plain(&account.state()));
    assert_eq!(logouts(&mock), before);
    wait_config(&dirs, "the marks", |c| marked(c, &sid).len() == 2);

    store.unavailable.store(false, Ordering::SeqCst);
    assert_eq!(status(&rk), SecretsBackend::Platform);
    wait_until("the token deleted", || {
        !store.entries().contains_key(&token_entry(&sid))
    });
    wait_config(&dirs, "the marks cleared", |c| marked(c, &sid).is_empty());
    assert!(signed_out_plain(&account.state()));
    assert_eq!(mock.ddp_connections(), connections, "a session opened");
    assert_eq!(
        logout(&account, false),
        Err(FfiError::NotSignedIn),
        "signed out twice"
    );
}

/// A caller waiting for the login options while the account waits for its
/// token is not cancelled by signing out: it gets the options fetched for
/// the login screen.
#[test]
fn logout_answers_callers_waiting_for_the_options() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (rk, account, _rec, dirs, _sid) = signed_in(&mock, "logout-options", &store);
    drop((rk, account));
    store.unavailable.store(true, Ordering::SeqCst);
    let (_rk, account, rec) = restart_with(&dirs, &store);
    rec.wait_state("waiting", |s| s.phase == AccountPhase::WaitingForSecrets);
    let gate = Gate::new();
    mock.route(
        "GET",
        "/api/info",
        Reply::fixture(200, "info.json").held(&gate),
    );
    let before = infos(&mock);
    let a = account.clone();
    let pending =
        std::thread::spawn(move || block_on_foreign(async move { a.reload_login_options().await }));
    wait_until("the options request", || infos(&mock) == before + 1);
    assert_eq!(logout(&account, false), Ok(()));
    // The sign-out fetches the options again.
    wait_until("the sign-out's options request", || {
        infos(&mock) == before + 2
    });
    gate.open();
    let options = join_within(pending);
    assert!(options.is_ok(), "{options:?}");
    assert!(signed_out_plain(&account.state()));
}

#[test]
fn logout_when_signed_out_is_not_signed_in() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "logout-signed-out");
    assert_eq!(logout(&account, false), Err(FfiError::NotSignedIn));
    assert_eq!(logout(&account, true), Err(FfiError::NotSignedIn));
    assert!(mock.requests_to("POST", "/api/v1/logout").is_empty());
}

/// The server ended the session while the store could not delete the
/// token; the next start deletes it.
#[test]
fn purge_at_start_deletes_tokens_of_signed_out_accounts() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (rk, account, rec, dirs, sid) = signed_in(&mock, "purge-start", &store);
    store.fail_delete.store(true, Ordering::SeqCst);
    mock.accept_token(false);
    mock.kill();
    rec.wait_state("signed out", signed_out(SignedOutReason::SessionExpired));
    secrets_not_deleted(&rec);
    wait_config(&dirs, "the marks", |c| marked(c, &sid).len() == 2);
    drop((rk, account));
    mock.accept_token(true);
    store.fail_delete.store(false, Ordering::SeqCst);
    let gets = store.token_gets.load(Ordering::SeqCst);
    let (_rk, account, _rec) = restart_with(&dirs, &store);
    wait_until("the token deleted", || !has_token(&store, &sid));
    wait_config(&dirs, "the marks cleared", |c| marked(c, &sid).is_empty());
    assert_eq!(
        store.token_gets.load(Ordering::SeqCst),
        gets,
        "a token read"
    );
    assert!(!account.info().signed_in);
}

#[test]
fn logged_out_by_the_server_purges_the_token() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (rk, account, rec, dirs, sid) = signed_in(&mock, "purge-logged-out", &store);
    mock.accept_token(false);
    mock.kill();
    rec.wait_state("signed out", signed_out(SignedOutReason::SessionExpired));
    wait_until("the token deleted", || {
        !store.entries().contains_key(&token_entry(&sid))
    });
    wait_config(&dirs, "the marks cleared", |c| marked(c, &sid).is_empty());
    drop((rk, account));
    mock.accept_token(true);
    restart_shows_login(&mock, &dirs, &store);
}

/// A login writes its token while a purge that read its list before the
/// login runs: the new token stays stored and its marks are cleared. (A token
/// write of a login older than the account's last sign-out is skipped:
/// `login::tests::token_write_after_a_sign_out_stores_nothing`.)
#[test]
fn login_during_a_purge_keeps_the_new_token() {
    if proxied() {
        return;
    }
    let logs = logs();

    // The purge first. A key of another account is pending before the
    // account's own keys, so the purge's first delete is not the token's.
    const OTHER: &str = "rustket-test:other-account";
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let dirs = dirs("purge-race");
    let mut seeded = AppConfig::default();
    seeded.mark_secret_deletion(OTHER);
    seeded.save(Path::new(&dirs.config_dir)).unwrap();
    store.fail_delete.store(true, Ordering::SeqCst);
    let rk = start_with_store(&dirs, &store);
    let account = rk.add_server(probe(&rk, mock.url()).unwrap()).unwrap();
    let sid = account.server_id();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    wait_until("the stored token", || has_token(&store, &sid));
    assert_eq!(logout(&account, false), Ok(()));
    secrets_not_deleted(&rec);
    wait_config(&dirs, "the marks", |c| {
        c.pending_secret_deletions.first().map(String::as_str) == Some(OTHER)
            && marked(c, &sid).len() == 2
    });
    assert!(has_token(&store, &sid));
    store.fail_delete.store(false, Ordering::SeqCst);
    let (entered_tx, entered) = channel();
    let (release, release_rx) = channel();
    *store.delete_gate.lock().unwrap() = Some((entered_tx, release_rx));
    assert_eq!(status(&rk), SecretsBackend::Platform);
    entered.recv_timeout(WAIT).expect("the purge did not start");
    // The purge holds the other account's delete; it read the token's key.
    assert_eq!(login(&account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
    wait_log(&logs, &sid, "storing the token");
    release.send(()).unwrap();
    wait_config(&dirs, "the marks cleared", |c| {
        c.pending_secret_deletions.is_empty()
    });
    wait_until("the new token", || has_token(&store, &sid));
    let token_key = token_entry(&sid).1;
    assert!(
        store.deleted.lock().unwrap().contains(&token_key),
        "the purge did not delete the old token"
    );
    rec.wait_state("online", online);
    drop((rk, account));
}

#[test]
fn remove_server_drops_entry_and_actor() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (rk, account, rec, dirs, sid) = signed_in(&mock, "remove", &store);
    let (before, closed_before) = (logouts(&mock), closed(&mock));

    assert_eq!(remove(&rk, &sid), Ok(()));
    assert!(rk.accounts().is_empty());
    assert_eq!(rk.account(sid.clone()).err(), Some(FfiError::UnknownServer));
    wait_config(&dirs, "the entry removed", |c| c.servers.is_empty());
    wait_closed(&mock, closed_before);
    // A login token is revoked in the background.
    wait_until("the revoke", || logouts(&mock) == before + 1);
    wait_until("the token deleted", || {
        !store.entries().contains_key(&token_entry(&sid))
    });
    wait_config(&dirs, "the marks cleared", |c| {
        c.pending_secret_deletions.is_empty()
    });

    // The old handle.
    assert_eq!(
        login(&account, "alice", "pw"),
        Err(FfiError::AccountStopped)
    );
    assert_eq!(logout(&account, false), Err(FfiError::AccountStopped));
    let info = account.info();
    assert_eq!(info.server_id, sid);
    assert!(info.url.is_empty() && info.name.is_empty() && !info.signed_in);
    // The last state the observer got is the published one.
    let last = account.state();
    rec.wait("the last state", |s| {
        (s.states.last() == Some(&last)).then_some(())
    });
    assert!(signed_out_plain(&last), "{last:?}");

    // Added again, under a new id.
    let again = rk.add_server(probe(&rk, mock.url()).unwrap()).unwrap();
    assert_ne!(again.server_id(), sid);
    assert_eq!(rk.accounts().len(), 1);
    assert_eq!(rk.accounts()[0].server_id, again.server_id());
}

#[test]
fn remove_server_unknown_id() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (rk, account, _dirs) = account_on(&mock, "remove-unknown");
    assert_eq!(remove(&rk, "no-such-server"), Err(FfiError::UnknownServer));
    assert_eq!(rk.accounts().len(), 1);
    let sid = account.server_id();
    assert_eq!(remove(&rk, &sid), Ok(()));
    assert_eq!(remove(&rk, &sid), Err(FfiError::UnknownServer));
    // Before `start`.
    let rk = Rustket::with_memory_secrets(dirs("remove-unstarted")).unwrap();
    let result = remove(&rk, &sid);
    assert!(
        matches!(result, Err(FfiError::NotInitialized { .. })),
        "{result:?}"
    );
}

/// The sign-out paths (a failed revoke, a failed delete, signing out
/// everywhere, removing the server) never put the token into a state, a
/// notice, an error, the config or a log line (at trace level).
#[test]
fn no_token_in_snapshots_errors_or_logs() {
    if proxied() {
        return;
    }
    let logs = logs();
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (rk, account, rec, dirs, sid) = signed_in(&mock, "signout-secrets", &store);
    store.fail_delete.store(true, Ordering::SeqCst);
    mock.route(
        "POST",
        "/api/v1/logout",
        Reply::json(500, json!({"success": false, "error": "logout broke"})),
    );
    let failed = logout(&account, false).unwrap_err();
    secrets_not_deleted(&rec);
    store.fail_delete.store(false, Ordering::SeqCst);
    mock.route(
        "POST",
        "/api/v1/logout",
        Reply::json(200, json!({"status": "success"})),
    );
    sign_in(&account, &rec);
    assert_eq!(logout(&account, true), Ok(()));
    sign_in(&account, &rec);
    assert_eq!(remove(&rk, &sid), Ok(()));
    let stopped = logout(&account, false).unwrap_err();
    wait_config(&dirs, "the entry removed", |c| c.servers.is_empty());
    let config_text =
        std::fs::read_to_string(Path::new(&dirs.config_dir).join("config.toml")).unwrap();

    let seen = rec.seen.lock().unwrap();
    let mut outputs = vec![
        format!("{failed:?}"),
        failed.to_string(),
        format!("{stopped:?}"),
        format!("{:?}", account.state()),
        format!("{:?}", account.info()),
        config_text,
    ];
    outputs.extend(seen.states.iter().map(|s| format!("{s:?}")));
    outputs.extend(seen.notices.iter().map(|n| format!("{n:?}")));
    drop(seen);
    let logged = logs.0.lock().unwrap().clone();
    assert!(
        logged.iter().any(|l| l.contains("signing out")),
        "the sign-out was not logged"
    );
    outputs.extend(logged);
    for out in &outputs {
        assert!(!out.contains(TOKEN), "token in {out}");
    }
}
