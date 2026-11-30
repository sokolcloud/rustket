//! Signing out (design 3.10): on request (`Account.logout`), when the server
//! ends the session (the desktop's `logged_out`), and when a server is
//! removed (`Rustket.remove_server`). Also the purge: deleting the secrets of
//! signed-out accounts from the secret store.
//!
//! A sign-out first records the account's secret keys for deletion in the
//! config (`pending_secret_deletions`), so that the token is never restored
//! even when the store cannot delete it now; the purge then deletes every
//! recorded key and clears the marks of the keys that are gone for good.

use std::ops::ControlFlow;
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError, Weak};
use std::time::Duration;

use rocketchat::session::log_safe;
use rocketchat::{Credentials, RestClient};
use rustket_core::ServerId;
use rustket_core::accounts::{SecretPurge, account_secret_keys, purge_secrets};
use rustket_core::config::TokenKind;
use rustket_core::secrets::SecretBackend;
use rustket_core::session::{SessionHandle, tls_for};

use super::actor::{Actor, Cmd, Reply};
use super::{Account, AccountShared, login, restore, session};
use crate::dto::account::{AccountNotice, AccountPhase, SignedOutReason};
use crate::error::{ErrorInfo, ErrorKind};
use crate::{AppShared, FfiError, Rustket, runtime};

/// How long revoking the token on the server may take (the desktop's
/// `LOGOUT_TIMEOUT`).
const LOGOUT_TIMEOUT: Duration = Duration::from_secs(10);

/// Sign-out commands.
pub(crate) enum SignOutCmd {
    /// `Account.logout`: `reply` gets the outcome of the revoke.
    Logout { everywhere: bool, reply: Reply<()> },
    /// `Rustket.remove_server`: signs out as `Logout { everywhere: false }`
    /// when the account has a user (otherwise ends a login in progress),
    /// answers once that is published and ends the actor; the revoke runs on
    /// in the background.
    Remove { reply: Reply<()> },
}

/// Results of spawned sign-out work: none, the revoke answers its caller
/// itself and the purge runs outside the actor.
pub(crate) enum SignOutDone {}

pub(super) fn handle(actor: &mut Actor, cmd: SignOutCmd) -> ControlFlow<()> {
    match cmd {
        SignOutCmd::Logout { everywhere, reply } => {
            if has_user(actor) {
                logout(actor, everywhere, reply, false);
            } else {
                let _ = reply.send(Err(FfiError::NotSignedIn));
            }
            ControlFlow::Continue(())
        }
        SignOutCmd::Remove { reply } => remove(actor, reply),
    }
}

/// The server is removed: signs out as `logout(false)` does when the account
/// has a user (without fetching the login options), otherwise ends a login
/// in progress; publishes, answers and ends the actor, so that nothing runs
/// between the sign-out and the end. A login result still queued or coming
/// later is revoked (`login::revoke_queued`, `login::send_login`).
fn remove(actor: &mut Actor, reply: Reply<()>) -> ControlFlow<()> {
    if has_user(actor) {
        logout(actor, false, reply, true);
    } else {
        let ended = actor.login.end_for_sign_in();
        actor.publish_state();
        ended.cancel();
        let _ = reply.send(Ok(()));
    }
    // As `LifeCmd::Shutdown`; the account is signed out by now.
    actor.timers.abort_all();
    session::stop(actor);
    ControlFlow::Break(())
}

pub(super) fn done(_actor: &mut Actor, done: SignOutDone) {
    match done {}
}

/// Signed in, or a saved account restoring or waiting for its token.
fn has_user(actor: &Actor) -> bool {
    actor.is_signed_in()
        || matches!(
            actor.phase,
            AccountPhase::Restoring | AccountPhase::WaitingForSecrets
        )
}

/// The reason a session end reports (`Followup::LoggedOut`, or "rejected"
/// for a token refused at start or by a sync) as the host sees it.
fn reason(raw: &str) -> SignedOutReason {
    match raw {
        "force_logout" => SignedOutReason::ForceLogout,
        "rejected" => SignedOutReason::Rejected,
        _ => SignedOutReason::SessionExpired,
    }
}

/// The account signs out: counts the sign-out (a token write of an earlier
/// login is skipped from now on), records the secrets of `uid` for deletion,
/// so that they are never restored, and forgets the saved user, so that the
/// next start shows the login without reading a token.
fn mark_secrets(actor: &Actor, uid: Option<&str>) {
    actor.shared.signouts.fetch_add(1, Ordering::SeqCst);
    let Some(uid) = uid else {
        return;
    };
    let sid = actor.sid.clone();
    let edited = actor.with_app(|app| {
        app.config.edit(|c| {
            for key in account_secret_keys(&sid, uid) {
                c.mark_secret_deletion(&key);
            }
            if let Some(e) = c
                .server_mut(&sid)
                .filter(|e| e.user_id.as_deref() == Some(uid))
            {
                e.user_id = None;
            }
        })
    });
    if let Some(Err(e)) = edited {
        tracing::warn!(server = %sid, error = %e, "the secrets were not marked for deletion");
    }
}

/// Asks for a purge on behalf of this account, which signed out `uid`: it
/// gets `SecretsNotDeleted` when keys of `uid` are still pending after it.
fn purge_for(actor: &Actor, uid: Option<&str>) {
    let keys = uid.map_or_else(Vec::new, |uid| {
        account_secret_keys(&actor.sid, uid).to_vec()
    });
    actor.with_app(|app| request_purge(app, Some((&actor.shared, keys))));
}

/// The server no longer accepts the account's token (the desktop's
/// `logged_out`): forgets the credentials and the workspace, records the
/// account's secrets for deletion and purges them, shows the login screen
/// with the reason and tells the observer.
pub(super) fn logged_out(actor: &mut Actor, raw_reason: &str) {
    let Some(credentials) = actor.credentials.take() else {
        return;
    };
    let reason = reason(raw_reason);
    tracing::info!(server = %actor.sid, ?reason, "the server ended the session");
    mark_secrets(actor, Some(&credentials.user_id));
    actor.rest = None;
    actor.reset_workspace();
    actor.phase = AccountPhase::SignedOut {
        reason: Some(reason),
    };
    actor.shared.notice(AccountNotice::SignedOut { reason });
    login::reload_options(actor);
    purge_for(actor, Some(&credentials.user_id));
}

/// What the server part of a sign-out does.
enum ServerPart {
    /// Revoke the token through the live session.
    Revoke(SessionHandle),
    /// Revoke the token over REST (no session is up).
    RevokeRest(RestClient),
    /// Only close the session: the token is not revoked.
    Close(SessionHandle),
    /// Nothing to do: no session, and no token to revoke or not revoking.
    Nothing,
}

/// Signs the account out (`Account.logout`, and `remove_server` with
/// `removing`). The local part happens here: the session and the
/// credentials are taken, the secrets marked for deletion, the login in
/// progress ended, the workspace replaced, the login screen shown (its
/// options fetched unless `removing`) and published; then the purge is
/// requested. The server part (the revoke, or closing the session) runs in a
/// spawned task; `reply` gets its outcome, or `Ok` at once when `removing`.
/// Once the `Rustket` is gone the account goes with it: nothing changes and
/// `reply` gets `AccountStopped`.
fn logout(actor: &mut Actor, everywhere: bool, reply: Reply<()>, removing: bool) {
    // Held for the whole local part, so that the marks reach the config.
    let Some(app) = actor.app.upgrade() else {
        let _ = reply.send(Err(FfiError::AccountStopped));
        return;
    };
    let handle = actor.session.handle.take();
    let credentials = actor.credentials.take();
    let rest = actor.rest.take();
    let sid = actor.sid.clone();
    let entry = app
        .config
        .read(|c| c.server(&sid).map(|e| (e.user_id.clone(), e.token_kind)))
        .ok()
        .flatten();
    let (saved_uid, kind) = entry.unwrap_or_default();
    let uid = credentials
        .as_ref()
        .map(|c| c.user_id.clone())
        .or(saved_uid);
    mark_secrets(actor, uid.as_deref());

    // Callers waiting for the login options get the fetch started below;
    // a removed account fetches none.
    let ended = if removing {
        actor.login.end_for_sign_in()
    } else {
        actor.login.end_for_sign_out()
    };
    restore::forget(actor);
    actor.reset_workspace();
    actor.phase = AccountPhase::SignedOut { reason: None };
    if !removing {
        login::reload_options(actor);
    }
    tracing::info!(server = %sid, everywhere, "signing out");
    actor.publish_state();
    ended.cancel();
    purge_for(actor, uid.as_deref());

    let revoke = everywhere || kind == Some(TokenKind::Login);
    let part = match (revoke, handle, credentials) {
        (true, Some(h), _) => ServerPart::Revoke(h),
        (true, None, Some(creds)) => match rest_with(actor, rest, creds) {
            Ok(client) => ServerPart::RevokeRest(client),
            Err(e) => {
                tracing::info!(server = %sid, error = %log_safe(&e), "no client to revoke the token");
                if removing {
                    let _ = reply.send(Ok(()));
                } else {
                    let _ = reply.send(Err(FfiError::from(&e)));
                }
                return;
            }
        },
        (false, Some(h), _) => ServerPart::Close(h),
        _ => ServerPart::Nothing,
    };
    drop(app);
    let waiter = if removing {
        let _ = reply.send(Ok(()));
        None
    } else {
        Some(reply)
    };
    tokio::spawn(async move {
        let result = server_part(part).await;
        if let Err(e) = &result {
            tracing::info!(server = %sid, error = %e, "the server did not confirm the sign-out");
        }
        if let Some(reply) = waiter {
            let _ = reply.send(result);
        }
    });
}

/// The account's REST client, or a new one for `creds`.
fn rest_with(
    actor: &Actor,
    rest: Option<RestClient>,
    creds: Credentials,
) -> rocketchat::Result<RestClient> {
    if let Some(rest) = rest {
        return Ok(rest);
    }
    let client =
        tls_for(&session::pins(actor)).and_then(|tls| RestClient::new(actor.url.clone(), &tls))?;
    client.set_credentials(Some(creds));
    Ok(client)
}

/// Closes the session of a signed-out account, within `CLOSE_TIMEOUT`.
async fn close(session: &rocketchat::Session) {
    if tokio::time::timeout(session::CLOSE_TIMEOUT, session.close())
        .await
        .is_err()
    {
        tracing::debug!("closing the session of a signed-out account timed out");
    }
}

async fn server_part(part: ServerPart) -> Result<(), FfiError> {
    let revoked = match part {
        // The revoke does not wait for the socket to close (a stuck writer
        // may hold it): both run at once, each under its own limit.
        ServerPart::Revoke(h) => {
            let session = h.session();
            let (revoked, ()) = tokio::join!(
                tokio::time::timeout(LOGOUT_TIMEOUT, session.rest().logout()),
                close(session),
            );
            revoked
        }
        ServerPart::RevokeRest(client) => {
            tokio::time::timeout(LOGOUT_TIMEOUT, client.logout()).await
        }
        ServerPart::Close(h) => {
            close(h.session()).await;
            return Ok(());
        }
        ServerPart::Nothing => return Ok(()),
    };
    match revoked {
        Ok(Ok(())) => Ok(()),
        // The server no longer knows the token: it is revoked already.
        Ok(Err(e)) if e.is_unauthorized() => Ok(()),
        Ok(Err(e)) => Err(FfiError::from(&e)),
        Err(_) => Err(FfiError::Timeout),
    }
}

// --- the purge ---------------------------------------------------------------

/// The purge of `AppShared`: one at a time, a request during a purge runs it
/// once more afterwards.
#[derive(Default)]
pub(crate) struct PurgeState {
    running: bool,
    again: bool,
    /// Accounts whose own action asked for the purge that comes next, with
    /// the keys they asked to delete; an account gets `SecretsNotDeleted`
    /// when the purge fails and one of its keys is still pending.
    requesters: Vec<(Weak<AccountShared>, Vec<String>)>,
}

fn purge_lock(app: &AppShared) -> std::sync::MutexGuard<'_, PurgeState> {
    app.purge.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Deletes the keys in `pending_secret_deletions` from the secret store, in
/// a spawned task, and clears the marks of the keys gone for good. Nothing
/// happens before the store is open or once the `Rustket` is going (the
/// marks stay). `requester`: the account whose own action asked for it, and
/// the keys that action marked.
pub(crate) fn request_purge(
    app: &Arc<AppShared>,
    requester: Option<(&Arc<AccountShared>, Vec<String>)>,
) {
    if app.is_closed() || app.secrets.store().is_none() {
        return;
    }
    let start = {
        let mut st = purge_lock(app);
        if let Some((account, keys)) = requester {
            st.requesters.push((Arc::downgrade(account), keys));
        }
        if st.running {
            st.again = true;
            false
        } else {
            st.running = true;
            true
        }
    };
    if !start {
        return;
    }
    match runtime::runtime() {
        Ok(rt) => {
            rt.spawn(purge_loop(Arc::downgrade(app), app.secret_writes.clone()));
        }
        Err(_) => {
            let mut st = purge_lock(app);
            st.running = false;
            st.requesters.clear();
        }
    }
}

/// Purges until no request came during the last run. Holds the app only
/// for the synchronous parts.
async fn purge_loop(app: Weak<AppShared>, writes: Arc<tokio::sync::Mutex<()>>) {
    loop {
        let requesters = {
            let Some(a) = app.upgrade() else {
                return;
            };
            let mut st = purge_lock(&a);
            st.again = false;
            std::mem::take(&mut st.requesters)
        };
        if let Some(error) = purge_once(&app, &writes).await {
            tracing::warn!(error = %error, "the secrets of signed-out accounts were not deleted");
            // Only the accounts whose own keys are still pending.
            let failed: Vec<Arc<AccountShared>> = app
                .upgrade()
                .and_then(|a| {
                    a.config
                        .read(|c| {
                            requesters
                                .iter()
                                .filter(|(_, keys)| {
                                    keys.iter().any(|k| c.is_secret_deletion_pending(k))
                                })
                                .filter_map(|(account, _)| account.upgrade())
                                .collect()
                        })
                        .ok()
                })
                .unwrap_or_default();
            for account in failed {
                account.notice(AccountNotice::SecretsNotDeleted {
                    error: ErrorInfo {
                        kind: ErrorKind::Internal,
                        reason: Some(error.clone()),
                    },
                });
            }
        }
        let Some(a) = app.upgrade() else {
            return;
        };
        let mut st = purge_lock(&a);
        if !st.again || a.is_closed() {
            st.running = false;
            st.requesters.clear();
            return;
        }
    }
}

/// One purge; the log-safe error of the first failed delete.
async fn purge_once(app: &Weak<AppShared>, writes: &tokio::sync::Mutex<()>) -> Option<String> {
    let _purging = writes.lock().await;
    let (keys, store) = {
        let a = app.upgrade()?;
        if a.is_closed() {
            return None;
        }
        let store = a.secrets.store()?;
        let keys = a.config.read(|c| c.pending_secret_deletions.clone()).ok()?;
        (keys, store)
    };
    if keys.is_empty() {
        return None;
    }
    let durable = store.backend() == SecretBackend::Keyring;
    let purge = tokio::task::spawn_blocking(move || purge_secrets(store.as_ref(), &keys, durable))
        .await
        .unwrap_or_else(|_| SecretPurge {
            cleared: Vec::new(),
            error: Some("deleting the secrets failed".to_owned()),
        });
    if !purge.cleared.is_empty()
        && let Some(a) = app.upgrade()
        && let Err(e) = a.config.edit(|c| c.clear_secret_deletions(&purge.cleared))
    {
        tracing::warn!(error = %e, "the deleted secrets stay marked for deletion");
    }
    purge.error.map(log_safe)
}

// --- removing a server ---------------------------------------------------------

/// `Rustket.remove_server`: takes the account out (it never starts again),
/// signs it out as `logout(false)` does and ends its actor (`remove`),
/// removes the server entry and purges the secrets. The secrets of the entry's user are
/// marked again with the removal, for an account whose actor stopped before
/// it could sign out.
async fn remove_server(app: &Arc<AppShared>, sid: ServerId) -> Result<(), FfiError> {
    let account = app.take_account(&sid)?;
    if let Some(account) = &account {
        // A token write still pending (also of an actor that stopped)
        // stores nothing.
        account.shared.signouts.fetch_add(1, Ordering::SeqCst);
        let (reply, rx) = tokio::sync::oneshot::channel();
        if account
            .send(Cmd::SignOut(SignOutCmd::Remove { reply }))
            .is_ok()
        {
            // Answered once the signed-out state is published; the actor
            // ends right after. An error means it ended meanwhile.
            let _ = rx.await;
        }
    }
    // The actor dropped its browser login when it ended; an account that
    // never ran one leaves nothing behind either.
    app.links.remove_server(&sid);
    let removed = app.config.edit(|c| {
        if let Some(uid) = c.server(&sid).and_then(|e| e.user_id.clone()) {
            for key in account_secret_keys(&sid, &uid) {
                c.mark_secret_deletion(&key);
            }
        }
        c.remove_server(&sid).is_some()
    });
    app.finish_removal(&sid);
    removed?;
    tracing::info!(server = %sid, "server removed");
    request_purge(app, None);
    drop(account);
    Ok(())
}

#[uniffi::export]
impl Account {
    /// Signs out. Allowed while `SignedIn`, `Suspended`, `Restoring` and
    /// `WaitingForSecrets` (an account whose token cannot be read can still
    /// be signed out); `NotSignedIn` while signed out.
    ///
    /// The account is signed out on this device at once: the session ends,
    /// the stored token and keys are deleted from the secret store (retried
    /// later when the store fails, with the notice `SecretsNotDeleted`; the
    /// token is never used again either way) and the state becomes
    /// `SignedOut` with no reason, with the login options fetched again. No
    /// `SignedOut` notice is raised.
    ///
    /// The token is revoked on the server when `everywhere` is true or it
    /// came from a login (a personal access token is only forgotten unless
    /// `everywhere`); while `Restoring` or `WaitingForSecrets` the token is
    /// unknown and nothing is revoked. The call returns once the server has
    /// answered (at most about 10 s): `Ok` when the token was revoked, was
    /// already invalid or there was nothing to revoke, otherwise the error
    /// (`Timeout`, `Network`, `Server`, ...), which only means the server
    /// did not confirm. In every case except `AccountStopped`, `state()` already
    /// shows `SignedOut` when it returns, so the host may show the login
    /// screen as soon as the state says so. When the caller stops waiting,
    /// the sign-out still completes. Callers of `reload_login_options`
    /// waiting meanwhile get the options fetched for the login screen.
    pub async fn logout(&self, everywhere: bool) -> Result<(), FfiError> {
        self.ask(|reply| Cmd::SignOut(SignOutCmd::Logout { everywhere, reply }))
            .await
    }
}

#[uniffi::export]
impl Rustket {
    /// Removes a configured server: signs its account out as
    /// `Account.logout(false)` does (the revoke runs on in the background
    /// and is not waited for), stops the account and deletes the server
    /// from the config. `UnknownServer` for an id that is not configured (or
    /// is being removed); `NotInitialized` before `start`.
    ///
    /// Afterwards `accounts()` no longer lists the server and `account(id)`
    /// fails with `UnknownServer`. The observer of the removed account gets
    /// the signed-out state (`SignedOut` with no reason, when it had a user;
    /// a login in progress ends, its caller gets `Cancelled`) as its last
    /// state; no state follows it, but a `SecretsNotDeleted` notice may,
    /// when the secret store fails to delete the account's token. A caller
    /// waiting in `reload_login_options` gets `Cancelled`. A stopped account
    /// (`Failed`) is not signed out on the server: its stored secrets are
    /// only deleted, and its last state stays `Failed`. A handle the host
    /// still holds answers `AccountStopped` to its calls, `reconnect()` does
    /// nothing, and its `info()` has only `server_id`. The server can be
    /// added again (`add_server`), under a new id. Runs to completion even
    /// when the caller stops waiting.
    pub async fn remove_server(&self, server_id: String) -> Result<(), FfiError> {
        let shared = self.shared.clone();
        runtime::run_detached(async move { remove_server(&shared, ServerId(server_id)).await })
            .await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::time::{Duration, Instant};

    use rustket_core::config::ServerEntry;
    use rustket_core::login::LoginMeta;

    use super::*;
    use crate::HostDirs;
    use crate::account::restore::StartMode;

    fn dirs() -> HostDirs {
        let base = std::env::temp_dir().join(format!(
            "rustket-ffi-signout-{}-{}",
            std::process::id(),
            rocketchat::ids::random_id()
        ));
        let dir = |n: &str| base.join(n).to_string_lossy().into_owned();
        HostDirs {
            config_dir: dir("config"),
            data_dir: dir("data"),
            cache_dir: dir("cache"),
        }
    }

    fn wait_until(what: &str, f: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !f() {
            assert!(Instant::now() < deadline, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Records the phases the observer gets.
    #[derive(Default)]
    struct Phases(std::sync::Mutex<Vec<AccountPhase>>);

    impl crate::account::AccountObserver for Phases {
        fn on_state(&self, state: crate::dto::account::AccountSnapshot) -> Result<(), FfiError> {
            self.0.lock().unwrap().push(state.phase);
            Ok(())
        }
        fn on_room_list(&self, _: crate::dto::room_list::RoomListSnapshot) -> Result<(), FfiError> {
            Ok(())
        }
        fn on_notice(&self, _: AccountNotice) -> Result<(), FfiError> {
            Ok(())
        }
    }

    /// Serves one request per connection on `listener` and reports each
    /// request line to `seen`: holds the answer to `POST /api/v1/login`
    /// until `release` and then signs in, answers anything else with
    /// success; ends after a `POST /api/v1/logout`.
    fn serve(
        listener: std::net::TcpListener,
        seen: std::sync::mpsc::Sender<String>,
        release: std::sync::mpsc::Receiver<()>,
    ) {
        use std::io::{Read as _, Write as _};

        loop {
            let (mut stream, _) = listener.accept().unwrap();
            let mut data = Vec::new();
            let mut buf = [0u8; 1024];
            let head_end = loop {
                if let Some(i) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                    break i + 4;
                }
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0, "the request ended early");
                data.extend_from_slice(&buf[..n]);
            };
            let head = String::from_utf8_lossy(&data[..head_end]).into_owned();
            let length = head
                .lines()
                .find_map(|l| {
                    let (name, value) = l.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            while data.len() < head_end + length {
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0, "the request body ended early");
                data.extend_from_slice(&buf[..n]);
            }
            let line = head.lines().next().unwrap_or_default().to_owned();
            seen.send(line.clone()).unwrap();
            let body = if line.starts_with("POST /api/v1/login ") {
                release.recv_timeout(Duration::from_secs(10)).unwrap();
                r#"{"status":"success","data":{"userId":"u1","authToken":"token-1"}}"#
            } else {
                r#"{"success":true}"#
            };
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            if line.starts_with("POST /api/v1/logout ") {
                return;
            }
        }
    }

    /// `Remove` while a login's answer is held: the login's caller gets
    /// `Cancelled`, the account never signs in, and once the answer comes
    /// its token is revoked and nothing is stored.
    #[test]
    fn remove_ends_a_login_in_flight() {
        use crate::secrets::tests::TestStore;
        use rustket_core::secrets::{SecretStore as _, secret_key};

        if crate::tests::proxied() {
            return;
        }
        let store = Arc::new(TestStore::default());
        let rk = Rustket::with_host_secrets(dirs(), store.clone()).unwrap();
        let app = rk.shared.clone();
        let rt = runtime::runtime().unwrap();
        rt.block_on(app.config.load()).unwrap();
        rt.block_on(app.secrets.status()).unwrap();
        let sets = store.sets.load(Ordering::SeqCst);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let sid = app
            .config
            .edit(|c| c.add_server(ServerEntry::new(url, "Chat")))
            .unwrap();
        let account = app
            .spawn_account(
                sid.clone(),
                StartMode::SignedOut {
                    meta: Some(LoginMeta::default()),
                },
            )
            .unwrap();
        let phases = Arc::new(Phases::default());
        account.set_observer(Some(phases.clone()));
        let (seen_tx, seen) = std::sync::mpsc::channel();
        let (release, release_rx) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || serve(listener, seen_tx, release_rx));

        let a = account.clone();
        let login = std::thread::spawn(move || {
            runtime::runtime()
                .unwrap()
                .block_on(a.login_password("ann".into(), "pw".into()))
        });
        let line = seen.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(line.starts_with("POST /api/v1/login "), "{line}");
        let (reply, answer) = tokio::sync::oneshot::channel();
        account
            .send(Cmd::SignOut(SignOutCmd::Remove { reply }))
            .unwrap();
        let answered = rt
            .block_on(async { tokio::time::timeout(Duration::from_secs(10), answer).await })
            .unwrap();
        assert_eq!(answered, Ok(Ok(())));
        wait_until("the login's answer", || login.is_finished());
        assert_eq!(login.join().unwrap(), Err(FfiError::Cancelled));
        wait_until("the actor ended", || !account.shared.link().is_live());

        release.send(()).unwrap();
        let line = seen
            .recv_timeout(Duration::from_secs(10))
            .expect("the login was not revoked");
        assert!(line.starts_with("POST /api/v1/logout "), "{line}");
        wait_until("the server ended", || server.is_finished());
        server.join().unwrap();

        let last = account.state();
        wait_until("the last state delivered", || {
            phases.0.lock().unwrap().last() == Some(&last.phase)
        });
        assert!(
            !phases.0.lock().unwrap().contains(&AccountPhase::SignedIn),
            "signed in"
        );
        assert_eq!(store.sets.load(Ordering::SeqCst), sets, "a token stored");
        let opened = app.secrets.store().unwrap();
        assert_eq!(opened.get(&secret_key(&sid, "u1")).unwrap(), None);
        let saved_user = app
            .config
            .read(|c| c.server(&sid).and_then(|e| e.user_id.clone()))
            .unwrap();
        assert_eq!(saved_user, None);
    }

    /// Between taking the account out and removing the config entry, a
    /// stopped account does not restart (`reconnect`), and no account
    /// starts for the server.
    #[test]
    fn removed_account_does_not_restart_before_its_entry_goes() {
        let rk = Rustket::with_memory_secrets(dirs()).unwrap();
        let app = rk.shared.clone();
        runtime::runtime()
            .unwrap()
            .block_on(app.config.load())
            .unwrap();
        // Never contacted: the account starts with its login options.
        let sid = app
            .config
            .edit(|c| c.add_server(ServerEntry::new("http://127.0.0.1:1", "Chat")))
            .unwrap();
        let mode = || StartMode::SignedOut {
            meta: Some(LoginMeta::default()),
        };
        let account = app.spawn_account(sid.clone(), mode()).unwrap();
        account.send(Cmd::Panic).unwrap();
        wait_until("the account is stopped", || account.shared.is_stopped());

        let taken = app.take_account(&sid).unwrap().unwrap();
        assert!(Arc::ptr_eq(&taken, &account));
        assert!(app.config.read(|c| c.server(&sid).is_some()).unwrap());
        account.reconnect();
        assert_eq!(account.shared.link().generation, 1);
        assert_eq!(
            app.spawn_account(sid.clone(), mode()).err(),
            Some(FfiError::UnknownServer)
        );
        assert_eq!(app.take_account(&sid).err(), Some(FfiError::UnknownServer));
        assert_eq!(app.actors_started.load(Ordering::SeqCst), 1);
        assert_eq!(
            app.account_handles().len(),
            0,
            "the account is still listed"
        );
    }
}
