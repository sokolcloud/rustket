//! Signing out (design 3.10). Here: the server ended the session (a revoked
//! or rejected token, `force_logout`), the desktop's `logged_out`. Signing
//! out on request (`Account.logout`), purging stored secrets and removing a
//! server are filled by slice S6.

use rustket_core::accounts::account_secret_keys;

use super::actor::Actor;
use super::login;
use crate::dto::account::{AccountNotice, AccountPhase, SignedOutReason};

/// Sign-out commands (`Account.logout`): none yet.
pub(crate) enum SignOutCmd {}

/// Results of spawned sign-out work (revoking, purging): none yet.
pub(crate) enum SignOutDone {}

pub(super) fn handle(_actor: &mut Actor, cmd: SignOutCmd) {
    match cmd {}
}

pub(super) fn done(_actor: &mut Actor, done: SignOutDone) {
    match done {}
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

/// The server no longer accepts the account's token (the desktop's
/// `logged_out`): forgets the credentials and the workspace, records the
/// token for deletion so that it is never restored, shows the login screen
/// with the reason and tells the observer. Deleting the token from the store
/// is slice S6 (the pending deletion stays recorded until then).
pub(super) fn logged_out(actor: &mut Actor, raw_reason: &str) {
    let Some(credentials) = actor.credentials.take() else {
        return;
    };
    let reason = reason(raw_reason);
    tracing::info!(server = %actor.sid, ?reason, "the server ended the session");
    let sid = actor.sid.clone();
    let uid = credentials.user_id.clone();
    let edited = actor.with_app(|app| {
        app.config.edit(|c| {
            for key in account_secret_keys(&sid, &uid) {
                c.mark_secret_deletion(&key);
            }
        })
    });
    if let Some(Err(e)) = edited {
        tracing::warn!(server = %sid, error = %e, "the token was not marked for deletion");
    }
    actor.rest = None;
    actor.reset_workspace();
    actor.phase = AccountPhase::SignedOut {
        reason: Some(reason),
    };
    actor.shared.notice(AccountNotice::SignedOut { reason });
    login::reload_options(actor);
}
