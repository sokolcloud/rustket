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

use rocketchat::e2e::Zeroizing;
use rocketchat::session::log_safe;
use rocketchat::{Credentials, RestClient};
use rustket_core::ServerId;
use rustket_core::accounts::{
    SecretPurge, account_e2e_pending_key, account_secret_keys, purge_secrets,
};
use rustket_core::config::{AppConfig, ServerEntry, TokenKind};
use rustket_core::secrets::{SecretBackend, SecretStore};
use rustket_core::session::SessionHandle;

use super::actor::{Actor, Cmd, Reply};
use super::{Account, AccountShared, cache, download, login, push, restore, session};
use crate::dto::account::{AccountNotice, AccountPhase, SignedOutReason};
use crate::dto::own::DeletionOutcome;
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
                logout(actor, everywhere, reply, false, false);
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
        logout(actor, false, reply, true, false);
    } else {
        let ended = actor.login.end_for_sign_in();
        // Leftovers of an earlier run: `remove_server` waits for them.
        cache::purge(actor);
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
pub(super) fn has_user(actor: &Actor) -> bool {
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

/// The secrets a sign-out of `uid` deletes: the token and the E2E private
/// key, and with `pending` (a sign-out the person chose, a removal) also a
/// generated E2E passphrase not saved yet. A sign-out the server ended keeps
/// that one: it is the only copy, and the next sign-in unlocks the key
/// backup with it (the desktop's `forget_keys`).
pub(super) fn secret_keys(sid: &ServerId, uid: &str, pending: bool) -> Vec<String> {
    let mut keys = account_secret_keys(sid, uid).to_vec();
    if pending {
        keys.push(account_e2e_pending_key(sid, uid));
    }
    keys
}

/// Records that `uid`'s generated E2E passphrase stays in the secret store
/// (a sign-out the server ended, another user's sign-in), so that the
/// removal of the server deletes it and `encryption_pending_passphrase`
/// sees it. Listed without reading the store; the purge the same sign-out
/// asks for takes the user out again when the store holds no such entry
/// ([`purge_once`]). With one the user stays listed until they sign in
/// again (or save it then) or the server is removed, also when their
/// account was deleted meanwhile: it may still live, and this is the only
/// copy.
///
/// The account's sign-out count is raised before this edit or inside it,
/// never after: [`purge_once`] relies on it.
pub(super) fn keep_passphrase(c: &mut AppConfig, sid: &ServerId, uid: &str) {
    if let Some(e) = c.server_mut(sid)
        && !e.e2e_kept_passphrases.iter().any(|u| u == uid)
    {
        e.e2e_kept_passphrases.push(uid.to_owned());
    }
}

/// `uid`'s passphrase entry is no longer kept apart: deleted with `uid`'s
/// other secrets (an explicit sign-out), or `uid` signed in again.
pub(super) fn unkeep_passphrase(c: &mut AppConfig, sid: &ServerId, uid: &str) {
    if let Some(e) = c.server_mut(sid) {
        e.e2e_kept_passphrases.retain(|u| u != uid);
    }
}

/// The account signs out: counts the sign-out (a token write of an earlier
/// login, and a write of the E2E manager made before it, is skipped from now
/// on), records the secrets of `uid` for deletion ([`secret_keys`]), so that
/// they are never restored, and forgets the saved user, so that the next
/// start shows the login without reading a token. A passphrase not deleted
/// (`pending` false) is recorded as kept ([`keep_passphrase`]). The E2E
/// manager is stopped before (`e2e::stop`): a key write it refuses from now
/// on is never followed by an upload of that key.
fn mark_secrets(actor: &Actor, uid: Option<&str>, pending: bool) {
    debug_assert!(
        !super::e2e::is_running(actor),
        "the E2E manager runs on past the sign-out"
    );
    actor.shared.signouts.fetch_add(1, Ordering::SeqCst);
    let Some(uid) = uid else {
        return;
    };
    let sid = actor.sid.clone();
    let edited = actor.with_app(|app| {
        app.config.edit(|c| {
            for key in secret_keys(&sid, uid, pending) {
                c.mark_secret_deletion(&key);
            }
            if pending {
                unkeep_passphrase(c, &sid, uid);
            } else {
                keep_passphrase(c, &sid, uid);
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
fn purge_for(actor: &Actor, uid: Option<&str>, pending: bool) {
    let keys = uid.map_or_else(Vec::new, |uid| secret_keys(&actor.sid, uid, pending));
    actor.with_app(|app| request_purge(app, Some((&actor.shared, keys))));
}

/// The server no longer accepts the account's token (the desktop's
/// `logged_out`): forgets the credentials and the workspace, records the
/// account's secrets for deletion and purges them, shows the login screen
/// with the reason and tells the observer once the state that shows it is
/// published.
pub(super) fn logged_out(actor: &mut Actor, raw_reason: &str) {
    let Some(credentials) = actor.credentials.take() else {
        return;
    };
    let reason = reason(raw_reason);
    tracing::info!(server = %actor.sid, ?reason, "the server ended the session");
    super::e2e::stop(actor);
    mark_secrets(actor, Some(&credentials.user_id), false);
    push::login_ended(actor);
    actor.rest = None;
    cache::unsent::count_lost(actor, &credentials.user_id);
    actor.reset_workspace();
    actor.phase = AccountPhase::SignedOut {
        reason: Some(reason),
    };
    login::reload_options(actor);
    actor.publish_state();
    actor.shared.notice(AccountNotice::SignedOut { reason });
    purge_for(actor, Some(&credentials.user_id), false);
    // Nobody waits for these: they run on by themselves.
    drop(download::signed_out(actor));
    cache::purge_unasked(actor);
}

/// The server reset `uid`'s encryption keys (`e2e::keys`) and revoked every
/// login token of the user; `signouts`: the account's sign-out count when
/// the reset started. Still in that session: signs out as `logout(false)`
/// does (the token, the private key and a pending passphrase marked and
/// purged), only closing the session (no request with the dead token);
/// `reply` gets `Ok` once that is published. Signed out meanwhile (the
/// server's end of the session keeps a pending passphrase, and lists it as
/// kept): `uid`'s pending passphrase is marked, no longer kept and purged.
/// Signed in as `uid` again since: that session's token is new and its keys
/// are its own, nothing is touched. `reply` is answered after the next
/// publish in both.
pub(super) fn keys_reset(actor: &mut Actor, uid: &str, signouts: u64, reply: Reply<()>) {
    let same_session = actor.shared.signouts.load(Ordering::SeqCst) == signouts;
    let signed_in_as_uid = actor.credentials.as_ref().is_some_and(|c| c.user_id == uid);
    if same_session && signed_in_as_uid {
        return logout(actor, false, reply, false, true);
    }
    if !signed_in_as_uid {
        let sid = actor.sid.clone();
        let key = account_e2e_pending_key(&sid, uid);
        let edited = actor.with_app(|app| {
            app.config.edit(|c| {
                c.mark_secret_deletion(&key);
                unkeep_passphrase(c, &sid, uid);
            })
        });
        if let Some(Err(e)) = edited {
            tracing::warn!(server = %sid, error = %e, "the passphrase was not marked for deletion");
        }
        actor.with_app(|app| request_purge(app, Some((&actor.shared, vec![key]))));
    }
    super::rooms::answer(actor, reply, Ok(()));
}

/// The server deleted user `uid`, and with it every login token of theirs:
/// locally what [`keys_reset`] does for the session of now. Signed in as
/// `uid` (also again, since the deletion was asked): that session is dead
/// too and signed out; as another user: not touched. `reply` gets `Deleted`
/// once that is published, whatever the local part met: the account is gone.
pub(super) fn account_deleted(actor: &mut Actor, uid: &str, reply: Reply<DeletionOutcome>) {
    let (local, done) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let _ = done.await;
        let _ = reply.send(Ok(DeletionOutcome::Deleted));
    });
    let signouts = actor.shared.signouts.load(Ordering::SeqCst);
    keys_reset(actor, uid, signouts, local);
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
/// requested and the downloads and the saved data are deleted. The server
/// part (the revoke, or closing the session) runs in a spawned task; `reply`
/// gets its outcome once the deletions are done too (each at most 10 s), or
/// `Ok` at once when `removing` (`remove_server` waits for the saved data
/// itself).
/// Once the `Rustket` is gone the account goes with it: nothing changes and
/// `reply` gets `AccountStopped`. `token_dead`: the server revoked the token
/// already (the own keys' reset, the account's deletion), nothing is asked
/// with it.
fn logout(actor: &mut Actor, everywhere: bool, reply: Reply<()>, removing: bool, token_dead: bool) {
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
    // The manager first: no key write it starts from here on is uploaded.
    super::e2e::stop(actor);
    mark_secrets(actor, uid.as_deref(), true);
    push::login_ended(actor);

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
    purge_for(actor, uid.as_deref(), true);
    // The caller's answer waits for these (`download::settled`,
    // `cache::settled`).
    let removal = download::signed_out(actor);
    let saved = if token_dead {
        cache::purge_unasked(actor)
    } else {
        cache::purge(actor)
    };
    let offline = actor.offline.clone();

    let revoke = !token_dead && (everywhere || kind == Some(TokenKind::Login));
    let part = match (revoke, handle, credentials) {
        (true, Some(h), _) => ServerPart::Revoke(h),
        (true, None, Some(creds)) => match rest_with(actor, rest, creds) {
            Ok(client) => ServerPart::RevokeRest(client),
            Err(e) => {
                tracing::info!(server = %sid, error = %e, "no client to revoke the token");
                let result = if removing { Ok(()) } else { Err(e) };
                tokio::spawn(async move {
                    // `remove_server` waits for the saved data itself.
                    let saved = (!removing).then_some(saved);
                    tokio::join!(download::settled(removal), async {
                        if let Some(dir) = &saved {
                            cache::settled(&offline, dir).await;
                        }
                    });
                    let _ = reply.send(result);
                });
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
        let (result, (), ()) = tokio::join!(
            server_part(part),
            download::settled(removal),
            cache::settled(&offline, &saved)
        );
        if let Err(e) = &result {
            tracing::info!(server = %sid, error = %e, "the server did not confirm the sign-out");
        }
        if let Some(reply) = waiter {
            let _ = reply.send(result);
        }
    });
}

/// The account's REST client, or a new one for `creds`; neither for a
/// cleartext server the host does not allow (`crate::cleartext`).
fn rest_with(
    actor: &Actor,
    rest: Option<RestClient>,
    creds: Credentials,
) -> Result<RestClient, FfiError> {
    actor.check_cleartext()?;
    if let Some(rest) = rest {
        return Ok(rest);
    }
    let client = session::client(actor)?;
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
        // The server no longer knows the token: it is revoked already. Only
        // its own word says so, never a gateway's 401.
        Ok(Err(e)) if e.is_not_logged_in() => Ok(()),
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
        if let Some(error) = purge_once(&app, &writes, !requesters.is_empty()).await {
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

/// The `kept` users ([`keep_passphrase`]) whose passphrase entry `store`
/// answered not to hold (blocking). Stops at the first error (a blocked
/// store makes every call wait for its timeout): those left stay listed
/// until a later purge.
fn without_passphrase(
    store: &dyn SecretStore,
    kept: Vec<(ServerId, String)>,
) -> Vec<(ServerId, String)> {
    let mut gone = Vec::new();
    for (sid, uid) in kept {
        match store
            .get(&account_e2e_pending_key(&sid, &uid))
            .map(|v| v.map(Zeroizing::new))
        {
            Ok(Some(_)) => {}
            Ok(None) => gone.push((sid, uid)),
            Err(e) => {
                tracing::debug!(error = %e, "cannot tell whether a kept passphrase is stored");
                break;
            }
        }
    }
    gone
}

/// One purge; the log-safe error of the first failed delete. A purge with
/// something to delete, or that a sign-out `asked` for (the purge before it
/// may have cleared its marks, without having looked up its user), also
/// takes the kept users without a stored passphrase out of every server's
/// list ([`keep_passphrase`]), those an older version left included; any
/// other reads nothing. After a failed delete nothing is looked up (each
/// call of a blocked store waits for its timeout, under `writes`): the key
/// stays marked, so a later purge does it. Only the platform store's answer
/// counts: in memory an entry may be missing that the platform store holds.
///
/// `writes` is held from before the lookups until after the edit, and every
/// write of a passphrase takes it and compares the sign-out count
/// (`e2e::GuardedStore`). So a user this edit takes out has no passphrase
/// written since the lookup: a write after the edit, by a session that ended
/// and listed the user before it, finds the count raised and is refused.
async fn purge_once(
    app: &Weak<AppShared>,
    writes: &tokio::sync::Mutex<()>,
    asked: bool,
) -> Option<String> {
    let _purging = writes.lock().await;
    let (keys, kept, store) = {
        let a = app.upgrade()?;
        if a.is_closed() {
            return None;
        }
        let store = a.secrets.store()?;
        let (keys, kept) = a
            .config
            .read(|c| {
                let kept: Vec<(ServerId, String)> = c
                    .servers
                    .iter()
                    .flat_map(|e| {
                        let sid = &e.id;
                        e.e2e_kept_passphrases
                            .iter()
                            .map(move |uid| (sid.clone(), uid.clone()))
                    })
                    .collect();
                (c.pending_secret_deletions.clone(), kept)
            })
            .ok()?;
        (keys, kept, store)
    };
    if keys.is_empty() && !asked {
        return None;
    }
    let durable = store.backend() == SecretBackend::Keyring;
    let (purge, gone) = tokio::task::spawn_blocking(move || {
        let purge = purge_secrets(store.as_ref(), &keys, durable);
        let gone = if durable && purge.error.is_none() {
            without_passphrase(store.as_ref(), kept)
        } else {
            Vec::new()
        };
        (purge, gone)
    })
    .await
    .unwrap_or_else(|_| {
        let purge = SecretPurge {
            cleared: Vec::new(),
            error: Some("deleting the secrets failed".to_owned()),
        };
        (purge, Vec::new())
    });
    if !(purge.cleared.is_empty() && gone.is_empty())
        && let Some(a) = app.upgrade()
        && let Err(e) = a.config.edit(|c| {
            c.clear_secret_deletions(&purge.cleared);
            for (sid, uid) in &gone {
                unkeep_passphrase(c, sid, uid);
            }
        })
    {
        tracing::warn!(error = %e, "the outcome of a purge was not recorded");
    }
    purge.error.map(log_safe)
}

// --- removing a server ---------------------------------------------------------

/// The users whose generated E2E passphrase (not saved yet) the removal of
/// the server `e` deletes: the entry's user and every kept one, each once.
/// `encryption_pending_passphrase` answers for the same set.
pub(super) fn removal_passphrase_users(e: &ServerEntry) -> Vec<String> {
    let mut uids: Vec<String> = e.user_id.iter().cloned().collect();
    for uid in &e.e2e_kept_passphrases {
        if !uids.contains(uid) {
            uids.push(uid.clone());
        }
    }
    uids
}

/// `Rustket.remove_server`: takes the account out (it never starts again),
/// signs it out as `logout(false)` does and ends its actor (`remove`),
/// removes the server entry and purges the secrets. The secrets of the entry's user are
/// marked again with the removal, for an account whose actor stopped before
/// it could sign out.
async fn remove_server(app: &Arc<AppShared>, sid: ServerId) -> Result<(), FfiError> {
    let account = app.take_account(&sid)?;
    if let Some(account) = &account {
        let (reply, rx) = tokio::sync::oneshot::channel();
        if account
            .send(Cmd::SignOut(SignOutCmd::Remove { reply }))
            .is_ok()
        {
            // Answered once the signed-out state is published; the actor
            // ends right after. An error means it ended meanwhile. Its E2E
            // manager stopped before it counted the sign-out (`logout`).
            let _ = rx.await;
        }
        // A token write still pending (also of an actor that stopped, whose
        // manager stopped with it) stores nothing.
        account.shared.signouts.fetch_add(1, Ordering::SeqCst);
    }
    // The actor dropped its browser login when it ended; an account that
    // never ran one leaves nothing behind either.
    app.links.remove_server(&sid);
    let removed = app.config.edit(|c| {
        if let Some(e) = c.server(&sid) {
            let passphrases = removal_passphrase_users(e);
            if let Some(uid) = e.user_id.clone() {
                for key in secret_keys(&sid, &uid, true) {
                    c.mark_secret_deletion(&key);
                }
            }
            // The passphrases kept after a sign-out go with the server.
            for uid in passphrases {
                c.mark_secret_deletion(&account_e2e_pending_key(&sid, &uid));
            }
        }
        c.remove_server(&sid).is_some()
    });
    // Its actor has ended: nothing is written after this.
    app.rooms_kept.remove(&sid);
    app.finish_removal(&sid);
    // Side by side, each bounded at about 10 s (`cache::removed` with one
    // deadline for the deletions in flight and its own).
    tokio::join!(
        download::removed(app, &sid, account.as_deref()),
        cache::removed(&app.offline, &sid)
    );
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
    /// did not confirm. The account's downloads in flight stop
    /// (`NotSignedIn`) and its download directory is removed, and the data
    /// saved on this device for offline reading is deleted; the call also
    /// waits (beside the revoke, at most 10 s) until both are done. In
    /// every case except `AccountStopped`, `state()` already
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
    /// from the config. Its downloads stop and its download directory and
    /// its data saved for offline reading are removed before this returns;
    /// the two waits run side by side, each bounded at about 10 s. When a
    /// bound passes the call returns all the same and the files may still be
    /// there: a deletion still running goes on, and the next `start`'s sweep
    /// removes what is left. `UnknownServer` for an id that is not
    /// configured (or is being removed); `NotInitialized` before `start`.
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
    use crate::dto::account::AccountSnapshot;

    fn dirs() -> HostDirs {
        let base = crate::test_dirs::base("signout");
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
                    meta: LoginMeta::default(),
                    version: None,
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

    /// An account whose actor does not run, over an open platform store.
    struct Kept {
        _rk: Arc<Rustket>,
        app: Arc<AppShared>,
        store: Arc<crate::secrets::tests::TestStore>,
        opened: Arc<rustket_core::secrets::SwitchableStore>,
        sid: ServerId,
        actor: Actor,
        _cmds: tokio::sync::mpsc::UnboundedSender<Cmd>,
    }

    impl Kept {
        const URL: &str = "http://127.0.0.1:1";

        fn new() -> Self {
            let store = Arc::new(crate::secrets::tests::TestStore::default());
            let rk = Rustket::with_host_secrets(dirs(), store.clone()).unwrap();
            let app = rk.shared.clone();
            let rt = runtime::runtime().unwrap();
            rt.block_on(app.config.load()).unwrap();
            rt.block_on(app.secrets.status()).unwrap();
            let opened = app.secrets.store().unwrap();
            assert_eq!(opened.backend(), SecretBackend::Keyring);
            let sid = app
                .config
                .edit(|c| c.add_server(ServerEntry::new(Self::URL, "Chat")))
                .unwrap();
            let (actor, cmds) =
                crate::account::actor::tests::bare_actor(&app, sid.clone(), Self::URL);
            Self {
                _rk: rk,
                app,
                store,
                opened,
                sid,
                actor,
                _cmds: cmds,
            }
        }

        fn edit(&self, f: impl FnOnce(&mut AppConfig, &ServerId)) {
            self.app.config.edit(|c| f(c, &self.sid)).unwrap();
        }

        fn listed(&self) -> Vec<String> {
            let read = |c: &AppConfig| c.server(&self.sid).unwrap().e2e_kept_passphrases.clone();
            self.app.config.read(read).unwrap()
        }

        fn wait_idle(&self) {
            wait_until("the purges' end", || !purge_lock(&self.app).running);
        }

        /// Makes the next read of the store wait: told on the receiver, let
        /// go by the sender.
        fn hold_lookup(&self) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
            let (entered_tx, entered) = std::sync::mpsc::channel();
            let (release, release_rx) = std::sync::mpsc::channel();
            *self.store.get_gate.lock().unwrap() = Some((entered_tx, release_rx));
            (entered, release)
        }

        /// The store as a keys' manager of the session of now has it.
        fn guarded(&self) -> crate::account::e2e::GuardedStore {
            crate::account::e2e::GuardedStore::new(
                self.opened.clone(),
                self.app.secret_writes.clone(),
                self.actor.shared.signouts.clone(),
            )
        }

        /// The server ends `uid`'s session.
        fn end_session(&mut self, uid: &str) {
            self.actor.credentials = Some(Credentials::new(uid, "token-1"));
            // It fetches the login options in a task.
            let _rt = runtime::runtime().unwrap().enter();
            logged_out(&mut self.actor, "rejected");
        }

        /// `uid`'s login succeeded.
        fn log_in(&mut self, uid: &str) {
            let _rt = runtime::runtime().unwrap().enter();
            let client = session::client(&self.actor).unwrap();
            let result = rocketchat::rest::LoginResult {
                user_id: uid.into(),
                auth_token: "token-2".into(),
                me: None,
            };
            // Nobody waits for the login's outcome.
            drop(login::logged_in(&mut self.actor, client, result));
        }
    }

    const HELD: Duration = Duration::from_secs(10);

    /// While a purge's lookup of a listed user is held, that user signs in
    /// again, a passphrase is generated and its write begins, and the server
    /// ends that session too, which lists the user again: whatever the purge
    /// then edits, a stored passphrase has its user listed. Here the write
    /// waits for the purge and is refused, and nobody stays listed. Seen red:
    /// without the lock over the lookup, and without the count's check in
    /// `GuardedStore::set`, the passphrase was stored and its user not
    /// listed. That the lock is held over the edit too is not tested here:
    /// `purge_once` says why it is needed.
    #[test]
    fn a_passphrase_written_around_a_purge_is_never_unlisted() {
        let mut k = Kept::new();
        let (entered, release) = k.hold_lookup();
        k.end_session("u1");
        assert_eq!(k.listed(), ["u1"]);
        entered.recv_timeout(HELD).expect("nothing looked up");

        // What the next sign-in does to the config, and its keys' manager.
        k.edit(|c, sid| unkeep_passphrase(c, sid, "u1"));
        let guarded = k.guarded();
        let key = account_e2e_pending_key(&k.sid, "u1");
        let (entry, sets) = (key.clone(), k.store.sets.load(Ordering::SeqCst));
        let writer = std::thread::spawn(move || guarded.set(&entry, "generated words"));
        // Only gives a write that does not wait the time to pass its check
        // before the sign-out is counted.
        std::thread::sleep(Duration::from_millis(200));
        k.end_session("u1");
        assert_eq!(k.listed(), ["u1"]);
        release.send(()).unwrap();

        wait_until("the write's end", || writer.is_finished());
        let written = writer.join().unwrap();
        k.wait_idle();
        let stored = k.opened.get(&key).unwrap().is_some();
        assert_eq!(k.listed().contains(&"u1".to_owned()), stored, "{written:?}");
        assert!(written.is_err() && !stored);
        assert_eq!(k.store.sets.load(Ordering::SeqCst), sets);
    }

    /// Another user signs in over the saved one, whose keys' manager still
    /// writes a passphrase while the purge looks that user up: the login
    /// counted the sign-out, the write is refused. Seen red without the count
    /// in `login::logged_in`: stored, and the user not listed.
    #[test]
    fn a_passphrase_of_a_user_replaced_is_never_unlisted() {
        let mut k = Kept::new();
        k.edit(|c, sid| c.server_mut(sid).unwrap().user_id = Some("u0".into()));
        let guarded = k.guarded();
        let (entered, release) = k.hold_lookup();
        k.log_in("u1");
        assert_eq!(k.listed(), ["u0"]);
        entered.recv_timeout(HELD).expect("nothing looked up");

        let key = account_e2e_pending_key(&k.sid, "u0");
        let entry = key.clone();
        let writer = std::thread::spawn(move || guarded.set(&entry, "generated words"));
        release.send(()).unwrap();
        wait_until("the write's end", || writer.is_finished());
        let written = writer.join().unwrap();
        k.wait_idle();
        let stored = k.opened.get(&key).unwrap().is_some();
        assert_eq!(k.listed().contains(&"u0".to_owned()), stored, "{written:?}");
        assert!(written.is_err() && !stored);
    }

    /// A user signed out while a purge runs that read its lists before, with
    /// their keys still marked from an earlier sign-out: that purge clears
    /// the marks and the next one has nothing to delete, but looks the user
    /// up all the same. Seen red with that purge returning early (the first
    /// case), and with a login asking for a purge only when it marked a key
    /// (the second).
    #[test]
    fn a_user_whose_marks_another_purge_cleared_is_looked_up() {
        for replaced in [false, true] {
            let mut k = Kept::new();
            k.edit(|c, sid| {
                for key in secret_keys(sid, "u0", false) {
                    c.mark_secret_deletion(&key);
                }
                keep_passphrase(c, sid, "older");
                c.server_mut(sid).unwrap().user_id = Some("u0".into());
            });
            let (entered, release) = k.hold_lookup();
            request_purge(&k.app, None);
            entered.recv_timeout(HELD).expect("nothing looked up");
            if replaced {
                k.log_in("u1");
            } else {
                k.end_session("u0");
            }
            assert_eq!(k.listed(), ["older", "u0"]);
            release.send(()).unwrap();
            k.wait_idle();
            let marks = |c: &AppConfig| c.pending_secret_deletions.len();
            assert_eq!(k.app.config.read(marks).unwrap(), 0);
            assert!(
                k.listed().is_empty(),
                "replaced {replaced}: {:?}",
                k.listed()
            );
        }
    }

    /// A purge whose delete failed looks nobody up (a blocked store would
    /// make it wait once more under the lock); the next one does. Seen red
    /// with the lookup after a failed delete.
    #[test]
    fn a_failed_delete_looks_nobody_up() {
        let k = Kept::new();
        k.edit(|c, sid| {
            c.mark_secret_deletion(&account_secret_keys(sid, "u0")[0]);
            keep_passphrase(c, sid, "u0");
        });
        k.store.fail_delete.store(true, Ordering::SeqCst);
        let gets = k.store.gets.load(Ordering::SeqCst);
        request_purge(&k.app, None);
        k.wait_idle();
        assert_eq!(k.store.gets.load(Ordering::SeqCst), gets, "looked up");
        assert_eq!(k.listed(), ["u0"]);

        k.store.fail_delete.store(false, Ordering::SeqCst);
        request_purge(&k.app, None);
        k.wait_idle();
        assert_eq!(k.store.gets.load(Ordering::SeqCst), gets + 1);
        assert!(k.listed().is_empty());
    }

    #[derive(Debug)]
    enum Heard {
        State(AccountSnapshot),
        /// A `SignedOut` notice, with what `state()` says inside its callback.
        SignedOut(AccountSnapshot),
    }

    struct StateAtNotice {
        account: Arc<Account>,
        heard: std::sync::mpsc::Sender<Heard>,
    }

    impl crate::AccountObserver for StateAtNotice {
        fn on_state(&self, state: AccountSnapshot) -> Result<(), FfiError> {
            let _ = self.heard.send(Heard::State(state));
            Ok(())
        }
        fn on_room_list(&self, _: crate::RoomListSnapshot) -> Result<(), FfiError> {
            Ok(())
        }
        fn on_notice(&self, notice: AccountNotice) -> Result<(), FfiError> {
            if matches!(notice, AccountNotice::SignedOut { .. }) {
                let _ = self.heard.send(Heard::SignedOut(self.account.state()));
            }
            Ok(())
        }
    }

    /// The server ends the session: the host hears the signed-out state,
    /// published once, then the notice, and reads that state inside it. The
    /// actor does not run, so nothing publishes after the handler. The order
    /// of the callbacks is the order in which they were queued, so a notice
    /// raised before the publish fails whichever thread is faster.
    #[test]
    fn the_sign_out_notice_follows_its_state() {
        let mut k = Kept::new();
        k.actor.credentials = Some(Credentials::new("u1", "token-1"));
        k.actor.phase = AccountPhase::SignedIn;
        k.actor.publish_state();
        let account = Arc::new(Account {
            server_id: k.sid.clone(),
            app: Arc::downgrade(&k.app),
            shared: k.actor.shared.clone(),
        });
        let before = account.state();
        assert_eq!(before.phase, AccountPhase::SignedIn);
        let (heard_tx, heard) = std::sync::mpsc::channel();
        account.set_observer(Some(Arc::new(StateAtNotice {
            account: account.clone(),
            heard: heard_tx,
        })));
        // No delivery is left in the queue that could carry the new state.
        let (idle_tx, idle) = std::sync::mpsc::channel();
        assert!(k.app.notifier.handle().run(move || {
            let _ = idle_tx.send(());
        }));
        idle.recv_timeout(HELD).expect("the callback thread hangs");
        while heard.try_recv().is_ok() {}

        k.end_session("u1");
        let first = heard.recv_timeout(HELD).expect("no state");
        let second = heard.recv_timeout(HELD).expect("no notice");
        // The observer holds the account.
        account.set_observer(None);
        let (Heard::State(delivered), Heard::SignedOut(read)) = (&first, &second) else {
            panic!("the notice came first: {first:?}, {second:?}");
        };
        for state in [delivered, read] {
            assert_eq!(
                state.phase,
                AccountPhase::SignedOut {
                    reason: Some(SignedOutReason::Rejected)
                }
            );
            assert!(state.login.is_some() && state.me.is_none());
        }
        k.actor.publish_state();
        assert_eq!(account.state().revision, before.revision + 1);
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
            meta: LoginMeta::default(),
            version: None,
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
