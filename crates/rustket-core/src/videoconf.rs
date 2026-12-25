//! Video conferences: the `video-conference.info` cache behind the `video_conf`
//! message blocks ([`VideoConfStore`]), the rules of what a call shows and may
//! open (`card.rs`) and the pure direct-call ringing state machine
//! ([`CallManager`]), docs/teams-videoconf.md §7.
//!
//! Everything here is synchronous and `Instant`-driven (no I/O): the app turns
//! [`CallCommand`]s into REST calls, DDP publishes, popups and sounds.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rocketchat::RcDate;
use rocketchat::models::{
    ProviderCapabilities, StartInstructions, VideoConfAction, VideoConfKind, VideoConfSignal,
    VideoConfStatus, VideoConfUser, VideoConference,
};

mod card;

pub use card::{
    CallAgain, CallCard, CallFace, CallState, CallsProblem, FACES, MAX_CALL_ID, call_again,
    call_id, call_id_among, call_state, call_url, capabilities_to_keep, unknown_call, verify_error,
};

/// Caller re-sends `call` this often (`CALL_INTERVAL`).
pub const CALL_INTERVAL: Duration = Duration::from_millis(3_000);
/// The caller gives up after this many `call` signals.
pub const CALL_ATTEMPT_LIMIT: u32 = 10;
/// The callee drops a ring that is not refreshed for this long.
pub const CALL_TIMEOUT: Duration = Duration::from_millis(10_000);
/// An unverified incoming call waits this long for its `video-conference.info`
/// check (the REST client's 60 s API timeout, plus a margin): a slow answer is
/// still accepted, and re-sent `call`s start no second check meanwhile.
pub const VERIFY_TIMEOUT: Duration = Duration::from_secs(65);
/// The callee waits this long for `confirmed` after accepting.
pub const ACCEPT_TIMEOUT: Duration = Duration::from_millis(5_000);
/// A joined outgoing call is forgotten after this long if the server's `end`
/// (sent by its 40 s ringing timer) is missed.
pub const JOINED_TTL: Duration = Duration::from_secs(45);
/// Dismissed calls and refused signals are ignored for this long
/// (`CALL_TIMEOUT × 20`).
pub const DISMISS_TTL: Duration = Duration::from_millis(200_000);
/// At most one new incoming call per sender in this window.
pub const SENDER_COOLDOWN: Duration = Duration::from_secs(5);
/// Incoming signals waiting for verification at once, those without request
/// budget included; more are dropped.
pub const MAX_UNVERIFIED: usize = 3;
/// A ringing group call that a signal says is over is asked about at most
/// this often.
pub const RECHECK_INTERVAL: Duration = Duration::from_secs(5);
/// A `ring` is sent once: a check of it that fails for a passing reason is
/// repeated after this pause.
pub const RING_RETRY: Duration = Duration::from_secs(2);
/// A `ring` is not checked again when it is older than this
/// (`VIDEO_CONF_RINGING_WINDOW_MS`).
pub const RING_WINDOW: Duration = Duration::from_millis(15_000);
/// Bound of the lists of dismissed calls, of refused signals and of those
/// turned away.
pub const MAX_DISMISSED: usize = 256;
/// Cached provider capabilities expire after this long.
pub const CAPABILITIES_TTL: Duration = Duration::from_secs(300);
/// `video-conference.info` requests allowed per [`INFO_WINDOW`] (the server
/// allows 15 / 3 s; block and verification fetches share the budget).
pub const INFO_RATE: usize = 12;
/// Of [`INFO_RATE`], how many may be gone when a block still asks: the rest
/// is kept for the checks of calls that ring.
pub const INFO_CARD_RATE: usize = 9;
pub const INFO_WINDOW: Duration = Duration::from_millis(3_000);
/// Back-off before a failed `video-conference.info` is retried.
pub const INFO_RETRY: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(20),
    Duration::from_secs(60),
];

// ---- info cache -----------------------------------------------------------------

/// What is known about a call shown in a `video_conf` block.
#[derive(Debug, Clone, PartialEq)]
pub enum InfoState {
    Loading,
    Loaded(Box<VideoConference>),
    /// `video-conference.info` failed (not accessible, unknown).
    Failed,
}

#[derive(Debug, Clone)]
struct InfoEntry {
    state: InfoState,
    version: u64,
    stale: bool,
    in_flight: bool,
    failures: usize,
    retry_at: Option<Instant>,
}

impl InfoEntry {
    fn new() -> Self {
        Self {
            state: InfoState::Loading,
            version: 0,
            stale: false,
            in_flight: false,
            failures: 0,
            retry_at: None,
        }
    }

    /// Refetch without the view asking again (invalidated or retry due).
    fn due(&self, now: Instant) -> bool {
        !self.in_flight && (self.stale || self.retry_at.is_some_and(|at| now >= at))
    }
}

/// Call ids the renderer asked for (interior mutability: `view` only has
/// `&Workspace`), drained by the app after each frame.
#[derive(Debug, Default)]
struct Wanted(Mutex<BTreeSet<String>>);

impl Wanted {
    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeSet<String>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Clone for Wanted {
    fn clone(&self) -> Self {
        Self(Mutex::new(self.lock().clone()))
    }
}

/// Per-server video-conference data kept in the workspace.
#[derive(Debug, Clone, Default)]
pub struct VideoConfStore {
    entries: HashMap<String, InfoEntry>,
    wanted: Wanted,
    /// Start times of recent `video-conference.info` requests.
    sent: VecDeque<Instant>,
    capabilities: Option<(Instant, Result<ProviderCapabilities, String>)>,
    license_modules: Option<Vec<String>>,
}

impl VideoConfStore {
    /// Cached state of `call_id`.
    pub fn state(&self, call_id: &str) -> Option<&InfoState> {
        self.entries.get(call_id).map(|e| &e.state)
    }

    /// The loaded conference, if any.
    pub fn info(&self, call_id: &str) -> Option<&VideoConference> {
        match self.state(call_id) {
            Some(InfoState::Loaded(v)) => Some(v),
            _ => None,
        }
    }

    /// Changes whenever the entry of `call_id` changes (for `lazy` keys).
    pub fn version(&self, call_id: &str) -> u64 {
        self.entries.get(call_id).map_or(0, |e| e.version + 1)
    }

    /// Asks for `call_id` (from `view`): fetched after the frame unless known
    /// ([`Self::take_wanted`] finds a known one that is due by itself). Whether
    /// that is new: only then the frame needs another pass after it.
    pub fn want(&self, call_id: &str) -> bool {
        if call_id.is_empty() || self.entries.contains_key(call_id) {
            return false;
        }
        self.wanted.lock().insert(call_id.to_owned())
    }

    fn prune_sent(&mut self, now: Instant) {
        while self
            .sent
            .front()
            .is_some_and(|at| now.duration_since(*at) >= INFO_WINDOW)
        {
            self.sent.pop_front();
        }
    }

    /// Takes one request from the shared `video-conference.info` budget.
    pub fn try_acquire(&mut self, now: Instant) -> bool {
        self.acquire(INFO_RATE, now)
    }

    /// Takes a request unless `rate` of them were sent within the window.
    fn acquire(&mut self, rate: usize, now: Instant) -> bool {
        self.prune_sent(now);
        if self.sent.len() >= rate {
            return false;
        }
        self.sent.push_back(now);
        true
    }

    /// When the next [`Self::try_acquire`] can succeed; `None` when one can now.
    pub fn refills_at(&self, now: Instant) -> Option<Instant> {
        self.room_at(INFO_RATE, now)
    }

    /// When [`Self::acquire`] with `rate` can succeed; `None` when it can now.
    fn room_at(&self, rate: usize, now: Instant) -> Option<Instant> {
        let blocking = self.sent.len().checked_sub(rate)?;
        self.sent
            .get(blocking)
            .map(|at| *at + INFO_WINDOW)
            .filter(|at| *at > now)
    }

    /// Call ids to fetch now: wanted by the view, invalidated, or due for a
    /// retry, within the blocks' part of the request budget
    /// ([`INFO_CARD_RATE`]; the rest wait). They are marked in flight; report
    /// each with [`Self::finish`].
    pub fn take_wanted(&mut self, now: Instant) -> Vec<String> {
        let mut set = std::mem::take(&mut *self.wanted.lock());
        set.extend(
            self.entries
                .iter()
                .filter(|(_, e)| e.due(now))
                .map(|(id, _)| id.clone()),
        );
        let mut out = Vec::new();
        let mut rest = BTreeSet::new();
        while let Some(id) = set.pop_first() {
            let pending = match self.entries.get(&id) {
                None => true,
                Some(e) => e.due(now),
            };
            if !pending {
                continue;
            }
            if !self.acquire(INFO_CARD_RATE, now) {
                // Entries are found again by `due`; only new ids need keeping.
                if !self.entries.contains_key(&id) {
                    rest.insert(id);
                }
                continue;
            }
            let e = self
                .entries
                .entry(id.clone())
                .or_insert_with(InfoEntry::new);
            e.in_flight = true;
            e.stale = false;
            e.retry_at = None;
            out.push(id);
        }
        if !rest.is_empty() {
            self.wanted.lock().extend(rest);
        }
        out
    }

    /// When [`Self::take_wanted`] has something to do again (budget refill
    /// or a retry), if anything is waiting.
    pub fn next_wakeup(&self, now: Instant) -> Option<Instant> {
        let waiting = !self.wanted.lock().is_empty() || self.entries.values().any(|e| e.due(now));
        let refill = waiting.then(|| self.room_at(INFO_CARD_RATE, now).unwrap_or(now));
        let retry = self
            .entries
            .values()
            .filter(|e| !e.in_flight)
            .filter_map(|e| e.retry_at)
            .filter(|at| *at > now)
            .min();
        match (refill, retry) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Result of `video-conference.info` for `call_id`. A failure keeps
    /// earlier data. A passing one is retried with back-off; a refusal is the
    /// server's answer, asked again only after an event of the call or a
    /// resync. A document for another call id is refused.
    pub fn finish(
        &mut self,
        call_id: &str,
        result: Result<VideoConference, VerifyError>,
        now: Instant,
    ) {
        let e = self
            .entries
            .entry(call_id.to_owned())
            .or_insert_with(InfoEntry::new);
        e.in_flight = false;
        e.version += 1;
        match result {
            Ok(v) if v.id == call_id => {
                e.state = InfoState::Loaded(Box::new(v));
                e.failures = 0;
                e.retry_at = None;
            }
            Ok(_) | Err(VerifyError::Refused) => {
                if !matches!(e.state, InfoState::Loaded(_)) {
                    e.state = InfoState::Failed;
                }
                e.retry_at = None;
            }
            Err(VerifyError::Transient) => {
                if !matches!(e.state, InfoState::Loaded(_)) {
                    e.state = InfoState::Failed;
                }
                e.retry_at = INFO_RETRY.get(e.failures).map(|d| now + *d);
                e.failures += 1;
            }
        }
    }

    /// `{rid}/videoconf` for `call_id`: refetch unless the call ended (final).
    /// The refetch does not wait for the view to ask again.
    pub fn invalidate(&mut self, call_id: &str) {
        if let Some(e) = self.entries.get_mut(call_id) {
            let ended = matches!(&e.state, InfoState::Loaded(v) if v.is_ended());
            if !ended {
                e.stale = true;
                e.failures = 0;
            }
        }
    }

    /// After a resync: refetch every running call.
    pub fn invalidate_all(&mut self) {
        let ids: Vec<String> = self.entries.keys().cloned().collect();
        for id in ids {
            self.invalidate(&id);
        }
    }

    /// Cached `video-conference.capabilities` result (within [`CAPABILITIES_TTL`]).
    pub fn capabilities(&self, now: Instant) -> Option<&Result<ProviderCapabilities, String>> {
        self.capabilities
            .as_ref()
            .filter(|(at, _)| now.duration_since(*at) < CAPABILITIES_TTL)
            .map(|(_, r)| r)
    }

    /// Stores a capabilities result (`Err` = the provider error code).
    pub fn set_capabilities(&mut self, now: Instant, r: Result<ProviderCapabilities, String>) {
        self.capabilities = Some((now, r));
    }

    /// Apps changed (`stream-apps`): forget the cached capabilities.
    pub fn clear_capabilities(&mut self) {
        self.capabilities = None;
    }

    /// `licenses.info` → `license.activeModules`.
    pub fn set_license_modules(&mut self, modules: Vec<String>) {
        self.license_modules = Some(modules);
    }

    /// The `videoconference-enterprise` module is active (ringing, call history).
    pub fn enterprise(&self) -> bool {
        self.license_modules
            .as_ref()
            .is_some_and(|m| m.iter().any(|x| x == "videoconference-enterprise"))
    }
}

// ---- ringing ---------------------------------------------------------------------

/// How an incoming call rings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IncomingKind {
    /// Direct-call handshake (`call` → `accepted` → `confirmed`).
    Direct,
    /// One-shot ring of a group call (conference-window mode only).
    Ring,
}

/// What an incoming signal claims.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Claim {
    call_id: String,
    uid: String,
    rid: String,
    kind: IncomingKind,
}

/// The `video-conference.info` question of an incoming call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Question {
    /// None is open.
    Idle,
    /// To be put by the next tick: no request budget yet, or it came again
    /// while an answer that did not confirm it was on its way.
    Waiting,
    /// To be put by the first tick from then on.
    Later(Instant),
    /// Handed to the app as [`CallCommand::FetchInfo`] with this number.
    Asked(u64),
}

/// A call ringing for the current user.
#[derive(Debug, Clone, PartialEq)]
pub struct Incoming {
    pub call_id: String,
    /// The caller: `info.createdBy` once verified, until then whoever the
    /// signal names (a group call can be rung by another member of it).
    pub uid: String,
    pub rid: String,
    pub kind: IncomingKind,
    /// Confirmed with `video-conference.info`; only verified calls are shown.
    pub verified: bool,
    /// Caller's display name from the confirmed info.
    pub caller: Option<String>,
    pub capabilities: Option<rocketchat::models::VideoConfCapabilities>,
    deadline: Instant,
    /// Accepted, waiting for `confirmed` until then.
    pub accept_deadline: Option<Instant>,
    /// When the call was made, from the confirmed info.
    created: Option<RcDate>,
    question: Question,
    /// A signal said that this group call is over; the server is to be asked.
    maybe_over: bool,
    /// When it was last asked for that reason.
    rechecked: Option<Instant>,
    /// When its signal last came before it was verified.
    signalled: Instant,
    /// The signal came again since the question was put.
    again: bool,
    /// The check failed for a passing reason before and was put off.
    put_off: bool,
}

impl Incoming {
    /// `claim` says the same of this call. Who rings a group call does not
    /// matter: its check does not depend on it.
    fn is(&self, claim: &Claim) -> bool {
        self.call_id == claim.call_id
            && self.rid == claim.rid
            && self.kind == claim.kind
            && (self.kind == IncomingKind::Ring || self.uid == claim.uid)
    }

    fn claim(&self) -> Claim {
        Claim {
            call_id: self.call_id.clone(),
            uid: self.uid.clone(),
            rid: self.rid.clone(),
            kind: self.kind,
        }
    }

    /// `v` confirms the signal of this call to user `me`.
    fn confirmed_by(&self, v: &VideoConference, me: &str) -> bool {
        v.id == self.call_id
            && v.rid == self.rid
            && v.ended_at.is_none()
            && match self.kind {
                IncomingKind::Direct => {
                    v.kind == VideoConfKind::Direct
                        && v.status == VideoConfStatus::Calling
                        && v.creator_id() == Some(self.uid.as_str())
                }
                // A cut list still holds `me`: `videoconf_info` moves it last.
                // Nobody in the call is rung (`canRingConferenceMember`). The
                // server rings before it writes `ringingAt`, so an earlier
                // decline counts only when the check comes later.
                IncomingKind::Ring => {
                    !is_over(v)
                        && v.users
                            .iter()
                            .any(|u| u.id == me && !u.in_call() && !(self.put_off && answered(u)))
                }
            }
    }

    /// Whether the refusal of this signal holds for good. A group call that
    /// does not list the user, or is not shown to them, can do so later:
    /// the server adds a member and rings them then.
    fn refused_for_good(&self, info: Result<&VideoConference, VerifyError>) -> bool {
        self.kind == IncomingKind::Direct || info.is_ok_and(|v| v.rid != self.rid || is_over(v))
    }
}

/// The call ended, expired or was declined (`validateAction` on the server).
fn is_over(v: &VideoConference) -> bool {
    v.is_ended()
        || matches!(
            v.status,
            VideoConfStatus::Expired | VideoConfStatus::Ended | VideoConfStatus::Declined
        )
}

/// The last ring of a member was answered: they are in the call, or joined
/// and left, or declined since. A join clears `ringingAt`, a ring sets it.
fn answered(u: &VideoConfUser) -> bool {
    let since = |at: Option<RcDate>| {
        u.ringing_at
            .is_none_or(|rang| at.is_some_and(|a| a >= rang))
    };
    u.in_call()
        || (u.has_joined() && since(u.left_at))
        || (u.declined == Some(true) && since(u.declined_at))
}

/// Keeps `key` for [`DISMISS_TTL`], at most [`MAX_DISMISSED`] of them.
fn remember<K: Clone + Eq + std::hash::Hash>(list: &mut HashMap<K, Instant>, key: K, now: Instant) {
    list.retain(|_, at| now.duration_since(*at) < DISMISS_TTL);
    if list.len() >= MAX_DISMISSED
        && let Some(oldest) = list
            .iter()
            .min_by_key(|(_, at)| **at)
            .map(|(key, _)| key.clone())
    {
        list.remove(&oldest);
    }
    list.insert(key, now);
}

fn is_remembered<K: Eq + std::hash::Hash>(
    list: &HashMap<K, Instant>,
    key: &K,
    now: Instant,
) -> bool {
    list.get(key)
        .is_some_and(|at| now.duration_since(*at) < DISMISS_TTL)
}

/// The current user's ringing direct call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outgoing {
    pub call_id: String,
    pub rid: String,
    pub callee: String,
    pub attempts: u32,
    /// Next `call` re-send while ringing; once joined, when the call is forgotten.
    next_ring: Instant,
    pub joined: bool,
}

/// Why `video-conference.info` could not confirm an incoming signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyError {
    /// The server definitely refused (no such call, invalid params): the
    /// signal is treated as forged.
    Refused,
    /// Network error, timeout, rate limit or a failure inside the server: it
    /// says nothing about the call and is asked again.
    Transient,
}

/// Why a call ended without being joined (shown to the user).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallNotice {
    /// The callee declined.
    Rejected,
    /// Nobody answered within the attempt limit.
    NoAnswer,
    /// Accepted, but the caller never confirmed.
    AcceptTimeout,
    /// Another call is already ringing.
    Busy,
}

/// What the app should do after an input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallCommand {
    /// `video-conference.info` about an incoming call: to verify its signal,
    /// or whether a group call still rings. The answer goes to
    /// [`CallManager::on_verified`] with the number; without request budget:
    /// [`CallManager::wait_for_budget`].
    FetchInfo {
        call_id: String,
        number: u64,
    },
    /// Publish `{action, params:{callId, uid: me, rid}}` to `to`.
    Publish {
        to: String,
        action: VideoConfAction,
        call_id: String,
        rid: String,
    },
    RestCancel(String),
    RestDecline(String),
    /// `video-conference.join` and open the URL in the browser.
    Join(String),
    ShowIncoming(String),
    HideIncoming(String),
    ShowOutgoing(String),
    HideOutgoing(String),
    PlayRinger,
    StopRinger,
    PlayDialer,
    StopDialer,
    /// Desktop notification for a verified incoming call.
    Notify(String),
    Notice(CallNotice),
}

/// Direct-call ringing (`VideoConfManager` of the web client), fed with
/// realtime signals, REST results, user actions and ticks.
#[derive(Debug, Clone, Default)]
pub struct CallManager {
    me: String,
    incoming: Vec<Incoming>,
    outgoing: Option<Outgoing>,
    /// Calls that are done with here.
    dismissed: HashMap<String, Instant>,
    /// Signals the server did not confirm. Only the same signal is ignored:
    /// a wrong one says nothing about the call.
    refused: HashMap<Claim, Instant>,
    /// Signals that found [`MAX_UNVERIFIED`] others waiting. A caller repeats
    /// `call`: the second time it goes before those that came once.
    turned_away: HashMap<Claim, Instant>,
    /// Number of the last question.
    asked: u64,
    last_from: HashMap<String, Instant>,
    /// `VideoConf_Conference_Window_Enabled`: honour group `ring` signals.
    pub honour_ring: bool,
}

impl CallManager {
    pub fn new(me: &str) -> Self {
        Self {
            me: me.to_owned(),
            ..Default::default()
        }
    }

    pub fn set_me(&mut self, me: &str) {
        if self.me != me {
            *self = Self {
                honour_ring: self.honour_ring,
                // An answer on its way stays the answer to its own question.
                asked: self.asked,
                ..Self::new(me)
            };
        }
    }

    /// Verified incoming calls, oldest first.
    pub fn incoming(&self) -> impl Iterator<Item = &Incoming> {
        self.incoming.iter().filter(|c| c.verified)
    }

    pub fn incoming_call(&self, call_id: &str) -> Option<&Incoming> {
        self.incoming.iter().find(|c| c.call_id == call_id)
    }

    pub fn outgoing(&self) -> Option<&Outgoing> {
        self.outgoing.as_ref()
    }

    /// An outgoing call is ringing (another start is refused).
    pub fn is_busy(&self) -> bool {
        self.outgoing.as_ref().is_some_and(|o| !o.joined)
    }

    /// Anything to tick for.
    pub fn is_active(&self) -> bool {
        !self.incoming.is_empty() || self.outgoing.is_some()
    }

    fn drop_incoming(&mut self, call_id: &str, out: &mut Vec<CallCommand>) {
        let before = self.incoming.iter().any(|c| c.verified);
        let shown = self
            .incoming
            .iter()
            .any(|c| c.verified && c.call_id == call_id);
        self.incoming.retain(|c| c.call_id != call_id);
        if shown {
            out.push(CallCommand::HideIncoming(call_id.to_owned()));
        }
        let ringing = self
            .incoming
            .iter()
            .any(|c| c.verified && c.accept_deadline.is_none());
        if before && !ringing {
            out.push(CallCommand::StopRinger);
        }
    }

    fn dismiss(&mut self, call_id: &str, now: Instant, out: &mut Vec<CallCommand>) {
        remember(&mut self.dismissed, call_id.to_owned(), now);
        self.drop_incoming(call_id, out);
    }

    fn end_outgoing(&mut self, out: &mut Vec<CallCommand>) -> Option<Outgoing> {
        let o = self.outgoing.take()?;
        if !o.joined {
            out.push(CallCommand::HideOutgoing(o.call_id.clone()));
            out.push(CallCommand::StopDialer);
        }
        Some(o)
    }

    /// A `{uid}/video-conference` signal. `room_known`: `rid` is a room of the
    /// workspace (unknown rooms are dropped).
    pub fn on_signal(
        &mut self,
        s: VideoConfSignal,
        room_known: bool,
        now: Instant,
    ) -> Vec<CallCommand> {
        let mut out = Vec::new();
        if self.me.is_empty() {
            return out;
        }
        match s.action {
            VideoConfAction::Call | VideoConfAction::Ring => {
                let kind = if s.action == VideoConfAction::Call {
                    IncomingKind::Direct
                } else {
                    IncomingKind::Ring
                };
                let claim = Claim {
                    call_id: s.call_id,
                    uid: s.uid,
                    rid: s.rid,
                    kind,
                };
                if (kind == IncomingKind::Ring && !self.honour_ring)
                    || claim.uid == self.me
                    || !room_known
                    || is_remembered(&self.dismissed, &claim.call_id, now)
                    || is_remembered(&self.refused, &claim, now)
                {
                    return out;
                }
                // Signals that differ about an unverified call are checked
                // side by side: a wrong one does not stand for the right one.
                if let Some(c) = self
                    .incoming
                    .iter_mut()
                    .find(|c| c.is(&claim) || (c.verified && c.call_id == claim.call_id))
                {
                    if !c.verified {
                        c.signalled = now;
                        c.again = true;
                    } else if kind == IncomingKind::Direct && c.is(&claim) {
                        // The caller repeats `call`; the server never
                        // refreshes a `ring`.
                        c.deadline = now + CALL_TIMEOUT;
                    }
                    return out;
                }
                // Nothing about other calls changes before verification
                // (§7.5): the cooldown is renewed only by verified calls and
                // unverified entries are capped globally. A `ring` comes only
                // once, so the cooldown is not for it.
                if (kind == IncomingKind::Direct
                    && self
                        .last_from
                        .get(&claim.uid)
                        .is_some_and(|at| now.duration_since(*at) < SENDER_COOLDOWN))
                    || !self.make_place(&claim, now)
                {
                    return out;
                }
                self.asked += 1;
                out.push(CallCommand::FetchInfo {
                    call_id: claim.call_id.clone(),
                    number: self.asked,
                });
                self.incoming.push(Incoming {
                    call_id: claim.call_id,
                    uid: claim.uid,
                    rid: claim.rid,
                    kind,
                    verified: false,
                    caller: None,
                    capabilities: None,
                    // Until the check answers; then the ring timeout.
                    deadline: now + VERIFY_TIMEOUT,
                    accept_deadline: None,
                    created: None,
                    question: Question::Asked(self.asked),
                    maybe_over: false,
                    rechecked: None,
                    signalled: now,
                    again: false,
                    put_off: false,
                });
            }
            VideoConfAction::Canceled | VideoConfAction::End => {
                if self.incoming_call(&s.call_id).is_some() {
                    self.over(&s, now, &mut out);
                } else if s.action == VideoConfAction::End
                    && self
                        .outgoing
                        .as_ref()
                        .is_some_and(|o| o.call_id == s.call_id)
                {
                    // "Stop ringing", not "the call is over" (the 40 s timer
                    // also ends accepted calls): a joined call stays as it is.
                    if self.outgoing.as_ref().is_some_and(|o| !o.joined) {
                        self.end_outgoing(&mut out);
                    } else {
                        self.outgoing = None;
                    }
                }
            }
            VideoConfAction::Join => {
                if self.incoming_call(&s.call_id).is_some() && s.uid == self.me {
                    // Joined from another device.
                    self.over(&s, now, &mut out);
                } else if let Some(o) = self.outgoing.as_ref().filter(|o| o.call_id == s.call_id) {
                    if s.uid == self.me {
                        // Joined elsewhere: stop ringing here.
                        self.end_outgoing(&mut out);
                    } else if !o.joined {
                        self.accepted(now, &mut out);
                    }
                }
            }
            VideoConfAction::Accepted => {
                if self
                    .outgoing
                    .as_ref()
                    .is_some_and(|o| o.call_id == s.call_id && o.callee == s.uid && !o.joined)
                {
                    self.accepted(now, &mut out);
                }
            }
            VideoConfAction::Rejected => {
                if self
                    .outgoing
                    .as_ref()
                    .is_some_and(|o| o.call_id == s.call_id && o.callee == s.uid)
                    && let Some(o) = self.end_outgoing(&mut out)
                {
                    if !o.joined {
                        out.push(CallCommand::RestCancel(o.call_id));
                    }
                    out.push(CallCommand::Notice(CallNotice::Rejected));
                }
            }
            VideoConfAction::Confirmed => {
                if let Some(c) = self.incoming_call(&s.call_id)
                    && c.accept_deadline.is_some()
                    && c.uid == s.uid
                {
                    let id = c.call_id.clone();
                    self.dismiss(&id, now, &mut out);
                    out.push(CallCommand::Join(id));
                }
            }
            VideoConfAction::Started | VideoConfAction::Other(_) => {}
        }
        out
    }

    /// Whether there is a place for unverified signal `claim`. One that was
    /// turned away before takes the place of a signal that waits for its
    /// question and was not, a `call` rather than a `ring`.
    fn make_place(&mut self, claim: &Claim, now: Instant) -> bool {
        if self.incoming.iter().filter(|c| !c.verified).count() < MAX_UNVERIFIED {
            return true;
        }
        let again = is_remembered(&self.turned_away, claim, now);
        remember(&mut self.turned_away, claim.clone(), now);
        if !again {
            return false;
        }
        let place = self
            .incoming
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                !c.verified
                    && matches!(c.question, Question::Waiting | Question::Later(_))
                    && !is_remembered(&self.turned_away, &c.claim(), now)
            })
            .min_by_key(|(_, c)| c.kind == IncomingKind::Ring)
            .map(|(i, _)| i);
        let Some(place) = place else {
            return false;
        };
        let gone = self.incoming.remove(place).claim();
        remember(&mut self.turned_away, gone, now);
        true
    }

    /// `canceled`, `end` or the user's own `join` for an incoming call. It
    /// ends a direct call, whose id only its two sides know (`canceled` only
    /// from the caller). The id of a group call is known to the whole room:
    /// the server is asked whether it still rings.
    fn over(&mut self, s: &VideoConfSignal, now: Instant, out: &mut Vec<CallCommand>) {
        let mut refused = Vec::new();
        let mut dismissed = false;
        for c in self.incoming.iter_mut().filter(|c| c.call_id == s.call_id) {
            match c.kind {
                // A question that is still to be put covers this signal.
                IncomingKind::Ring
                    if c.rid == s.rid
                        && matches!(c.question, Question::Idle | Question::Asked(_)) =>
                {
                    c.maybe_over = true;
                }
                IncomingKind::Ring => {}
                IncomingKind::Direct if s.action == VideoConfAction::Canceled && c.uid != s.uid => {
                }
                IncomingKind::Direct if c.verified => dismissed = true,
                IncomingKind::Direct => refused.push(c.claim()),
            }
        }
        if dismissed {
            self.dismiss(&s.call_id, now, out);
        }
        for claim in refused {
            self.incoming.retain(|c| c.verified || c.claim() != claim);
            remember(&mut self.refused, claim, now);
        }
        self.recheck(now, out);
    }

    /// Asks about the ringing group calls that may be over, each at most
    /// once in [`RECHECK_INTERVAL`].
    fn recheck(&mut self, now: Instant, out: &mut Vec<CallCommand>) {
        for c in &mut self.incoming {
            if c.verified
                && c.maybe_over
                && c.question == Question::Idle
                && c.rechecked
                    .is_none_or(|at| now.duration_since(at) >= RECHECK_INTERVAL)
            {
                c.maybe_over = false;
                c.rechecked = Some(now);
                self.asked += 1;
                c.question = Question::Asked(self.asked);
                out.push(CallCommand::FetchInfo {
                    call_id: c.call_id.clone(),
                    number: self.asked,
                });
            }
        }
    }

    /// Puts the questions that waited; signals about one call share theirs.
    fn put_waiting(&mut self, now: Instant, out: &mut Vec<CallCommand>) {
        let mut put: Vec<(String, u64)> = Vec::new();
        for c in &mut self.incoming {
            let due = match c.question {
                Question::Waiting => true,
                Question::Later(at) => now >= at,
                Question::Idle | Question::Asked(_) => false,
            };
            if !due {
                continue;
            }
            let number = match put.iter().find(|(id, _)| *id == c.call_id) {
                Some((_, number)) => *number,
                None => {
                    self.asked += 1;
                    put.push((c.call_id.clone(), self.asked));
                    self.asked
                }
            };
            c.question = Question::Asked(number);
            c.again = false;
        }
        out.extend(
            put.into_iter()
                .map(|(call_id, number)| CallCommand::FetchInfo { call_id, number }),
        );
    }

    /// The callee accepted our outgoing call: join and confirm.
    fn accepted(&mut self, now: Instant, out: &mut Vec<CallCommand>) {
        let Some(o) = self.outgoing.as_mut() else {
            return;
        };
        o.joined = true;
        o.next_ring = now + JOINED_TTL;
        let (call_id, rid, callee) = (o.call_id.clone(), o.rid.clone(), o.callee.clone());
        out.push(CallCommand::HideOutgoing(call_id.clone()));
        out.push(CallCommand::StopDialer);
        out.push(CallCommand::Join(call_id.clone()));
        out.push(CallCommand::Publish {
            to: callee,
            action: VideoConfAction::Confirmed,
            call_id,
            rid,
        });
    }

    /// The answer to [`CallCommand::FetchInfo`] with this `number`. A signal
    /// is trusted only if the document matches it (§7.5). An answer settles
    /// only the signals its question was put for: one read before a later
    /// signal says nothing about that.
    pub fn on_verified(
        &mut self,
        call_id: &str,
        number: u64,
        info: Result<&VideoConference, VerifyError>,
        now: Instant,
    ) -> Vec<CallCommand> {
        let mut out = Vec::new();
        // A document of another call is no answer.
        let info = match info {
            Ok(v) if v.id != call_id => Err(VerifyError::Transient),
            info => info,
        };
        let settled = |c: &Incoming| c.call_id == call_id && c.question == Question::Asked(number);
        let Some(place) = self.incoming.iter().position(settled) else {
            return out;
        };
        if self.incoming[place].verified {
            self.on_rechecked(place, info, now, &mut out);
            return out;
        }
        let mut confirmed = None;
        let mut rest = Vec::new();
        for mut c in std::mem::take(&mut self.incoming) {
            if !settled(&c) {
                rest.push(c);
                continue;
            }
            match info {
                Ok(v) if c.confirmed_by(v, &self.me) => {
                    confirmed.get_or_insert((c, v));
                }
                // The caller repeats a `call`, nobody a `ring`.
                Err(VerifyError::Transient) => {
                    let next = now + RING_RETRY;
                    if c.kind == IncomingKind::Ring
                        && next.duration_since(c.signalled) < RING_WINDOW
                    {
                        c.question = Question::Later(next);
                        c.put_off = true;
                        rest.push(c);
                    }
                }
                _ if c.refused_for_good(info) => remember(&mut self.refused, c.claim(), now),
                _ if c.again => {
                    c.question = Question::Waiting;
                    rest.push(c);
                }
                _ => {}
            }
        }
        self.incoming = rest;
        let Some((mut c, v)) = confirmed else {
            return out;
        };
        // What else was said about this call is settled with it.
        for other in self.incoming.iter().filter(|o| o.call_id == call_id) {
            if other.refused_for_good(info) {
                remember(&mut self.refused, other.claim(), now);
            }
        }
        self.incoming.retain(|o| o.call_id != call_id);
        c.uid = v.creator_id().unwrap_or_default().to_owned();
        c.caller = v
            .created_by
            .as_ref()
            .and_then(|u| u.name.clone().or(u.username.clone()));
        c.capabilities = v.capabilities;
        c.created = v.created_at;
        c.verified = true;
        c.question = Question::Idle;
        c.deadline = now + CALL_TIMEOUT;
        let (uid, created) = (c.uid.clone(), c.created);
        self.incoming.insert(place.min(self.incoming.len()), c);
        self.last_from
            .retain(|_, at| now.duration_since(*at) < SENDER_COOLDOWN);
        if !uid.is_empty() {
            self.last_from.insert(uid.clone(), now);
        }
        // A new verified call from the same user replaces an older ringing
        // one. A group call can ring long after it was made: it does not
        // replace a call made since.
        let older: Vec<String> = self
            .incoming
            .iter()
            .filter(|o| {
                o.uid == uid
                    && !uid.is_empty()
                    && o.verified
                    && o.call_id != call_id
                    && o.accept_deadline.is_none()
                    && o.created <= created
            })
            .map(|o| o.call_id.clone())
            .collect();
        for id in older {
            self.drop_incoming(&id, &mut out);
        }
        out.push(CallCommand::ShowIncoming(call_id.to_owned()));
        out.push(CallCommand::PlayRinger);
        out.push(CallCommand::Notify(call_id.to_owned()));
        // It may have ended while the check was on its way.
        self.recheck(now, &mut out);
        out
    }

    /// The server's answer whether the ringing group call at `place` is over.
    /// The `end` that the server's 40 s timer sends for a direct call it rang
    /// stops nothing: the caller is in the call, which has started.
    fn on_rechecked(
        &mut self,
        place: usize,
        info: Result<&VideoConference, VerifyError>,
        now: Instant,
        out: &mut Vec<CallCommand>,
    ) {
        let c = &mut self.incoming[place];
        c.question = Question::Idle;
        match info {
            Err(VerifyError::Transient) => c.maybe_over = true,
            Ok(v) if !is_over(v) && v.users.iter().any(|u| u.id == self.me && !answered(u)) => {}
            _ => {
                let call_id = c.call_id.clone();
                self.dismiss(&call_id, now, out);
            }
        }
    }

    /// `video-conference.start` succeeded for `rid`.
    pub fn on_started(
        &mut self,
        rid: &str,
        s: &StartInstructions,
        now: Instant,
    ) -> Vec<CallCommand> {
        let mut out = Vec::new();
        match s {
            StartInstructions::Direct {
                call_id, callee_id, ..
            } => {
                if self.is_busy() {
                    out.push(CallCommand::Notice(CallNotice::Busy));
                    return out;
                }
                self.outgoing = Some(Outgoing {
                    call_id: call_id.clone(),
                    rid: rid.to_owned(),
                    callee: callee_id.clone(),
                    attempts: 1,
                    next_ring: now + CALL_INTERVAL,
                    joined: false,
                });
                out.push(CallCommand::Publish {
                    to: callee_id.clone(),
                    action: VideoConfAction::Call,
                    call_id: call_id.clone(),
                    rid: rid.to_owned(),
                });
                out.push(CallCommand::ShowOutgoing(call_id.clone()));
                out.push(CallCommand::PlayDialer);
            }
            StartInstructions::Conference { call_id, .. }
            | StartInstructions::Livechat { call_id, .. } => {
                out.push(CallCommand::Join(call_id.clone()));
            }
        }
        out
    }

    /// There is no request budget for question `number`: the ticks put it
    /// again until there is.
    pub fn wait_for_budget(&mut self, number: u64) {
        for c in &mut self.incoming {
            if c.question == Question::Asked(number) {
                c.question = Question::Waiting;
            }
        }
    }

    /// The user accepted incoming `call_id`.
    pub fn accept(&mut self, call_id: &str, now: Instant) -> Vec<CallCommand> {
        let mut out = Vec::new();
        let Some(c) = self
            .incoming
            .iter_mut()
            .find(|c| c.call_id == call_id && c.verified && c.accept_deadline.is_none())
        else {
            return out;
        };
        match c.kind {
            IncomingKind::Direct => {
                c.accept_deadline = Some(now + ACCEPT_TIMEOUT);
                let (to, rid) = (c.uid.clone(), c.rid.clone());
                out.push(CallCommand::Publish {
                    to,
                    action: VideoConfAction::Accepted,
                    call_id: call_id.to_owned(),
                    rid,
                });
                if !self
                    .incoming
                    .iter()
                    .any(|c| c.verified && c.accept_deadline.is_none())
                {
                    out.push(CallCommand::StopRinger);
                }
            }
            IncomingKind::Ring => {
                self.dismiss(call_id, now, &mut out);
                out.push(CallCommand::Join(call_id.to_owned()));
            }
        }
        out
    }

    /// The user declined incoming `call_id`.
    pub fn decline(&mut self, call_id: &str, now: Instant) -> Vec<CallCommand> {
        let mut out = Vec::new();
        let Some(c) = self.incoming_call(call_id).filter(|c| c.verified).cloned() else {
            return out;
        };
        self.dismiss(call_id, now, &mut out);
        match c.kind {
            IncomingKind::Direct => out.push(CallCommand::Publish {
                to: c.uid,
                action: VideoConfAction::Rejected,
                call_id: c.call_id,
                rid: c.rid,
            }),
            IncomingKind::Ring => out.push(CallCommand::RestDecline(c.call_id)),
        }
        out
    }

    /// "Mute and dismiss": local only, no signal.
    pub fn mute(&mut self, call_id: &str, now: Instant) -> Vec<CallCommand> {
        let mut out = Vec::new();
        self.dismiss(call_id, now, &mut out);
        out
    }

    /// The caller hangs up the ringing outgoing call.
    pub fn hangup(&mut self) -> Vec<CallCommand> {
        let mut out = Vec::new();
        if let Some(o) = self.end_outgoing(&mut out) {
            out.push(CallCommand::Publish {
                to: o.callee.clone(),
                action: VideoConfAction::Canceled,
                call_id: o.call_id.clone(),
                rid: o.rid.clone(),
            });
            if !o.joined {
                out.push(CallCommand::RestCancel(o.call_id));
            }
        }
        out
    }

    /// Timers: re-ring, give up, ring and accept timeouts, questions that
    /// wait, expiry of the dismissed list.
    pub fn tick(&mut self, now: Instant) -> Vec<CallCommand> {
        let mut out = Vec::new();
        if self
            .outgoing
            .as_ref()
            .is_some_and(|o| o.joined && now >= o.next_ring)
        {
            self.outgoing = None;
        }
        if let Some(o) = self.outgoing.as_mut()
            && !o.joined
            && now >= o.next_ring
        {
            if o.attempts >= CALL_ATTEMPT_LIMIT {
                let mut hang = self.hangup();
                out.append(&mut hang);
                out.push(CallCommand::Notice(CallNotice::NoAnswer));
            } else {
                o.attempts += 1;
                o.next_ring = now + CALL_INTERVAL;
                out.push(CallCommand::Publish {
                    to: o.callee.clone(),
                    action: VideoConfAction::Call,
                    call_id: o.call_id.clone(),
                    rid: o.rid.clone(),
                });
            }
        }
        // An unverified entry whose check never answered is only forgotten:
        // the caller's next `call` verifies it again.
        self.incoming
            .retain(|c| c.verified || c.accept_deadline.is_some() || now < c.deadline);
        let expired: Vec<(String, bool)> = self
            .incoming
            .iter()
            .filter_map(|c| match c.accept_deadline {
                Some(d) if now >= d => Some((c.call_id.clone(), true)),
                None if now >= c.deadline => Some((c.call_id.clone(), false)),
                _ => None,
            })
            .collect();
        for (id, accept) in expired {
            self.dismiss(&id, now, &mut out);
            if accept {
                out.push(CallCommand::Notice(CallNotice::AcceptTimeout));
            }
        }
        self.put_waiting(now, &mut out);
        self.recheck(now, &mut out);
        self.dismissed
            .retain(|_, at| now.duration_since(*at) < DISMISS_TTL);
        self.refused
            .retain(|_, at| now.duration_since(*at) < DISMISS_TTL);
        self.turned_away
            .retain(|_, at| now.duration_since(*at) < DISMISS_TTL);
        self.last_from
            .retain(|_, at| now.duration_since(*at) < SENDER_COOLDOWN);
        out
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use rocketchat::models::{UserRef, VideoConfUser};

    fn sig(action: VideoConfAction, call: &str, uid: &str) -> VideoConfSignal {
        VideoConfSignal {
            action,
            call_id: call.into(),
            uid: uid.into(),
            rid: "R".into(),
        }
    }

    fn info(call: &str, creator: &str) -> VideoConference {
        VideoConference {
            id: call.into(),
            kind: VideoConfKind::Direct,
            rid: "R".into(),
            status: VideoConfStatus::Calling,
            created_by: Some(UserRef {
                id: creator.into(),
                username: Some(creator.into()),
                name: Some(format!("Name {creator}")),
            }),
            users: vec![VideoConfUser {
                id: "me".into(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    /// A running group call `by` made that rings the user.
    fn group(call: &str, by: &str) -> VideoConference {
        let mut v = info(call, by);
        v.kind = VideoConfKind::Group;
        v.status = VideoConfStatus::Started;
        v.users[0].joined = Some(false);
        v.users[0].ringing_at = RcDate::from_millis(1_000);
        v
    }

    /// A manager with group call `v` ringing since `now`.
    fn rung(v: &VideoConference, now: Instant) -> CallManager {
        let mut m = CallManager::new("me");
        m.honour_ring = true;
        let by = v.creator_id().unwrap();
        m.on_signal(sig(VideoConfAction::Ring, &v.id, by), true, now);
        m.answer(&v.id, Ok(v), now);
        assert_eq!(m.incoming().count(), 1);
        m
    }

    impl CallManager {
        /// Answers the newest question about `call_id`.
        fn answer(
            &mut self,
            call_id: &str,
            info: Result<&VideoConference, VerifyError>,
            now: Instant,
        ) -> Vec<CallCommand> {
            let number = self
                .incoming
                .iter()
                .filter(|c| c.call_id == call_id)
                .filter_map(|c| match c.question {
                    Question::Asked(number) => Some(number),
                    _ => None,
                })
                .max()
                .expect("a question is open");
            self.on_verified(call_id, number, info, now)
        }
    }

    /// The calls `out` asks about; it holds nothing else.
    fn asks(out: &[CallCommand]) -> Vec<&str> {
        out.iter()
            .map(|c| match c {
                CallCommand::FetchInfo { call_id, .. } => call_id.as_str(),
                other => panic!("{other:?}"),
            })
            .collect()
    }

    /// The number of the only question in `out`.
    fn number(out: &[CallCommand]) -> u64 {
        match out {
            [CallCommand::FetchInfo { number, .. }] => *number,
            other => panic!("{other:?}"),
        }
    }

    fn has(out: &[CallCommand], c: &CallCommand) -> bool {
        out.contains(c)
    }

    /// Callee: `call` → verify → popup → accept → `confirmed` → join.
    #[test]
    fn callee_handshake() {
        let t0 = Instant::now();
        let mut m = CallManager::new("me");
        let out = m.on_signal(sig(VideoConfAction::Call, "c1", "bob"), true, t0);
        assert_eq!(asks(&out), ["c1"]);
        assert_eq!(m.incoming().count(), 0, "not shown before verification");
        let out = m.answer("c1", Ok(&info("c1", "bob")), t0);
        assert!(has(&out, &CallCommand::ShowIncoming("c1".into())));
        assert!(has(&out, &CallCommand::PlayRinger));
        assert_eq!(
            m.incoming().next().unwrap().caller.as_deref(),
            Some("Name bob")
        );
        let out = m.accept("c1", t0);
        assert!(has(
            &out,
            &CallCommand::Publish {
                to: "bob".into(),
                action: VideoConfAction::Accepted,
                call_id: "c1".into(),
                rid: "R".into()
            }
        ));
        assert!(has(&out, &CallCommand::StopRinger));
        // `confirmed` from someone else is ignored.
        assert!(
            m.on_signal(sig(VideoConfAction::Confirmed, "c1", "eve"), true, t0)
                .is_empty()
        );
        let out = m.on_signal(sig(VideoConfAction::Confirmed, "c1", "bob"), true, t0);
        assert!(has(&out, &CallCommand::Join("c1".into())));
        assert!(!m.is_active());
    }

    /// Caller: start → ring every 3 s → `accepted` → join + `confirmed`.
    #[test]
    fn caller_handshake() {
        let t0 = Instant::now();
        let mut m = CallManager::new("me");
        let start = StartInstructions::Direct {
            call_id: "c1".into(),
            callee_id: "bob".into(),
            provider_name: "jitsi".into(),
        };
        let out = m.on_started("R", &start, t0);
        assert!(has(&out, &CallCommand::ShowOutgoing("c1".into())));
        assert!(m.is_busy());
        assert!(m.tick(t0 + Duration::from_millis(1_000)).is_empty());
        let out = m.tick(t0 + CALL_INTERVAL);
        assert!(matches!(
            &out[..],
            [CallCommand::Publish {
                action: VideoConfAction::Call,
                ..
            }]
        ));
        // A foreign `accepted` is ignored.
        assert!(
            m.on_signal(sig(VideoConfAction::Accepted, "c1", "eve"), true, t0)
                .is_empty()
        );
        let out = m.on_signal(sig(VideoConfAction::Accepted, "c1", "bob"), true, t0);
        assert!(has(&out, &CallCommand::Join("c1".into())));
        assert!(out.iter().any(
            |c| matches!(c, CallCommand::Publish { action: VideoConfAction::Confirmed, to, .. } if to == "bob")
        ));
        // The server's 40 s `end` for the accepted call is a no-op.
        let out = m.on_signal(sig(VideoConfAction::End, "c1", "server"), true, t0);
        assert!(out.is_empty());
    }

    #[test]
    fn caller_gives_up_after_attempt_limit() {
        let t0 = Instant::now();
        let mut m = CallManager::new("me");
        let start = StartInstructions::Direct {
            call_id: "c1".into(),
            callee_id: "bob".into(),
            provider_name: String::new(),
        };
        m.on_started("R", &start, t0);
        let mut t = t0;
        let mut calls = 1;
        let mut last = Vec::new();
        for _ in 0..20 {
            t += CALL_INTERVAL;
            last = m.tick(t);
            calls += last
                .iter()
                .filter(|c| {
                    matches!(
                        c,
                        CallCommand::Publish {
                            action: VideoConfAction::Call,
                            ..
                        }
                    )
                })
                .count();
            if m.outgoing().is_none() {
                break;
            }
        }
        assert_eq!(calls, CALL_ATTEMPT_LIMIT as usize);
        assert!(has(&last, &CallCommand::RestCancel("c1".into())));
        assert!(has(&last, &CallCommand::Notice(CallNotice::NoAnswer)));
        assert!(last.iter().any(|c| matches!(
            c,
            CallCommand::Publish {
                action: VideoConfAction::Canceled,
                ..
            }
        )));
    }

    #[test]
    fn rejected_cancels_unless_joined() {
        let t0 = Instant::now();
        let mut m = CallManager::new("me");
        let start = StartInstructions::Direct {
            call_id: "c1".into(),
            callee_id: "bob".into(),
            provider_name: String::new(),
        };
        m.on_started("R", &start, t0);
        let out = m.on_signal(sig(VideoConfAction::Rejected, "c1", "bob"), true, t0);
        assert!(has(&out, &CallCommand::RestCancel("c1".into())));
        assert!(has(&out, &CallCommand::Notice(CallNotice::Rejected)));
        assert!(!m.is_busy());
    }

    #[test]
    fn accept_timeout_and_end_during_accept() {
        let t0 = Instant::now();
        let mut m = CallManager::new("me");
        m.on_signal(sig(VideoConfAction::Call, "c1", "bob"), true, t0);
        m.answer("c1", Ok(&info("c1", "bob")), t0);
        m.accept("c1", t0);
        let out = m.tick(t0 + ACCEPT_TIMEOUT);
        assert!(has(&out, &CallCommand::Notice(CallNotice::AcceptTimeout)));
        assert!(!m.is_active());

        let mut m = CallManager::new("me");
        m.on_signal(sig(VideoConfAction::Call, "c2", "bob"), true, t0);
        m.answer("c2", Ok(&info("c2", "bob")), t0);
        m.accept("c2", t0);
        let out = m.on_signal(sig(VideoConfAction::End, "c2", "x"), true, t0);
        assert!(has(&out, &CallCommand::HideIncoming("c2".into())));
        // A late `confirmed` no longer joins.
        assert!(
            m.on_signal(sig(VideoConfAction::Confirmed, "c2", "bob"), true, t0)
                .is_empty()
        );
    }

    #[test]
    fn join_from_another_device_and_ring_timeout() {
        let t0 = Instant::now();
        let mut m = CallManager::new("me");
        m.on_signal(sig(VideoConfAction::Call, "c1", "bob"), true, t0);
        m.answer("c1", Ok(&info("c1", "bob")), t0);
        let out = m.on_signal(sig(VideoConfAction::Join, "c1", "me"), true, t0);
        assert!(has(&out, &CallCommand::HideIncoming("c1".into())));
        // Dismissed: the caller's next `call` is ignored.
        assert!(
            m.on_signal(sig(VideoConfAction::Call, "c1", "bob"), true, t0)
                .is_empty()
        );

        let mut m = CallManager::new("me");
        m.on_signal(sig(VideoConfAction::Call, "c3", "ann"), true, t0);
        m.answer("c3", Ok(&info("c3", "ann")), t0);
        // A refresh within the timeout keeps it ringing.
        m.on_signal(
            sig(VideoConfAction::Call, "c3", "ann"),
            true,
            t0 + Duration::from_secs(8),
        );
        assert!(m.tick(t0 + Duration::from_secs(12)).is_empty());
        let out = m.tick(t0 + Duration::from_secs(19));
        assert!(has(&out, &CallCommand::HideIncoming("c3".into())));
    }

    #[test]
    fn spoofed_signals_are_refused() {
        let t0 = Instant::now();
        let mut m = CallManager::new("me");
        // Unknown room, own uid, group ring without conference-window mode.
        assert!(
            m.on_signal(sig(VideoConfAction::Call, "c1", "bob"), false, t0)
                .is_empty()
        );
        assert!(
            m.on_signal(sig(VideoConfAction::Call, "c1", "me"), true, t0)
                .is_empty()
        );
        assert!(
            m.on_signal(sig(VideoConfAction::Ring, "c1", "bob"), true, t0)
                .is_empty()
        );
        // The info does not confirm the claimed caller → dropped and dismissed.
        m.on_signal(sig(VideoConfAction::Call, "c1", "eve"), true, t0);
        let out = m.answer("c1", Ok(&info("c1", "bob")), t0);
        assert!(out.is_empty());
        assert!(!m.is_active());
        // A failed verification does not block the claimed sender.
        assert_eq!(
            asks(&m.on_signal(sig(VideoConfAction::Call, "c2", "eve"), true, t0)),
            ["c2"]
        );
        m.answer("c2", Err(VerifyError::Refused), t0);
        let t1 = t0 + SENDER_COOLDOWN;
        let mut ended = info("c4", "eve");
        ended.ended_at = rocketchat::RcDate::from_millis(1);
        m.on_signal(sig(VideoConfAction::Call, "c4", "eve"), true, t1);
        assert!(m.answer("c4", Ok(&ended), t1).is_empty());
        m.on_signal(sig(VideoConfAction::Call, "c5", "zed"), true, t1);
        assert!(m.answer("c5", Err(VerifyError::Refused), t1).is_empty());
        // `canceled` from someone other than the caller is ignored.
        let mut m = CallManager::new("me");
        m.on_signal(sig(VideoConfAction::Call, "c6", "bob"), true, t0);
        m.answer("c6", Ok(&info("c6", "bob")), t0);
        assert!(
            m.on_signal(sig(VideoConfAction::Canceled, "c6", "eve"), true, t0)
                .is_empty()
        );
        assert_eq!(m.incoming().count(), 1);
        let out = m.on_signal(sig(VideoConfAction::Canceled, "c6", "bob"), true, t0);
        assert!(has(&out, &CallCommand::StopRinger));
    }

    /// A group ring is verified by the rung user's membership: past the
    /// gate's member cap the newest members are kept, so a user just added
    /// to a call of 1,500 members is still found. An early member rung again
    /// in place is the reader's case (`videoconf_info` moves the signed-in
    /// user's entry last; tested in `rocketchat`'s `record_endpoints`).
    #[test]
    fn video_conference_ring_member_survives_the_cut() {
        let t0 = Instant::now();
        let users: Vec<serde_json::Value> = (0..1_500)
            .map(|i| {
                let id = if i == 1_499 {
                    "me".to_owned()
                } else {
                    format!("u{i}")
                };
                serde_json::json!({"_id": id, "username": id, "ts": "2026-11-08T00:00:00.000Z",
                    "joined": false})
            })
            .collect();
        let v: VideoConference = serde_json::from_value(serde_json::json!({
            "_id": "c1", "type": "videoconference", "rid": "R", "status": 1,
            "createdBy": {"_id": "bob", "username": "bob"}, "providerName": "jitsi",
            "users": users,
        }))
        .unwrap();
        assert!(v.users.len() < 1_500, "the gate keeps a part");
        let mut m = CallManager::new("me");
        m.honour_ring = true;
        let out = m.on_signal(sig(VideoConfAction::Ring, "c1", "bob"), true, t0);
        assert_eq!(asks(&out), ["c1"]);
        let out = m.answer("c1", Ok(&v), t0);
        assert!(has(&out, &CallCommand::ShowIncoming("c1".into())));
    }

    /// An unverified spoof claiming the real caller neither evicts the
    /// ringing call nor blocks its refreshes; unverified entries are capped.
    #[test]
    fn spoof_cannot_evict_or_suppress_a_verified_call() {
        let t0 = Instant::now();
        let mut m = CallManager::new("me");
        m.on_signal(sig(VideoConfAction::Call, "real", "bob"), true, t0);
        m.answer("real", Ok(&info("real", "bob")), t0);
        let out = m.on_signal(sig(VideoConfAction::Call, "fake", "bob"), true, t0);
        assert!(out.is_empty(), "within the verified caller's cooldown");
        let t1 = t0 + SENDER_COOLDOWN;
        let out = m.on_signal(sig(VideoConfAction::Call, "fake2", "bob"), true, t1);
        assert_eq!(asks(&out), ["fake2"]);
        assert_eq!(m.incoming().count(), 1, "real call still shown");
        let out = m.answer("fake2", Err(VerifyError::Refused), t1);
        assert!(!has(&out, &CallCommand::HideIncoming("real".into())));
        // The real caller's refresh still works.
        m.on_signal(sig(VideoConfAction::Call, "real", "bob"), true, t1);
        assert!(m.tick(t1 + Duration::from_secs(9)).is_empty());
        assert_eq!(m.incoming().next().unwrap().call_id, "real");
        // A verified newer call from bob replaces the older one.
        let t2 = t1 + SENDER_COOLDOWN;
        m.on_signal(sig(VideoConfAction::Call, "new", "bob"), true, t2);
        let out = m.answer("new", Ok(&info("new", "bob")), t2);
        assert!(has(&out, &CallCommand::HideIncoming("real".into())));
        assert_eq!(m.incoming().count(), 1);

        // The same with a group call somebody else made, in bob's name: it
        // counts as its maker's. The ring of a call bob made before the one
        // that rings does not replace that either.
        let mut m = CallManager::new("me");
        m.honour_ring = true;
        let mut real = info("real", "bob");
        real.created_at = RcDate::from_millis(5_000);
        m.on_signal(sig(VideoConfAction::Call, "real", "bob"), true, t0);
        m.answer("real", Ok(&real), t0);
        m.on_signal(sig(VideoConfAction::Ring, "hers", "bob"), true, t1);
        let mut hers = group("hers", "eve");
        hers.created_at = RcDate::from_millis(6_000);
        let out = m.answer("hers", Ok(&hers), t1);
        assert!(has(&out, &CallCommand::ShowIncoming("hers".into())));
        assert!(!has(&out, &CallCommand::HideIncoming("real".into())));
        assert_eq!(m.incoming_call("hers").unwrap().uid, "eve");
        assert_eq!(
            asks(&m.on_signal(sig(VideoConfAction::Ring, "old", "bob"), true, t1)),
            ["old"],
            "no cooldown for bob"
        );
        let mut old = group("old", "bob");
        old.created_at = RcDate::from_millis(4_000);
        let out = m.answer("old", Ok(&old), t1);
        assert!(has(&out, &CallCommand::ShowIncoming("old".into())));
        assert!(!has(&out, &CallCommand::HideIncoming("real".into())));

        let mut m = CallManager::new("me");
        for i in 0..10 {
            m.on_signal(
                sig(VideoConfAction::Call, &format!("s{i}"), &format!("u{i}")),
                true,
                t0,
            );
        }
        let pending = (0..10)
            .filter(|i| m.incoming_call(&format!("s{i}")).is_some())
            .count();
        assert_eq!(pending, MAX_UNVERIFIED);
        m.answer("s0", Err(VerifyError::Transient), t0);
        assert!(m.incoming_call("s0").is_none());
        // Not dismissed: a re-send is verified again.
        assert_eq!(
            asks(&m.on_signal(sig(VideoConfAction::Call, "s0", "u0"), true, t0)),
            ["s0"]
        );
    }

    /// Whatever a signal says, a group call rings until the server says that
    /// it is over; the server is asked once in [`RECHECK_INTERVAL`].
    #[test]
    fn a_forged_end_leaves_the_ring() {
        let t0 = Instant::now();
        let v = group("g1", "bob");
        let ask = ["g1"];
        for (action, uid) in [
            (VideoConfAction::End, "bob"),
            (VideoConfAction::Canceled, "bob"),
            (VideoConfAction::Join, "me"),
        ] {
            let mut m = rung(&v, t0);
            assert_eq!(
                asks(&m.on_signal(sig(action.clone(), "g1", uid), true, t0)),
                ask
            );
            // More of them cost nothing, before the answer and after it.
            assert!(
                m.on_signal(sig(action.clone(), "g1", uid), true, t0)
                    .is_empty()
            );
            assert!(m.answer("g1", Ok(&v), t0).is_empty());
            assert!(
                m.on_signal(sig(action.clone(), "g1", uid), true, t0)
                    .is_empty()
            );
            assert!(m.tick(t0 + Duration::from_secs(4)).is_empty());
            assert_eq!(m.incoming().count(), 1, "{action:?}: still rings");
            // The one that came meanwhile may be the true one.
            let t1 = t0 + RECHECK_INTERVAL;
            assert_eq!(asks(&m.tick(t1)), ask);
            let mut ended = v.clone();
            ended.ended_at = RcDate::from_millis(9_000);
            let out = m.answer("g1", Ok(&ended), t1);
            assert!(has(&out, &CallCommand::HideIncoming("g1".into())));
            assert!(has(&out, &CallCommand::StopRinger));
            assert!(
                m.on_signal(sig(VideoConfAction::Ring, "g1", "bob"), true, t1)
                    .is_empty(),
                "an ended call is done with"
            );
        }
        // Another room's signal is not about this call.
        let mut m = rung(&v, t0);
        let mut other = sig(VideoConfAction::End, "g1", "bob");
        other.rid = "R2".into();
        assert!(m.on_signal(other, true, t0).is_empty());
        assert!(m.tick(t0 + RECHECK_INTERVAL).is_empty());
    }

    /// A group call stops ringing when its caller gave up, when it was
    /// answered or declined on another device, or when the server no longer
    /// shows it. A question without an answer is put again.
    #[test]
    fn a_ring_stops_when_the_server_says_so() {
        let t0 = Instant::now();
        let v = group("g1", "bob");
        let me = |f: fn(&mut VideoConfUser)| {
            let mut v = v.clone();
            f(&mut v.users[0]);
            v
        };
        let mut declined = v.clone();
        declined.status = VideoConfStatus::Declined;
        let over = [
            declined,
            me(|u| {
                u.joined = Some(true);
                u.ringing_at = None;
            }),
            // Joined and left again.
            me(|u| {
                u.joined = Some(true);
                u.ringing_at = None;
                u.left_at = RcDate::from_millis(2_000);
            }),
            me(|u| {
                u.declined = Some(true);
                u.declined_at = RcDate::from_millis(2_000);
            }),
        ];
        for o in &over {
            let mut m = rung(&v, t0);
            m.on_signal(sig(VideoConfAction::Join, "g1", "me"), true, t0);
            let out = m.answer("g1", Ok(o), t0);
            assert!(has(&out, &CallCommand::HideIncoming("g1".into())), "{o:?}");
        }
        // Rung again after having left, or after having declined.
        let again = [
            me(|u| {
                u.joined = Some(true);
                u.left_at = RcDate::from_millis(500);
            }),
            me(|u| {
                u.declined = Some(true);
                u.declined_at = RcDate::from_millis(500);
            }),
        ];
        for a in &again {
            let mut m = rung(&v, t0);
            m.on_signal(sig(VideoConfAction::End, "g1", "bob"), true, t0);
            assert!(m.answer("g1", Ok(a), t0).is_empty(), "{a:?}");
            assert_eq!(m.incoming().count(), 1);
        }
        let mut m = rung(&v, t0);
        m.on_signal(sig(VideoConfAction::End, "g1", "bob"), true, t0);
        assert!(m.answer("g1", Err(VerifyError::Transient), t0).is_empty());
        assert_eq!(m.incoming().count(), 1);
        let t1 = t0 + RECHECK_INTERVAL;
        assert_eq!(asks(&m.tick(t1)), ["g1"]);
        let out = m.answer("g1", Err(VerifyError::Refused), t1);
        assert!(has(&out, &CallCommand::HideIncoming("g1".into())));

        // The end comes while the ring is still checked.
        let mut m = CallManager::new("me");
        m.honour_ring = true;
        m.on_signal(sig(VideoConfAction::Ring, "g1", "bob"), true, t0);
        assert!(
            m.on_signal(sig(VideoConfAction::End, "g1", "bob"), true, t0)
                .is_empty()
        );
        let out = m.answer("g1", Ok(&v), t0);
        assert!(
            matches!(out.last(), Some(CallCommand::FetchInfo { call_id, .. }) if call_id == "g1")
        );

        // The server rings a direct call when its caller joins, which starts
        // it: the `end` of its 40 s timer changes nothing.
        let mut direct = v.clone();
        direct.kind = VideoConfKind::Direct;
        let mut m = rung(&direct, t0);
        m.on_signal(sig(VideoConfAction::End, "g1", "bob"), true, t0);
        assert!(m.answer("g1", Ok(&direct), t0).is_empty());
        assert!(m.tick(t1).is_empty());
        assert!(has(
            &m.tick(t0 + CALL_TIMEOUT),
            &CallCommand::HideIncoming("g1".into())
        ));

        // The user is not in the call any more; another call's document says
        // nothing.
        let mut m = rung(&v, t0);
        m.on_signal(sig(VideoConfAction::End, "g1", "bob"), true, t0);
        assert!(m.answer("g1", Ok(&group("g2", "bob")), t0).is_empty());
        assert_eq!(asks(&m.tick(t1)), ["g1"]);
        let mut without = v.clone();
        without.users[0].id = "ann".into();
        let out = m.answer("g1", Ok(&without), t1);
        assert!(has(&out, &CallCommand::HideIncoming("g1".into())));

        // Nor does such a call begin to ring; nobody in it is rung.
        for o in over.iter().take(2) {
            let mut m = CallManager::new("me");
            m.honour_ring = true;
            m.on_signal(sig(VideoConfAction::Ring, "g1", "bob"), true, t0);
            assert!(m.answer("g1", Ok(o), t0).is_empty(), "{o:?}");
            assert!(!m.is_active());
        }
    }

    /// An answer is only for the signals its question was put for.
    #[test]
    fn an_answer_settles_its_own_question() {
        let t0 = Instant::now();
        let v = group("g1", "bob");
        let mut without = v.clone();
        without.users.clear();
        let ring = || sig(VideoConfAction::Ring, "g1", "bob");
        let mut wrong = ring();
        wrong.rid = "R2".into();
        let two = || {
            let mut m = CallManager::new("me");
            m.honour_ring = true;
            let first = number(&m.on_signal(wrong.clone(), true, t0));
            let second = number(&m.on_signal(ring(), true, t0));
            (m, first, second)
        };
        // The first was read before the server added the user, or failed.
        for early in [Ok(&without), Err(VerifyError::Transient)] {
            let (mut m, first, second) = two();
            assert!(m.on_verified("g1", first, early, t0).is_empty());
            let out = m.on_verified("g1", second, Ok(&v), t0);
            assert!(has(&out, &CallCommand::ShowIncoming("g1".into())));
            assert_eq!(m.incoming().count(), 1);
        }
        // An older answer is not the one about the end.
        let (mut m, first, second) = two();
        m.on_verified("g1", second, Ok(&v), t0);
        let end = sig(VideoConfAction::End, "g1", "bob");
        let third = number(&m.on_signal(end, true, t0));
        assert!(m.on_verified("g1", first, Ok(&v), t0).is_empty());
        let mut ended = v.clone();
        ended.ended_at = RcDate::from_millis(9_000);
        let out = m.on_verified("g1", third, Ok(&ended), t0);
        assert!(has(&out, &CallCommand::HideIncoming("g1".into())));

        // The same ring before the user was added and after: asked again.
        let mut m = CallManager::new("me");
        m.honour_ring = true;
        m.on_signal(ring(), true, t0);
        assert!(m.on_signal(ring(), true, t0).is_empty(), "one question");
        assert!(m.answer("g1", Ok(&without), t0).is_empty());
        assert_eq!(asks(&m.tick(t0)), ["g1"]);
        let out = m.answer("g1", Ok(&v), t0);
        assert!(has(&out, &CallCommand::ShowIncoming("g1".into())));

        // Another user signed in: no answer of the one before is taken.
        let mut m = CallManager::new("ann");
        m.honour_ring = true;
        let old = number(&m.on_signal(ring(), true, t0));
        m.set_me("me");
        m.on_signal(ring(), true, t0);
        assert!(m.on_verified("g1", old, Ok(&v), t0).is_empty());
    }

    /// A `ring` comes once: a check that fails for a passing reason is
    /// repeated while the ring is young, and neither a repeated ring nor the
    /// caller's other calls change how long it rings.
    #[test]
    fn a_ring_outlives_a_passing_failure() {
        let t0 = Instant::now();
        let v = group("g1", "bob");
        let ring = |id: &str, by: &str| sig(VideoConfAction::Ring, id, by);
        let manager = || {
            let mut m = CallManager::new("me");
            m.honour_ring = true;
            m.on_signal(ring("g1", "bob"), true, t0);
            m
        };
        let mut m = manager();
        assert!(m.answer("g1", Err(VerifyError::Transient), t0).is_empty());
        assert!(m.tick(t0 + RING_RETRY / 2).is_empty());
        assert_eq!(asks(&m.tick(t0 + RING_RETRY)), ["g1"]);
        let out = m.answer("g1", Ok(&v), t0 + RING_RETRY);
        assert!(has(&out, &CallCommand::ShowIncoming("g1".into())));

        // Declined on another device in between.
        let mut m = manager();
        assert!(m.answer("g1", Err(VerifyError::Transient), t0).is_empty());
        m.tick(t0 + RING_RETRY);
        let mut declined = v.clone();
        declined.users[0].declined = Some(true);
        declined.users[0].declined_at = RcDate::from_millis(2_000);
        assert!(m.answer("g1", Ok(&declined), t0 + RING_RETRY).is_empty());
        assert!(!m.is_active());

        // Not for ever.
        let mut m = manager();
        let mut now = t0;
        let mut asked = 1;
        while m.is_active() {
            assert!(now <= t0 + RING_WINDOW);
            assert!(m.answer("g1", Err(VerifyError::Transient), now).is_empty());
            now += RING_RETRY;
            asked += asks(&m.tick(now)).len();
        }
        assert_eq!(asked, 8);

        // Rung by another member as well: one question, one ring of 10 s.
        let mut m = manager();
        assert!(m.on_signal(ring("g1", "ann"), true, t0).is_empty());
        m.answer("g1", Ok(&v), t0);
        let t1 = t0 + Duration::from_secs(9);
        for by in ["bob", "ann"] {
            assert!(m.on_signal(ring("g1", by), true, t1).is_empty());
        }
        let out = m.tick(t0 + CALL_TIMEOUT);
        assert!(has(&out, &CallCommand::HideIncoming("g1".into())));

        // Another call of the same person rings at once.
        let mut m = manager();
        m.answer("g1", Ok(&v), t0);
        let out = m.on_signal(ring("g2", "bob"), true, t0);
        assert_eq!(asks(&out), ["g2"]);
    }

    /// A caller repeats `call`: with every place taken by signals that wait
    /// for a request, the second one gets a place.
    #[test]
    fn a_repeated_call_finds_a_place() {
        let t0 = Instant::now();
        let call = |id: &str, by: &str| sig(VideoConfAction::Call, id, by);
        let mut m = CallManager::new("me");
        m.honour_ring = true;
        let full = [
            sig(VideoConfAction::Ring, "g1", "u1"),
            call("c2", "u2"),
            call("c3", "u3"),
        ];
        for s in full {
            let n = number(&m.on_signal(s, true, t0));
            m.wait_for_budget(n);
        }
        assert!(m.on_signal(call("real", "bob"), true, t0).is_empty());
        assert!(m.on_signal(call("other", "eve"), true, t0).is_empty());
        let t1 = t0 + CALL_INTERVAL;
        assert_eq!(asks(&m.on_signal(call("real", "bob"), true, t1)), ["real"]);
        assert_eq!(
            m.incoming.iter().filter(|c| !c.verified).count(),
            MAX_UNVERIFIED
        );
        assert!(m.incoming_call("g1").is_some(), "a ring is not repeated");
        assert!(m.incoming_call("c2").is_none());
        // One that came again keeps its place, and so does one that is asked.
        m.wait_for_budget(m.asked);
        assert_eq!(asks(&m.on_signal(call("c2", "u2"), true, t1)), ["c2"]);
        assert!(m.incoming_call("c3").is_none());
        m.wait_for_budget(m.asked);
        assert_eq!(asks(&m.on_signal(call("c3", "u3"), true, t1)), ["c3"]);
        for id in ["real", "c2", "c3"] {
            assert!(m.incoming_call(id).is_some(), "{id}");
        }
        assert!(m.on_signal(call("other", "eve"), true, t1).is_empty());
        m.tick(t1);
        assert!(m.on_signal(call("other", "eve"), true, t1).is_empty());
        let out = m.answer("real", Ok(&info("real", "bob")), t1);
        assert!(has(&out, &CallCommand::ShowIncoming("real".into())));

        // Questions on their way keep their places.
        let mut m = CallManager::new("me");
        for (id, by) in [("c1", "u1"), ("c2", "u2"), ("c3", "u3")] {
            assert_eq!(asks(&m.on_signal(call(id, by), true, t0)), [id]);
        }
        for now in [t0, t1] {
            assert!(m.on_signal(call("real", "bob"), true, now).is_empty());
        }
        for id in ["c1", "c2", "c3"] {
            assert!(m.incoming_call(id).is_some(), "{id}");
        }
    }

    /// A signal that names a call wrongly is refused for itself: the true
    /// one still rings, whether it comes during the check or after it.
    #[test]
    fn a_wrong_room_does_not_silence_the_call() {
        let t0 = Instant::now();
        let v = group("g1", "bob");
        let ring = || sig(VideoConfAction::Ring, "g1", "bob");
        let ask = ["g1"];
        let mut room = ring();
        room.rid = "R2".into();
        let kind = sig(VideoConfAction::Call, "g1", "bob");
        for wrong in [room, kind] {
            let mut m = CallManager::new("me");
            m.honour_ring = true;
            assert_eq!(asks(&m.on_signal(wrong.clone(), true, t0)), ask);
            assert!(m.answer("g1", Ok(&v), t0).is_empty());
            assert!(
                m.on_signal(wrong.clone(), true, t0).is_empty(),
                "remembered"
            );
            assert_eq!(asks(&m.on_signal(ring(), true, t0)), ask);
            m.answer("g1", Ok(&v), t0);
            assert_eq!(m.incoming().count(), 1);

            // Also when it is taken back before the check ends.
            let mut m = CallManager::new("me");
            m.honour_ring = true;
            m.on_signal(wrong.clone(), true, t0);
            let mut end = wrong.clone();
            end.action = VideoConfAction::End;
            m.on_signal(end, true, t0);
            assert_eq!(asks(&m.on_signal(ring(), true, t0)), ask);

            let mut m = CallManager::new("me");
            m.honour_ring = true;
            m.on_signal(wrong, true, t0);
            assert_eq!(asks(&m.on_signal(ring(), true, t0)), ask);
            let out = m.answer("g1", Ok(&v), t0);
            assert!(has(&out, &CallCommand::ShowIncoming("g1".into())));
            assert!(!m.incoming.iter().any(|c| !c.verified));
            let shown = m.incoming().next().unwrap();
            assert_eq!((shown.rid.as_str(), shown.kind), ("R", IncomingKind::Ring));
        }
        // Not a member yet: rung once they are.
        let mut m = CallManager::new("me");
        m.honour_ring = true;
        let mut without = v.clone();
        without.users.clear();
        m.on_signal(ring(), true, t0);
        assert!(m.answer("g1", Ok(&without), t0).is_empty());
        assert_eq!(asks(&m.on_signal(ring(), true, t0)), ask);
    }

    /// Blocks that name calls nobody made are asked about once each, within
    /// the blocks' part of the budget; the check of a call that rings finds
    /// a request, or waits for one.
    #[test]
    fn made_up_calls_leave_room_for_a_real_one() {
        let t0 = Instant::now();
        let mut s = VideoConfStore::default();
        for i in 0..60 {
            s.want(&format!("made-up-{i:02}"));
        }
        let mut now = t0;
        let mut asked = 0;
        while let Some(at) = s.next_wakeup(now) {
            now = now.max(at);
            let ids = s.take_wanted(now);
            assert!(!ids.is_empty(), "woken for nothing");
            asked += ids.len();
            assert!(asked <= 60, "each once");
            for id in ids {
                s.finish(&id, Err(VerifyError::Refused), now);
                assert_eq!(s.state(&id), Some(&InfoState::Failed));
            }
            let mut real = s.clone();
            for _ in INFO_CARD_RATE..INFO_RATE {
                assert!(real.try_acquire(now));
            }
        }
        assert_eq!(asked, 60);

        // Real calls may use it all.
        let t1 = now + INFO_WINDOW;
        for _ in 0..INFO_RATE {
            assert!(s.try_acquire(t1));
        }
        assert!(!s.try_acquire(t1));

        for (action, v) in [
            (VideoConfAction::Call, info("c1", "bob")),
            (VideoConfAction::Ring, group("c1", "bob")),
        ] {
            let mut m = CallManager::new("me");
            m.honour_ring = true;
            let ask = ["c1"];
            assert_eq!(
                asks(&m.on_signal(sig(action.clone(), "c1", "bob"), true, t1)),
                ask
            );
            m.wait_for_budget(m.asked);
            assert!(
                m.on_signal(sig(action, "c1", "bob"), true, t1).is_empty(),
                "one question"
            );
            assert_eq!(asks(&m.tick(t1)), ask);
            m.wait_for_budget(m.asked);
            let t2 = t1 + INFO_WINDOW;
            assert!(s.clone().try_acquire(t2));
            assert_eq!(asks(&m.tick(t2)), ask);
            assert!(m.tick(t2).is_empty(), "in flight");
            let out = m.answer("c1", Ok(&v), t2);
            assert!(has(&out, &CallCommand::ShowIncoming("c1".into())));
        }
    }

    /// A transient verification failure or a slow check does not lose a
    /// genuine call: the caller's next `call` is verified again.
    #[test]
    fn transient_verification_failure_retries() {
        let t0 = Instant::now();
        let mut m = CallManager::new("me");
        m.on_signal(sig(VideoConfAction::Call, "c1", "bob"), true, t0);
        assert!(m.answer("c1", Err(VerifyError::Transient), t0).is_empty());
        assert!(m.incoming_call("c1").is_none());
        let t1 = t0 + CALL_INTERVAL;
        assert_eq!(
            asks(&m.on_signal(sig(VideoConfAction::Call, "c1", "bob"), true, t1)),
            ["c1"]
        );
        let out = m.answer("c1", Ok(&info("c1", "bob")), t1);
        assert!(has(&out, &CallCommand::ShowIncoming("c1".into())));

        // A check slower than CALL_TIMEOUT is still waited for (re-sent
        // `call`s start no second one) and its answer accepted.
        let mut m = CallManager::new("me");
        m.on_signal(sig(VideoConfAction::Call, "c2", "bob"), true, t0);
        let t2 = t0 + CALL_TIMEOUT + Duration::from_secs(1);
        assert!(m.tick(t2).is_empty());
        assert!(
            m.on_signal(sig(VideoConfAction::Call, "c2", "bob"), true, t2)
                .is_empty()
        );
        let out = m.answer("c2", Ok(&info("c2", "bob")), t2);
        assert!(has(&out, &CallCommand::ShowIncoming("c2".into())));
        // A check that never answers is forgotten, not dismissed.
        let mut m = CallManager::new("me");
        m.on_signal(sig(VideoConfAction::Call, "c2", "bob"), true, t0);
        let t3 = t0 + VERIFY_TIMEOUT;
        assert!(m.tick(t3).is_empty());
        assert!(m.incoming_call("c2").is_none());
        assert_eq!(
            asks(&m.on_signal(sig(VideoConfAction::Call, "c2", "bob"), true, t3)),
            ["c2"]
        );

        // A definite refusal is still dismissed.
        let mut m = CallManager::new("me");
        m.on_signal(sig(VideoConfAction::Call, "c3", "bob"), true, t0);
        m.answer("c3", Err(VerifyError::Refused), t0);
        assert!(
            m.on_signal(sig(VideoConfAction::Call, "c3", "bob"), true, t1)
                .is_empty()
        );
    }

    /// A joined outgoing call whose `end` was missed stops the ticker.
    #[test]
    fn joined_outgoing_expires() {
        let t0 = Instant::now();
        let mut m = CallManager::new("me");
        m.on_started(
            "R",
            &StartInstructions::Direct {
                call_id: "o1".into(),
                callee_id: "bob".into(),
                provider_name: "jitsi".into(),
            },
            t0,
        );
        m.on_signal(sig(VideoConfAction::Accepted, "o1", "bob"), true, t0);
        assert!(m.outgoing().is_some_and(|o| o.joined));
        assert!(m.tick(t0 + Duration::from_secs(30)).is_empty());
        assert!(m.is_active());
        assert!(m.tick(t0 + JOINED_TTL).is_empty());
        assert!(!m.is_active());
    }

    #[test]
    fn dismissed_list_is_bounded() {
        let t0 = Instant::now();
        let mut m = CallManager::new("me");
        for i in 0..(MAX_DISMISSED + 50) {
            let id = format!("c{i}");
            m.on_signal(sig(VideoConfAction::Call, &id, &format!("u{i}")), true, t0);
            m.answer(&id, Err(VerifyError::Refused), t0);
            m.mute(&id, t0);
        }
        assert_eq!(m.dismissed.len(), MAX_DISMISSED);
        assert_eq!(m.refused.len(), MAX_DISMISSED);
    }

    #[test]
    fn dismissal_expires() {
        let t0 = Instant::now();
        let mut m = CallManager::new("me");
        m.on_signal(sig(VideoConfAction::Call, "c1", "bob"), true, t0);
        m.answer("c1", Ok(&info("c1", "bob")), t0);
        m.mute("c1", t0);
        let t1 = t0 + DISMISS_TTL;
        m.tick(t1);
        let out = m.on_signal(sig(VideoConfAction::Call, "c1", "bob"), true, t1);
        assert_eq!(asks(&out), ["c1"]);
    }

    #[test]
    fn info_store() {
        let now = Instant::now();
        let mut s = VideoConfStore::default();
        assert!(s.want("c1") && s.want("c2"));
        assert!(!s.want("c1"), "asked for already");
        assert_eq!(s.take_wanted(now), vec!["c1", "c2"]);
        assert!(!s.want("c1"));
        assert!(s.take_wanted(now).is_empty(), "in flight");
        s.finish("c1", Ok(info("c1", "bob")), now);
        let v1 = s.version("c1");
        s.finish("c2", Ok(info("other", "bob")), now);
        assert_eq!(s.state("c2"), Some(&InfoState::Failed), "wrong id refused");
        // Invalidation refetches without the view asking again.
        s.invalidate("c1");
        assert!(!s.want("c1"), "a view that shows it needs no pass for it");
        assert_eq!(s.take_wanted(now), vec!["c1"]);
        s.finish("c1", Err(VerifyError::Transient), now);
        assert!(s.info("c1").is_some(), "failure keeps data");
        assert!(s.version("c1") > v1);
        let mut ended = info("c3", "bob");
        ended.ended_at = rocketchat::RcDate::from_millis(5);
        s.want("c3");
        s.take_wanted(now);
        s.finish("c3", Ok(ended), now);
        s.invalidate("c3");
        s.want("c3");
        assert!(
            !s.take_wanted(now + INFO_WINDOW).contains(&"c3".to_owned()),
            "ended calls are final"
        );
        s.set_capabilities(now, Err("no-videoconf-provider-app".into()));
        assert!(s.capabilities(now).is_some());
        assert!(s.capabilities(now + CAPABILITIES_TTL).is_none());
    }

    /// `refills_at` names the instant `try_acquire` succeeds again.
    #[test]
    fn info_budget_refills() {
        let t0 = Instant::now();
        let step = Duration::from_millis(100);
        let mut s = VideoConfStore::default();
        for i in 0..INFO_RATE as u32 {
            assert_eq!(s.refills_at(t0 + step * i), None);
            assert!(s.try_acquire(t0 + step * i));
        }
        let now = t0 + step * 20;
        assert_eq!(s.refills_at(now), Some(t0 + INFO_WINDOW));
        assert!(!s.try_acquire(now));
        let refill = t0 + INFO_WINDOW;
        assert!(!s.try_acquire(refill - Duration::from_millis(1)));
        assert_eq!(s.refills_at(refill), None);
        assert!(s.try_acquire(refill));
        // The next one waits for the second request to age.
        assert_eq!(s.refills_at(refill), Some(refill + step));
        assert_eq!(s.refills_at(refill + step), None);
    }

    #[test]
    fn info_fetches_respect_the_rate_limit_and_retry() {
        let t0 = Instant::now();
        let mut s = VideoConfStore::default();
        for i in 0..20 {
            s.want(&format!("c{i:02}"));
        }
        let first = s.take_wanted(t0);
        assert_eq!(first.len(), INFO_CARD_RATE);
        assert!(s.take_wanted(t0).is_empty(), "budget used up");
        assert_eq!(s.next_wakeup(t0), Some(t0 + INFO_WINDOW));
        let second = s.take_wanted(t0 + INFO_WINDOW);
        assert_eq!(second.len(), INFO_CARD_RATE);
        let rest = s.take_wanted(t0 + INFO_WINDOW * 2);
        assert_eq!(rest.len(), 20 - 2 * INFO_CARD_RATE);
        assert_eq!(s.next_wakeup(t0 + INFO_WINDOW * 2), None);
        // A failure (e.g. 429) is retried after a back-off, a few times.
        let t1 = t0 + INFO_WINDOW * 3;
        s.finish("c00", Err(VerifyError::Transient), t1);
        assert_eq!(s.state("c00"), Some(&InfoState::Failed));
        assert!(s.take_wanted(t1).is_empty());
        assert_eq!(s.next_wakeup(t1), Some(t1 + INFO_RETRY[0]));
        // One that is due while the budget is gone wakes when there is some.
        let mut full = s.clone();
        let due = t1 + INFO_RETRY[0];
        while full.try_acquire(due) {}
        assert!(full.take_wanted(due).is_empty());
        assert_eq!(full.next_wakeup(due), Some(due + INFO_WINDOW));
        let mut t = t1;
        for d in INFO_RETRY {
            t += d;
            assert_eq!(s.take_wanted(t), vec!["c00"]);
            s.finish("c00", Err(VerifyError::Transient), t);
        }
        assert!(s.take_wanted(t + Duration::from_secs(3600)).is_empty());
        // A room event brings it back.
        s.invalidate("c00");
        assert_eq!(s.take_wanted(t), vec!["c00"]);
        s.finish("c00", Ok(info("c00", "bob")), t);
        assert!(s.info("c00").is_some());
    }
}
