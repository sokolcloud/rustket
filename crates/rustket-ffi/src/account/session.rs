//! The session of a signed-in account (design 3.5, 3.6): the runner from
//! `rustket_core::session::runner`, its events applied through the core
//! dispatcher, and the initial load and resyncs through `SyncDriver`, as the
//! desktop's `app/sync.rs` does.

use std::time::Duration;

use rocketchat::models::UserStatus;
use rocketchat::session::{ConnectionPresence, ConnectionState as RcConn, log_safe, streams};
use rocketchat::tls::Fingerprint;
use rocketchat::{Credentials, RestClient, SessionEvent};
use rustket_core::ServerId;
use rustket_core::session::runner::{self, RunnerEvent, RunnerHandle};
use rustket_core::session::{
    Followup, SessionHandle, SessionSpec, apply_event_for, parse_pins, tls_for,
};
use rustket_core::sync::driver::{self, After, Fetch, SyncDriver};
use rustket_core::sync::{DeltaData, InitialData, OwedDriver, RoomSync, SyncSince, fetch_owed};
use rustket_core::workspace::ConnectionState;
use tokio::sync::{mpsc, watch};
use tokio::task::AbortHandle;

use super::actor::{Actor, Cmd, Done};
use super::{lifecycle, rooms, signout};
use crate::dto::account::{AccountNotice, Connection, SyncStatus};
use crate::dto::text::MAX_ID_LEN;
use crate::error::{ErrorInfo, ErrorKind};
use crate::{Account, FfiError};

/// How long closing a dropped session may take before it is abandoned (a
/// close can block on a full socket for the 60 s write timeout).
pub(super) const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
/// How long a suspension's close waits for the answer to its
/// `UserPresence:away` before it closes all the same: one round trip with
/// room for a slow mobile network, and the close keeps at least 1.3 s of
/// [`CLOSE_TIMEOUT`], which bounds both.
pub(super) const AWAY_TIMEOUT: Duration = Duration::from_millis(700);

pub(super) type Runner = (RunnerHandle, mpsc::Receiver<RunnerEvent>);

#[derive(Default)]
pub(super) struct SessionState {
    pub(super) handle: Option<SessionHandle>,
    pub(super) runner: Option<Runner>,
    pub(super) driver: SyncDriver,
    /// The task of the last sync this session started.
    sync: Option<AbortHandle>,
    /// Grows with every runner spawn and every stop: results of a sync of an
    /// older session are dropped.
    pub(super) generation: u64,
    /// The last raw `Reconnecting` (attempt, delay), for `Connection`.
    reconnect: Option<(u32, Duration)>,
    /// The last failed or lost try of a row that goes on (attempt, reason):
    /// what `Connection` says while the next one runs. Gone once online and
    /// with the session; a start that goes on with the row keeps it
    /// ([`start`]).
    lost: Option<(u32, Option<ErrorInfo>)>,
    /// The session could not start.
    error: Option<ErrorInfo>,
    /// A failed sync waiting for its retry: (attempt, delay in ms, error).
    retry: Option<(u32, u64, ErrorInfo)>,
    /// The timer of `retry`.
    retry_timer: Option<AbortHandle>,
    /// Grows with every retry armed: the timer's message names its retry,
    /// so that one which comes after its retry ran or was replaced (a
    /// network change runs it at once) does nothing.
    retry_seq: u64,
    /// Retries of what the last sync did not bring (`Workspace::owed`).
    owed: OwedDriver,
    /// The timer of `owed`.
    owed_timer: Option<AbortHandle>,
    /// Replaces the retry delays of a failed sync and of its owed parts (the
    /// facade's tests).
    retry_delay: Option<Duration>,
}

impl SessionState {
    fn clear_retry(&mut self) {
        self.retry = None;
        if let Some(timer) = self.retry_timer.take() {
            timer.abort();
        }
    }

    /// The owed parts are asked by the sync that starts now, or the session
    /// ends: a retry waiting or running for them counts no more.
    fn cancel_owed(&mut self) {
        self.owed.cancel();
        if let Some(timer) = self.owed_timer.take() {
            timer.abort();
        }
    }
}

/// A dropped session closing in the background; done once it closed or was
/// abandoned after [`CLOSE_TIMEOUT`].
#[derive(Clone)]
pub(crate) struct Closing(watch::Receiver<bool>);

impl Closing {
    pub(super) fn is_done(&self) -> bool {
        *self.0.borrow()
    }

    pub(super) async fn wait(mut self) {
        // An error means the close task is gone: nothing is closing any more.
        let _ = self.0.wait_for(|done| *done).await;
    }
}

#[cfg(test)]
impl Closing {
    /// A close the test ends by sending `true`.
    pub(super) fn pending() -> (watch::Sender<bool>, Self) {
        let (done, closing) = watch::channel(false);
        (done, Self(closing))
    }
}

/// A failed sync waiting for its retry, whose timer sleeps for an hour;
/// returns the timer.
#[cfg(test)]
pub(super) fn set_retry_for_test(actor: &mut Actor) -> AbortHandle {
    actor.session.clear_retry();
    actor.session.retry = Some((
        1,
        2_000,
        ErrorInfo {
            kind: ErrorKind::Internal,
            reason: None,
        },
    ));
    let timer = actor
        .timers
        .spawn(tokio::time::sleep(Duration::from_secs(3_600)));
    actor.session.retry_timer = Some(timer.clone());
    timer
}

#[cfg(test)]
pub(super) fn clear_retry_for_test(actor: &mut Actor) {
    actor.session.clear_retry();
}

/// Sets the retry delay of a failed sync ([`Account::set_sync_retry_delay_for_tests`]).
pub(super) fn set_retry_delay_for_tests(actor: &mut Actor, delay: Duration) {
    actor.session.retry_delay = Some(delay);
}

/// For the facade's own tests (Rust only, not exported to the apps).
impl Account {
    /// Sets the delay before a failed sync of this account's actor is
    /// retried (`sync::driver::backoff` by default), and before what a sync
    /// did not bring is asked again (`sync::OwedDriver`), for every later
    /// failure.
    #[doc(hidden)]
    pub fn set_sync_retry_delay_for_tests(&self, delay: Duration) {
        let _ = self.send(Cmd::Life(lifecycle::LifeCmd::TestRetryDelay(delay)));
    }
}

/// Results of sync work, tagged with the session generation.
pub(crate) enum SessionDone {
    InitialLoaded {
        generation: u64,
        /// The sync's number (`driver::Run::link`).
        link: u64,
        /// `rooms::sync_started` when the load started.
        started: rooms::SyncStart,
        result: Box<rocketchat::Result<InitialData>>,
    },
    Resynced {
        generation: u64,
        /// The sync's number (`driver::Run::link`).
        link: u64,
        /// `rooms::sync_started` when the resync started.
        started: rooms::SyncStart,
        delta: Box<rocketchat::Result<DeltaData>>,
        /// The rooms of `rooms`, in order.
        synced: Vec<String>,
        rooms: Vec<rocketchat::Result<RoomSync>>,
    },
    RetrySync {
        generation: u64,
        /// `SessionState::retry_seq` when the timer was armed.
        seq: u64,
    },
    /// The delay before the owed parts are asked again is over.
    RetryOwed {
        generation: u64,
        /// `OwedRetry::seq`.
        seq: u64,
    },
    /// The answers to the owed parts asked alone.
    Owed {
        generation: u64,
        seq: u64,
        data: Box<DeltaData>,
    },
}

/// The valid certificate pins of the server entry.
pub(super) fn pins(actor: &Actor) -> Vec<(String, Fingerprint)> {
    let stored = actor
        .with_app(|app| {
            app.config
                .read(|c| c.server(&actor.sid).map(|e| e.pinned_certificates.clone()))
                .ok()
                .flatten()
        })
        .flatten()
        .unwrap_or_default();
    // Parsed without the config lock: an invalid pin is logged (host code).
    parse_pins(&stored)
}

/// A REST client for the account's server: the one way the actor makes
/// one, so that none reaches a cleartext server the host does not allow
/// (`crate::cleartext`). Unauthenticated; the caller sets credentials.
pub(super) fn client(actor: &Actor) -> Result<RestClient, FfiError> {
    let cleartext = actor.cleartext_allowed();
    crate::cleartext::check(cleartext, &actor.url)?;
    let tls = tls_for(&pins(actor))?;
    let config = crate::cleartext::rest_config(cleartext, &actor.url);
    Ok(RestClient::with_config(actor.url.clone(), &tls, config)?)
}

/// Starts a new session runner (the old session, if any, is closed). The
/// only place a runner starts: nothing starts while `lifecycle::may_start`
/// refuses (the app is suspended), nor for a cleartext server the host does
/// not allow (the connection shows `Failed` with `CleartextNotAllowed`). A
/// row of tries goes on: whatever ends one stopped its session before.
pub(super) fn start(actor: &mut Actor) {
    let Some(credentials) = actor.credentials.clone() else {
        return;
    };
    let lost = actor.session.lost.take();
    stop(actor);
    if !lifecycle::may_start(actor) {
        lifecycle::start_refused(actor);
        return;
    }
    if let Err(e) = actor.check_cleartext() {
        // A client made while cleartext was allowed goes too: no history,
        // send or read mark over it without a session.
        actor.rest = None;
        actor.session.error = Some(ErrorInfo::from(&e));
        actor.ws.apply_connection(ConnectionState::Disconnected);
        return;
    }
    // An account signed in while its server was refused has no client yet.
    if actor.rest.is_none()
        && let Ok(rest) = client(actor)
    {
        rest.set_credentials(Some(credentials.clone()));
        actor.rest = Some(rest);
    }
    let spec = spec(actor, credentials);
    actor.session.lost = lost;
    actor.session.runner = Some(runner::spawn(&tokio::runtime::Handle::current(), spec));
}

fn spec(actor: &Actor, credentials: Credentials) -> SessionSpec {
    SessionSpec {
        server_id: actor.sid.clone(),
        url: actor.url.clone(),
        credentials,
        pins: pins(actor),
        generation: actor.session.generation,
        config: crate::cleartext::session_config(actor.cleartext_allowed(), &actor.url),
    }
}

/// Drops the runner and the session; the session closes in the background
/// within [`CLOSE_TIMEOUT`] (the returned [`Closing`]). A session that was
/// ready but whose `Ready` is still queued closes the same way. Sync results
/// of the old session are dropped. Nothing is said to the server before the
/// close (a reconnect, a sign-out, the actor's end).
pub(super) fn stop(actor: &mut Actor) -> Option<Closing> {
    stop_with(actor, false)
}

/// [`stop`] for a suspension: a ready session whose own status is `online`
/// (none the person chose: busy, away and invisible stay as they are, as on
/// the desktop's idle away) first says `UserPresence:away`, within
/// [`AWAY_TIMEOUT`], and only while its own connection is still up
/// ([`say_away`]). Rocket.Chat 8.9.1 keeps a closed connection's status for
/// about 15 s (measured, not read in its sources); by default its push queue
/// holds a push for 120 s while the user's connections say online (by
/// `statusConnection`) and none while they say away or offline. An
/// administrator can change those delays.
pub(super) fn stop_for_suspend(actor: &mut Actor) -> Option<Closing> {
    let away = actor.is_signed_in()
        && *actor.ws.connection() == ConnectionState::Connected
        && actor.ws.my_status() == UserStatus::Online;
    stop_with(actor, away)
}

fn stop_with(actor: &mut Actor, away: bool) -> Option<Closing> {
    // The encryption keys' manager goes with the session (`e2e`).
    super::e2e::stop(actor);
    let sid = actor.sid.clone();
    let s = &mut actor.session;
    let queued = s.runner.take().and_then(|(runner, mut events)| {
        drop(runner);
        std::iter::from_fn(|| events.try_recv().ok()).find_map(|ev| match ev {
            RunnerEvent::Ready(handle) => Some(handle),
            _ => None,
        })
    });
    s.reconnect = None;
    s.lost = None;
    s.error = None;
    s.clear_retry();
    s.cancel_owed();
    s.generation += 1;
    s.sync = None;
    s.driver.restart();
    let handle = s.handle.take().or(queued)?;
    Some(close_in_background(sid.clone(), async move {
        if away {
            say_away(&sid, &handle).await;
        }
        handle.session().close().await;
    }))
}

/// Says `UserPresence:away` on the connection `handle`'s session has now,
/// waiting for the answer within [`AWAY_TIMEOUT`]. The actor's view of the
/// connection can lag the socket (a `reconnect_now` just before the
/// suspension), so the socket's own state decides: nothing is said unless it
/// is connected, and the wait ends as soon as it leaves that connection. A
/// call made while the socket is down would wait for the next connection and
/// keep the old session reconnecting (resume login, subscriptions) while the
/// app is suspended; a dropped call is never sent.
async fn say_away(sid: &ServerId, handle: &SessionHandle) {
    let session = handle.session();
    let mut socket = session.watch_connection();
    let live = socket.borrow_and_update().clone();
    if !(RcConn::from(&live).is_connected() && session.connection_state().is_connected()) {
        tracing::debug!(server = %sid, "no away before the close: not connected");
        return;
    }
    let call = session.set_connection_presence(ConnectionPresence::Away);
    tokio::select! {
        answer = tokio::time::timeout(AWAY_TIMEOUT, call) => match answer {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                tracing::debug!(server = %sid, error = %log_safe(&e), "away before the close failed");
            }
            Err(_) => tracing::debug!(server = %sid, "away before the close timed out"),
        },
        _ = socket.wait_for(|now| *now != live) => {
            tracing::debug!(server = %sid, "connection left before the away was answered");
        }
    }
}

/// Runs `close` in a task of its own, given up after [`CLOSE_TIMEOUT`].
fn close_in_background(sid: ServerId, close: impl Future<Output = ()> + Send + 'static) -> Closing {
    let (done, closing) = watch::channel(false);
    tokio::spawn(async move {
        if tokio::time::timeout(CLOSE_TIMEOUT, close).await.is_err() {
            tracing::debug!(server = %sid, "closing a dropped session timed out");
        }
        done.send_replace(true);
    });
    Closing(closing)
}

/// New connections for the account's REST clients, its own and the session's
/// ([`RestClient::renew`]).
pub(super) fn renew_rest(actor: &Actor) {
    if let Some(rest) = &actor.rest {
        rest.renew();
    }
    if let Some(h) = &actor.session.handle {
        h.rest().renew();
    }
}

/// The session is connecting now: the runner's start, or its live connection.
pub(super) fn try_runs(actor: &Actor) -> bool {
    actor.session.runner.is_some() && *actor.ws.connection() == ConnectionState::Connecting
}

/// A failed sync waits for its retry: the wait ends and the sync runs now.
/// Returns whether one was waiting.
pub(super) fn retry_now(actor: &mut Actor) -> bool {
    if actor.session.retry.is_none() {
        return false;
    }
    actor.session.clear_retry();
    resync(actor);
    true
}

/// The user may have become known (the saved data was read, or a load ended):
/// a first load that failed for want of one runs again now, once
/// ([`SyncDriver::user_came`]).
pub(super) fn user_came(actor: &mut Actor) {
    if actor.session.driver.user_came(actor.ws.user_id()) {
        retry_now(actor);
    }
}

pub(super) fn runner_closed(actor: &mut Actor) {
    actor.session.runner = None;
}

pub(super) fn on_runner(actor: &mut Actor, ev: RunnerEvent) {
    match ev {
        RunnerEvent::Ready(handle) => {
            actor.session.handle = Some(handle);
            actor.session.error = None;
            // A sync still running belongs to an older session.
            actor.session.driver.restart();
            actor.session.clear_retry();
            // Rule B waits until the new session's sync is applied.
            rooms::start_catch_up(actor);
            super::search::new_session(actor);
            // The session a resume started: the suspension restarted rule
            // B's ranges, and rows reported since the resume count.
            let restart = !lifecycle::take_resume_ready(actor);
            rooms::on_reconnect(actor, restart);
        }
        RunnerEvent::Event(ev) => on_event(actor, &ev),
        RunnerEvent::StartFailed(e) => {
            actor.session.runner = None;
            actor.session.lost = None;
            if e.is_unauthorized() {
                signout::logged_out(actor, "rejected");
                return;
            }
            tracing::info!(server = %actor.sid, error = %log_safe(&*e), "session start failed");
            actor.session.error = Some(ErrorInfo::from(&*e));
            actor.ws.apply_connection(ConnectionState::Disconnected);
        }
        RunnerEvent::Ended => {
            actor.session.handle = None;
            actor.session.lost = None;
            if actor.is_signed_in() && *actor.ws.connection() != ConnectionState::LoggedOut {
                actor.ws.apply_connection(ConnectionState::Disconnected);
            }
        }
    }
}

fn on_event(actor: &mut Actor, ev: &SessionEvent) {
    if let SessionEvent::Connection(c) = ev {
        // As the session does with its own client at a loss and at a return.
        let was = *actor.ws.connection() == ConnectionState::Connected;
        if let Some(rest) = &actor.rest {
            match (was, c.is_connected()) {
                (true, false) => rest.renew(),
                (false, true) => rest.renew_place(),
                _ => {}
            }
        }
        actor.session.reconnect = match c {
            RcConn::Reconnecting {
                attempt, retry_in, ..
            } => Some((*attempt, *retry_in)),
            _ => None,
        };
        match c {
            RcConn::Reconnecting {
                attempt, failure, ..
            } => actor.session.lost = Some((*attempt, failure.as_ref().map(ErrorInfo::from))),
            // The next try of the row, or the first connection.
            RcConn::Connecting => {}
            RcConn::Connected | RcConn::Failed { .. } | RcConn::Closed => actor.session.lost = None,
        }
    }
    // Events may be missed from here until a resync: rule B waits.
    let missing = match ev {
        SessionEvent::Connection(c) => !c.is_connected(),
        // A room's own streams bring no rows.
        SessionEvent::Degraded { streams } => !streams.iter().all(|s| is_room_stream(s)),
        _ => false,
    };
    if missing {
        rooms::start_catch_up(actor);
    }
    // A room key request goes to the manager (the workspace keeps none).
    super::e2e::key_request(actor, ev);
    super::calls::on_event(actor, ev);
    match ev {
        SessionEvent::MessageDeleted { rid, id } => rooms::deleted(actor, rid, [id]),
        // A time range names no message, and of files the messages stay.
        SessionEvent::MessagesDeletedBulk(b) if b.files_only != Some(true) => {
            rooms::deleted(actor, &b.rid, b.ids.iter().flatten());
        }
        _ => {}
    }
    let own = actor
        .session
        .handle
        .as_ref()
        .and_then(SessionHandle::ddp_session_id);
    match apply_event_for(&mut actor.ws, ev, own.as_deref()) {
        Followup::None => {}
        Followup::InitialLoad => {
            if lifecycle::resync_on_ready(actor) {
                resync(actor);
            } else {
                initial_load(actor);
            }
        }
        Followup::Resync { reconnected } => {
            tracing::debug!(server = %actor.sid, reconnected, "resync started");
            rooms::start_catch_up(actor);
            if reconnected && actor.ws.sync_is_outlived() {
                // One that hangs on the connection before does not hold back
                // the missed messages.
                resync_with(actor, SyncDriver::reconnected);
            } else {
                resync(actor);
            }
            if reconnected {
                rooms::on_reconnect(actor, true);
            }
        }
        Followup::RoomReset(rid) => rooms::room_reset(actor, &rid),
        Followup::LoggedOut(reason) => signout::logged_out(actor, &reason),
        Followup::AvatarChanged { username, uid, rid } => {
            let id = |s: Option<String>| s.filter(|s| s.len() <= MAX_ID_LEN);
            let (username, uid, rid) = (id(username), id(uid), id(rid));
            if username.is_none() && uid.is_none() && rid.is_none() {
                // Nothing left to name: every id was too long.
                return;
            }
            let discussions = rid
                .as_deref()
                .map(|rid| discussions_of(&actor.ws, rid))
                .unwrap_or_default();
            actor.shared.notice(AccountNotice::AvatarChanged {
                username,
                user_id: uid,
                rid,
                discussions,
            });
        }
        // Push notifications and UIKit are not handled by the facade yet
        // (they would hook in here).
        Followup::Notification(_) | Followup::UiKit(_) => {}
    }
}

/// Whether `name` (`"<stream>:<event>"`, as in `Degraded`) is one of the
/// streams a room is watched by. Messages do not come over these.
fn is_room_stream(name: &str) -> bool {
    name.strip_prefix(streams::NOTIFY_ROOM)
        .is_some_and(|rest| rest.starts_with(':'))
}

/// The rooms of the workspace that show `rid`'s picture: its discussions
/// (the server serves a discussion's avatar from its parent room), and
/// theirs in turn.
fn discussions_of(ws: &rustket_core::Workspace, rid: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut parents = vec![rid.to_owned()];
    while let Some(parent) = parents.pop() {
        for e in ws.rooms().values() {
            // The room's `prid`, or the subscription's (as `is_discussion`).
            let prid = e
                .room
                .as_ref()
                .and_then(|r| r.prid.as_deref())
                .or_else(|| e.sub.as_ref().and_then(|s| s.prid.as_deref()));
            let child = e.rid();
            if prid == Some(parent.as_str()) && child != rid && !found.iter().any(|f| f == child) {
                found.push(child.to_owned());
                parents.push(child.to_owned());
            }
        }
    }
    found.sort();
    found
}

fn session_rest(actor: &Actor) -> Option<RestClient> {
    actor.session.handle.as_ref().map(|h| h.rest().clone())
}

/// The full load, unless a sync is running (it then runs once more).
fn initial_load(actor: &mut Actor) {
    let rest = session_rest(actor);
    let fetch = actor.session.driver.load(rest.is_some());
    start_fetch(actor, fetch, rest);
}

/// A delta sync (the full load when nothing was loaded yet, or after a long
/// suspension: `lifecycle::delta_allowed`), coalesced while a sync runs.
pub(super) fn resync(actor: &mut Actor) {
    resync_with(actor, SyncDriver::resync);
}

fn resync_with(
    actor: &mut Actor,
    ask: impl FnOnce(&mut SyncDriver, Option<rocketchat::RcDate>, bool) -> Fetch,
) {
    let rest = session_rest(actor);
    let last_sync = actor
        .ws
        .last_sync()
        .filter(|_| lifecycle::delta_allowed(actor));
    let fetch = ask(&mut actor.session.driver, last_sync, rest.is_some());
    start_fetch(actor, fetch, rest);
}

fn start_fetch(actor: &mut Actor, fetch: Fetch, rest: Option<RestClient>) {
    let Some(rest) = rest else {
        return;
    };
    let (tx, generation) = (actor.done_tx.clone(), actor.session.generation);
    let link = actor.session.driver.run.link;
    if fetch != Fetch::Nothing {
        actor.session.cancel_owed();
        // One still running is one given up.
        if let Some(old) = actor.session.sync.take() {
            old.abort();
        }
    }
    match fetch {
        Fetch::Nothing => {}
        Fetch::Initial => {
            actor.session.clear_retry();
            actor.ws.note_sync_started();
            let started = rooms::sync_started(actor);
            let known = actor.ws.user_id().map(str::to_owned);
            actor.session.driver.load_started(known.as_deref());
            let task = tokio::spawn(async move {
                let load = rustket_core::sync::initial_load_over(&rest, known.as_deref());
                let result = Box::new(load.await);
                let _ = tx.send(Done::Session(SessionDone::InitialLoaded {
                    generation,
                    link,
                    started,
                    result,
                }));
            });
            actor.session.sync = Some(task.abort_handle());
        }
        Fetch::Delta(since) => {
            actor.session.clear_retry();
            let started = rooms::sync_started(actor);
            let open = rooms::open_rids(actor);
            let marks = driver::room_marks(&mut actor.ws, open.iter().map(String::as_str));
            let synced = marks.iter().map(|(rid, _)| rid.clone()).collect();
            let since = SyncSince::of(&actor.ws, since);
            // Rooms without a watch (after a resume, or where the server
            // refused it) get theirs beside the sync, and their room syncs
            // wait for it: a deletion is in the one or on the other.
            let ready = rooms::watches_ready(actor);
            let task = tokio::spawn(async move {
                let (delta, rooms) = driver::fetch_resync(&rest, since, marks, ready).await;
                let _ = tx.send(Done::Session(SessionDone::Resynced {
                    generation,
                    link,
                    started,
                    delta: Box::new(delta),
                    synced,
                    rooms,
                }));
            });
            actor.session.sync = Some(task.abort_handle());
        }
    }
}

pub(super) fn done(actor: &mut Actor, done: SessionDone) {
    match done {
        SessionDone::InitialLoaded {
            generation,
            link,
            started,
            result,
        } => {
            if !sync_is_current(actor, generation, link) {
                tracing::debug!(server = %actor.sid, "dropping the initial load of an old session or connection");
                return;
            }
            match *result {
                Err(e) => sync_done(actor, Some(&e)),
                Ok(data) => {
                    let before = rooms::before_sync(actor, &[], &[], started);
                    driver::apply_initial_load(&mut actor.ws, data);
                    super::view::first_load_applied(actor);
                    super::cache::unsent::rooms_known(actor);
                    rooms::sync_filled(actor, before);
                    remember_username(actor);
                    sync_done(actor, None);
                    rooms::on_reconnect(actor, false);
                }
            }
        }
        SessionDone::Resynced {
            generation,
            link,
            started,
            delta,
            synced,
            rooms,
        } => {
            if !sync_is_current(actor, generation, link) {
                tracing::debug!(server = %actor.sid, "dropping the resync of an old session or connection");
                return;
            }
            let before = rooms::before_sync(actor, &synced, &rooms, started);
            for rs in rooms.iter().flatten() {
                rooms::deleted(actor, &rs.rid, &rs.deleted);
            }
            let error = driver::apply_resync(&mut actor.ws, *delta, rooms);
            rooms::sync_filled(actor, before);
            sync_done(actor, error.as_ref());
            rooms::on_reconnect(actor, false);
        }
        SessionDone::RetrySync { generation, seq } => {
            // Its retry still waits: it was not run (`retry_now`), cleared
            // or replaced since.
            let waiting = actor.session.retry.is_some() && seq == actor.session.retry_seq;
            if generation == actor.session.generation && waiting && actor.is_signed_in() {
                actor.session.retry_timer = None;
                resync(actor);
            }
        }
        SessionDone::RetryOwed { generation, seq } => {
            if owed_is_current(actor, generation, seq) {
                actor.session.owed_timer = None;
                ask_owed(actor, seq);
            }
        }
        SessionDone::Owed {
            generation,
            seq,
            data,
        } => {
            // Else older than what a sync started since brings.
            if owed_is_current(actor, generation, seq) {
                actor.ws.apply_owed(*data);
                super::push::keep_site_url(actor);
                retry_owed_later(actor);
            }
        }
    }
}

/// Neither of an older session nor given up for a new connection.
fn sync_is_current(actor: &Actor, generation: u64, link: u64) -> bool {
    generation == actor.session.generation && actor.session.driver.is_current(link)
}

fn owed_is_current(actor: &Actor, generation: u64, seq: u64) -> bool {
    generation == actor.session.generation
        && actor.session.owed.is_current(seq)
        && actor.is_signed_in()
}

/// Asks what the last sync did not bring again after a while, if anything.
fn retry_owed_later(actor: &mut Actor) {
    let Some(retry) = actor.session.owed.schedule(actor.ws.owed()) else {
        return;
    };
    let delay = actor.session.retry_delay.unwrap_or(retry.delay);
    tracing::debug!(server = %actor.sid, ?delay, "parts of the sync are owed");
    let (tx, generation, seq) = (actor.done_tx.clone(), actor.session.generation, retry.seq);
    let timer = actor.timers.spawn(async move {
        tokio::time::sleep(delay).await;
        let _ = tx.send(Done::Session(SessionDone::RetryOwed { generation, seq }));
    });
    actor.session.owed_timer = Some(timer);
}

/// Asks the owed parts alone. Without a session the next one's sync does.
fn ask_owed(actor: &Actor, seq: u64) {
    let (Some(rest), Some(from)) = (session_rest(actor), SyncSince::owed_by(&actor.ws)) else {
        return;
    };
    let (tx, generation) = (actor.done_tx.clone(), actor.session.generation);
    tokio::spawn(async move {
        let data = Box::new(fetch_owed(&rest, from).await);
        let _ = tx.send(Done::Session(SessionDone::Owed {
            generation,
            seq,
            data,
        }));
    });
}

/// The user name on the server entry follows the loaded `/me`.
fn remember_username(actor: &Actor) {
    let Some(username) = actor.ws.username().map(str::to_owned) else {
        return;
    };
    actor.with_app(|app| {
        let stale = app
            .config
            .read(|c| {
                c.server(&actor.sid)
                    .is_some_and(|e| e.username.as_deref() != Some(&username))
            })
            .unwrap_or(false);
        if stale {
            let _ = app.config.edit(|c| {
                if let Some(e) = c.server_mut(&actor.sid) {
                    e.username = Some(username);
                }
            });
        }
    });
}

/// The tail of a finished sync: the follow-up resync, or a retry timer.
fn sync_done(actor: &mut Actor, error: Option<&rocketchat::Error>) {
    if error.is_none() {
        lifecycle::caught_up(actor);
        super::push::session_synced(actor);
    }
    match actor.session.driver.finished(error) {
        After::Idle => {
            actor.session.clear_retry();
            retry_owed_later(actor);
        }
        After::Resync => {
            actor.session.clear_retry();
            resync(actor);
        }
        After::SignOut => signout::logged_out(actor, "rejected"),
        After::Retry { attempt, delay } => {
            let info = error.map_or(
                ErrorInfo {
                    kind: ErrorKind::Internal,
                    reason: None,
                },
                ErrorInfo::from,
            );
            if let Some(e) = error {
                tracing::warn!(server = %actor.sid, attempt, error = %log_safe(e), "sync failed; retrying");
            }
            let delay = actor.session.retry_delay.unwrap_or(delay);
            actor.session.clear_retry();
            actor.session.retry = Some((attempt, millis(delay), info));
            actor.session.retry_seq += 1;
            let (tx, generation, seq) = (
                actor.done_tx.clone(),
                actor.session.generation,
                actor.session.retry_seq,
            );
            let timer = actor.timers.spawn(async move {
                tokio::time::sleep(delay).await;
                let _ = tx.send(Done::Session(SessionDone::RetrySync { generation, seq }));
            });
            actor.session.retry_timer = Some(timer);
            user_came(actor);
        }
    }
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

pub(super) fn connection(actor: &Actor) -> Connection {
    if !actor.is_signed_in() {
        return Connection::Offline;
    }
    if let Some(error) = &actor.session.error {
        return Connection::Failed {
            error: error.clone(),
        };
    }
    match actor.ws.connection() {
        ConnectionState::Connected => Connection::Online,
        ConnectionState::Connecting => match &actor.session.lost {
            Some((attempt, reason)) => Connection::Reconnecting {
                attempt: *attempt,
                retry_in_ms: None,
                reason: reason.clone(),
            },
            None => Connection::Connecting,
        },
        ConnectionState::Reconnecting { attempt, reason } => Connection::Reconnecting {
            attempt: *attempt,
            retry_in_ms: actor
                .session
                .reconnect
                .filter(|(a, _)| a == attempt)
                .map(|(_, d)| millis(d)),
            reason: reason.as_ref().map(ErrorInfo::from),
        },
        ConnectionState::Disconnected | ConnectionState::LoggedOut => Connection::Offline,
    }
}

pub(super) fn sync_status(actor: &Actor) -> SyncStatus {
    if !actor.is_signed_in() {
        return SyncStatus::Idle;
    }
    if let Some((attempt, retry_in_ms, error)) = &actor.session.retry {
        return SyncStatus::Retrying {
            attempt: *attempt,
            retry_in_ms: *retry_in_ms,
            error: error.clone(),
        };
    }
    if actor.session.driver.syncing {
        SyncStatus::Loading
    } else {
        SyncStatus::Idle
    }
}

/// The workspace holds what the server has now (`RoomListSnapshot.caught_up`):
/// online, the first load applied, no sync running or waiting for its retry,
/// and none due (`rooms::start_catch_up`).
pub(super) fn is_caught_up(actor: &Actor) -> bool {
    super::view::is_loaded(actor)
        && connection(actor) == Connection::Online
        && sync_status(actor) == SyncStatus::Idle
        && !rooms::is_catching_up(actor)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::account::actor::tests::{app, bare_actor, next_done};
    use crate::runtime;

    const WAIT: Duration = Duration::from_secs(10);

    /// A signed-in actor that is not running; the server never answers.
    fn signed_in_actor() -> (std::sync::Arc<crate::Rustket>, std::net::TcpListener, Actor) {
        let (rk, app, listener) = app();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let (mut actor, _cmd_tx) = bare_actor(&app, ServerId("s1".into()), &url);
        actor.credentials = Some(rocketchat::Credentials::new("u1", "token-1"));
        actor.phase = crate::dto::account::AccountPhase::SignedIn;
        (rk, listener, actor)
    }

    /// Both REST clients of an account and its session take the phones'
    /// bounds, below the core's own.
    #[test]
    fn the_facade_sets_its_caps() {
        use rocketchat::{SessionOptions, bound, rest::RestConfig};
        let (_rk, _listener, actor) = signed_in_actor();
        let rest = client(&actor).unwrap();
        let config = spec(&actor, actor.credentials.clone().unwrap()).config;
        for (name, rest) in [("client", rest.config()), ("session", &config.rest)] {
            assert_eq!(rest.element_weight_cap, bound::PHONE_ELEMENT_CAP, "{name}");
            assert_eq!(rest.answer_kept_cap, bound::PHONE_ANSWER_KEPT_CAP, "{name}");
            // The switch for cleartext holds for the session's client too.
            assert_eq!(rest.max_foreign_redirects, 0, "{name}");
        }
        let phone = bound::PHONE_ELEMENT_CAP as u64;
        assert_eq!(config.options.max_frame_weight, phone);
        assert_eq!(config.options.event_weight_capacity, phone);
        let (rest, options) = (RestConfig::default(), SessionOptions::default());
        assert!(bound::PHONE_ELEMENT_CAP < rest.element_weight_cap);
        assert!(bound::PHONE_ANSWER_KEPT_CAP < rest.answer_kept_cap);
        assert!(phone < options.max_frame_weight.min(options.event_weight_capacity));
    }

    fn retrying(actor: &Actor) -> bool {
        matches!(sync_status(actor), SyncStatus::Retrying { .. })
    }

    /// A sync of the session failed, as its `Resynced` result reports it.
    fn sync_failed(actor: &mut Actor) {
        actor.session.driver.syncing = true;
        let generation = actor.session.generation;
        done(
            actor,
            SessionDone::Resynced {
                generation,
                link: 0,
                started: rooms::SyncStart::default(),
                delta: Box::new(Err(rocketchat::Error::Timeout("sync"))),
                synced: Vec::new(),
                rooms: Vec::new(),
            },
        );
        assert!(retrying(actor));
    }

    /// What a try is called after each state: a loss goes on until it is
    /// online again or the session ended, anything else is a new connection.
    #[test]
    fn only_a_try_after_a_loss_is_a_reconnect() {
        let (_rk, _listener, mut actor) = signed_in_actor();
        let event = |c: &RcConn| RunnerEvent::Event(Box::new(SessionEvent::Connection(c.clone())));
        let lost = RcConn::Reconnecting {
            attempt: 4,
            retry_in: Duration::from_secs(16),
            reason: "timeout".into(),
            failure: Some(rocketchat::ConnectFailure::of(&rocketchat::Error::Timeout(
                "connect",
            ))),
        };
        let reconnecting = |retry_in_ms| Connection::Reconnecting {
            attempt: 4,
            retry_in_ms,
            reason: Some(ErrorInfo {
                kind: ErrorKind::Timeout,
                reason: None,
            }),
        };
        on_runner(&mut actor, event(&RcConn::Connecting));
        assert_eq!(connection(&actor), Connection::Connecting);
        let ends = [
            event(&RcConn::Connected),
            event(&RcConn::Closed),
            event(&RcConn::Failed {
                reason: "gone".into(),
            }),
            RunnerEvent::Ended,
            RunnerEvent::StartFailed(std::sync::Arc::new(rocketchat::Error::Tls("x".into()))),
        ];
        for end in ends {
            on_runner(&mut actor, event(&lost));
            assert_eq!(connection(&actor), reconnecting(Some(16_000)));
            on_runner(&mut actor, event(&RcConn::Connecting));
            assert_eq!(connection(&actor), reconnecting(None));
            let name = format!("{end:?}");
            on_runner(&mut actor, end);
            // As a new start leaves it.
            actor.session.error = None;
            on_runner(&mut actor, event(&RcConn::Connecting));
            assert_eq!(connection(&actor), Connection::Connecting, "{name}");
        }
        on_runner(&mut actor, event(&lost));
        stop(&mut actor);
        on_runner(&mut actor, event(&RcConn::Connecting));
        assert_eq!(connection(&actor), Connection::Connecting);
    }

    /// A connection left as connecting without a runner is no try: "Retry
    /// now" must still start a session.
    #[test]
    fn no_try_runs_without_a_runner() {
        let (_rk, _listener, mut actor) = signed_in_actor();
        let _rt = runtime::runtime().unwrap().enter();
        actor.ws.apply_connection(ConnectionState::Connecting);
        assert!(!try_runs(&actor));
        start(&mut actor);
        assert!(try_runs(&actor));
        runner_closed(&mut actor);
        assert_eq!(*actor.ws.connection(), ConnectionState::Connecting);
        assert!(!try_runs(&actor));
        stop(&mut actor);
    }

    /// The timer of a retry that a network change already ran
    /// (`retry_now`) may have posted its message: it does nothing, neither
    /// while that retry's sync runs (no second sync behind it) nor once a
    /// newer failure waits for its own retry (not run early).
    #[test]
    fn a_retry_already_run_ignores_its_timer() {
        let (_rk, _listener, mut actor) = signed_in_actor();
        let _rt = runtime::runtime().unwrap().enter();
        set_retry_delay_for_tests(&mut actor, Duration::ZERO);
        sync_failed(&mut actor);
        // The timer fired; its message comes after the network change.
        let Done::Session(fired) = next_done(&mut actor) else {
            panic!("not a session result");
        };
        assert!(retry_now(&mut actor));
        // The retry's sync runs (this actor has no session to fetch with).
        actor.session.driver.syncing = true;
        done(&mut actor, fired);
        assert!(
            !actor.session.driver.pending,
            "the stale timer queued a second sync"
        );

        // That sync failed too, its retry ran early again, and the next
        // failure waits an hour for its retry.
        sync_failed(&mut actor);
        let Done::Session(fired) = next_done(&mut actor) else {
            panic!("not a session result");
        };
        assert!(retry_now(&mut actor));
        set_retry_delay_for_tests(&mut actor, Duration::from_secs(3_600));
        sync_failed(&mut actor);
        done(&mut actor, fired);
        assert!(retrying(&actor));
        assert!(
            actor
                .session
                .retry_timer
                .as_ref()
                .is_some_and(|t| !t.is_finished()),
            "the stale timer ran the newer retry"
        );
    }

    /// A close that never ends is given up: the close is `pending`, so only
    /// the timeout can end the `Closing`, and not before it. The integration
    /// tests that block a real socket's writer run only where a write is
    /// sure to block.
    #[test]
    fn a_close_that_never_ends_is_given_up() {
        let rt = runtime::runtime().unwrap();
        let _rt = rt.enter();
        let started = std::time::Instant::now();
        let closing = close_in_background(ServerId("s".into()), std::future::pending());
        rt.block_on(tokio::time::timeout(WAIT, closing.clone().wait()))
            .unwrap();
        assert!(closing.is_done());
        // A lower bound on a timer holds at any machine speed.
        assert!(
            started.elapsed() >= CLOSE_TIMEOUT,
            "{:?}",
            started.elapsed()
        );
    }

    /// Permissions that failed are asked again by a timer; a sync that
    /// starts meanwhile asks them itself, and an older answer to the retry
    /// is dropped.
    #[test]
    fn an_owed_answer_older_than_a_sync_is_dropped() {
        use rocketchat::models::Permission;
        use rustket_core::sync::{Owed, Parts};
        let (_rk, _listener, mut actor) = signed_in_actor();
        let _rt = runtime::runtime().unwrap().enter();
        set_retry_delay_for_tests(&mut actor, Duration::ZERO);
        let owed = Owed {
            parts: Parts::PERMISSIONS,
            retry: Parts::PERMISSIONS,
            ..Owed::default()
        };
        let generation = actor.session.generation;
        actor.session.driver.syncing = true;
        done(
            &mut actor,
            SessionDone::Resynced {
                generation,
                link: 0,
                started: rooms::SyncStart::default(),
                delta: Box::new(Ok(DeltaData {
                    next_since: Some(rocketchat::RcDate::now()),
                    owed,
                    ..DeltaData::default()
                })),
                synced: Vec::new(),
                rooms: Vec::new(),
            },
        );
        let Done::Session(SessionDone::RetryOwed { seq, .. }) = next_done(&mut actor) else {
            panic!("no retry of the owed parts");
        };
        let answer = |role: &str| {
            let mut data = DeltaData {
                permissions_full: true,
                permissions: Some(Default::default()),
                ..DeltaData::default()
            };
            data.permissions.as_mut().unwrap().update = vec![Permission {
                id: "pin-message".into(),
                roles: vec![role.into()],
                ..Default::default()
            }];
            SessionDone::Owed {
                generation,
                seq,
                data: Box::new(data),
            }
        };
        done(&mut actor, answer("user"));
        assert_eq!(actor.ws.owed(), Owed::default());
        assert!(actor.ws.permission_roles("pin-message").is_some());
        // As when a sync started: `seq` is no longer the current one.
        done(&mut actor, answer("stale"));
        let roles = actor.ws.permission_roles("pin-message").unwrap();
        assert_eq!(roles, ["user".to_owned()]);
    }
}
