//! Video calls (docs/mobile.md, Video calls): what the rows' cards know of
//! their calls, whether a call can be started and with what, starting one
//! and joining one. A call always opens outside the app: a join answers the
//! address, the host opens it.
//!
//! Calls belong to the account, not to a room: a join takes the call's id
//! alone, so that a notification can use it without an open room.
//!
//! *Cards.* A row on screen that names a call asks for it (`shown`), at most
//! 12 requests in 3 s with everything else that asks
//! (`VideoConfStore::try_acquire`); the actor asks at the end of a batch
//! (`after_batch`) while the session is connected, and wakes up for the
//! questions that wait (`CallsState::wake`, no timer task: nothing outlives
//! a suspension or a sign-out). `cards` has the rules.
//!
//! *Calls of the host.* The actor checks, a request runs to its end in a
//! task of its own whatever the caller does, and its end comes back as a
//! `Done`. A start asks for the provider first and the actor checks
//! everything again before it sends it: with no usable provider the server
//! answers a start with a message to the user in the room.
//!
//! The address of a join lives only in the request's end and its caller's
//! answer. A call's id comes from a message anybody can write: a log line
//! has it escaped (`?id`), never as it is.

pub(crate) mod cards;

use std::collections::HashMap;
use std::time::Instant;

use rocketchat::models::{JoinResult, ProviderCapabilities};
use rocketchat::rest::videoconf::provider_error;
use rocketchat::{RestClient, ServerUrl, SessionEvent};
use rustket_core::videoconf::{
    CallCard, CallsProblem, MAX_CALL_ID, VerifyError, call_url, unknown_call, verify_error,
};
use rustket_core::workspace::ConnectionState;

use super::Account;
use super::actor::{Actor, Cmd, Done, Reply};
use super::lifecycle;
use super::rooms::answer;
use crate::FfiError;
use crate::dto::calls::{VideoCallLink, VideoCallOffer, VideoCallOptions, call_of, offer};
use crate::dto::rich::MAX_URL_LEN;
use crate::error::{ErrorInfo, Refusal, is_bare_failure, never_sent};
use cards::{CallCards, CardState};

/// Whether a start may make the server ring the others. A direct call
/// (`true` in a 1:1 room of an Enterprise server) has to be rung by the
/// caller's own client, which this one cannot do yet: nobody would hear it,
/// and the server cancels it after 40 s.
const RING: bool = false;

/// The server's apps are still starting: calls cannot be used yet.
const APPS_STARTING: &str = "apps-engine-not-loaded";

/// Commands of this area.
pub(crate) enum CallCmd {
    Options {
        rid: String,
        reply: Reply<VideoCallOptions>,
    },
    Start {
        rid: String,
        reply: Reply<String>,
    },
    Join {
        call_id: String,
        mic: bool,
        cam: bool,
        reply: Reply<VideoCallLink>,
    },
}

/// Ends of this area's requests. No `Debug`: a join's holds the address.
pub(crate) enum CallDone {
    /// `video-conference.info` of a card.
    Info {
        epoch: u64,
        call_id: String,
        /// The request's number (`CallCards::take`).
        number: u64,
        result: Result<CallCard, VerifyError>,
    },
    Capabilities {
        epoch: u64,
        seq: u64,
        /// `CallsState::cleared` when it was asked.
        cleared: u64,
        result: rocketchat::Result<ProviderCapabilities>,
    },
    Started {
        epoch: u64,
        rid: String,
        /// The new call's id.
        result: rocketchat::Result<String>,
    },
    Joined {
        epoch: u64,
        call_id: String,
        result: rocketchat::Result<JoinResult>,
    },
}

/// The account's calls.
#[derive(Default)]
pub(super) struct CallsState {
    /// What the rows' cards know.
    pub(super) cards: CallCards,
    /// Grows whenever what a card shows changed: the timelines are built
    /// again.
    pub(super) rev: u64,
    /// When the actor runs a batch for the questions that wait
    /// ([`after_batch`]).
    pub(super) wake: Option<Instant>,
    /// The request for the provider's capabilities whose answer the callers
    /// below wait for.
    asking: Option<u64>,
    options: Vec<Reply<VideoCallOptions>>,
    /// The starts running, by room.
    starts: HashMap<String, Start>,
    /// The joins running, by call.
    joins: HashMap<String, Join>,
    /// Numbers the capability requests.
    next: u64,
    /// Grows whenever the cached capabilities are forgotten: an answer asked
    /// for before is not kept.
    cleared: u64,
}

struct Start {
    reply: Reply<String>,
    /// The request went out; until then it waits for the capabilities.
    sent: bool,
}

struct Join {
    reply: Reply<VideoCallLink>,
    /// The server refused it without a reason: the number of the info
    /// request that tells whether the call ended.
    check: Option<u64>,
}

fn refused(refusal: Refusal) -> FfiError {
    FfiError::Refused { refusal }
}

pub(super) fn handle(actor: &mut Actor, cmd: CallCmd) {
    match cmd {
        CallCmd::Options { rid, reply } => options(actor, &rid, reply),
        CallCmd::Start { rid, reply } => start(actor, rid, reply),
        CallCmd::Join {
            call_id,
            mic,
            cam,
            reply,
        } => join(actor, call_id, mic, cam, reply),
    }
}

pub(super) fn done(actor: &mut Actor, done: CallDone) {
    match done {
        CallDone::Info {
            epoch,
            call_id,
            number,
            result,
        } if epoch == actor.epoch => informed(actor, &call_id, number, result),
        CallDone::Capabilities {
            epoch,
            seq,
            cleared,
            result,
        } if epoch == actor.epoch => capabilities_came(actor, seq, cleared, &result),
        CallDone::Started { epoch, rid, result } if epoch == actor.epoch => {
            started(actor, &rid, result);
        }
        CallDone::Joined {
            epoch,
            call_id,
            result,
        } if epoch == actor.epoch => joined(actor, &call_id, result),
        // Of a workspace that was replaced: its callers were answered then.
        CallDone::Info { .. }
        | CallDone::Capabilities { .. }
        | CallDone::Started { .. }
        | CallDone::Joined { .. } => {}
    }
}

/// The client for a call of the host, or why there is none now.
fn ready(actor: &Actor) -> Result<RestClient, FfiError> {
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    // No session while suspended: a call waits for none, it is not sent.
    if lifecycle::is_suspended(actor) {
        return Err(FfiError::NotConnected);
    }
    actor.check_cleartext()?;
    actor.rest.clone().ok_or(FfiError::NotConnected)
}

/// [`ready`] for a call in room `rid`, which must offer it.
fn ready_in(actor: &Actor, rid: &str) -> Result<RestClient, FfiError> {
    let rest = ready(actor)?;
    if offer(&actor.ws, rid) != Some(VideoCallOffer::Available) {
        return Err(refused(Refusal::NotAllowed));
    }
    Ok(rest)
}

// --- the provider ------------------------------------------------------------

fn options_of(c: &ProviderCapabilities) -> VideoCallOptions {
    let c = &c.capabilities;
    VideoCallOptions {
        mic: c.mic.unwrap_or(false),
        cam: c.cam.unwrap_or(false),
        embedded: c.embedded.unwrap_or(false),
    }
}

/// The refusal a provider error code names.
fn problem(code: &str) -> FfiError {
    refused(match CallsProblem::of(code) {
        CallsProblem::NoApp => Refusal::CallsNoProvider,
        CallsProblem::NotConfigured => Refusal::CallsNotEnabled,
    })
}

/// The error of a failed request about calls: the provider's problem by its
/// code, else as for the other actions. A connection that could not be made
/// sent nothing.
fn failure(e: &rocketchat::Error) -> FfiError {
    if never_sent(e) {
        return FfiError::NotConnected;
    }
    if let Some(code) = provider_error(e) {
        return problem(code);
    }
    if e.api_error_code() == Some(APPS_STARTING) {
        return refused(Refusal::CallsNotEnabled);
    }
    FfiError::of_action(e)
}

/// Logs a failure by its kind: the server's text and the call's id stay out.
fn log_failure(actor: &Actor, what: &'static str, e: &FfiError) {
    let kind = ErrorInfo::from(e).kind;
    tracing::debug!(server = %actor.sid, kind = ?kind, "{what} failed");
}

/// The cached options of a usable provider.
fn cached(actor: &Actor) -> Option<VideoCallOptions> {
    let kept = actor.ws.videoconf().capabilities(Instant::now())?;
    kept.as_ref().ok().map(options_of)
}

/// Asks for the capabilities unless a request is out: its answer goes to
/// everybody who waits.
fn ask_capabilities(actor: &mut Actor, rest: RestClient) {
    let c = &mut actor.calls;
    if c.asking.is_some() {
        return;
    }
    c.next += 1;
    let (seq, cleared) = (c.next, c.cleared);
    c.asking = Some(seq);
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    tokio::spawn(async move {
        let result = rest.videoconf_capabilities().await;
        let _ = tx.send(Done::Call(CallDone::Capabilities {
            epoch,
            seq,
            cleared,
            result,
        }));
    });
}

fn capabilities_came(
    actor: &mut Actor,
    seq: u64,
    cleared: u64,
    result: &rocketchat::Result<ProviderCapabilities>,
) {
    // Only a usable provider is kept: a problem can be cured with no event
    // (the default provider chosen, a server whose apps still start).
    if cleared == actor.calls.cleared
        && let Ok(c) = result
    {
        actor
            .ws
            .videoconf_mut()
            .set_capabilities(Instant::now(), Ok(c.clone()));
    }
    if actor.calls.asking != Some(seq) {
        // Nobody waits for it: a suspension came between.
        return;
    }
    actor.calls.asking = None;
    let answered = match result {
        Ok(c) => Ok(options_of(c)),
        // An older server has no video calls of this kind.
        Err(e) if e.is_endpoint_not_found() => Err(FfiError::Unsupported {
            reason: "the server has no video calls".to_owned(),
        }),
        Err(e) => Err(failure(e)),
    };
    if let Err(e) = &answered {
        log_failure(actor, "asking for the call provider", e);
    }
    for reply in std::mem::take(&mut actor.calls.options) {
        answer(actor, reply, answered.clone());
    }
    let waiting: Vec<String> = actor
        .calls
        .starts
        .iter()
        .filter(|(_, s)| !s.sent)
        .map(|(rid, _)| rid.clone())
        .collect();
    for rid in waiting {
        // Much may have changed while the server was asked.
        let go = match &answered {
            Ok(_) => ready_in(actor, &rid),
            Err(e) => Err(e.clone()),
        };
        match go {
            Ok(rest) => send_start(actor, &rid, rest),
            Err(e) => end_start(actor, &rid, Err(e)),
        }
    }
}

/// The provider may have changed: what is cached is forgotten, and an answer
/// still on its way is not kept.
fn forget_capabilities(actor: &mut Actor) {
    actor.calls.cleared += 1;
    actor.ws.videoconf_mut().clear_capabilities();
}

fn options(actor: &mut Actor, rid: &str, reply: Reply<VideoCallOptions>) {
    let rest = match ready_in(actor, rid) {
        Ok(rest) => rest,
        Err(e) => return answer(actor, reply, Err(e)),
    };
    if let Some(known) = cached(actor) {
        return answer(actor, reply, Ok(known));
    }
    actor.calls.options.push(reply);
    ask_capabilities(actor, rest);
}

// --- starting ----------------------------------------------------------------

fn start(actor: &mut Actor, rid: String, reply: Reply<String>) {
    if actor.calls.starts.contains_key(&rid) {
        let e = FfiError::invalid_argument("a call is being started in this room");
        return answer(actor, reply, Err(e));
    }
    let rest = match ready_in(actor, &rid) {
        Ok(rest) => rest,
        Err(e) => return answer(actor, reply, Err(e)),
    };
    let starting = Start { reply, sent: false };
    actor.calls.starts.insert(rid.clone(), starting);
    if cached(actor).is_some() {
        send_start(actor, &rid, rest);
    } else {
        ask_capabilities(actor, rest);
    }
}

/// Sends the start in room `rid`, checked just now.
fn send_start(actor: &mut Actor, rid: &str, rest: RestClient) {
    let Some(s) = actor.calls.starts.get_mut(rid) else {
        return;
    };
    s.sent = true;
    let (tx, epoch, rid) = (actor.done_tx.clone(), actor.epoch, rid.to_owned());
    tokio::spawn(async move {
        let result = rest
            .videoconf_start(&rid, None, RING)
            .await
            .map(|i| i.call_id().to_owned());
        let _ = tx.send(Done::Call(CallDone::Started { epoch, rid, result }));
    });
}

fn started(actor: &mut Actor, rid: &str, result: rocketchat::Result<String>) {
    let result = match result {
        Ok(id) if id.len() <= MAX_CALL_ID => Ok(id),
        // The call was started, but nothing can join it by such an id.
        Ok(_) => Err(FfiError::internal("the server gave the call no usable id")),
        Err(e) => {
            if provider_error(&e).is_some() {
                forget_capabilities(actor);
            }
            Err(failure(&e))
        }
    };
    if let Err(e) = &result {
        log_failure(actor, "starting a call", e);
    }
    end_start(actor, rid, result);
}

fn end_start(actor: &mut Actor, rid: &str, result: Result<String, FfiError>) {
    if let Some(s) = actor.calls.starts.remove(rid) {
        answer(actor, s.reply, result);
    }
}

// --- joining -----------------------------------------------------------------

fn join(actor: &mut Actor, call_id: String, mic: bool, cam: bool, reply: Reply<VideoCallLink>) {
    let checked = ready(actor).and_then(|rest| {
        if actor.calls.joins.contains_key(&call_id) {
            return Err(FfiError::invalid_argument("this call is being joined"));
        }
        if actor.calls.cards.has_ended(&call_id) {
            return Err(refused(Refusal::CallOver));
        }
        Ok(rest)
    });
    let rest = match checked {
        Ok(rest) => rest,
        Err(e) => return answer(actor, reply, Err(e)),
    };
    let joining = Join { reply, check: None };
    actor.calls.joins.insert(call_id.clone(), joining);
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    tokio::spawn(async move {
        let result = rest.videoconf_join(&call_id, mic, cam).await;
        let _ = tx.send(Done::Call(CallDone::Joined {
            epoch,
            call_id,
            result,
        }));
    });
}

fn joined(actor: &mut Actor, call_id: &str, result: rocketchat::Result<JoinResult>) {
    let e = match result {
        Ok(j) => {
            let link = link(&actor.url, call_id, &j.url);
            return end_join(actor, call_id, link);
        }
        Err(e) => e,
    };
    if unknown_call(&e) {
        if actor.calls.cards.refuse(call_id, Instant::now()) {
            actor.calls.rev += 1;
        }
        return end_join(actor, call_id, Err(refused(Refusal::CallOver)));
    }
    if !is_bare_failure(&e) {
        return end_join(actor, call_id, Err(failure(&e)));
    }
    // An ended call and an internal failure of the server look the same: the
    // call itself tells them apart.
    if actor.calls.cards.has_ended(call_id) {
        return end_join(actor, call_id, Err(refused(Refusal::CallOver)));
    }
    if ready(actor).is_err() {
        return end_join(actor, call_id, Err(refused(Refusal::Other)));
    }
    let number = actor.calls.cards.check(call_id);
    if let Some(j) = actor.calls.joins.get_mut(call_id) {
        j.check = Some(number);
    }
}

fn end_join(actor: &mut Actor, call_id: &str, result: Result<VideoCallLink, FfiError>) {
    if let Err(e) = &result {
        log_failure(actor, "joining a call", e);
    }
    if let Some(j) = actor.calls.joins.remove(call_id) {
        answer(actor, j.reply, result);
    }
}

/// The address the server gave for `call_id`, if this app opens it: the
/// core's rule ([`call_url`]), within [`MAX_URL_LEN`] as given and as
/// opened, and without white space and control characters (tested as opened:
/// a space in a provider's fragment comes out escaped).
fn link(server: &ServerUrl, call_id: &str, given: &str) -> Result<VideoCallLink, FfiError> {
    let opened = Some(given)
        .filter(|u| u.len() <= MAX_URL_LEN)
        .and_then(|u| call_url(server, call_id, u))
        .filter(|u| {
            u.len() <= MAX_URL_LEN && !u.chars().any(|c| c.is_whitespace() || c.is_control())
        });
    match opened {
        Some(url) => Ok(VideoCallLink {
            url,
            embedded: given.trim().is_empty(),
        }),
        None => Err(refused(Refusal::CallLinkRefused)),
    }
}

// --- the cards ---------------------------------------------------------------

/// Message `id` of room `rid` was on screen (a report that counts): a call's
/// message asks for its call.
pub(super) fn shown(actor: &mut Actor, rid: &str, tmid: Option<&str>, id: &str) {
    let m = match tmid {
        None => actor.ws.timeline(rid).and_then(|t| t.get(id)),
        Some(tmid) => actor.ws.thread(tmid).and_then(|t| t.get(id)),
    }
    .map(|i| &i.message);
    let parent = || {
        let t = actor.ws.thread(tmid?)?;
        t.parent().filter(|p| p.id == id)
    };
    if let Some(call_id) = m.or_else(parent).and_then(call_of) {
        actor.calls.cards.look(call_id, Instant::now());
    }
}

/// A room was closed and with it the watch that brought its calls' events.
pub(super) fn room_closed(actor: &mut Actor) {
    actor.calls.cards.unwatched();
}

/// An event of the session that says something about calls.
pub(super) fn on_event(actor: &mut Actor, ev: &SessionEvent) {
    match ev {
        SessionEvent::RoomVideoConference { call_id, .. } if call_id.len() <= MAX_CALL_ID => {
            actor.calls.cards.event(call_id, Instant::now());
        }
        // Events were missed. A resume starts a new session, which says only
        // `Ready`.
        SessionEvent::Ready { .. }
        | SessionEvent::ReadyWithoutUser
        | SessionEvent::Resync { .. } => {
            actor.calls.cards.resync(Instant::now());
            forget_capabilities(actor);
        }
        SessionEvent::Unknown { collection, .. }
            if collection == rocketchat::models::STREAM_APPS =>
        {
            forget_capabilities(actor);
        }
        // Ringing is not handled yet: `CallManager::on_signal` goes here.
        SessionEvent::VideoConference(_) => {}
        _ => {}
    }
}

/// Asks what is due and sets the next wake-up. Nothing is asked signed out,
/// suspended, without a client or for a cleartext server the host does not
/// allow; without a live session only a join's check, whose caller waits
/// (the cards wait for the session, and no repetition is spent).
pub(super) fn after_batch(actor: &mut Actor) {
    actor.calls.wake = None;
    if !actor.calls.cards.waiting() {
        return;
    }
    let rest = match ready(actor) {
        Ok(rest) => rest,
        Err(_) => return end_checks(actor),
    };
    let checks_only = *actor.ws.connection() != ConnectionState::Connected;
    let now = Instant::now();
    let taken = actor
        .calls
        .cards
        .take(now, actor.ws.videoconf_mut(), checks_only);
    for (call_id, number) in taken {
        tracing::trace!(server = %actor.sid, call = ?call_id, "asking for a call");
        let (rest, tx, epoch) = (rest.clone(), actor.done_tx.clone(), actor.epoch);
        tokio::spawn(async move {
            // Only the bounded card leaves the task, not the document.
            let result = match rest.videoconf_info(&call_id).await {
                Ok(v) if v.id == call_id => cards::bounded(CallCard::of(&v)),
                Ok(_) => Err(VerifyError::Refused),
                Err(e) => Err(verify_error(&e)),
            };
            let _ = tx.send(Done::Call(CallDone::Info {
                epoch,
                call_id,
                number,
                result,
            }));
        });
    }
    actor.calls.wake = actor
        .calls
        .cards
        .next_wakeup(now, actor.ws.videoconf(), checks_only);
}

fn informed(actor: &mut Actor, call_id: &str, number: u64, result: Result<CallCard, VerifyError>) {
    let refused_now = matches!(result, Err(VerifyError::Refused));
    if actor
        .calls
        .cards
        .finish(call_id, number, result, Instant::now())
    {
        actor.calls.rev += 1;
    }
    let unwatched = matches!(actor.calls.cards.state(call_id),
        CardState::Card(c) if !super::rooms::is_open(actor, &c.rid));
    if unwatched {
        actor.calls.cards.answered_unwatched(call_id);
    }
    let waits = actor
        .calls
        .joins
        .get(call_id)
        .is_some_and(|j| j.check == Some(number));
    if waits {
        let over = refused_now || actor.calls.cards.has_ended(call_id);
        let refusal = if over {
            Refusal::CallOver
        } else {
            Refusal::Other
        };
        end_join(actor, call_id, Err(refused(refusal)));
    }
}

/// The joins that wait for their check end without it.
fn end_checks(actor: &mut Actor) {
    let waiting: Vec<String> = actor
        .calls
        .joins
        .iter()
        .filter(|(_, j)| j.check.is_some())
        .map(|(id, _)| id.clone())
        .collect();
    for id in waiting {
        end_join(actor, &id, Err(refused(Refusal::Other)));
    }
}

/// The app is suspended: whoever waits for the provider gets `NotConnected`
/// and nothing more is sent for them (a start that went out runs to its end,
/// so does a join); a join refused without a reason ends without its check.
/// The cards ask again after the resume.
pub(super) fn suspended(actor: &mut Actor) {
    actor.calls.cards.suspended(Instant::now());
    actor.calls.asking = None;
    end_checks(actor);
    for reply in std::mem::take(&mut actor.calls.options) {
        answer(actor, reply, Err(FfiError::NotConnected));
    }
    let unsent: Vec<String> = actor
        .calls
        .starts
        .iter()
        .filter(|(_, s)| !s.sent)
        .map(|(rid, _)| rid.clone())
        .collect();
    for rid in unsent {
        end_start(actor, &rid, Err(FfiError::NotConnected));
    }
}

/// The workspace is about to be replaced: every caller answers
/// `NotSignedIn` now, the cards go; ends of the old workspace's requests are
/// dropped.
pub(super) fn workspace_replaced(actor: &mut Actor) {
    let old = std::mem::take(&mut actor.calls);
    // The timelines of the next workspace never match the old one's.
    actor.calls.rev = old.rev + 1;
    for reply in old.options {
        answer(actor, reply, Err(FfiError::NotSignedIn));
    }
    for (_, s) in old.starts {
        answer(actor, s.reply, Err(FfiError::NotSignedIn));
    }
    for (_, j) in old.joins {
        answer(actor, j.reply, Err(FfiError::NotSignedIn));
    }
}

#[uniffi::export]
impl Account {
    /// Whether a video call can be started in room `rid` now, and which
    /// switches its provider takes: ask it when the user taps the header's
    /// button (`RoomHeader.video_call`), before the sheet that starts the
    /// call (`video-conference.capabilities`). A read without a side effect;
    /// a usable provider's answer is kept for five minutes, a refusal is
    /// asked again. Several calls at once ask the server once.
    ///
    /// Refused: `Refused { NotAllowed }` where the header does not say
    /// `Available`; `Refused { CallsNoProvider }` and
    /// `Refused { CallsNotEnabled }` when the server has no usable call app;
    /// `Unsupported` on a server too old for these calls; `NotSignedIn`;
    /// `NotConnected` while the app is suspended (also when it is suspended
    /// during the call) or without a connection; `CleartextNotAllowed`; the
    /// others as for the other actions.
    pub async fn video_call_options(&self, rid: String) -> Result<VideoCallOptions, FfiError> {
        self.ask(|reply| Cmd::Call(CallCmd::Options { rid, reply }))
            .await
    }

    /// Starts a video call in room `rid` and answers its id
    /// (`video-conference.start`), as the desktop's "Start call". It posts a
    /// message that everybody in the room sees, and nobody is rung. Call
    /// `join_video_call` with the id next. The provider is asked first (as
    /// `video_call_options`): without a usable one nothing is sent. A room
    /// may have several calls at once.
    ///
    /// A write that runs to its end in the account when the caller stops
    /// waiting (Kotlin). Refused, with nothing sent: everything
    /// `video_call_options` is refused for, `InvalidArgument` while a call is
    /// being started in the same room, and `NotConnected` when the app is
    /// suspended before the start went out. `NotConnected` and every
    /// `Refused` but `Other` mean that no call was started. After
    /// `Refused { Other }`, `Network`, `Timeout`, `Server` or `Internal` it
    /// may have been: never repeat it automatically, the room's rows show
    /// it. A sign-out while it runs answers `NotSignedIn`.
    pub async fn start_video_call(&self, rid: String) -> Result<String, FfiError> {
        self.ask(|reply| Cmd::Call(CallCmd::Start { rid, reply }))
            .await
    }

    /// Joins call `call_id` (a row's `VideoCallCard.call_id`, or what
    /// `start_video_call` answered) and answers the address to open
    /// (`video-conference.join`): a new one for every join, made for this
    /// user; see `VideoCallLink` for what may be done with it. `mic` and
    /// `cam` ask for the microphone and the camera to be on; a provider
    /// that has no such switch (`VideoCallOptions`) ignores them. Joining
    /// somebody else's ringing direct call answers it. Needs no open room.
    ///
    /// `Refused { CallOver }`: the call ended, is not known or not the
    /// user's to see (its card says so when the call answers);
    /// `Refused { CallLinkRefused }`: the provider's address is not one this
    /// app opens; `Refused { CallsNoProvider }`, `Refused { CallsNotEnabled }`:
    /// the server's call app is gone or not usable; `Refused { Other }`: the
    /// provider made no address, or the server did not say why and the call
    /// is not known to have ended. `InvalidArgument` for an empty id, one longer than 64 bytes,
    /// or while the same call is being joined; `NotSignedIn`;
    /// `NotConnected` while the app is suspended or without a connection;
    /// `CleartextNotAllowed`; the others as for the other actions. The
    /// address reaches no snapshot, no error text and no log line.
    pub async fn join_video_call(
        &self,
        call_id: String,
        mic: bool,
        cam: bool,
    ) -> Result<VideoCallLink, FfiError> {
        if call_id.is_empty() || call_id.len() > MAX_CALL_ID {
            return Err(FfiError::invalid_argument(
                "the call id is empty or longer than 64 bytes",
            ));
        }
        self.ask(|reply| {
            Cmd::Call(CallCmd::Join {
                call_id,
                mic,
                cam,
                reply,
            })
        })
        .await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn links_that_open() {
        let https = ServerUrl::parse("https://chat.example.com").unwrap();
        let http = ServerUrl::parse("http://127.0.0.1:3000").unwrap();
        let ok = |s: &ServerUrl, u: &str| link(s, "c1", u).map(|l| (l.url, l.embedded));
        assert_eq!(
            ok(
                &https,
                "https://meet.example/x#userInfo.displayName=\"A B\""
            ),
            Ok((
                "https://meet.example/x#userInfo.displayName=%22A%20B%22".into(),
                false
            ))
        );
        assert_eq!(
            ok(&https, " "),
            Ok(("https://chat.example.com/conference/c1".into(), true))
        );
        assert_eq!(
            ok(&http, "http://meet.example/x"),
            Ok(("http://meet.example/x".into(), false))
        );
        let of_len = |n: usize| {
            let base = "https://meet.example/";
            format!("{base}{}", "x".repeat(n - base.len()))
        };
        assert!(ok(&https, &of_len(MAX_URL_LEN)).is_ok());
        for bad in [
            "http://meet.example/x".to_owned(),
            "javascript:alert(1)".to_owned(),
            "rustket://x".to_owned(),
            "meet.example/x".to_owned(),
            of_len(MAX_URL_LEN + 1),
            // Within the bound as given, over it as opened.
            format!("https://meet.example/#{}", " x".repeat(MAX_URL_LEN / 3)),
        ] {
            assert_eq!(
                ok(&https, &bad),
                Err(refused(Refusal::CallLinkRefused)),
                "{}",
                bad.len()
            );
        }
    }
}
