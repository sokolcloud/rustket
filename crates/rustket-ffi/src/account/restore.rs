//! How an account starts: at `Rustket.start`, after `add_server` and when a
//! stopped account restarts. Restoring a signed-in account from its stored
//! token and `WaitingForSecrets` (design 3.4) are filled by slice S2; until
//! then every account starts signed out.

use std::sync::Arc;

use rustket_core::ServerId;
use rustket_core::login::LoginMeta;

use super::actor::Actor;
use super::login;
use crate::dto::account::AccountInfo;
use crate::secrets::SecretsStatus;
use crate::{AppShared, FfiError};

/// Restore commands (a token that became readable): none yet.
pub(crate) enum RestoreCmd {}

/// Results of spawned restore work (token reads): none yet.
pub(crate) enum RestoreDone {}

pub(super) fn handle(_actor: &mut Actor, cmd: RestoreCmd) {
    match cmd {}
}

pub(super) fn done(_actor: &mut Actor, done: RestoreDone) {
    match done {}
}

/// What an account starts with.
pub(crate) enum StartMode {
    /// Signed out; `meta` from the add-server probe, otherwise the login
    /// options are fetched.
    SignedOut { meta: Option<LoginMeta> },
}

/// Before the actor task runs (no runtime context): what the first published
/// state shows.
pub(super) fn prepare(actor: &mut Actor, mode: &StartMode) {
    match mode {
        StartMode::SignedOut { meta } => actor.login.meta.clone_from(meta),
    }
}

/// First thing in the actor task.
pub(super) fn start(actor: &mut Actor, mode: StartMode) {
    match mode {
        StartMode::SignedOut { meta } => {
            if meta.is_none() {
                login::reload_options(actor);
            }
        }
    }
}

/// How a stopped account starts again.
pub(super) fn restart_mode(_app: &Arc<AppShared>, _sid: &ServerId) -> StartMode {
    StartMode::SignedOut { meta: None }
}

/// A `secrets_status` call returned `status`: accounts waiting for their
/// token read it once the platform store is usable (slice S2).
pub(crate) fn secrets_checked(_app: &Arc<AppShared>, _status: SecretsStatus) {}

/// `Rustket.start` after the config and the secret store are open: one
/// account per configured server.
pub(crate) fn start_accounts(app: &Arc<AppShared>) -> Result<Vec<AccountInfo>, FfiError> {
    let servers = app
        .config
        .read(|c| c.servers.iter().map(|s| s.id.clone()).collect::<Vec<_>>())?;
    for sid in servers {
        if let Err(e) = app.spawn_account(sid.clone(), StartMode::SignedOut { meta: None }) {
            tracing::warn!(server = %sid, error = %e, "cannot start the account");
        }
    }
    Ok(app.accounts())
}
