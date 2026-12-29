//! The registration of the device's push token (`Rustket.set_push_token`)
//! with the account's server, and its state (`AccountSnapshot.push`).
//!
//! The actor reads the app's token when told it changed and keeps it with
//! what it registered under this login. Rules:
//! - with a token, a session whose start was handled (its first sync that
//!   completes, when the server's settings are known) and `Push_enable` not
//!   off, `push.info` is asked first, once per session; what it said holds
//!   for the session, also for a token that changes in it;
//! - the server sends through Rocket.Chat's own gateway, which delivers only
//!   to Rocket.Chat's own apps ([`Gateway::Official`]): nothing is
//!   registered. A token this login registered is removed, and once per
//!   login the current token also without such a mark (an earlier process or
//!   version may have registered it; again only after another registration
//!   was sent). While the token is the current one a failed removal is not
//!   repeated;
//! - any other gateway, an answer that does not say, or a server without the
//!   endpoint (a 404): register, at the session start unless this login
//!   registered the same token less than an hour ago in this process (the
//!   monotonic clock); a token that differs from the registered one at once
//!   with a session, otherwise at the next session start;
//! - one request in flight per account (`push.info`, a registration or a
//!   removal); a token that changed meanwhile is registered after it; an
//!   answer of an earlier login (another epoch) changes nothing, nor does
//!   one of `push.info` asked in an earlier session;
//! - a failure of `push.info` or a registration: one more attempt
//!   [`RETRY_DELAY`] later while the session lives (one in all, starting
//!   with `push.info` while that is not answered), then at the next session
//!   start; a 401 or 403 is not retried in the session; a failure of a
//!   request sent in an earlier session changes nothing;
//! - a token that is not wanted any more and that the server may hold under
//!   this login is kept ([`PushAcct::gone`]) until its removal was answered,
//!   also without a session. Kept are: a cleared token this login
//!   registered; a cleared or replaced one an earlier process may have
//!   registered (of several the first: nothing was registered or removed
//!   under this login yet), or whose registration or removal failed; and one
//!   cleared or replaced while its registration was in flight. A registered
//!   token that is replaced is not: the server keeps one record per login, so
//!   the registration of the new one takes its place;
//! - a kept token is removed before anything is registered, whatever the
//!   gateway and `Push_enable` say, with a session whose start was handled
//!   and while it is connected. "None there" is a success; any failure (a
//!   401 or 403 too) is due again in the next session, once per session, and
//!   holds no registration back. One without an answer is due again in the
//!   same session too, once for each later sync (a reconnect brings one): it
//!   may have been sent before a loss was noticed ([`Tried`]). After a 401 or
//!   403 of `push.info` or of the current token's registration the session
//!   removes nothing either;
//! - a token set again before its removal was sent is not removed; one set
//!   again while the removal is in flight is registered after its answer: a
//!   kept token never has the current one's value. A removal that failed may
//!   still reach the server after the registration that follows it, so the
//!   next session start registers once more, the hour notwithstanding;
//! - at most [`MAX_GONE`] are kept, only in memory (the token is never
//!   written to the disk). They go with the login ([`workspace_replaced`]),
//!   except when the stored login is restored, or its user signs in by hand
//!   before that ([`restored`]), and with an actor that panicked;
//! - a sign-out sends nothing (the server removes the login's record); the
//!   registered mark goes with the login ([`workspace_replaced`]);
//! - the server keeps one record per token and app name, for the login that
//!   registered last: when an account signs out, is signed out by the server
//!   or is removed, the record may go with it, so every other account of this
//!   app on that server registers again at once, the hour, a hold after a
//!   failure and a used retry notwithstanding ([`login_ended`]; without a
//!   session, or after a 401 or 403 in it, at its next start). The order
//!   against the revoke does not matter: a registration takes the record over
//!   for its own login. A registration of the ended login still in flight can
//!   take it back, so its end tells the accounts once more, this one's own
//!   next login included. Two accounts are on one server when their addresses
//!   are equal or both servers' public `uniqueID` is. Not told: the others
//!   when an account whose actor had stopped is removed.
//!
//! Requests run in spawned tasks that post a [`PushDone`]; the client is the
//! account's (`session::client`), used only with a session that completed a
//! sync, not while suspended and not for a cleartext server the host does
//! not allow. Nothing of the token reaches a log line or the state.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use tokio::sync::oneshot;

use rocketchat::rest::{PushInfo, PushTokenRemoved};
use rocketchat::{RestClient, ServerUrl};
use rustket_core::ServerId;
use rustket_core::deeplink::push_host;
use rustket_core::workspace::{Changes, ConnectionState, Dirty};

use super::actor::{Actor, Cmd, Done};
use super::{lifecycle, view};
use crate::dto::push::{PushState, PushStatus};
use crate::dto::rich::MAX_URL_LEN;
use crate::error::ErrorInfo;
use crate::push::DeviceToken;
use crate::{Account, AppShared, FfiError};

/// The wait before the one retry in a session of a failed registration or
/// `push.info`.
pub(crate) const RETRY_DELAY: Duration = Duration::from_secs(60);
/// A session start does not register again a token this login registered
/// this recently.
pub(crate) const FRESH_FOR: Duration = Duration::from_secs(60 * 60);
/// The most tokens kept for their removal; the oldest goes first. The server
/// holds one record per login, so only one of them can still be there: the
/// others are kept because an answer did not say.
const MAX_GONE: usize = 4;
/// The public setting that says whether the server sends pushes.
const PUSH_ENABLE: &str = "Push_enable";
/// The public setting that names the server, at whatever address.
const UNIQUE_ID: &str = "uniqueID";
/// The public settings the server makes its own address of.
const SITE_URL: &str = "Site_Url";
const FORCE_SSL: &str = "Force_SSL";

/// A command of this area.
pub(crate) enum PushCmd {
    /// The app's token was set or cleared: read it again; the reply goes
    /// once the state that shows it is published.
    TokenChanged(Option<oneshot::Sender<()>>),
    /// A login on this server or another ended (another account's, or an
    /// earlier one of this account whose registration was answered only
    /// now): on this server the token is registered again.
    LoginEnded(Arc<PushServer>),
    /// The facade's tests: moves this account's push clock forward.
    TestAdvanceClock(Duration),
    /// The facade's tests: the delay of the retry.
    TestRetryDelay(Duration),
}

/// The end of a request of this area, or its retry timer.
pub(crate) enum PushDone {
    Registered {
        epoch: u64,
        seq: u64,
        /// The session generation it was sent in.
        generation: u64,
        result: rocketchat::Result<()>,
    },
    Removed {
        epoch: u64,
        seq: u64,
        /// The session generation it was sent in.
        generation: u64,
        /// [`PushAcct::syncs`] when it was sent.
        syncs: u64,
        result: rocketchat::Result<PushTokenRemoved>,
    },
    Info {
        epoch: u64,
        seq: u64,
        /// The session generation it was asked in.
        generation: u64,
        result: rocketchat::Result<PushInfo>,
    },
    Retry {
        epoch: u64,
        generation: u64,
        seq: u64,
    },
}

/// A server as the accounts recognise it.
pub(crate) struct PushServer {
    url: ServerUrl,
    /// The server's `uniqueID`, when its settings are known.
    unique_id: Option<String>,
}

impl PushServer {
    fn of(actor: &Actor) -> Self {
        let id = actor.ws.settings().str(UNIQUE_ID);
        Self {
            url: actor.url.clone(),
            unique_id: id.filter(|id| !id.is_empty()).map(str::to_owned),
        }
    }

    fn same(&self, other: &Self) -> bool {
        self.url == other.url || (self.unique_id.is_some() && self.unique_id == other.unique_id)
    }
}

/// What this login registered, and when (the push clock); no time once
/// another login, or a removal that failed here, may take the record away.
struct Mark {
    token: Arc<DeviceToken>,
    at: Option<Instant>,
}

/// What `push.info` said of the server's gateway.
#[derive(Clone, Copy)]
enum Gateway {
    /// Rocket.Chat's own: nothing is registered.
    Official,
    /// Another one, or not known.
    Other,
}

enum Job {
    Info,
    Register(Arc<DeviceToken>),
    Remove(Arc<DeviceToken>),
}

struct Busy {
    seq: u64,
    job: Job,
}

/// A token not wanted any more that the server may still hold.
pub(super) struct Gone {
    token: Arc<DeviceToken>,
    /// When its removal failed last.
    tried: Option<Tried>,
}

/// When a removal failed.
#[derive(Clone, Copy)]
struct Tried {
    /// The session generation in which it was sent.
    generation: u64,
    /// For one that got no answer: [`PushAcct::syncs`] when it was sent.
    unheard: Option<u64>,
}

/// The account's side. No `Debug`: it holds the token.
pub(super) struct PushAcct {
    /// The app's token as the actor last read it.
    token: Option<Arc<DeviceToken>>,
    /// The token this login registered last, and when.
    registered: Option<Mark>,
    /// The session start asked for a registration.
    due: bool,
    /// The request in flight.
    busy: Option<Busy>,
    /// To be removed from the server, the oldest first; never one with the
    /// current token's value ([`Self::keep`]).
    gone: Vec<Gone>,
    /// The server may hold the current token without a mark: an earlier
    /// process may have registered it, or an answer did not say.
    unsure: bool,
    /// When a removal of the current token failed.
    tried: Option<Tried>,
    /// A removal of the current token failed since its last registration: it
    /// may still reach the server after the next one.
    late: bool,
    /// Numbers the requests and the retry timers.
    next: u64,
    /// The session generation whose start was handled.
    session: Option<u64>,
    /// Counts the completed syncs. A reconnect brings one; so do, seldom,
    /// events lost on a connection that holds.
    syncs: u64,
    /// What `push.info` said in this session; `None` until it answered.
    gateway: Option<Gateway>,
    /// The token was removed from a server on Rocket.Chat's own gateway
    /// since this login began or last sent a registration.
    swept: bool,
    /// The session's one retry was used.
    retried: bool,
    /// After a failure: nothing until the retry's timer or the next session
    /// start (or another token).
    held: bool,
    /// A 401 or 403 in this session: no more attempts in it.
    refused: bool,
    /// The last attempt (`push.info`, or the registration of the current
    /// token) failed, or a refusal holds the session.
    failed: bool,
    /// The retry timer armed, by number.
    retry: Option<u64>,
    /// The last answer's `defaultPushGateway` under this login.
    official: Option<bool>,
    /// Added to the monotonic clock (the facade's tests).
    clock: Duration,
    /// Replaces [`RETRY_DELAY`] (the facade's tests).
    retry_delay: Option<Duration>,
}

impl PushAcct {
    pub(super) fn new(token: Option<Arc<DeviceToken>>) -> Self {
        Self {
            token,
            registered: None,
            due: false,
            busy: None,
            gone: Vec::new(),
            unsure: true,
            tried: None,
            late: false,
            next: 0,
            session: None,
            syncs: 0,
            gateway: None,
            swept: false,
            retried: false,
            held: false,
            refused: false,
            failed: false,
            retry: None,
            official: None,
            clock: Duration::ZERO,
            retry_delay: None,
        }
    }

    fn now(&self) -> Instant {
        Instant::now() + self.clock
    }

    /// Whether this login registered the current token.
    fn current(&self) -> bool {
        match (&self.registered, &self.token) {
            (Some(m), Some(t)) => m.token.same(t),
            _ => false,
        }
    }

    /// Whether `token` has the current token's value, by which the server
    /// removes.
    fn wanted(&self, token: &DeviceToken) -> bool {
        self.token.as_ref().is_some_and(|t| t.value == token.value)
    }

    /// The server may hold `token`, which is not wanted any more: its removal
    /// is due. `tried`: when it failed.
    fn keep(&mut self, token: Arc<DeviceToken>, tried: Option<Tried>) {
        if self.wanted(&token) {
            self.unsure = true;
            self.tried = tried;
            self.late |= tried.is_some();
            return;
        }
        self.gone.retain(|g| g.token.value != token.value);
        if self.gone.len() == MAX_GONE {
            self.gone.remove(0);
        }
        self.gone.push(Gone { token, tried });
    }

    /// The registration of `token` is in flight.
    fn registering(&self, token: &DeviceToken) -> bool {
        matches!(&self.busy, Some(Busy { job: Job::Register(t), .. }) if t.same(token))
    }
}

pub(super) fn handle(actor: &mut Actor, cmd: PushCmd) {
    match cmd {
        PushCmd::TokenChanged(reply) => {
            token_changed(actor);
            actor.publish_state();
            if let Some(reply) = reply {
                let _ = reply.send(());
            }
        }
        PushCmd::LoginEnded(server) => {
            if actor.is_signed_in() && server.same(&PushServer::of(actor)) {
                if let Some(mark) = &mut actor.push.registered {
                    mark.at = None;
                }
                let p = &mut actor.push;
                p.due = true;
                // The server can fail a registration that meets the revoke
                // of the ended login: it has a retry of its own.
                p.failed = p.refused;
                p.held = false;
                p.retried = false;
                p.retry = None;
                drive(actor);
            }
        }
        PushCmd::TestAdvanceClock(by) => actor.push.clock += by,
        PushCmd::TestRetryDelay(d) => actor.push.retry_delay = Some(d),
    }
}

/// The account's login ends (a sign-out, the server's end of the session, a
/// removal): the other accounts on its server register the token again.
/// Called before the workspace is replaced, whose settings name the server.
pub(super) fn login_ended(actor: &Actor) {
    let server = Arc::new(PushServer::of(actor));
    actor.with_app(|app| tell_accounts(app, Some(&actor.sid), &server));
}

/// Tells every account but `except` that a login on `server` ended.
fn tell_accounts(app: &AppShared, except: Option<&ServerId>, server: &Arc<PushServer>) {
    for a in app.account_handles() {
        if except != Some(&a.shared.server_id) {
            let _ = a.send(Cmd::Push(PushCmd::LoginEnded(server.clone())));
        }
    }
}

fn token_changed(actor: &mut Actor) {
    // Once the `Rustket` is gone nothing is read (and nothing removed).
    let Some(token) = actor.with_app(|app| app.push.token()) else {
        return;
    };
    let same = match (&token, &actor.push.token) {
        (Some(a), Some(b)) => a.same(b),
        (None, None) => true,
        _ => false,
    };
    if same {
        return;
    }
    let p = &mut actor.push;
    let old = std::mem::replace(&mut p.token, token);
    p.failed = p.refused;
    p.held = false;
    p.retry = None;
    if let Some(old) = old {
        went(p, old);
    }
    // Set again before its removal was sent: it is the current one.
    if let Some(token) = &p.token
        && let Some(at) = p.gone.iter().position(|g| g.token.value == token.value)
    {
        p.tried = p.gone.remove(at).tried;
        p.late = p.tried.is_some();
        p.unsure = true;
    }
    drive(actor);
}

/// The current token was cleared or replaced: what the server may hold of it
/// is kept for its removal. A registration in flight decides by its answer.
fn went(p: &mut PushAcct, old: Arc<DeviceToken>) {
    if p.token.is_none()
        && let Some(mark) = p.registered.take()
    {
        p.keep(mark.token, None);
    }
    // Only the first that goes can be an earlier process's.
    let unsure = std::mem::replace(&mut p.unsure, false);
    let tried = p.tried.take();
    p.late = false;
    if unsure && !p.registering(&old) {
        p.keep(old, tried);
    }
}

/// A sync of the current session completed: the first one is the session's
/// start for this area.
pub(super) fn session_synced(actor: &mut Actor) {
    // Before the token is registered: `push_note` finds the account by it.
    keep_site_url(actor);
    let generation = actor.session.generation;
    actor.push.syncs += 1;
    if actor.push.session == Some(generation) {
        // The connection is back: a removal may have waited for it, or got no
        // answer without it.
        if !actor.push.gone.is_empty() {
            drive(actor);
        }
        return;
    }
    let now = actor.push.now();
    let p = &mut actor.push;
    p.session = Some(generation);
    p.gateway = None;
    p.retried = false;
    p.held = false;
    p.refused = false;
    p.retry = None;
    let fresh = p.current()
        && p.registered
            .as_ref()
            .and_then(|m| m.at)
            .is_some_and(|at| now.saturating_duration_since(at) < FRESH_FOR);
    p.due = !fresh;
    drive(actor);
}

/// The settings changed over the live connection, or came after their sync:
/// the server's own address is in the config before a suspension that follows.
/// Saved settings may be older than what the config has.
pub(super) fn after_changes(actor: &Actor, changes: &Changes) {
    if changes.areas.intersects(Dirty::SETTINGS)
        && actor.is_signed_in()
        && rustket_core::cache::account::live(&actor.ws)
    {
        keep_site_url(actor);
    }
}

/// The server entry's `site_url` follows the settings, at each sync and when
/// they change after it. Settings without a `Site_Url` say nothing.
pub(super) fn keep_site_url(actor: &Actor) {
    let settings = actor.ws.settings();
    let Some(site) = settings.str(SITE_URL) else {
        return;
    };
    let site = push_host(site, settings.bool(FORCE_SSL) == Some(true))
        .map(|u| u.as_str().to_owned())
        .filter(|u| u.len() <= MAX_URL_LEN);
    let edited = actor.with_app(|app| {
        let known = app
            .config
            .read(|c| c.server(&actor.sid).is_none_or(|e| e.site_url == site));
        if known.unwrap_or(true) {
            return Ok(());
        }
        app.config.edit(|c| {
            if let Some(e) = c.server_mut(&actor.sid) {
                e.site_url = site;
            }
        })
    });
    if let Some(Err(e)) = edited {
        tracing::debug!(server = %actor.sid, error = %e, "the server's own address was not noted");
    }
}

/// The workspace is replaced (a sign-in, a sign-out): what this login
/// registered, what waits for its removal and every request's answer go with
/// it.
pub(super) fn workspace_replaced(actor: &mut Actor) {
    let p = &mut actor.push;
    let (token, clock, retry_delay) = (p.token.take(), p.clock, p.retry_delay);
    *p = PushAcct {
        clock,
        retry_delay,
        ..PushAcct::new(token)
    };
}

/// The stored login of an earlier process is restored, or its user signs in
/// by hand before it could be read, which replaces the workspace too
/// (`replace`): a token cleared before that was registered for this very user,
/// if at all, so its removal stays due (the server removes by token and user).
pub(super) fn restored(actor: &mut Actor, replace: impl FnOnce(&mut Actor)) {
    let gone = std::mem::take(&mut actor.push.gone);
    replace(actor);
    actor.push.gone = gone;
}

/// The client to send with now: signed in, a session whose start was
/// handled (a sync of it completed), not suspended, the server allowed.
fn sendable(actor: &Actor) -> Option<RestClient> {
    // The suspension check stays although a suspension also ends the
    // session: the rule "nothing while suspended" does not rest on it.
    if !view::is_loaded(actor)
        || lifecycle::is_suspended(actor)
        || actor.push.session != Some(actor.session.generation)
        || actor.check_cleartext().is_err()
    {
        return None;
    }
    actor.rest.clone()
}

fn server_off(actor: &Actor) -> bool {
    actor.ws.settings().bool(PUSH_ENABLE) == Some(false)
}

/// Starts what is due, when nothing is in flight.
fn drive(actor: &mut Actor) {
    if actor.push.busy.is_some() || !actor.is_signed_in() {
        return;
    }
    let Some(rest) = sendable(actor) else {
        // What has to go is kept for the next session.
        return;
    };
    if let Some(gone) = next_gone(actor) {
        remove(actor, rest, gone);
        return;
    }
    match actor.push.token.clone() {
        None => {}
        Some(token) => {
            if server_off(actor) {
                return;
            }
            let p = &mut actor.push;
            let on_hold = p.held || p.refused;
            match p.gateway {
                None if on_hold => {}
                None => read_info(actor, rest),
                Some(Gateway::Official) => {
                    if let Some(mark) = p.registered.take() {
                        p.swept |= mark.token.same(&token);
                        remove(actor, rest, mark.token);
                    } else if !p.swept {
                        p.swept = true;
                        p.unsure = false;
                        remove(actor, rest, token);
                    }
                }
                Some(Gateway::Other) if on_hold || (p.current() && !p.due) => {}
                Some(Gateway::Other) => register(actor, rest, token),
            }
        }
    }
}

/// Takes the next token to remove now: one whose removal has not failed in
/// this session, or got no answer before its last sync; while connected
/// (without a connection it would be the session's one try) and not after a
/// 401 or 403.
fn next_gone(actor: &mut Actor) -> Option<Arc<DeviceToken>> {
    if actor.push.refused || *actor.ws.connection() != ConnectionState::Connected {
        return None;
    }
    let generation = actor.session.generation;
    let syncs = actor.push.syncs;
    let gone = &mut actor.push.gone;
    let due = |t: Tried| t.generation != generation || t.unheard.is_some_and(|n| n != syncs);
    let at = gone.iter().position(|g| g.tried.is_none_or(due))?;
    Some(gone.remove(at).token)
}

fn begin(actor: &mut Actor, job: Job) -> u64 {
    actor.push.next += 1;
    let seq = actor.push.next;
    actor.push.busy = Some(Busy { seq, job });
    seq
}

fn register(actor: &mut Actor, rest: RestClient, token: Arc<DeviceToken>) {
    actor.push.due = false;
    // The server may take the token although the answer is a failure.
    actor.push.swept = false;
    actor.push.tried = None;
    let seq = begin(actor, Job::Register(token.clone()));
    let (tx, epoch, generation) = (actor.done_tx.clone(), actor.epoch, actor.session.generation);
    let (app, shared) = (actor.app.clone(), actor.shared.clone());
    let signouts = shared.signouts.load(Ordering::SeqCst);
    let server = Arc::new(PushServer::of(actor));
    tokio::spawn(async move {
        let result = rest
            .push_token_register(token.kind.into(), &token.value, &token.app_name)
            .await;
        drop(token);
        // The login ended meanwhile: the record is this dead login's now.
        if shared.signouts.load(Ordering::SeqCst) != signouts
            && let Some(app) = app.upgrade()
        {
            tell_accounts(&app, None, &server);
        }
        let _ = tx.send(Done::Push(PushDone::Registered {
            epoch,
            seq,
            generation,
            result,
        }));
    });
}

fn remove(actor: &mut Actor, rest: RestClient, token: Arc<DeviceToken>) {
    let seq = begin(actor, Job::Remove(token.clone()));
    let (tx, epoch, generation) = (actor.done_tx.clone(), actor.epoch, actor.session.generation);
    let syncs = actor.push.syncs;
    tokio::spawn(async move {
        let result = rest.push_token_remove(&token.value).await;
        drop(token);
        let _ = tx.send(Done::Push(PushDone::Removed {
            epoch,
            seq,
            generation,
            syncs,
            result,
        }));
    });
}

/// `push.info`: what it says decides whether anything is registered.
fn read_info(actor: &mut Actor, rest: RestClient) {
    let seq = begin(actor, Job::Info);
    let (tx, epoch, generation) = (actor.done_tx.clone(), actor.epoch, actor.session.generation);
    tokio::spawn(async move {
        let result = rest.push_info().await;
        let _ = tx.send(Done::Push(PushDone::Info {
            epoch,
            seq,
            generation,
            result,
        }));
    });
}

/// Takes the request in flight when `epoch` and `seq` name it.
fn finish(actor: &mut Actor, epoch: u64, seq: u64) -> Option<Job> {
    if epoch != actor.epoch || actor.push.busy.as_ref().is_none_or(|b| b.seq != seq) {
        return None;
    }
    actor.push.busy.take().map(|b| b.job)
}

/// A 401 or 403: not retried in the session. A 401 page (a gateway's) is not
/// one: Rocket.Chat answers in JSON.
fn refused(e: &rocketchat::Error) -> bool {
    use rocketchat::Error as E;
    e.is_not_logged_in()
        || matches!(
            e,
            E::Unauthorized { code: Some(_), .. }
                | E::Api { status: 403, .. }
                | E::Status { status: 403, .. }
        )
}

/// Whether a request ended without a word of the server or of anything before
/// it.
fn unheard(e: &rocketchat::Error) -> bool {
    use rocketchat::Error as E;
    matches!(e, E::Http(_) | E::Timeout(_) | E::Io(_) | E::Proxy(_))
}

pub(super) fn done(actor: &mut Actor, done: PushDone) {
    match done {
        PushDone::Registered {
            epoch,
            seq,
            generation,
            result,
        } => {
            let Some(Job::Register(token)) = finish(actor, epoch, seq) else {
                return;
            };
            registered(actor, token, generation, result);
        }
        PushDone::Removed {
            epoch,
            seq,
            generation,
            syncs,
            result,
        } => {
            let Some(Job::Remove(token)) = finish(actor, epoch, seq) else {
                return;
            };
            match result {
                Ok(PushTokenRemoved::Removed) => {
                    tracing::debug!(server = %actor.sid, "push token removed");
                }
                Ok(PushTokenRemoved::NoneThere) => {
                    tracing::debug!(server = %actor.sid, "push token was not registered");
                }
                Err(e) => {
                    let kind = ErrorInfo::from(&FfiError::of_action(&e)).kind;
                    tracing::debug!(server = %actor.sid, ?kind, "push token removal failed");
                    let unheard = unheard(&e).then_some(syncs);
                    let tried = Tried {
                        generation,
                        unheard,
                    };
                    actor.push.keep(token, Some(tried));
                }
            }
            drive(actor);
        }
        PushDone::Info {
            epoch,
            seq,
            generation,
            result,
        } => {
            if finish(actor, epoch, seq).is_none() {
                return;
            }
            // One asked in an earlier session: the current one asks itself.
            if generation == actor.session.generation {
                info_read(actor, generation, result);
            }
            drive(actor);
        }
        PushDone::Retry {
            epoch,
            generation,
            seq,
        } => {
            // The generation check stays although a suspension aborts the
            // timers: a timer must not lift a later session's hold.
            let p = &mut actor.push;
            if epoch != actor.epoch
                || generation != actor.session.generation
                || p.retry != Some(seq)
            {
                return;
            }
            p.retry = None;
            p.held = false;
            drive(actor);
        }
    }
}

/// The answer of this session's `push.info`.
fn info_read(actor: &mut Actor, generation: u64, result: rocketchat::Result<PushInfo>) {
    let official = match result {
        Ok(info) => info.default_push_gateway,
        // An older server, which cannot say.
        Err(e) if e.is_endpoint_not_found() || e.is_method_not_found() => None,
        Err(e) => {
            let kind = ErrorInfo::from(&FfiError::of_action(&e)).kind;
            tracing::debug!(server = %actor.sid, ?kind, "push info not read");
            // A failure without a token (cleared meanwhile) holds back none
            // set later, a refusal does.
            let refused = refused(&e);
            if refused || actor.push.token.is_some() {
                failed(actor, generation, refused);
            }
            return;
        }
    };
    let p = &mut actor.push;
    p.failed = false;
    p.official = official;
    p.gateway = Some(if official == Some(true) {
        Gateway::Official
    } else {
        Gateway::Other
    });
}

fn registered(
    actor: &mut Actor,
    token: Arc<DeviceToken>,
    generation: u64,
    result: rocketchat::Result<()>,
) {
    let still = actor.push.token.as_ref().is_some_and(|t| t.same(&token));
    match result {
        Ok(()) => {
            tracing::debug!(server = %actor.sid, "push token registered");
            // It took the place of whatever the server held for this login.
            actor.push.unsure = false;
            if !still {
                // Cleared or replaced meanwhile: taken off the server again
                // (`drive`).
                actor.push.registered = None;
                actor.push.keep(token, None);
            } else {
                // Due again since it was sent, or removed late: it may have
                // lost the record.
                let late = std::mem::replace(&mut actor.push.late, false);
                let at = (!actor.push.due && !late).then(|| actor.push.now());
                actor.push.registered = Some(Mark { token, at });
                actor.push.failed = false;
            }
        }
        Err(e) => {
            let kind = ErrorInfo::from(&FfiError::of_action(&e)).kind;
            tracing::debug!(server = %actor.sid, ?kind, "push token registration failed");
            // The server may have taken it all the same, in the place of the
            // one registered before.
            if let Some(mark) = &mut actor.push.registered
                && !mark.token.same(&token)
            {
                mark.at = None;
                actor.push.due = true;
            }
            if !still {
                actor.push.keep(token, None);
            } else {
                actor.push.unsure = true;
                if generation == actor.session.generation {
                    // The retry registers again also the token this login
                    // registered.
                    actor.push.due = true;
                }
                failed(actor, generation, refused(&e));
            }
        }
    }
    drive(actor);
}

/// `push.info`, or a registration of the current token, sent in session
/// `generation` failed.
/// One of an earlier session changes nothing: the current session's start
/// decides.
fn failed(actor: &mut Actor, generation: u64, refused: bool) {
    if generation != actor.session.generation {
        return;
    }
    let p = &mut actor.push;
    p.failed = true;
    p.held = true;
    if refused {
        p.refused = true;
        return;
    }
    if p.retried {
        return;
    }
    p.retried = true;
    p.next += 1;
    let seq = p.next;
    p.retry = Some(seq);
    let delay = p.retry_delay.unwrap_or(RETRY_DELAY);
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    actor.timers.spawn(async move {
        tokio::time::sleep(delay).await;
        let _ = tx.send(Done::Push(PushDone::Retry {
            epoch,
            generation,
            seq,
        }));
    });
}

/// `AccountSnapshot.push`.
pub(super) fn state(actor: &Actor) -> PushState {
    let p = &actor.push;
    let status = if p.token.is_none() {
        PushStatus::NoToken
    } else if actor.is_signed_in() && server_off(actor) {
        PushStatus::ServerOff
    } else if p.official == Some(true) {
        PushStatus::OfficialGateway
    } else if p.current() && !p.due {
        // Also when this session's question failed: nothing is due.
        PushStatus::Registered
    } else if p.failed && p.busy.is_none() {
        PushStatus::Failed
    } else if p.current() {
        PushStatus::Registered
    } else {
        PushStatus::Waiting
    };
    PushState {
        status,
        official_gateway: p.official,
    }
}

/// For the facade's own tests (Rust only, not exported to the apps).
impl Account {
    /// Moves this account's push clock forward by `by` (the hour after
    /// which a session start registers the same token again).
    #[doc(hidden)]
    pub fn advance_push_clock_for_tests(&self, by: Duration) {
        let _ = self.send(Cmd::Push(PushCmd::TestAdvanceClock(by)));
    }

    /// Replaces the 60 s before the retry of a failed `push.info` or
    /// registration.
    #[doc(hidden)]
    pub fn set_push_retry_delay_for_tests(&self, delay: Duration) {
        let _ = self.send(Cmd::Push(PushCmd::TestRetryDelay(delay)));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll, Wake, Waker};

    use rocketchat::rest::{PushInfo, PushTokenRemoved};
    use rustket_core::ServerId;
    use rustket_core::workspace::ConnectionState;
    use tokio::sync::oneshot;

    use super::{
        DeviceToken, Job, MAX_GONE, PushAcct, PushCmd, PushDone, done, handle, session_synced,
        state,
    };
    use crate::Rustket;
    use crate::account::AccountShared;
    use crate::account::actor::Actor;
    use crate::account::actor::tests::{app, bare_actor};
    use crate::account::{session, view};
    use crate::dto::account::AccountPhase;
    use crate::dto::push::{PushStatus, PushTokenKind};

    /// Reads the account's published push status when the reply wakes it
    /// (a oneshot's send wakes its receiver on the sending thread).
    struct SeenAtReply {
        shared: Arc<AccountShared>,
        seen: Mutex<Option<PushStatus>>,
    }

    impl Wake for SeenAtReply {
        fn wake(self: Arc<Self>) {
            self.wake_by_ref();
        }

        fn wake_by_ref(self: &Arc<Self>) {
            let status = self.shared.state.get().map(|s| s.push.status);
            *self.seen.lock().unwrap() = status;
        }
    }

    /// The token command's reply goes only once the state that shows the
    /// token is published. Seen red with the handler's own publish removed,
    /// and with the reply sent before the token is read.
    #[test]
    fn the_reply_follows_the_published_state() {
        let (rk, app, _listener) = app();
        let (mut actor, _cmd) = bare_actor(&app, ServerId("s1".into()), "http://127.0.0.1:1");
        actor.publish_state();
        futures::executor::block_on(rk.set_push_token(
            PushTokenKind::Fcm,
            "tok-a".to_owned(),
            "app".to_owned(),
        ))
        .unwrap();
        assert_eq!(
            actor.shared.state.get().map(|s| s.push.status),
            Some(PushStatus::NoToken)
        );
        let see = Arc::new(SeenAtReply {
            shared: actor.shared.clone(),
            seen: Mutex::new(None),
        });
        let waker = Waker::from(see.clone());
        let (tx, mut rx) = oneshot::channel();
        assert!(
            Pin::new(&mut rx)
                .poll(&mut Context::from_waker(&waker))
                .is_pending()
        );
        handle(&mut actor, PushCmd::TokenChanged(Some(tx)));
        assert!(matches!(
            Pin::new(&mut rx).poll(&mut Context::from_waker(&waker)),
            Poll::Ready(Ok(()))
        ));
        assert_eq!(*see.seen.lock().unwrap(), Some(PushStatus::Waiting));
    }

    /// xorshift64*: the same walk for the same seed everywhere.
    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n
        }
    }

    /// How a request ends.
    #[derive(Clone, Copy, Debug)]
    enum End {
        Answered,
        /// Done by the server, but the answer was lost.
        Lost,
        Failed,
        Refused,
    }

    /// The server's side of one login, as Rocket.Chat 8.9.1 keeps it: one
    /// record, which a registration replaces.
    struct Server {
        record: Option<String>,
        official: bool,
    }

    /// The actor, the host's token and the server, without a network: the
    /// requests the actor starts go nowhere, their ends come from the walk.
    struct Walk {
        actor: Actor,
        rk: Arc<Rustket>,
        server: Server,
        wanted: Option<&'static str>,
        /// The last request seen: its number, the session it was sent in and
        /// the syncs before it.
        sent: (u64, u64, u64),
        /// Tokens whose removal failed in the current session, and whether it
        /// got no answer since the last sync.
        failed: Vec<(String, bool)>,
        log: Vec<String>,
    }

    impl Walk {
        fn token(&mut self, value: Option<&'static str>) {
            self.log.push(format!("token {value:?}"));
            self.wanted = value;
            let rk = self.rk.clone();
            futures::executor::block_on(async {
                match value {
                    Some(v) => rk
                        .set_push_token(PushTokenKind::Fcm, v.to_owned(), "app".to_owned())
                        .await
                        .unwrap(),
                    None => rk.clear_push_token().await,
                }
            });
            handle(&mut self.actor, PushCmd::TokenChanged(None));
            let status = state(&self.actor).status;
            assert_eq!(status == PushStatus::NoToken, value.is_none());
            self.look();
        }

        /// Notes the request that was sent last. At rest nothing is left to
        /// remove but what was tried. A token that is not wanted
        /// is not removed again in the session in which that failed, or before
        /// the next sync when it got no answer.
        fn look(&mut self) {
            let generation = self.actor.session.generation;
            let p = &self.actor.push;
            assert!(p.gone.len() <= MAX_GONE);
            assert!(!p.gone.iter().any(|g| p.wanted(&g.token)));
            let live = p.session == Some(generation) && !p.refused;
            if live && p.busy.is_none() {
                let tried = |g: &super::Gone| self.failed.iter().any(|(f, _)| *f == g.token.value);
                assert!(p.gone.iter().all(tried), "left: {:?}", self.log);
            }
            let Some(busy) = p.busy.as_ref().filter(|b| b.seq != self.sent.0) else {
                return;
            };
            self.sent = (busy.seq, generation, p.syncs);
            assert_eq!(p.session, Some(generation), "{:?}", self.log);
            match &busy.job {
                Job::Register(t) => self.failed.retain(|(f, _)| *f != t.value),
                Job::Remove(t) if !p.wanted(t) => {
                    let failed = self.failed.iter().any(|(f, _)| *f == t.value);
                    assert!(!failed, "{:?}", self.log);
                }
                _ => {}
            }
        }

        /// The session ends; what is in flight stays so.
        fn leave(&mut self) {
            self.log.push("leave".to_owned());
            self.actor.session.generation += 1;
            self.actor.timers.abort_all();
            self.actor
                .ws
                .apply_connection(ConnectionState::Disconnected);
        }

        /// The next session, whose first sync completes.
        fn enter(&mut self) {
            self.leave();
            self.log.push("enter".to_owned());
            self.failed.clear();
            self.actor.ws.apply_connection(ConnectionState::Connected);
            session_synced(&mut self.actor);
            self.look();
        }

        /// The connection is lost and back within the session.
        fn back(&mut self) {
            if self.actor.push.session != Some(self.actor.session.generation) {
                return;
            }
            self.log.push("back".to_owned());
            self.failed.retain(|(_, unheard)| !unheard);
            self.actor.ws.apply_connection(ConnectionState::Connected);
            session_synced(&mut self.actor);
            self.look();
        }

        /// The request in flight ends, if there is one.
        fn answer(&mut self, end: End) -> bool {
            let Some(busy) = &self.actor.push.busy else {
                return false;
            };
            let (_, generation, syncs) = self.sent;
            let (seq, epoch) = (busy.seq, self.actor.epoch);
            let arrives = matches!(end, End::Answered | End::Lost);
            let error = match end {
                End::Refused => rocketchat::Error::Status {
                    status: 403,
                    body: String::new(),
                },
                _ => rocketchat::Error::Timeout("push"),
            };
            let ok = matches!(end, End::Answered);
            let answer = match &busy.job {
                Job::Info => {
                    self.log.push(format!("info {end:?}"));
                    PushDone::Info {
                        epoch,
                        seq,
                        generation,
                        result: if ok {
                            Ok(PushInfo {
                                default_push_gateway: Some(self.server.official),
                                ..PushInfo::default()
                            })
                        } else {
                            Err(error)
                        },
                    }
                }
                Job::Register(t) => {
                    self.log.push(format!("register {} {end:?}", t.value));
                    if arrives {
                        self.server.record = Some(t.value.clone());
                    }
                    PushDone::Registered {
                        epoch,
                        seq,
                        generation,
                        result: if ok { Ok(()) } else { Err(error) },
                    }
                }
                Job::Remove(t) => {
                    self.log.push(format!("remove {} {end:?}", t.value));
                    let there = self.server.record.as_ref() == Some(&t.value);
                    if arrives && there {
                        self.server.record = None;
                    }
                    let unheard = matches!(error, rocketchat::Error::Timeout(_));
                    let synced_since = unheard && syncs != self.actor.push.syncs;
                    if !ok && generation == self.actor.session.generation {
                        // The last try counts.
                        self.failed.retain(|(f, _)| *f != t.value);
                        if !synced_since {
                            self.failed.push((t.value.clone(), unheard));
                        }
                    }
                    PushDone::Removed {
                        epoch,
                        seq,
                        generation,
                        syncs,
                        result: match (ok, there) {
                            (true, true) => Ok(PushTokenRemoved::Removed),
                            (true, false) => Ok(PushTokenRemoved::NoneThere),
                            _ => Err(error),
                        },
                    }
                }
            };
            done(&mut self.actor, answer);
            self.look();
            true
        }

        /// At rest: every request answered, in two sessions.
        fn settle(&mut self) {
            for _ in 0..2 {
                self.enter();
                let mut requests = 0;
                while self.answer(End::Answered) {
                    requests += 1;
                    assert!(requests < 20, "no rest: {:?}", self.log);
                }
            }
        }
    }

    /// What waits for its removal is bounded, each value once; the oldest goes
    /// first. Seen red without the bound.
    #[test]
    fn what_is_kept_is_bounded() {
        let mut p = PushAcct::new(None);
        for n in [0, 1, 2, 3, 1, 4, 5] {
            let token = DeviceToken {
                kind: PushTokenKind::Fcm,
                value: format!("tok-{n}"),
                app_name: "app".to_owned(),
            };
            p.keep(Arc::new(token), None);
        }
        let kept: Vec<_> = p.gone.iter().map(|g| g.token.value.as_str()).collect();
        assert_eq!(kept, ["tok-3", "tok-1", "tok-4", "tok-5"]);
        assert_eq!(kept.len(), MAX_GONE);
    }

    /// Tokens set and cleared, sessions that come and go, answers that come
    /// late, fail or are lost: at rest with a session the server holds the
    /// wanted token (or none on Rocket.Chat's own gateway) and no other, and
    /// nothing is left to remove. The first token may be one an earlier
    /// process registered. Seen red with each of: `gone` dropped by `drive`
    /// without a session, a failed removal not kept, a registration that
    /// failed not kept (`registered`), `unsure` or `tried` never set, and
    /// with the syncs of the failure in place of those of the request.
    #[test]
    fn the_server_ends_with_the_wanted_token_or_none() {
        const TOKENS: [&str; 6] = ["a", "b", "c", "d", "e", "f"];
        let (rk, app, _listener) = app();
        let mut client = None;
        for seed in 1..=5000u64 {
            futures::executor::block_on(rk.clear_push_token());
            // Never driven, so that no request of the actor leaves. Tens of
            // thousands to a closed port, each refused only after two seconds
            // on Windows, held up the tests beside this one.
            let still = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let _in = still.enter();
            let (mut actor, _cmd) = bare_actor(&app, ServerId("s1".into()), "http://127.0.0.1:1");
            actor.credentials = Some(rocketchat::Credentials::new("u1", "token-1"));
            actor.phase = AccountPhase::SignedIn;
            let rest = client.get_or_insert_with(|| session::client(&actor).unwrap());
            actor.rest = Some(rest.clone());
            view::first_load_applied(&mut actor);
            let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let mut w = Walk {
                actor,
                rk: rk.clone(),
                server: Server {
                    record: (rng.below(2) == 0).then(|| TOKENS[0].to_owned()),
                    official: rng.below(4) == 0,
                },
                wanted: None,
                sent: (0, 0, 0),
                failed: Vec::new(),
                log: Vec::new(),
            };
            if rng.below(2) == 0 {
                w.enter();
            }
            w.token(Some(TOKENS[0]));
            // Few tokens come back often; many, on a server that mostly fails,
            // fill what is kept.
            let tokens = 2 + rng.below(TOKENS.len() - 1);
            let failures = [1, 3, 10][rng.below(3)];
            for _ in 0..rng.below(60) {
                match rng.below(13) {
                    12 => w.back(),
                    0 | 1 => w.token(None),
                    2..=4 => {
                        let t = TOKENS[rng.below(tokens)];
                        w.token(Some(t));
                    }
                    5 => w.leave(),
                    6 => w.enter(),
                    7 if rng.below(3) == 0 => w.server.official = !w.server.official,
                    _ => {
                        let end = if rng.below(12) < failures {
                            [End::Lost, End::Failed, End::Refused][rng.below(3)]
                        } else {
                            End::Answered
                        };
                        w.answer(end);
                    }
                }
            }
            w.settle();
            let context = format!("seed {seed}: {:?}", w.log);
            let record = w.server.record.as_deref();
            // A failed removal of the current token is not repeated there.
            let none = w.server.official && record.is_none();
            assert!(none || record == w.wanted, "{record:?} {context}");
            assert!(w.actor.push.gone.is_empty(), "{context}");
        }
    }
}
