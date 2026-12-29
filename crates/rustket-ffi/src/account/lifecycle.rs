//! The account's lifecycle (design 4): reconnecting, shutting down, and the
//! app's background and foreground on a phone: `Rustket.suspend` closes every
//! session, `Rustket.resume` brings them back with a delta sync, and
//! `Rustket.network_changed` reconnects after a reachability change.
//!
//! While the app is suspended no account has a session or starts one: a
//! session starts only through `session::start`, which asks [`may_start`].
//! Nor does a restored account without a user or a token fetch its login
//! options then: the resume does ([`resume`]); a host's own request for them
//! is served.
//! The app's flag ([`NetState`]) is set before the accounts are told and read
//! when an actor starts, so an account created or restarted meanwhile starts
//! suspended too. Told to suspend or resume, an actor matches the flag as it
//! is then, so calls racing each other end with every account agreeing with
//! it.
//!
//! Once an account has answered a suspension it is at rest ([`at_rest`]):
//! until the resume it neither opens nor writes its offline cache
//! (`cache::pass`). An account that starts while the app is suspended is at
//! rest from the start, but not in a process that `begin_suspended`: nothing
//! was answered there, and its saved data is opened.

use std::ops::ControlFlow;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use rustket_core::cache::CacheHandle;
use rustket_core::workspace::ConnectionState;
use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;

use super::actor::{Actor, Done};
use super::session::{self, Closing};
use super::{browser, cache, login, restore, rooms};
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
/// for their sessions to close and their token writes to end. Each close
/// ends within `session::CLOSE_TIMEOUT` of the account taking the command, so
/// the close of an account that takes it within the difference is always
/// awaited.
const SUSPEND_LIMIT: Duration = Duration::from_millis(2_700);
/// How long `suspend` waits for the config to reach the disk, from the
/// accounts' answers (never past [`SUSPEND_LIMIT`]: the answers are waited
/// for that much shorter).
const FLUSH_LIMIT: Duration = Duration::from_secs(1);
/// How long `suspend` waits for an account's saved data to reach the disk
/// (never past [`SUSPEND_LIMIT`]).
const CACHE_FLUSH: Duration = Duration::from_secs(1);
/// The debug line about an account whose saved data may lack something.
const NOT_SAVED: &str = "the offline data may not be saved before the app is suspended";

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
    /// running and the open offline cache, once the state shows it; with a
    /// cache open, at the end of the batch ([`answer_suspends`]).
    Suspend { reply: oneshot::Sender<SuspendAck> },
    /// Like `Suspend`, without a reply; with the flag clear an account that
    /// was not suspended reconnects its live session.
    Resume,
    /// The network is back or changed (already debounced for the app).
    Network,
    /// The facade's tests: the retry delay of a failed sync.
    TestRetryDelay(Duration),
}

/// An account's answer to `Suspend`.
pub(crate) struct SuspendAck {
    /// The session's close still running.
    pub(crate) closing: Option<Closing>,
    /// The account's open offline cache, its last batch of the suspension
    /// queued: `suspend` waits for it to reach the disk (bounded).
    pub(crate) cache: Option<CacheHandle>,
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
    /// This suspension was answered ([`at_rest`]).
    answered: bool,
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
    /// `Suspend` replies held for the end of the batch, with the close each
    /// one answers ([`answer_suspends`]).
    acks: Vec<(oneshot::Sender<SuspendAck>, Option<Closing>)>,
}

impl LifeState {
    /// The state of an actor starting now; `suspended` when the app is.
    pub(super) fn new(suspended: bool) -> Self {
        Self {
            suspended: suspended.then(SystemTime::now),
            ..Self::default()
        }
    }

    /// [`Self::new`] for the app as it is now. The flags are read apart: a
    /// `suspend` between the two reads tells the account too.
    pub(super) fn starting(net: &NetState) -> Self {
        let suspended = net.is_suspended();
        Self {
            answered: suspended && !net.begun.load(Ordering::SeqCst),
            ..Self::new(suspended)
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
    /// Suspended by `begin_suspended` only: no `suspend` was called since.
    begun: AtomicBool,
    /// The app-wide debounce. A leaf lock.
    net: Mutex<NetDebounce>,
    /// The next guarded call panics with `net` locked.
    #[cfg(test)]
    fault: AtomicBool,
}

/// The payload of the tests' panics: never in a log line.
#[cfg(test)]
pub(super) const FAULT: &str = "payload that quotes a value";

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

    /// Panics once when `fault` is set, with the debounce's lock held.
    #[cfg(test)]
    fn trip(&self) {
        if self.fault.swap(false, Ordering::SeqCst) {
            let _held = self.debounce();
            panic!("{FAULT}");
        }
    }

    /// Sets the app's flag as `suspend` and `resume` do.
    #[cfg(test)]
    pub(crate) fn set_suspended_for_tests(&self, on: bool) {
        self.suspended.store(on, Ordering::SeqCst);
    }

    /// Sets the app's flags as `begin_suspended` does.
    #[cfg(test)]
    pub(crate) fn begin_for_tests(&self) {
        self.begun.store(true, Ordering::SeqCst);
        self.suspended.store(true, Ordering::SeqCst);
    }
}

pub(super) fn handle(actor: &mut Actor, cmd: LifeCmd) -> ControlFlow<()> {
    match cmd {
        LifeCmd::Reconnect => {
            if actor.is_signed_in() {
                if session::try_runs(actor) {
                    return ControlFlow::Continue(());
                }
                session::renew_rest(actor);
                // As the desktop's `RetryConnection`: the session keeps its
                // state and catches up with a delta; a new one only when
                // there is none (failed start, ended) or its start waits.
                match &actor.session.handle {
                    Some(h) => h.session().reconnect_now(),
                    None => session::start(actor),
                }
            } else {
                if actor.phase == AccountPhase::WaitingForSecrets {
                    restore::retry_secrets(actor);
                }
                login::refresh_options(actor);
            }
        }
        LifeCmd::Shutdown => {
            actor.timers.abort_all();
            session::stop(actor);
            rooms::stop_uploads(actor);
            if actor.is_signed_in() {
                actor.ws.apply_connection(ConnectionState::Disconnected);
            }
            cache::close(actor);
            return ControlFlow::Break(());
        }
        LifeCmd::Suspend { reply } => {
            let closing = app_suspended(actor).and_then(|s| follow_app(actor, s));
            actor.publish_state();
            if cache::is_open(actor) || cache::is_opening(actor) {
                // Answered once this batch's changes are queued for the disk;
                // with the open in flight, at the end of the batch that
                // installs it (its pass writes everything), fails it or
                // purges it. `suspend_all`'s deadline bounds the wait: an
                // answer after it changes nothing for the caller (the
                // account is suspended all the same; its close is then not
                // awaited).
                actor.life.acks.push((reply, closing));
            } else {
                if cache::unsent::is_unwritten(actor) {
                    tracing::debug!(server = %actor.sid, "{NOT_SAVED}");
                }
                // The pass of this batch opens nothing (`at_rest`).
                actor.life.answered = true;
                let _ = reply.send(SuspendAck {
                    closing,
                    cache: None,
                });
            }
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
                session::renew_rest(actor);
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

/// The end of `after_batch`, after the batch's pass queued what it
/// collected and everything was published: the held `Suspend` replies get
/// the open cache, with its last batch of the suspension queued first
/// (`cache::suspended`). While the cache is still being opened they wait
/// for the batch that ends the open. The disk work is `suspend_all`'s,
/// never the actor's.
pub(super) fn answer_suspends(actor: &mut Actor) {
    if actor.life.acks.is_empty() || cache::is_opening(actor) {
        return;
    }
    let cache = cache::suspended(actor);
    actor.life.answered = true;
    for (reply, closing) in std::mem::take(&mut actor.life.acks) {
        let _ = reply.send(SuspendAck {
            closing,
            cache: cache.clone(),
        });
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

/// Whether the account's suspension was answered, or `suspend` gave its
/// answer up: the process may be frozen or killed for touching a file from
/// now on, so the offline cache is neither opened nor written until the
/// resume. False between a suspension that came without a reply (a `Resume`
/// that found the flag set) and the `Suspend` that follows it.
pub(super) fn at_rest(actor: &Actor) -> bool {
    let life = &actor.life;
    let given_up = !life.acks.is_empty() && life.acks.iter().all(|(reply, _)| reply.is_closed());
    life.suspended.is_some() && (life.answered || given_up)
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
/// session closes in the background, an online one after saying away
/// (`session::stop_for_suspend`); requests on the account's REST client
/// go on (a client of a cleartext server the host no longer allows goes,
/// `crate::cleartext`). Returns the close still running. Again while suspended: nothing
/// more. A suspension not caught up yet (`resumed_from`) is kept. A message
/// search that is not over stops at the end of the batch (`search::drive`
/// finds no client while suspended).
pub(super) fn suspend(actor: &mut Actor) -> Option<Closing> {
    if actor.life.suspended.is_none() {
        actor.life.suspended = Some(SystemTime::now());
        actor.life.answered = false;
        actor.life.wait += 1;
        // The timers go, a deferred network action with them.
        actor.life.net_due = None;
        actor.timers.abort_all();
        actor.login.suspend();
        super::kept::suspend(actor);
        browser::suspend(actor);
        super::find::suspended(actor);
        super::calls::suspended(actor);
        rooms::drop_watches(actor);
        // Before the session, and the keys' manager with it, stops.
        rooms::suspending(actor);
        if let Some(closing) = session::stop_for_suspend(actor) {
            actor.life.closing = Some(closing);
        }
        // The account's own client: the session has ended its waits itself.
        if let Some(rest) = &actor.rest {
            rest.end_waits();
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
/// browser login starts again (`browser::resume`) and missing login options
/// are fetched. The catch-up counts from the earliest suspension not caught
/// up yet. The last network action is forgotten: the monotonic clock stops
/// while the device sleeps.
fn resume(actor: &mut Actor) {
    let Some(at) = actor.life.suspended.take() else {
        return;
    };
    tracing::debug!(server = %actor.sid, "resuming");
    actor.life.last_network = None;
    // The connections of before the suspension are likely dead.
    session::renew_rest(actor);
    browser::resume(actor);
    cache::try_again(actor);
    if actor.is_signed_in() {
        actor.life.resumed_from = Some(actor.life.resumed_from.map_or(at, |r| r.min(at)));
        actor.life.resume_ready = true;
        actor.ws.apply_connection(ConnectionState::Connecting);
    } else if matches!(actor.phase, AccountPhase::SignedOut { .. }) {
        // Not fetched while suspended (`restore`), and a fetch from before
        // the suspension may hang on a dead socket. An account whose token
        // is still being read fetches them only if it finds none.
        login::refresh_options(actor);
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
/// reconnects, a session that is starting (a try that runs or its backoff)
/// starts anew. One inside the interval is acted on at its end
/// ([`network_due`]), once. A signed-out account asks again for the login
/// options it could not fetch.
fn network_changed(actor: &mut Actor, now: Instant) {
    if actor.life.suspended.is_some() {
        return;
    }
    if !actor.is_signed_in() {
        login::network_changed(actor);
        return;
    }
    if let Some(last) = actor.life.last_network
        && !account_due(Some(last), now)
    {
        defer_network(actor, last + ACCOUNT_DEBOUNCE);
        return;
    }
    // First: the sync below must not wait on a connection of the old network.
    session::renew_rest(actor);
    let retried = session::retry_now(actor);
    let reconnected = match &actor.session.handle {
        Some(h) => {
            h.session().reconnect_now();
            true
        }
        None if actor.session.runner.is_some() => {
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
/// the command, for its close, its saved data's flush ([`save`]) and its
/// token writes under way (`login::TokenWrites`), and for the config's
/// flush, asked for once the accounts have answered; last for the deletions
/// of saved data under way.
async fn suspend_all(app: Arc<AppShared>) -> Result<(), FfiError> {
    if !app.config.is_loaded() {
        return Err(FfiError::not_initialized("call Rustket.start first"));
    }
    app.net.suspended.store(true, Ordering::SeqCst);
    app.net.begun.store(false, Ordering::SeqCst);
    app.net.cancel_deferred();
    // Closed once every account has answered, or its answer is given up.
    let (answering, mut answered) = mpsc::channel::<()>(1);
    let acks: Vec<_> = app
        .account_handles()
        .into_iter()
        .map(|a| {
            let answering = answering.clone();
            let (reply, ack) = oneshot::channel();
            // Not taken by an actor that ended: the answer fails at once, and
            // a token write it left is awaited all the same. One account's
            // panic counts the same and spares the others.
            guard(SUSPEND, || {
                a.shared.send_life(LifeCmd::Suspend { reply });
            });
            let written = a.shared.token_writes.ended();
            (a.server_id.clone(), ack, answering, written)
        })
        .collect();
    drop(answering);
    let deadline = tokio::time::Instant::now() + SUSPEND_LIMIT;
    let config = app.clone();
    // After the answers: an edit of a login an actor was handling when the
    // command came is queued by then. An account that does not answer leaves
    // the flush its whole limit; the writer saves by itself meanwhile.
    let flush = async {
        let _ = tokio::time::timeout_at(deadline - FLUSH_LIMIT, answered.recv()).await;
        let rooms = config.clone();
        flush_both(
            move || config.config.flush(FLUSH_LIMIT),
            move || {
                let left = rooms.rooms_kept.flush_within(FLUSH_LIMIT);
                left.is_some_and(|l| l.is_empty())
            },
        )
        .await
    };
    // Whether each account took the command and its close ended in time.
    let closed = futures::future::join_all(acks.into_iter().map(
        |(sid, ack, answering, written)| async move {
            let answer = tokio::time::timeout_at(deadline, ack).await;
            drop(answering);
            let closed = match answer {
                Ok(Ok(SuspendAck { closing, cache })) => {
                    let close = async {
                        match closing {
                            Some(c) => tokio::time::timeout_at(deadline, c.wait()).await.is_ok(),
                            None => true,
                        }
                    };
                    let (closed, saved) = tokio::join!(close, save(cache, deadline));
                    if !saved {
                        tracing::debug!(server = %sid, "{NOT_SAVED}");
                    }
                    closed
                }
                // The actor ended.
                Ok(Err(_)) => true,
                // No answer by the deadline (busy, or its cache still opening):
                // the account is suspended all the same, its close is not
                // awaited and nothing of its saved data is flushed here.
                Err(_) => {
                    tracing::debug!(server = %sid, "{NOT_SAVED}");
                    false
                }
            };
            // Looked at only after the answer: every login the actor took before
            // the command has counted its write by then. The write runs meanwhile
            // by itself, so waiting for it last takes no longer.
            if tokio::time::timeout_at(deadline, written).await.is_err() {
                tracing::debug!(
                    server = %sid,
                    "the sign-in may not be saved before the app is suspended"
                );
            }
            (sid, closed)
        },
    ));
    let ((flushed, rooms_flushed), closed) = tokio::join!(flush, closed);
    // Looked at only after the answers: a sign-out an actor took before the
    // command has started its deletion by then. The deletions run by
    // themselves, so waiting for them last takes no longer.
    let deleted = app.offline.wait_all_free();
    if tokio::time::timeout_at(deadline, deleted).await.is_err() {
        tracing::debug!("offline data is still being deleted when the app is suspended");
    }
    if !flushed {
        tracing::warn!("the config may not be saved before the app is suspended");
    }
    if !rooms_flushed {
        tracing::warn!("newly seen encrypted rooms may not be saved");
    }
    for (sid, _) in closed.iter().filter(|(_, closed)| !closed) {
        tracing::debug!(server = %sid, "a session was still closing when the app was suspended");
    }
    Ok(())
}

/// Runs two waits for writers side by side on blocking threads, so that a slow
/// one takes no time from the other. Whether each got there.
async fn flush_both(
    config: impl FnOnce() -> bool + Send + 'static,
    rooms: impl FnOnce() -> bool + Send + 'static,
) -> (bool, bool) {
    let (config, rooms) = tokio::join!(
        tokio::task::spawn_blocking(config),
        tokio::task::spawn_blocking(rooms),
    );
    (config.unwrap_or(false), rooms.unwrap_or(false))
}

/// Waits until what `cache` has queued is on disk, on a blocking thread, at
/// most [`CACHE_FLUSH`] and never past `deadline`. Whether it got there;
/// true without a cache.
async fn save(cache: Option<CacheHandle>, deadline: tokio::time::Instant) -> bool {
    let Some(cache) = cache else {
        return true;
    };
    let limit = flush_limit(deadline, tokio::time::Instant::now());
    let flush = tokio::task::spawn_blocking(move || cache.flush_blocking(limit));
    matches!(tokio::time::timeout_at(deadline, flush).await, Ok(Ok(true)))
}

/// How long a flush that starts at `now` may wait: [`CACHE_FLUSH`], cut at
/// `deadline`.
fn flush_limit(deadline: tokio::time::Instant, now: tokio::time::Instant) -> Duration {
    CACHE_FLUSH.min(deadline.saturating_duration_since(now))
}

/// Runs `f`, the work of exported call `call` (or its part for one account),
/// that has no error to return: a panic would end an iOS app (the Swift
/// bindings call it with `try!`). It is logged by the call's name only, the
/// payload may quote a value.
///
/// What it leaves is usable: every lock taken here takes a poisoned one as it
/// is, and an account not told of a suspension's end or a network change is
/// told by the next `resume` or report.
fn guard(call: &'static str, f: impl FnOnce()) {
    if catch_unwind(AssertUnwindSafe(f)).is_err() {
        tracing::error!(call, "a call panicked");
    }
}

#[uniffi::export]
impl Rustket {
    /// The app goes to the background. Call it from iOS's
    /// `applicationDidEnterBackground` (inside a background task) or
    /// Android's process-lifecycle `onStop`.
    ///
    /// Every account's session closes (each within 2 s, in parallel), what
    /// each account's offline cache has collected is written to disk
    /// (within 1 s each, in parallel; an account whose cache is still being
    /// opened waits for the open first), the saved data of an account that
    /// signed out or was removed is gone, the token of a sign-in just made
    /// reaches the secret store and the config is written to disk
    /// (within 1 s); the call returns within about 3 s whatever the network
    /// or the secret store does, and runs to completion even when the caller
    /// stops waiting.
    /// Not promised to be on disk when it returns: what an account holds
    /// back in the pause after a failed write, a thread timeline that a
    /// failed write carried (saved again only at that thread's next
    /// change), the data of an account whose answer or flush passed the
    /// bound (a debug line "the offline data may not be saved before the
    /// app is suspended" names its server), a token whose write passed it
    /// (the same with "the sign-in may not be saved before the app is
    /// suspended"; the write goes on), and the token of a login whose answer
    /// the account takes only after the suspension. A signed-in account's state then says
    /// `Suspended` (connection `Offline`, sync `Idle`); other accounts keep
    /// their phase. While suspended no account connects: a login, a stored
    /// token read or `Account.reconnect` that completes meanwhile leaves the
    /// account `Suspended` until `resume`, which is also when its offline
    /// cache is opened or written again. Once this returned, nothing opens or
    /// writes one, but for an open, a write or a deletion (which first
    /// writes what was queued) that was still running at the bound; a
    /// sign-out, a sign-in or a removal while suspended deletes saved data
    /// then (for a host that keeps what is unsent without `while_suspended`
    /// only its own `logout` and `remove_server`, the others at `resume`,
    /// unless the saved data was still being opened).
    /// Requests already running (a send,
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
    /// that died in the background may still look connected). Before
    /// `start` it only undoes `begin_suspended`.
    pub fn resume(&self) {
        self.guarded(RESUME, || {
            // Cleared first, also before `start`: an account that `start` sets
            // up after this reads it as cleared, one set up before is in the
            // list (the flag is read under the `accounts` lock that the list
            // takes).
            self.shared.net.suspended.store(false, Ordering::SeqCst);
            self.shared.net.begun.store(false, Ordering::SeqCst);
            if self.shared.config.is_loaded() {
                tell_all(&self.shared, RESUME, || LifeCmd::Resume);
            }
        });
    }

    /// The device's network reachability changed; call it from the
    /// platform's reachability callback with whether a network is usable.
    /// Returns at once. Offline reports are ignored (the sessions notice by
    /// themselves), except that one drops a change still waiting for the
    /// end of the app's interval. Otherwise each signed-in account reconnects its session,
    /// starts a connection attempt anew, one that runs as one waiting in its
    /// backoff, and runs a waiting sync retry now; a signed-out one whose last
    /// fetch of the login options failed fetches them now. The app acts at most once in 2 s and each
    /// account at most once in 10 s: a report inside such an interval is
    /// acted on when it ends (once, however many came), so a handover from
    /// Wi-Fi to cellular is never lost. Ignored while suspended, and a
    /// suspension drops what was waiting; nothing before `start`.
    pub fn network_changed(&self, online: bool) {
        self.guarded(NETWORK_CHANGED, || {
            self.network_changed_at(online, Instant::now());
        });
    }

    /// For a process started without a screen (Android starts the app's
    /// process to deliver a push): call it before `start`. Every account
    /// then starts as after `suspend` (a signed-in one says `Suspended`):
    /// none has or starts a session, which would show the user online and
    /// stop the server's pushes, until `resume`; nor does a signed-out one
    /// ask its server for the login options before that, unless the host
    /// asks for them. `push_note` works meanwhile. Ignored once `start` has
    /// loaded the config (use `suspend` then).
    pub fn begin_suspended(&self) {
        self.guarded(BEGIN_SUSPENDED, || {
            if !self.shared.config.is_loaded() {
                self.shared.net.begun.store(true, Ordering::SeqCst);
                self.shared.net.suspended.store(true, Ordering::SeqCst);
            }
        });
    }
}

const RESUME: &str = "Rustket.resume";
const NETWORK_CHANGED: &str = "Rustket.network_changed";
const BEGIN_SUSPENDED: &str = "Rustket.begin_suspended";
const SUSPEND: &str = "Rustket.suspend";

impl Rustket {
    /// [`guard`] around the whole of `call`.
    fn guarded(&self, call: &'static str, f: impl FnOnce()) {
        guard(call, || {
            #[cfg(test)]
            self.shared.net.trip();
            f();
        });
    }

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
    tell_all(app, NETWORK_CHANGED, || LifeCmd::Network);
}

/// Sends every account `cmd` for `call`, each under its own [`guard`]: one
/// account's fault does not keep the others from hearing it.
fn tell_all(app: &AppShared, call: &'static str, cmd: impl Fn() -> LifeCmd) {
    for a in app.account_handles() {
        guard(call, || {
            a.shared.send_life(cmd());
        });
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(super) mod tests {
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
    use crate::logging::{LogLevel, LogSink, SinkLayer};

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
    pub(in crate::account) fn tell(
        actor: &mut Actor,
        app: &AppShared,
        suspended: bool,
    ) -> Option<Closing> {
        app.net.suspended.store(suspended, Ordering::SeqCst);
        let (reply, mut ack) = oneshot::channel();
        assert!(handle(actor, LifeCmd::Suspend { reply }).is_continue());
        ack.try_recv().unwrap().closing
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
                link: 0,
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
                link: 0,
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
                link: 0,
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

    /// A server that keeps its connections open and answers every request
    /// with the number of the connection it came over.
    fn numbering_server() -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        std::thread::spawn(move || {
            for (n, stream) in listener.incoming().enumerate() {
                let mut stream = stream.unwrap();
                std::thread::spawn(move || {
                    let (mut got, mut buf) = (Vec::new(), [0; 4096]);
                    while let Ok(1..) = stream.read(&mut buf).inspect(|n| {
                        got.extend_from_slice(&buf[..*n]);
                    }) {
                        if got.ends_with(b"\r\n\r\n") {
                            got.clear();
                            let body = format!(r#"{{"conn":{n},"success":true}}"#);
                            let len = body.len();
                            let _ = write!(
                                stream,
                                "HTTP/1.1 200 OK\r\nContent-Length: {len}\r\n\r\n{body}"
                            );
                        }
                    }
                });
            }
        });
        url
    }

    /// A network change, a resume and a loss of the connection give the
    /// account's own REST client new connections (rooms, sends and pictures
    /// go over it): the old ones may be dead.
    #[test]
    fn a_change_of_network_and_a_resume_renew_the_accounts_client() {
        let (_rk, app, _listener, mut actor) = signed_in_actor();
        let rt = runtime::runtime().unwrap();
        let _rt = rt.enter();
        let tls = rustket_core::session::tls_for(&[]).unwrap();
        let url = rocketchat::ServerUrl::parse(&numbering_server()).unwrap();
        let client = rocketchat::RestClient::new(url, &tls).unwrap();
        client.set_credentials(Some(rocketchat::Credentials::new("u", "t")));
        actor.rest = Some(client.clone());
        let request = || {
            let client = client.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            rt.spawn(async move {
                let query = rocketchat::rest::Query::new();
                let _ = tx.send(client.get::<serde_json::Value>("x", &query).await);
            });
            rx.recv_timeout(WAIT).unwrap().unwrap()["conn"]
                .as_u64()
                .unwrap()
        };
        // A connection goes back to the pool in a task of its own, so the next
        // request may come first and open another: asked until one is used
        // twice running. The answer is the highest number seen.
        let settled = |from: u64| {
            let end = Instant::now() + WAIT;
            let (mut last, mut highest) = (from, from);
            loop {
                let n = request();
                highest = highest.max(n);
                if n == last {
                    return highest;
                }
                assert!(Instant::now() < end, "no connection is used again");
                last = n;
            }
        };
        let first = settled(request());
        network_changed(&mut actor, Instant::now());
        let second = request();
        assert!(second > first);
        let second = settled(second);

        // No picture waits for the server's answer while suspended.
        assert!(client.expects_answers());
        let _ = tell(&mut actor, &app, true);
        assert!(!client.expects_answers());
        let second = second.max(settled(request()));
        app.net.suspended.store(false, Ordering::SeqCst);
        assert!(handle(&mut actor, LifeCmd::Resume).is_continue());
        assert!(client.expects_answers());
        let third = request();
        assert!(third > second);

        let event = |c| {
            rustket_core::session::runner::RunnerEvent::Event(Box::new(
                rocketchat::SessionEvent::Connection(c),
            ))
        };
        use rocketchat::session::ConnectionState as Rc;
        session::on_runner(&mut actor, event(Rc::Connected));
        let third = third.max(settled(request()));
        session::on_runner(
            &mut actor,
            event(Rc::Reconnecting {
                attempt: 1,
                retry_in: Duration::from_secs(1),
                reason: "heartbeat timeout".into(),
                failure: None,
            }),
        );
        assert!(request() > third);
        session::stop(&mut actor);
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
        // The away before a suspension's close is inside the close's bound
        // and leaves the close itself more than a second of it.
        assert!(session::AWAY_TIMEOUT < session::CLOSE_TIMEOUT);
        assert!(session::CLOSE_TIMEOUT - session::AWAY_TIMEOUT >= Duration::from_secs(1));
        assert!(FLUSH_LIMIT <= SUSPEND_LIMIT);
    }

    /// The saved data's flush fits the bound of `suspend`, and never runs
    /// past its deadline.
    #[test]
    fn the_saved_data_flush_fits_the_bound() {
        assert!(CACHE_FLUSH <= SUSPEND_LIMIT);
        let now = tokio::time::Instant::now();
        assert_eq!(flush_limit(now + SUSPEND_LIMIT, now), CACHE_FLUSH);
        let late = Duration::from_millis(300);
        assert_eq!(flush_limit(now + late, now), late);
        assert_eq!(flush_limit(now, now + late), Duration::ZERO);
    }

    /// `suspend` returns once what the account showed is on disk, or after
    /// the flush's limit: a long write queued ahead of the suspension's makes
    /// a `suspend` that does not wait return before it is there. Decided by
    /// cause, as `suspend_flushes_the_config`: saved data missing when it
    /// returned must be a flush that ran out of time.
    #[test]
    fn suspend_waits_for_the_saved_data() {
        use rustket_core::cache::CacheDb;

        use crate::account::cache::{self, tests::live_actor, tests::message};

        let (_rk, app, _listener) = app();
        let mut actor = live_actor(&app, "suspend-save");
        let dir = app.offline.dir(&actor.sid);
        let rt = runtime::runtime().unwrap();
        {
            let _rt = rt.enter();
            actor.after_batch();
        }
        let cache = cache::suspended(&mut actor).unwrap();
        assert!(cache.flush_blocking(WAIT));
        // Written ahead of what follows.
        queue_big_write(&cache);
        drop(cache);
        // What only the suspension's last batch brings.
        actor.ws.set_later_tracking(true);
        actor.ws.set_message_starred(&message("m-later"), true);
        let (tx, mut rx) = mpsc::unbounded_channel();
        actor.shared.link().tx = Some(tx);
        let account = Arc::new(Account {
            server_id: actor.sid.clone(),
            app: Arc::downgrade(&app),
            shared: actor.shared.clone(),
        });
        app.accounts_lock().insert(actor.sid.clone(), account);

        let started = Instant::now();
        let suspending = rt.spawn(suspend_all(app.clone()));
        let cmd = rt
            .block_on(async { tokio::time::timeout(WAIT, rx.recv()).await })
            .unwrap()
            .unwrap();
        let Cmd::Life(cmd) = cmd else {
            panic!("not a lifecycle command");
        };
        let before = Instant::now();
        {
            let _rt = rt.enter();
            assert!(handle(&mut actor, cmd).is_continue());
            actor.after_batch();
        }
        let result = rt
            .block_on(async { tokio::time::timeout(WAIT, suspending).await })
            .unwrap()
            .unwrap();
        let returned = Instant::now();
        assert_eq!(result, Ok(()));
        let saved = CacheDb::open(&dir, "u1")
            .ok()
            .and_then(|(db, _)| db.load_state().ok())
            .is_some_and(|s| s.later.messages.iter().any(|m| m.id == "m-later"));
        if !saved {
            let limit = (before + CACHE_FLUSH).min(started + SUSPEND_LIMIT);
            assert!(
                returned >= limit,
                "suspend returned {:?} after the suspension, before the saved data was on disk",
                returned - before
            );
        }
    }

    /// Queues about 10 MiB of messages on `cache`.
    fn queue_big_write(cache: &CacheHandle) {
        use rustket_core::cache::{Batch, CachedTimeline, TimelineKey};

        use crate::account::cache::tests::message;

        let text = "x".repeat(100 * 1024);
        let messages = (0..100u8)
            .map(|i| {
                let mut m = message(&format!("m-big-{i}"));
                m.msg = text.clone();
                m.ts = RcDate::from_millis(2_000 + i64::from(i));
                m
            })
            .collect();
        cache.write(Batch {
            timelines: vec![CachedTimeline {
                key: TimelineKey::room("r1"),
                parent: None,
                messages,
            }],
            ..Batch::default()
        });
    }

    /// A sign-out before the suspension deletes the saved data only after
    /// its queued writes: `suspend` returns once the directory is gone, or
    /// at its bound.
    #[test]
    fn suspend_waits_for_the_deletion_of_a_sign_out() {
        use crate::account::cache::{self, tests::live_actor};
        use crate::account::signout::{self, SignOutCmd};

        let (_rk, app, _listener) = app();
        let mut actor = live_actor(&app, "suspend-sign-out");
        let dir = app.offline.dir(&actor.sid);
        let rt = runtime::runtime().unwrap();
        queue_big_write(&cache::suspended(&mut actor).unwrap());
        let (reply, _answer) = oneshot::channel();
        {
            let _rt = rt.enter();
            let _ = signout::handle(
                &mut actor,
                SignOutCmd::Logout {
                    everywhere: false,
                    reply,
                },
            );
            actor.after_batch();
        }
        let started = Instant::now();
        assert_eq!(rt.block_on(suspend_all(app.clone())), Ok(()));
        let took = started.elapsed();
        assert!(
            !dir.exists() || took >= SUSPEND_LIMIT,
            "suspend returned after {took:?} with the saved data being deleted"
        );
    }

    /// `suspend` waits for every deletion of saved data started before the
    /// accounts answered, also a removed server's, and for one that never
    /// ends its bound and no more.
    #[test]
    fn suspend_waits_for_the_deletions_under_way() {
        let (_rk, app, _listener, mut actor) = signed_in_actor();
        let own = app.offline.dir(&actor.sid);
        let removed = app.offline.dir(&ServerId("removed".into()));
        let took = paused_suspend(&app, &mut actor, async |suspending| {
            // The answer is given, `suspend` has not seen it yet.
            app.offline.lock().deleting(own.clone());
            app.offline.lock().deleting(removed.clone());
            tokio::time::sleep(Duration::from_millis(700)).await;
            assert!(!suspending.is_finished(), "returned before the deletions");
            app.offline.deleted(&own);
            tokio::time::sleep(Duration::from_millis(700)).await;
            assert!(!suspending.is_finished(), "returned before the removed one");
            app.offline.deleted(&removed);
        });
        assert!(took >= Duration::from_millis(1_400), "{took:?}");
        assert!(took < SUSPEND_LIMIT, "{took:?}: held past the deletions");

        app.offline.lock().deleting(own);
        let took = paused_suspend(&app, &mut actor, async |_| {});
        // The timer's own step is a millisecond.
        let bound = SUSPEND_LIMIT..=SUSPEND_LIMIT + Duration::from_millis(5);
        assert!(bound.contains(&took), "{took:?}");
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

    /// `suspend` on a paused clock, which only the runtime's waits move, with
    /// the test playing the account's actor: `during` runs once the account
    /// has answered. Returns how long `suspend` took on that clock.
    fn paused_suspend(
        app: &Arc<AppShared>,
        actor: &mut Actor,
        during: impl AsyncFnOnce(&tokio::task::JoinHandle<Duration>),
    ) -> Duration {
        let (tx, mut rx) = mpsc::unbounded_channel();
        actor.shared.link().tx = Some(tx);
        let account = Arc::new(Account {
            server_id: actor.sid.clone(),
            app: Arc::downgrade(app),
            shared: actor.shared.clone(),
        });
        app.accounts_lock().insert(actor.sid.clone(), account);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .unwrap();
        let app = app.clone();
        rt.block_on(async {
            let suspending = tokio::spawn(async move {
                let started = tokio::time::Instant::now();
                assert_eq!(suspend_all(app).await, Ok(()));
                started.elapsed()
            });
            let Some(Cmd::Life(cmd)) = rx.recv().await else {
                panic!("not a lifecycle command");
            };
            assert!(handle(actor, cmd).is_continue());
            during(&suspending).await;
            tokio::time::timeout(WAIT, suspending)
                .await
                .unwrap()
                .unwrap()
        })
    }

    /// The config's flush is asked for only once the account has answered:
    /// what a login it was handling changed is queued before it. An account
    /// that does not answer leaves the flush its whole limit inside the bound.
    #[test]
    fn suspend_flushes_the_config_after_the_answers() {
        let (_rk, app, _listener, mut actor) = signed_in_actor();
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
        let flushes = || app.config.flushes.load(Ordering::SeqCst);
        let before = flushes();
        rt.block_on(async {
            let suspending = tokio::spawn(suspend_all(app.clone()));
            let Some(Cmd::Life(cmd)) = rx.recv().await else {
                panic!("not a lifecycle command");
            };
            // The clock moves only when nothing else can run: a flush asked
            // for before the answer has been counted by then.
            tokio::time::sleep(Duration::from_millis(700)).await;
            assert_eq!(flushes(), before, "flushed before the answer");
            assert!(handle(&mut actor, cmd).is_continue());
            assert_eq!(suspending.await.unwrap(), Ok(()));
            assert_eq!(flushes(), before + 1);

            let started = tokio::time::Instant::now();
            let suspending = tokio::spawn(suspend_all(app.clone()));
            let _unanswered = rx.recv().await.unwrap();
            let limit = SUSPEND_LIMIT - FLUSH_LIMIT;
            tokio::time::sleep(limit - Duration::from_millis(100)).await;
            assert_eq!(flushes(), before + 1, "the answer was not waited for");
            tokio::time::sleep(Duration::from_millis(200)).await;
            assert_eq!(flushes(), before + 2, "the flush lost its limit");
            assert_eq!(suspending.await.unwrap(), Ok(()));
            assert!(started.elapsed() <= SUSPEND_LIMIT + Duration::from_millis(5));
        });
    }

    /// `suspend` returns only once every token write under way has ended:
    /// the older of two counts too. Without one it waits for nothing.
    #[test]
    fn suspend_waits_for_the_token_writes_under_way() {
        let (_rk, app, _listener, mut actor) = signed_in_actor();
        let idle = paused_suspend(&app, &mut actor, async |_| {});
        assert_eq!(idle, Duration::ZERO, "suspend waited for nothing");

        let first = actor.shared.token_writes.begin();
        let second = actor.shared.token_writes.begin();
        let took = paused_suspend(&app, &mut actor, async |suspending| {
            tokio::time::sleep(Duration::from_millis(700)).await;
            assert!(!suspending.is_finished(), "returned before the writes");
            drop(second);
            tokio::time::sleep(Duration::from_millis(700)).await;
            assert!(!suspending.is_finished(), "returned before the older write");
            drop(first);
        });
        assert!(took >= Duration::from_millis(1_400), "{took:?}");
        assert!(took < SUSPEND_LIMIT, "{took:?}: held past the writes");
    }

    /// A token write that never ends costs `suspend` its bound and no more,
    /// also when the account has signed out meanwhile or its actor is gone.
    #[test]
    fn a_hung_token_write_costs_suspend_only_its_bound() {
        let (_rk, app, _listener, mut actor) = signed_in_actor();
        let _hung = actor.shared.token_writes.begin();
        // The timer's own step is a millisecond.
        let bound = SUSPEND_LIMIT..=SUSPEND_LIMIT + Duration::from_millis(5);
        let took = paused_suspend(&app, &mut actor, async |_| {});
        assert!(bound.contains(&took), "{took:?}");

        actor.credentials = None;
        actor.phase = AccountPhase::SignedOut { reason: None };
        let took = paused_suspend(&app, &mut actor, async |_| {});
        assert!(bound.contains(&took), "signed out: {took:?}");

        // The command channel of `paused_suspend` is closed by now.
        assert!(!actor.shared.send_life(LifeCmd::Resume));
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .unwrap();
        let took = rt.block_on(async {
            let started = tokio::time::Instant::now();
            assert_eq!(suspend_all(app.clone()).await, Ok(()));
            started.elapsed()
        });
        assert!(bound.contains(&took), "no actor: {took:?}");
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
                link: 0,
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

    #[derive(Default)]
    struct Lines(Mutex<Vec<(LogLevel, String)>>);

    impl LogSink for Lines {
        fn log(&self, level: LogLevel, _: String, message: String) -> Result<(), FfiError> {
            self.0.lock().unwrap().push((level, message));
            Ok(())
        }
    }

    /// What `f` logs on this thread at `Warn` or above.
    fn logged(f: impl FnOnce()) -> Vec<(LogLevel, String)> {
        use tracing_subscriber::layer::SubscriberExt as _;
        let lines = Arc::new(Lines::default());
        let (layer, thread) = SinkLayer::start(lines.clone(), LogLevel::Warn).unwrap();
        tracing::subscriber::with_default(tracing_subscriber::registry().with(layer), f);
        thread.join().unwrap();
        std::mem::take(&mut *lines.0.lock().unwrap())
    }

    fn panicked(call: &str) -> Vec<(LogLevel, String)> {
        vec![(LogLevel::Error, format!("a call panicked call={call}"))]
    }

    /// An account in the app's list whose commands the test receives.
    fn listed_account(
        app: &Arc<AppShared>,
        id: &str,
    ) -> (Arc<AccountShared>, mpsc::UnboundedReceiver<Cmd>) {
        let server_id = ServerId(id.into());
        let shared = AccountShared::new(server_id.clone(), app.notifier.handle());
        let (tx, rx) = mpsc::unbounded_channel();
        shared.link().tx = Some(tx);
        let account = Arc::new(Account {
            server_id: server_id.clone(),
            app: Arc::downgrade(app),
            shared: shared.clone(),
        });
        app.accounts_lock().insert(server_id, account);
        (shared, rx)
    }

    /// Each call that panics inside returns, logs its name and not the
    /// payload, and works the next time (the lock held at the panic is
    /// poisoned).
    #[test]
    fn a_panicking_lifecycle_call_returns() {
        let fault = |app: &AppShared| app.net.fault.store(true, Ordering::SeqCst);

        // Before `start`.
        let base = crate::test_dirs::base("lifecycle");
        let dir = |n: &str| base.join(n).to_string_lossy().into_owned();
        let early = Rustket::with_memory_secrets(crate::HostDirs {
            config_dir: dir("config"),
            data_dir: dir("data"),
            cache_dir: dir("cache"),
        })
        .unwrap();
        fault(&early.shared);
        assert_eq!(
            logged(|| early.begin_suspended()),
            panicked(BEGIN_SUSPENDED)
        );
        assert!(!early.shared.net.is_suspended());
        assert!(logged(|| early.begin_suspended()).is_empty());
        assert!(early.shared.net.is_suspended());

        let (rk, app, _listener) = app();
        let (_shared, mut cmds) = listed_account(&app, "s1");
        app.net.set_suspended_for_tests(true);
        fault(&app);
        assert_eq!(logged(|| rk.resume()), panicked(RESUME));
        assert!(cmds.try_recv().is_err());
        assert!(logged(|| rk.resume()).is_empty());
        assert!(!app.net.is_suspended());
        assert!(matches!(cmds.try_recv(), Ok(Cmd::Life(LifeCmd::Resume))));

        fault(&app);
        let lines = logged(|| rk.network_changed(true));
        assert_eq!(lines, panicked(NETWORK_CHANGED));
        assert!(cmds.try_recv().is_err());
        assert!(logged(|| rk.network_changed(true)).is_empty());
        assert!(matches!(cmds.try_recv(), Ok(Cmd::Life(LifeCmd::Network))));
    }

    /// One account's panic, with its link locked, does not keep the next
    /// account from hearing the call, and the next call reaches both.
    #[test]
    fn one_accounts_panic_spares_the_others() {
        let (rk, app, _listener) = app();
        let (faulty, mut first) = listed_account(&app, "s1");
        let (_shared, mut second) = listed_account(&app, "s2");
        let is_resume = |c: &Cmd| matches!(c, Cmd::Life(LifeCmd::Resume));
        let is_network = |c: &Cmd| matches!(c, Cmd::Life(LifeCmd::Network));

        app.net.set_suspended_for_tests(true);
        faulty.life_fault.store(true, Ordering::SeqCst);
        assert_eq!(logged(|| rk.resume()), panicked(RESUME));
        assert!(!app.net.is_suspended());
        assert!(first.try_recv().is_err());
        assert!(is_resume(&second.try_recv().unwrap()));
        assert!(logged(|| rk.resume()).is_empty());
        assert!(is_resume(&first.try_recv().unwrap()));
        assert!(is_resume(&second.try_recv().unwrap()));

        faulty.life_fault.store(true, Ordering::SeqCst);
        let lines = logged(|| rk.network_changed(true));
        assert_eq!(lines, panicked(NETWORK_CHANGED));
        assert!(first.try_recv().is_err());
        assert!(is_network(&second.try_recv().unwrap()));
        // Out of the app's interval.
        app.net.debounce().last = None;
        assert!(logged(|| rk.network_changed(true)).is_empty());
        assert!(is_network(&first.try_recv().unwrap()));
        assert!(is_network(&second.try_recv().unwrap()));

        faulty.life_fault.store(true, Ordering::SeqCst);
        let (done, told) = runtime::runtime().unwrap().block_on(async {
            tokio::join!(suspend_all(app.clone()), async {
                matches!(
                    second.recv().await,
                    Some(Cmd::Life(LifeCmd::Suspend { .. }))
                )
            })
        });
        assert!(done.is_ok() && told);
        assert!(first.try_recv().is_err());
        assert!(app.net.is_suspended());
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
        assert!(ack.try_recv().unwrap().closing.is_none());
        assert_eq!(phase(&actor), AccountPhase::SignedIn);
        assert_eq!(actor.session.generation, generation);
    }

    /// The two writers are waited for at the same time: a slow one takes
    /// nothing from the other. Red with one wait after the other.
    #[test]
    fn a_suspension_waits_for_both_writers_at_once() {
        let (tell, told) = std::sync::mpsc::channel();
        let config = move || told.recv_timeout(Duration::from_secs(5)).is_ok();
        let rooms = move || tell.send(()).is_ok();
        let both = runtime::runtime()
            .unwrap()
            .block_on(flush_both(config, rooms));
        assert_eq!(both, (true, true));
    }
}
