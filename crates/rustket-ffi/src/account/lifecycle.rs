//! The account's lifecycle: reconnecting and shutting down. Suspending in the
//! background and resuming (design 4.1, 4.2) are filled by slice S5.

use std::ops::ControlFlow;

use rustket_core::workspace::ConnectionState;

use super::actor::Actor;
use super::{login, restore, session};
use crate::dto::account::AccountPhase;

pub(crate) enum LifeCmd {
    /// Signed in: the live session reconnects now (and resyncs), or a new
    /// session starts when there is none. Signed out: the login options again
    /// when they are missing or their last fetch failed; waiting for the
    /// token, the secret store is asked again too.
    Reconnect,
    /// The `Rustket` is going: close the session and end the actor.
    Shutdown,
}

/// Suspension state (slice S5).
#[derive(Default)]
pub(super) struct LifeState {}

/// The app-wide debounce of `Rustket.network_changed` (design 4.2): empty
/// until slice S5.
#[derive(Default)]
pub(crate) struct NetState {}

pub(super) fn handle(actor: &mut Actor, cmd: LifeCmd) -> ControlFlow<()> {
    match cmd {
        LifeCmd::Reconnect => {
            if actor.is_signed_in() {
                // As the desktop's `RetryConnection`: the session keeps its
                // state and catches up with a delta; a new one only when
                // there is none (failed start, ended, still starting).
                match &actor.session.handle {
                    Some(h) => h.session().reconnect_now(),
                    None => session::start(actor),
                }
            } else {
                if actor.phase == AccountPhase::WaitingForSecrets {
                    restore::retry_secrets(actor);
                }
                if login::options_stale(actor) {
                    login::reload_options(actor);
                }
            }
            ControlFlow::Continue(())
        }
        LifeCmd::Shutdown => {
            actor.timers.abort_all();
            session::stop(actor);
            if actor.is_signed_in() {
                actor.ws.apply_connection(ConnectionState::Disconnected);
            }
            ControlFlow::Break(())
        }
    }
}

/// Whether a ready session runs a delta sync instead of the full load (a warm
/// resume, slice S5).
pub(super) fn resync_on_ready(_actor: &Actor) -> bool {
    false
}
