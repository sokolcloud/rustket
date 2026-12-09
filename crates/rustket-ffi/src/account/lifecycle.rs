//! The account's lifecycle (design 4): reconnecting, shutting down, and the
//! app's background and foreground on a phone: `Rustket.suspend` closes every
//! session, `Rustket.resume` brings them back with a delta sync, and
//! `Rustket.network_changed` reconnects after a reachability change.
//!
//! While the app is suspended no account has a session or starts one: a
//! session starts only through `session::start`, which asks [`may_start`].
//! The app's flag ([`NetState`]) is set before the accounts are told and read
//! when an actor starts, so an account created or restarted meanwhile starts
//! suspended too. Told to suspend or resume, an actor matches the flag as it
//! is then, so calls racing each other end with every account agreeing with
//! it.

use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use rustket_core::workspace::ConnectionState;
use tokio::sync::oneshot;
use tokio::task::AbortHandle;

use super::actor::{Actor, Done};
use super::session::{self, Closing};
use super::{browser, login, restore, rooms};
use crate::dto::account::AccountPhase;
use crate::{AppShared, FfiError, Rustket, runtime};

/// After a suspension this long, a resumed account loads everything again
/// instead of a delta (design open question 5).
const FULL_LOAD_AFTER: Duration = Duration::from_secs(24 * 60 * 60);
/// Network changes closer than this to the last one acted on are acted on
/// at the end of the interval, once.
const APP_DEBOUNCE: Duration = Duration::from_secs(2);
/// An account acts on a network change at most once in this interval (each
/// `reconnect_now` resets the session's backoff); one inside it is acted on
/// at its end, once.
const ACCOUNT_DEBOUNCE: Duration = Duration::from_secs(10);
/// How long `suspend` waits for the accounts to take the command and then
/// for their sessions to close. Each close ends within
/// `session::CLOSE_TIMEOUT` of the account taking the command, so the close
/// of an account that takes it within the difference is always awaited.
const SUSPEND_LIMIT: Duration = Duration::from_millis(2_700);
/// How long `suspend` waits for the config to reach the disk.
const FLUSH_LIMIT: Duration = Duration::from_secs(1);

pub(crate) enum LifeCmd {
    /// Signed in: the live session reconnects now (and resyncs), or a new
    /// session starts when there is none. Signed out: the login options again
    /// when they are missing or their last fetch failed; waiting for the
    /// token, the secret store is asked again too.
    Reconnect,
    /// The `Rustket` is going: close the session and end the actor.
    Shutdown,
    /// The app went to the background or came back: the account matches the
    /// app's flag as it is now ([`follow_app`]). `reply` gets the close still
    /// running, once the state shows it.
    Suspend {
        reply: oneshot::Sender<Option<Closing>>,
    },
    /// Like `Suspend`, without a reply; with the flag clear an account that
    /// was not suspended reconnects its live session.
    Resume,
    /// The network is back or changed (already debounced for the app).
    Network,
    /// The facade's tests: the retry delay of a failed sync.
    TestRetryDelay(Duration),
}

/// Results of spawned lifecycle work.
pub(crate) enum LifeDone {
    /// The session closed by a suspension is gone; `wait` numbers the wait.
    Closed { wait: u64 },
    /// The account's network interval ended with a report waiting in it;
    /// `seq` numbers the deferral.
    NetworkDue { seq: u64 },
}

/// The account's side of the lifecycle.
#[derive(Default)]
pub(super) struct LifeState {
    /// When the app was suspended; `None` in the foreground. Wall clock: the
    /// monotonic clock stops while the device sleeps on Apple platforms.
    suspended: Option<SystemTime>,
    /// The session the last suspension closed, while it may still be
    /// closing: no new session starts before it is gone.
    closing: Option<Closing>,
    /// Numbers the waits for `closing`; a later suspension or resume makes
    /// an earlier wait stale.
    wait: u64,
    /// The earliest suspension not caught up yet: the next ready session
    /// catches up from it, the first sync that completes clears it.
    resumed_from: Option<SystemTime>,
    /// The next ready session is the one a resume started
    /// ([`take_resume_ready`]).
    resume_ready: bool,
    /// When a network change last made this account act.
    last_network: Option<Instant>,
    /// The deferred network action of the current interval: its number and
    /// its timer.
    net_due: Option<(u64, AbortHandle)>,
    /// Numbers the deferred network actions.
    net_seq: u64,
}

impl LifeState {
    /// The state of an actor starting now; `suspended` when the app is.
    pub(super) fn new(suspended: bool) -> Self {
        Self {
            suspended: suspended.then(SystemTime::now),
            ..Self::default()
        }
    }
}

/// The app's side: whether it is suspended, and the debounce of
/// `Rustket.network_changed` (design 4.2).
#[derive(Default)]
pub(crate) struct NetState {
    /// Set by `suspend` before it tells the accounts, cleared by `resume`
    /// before it tells them; read when an actor starts (under the
    /// `accounts` lock or the account's link, which the telling takes too:
    /// `AccountShared::send_life`) and when an actor is told.
    suspended: AtomicBool,
    /// The app-wide debounce. A leaf lock.
    net: Mutex<NetDebounce>,
}

#[derive(Default)]
struct NetDebounce {
    /// When a network change was last passed to the accounts.
    last: Option<Instant>,
    /// The number of the deferred pass waiting for the interval's end.
    deferred: Option<u64>,
    /// Numbers the deferred passes.
    seq: u64,
}

/// What to do with a network report.
#[derive(Debug, PartialEq)]
enum Report {
    Ignore,
    /// Tell the accounts now.
    Pass,
    /// Tell them at `at` (deferral `seq`), unless suspended or cancelled.
    Defer {
        seq: u64,
        at: Instant,
    },
}

impl NetState {
    pub(crate) fn is_suspended(&self) -> bool {
        self.suspended.load(Ordering::SeqCst)
    }

    fn debounce(&self) -> std::sync::MutexGuard<'_, NetDebounce> {
        self.net.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A report at `now`: offline (which cancels a deferred pass) and while
    /// suspended ignored; within [`APP_DEBOUNCE`] of the last pass deferred
    /// to the interval's end (one deferral per interval); otherwise passed,
    /// which starts a new interval.
    fn report(&self, online: bool, now: Instant) -> Report {
        if !online {
            self.cancel_deferred();
            return Report::Ignore;
        }
        if self.is_suspended() {
            return Report::Ignore;
        }
        let mut n = self.debounce();
        match n.last {
            Some(last) if now.saturating_duration_since(last) < APP_DEBOUNCE => {
                if n.deferred.is_some() {
                    return Report::Ignore;
                }
                n.seq += 1;
                n.deferred = Some(n.seq);
                Report::Defer {
                    seq: n.seq,
                    at: last + APP_DEBOUNCE,
                }
            }
            _ => {
                n.last = Some(now);
                n.deferred = None;
                Report::Pass
            }
        }
    }

    /// Deferral `seq` is due at `now`: whether it passes (not cancelled,
    /// not suspended); a pass starts a new interval.
    fn deferred_due(&self, seq: u64, now: Instant) -> bool {
        let mut n = self.debounce();
        if n.deferred != Some(seq) {
            return false;
        }
        n.deferred = None;
        if self.is_suspended() {
            return false;
        }
        n.last = Some(now);
        true
    }

    /// A suspension or an offline report cancels a deferred pass.
    fn cancel_deferred(&self) {
        self.debounce().deferred = None;
    }
}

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
        }
        LifeCmd::Shutdown => {
            actor.timers.abort_all();
            session::stop(actor);
            if actor.is_signed_in() {
                actor.ws.apply_connection(ConnectionState::Disconnected);
            }
            return ControlFlow::Break(());
        }
        LifeCmd::Suspend { reply } => {
            let closing = app_suspended(actor).and_then(|s| follow_app(actor, s));
            actor.publish_state();
            let _ = reply.send(closing);
        }
        LifeCmd::Resume => {
            let Some(app_suspended) = app_suspended(actor) else {
                return ControlFlow::Continue(());
            };
            let was_suspended = actor.life.suspended.is_some();
            let _ = follow_app(actor, app_suspended);
            if !was_suspended
                && actor.life.suspended.is_none()
                && let Some(h) = &actor.session.handle
            {
                // A socket that died silently may still look connected.
                h.session().reconnect_now();
            }
        }
        LifeCmd::Network => network_changed(actor, Instant::now()),
        LifeCmd::TestRetryDelay(delay) => session::set_retry_delay_for_tests(actor, delay),
    }
    ControlFlow::Continue(())
}

pub(super) fn done(actor: &mut Actor, done: LifeDone) {
    match done {
        LifeDone::Closed { wait } => {
            if wait != actor.life.wait {
                return;
            }
            actor.life.closing = None;
            if actor.session.runner.is_none() && actor.session.handle.is_none() {
                session::start(actor);
            }
        }
        LifeDone::NetworkDue { seq } => network_due(actor, seq, Instant::now()),
    }
}

/// The app's flag as it is now; `None` once the `Rustket` is gone, when the
/// actor is about to end and a `Suspend` or `Resume` still queued changes
/// nothing.
fn app_suspended(actor: &Actor) -> Option<bool> {
    actor.with_app(|app| app.net.is_suspended())
}

/// `Suspend` and `Resume` both mean "match the app's flag": the flag is read
/// when the actor handles them, so whatever order the commands of racing
/// `suspend` and `resume` calls arrive in, the last one leaves the account
/// agreeing with the final flag (it was sent after both stores). Returns the
/// close still running.
fn follow_app(actor: &mut Actor, app_suspended: bool) -> Option<Closing> {
    match (app_suspended, actor.life.suspended.is_some()) {
        (true, _) => suspend(actor),
        (false, true) => {
            resume(actor);
            None
        }
        (false, false) => None,
    }
}

/// Whether the account is suspended (the app's flag as the actor last
/// matched it).
pub(super) fn is_suspended(actor: &Actor) -> bool {
    actor.life.suspended.is_some()
}

/// Whether a session may start now: not while the app is suspended, nor
/// while the session the last suspension closed is still closing (two
/// sockets of one account at once). Asked by `session::start` only.
pub(super) fn may_start(actor: &Actor) -> bool {
    actor.life.suspended.is_none() && actor.life.closing.as_ref().is_none_or(Closing::is_done)
}

/// `session::start` was refused: a sign-in while suspended shows no
/// connection; after a resume the start follows the close
/// ([`LifeDone::Closed`]).
pub(super) fn start_refused(actor: &mut Actor) {
    if actor.life.suspended.is_some() {
        if actor.is_signed_in() {
            actor.ws.apply_connection(ConnectionState::Disconnected);
        }
        tracing::debug!(server = %actor.sid, "no session while the app is suspended");
    } else {
        tracing::debug!(server = %actor.sid, "the session starts once the old one has closed");
    }
}

/// The phase the host sees: a signed-in account is `Suspended` while the
/// app is.
pub(super) fn phase(actor: &Actor) -> AccountPhase {
    if actor.life.suspended.is_some() && actor.phase == AccountPhase::SignedIn {
        AccountPhase::Suspended
    } else {
        actor.phase.clone()
    }
}

/// Design 4.1. The session generation grows and the sync driver restarts
/// (`session::stop`), timers stop, the poll of a pending browser login stops
/// (the login stays pending), room watches go, the runner goes and the
/// session closes in the background; requests on the account's REST client
/// go on (a client of a cleartext server the host no longer allows goes,
/// `crate::cleartext`). Returns the close still running. Again while suspended: nothing
/// more. A suspension not caught up yet (`resumed_from`) is kept.
fn suspend(actor: &mut Actor) -> Option<Closing> {
    if actor.life.suspended.is_none() {
        actor.life.suspended = Some(SystemTime::now());
        actor.life.wait += 1;
        // The timers go, a deferred network action with them.
        actor.life.net_due = None;
        actor.timers.abort_all();
        browser::suspend(actor);
        rooms::drop_watches(actor);
        if let Some(closing) = session::stop(actor) {
            actor.life.closing = Some(closing);
        }
        // No session runs now: a client made while cleartext was allowed
        // goes too (`session::start` drops it the same way).
        if actor.check_cleartext().is_err() {
            actor.rest = None;
        }
        if actor.is_signed_in() {
            actor.ws.apply_connection(ConnectionState::Disconnected);
        }
        tracing::debug!(server = %actor.sid, "suspended");
    }
    actor.life.closing.clone().filter(|c| !c.is_done())
}

/// Design 4.2, for a suspended account: a new session once the old one has
/// closed; it catches up with a delta when ready ([`resync_on_ready`]), and
/// the open rooms get their watch back. Signed out, the poll of a pending
/// browser login starts again (`browser::resume`). The catch-up counts from
/// the earliest suspension not caught up yet. The last network action is
/// forgotten: the monotonic clock stops while the device sleeps.
fn resume(actor: &mut Actor) {
    let Some(at) = actor.life.suspended.take() else {
        return;
    };
    tracing::debug!(server = %actor.sid, "resuming");
    actor.life.last_network = None;
    browser::resume(actor);
    if actor.is_signed_in() {
        actor.life.resumed_from = Some(actor.life.resumed_from.map_or(at, |r| r.min(at)));
        actor.life.resume_ready = true;
        actor.ws.apply_connection(ConnectionState::Connecting);
    }
    match actor.life.closing.clone() {
        Some(closing) if !closing.is_done() => {
            actor.life.wait += 1;
            let (tx, wait) = (actor.done_tx.clone(), actor.life.wait);
            tokio::spawn(async move {
                closing.wait().await;
                let _ = tx.send(Done::Life(LifeDone::Closed { wait }));
            });
        }
        _ => {
            actor.life.closing = None;
            session::start(actor);
        }
    }
}

/// A network change that passed the app's debounce: at most once in
/// [`ACCOUNT_DEBOUNCE`], a waiting sync retry runs now, the live session
/// reconnects, a start waiting in its backoff starts again. One inside the
/// interval is acted on at its end ([`network_due`]), once.
fn network_changed(actor: &mut Actor, now: Instant) {
    if actor.life.suspended.is_some() || !actor.is_signed_in() {
        return;
    }
    if let Some(last) = actor.life.last_network
        && !account_due(Some(last), now)
    {
        defer_network(actor, last + ACCOUNT_DEBOUNCE);
        return;
    }
    let retried = session::retry_now(actor);
    let reconnected = match &actor.session.handle {
        Some(h) => {
            h.session().reconnect_now();
            true
        }
        None if session::backing_off(actor) => {
            session::start(actor);
            true
        }
        None => false,
    };
    if retried || reconnected {
        actor.life.last_network = Some(now);
        actor.life.net_due = None;
        tracing::debug!(server = %actor.sid, retried, reconnected, "network changed");
    }
}

/// Arms the action at `at`, the end of the current interval, unless one is
/// armed already.
fn defer_network(actor: &mut Actor, at: Instant) {
    if actor
        .life
        .net_due
        .as_ref()
        .is_some_and(|(_, timer)| !timer.is_finished())
    {
        return;
    }
    actor.life.net_seq += 1;
    let (tx, seq) = (actor.done_tx.clone(), actor.life.net_seq);
    let timer = actor.timers.spawn(async move {
        tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await;
        let _ = tx.send(Done::Life(LifeDone::NetworkDue { seq }));
    });
    actor.life.net_due = Some((seq, timer));
}

/// The deferred action `seq` is due at `now`: the network change is acted on
/// as if reported now (nothing while suspended; a suspension or an action
/// meanwhile made it stale).
fn network_due(actor: &mut Actor, seq: u64, now: Instant) {
    if actor.life.net_due.as_ref().is_none_or(|(s, _)| *s != seq) {
        return;
    }
    actor.life.net_due = None;
    network_changed(actor, now);
}

/// Whether an account that last acted on a network change at `last` acts
/// on one at `now`.
fn account_due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|l| now.saturating_duration_since(l) >= ACCOUNT_DEBOUNCE)
}

/// Whether a ready session runs a delta sync instead of the full load: a
/// session after a resume does, until a sync completes, when something was
/// loaded before and the earliest suspension not caught up was short
/// ([`warm_resume`]).
pub(super) fn resync_on_ready(actor: &Actor) -> bool {
    actor
        .life
        .resumed_from
        .is_some_and(|at| warm_resume(actor.ws.last_sync().is_some(), at, SystemTime::now()))
}

/// Whether a sync may be a delta from the workspace's `last_sync`: not
/// after a suspension too long for one, until a sync completes (a failed
/// full load is retried in full).
pub(super) fn delta_allowed(actor: &Actor) -> bool {
    actor.life.resumed_from.is_none() || resync_on_ready(actor)
}

/// A sync completed: the account has caught up with every suspension.
pub(super) fn caught_up(actor: &mut Actor) {
    actor.life.resumed_from = None;
    actor.life.resume_ready = false;
}

/// A session is ready: whether it is the first one a resume started, before
/// the account caught up. The suspension already started rule B's ranges
/// over (`rooms::drop_watches`), so this one keeps the rows the host
/// reported since the resume; any later session starts them over.
pub(super) fn take_resume_ready(actor: &mut Actor) -> bool {
    std::mem::take(&mut actor.life.resume_ready) && actor.life.resumed_from.is_some()
}

/// A delta suffices after a suspension from `suspended_at` until `now` when
/// a sync finished before (`synced`) and less than [`FULL_LOAD_AFTER`]
/// passed. A clock that went back loads in full.
fn warm_resume(synced: bool, suspended_at: SystemTime, now: SystemTime) -> bool {
    synced
        && now
            .duration_since(suspended_at)
            .is_ok_and(|d| d < FULL_LOAD_AFTER)
}

/// `Rustket.suspend`: marks the app suspended, tells every account, then
/// waits, all in parallel and until one deadline, for each account to take
/// the command and for its close, and for the config's flush.
async fn suspend_all(app: Arc<AppShared>) -> Result<(), FfiError> {
    if !app.config.is_loaded() {
        return Err(FfiError::not_initialized("call Rustket.start first"));
    }
    app.net.suspended.store(true, Ordering::SeqCst);
    app.net.cancel_deferred();
    let acks: Vec<_> = app
        .account_handles()
        .into_iter()
        .filter_map(|a| {
            let (reply, ack) = oneshot::channel();
            a.shared
                .send_life(LifeCmd::Suspend { reply })
                .then(|| (a.server_id.clone(), ack))
        })
        .collect();
    let deadline = tokio::time::Instant::now() + SUSPEND_LIMIT;
    let config = app.clone();
    let flush = tokio::task::spawn_blocking(move || config.config.flush(FLUSH_LIMIT));
    // Whether each account took the command and its close ended in time.
    let closed = futures::future::join_all(acks.into_iter().map(|(sid, ack)| async move {
        let closed = match tokio::time::timeout_at(deadline, ack).await {
            Ok(Ok(Some(closing))) => tokio::time::timeout_at(deadline, closing.wait())
                .await
                .is_ok(),
            // Nothing to close, or the actor ended.
            Ok(_) => true,
            Err(_) => false,
        };
        (sid, closed)
    }));
    let (flushed, closed) = tokio::join!(flush, closed);
    if !matches!(flushed, Ok(true)) {
        tracing::warn!("the config may not be saved before the app is suspended");
    }
    for (sid, _) in closed.iter().filter(|(_, closed)| !closed) {
        tracing::debug!(server = %sid, "a session was still closing when the app was suspended");
    }
    Ok(())
}

#[uniffi::export]
impl Rustket {
    /// The app goes to the background. Call it from iOS's
    /// `applicationDidEnterBackground` (inside a background task) or
    /// Android's process-lifecycle `onStop`.
    ///
    /// Every account's session closes (each within 2 s, in parallel) and
    /// the config is written to disk (within 1 s); the call returns within
    /// about 3 s whatever the network does, and runs to completion even
    /// when the caller stops waiting. A signed-in account's state then says
    /// `Suspended` (connection `Offline`, sync `Idle`); other accounts keep
    /// their phase. While suspended no account connects: a login, a stored
    /// token read or `Account.reconnect` that completes meanwhile leaves the
    /// account `Suspended` until `resume`. Requests already running (a send,
    /// a history page, a read mark, an asset) finish, and new ones are
    /// allowed; signing out works and revokes the token over REST (neither
    /// for a cleartext server the host no longer allows,
    /// `set_allow_cleartext`). The poll
    /// of a SAML or CAS browser login pauses until `resume` (its pending
    /// login stays, and links are handled as at any time).
    /// Calling it again while suspended changes nothing. `NotInitialized`
    /// before `start`.
    pub async fn suspend(&self) -> Result<(), FfiError> {
        let shared = self.shared.clone();
        runtime::run_detached(suspend_all(shared)).await
    }

    /// The app returns to the foreground. Returns at once. After `suspend`,
    /// each signed-in account connects again (once its old session has
    /// closed) and catches up with what it missed: a delta sync, or the full
    /// load when the app was suspended for 24 h or more; open rooms are
    /// brought up to date and watched again, and a visible room that is
    /// unread is marked read (with `mark_read_on_open` off, once its first
    /// unread message was reported, `Room.message_shown`). Without a
    /// `suspend` before it, every live session reconnects now (a socket
    /// that died in the background may still look connected). Does nothing before `start`.
    pub fn resume(&self) {
        if !self.shared.config.is_loaded() {
            return;
        }
        self.shared.net.suspended.store(false, Ordering::SeqCst);
        for a in self.shared.account_handles() {
            a.shared.send_life(LifeCmd::Resume);
        }
    }

    /// The device's network reachability changed; call it from the
    /// platform's reachability callback with whether a network is usable.
    /// Returns at once. Offline reports are ignored (the sessions notice by
    /// themselves), except that one drops a change still waiting for the
    /// end of the app's interval. Otherwise each signed-in account reconnects its session,
    /// restarts a connection attempt waiting in its backoff and runs a
    /// waiting sync retry now. The app acts at most once in 2 s and each
    /// account at most once in 10 s: a report inside such an interval is
    /// acted on when it ends (once, however many came), so a handover from
    /// Wi-Fi to cellular is never lost. Ignored while suspended, and a
    /// suspension drops what was waiting; nothing before `start`.
    pub fn network_changed(&self, online: bool) {
        self.network_changed_at(online, Instant::now());
    }
}

impl Rustket {
    /// `network_changed` with the moment of the report given.
    fn network_changed_at(&self, online: bool, now: Instant) {
        if !self.shared.config.is_loaded() {
            return;
        }
        match self.shared.net.report(online, now) {
            Report::Ignore => {}
            Report::Pass => tell_network(&self.shared),
            Report::Defer { seq, at } => {
                let Ok(rt) = runtime::runtime() else {
                    self.shared.net.cancel_deferred();
                    return;
                };
                let app = Arc::downgrade(&self.shared);
                rt.spawn(async move {
                    tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await;
                    if let Some(app) = app.upgrade()
                        && app.net.deferred_due(seq, Instant::now())
                    {
                        tell_network(&app);
                    }
                });
            }
        }
    }
}

fn tell_network(app: &AppShared) {
    for a in app.account_handles() {
        a.shared.send_life(LifeCmd::Network);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use rocketchat::{Credentials, RcDate};
    use rustket_core::ServerId;
    use rustket_core::sync::DeltaData;

    use tokio::sync::mpsc;

    use super::*;
    use crate::account::actor::Cmd;
    use crate::account::actor::tests::{app, bare_actor, next_done};
    use crate::account::session::SessionDone;
    use crate::account::{Account, AccountShared};
    use crate::dto::account::SyncStatus;

    const WAIT: Duration = Duration::from_secs(10);

    fn retrying(actor: &Actor) -> bool {
        matches!(session::sync_status(actor), SyncStatus::Retrying { .. })
    }

    /// A signed-in actor that is not running, and its app; the server never
    /// answers.
    fn signed_in_actor() -> (Arc<Rustket>, Arc<AppShared>, std::net::TcpListener, Actor) {
        let (rk, app, listener) = app();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (mut actor, _cmd_tx) = bare_actor(&app, ServerId("s1".into()), &url);
        actor.credentials = Some(Credentials::new("u1", "token-1"));
        actor.phase = AccountPhase::SignedIn;
        (rk, app, listener, actor)
    }

    /// The app's flag set to `suspended`, then the command that tells it.
    fn tell(actor: &mut Actor, app: &AppShared, suspended: bool) -> Option<Closing> {
        app.net.suspended.store(suspended, Ordering::SeqCst);
        let (reply, mut ack) = oneshot::channel();
        assert!(handle(actor, LifeCmd::Suspend { reply }).is_continue());
        ack.try_recv().unwrap()
    }

    /// A loaded workspace, as after a sync.
    fn synced() -> DeltaData {
        DeltaData {
            next_since: Some(RcDate::now()),
            ..DeltaData::default()
        }
    }

    /// After a resume no session starts, whoever asks, until the session
    /// the suspension closed is gone (never two sockets of one account at
    /// once); then the waiter the resume spawned posts the close and one
    /// starts.
    #[test]
    fn resume_waits_for_the_close_before_starting() {
        let (_rk, _app, _listener, mut actor) = signed_in_actor();
        let (closed, closing) = Closing::pending();
        actor.life = LifeState {
            closing: Some(closing),
            ..LifeState::new(true)
        };
        let _rt = runtime::runtime().unwrap().enter();
        assert_eq!(phase(&actor), AccountPhase::Suspended);
        assert!(handle(&mut actor, LifeCmd::Reconnect).is_continue());
        assert!(actor.session.runner.is_none());

        assert!(handle(&mut actor, LifeCmd::Resume).is_continue());
        assert_eq!(phase(&actor), AccountPhase::SignedIn);
        assert!(!may_start(&actor));
        assert!(handle(&mut actor, LifeCmd::Reconnect).is_continue());
        assert!(actor.session.runner.is_none(), "started while closing");
        let wait = actor.life.wait;
        // A stale wait (of an earlier resume) starts nothing.
        done(&mut actor, LifeDone::Closed { wait: wait - 1 });
        assert!(actor.session.runner.is_none());
        closed.send_replace(true);
        // What the resume's waiter posts once the close is done.
        let Done::Life(posted) = next_done(&mut actor) else {
            panic!("not a lifecycle result");
        };
        assert!(matches!(posted, LifeDone::Closed { wait: w } if w == wait));
        done(&mut actor, posted);
        assert!(actor.session.runner.is_some());
        assert!(actor.life.closing.is_none());
        let started = actor.session.generation;
        // A second one for the same close starts nothing more.
        done(&mut actor, LifeDone::Closed { wait });
        assert_eq!(actor.session.generation, started);
    }

    /// The 24 h rule of a warm resume, with the moments given.
    #[test]
    fn resume_after_a_day_loads_in_full() {
        let now = SystemTime::now();
        let ago = |secs: u64| now - Duration::from_secs(secs);
        assert!(warm_resume(true, ago(60), now));
        assert!(warm_resume(true, ago(24 * 3600 - 1), now));
        assert!(!warm_resume(true, ago(24 * 3600), now));
        assert!(!warm_resume(true, ago(3 * 24 * 3600), now));
        // Nothing loaded before: the full load.
        assert!(!warm_resume(false, ago(60), now));
        // The clock went back.
        assert!(!warm_resume(true, now + Duration::from_secs(60), now));
    }

    /// `resume` records the suspension's moment and the ready session's
    /// choice follows it; a short suspension before the account caught up
    /// keeps the earlier moment; a completed sync consumes it.
    #[test]
    fn resume_catches_up_from_the_earliest_suspension() {
        let (_rk, app, _listener, mut actor) = signed_in_actor();
        let _rt = runtime::runtime().unwrap().enter();
        actor.ws.apply_delta(synced());
        let day_ago = SystemTime::now() - Duration::from_secs(25 * 3600);
        actor.life = LifeState {
            suspended: Some(day_ago),
            ..LifeState::default()
        };
        assert!(handle(&mut actor, LifeCmd::Resume).is_continue());
        assert_eq!(actor.life.resumed_from, Some(day_ago));
        assert!(!resync_on_ready(&actor), "a delta over 25 h");

        // Locked again before the session was ready, back a moment later.
        tell(&mut actor, &app, true);
        tell(&mut actor, &app, false);
        assert_eq!(actor.life.resumed_from, Some(day_ago));
        assert!(!resync_on_ready(&actor), "a delta over 25 h");

        let hour_ago = SystemTime::now() - Duration::from_secs(3600);
        actor.life.resumed_from = Some(hour_ago);
        assert!(resync_on_ready(&actor));
        // A failed sync, and one of an older session, do not consume it.
        let generation = actor.session.generation;
        session::done(
            &mut actor,
            SessionDone::Resynced {
                generation,
                started: rooms::SyncStart::default(),
                delta: Box::new(Err(rocketchat::Error::Status {
                    status: 500,
                    body: String::new(),
                })),
                synced: Vec::new(),
                rooms: Vec::new(),
            },
        );
        assert_eq!(actor.life.resumed_from, Some(hour_ago));
        session::done(
            &mut actor,
            SessionDone::Resynced {
                generation: generation - 1,
                started: rooms::SyncStart::default(),
                delta: Box::new(Ok(synced())),
                synced: Vec::new(),
                rooms: Vec::new(),
            },
        );
        assert_eq!(actor.life.resumed_from, Some(hour_ago));
        // The first sync that completes consumes it.
        session::done(
            &mut actor,
            SessionDone::Resynced {
                generation,
                started: rooms::SyncStart::default(),
                delta: Box::new(Ok(synced())),
                synced: Vec::new(),
                rooms: Vec::new(),
            },
        );
        assert_eq!(actor.life.resumed_from, None);
        assert!(!resync_on_ready(&actor));

        // A short suspension alone: a delta from its moment.
        let before = SystemTime::now();
        tell(&mut actor, &app, true);
        tell(&mut actor, &app, false);
        let from = actor.life.resumed_from.unwrap();
        assert!(from >= before && from <= SystemTime::now(), "{from:?}");
        assert!(resync_on_ready(&actor));
    }

    /// `Suspend` and `Resume` match the app's flag as it is when the actor
    /// handles them, whatever order they come in.
    #[test]
    fn suspend_and_resume_follow_the_app_flag() {
        let (_rk, app, _listener, mut actor) = signed_in_actor();
        let _rt = runtime::runtime().unwrap().enter();
        // A `Resume` that arrives after a later `suspend` stored its flag.
        app.net.suspended.store(true, Ordering::SeqCst);
        assert!(handle(&mut actor, LifeCmd::Resume).is_continue());
        assert_eq!(phase(&actor), AccountPhase::Suspended);
        assert!(actor.session.runner.is_none());
        // A `Suspend` that arrives after a later `resume` cleared it.
        assert!(tell(&mut actor, &app, false).is_none());
        assert_eq!(phase(&actor), AccountPhase::SignedIn);
        assert!(
            actor.session.runner.is_some(),
            "no session after the resume"
        );
        // Stale again: nothing changes.
        let generation = actor.session.generation;
        assert!(tell(&mut actor, &app, false).is_none());
        assert_eq!(actor.session.generation, generation);
        assert!(actor.session.runner.is_some());
        tell(&mut actor, &app, true);
        assert_eq!(phase(&actor), AccountPhase::Suspended);
        assert!(actor.session.runner.is_none());
    }

    /// The app's 2 s interval where `Rustket.network_changed` applies it,
    /// with the moments given: offline and suspended reports are ignored, a
    /// report inside the interval is passed once at its end, and a
    /// suspension cancels that.
    #[test]
    fn app_network_window_is_trailing() {
        let (rk, app, _listener) = app();
        // Far ahead: the deferred passes' own timers never fire in the test.
        let t0 = Instant::now() + Duration::from_secs(3600);
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let last = || app.net.debounce().last;
        let deferred = || app.net.debounce().deferred;
        rk.network_changed_at(false, at(0));
        assert_eq!(last(), None);
        rk.network_changed_at(true, at(0));
        assert_eq!(last(), Some(at(0)));
        assert_eq!(deferred(), None);
        // Wi-Fi gone, cellular there 1.999 s later: passed at the end.
        rk.network_changed_at(false, at(1_000));
        rk.network_changed_at(true, at(1_999));
        assert_eq!(last(), Some(at(0)));
        let seq = deferred().unwrap();
        // One per interval.
        rk.network_changed_at(true, at(1_500));
        assert_eq!(deferred(), Some(seq));
        assert!(app.net.deferred_due(seq, at(2_000)));
        assert_eq!(last(), Some(at(2_000)));
        assert!(!app.net.deferred_due(seq, at(2_000)));
        // A suspension cancels a deferred pass.
        rk.network_changed_at(true, at(2_500));
        let seq = deferred().unwrap();
        let rt = runtime::runtime().unwrap();
        assert_eq!(rt.block_on(suspend_all(app.clone())), Ok(()));
        assert_eq!(deferred(), None);
        assert!(!app.net.deferred_due(seq, at(4_000)));
        // Reports while suspended are ignored.
        rk.network_changed_at(true, at(10_000));
        assert_eq!(last(), Some(at(2_000)));
        assert_eq!(deferred(), None);
        rk.resume();
        rk.network_changed_at(true, at(10_000));
        assert_eq!(last(), Some(at(10_000)));
        // Offline again before it is due: cancelled.
        rk.network_changed_at(true, at(10_500));
        let seq = deferred().unwrap();
        rk.network_changed_at(false, at(10_700));
        assert_eq!(deferred(), None);
        assert!(!app.net.deferred_due(seq, at(12_000)));
        assert_eq!(last(), Some(at(10_000)));
        // Suspended when it is due: nothing.
        rk.network_changed_at(true, at(11_000));
        let seq = deferred().unwrap();
        app.net.suspended.store(true, Ordering::SeqCst);
        assert!(!app.net.deferred_due(seq, at(12_000)));
        assert_eq!(last(), Some(at(10_000)));
    }

    /// The account's 10 s interval where it is applied, with the moments
    /// given: a waiting sync retry runs now, a report inside the interval
    /// (a handover a few seconds after the last one) arms one action for
    /// its end, and a suspension drops it.
    #[test]
    fn account_network_window_is_trailing() {
        let (_rk, app, _listener, mut actor) = signed_in_actor();
        let _rt = runtime::runtime().unwrap().enter();
        let t0 = Instant::now() + Duration::from_secs(3600);
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let retrying =
            |actor: &Actor| matches!(session::sync_status(actor), SyncStatus::Retrying { .. });
        let timer = session::set_retry_for_test(&mut actor);
        network_changed(&mut actor, at(0));
        assert!(!retrying(&actor));
        assert_eq!(actor.life.last_network, Some(at(0)));
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !timer.is_finished() {
            assert!(
                std::time::Instant::now() < deadline,
                "the retry timer runs on"
            );
            std::thread::sleep(Duration::from_millis(1));
        }

        // The handover: inside the interval, acted on at its end.
        session::set_retry_for_test(&mut actor);
        network_changed(&mut actor, at(5_000));
        assert!(retrying(&actor));
        let seq = actor.life.net_due.as_ref().unwrap().0;
        network_changed(&mut actor, at(9_999));
        assert_eq!(actor.life.net_due.as_ref().unwrap().0, seq, "a second one");
        assert!(retrying(&actor));
        network_due(&mut actor, seq, at(10_000));
        assert!(!retrying(&actor));
        assert_eq!(actor.life.last_network, Some(at(10_000)));
        assert!(actor.life.net_due.is_none());
        // Stale: nothing more.
        session::set_retry_for_test(&mut actor);
        network_due(&mut actor, seq, at(10_000));
        assert!(retrying(&actor));
        // At the interval's end a report acts at once.
        network_changed(&mut actor, at(20_000));
        assert!(!retrying(&actor));
        assert_eq!(actor.life.last_network, Some(at(20_000)));

        // A suspension drops the deferred action.
        session::set_retry_for_test(&mut actor);
        network_changed(&mut actor, at(21_000));
        let seq = actor.life.net_due.as_ref().unwrap().0;
        tell(&mut actor, &app, true);
        assert!(actor.life.net_due.is_none());
        network_due(&mut actor, seq, at(30_000));
        network_changed(&mut actor, at(30_000));
        assert_eq!(actor.life.last_network, Some(at(20_000)));
        // The resume forgets the last action: the first report acts.
        tell(&mut actor, &app, false);
        assert_eq!(actor.life.last_network, None);
        session::set_retry_for_test(&mut actor);
        network_changed(&mut actor, at(21_000));
        assert!(!retrying(&actor));
        assert_eq!(actor.life.last_network, Some(at(21_000)));
    }

    /// `suspend` asks the config writer to flush and waits for it, up to
    /// `FLUSH_LIMIT`: the file is on disk when it returns, unless the save
    /// takes longer than that. Decided by cause: a held writer shows the
    /// wait, and a save not on disk afterwards must be one that finishes
    /// later, after `suspend` waited the whole limit.
    #[test]
    fn suspend_flushes_the_config() {
        let (rk, app, _listener) = app();
        let add = |url: &str| {
            app.config
                .edit(|c| c.add_server(rustket_core::config::ServerEntry::new(url, "Chat")))
                .unwrap()
        };
        let on_disk = |id: &ServerId| {
            rustket_core::AppConfig::load(std::path::Path::new(&rk.dirs().config_dir))
                .unwrap()
                .server(id)
                .is_some()
        };
        let rt = runtime::runtime().unwrap();
        let before = app.config.flushes.load(Ordering::SeqCst);

        // The writer cannot save: `suspend` returns only after the limit.
        let held = app.config.hold();
        let first = add("https://one.example");
        let started = std::time::Instant::now();
        assert_eq!(rt.block_on(suspend_all(app.clone())), Ok(()));
        let waited = started.elapsed();
        assert_eq!(
            app.config.flushes.load(Ordering::SeqCst),
            before + 1,
            "suspend did not ask for a flush"
        );
        assert!(
            waited >= FLUSH_LIMIT,
            "suspend did not wait for the flush ({waited:?})"
        );
        assert!(!on_disk(&first), "the held writer saved");
        drop(held);

        // A free writer: on disk when `suspend` returns, or a slow save.
        let second = add("https://two.example");
        let started = std::time::Instant::now();
        assert_eq!(rt.block_on(suspend_all(app.clone())), Ok(()));
        let waited = started.elapsed();
        assert_eq!(
            app.config.flushes.load(Ordering::SeqCst),
            before + 2,
            "suspend did not ask for a flush"
        );
        if on_disk(&second) {
            return;
        }
        let asked = std::time::Instant::now();
        let saved = app.config.flush(Duration::from_secs(60));
        assert!(
            saved || asked.elapsed() >= Duration::from_secs(60),
            "the config save failed"
        );
        assert!(saved, "the config save took more than {waited:?} + 60 s");
        assert!(
            on_disk(&second),
            "the save finished without the newest config"
        );
        assert!(
            waited >= FLUSH_LIMIT,
            "suspend returned after {waited:?}, before the slow save finished"
        );
    }

    /// The design's bound on `suspend` (about 3 s whatever the network
    /// does), on the limits themselves.
    #[test]
    fn suspend_limits_fit_the_bound() {
        assert!(SUSPEND_LIMIT.max(FLUSH_LIMIT) <= Duration::from_secs(3));
        // A close given up by itself ends before `suspend` stops waiting.
        assert!(session::CLOSE_TIMEOUT < SUSPEND_LIMIT);
        assert!(FLUSH_LIMIT <= SUSPEND_LIMIT);
    }

    /// An account busy for longer than it used to be given to answer still
    /// has its close awaited: the acknowledgement and the close share one
    /// deadline. On a paused clock, which only the runtime's waits move: the
    /// test's waits and that deadline are on one clock whatever the
    /// machine's speed.
    #[test]
    fn suspend_awaits_the_close_of_an_account_that_answers_late() {
        let (_rk, app, _listener, mut actor) = signed_in_actor();
        let (closed, closing) = Closing::pending();
        let watched = closing.clone();
        actor.life.closing = Some(closing);
        // The account is in the app's map; the test plays its actor.
        let (tx, mut rx) = mpsc::unbounded_channel();
        actor.shared.link().tx = Some(tx);
        let account = Arc::new(Account {
            server_id: actor.sid.clone(),
            app: Arc::downgrade(&app),
            shared: actor.shared.clone(),
        });
        app.accounts_lock().insert(actor.sid.clone(), account);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .unwrap();
        let _rt = rt.enter();
        let suspending = rt.spawn({
            let app = app.clone();
            async move { (suspend_all(app).await, watched.is_done()) }
        });
        let cmd = rt
            .block_on(tokio::time::timeout(WAIT, rx.recv()))
            .unwrap()
            .unwrap();
        let Cmd::Life(cmd) = cmd else {
            panic!("not a lifecycle command");
        };
        // Longer than the 500 ms an acknowledgement was once waited for.
        rt.block_on(tokio::time::sleep(Duration::from_millis(700)));
        assert!(handle(&mut actor, cmd).is_continue());
        rt.block_on(tokio::time::sleep(Duration::from_millis(200)));
        closed.send_replace(true);
        let (result, was_closed) = rt
            .block_on(tokio::time::timeout(WAIT, suspending))
            .unwrap()
            .unwrap();
        assert_eq!(result, Ok(()));
        assert!(was_closed, "suspend returned before the close");
    }

    /// Only the first ready session after a resume skips rule B's restart:
    /// the flag is taken once, and a completed sync drops it. Seen to
    /// catch: `take_resume_ready` not consuming the flag (a second ready
    /// session before the catch-up would keep the reports of the first).
    #[test]
    fn resume_ready_is_taken_once() {
        let (_rk, app, _listener, mut actor) = signed_in_actor();
        let _rt = runtime::runtime().unwrap().enter();
        assert!(!take_resume_ready(&mut actor));
        tell(&mut actor, &app, true);
        tell(&mut actor, &app, false);
        assert!(take_resume_ready(&mut actor));
        assert!(!take_resume_ready(&mut actor));
        tell(&mut actor, &app, true);
        tell(&mut actor, &app, false);
        caught_up(&mut actor);
        assert!(!take_resume_ready(&mut actor));
    }

    /// After a suspension too long for a delta, every sync is the full load
    /// until one completes: a failed full load is not retried as a delta.
    #[test]
    fn no_delta_after_a_day_until_a_sync_completes() {
        let (_rk, _app, _listener, mut actor) = signed_in_actor();
        let _rt = runtime::runtime().unwrap().enter();
        actor.ws.apply_delta(synced());
        assert!(delta_allowed(&actor));
        actor.life.resumed_from = Some(SystemTime::now() - Duration::from_secs(25 * 3600));
        assert!(!delta_allowed(&actor));
        let generation = actor.session.generation;
        session::done(
            &mut actor,
            SessionDone::Resynced {
                generation,
                started: rooms::SyncStart::default(),
                delta: Box::new(Ok(synced())),
                synced: Vec::new(),
                rooms: Vec::new(),
            },
        );
        assert!(delta_allowed(&actor));
    }

    /// A report just inside the account's interval: the real timer posts
    /// the deferred action at its end and the actor acts on it.
    #[test]
    fn account_deferral_is_delivered() {
        let (_rk, _app, _listener, mut actor) = signed_in_actor();
        let _rt = runtime::runtime().unwrap().enter();
        let now = Instant::now();
        actor.life.last_network = Some(now - Duration::from_millis(9_950));
        session::set_retry_for_test(&mut actor);
        network_changed(&mut actor, now);
        assert!(retrying(&actor));
        let seq = actor.life.net_due.as_ref().unwrap().0;
        let Done::Life(due) = next_done(&mut actor) else {
            panic!("not a lifecycle result");
        };
        assert!(matches!(due, LifeDone::NetworkDue { seq: s } if s == seq));
        done(&mut actor, due);
        assert!(!retrying(&actor), "the deferred action did not act");
        assert!(actor.life.net_due.is_none());
    }

    /// An action after the interval makes a deferral pending in it stale:
    /// its due, later and outside the new interval, does nothing.
    #[test]
    fn stale_account_deferral_does_nothing() {
        let (_rk, _app, _listener, mut actor) = signed_in_actor();
        let _rt = runtime::runtime().unwrap().enter();
        let t0 = Instant::now() + Duration::from_secs(3600);
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        session::set_retry_for_test(&mut actor);
        network_changed(&mut actor, at(0));
        session::set_retry_for_test(&mut actor);
        network_changed(&mut actor, at(5_000));
        let seq = actor.life.net_due.as_ref().unwrap().0;
        network_changed(&mut actor, at(10_000));
        assert!(!retrying(&actor));
        assert!(actor.life.net_due.is_none());
        session::set_retry_for_test(&mut actor);
        network_due(&mut actor, seq, at(25_000));
        assert!(retrying(&actor), "a stale deferral acted");
        assert_eq!(actor.life.last_network, Some(at(10_000)));
    }

    /// A report inside the app's interval is passed by the deferral's own
    /// task at the interval's end.
    #[test]
    fn app_deferral_is_delivered() {
        let (rk, app, _listener) = app();
        let now = Instant::now();
        let first = now - Duration::from_millis(1_950);
        rk.network_changed_at(true, first);
        rk.network_changed_at(true, now);
        assert!(app.net.debounce().deferred.is_some());
        let deadline = Instant::now() + WAIT;
        while app.net.debounce().last == Some(first) {
            assert!(Instant::now() < deadline, "the deferred pass never came");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.net.debounce().deferred.is_none());
    }

    /// Lifecycle commands reach an account marked stopped, which refuses
    /// other commands: an actor restarted meanwhile gets them.
    #[test]
    fn lifecycle_commands_reach_a_stopped_account() {
        let (_rk, app, _listener) = app();
        let shared = AccountShared::new(ServerId("s1".into()), app.notifier.handle());
        let (tx, mut rx) = mpsc::unbounded_channel();
        shared.link().tx = Some(tx);
        shared.stopped.store(true, Ordering::SeqCst);
        assert_eq!(
            shared.send(Cmd::Life(LifeCmd::Reconnect)),
            Err(FfiError::AccountStopped)
        );
        assert!(shared.send_life(LifeCmd::Resume));
        assert!(matches!(rx.try_recv(), Ok(Cmd::Life(LifeCmd::Resume))));
        assert!(rx.try_recv().is_err());
    }

    /// With the `Rustket` gone the actor is about to end: a `Resume` or
    /// `Suspend` still queued changes nothing and starts nothing.
    #[test]
    fn queued_suspend_and_resume_do_nothing_once_the_app_is_gone() {
        let (rk, app, _listener, mut actor) = signed_in_actor();
        actor.life = LifeState::new(true);
        let weak = Arc::downgrade(&app);
        drop((rk, app));
        assert!(weak.upgrade().is_none(), "the app is still held");
        let _rt = runtime::runtime().unwrap().enter();
        assert!(handle(&mut actor, LifeCmd::Resume).is_continue());
        assert!(actor.session.runner.is_none());
        assert_eq!(phase(&actor), AccountPhase::Suspended);

        actor.life = LifeState::default();
        let generation = actor.session.generation;
        let (reply, mut ack) = oneshot::channel();
        assert!(handle(&mut actor, LifeCmd::Suspend { reply }).is_continue());
        assert!(ack.try_recv().unwrap().is_none());
        assert_eq!(phase(&actor), AccountPhase::SignedIn);
        assert_eq!(actor.session.generation, generation);
    }
}
