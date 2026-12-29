//! Signing out on request (`Account.logout`), the purge of the secrets of
//! signed-out accounts, and removing a server (`Rustket.remove_server`).

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::channel;

use rustket_core::accounts::{account_e2e_pending_key, account_secret_keys};
use rustket_core::config::{ServerEntry, TokenKind};
use rustket_core::secrets::SERVICE;
use rustket_core::{AppConfig, ServerId};
use rustket_ffi::{
    Account, AccountNotice, AccountPhase, AccountSnapshot, Connection, FfiError, HostDirs,
    LoginOutcome, Rustket, SecretsBackend, SignedOutReason,
};
use serde_json::json;
use support::account::*;
use support::mock_rc::{Gate, MockRc, Reply, TOKEN, UID, WAIT};
use support::{block_on_foreign, dirs};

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
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (_rk, account, _rec, _dirs, _sid) = signed_in(&mock, "logout-forgotten", &store);
    mock.route(
        "POST",
        "/api/v1/logout",
        Reply::fixture(401, "error_not_logged_in.json"),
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

/// A 401 that is not the server's own word (a gateway's page or JSON)
/// confirms no sign-out: the caller is told, signed out here all the same.
#[test]
fn a_gateways_page_confirms_no_sign_out() {
    let json = json!({"error": "unauthorized"}).to_string();
    for (n, (kind, body)) in [
        ("text/html", "<html>sign in</html>"),
        ("application/json", json.as_str()),
        ("text/plain", ""),
    ]
    .into_iter()
    .enumerate()
    {
        let mock = MockRc::start();
        let store = Arc::new(HostStore::default());
        let name = format!("logout-gateway-{n}");
        let (_rk, account, _rec, _dirs, sid) = signed_in(&mock, &name, &store);
        mock.route("POST", "/api/v1/logout", Reply::raw(401, kind, body));
        let result = logout(&account, false);
        assert!(
            matches!(result, Err(FfiError::Unauthorized { .. })),
            "{kind}: {result:?}"
        );
        assert_eq!(logouts(&mock), 1);
        assert!(signed_out_plain(&account.state()));
        wait_until("the token deleted", || {
            !store.entries().contains_key(&token_entry(&sid))
        });
    }
}

#[test]
fn logout_with_failing_store_keeps_pending_deletion() {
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
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (rk, account, rec, dirs, sid) = signed_in(&mock, "purge-logged-out", &store);
    mock.accept_token(false);
    mock.kill();
    rec.wait_state("signed out", signed_out(SignedOutReason::SessionExpired));
    wait_until("the token deleted", || {
        !store.entries().contains_key(&token_entry(&sid))
    });
    // The user too: a saved config from before the marks has none either, and
    // the purge may still hold the app, whose last save this start would miss.
    wait_config(&dirs, "the user forgotten, the marks cleared", |c| {
        marked(c, &sid).is_empty()
            && c.server(&ServerId(sid.clone()))
                .is_some_and(|e| e.user_id.is_none())
    });
    drop((rk, account));
    mock.accept_token(true);
    restart_shows_login(&mock, &dirs, &store);
}

// The users whose generated E2E passphrase a sign-out the person did not
// choose keeps (`ServerEntry.e2e_kept_passphrases`): listed only while the
// store holds one. Encryption is off on the mock: only the tests write these
// entries.

const OTHER_USER: &str = "otherUserId000001";

fn passphrase_entry(sid: &str, uid: &str) -> (String, String) {
    let key = account_e2e_pending_key(&ServerId(sid.to_owned()), uid);
    (SERVICE.to_owned(), key)
}

fn store_passphrase(store: &HostStore, sid: &str, uid: &str) {
    let entry = passphrase_entry(sid, uid);
    store.map.lock().unwrap().insert(entry, b"words".to_vec());
}

fn listed(c: &AppConfig, sid: &str) -> Vec<String> {
    c.server(&ServerId(sid.to_owned()))
        .map(|e| e.e2e_kept_passphrases.clone())
        .unwrap_or_default()
}

/// The listed users of `sid` in the saved config in which `user` is the
/// saved one and nothing is left to delete: a purge clears its marks and
/// takes users off the list in one edit.
fn listed_after_the_purge(dirs: &HostDirs, sid: &str, user: Option<&str>) -> Vec<String> {
    let id = ServerId(sid.to_owned());
    wait_config(dirs, "the purge recorded", |c| {
        c.pending_secret_deletions.is_empty()
            && c.server(&id).is_some_and(|e| e.user_id.as_deref() == user)
    });
    listed(&config(dirs).unwrap(), sid)
}

fn ended_by_the_server(mock: &MockRc, rec: &Recorder) {
    mock.accept_token(false);
    mock.kill();
    rec.wait_state("signed out", signed_out(SignedOutReason::SessionExpired));
}

/// The server ended the session and the store holds no passphrase: the user
/// is not listed once the purge is through. Seen red without the purge's
/// lookup.
#[test]
fn a_user_without_a_passphrase_does_not_stay_listed() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (_rk, _account, rec, dirs, sid) = signed_in(&mock, "kept-none", &store);
    ended_by_the_server(&mock, &rec);
    assert!(listed_after_the_purge(&dirs, &sid, None).is_empty());
}

/// With a passphrase the user stays listed and the entry stored, users an
/// older version left listed without one go, on another server too; a start
/// with nothing to delete reads no entry, and the removal of the server
/// deletes the passphrase. Seen red with every listed user taken out, without
/// the lookup (the older entries) and with a lookup at every start.
#[test]
fn a_user_with_a_passphrase_stays_listed_until_the_removal() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (rk, account, _rec, dirs, sid) = signed_in(&mock, "kept-one", &store);
    drop((rk, account));
    let mut c = config(&dirs).unwrap();
    let elsewhere = c.add_server(ServerEntry::new("http://127.0.0.1:1", "Elsewhere"));
    for id in [&ServerId(sid.clone()), &elsewhere] {
        let e = c.server_mut(id).unwrap();
        e.e2e_kept_passphrases = vec!["older-1".into(), "older-2".into()];
    }
    c.save(Path::new(&dirs.config_dir)).unwrap();
    store_passphrase(&store, &sid, UID);
    store_passphrase(&store, &elsewhere.0, "older-2");

    let rk = start_with_store(&dirs, &store);
    let account = rk.account(sid.clone()).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    rec.wait_state("online", online);
    ended_by_the_server(&mock, &rec);
    assert_eq!(listed_after_the_purge(&dirs, &sid, None), [UID]);
    assert_eq!(listed(&config(&dirs).unwrap(), &elsewhere.0), ["older-2"]);
    assert!(store.entries().contains_key(&passphrase_entry(&sid, UID)));
    drop((rk, account));

    let gets = store.e2e_gets.load(Ordering::SeqCst);
    let rk = start_with_store(&dirs, &store);
    // Bounds the window in which the start's purge must read nothing.
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(store.e2e_gets.load(Ordering::SeqCst), gets, "read at start");

    assert_eq!(remove(&rk, &sid), Ok(()));
    wait_until("the passphrase deleted", || {
        !store.entries().contains_key(&passphrase_entry(&sid, UID))
    });
    let other = passphrase_entry(&elsewhere.0, "older-2");
    assert!(store.entries().contains_key(&other));
}

/// A store that cannot be used or read takes nobody off the list: the next
/// purge that can read does. Seen red with an error taken for "no entry".
#[test]
fn an_unreadable_store_keeps_the_user_listed() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (rk, account, rec, dirs, sid) = signed_in(&mock, "kept-unreadable", &store);
    store.unavailable.store(true, Ordering::SeqCst);
    ended_by_the_server(&mock, &rec);
    secrets_not_deleted(&rec);
    wait_config(&dirs, "the user listed", |c| listed(c, &sid) == [UID]);
    assert_eq!(marked(&config(&dirs).unwrap(), &sid).len(), 2);

    // Deletes work again, reads do not.
    store.fail_e2e_get.store(true, Ordering::SeqCst);
    store.unavailable.store(false, Ordering::SeqCst);
    assert_eq!(status(&rk), SecretsBackend::Platform);
    assert_eq!(listed_after_the_purge(&dirs, &sid, None), [UID]);

    // Reads too: another user's sign-out is the next purge.
    store.fail_e2e_get.store(false, Ordering::SeqCst);
    mock.accept_token(true);
    mock.set_user(OTHER_USER);
    sign_in(&account, &rec);
    assert_eq!(logout(&account, false), Ok(()));
    wait_config(&dirs, "nobody listed", |c| listed(c, &sid).is_empty());
}

/// Secrets kept in memory while the platform store fails say nothing about
/// its entries: a purge then takes nobody off the list, and with the store
/// back the user, whose passphrase it holds, is still listed. Seen red with
/// the memory's answer counted.
#[test]
fn secrets_in_memory_take_nobody_off_the_list() {
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (rk, account, rec, dirs, sid) = signed_in(&mock, "kept-memory", &store);
    store_passphrase(&store, &sid, UID);
    store.fail_delete.store(true, Ordering::SeqCst);
    ended_by_the_server(&mock, &rec);
    secrets_not_deleted(&rec);
    wait_config(&dirs, "the user listed", |c| listed(c, &sid) == [UID]);
    drop((rk, account));

    store.unavailable.store(true, Ordering::SeqCst);
    let (rk, _account, _rec) = restart_with(&dirs, &store);
    assert_eq!(status(&rk), SecretsBackend::Memory);
    // Bounds the window in which the start's purge must change nothing.
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(listed(&config(&dirs).unwrap(), &sid), [UID]);

    store.fail_delete.store(false, Ordering::SeqCst);
    store.unavailable.store(false, Ordering::SeqCst);
    assert_eq!(status(&rk), SecretsBackend::Platform);
    assert_eq!(listed_after_the_purge(&dirs, &sid, None), [UID]);
}

/// Another user signs in over the saved one: that one is listed only with a
/// passphrase; also when its token and key were marked for deletion before.
/// Seen red without the lookup, and with every listed
/// user taken out.
#[test]
fn a_user_replaced_stays_listed_only_with_a_passphrase() {
    for (name, passphrase, marked_before) in [
        ("kept-replaced-none", false, false),
        ("kept-replaced", true, false),
        ("kept-replaced-marked", false, true),
    ] {
        let mock = MockRc::start();
        let store = Arc::new(HostStore::default());
        let (rk, account, _rec, dirs, sid) = signed_in(&mock, name, &store);
        drop((rk, account));
        // Signed out at the next start, the user still saved.
        store.map.lock().unwrap().remove(&token_entry(&sid));
        if passphrase {
            store_passphrase(&store, &sid, UID);
        }
        if marked_before {
            let mut c = config(&dirs).unwrap();
            for key in account_secret_keys(&ServerId(sid.clone()), UID) {
                c.mark_secret_deletion(&key);
            }
            c.save(Path::new(&dirs.config_dir)).unwrap();
            store.fail_delete.store(true, Ordering::SeqCst);
        }
        mock.set_user(OTHER_USER);
        let (_rk, account, rec) = restart_with(&dirs, &store);
        rec.wait_state("the login options", |s| {
            signed_out_plain(s) && s.login.as_ref().is_some_and(|l| l.options.is_some())
        });
        if marked_before {
            wait_until("the purge at start failed", || {
                store.failed_deletes.load(Ordering::SeqCst) >= 2
            });
            store.fail_delete.store(false, Ordering::SeqCst);
        }
        sign_in(&account, &rec);
        let want: &[&str] = if passphrase { &[UID] } else { &[] };
        let got = listed_after_the_purge(&dirs, &sid, Some(OTHER_USER));
        assert_eq!(got, want, "{name}");
        let kept = store.entries().contains_key(&passphrase_entry(&sid, UID));
        assert_eq!(kept, passphrase, "{name}");
    }
}

/// A login writes its token while a purge that read its list before the
/// login runs: the new token stays stored and its marks are cleared. (A token
/// write of a login older than the account's last sign-out is skipped:
/// `login::tests::token_write_after_a_sign_out_stores_nothing`.)
#[test]
fn login_during_a_purge_keeps_the_new_token() {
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
    let logged = logs.flushed();
    assert!(
        logged.iter().any(|l| l.contains("signing out")),
        "the sign-out was not logged"
    );
    outputs.extend(logged);
    for out in &outputs {
        assert!(!out.contains(TOKEN), "token in {out}");
    }
}
