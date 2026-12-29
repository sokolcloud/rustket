//! How an account starts (design 3.4): at `Rustket.start` and when a stopped
//! account restarts, a saved account signs in again with its stored token;
//! after `add_server` it starts signed out. A token the secret store cannot
//! read yet (Android keystore busy, iOS before the first unlock) leaves the
//! account in `WaitingForSecrets` until a question to the store for its
//! status (`secrets_status`, `Account.reconnect`, the token write of a login:
//! `AppShared::check_secrets`) finds the platform store usable.
//!
//! The token is read in a spawned task, never in the actor loop and never
//! under a lock: the secret store is a host call that may block.

use std::sync::Arc;

use rocketchat::Credentials;
use rocketchat::session::log_safe;
use rustket_core::ServerId;
use rustket_core::accounts::late_token;
use rustket_core::login::LoginMeta;
use rustket_core::secrets::{SecretBackend, SecretStore as _, secret_key};
use rustket_core::workspace::ConnectionState;

use super::actor::{Actor, Cmd, Done};
use super::{cache, lifecycle, login, session};
use crate::dto::account::{AccountInfo, AccountPhase};
use crate::secrets::{Secrets, SecretsBackend, SecretsStatus};
use crate::{AppShared, FfiError};

/// Restore commands.
pub(crate) enum RestoreCmd {
    /// The platform store is usable: an account waiting for its token reads
    /// it now (or once more after the read running).
    SecretsAvailable,
}

/// Results of spawned restore work.
pub(crate) enum RestoreDone {
    /// The token of `uid`, read in epoch `epoch`.
    Token {
        epoch: u64,
        uid: String,
        token: TokenRead,
    },
}

/// What reading a stored token found. No `Debug`: it carries the token.
pub(crate) enum TokenRead {
    Found(String),
    /// The store has no token for the account.
    Missing,
    /// The store cannot be read now.
    Unavailable,
}

#[derive(Default)]
pub(super) struct RestoreState {
    /// The user whose token is read (phases `Restoring`, `WaitingForSecrets`).
    uid: Option<String>,
    /// A token read is running.
    reading: bool,
    /// `SecretsAvailable` came during the read: read once more if it finds
    /// the store unavailable.
    again: bool,
}

impl RestoreState {
    /// The saved user whose token is still to be read.
    pub(super) fn user(&self) -> Option<&str> {
        self.uid.as_deref()
    }
}

pub(super) fn handle(actor: &mut Actor, cmd: RestoreCmd) {
    match cmd {
        // A read running in either phase (the first one runs in
        // `Restoring`) reads again if it finds the store unavailable; a new
        // read starts only while waiting.
        RestoreCmd::SecretsAvailable => match actor.phase {
            AccountPhase::Restoring | AccountPhase::WaitingForSecrets if actor.restore.reading => {
                actor.restore.again = true;
            }
            AccountPhase::WaitingForSecrets => read_token(actor),
            _ => {}
        },
    }
}

pub(super) fn done(actor: &mut Actor, done: RestoreDone) {
    match done {
        RestoreDone::Token { epoch, uid, token } => token_read(actor, epoch, &uid, token),
    }
}

/// What an account starts with.
pub(crate) enum StartMode {
    /// Signed out with the add-server probe's login options and the server
    /// version it read (`AccountInfo.server_version`).
    SignedOut {
        meta: LoginMeta,
        version: Option<String>,
    },
    /// Decided from the config and the secret store: signs in with the stored
    /// token of the saved user, otherwise signed out.
    Restore,
}

/// Before the actor task runs: what the first published state shows.
///
/// Runs under the app's `accounts` lock (from `AppShared::spawn_account`)
/// and the account's link lock: it only reads the config. No logging, no
/// host or secret-store call, no blocking; the token is read in the actor
/// task ([`start`]).
pub(super) fn prepare(actor: &mut Actor, mode: &StartMode) {
    match mode {
        StartMode::SignedOut { meta, version } => {
            actor.login.meta = Some(meta.clone());
            actor.login.server_version.clone_from(version);
        }
        StartMode::Restore => {
            let sid = actor.sid.clone();
            // A user whose token is marked for deletion signed out.
            let uid = actor
                .with_app(|app| {
                    app.config
                        .read(|c| {
                            c.server(&sid)
                                .and_then(|e| e.user_id.clone())
                                .filter(|uid| !c.is_secret_deletion_pending(&secret_key(&sid, uid)))
                        })
                        .ok()
                        .flatten()
                })
                .flatten();
            if uid.is_some() {
                actor.phase = AccountPhase::Restoring;
            }
            actor.restore.uid = uid;
        }
    }
}

/// First thing in the actor task. A saved account without a saved user
/// deletes what its directory of saved data still holds (a deletion that
/// failed, or that a process kill cut short); here rather than in
/// [`prepare`], which runs under the app's locks.
pub(super) fn start(actor: &mut Actor, mode: StartMode) {
    match mode {
        StartMode::SignedOut { .. } => {}
        StartMode::Restore if actor.phase == AccountPhase::Restoring => read_token(actor),
        StartMode::Restore => {
            cache::purge(actor);
            // Suspended, the resume fetches them.
            if !lifecycle::is_suspended(actor) {
                login::reload_options(actor);
            }
        }
    }
}

/// How a stopped account starts again. Runs under the account's link lock
/// (`Account::reconnect`): no logging, no host or secret-store call, no
/// blocking.
pub(super) fn restart_mode(_app: &Arc<AppShared>, _sid: &ServerId) -> StartMode {
    StartMode::Restore
}

/// The secret store reported `status` ([`AppShared::check_secrets`]): once
/// the platform store is usable, accounts waiting for their token read it.
pub(crate) fn secrets_checked(app: &Arc<AppShared>, status: SecretsStatus) {
    if status.backend != SecretsBackend::Platform {
        return;
    }
    for a in app.account_handles() {
        let _ = a.send(Cmd::Restore(RestoreCmd::SecretsAvailable));
    }
}

/// `Rustket.start` after the config and the secret store are open: one
/// account per configured server, restored from its stored token.
pub(crate) fn start_accounts(app: &Arc<AppShared>) -> Result<Vec<AccountInfo>, FfiError> {
    let servers = app
        .config
        .read(|c| c.servers.iter().map(|s| s.id.clone()).collect::<Vec<_>>())?;
    for sid in servers {
        if let Err(e) = app.spawn_account(sid.clone(), StartMode::Restore) {
            tracing::warn!(server = %sid, error = %e, "cannot start the account");
        }
    }
    Ok(app.accounts())
}

/// `Account.reconnect` while waiting for the token: asks the secret store
/// again (which retries the platform store while secrets are in memory) in
/// a spawned task; the actor never awaits it.
pub(super) fn retry_secrets(actor: &Actor) {
    let app = actor.app.clone();
    let sid = actor.sid.clone();
    tokio::spawn(async move {
        if let Err(e) = AppShared::check_secrets(&app).await {
            tracing::debug!(server = %sid, error = %e, "asking the secret store again failed");
        }
    });
}

/// Starts reading the token of the user being restored.
fn read_token(actor: &mut Actor) {
    let Some(uid) = actor.restore.uid.clone() else {
        return;
    };
    actor.restore.reading = true;
    actor.restore.again = false;
    let secrets = actor.with_app(|app| app.secrets.clone());
    let (sid, key) = (actor.sid.clone(), secret_key(&actor.sid, &uid));
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    tokio::spawn(async move {
        let token = match secrets {
            Some(s) => read_stored(&s, &sid, key).await,
            None => TokenRead::Unavailable,
        };
        let _ = tx.send(Done::Restore(RestoreDone::Token { epoch, uid, token }));
    });
}

/// Reads `key` from the opened store on a blocking thread. A store that is
/// not open counts as unavailable. Memory forced by a failed probe of the
/// platform store holds only tokens this process stored: no token there is
/// not "no token" (the platform store may hold it), so it is unavailable too.
async fn read_stored(secrets: &Arc<Secrets>, sid: &ServerId, key: String) -> TokenRead {
    let Some(store) = secrets.store() else {
        return TokenRead::Unavailable;
    };
    let forced = store.backend() == SecretBackend::MemoryForced;
    match tokio::task::spawn_blocking(move || store.get(&key)).await {
        Ok(Ok(Some(token))) => TokenRead::Found(token),
        Ok(Ok(None)) if forced => TokenRead::Unavailable,
        Ok(Ok(None)) => TokenRead::Missing,
        Ok(Err(e)) => {
            tracing::debug!(server = %sid, error = %log_safe(&e), "cannot read the stored token");
            TokenRead::Unavailable
        }
        Err(_) => TokenRead::Unavailable,
    }
}

fn token_read(actor: &mut Actor, epoch: u64, uid: &str, token: TokenRead) {
    actor.restore.reading = false;
    let again = std::mem::take(&mut actor.restore.again);
    let waiting = matches!(
        actor.phase,
        AccountPhase::Restoring | AccountPhase::WaitingForSecrets
    );
    if epoch != actor.epoch
        || actor.is_signed_in()
        || !waiting
        || actor.restore.uid.as_deref() != Some(uid)
    {
        tracing::debug!(server = %actor.sid, "dropping a stale token read");
        return;
    }
    match token {
        TokenRead::Found(token) => {
            let sid = actor.sid.clone();
            let creds = Credentials::new(uid, token);
            // `None` when the account signed out meanwhile.
            let creds = actor
                .with_app(|app| {
                    app.config
                        .read(|c| late_token(c, &sid, uid, Some(creds)))
                        .ok()
                        .flatten()
                })
                .flatten();
            match creds {
                Some(creds) => sign_in(actor, creds),
                None => show_login(actor),
            }
        }
        TokenRead::Missing => show_login(actor),
        TokenRead::Unavailable => {
            tracing::debug!(server = %actor.sid, "the stored token cannot be read yet");
            actor.phase = AccountPhase::WaitingForSecrets;
            if again {
                read_token(actor);
            }
        }
    }
}

/// The account signs out while restoring or waiting: no token is read for
/// it any more (a read still running is dropped by the epoch).
pub(super) fn forget(actor: &mut Actor) {
    actor.restore = RestoreState::default();
}

/// No token to restore: the login screen, with its options fetched unless
/// they are in or on their way, or the app is suspended (the resume fetches
/// them then).
fn show_login(actor: &mut Actor) {
    actor.restore.uid = None;
    actor.phase = AccountPhase::SignedOut { reason: None };
    cache::unsent::session_ended(actor);
    if !lifecycle::is_suspended(actor)
        && login::options_stale(actor)
        && !login::options_loading(actor)
    {
        login::reload_options(actor);
    }
}

/// Signs in with a stored token: no config edit, no token write. A token the
/// server refuses signs out through the session's start (`Rejected`).
fn sign_in(actor: &mut Actor, creds: Credentials) {
    actor.restore.uid = None;
    let ended = actor.login.end_for_sign_in();
    super::push::restored(actor, Actor::reset_workspace);
    cache::unsent::session_goes_on(actor, &creds.user_id);
    match session::client(actor) {
        Ok(rest) => {
            rest.set_credentials(Some(creds.clone()));
            actor.rest = Some(rest);
        }
        // The session start reports the same problem (and makes the client
        // once the server may be reached).
        Err(e) => {
            tracing::warn!(server = %actor.sid, error = %e, "no REST client for the account");
        }
    }
    actor.credentials = Some(creds);
    super::kept::begin(actor);
    actor.phase = AccountPhase::SignedIn;
    actor.ws.apply_connection(ConnectionState::Connecting);
    session::start(actor);
    // The callers whose login or wait ended see the account signed in.
    actor.publish_state();
    ended.cancel();
}
