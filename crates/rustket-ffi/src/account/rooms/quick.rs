//! What a person does in a notification, with no room open and mostly without
//! a session: `Account.quick_reply` and `Account.quick_read`.
//!
//! - Both ask the server first ([`Look`]), over the account's REST client. No
//!   session is started for them, so nothing here asks `lifecycle::may_start`.
//! - Each call has a bound. The actor decides once at its end: what it then
//!   answers as not sent never leaves later.
//! - A reply goes out readable or not at all: `outgoing::reply_next` decides,
//!   by the server's word on the room read for this very reply, and the word is
//!   looked at once more right before the request ([`Leave`]).
//! - A reply that was made is a message of its room like any other: stored
//!   before it leaves, sent by `spawn_send`, and from then on under the core's
//!   `send_queue`.
//! - A mark reaches over everything in the room, so nothing is marked when
//!   something came after what the notification showed, nor when the person
//!   marked the room unread. What the request after a message that went out by
//!   itself left (`rustket_core::unseen`) looks the same and is none of theirs.
//!
//! Nothing of the text, the ids or the names reaches a log line; the types that
//! carry them have no `Debug`.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use rocketchat::e2e::Zeroizing;
use rocketchat::models::{Message, Room, RoomType, Subscription};
use rocketchat::moment::Moment;
use rocketchat::{RcDate, RestClient};
use rustket_core::cache::outbox::persistable;
use rustket_core::compose;
use rustket_core::e2e::outgoing::{self, PlainNext, RoomSaid};
use rustket_core::open::{self, Opened};
use rustket_core::send_queue;
use rustket_core::timeline::WaitFor;
use rustket_core::unseen::{marks_unread, over};
use tokio::time::Instant;

use super::super::actor::{Actor, Done, Reply};
use super::super::cache::{self, unsent};
use super::super::{kept, lifecycle, session};
use super::{RoomCmd, RoomDone, SendHow, answer, is_catching_up, room_writable, spawn_send};
use super::{RoomsState, threads, unread};
use crate::FfiError;
use crate::account::{Account, Cmd};
use crate::dto::account::AccountPhase;
use crate::dto::push::{QuickNote, QuickRead, QuickReply};
use crate::dto::room_list::RoomKind;
use crate::dto::text::{MAX_ID_LEN, MAX_LABEL, label};
use crate::error::{ErrorInfo, Refusal, is_message_gone};

/// The least bound a call begins with; a reply's text goes into the message
/// field below it.
const LEAST: Duration = Duration::from_secs(2);
/// How long the server is asked before a reply is made or a room marked.
const LOOK: Duration = Duration::from_secs(4);
/// What a look leaves of the bound: for the disk and for the request.
const REST: Duration = Duration::from_millis(1500);
/// Texts kept for a message field that is not there yet.
const MAX_FIELDS: usize = 8;
/// The newest messages of a room read before it is marked.
const NEWEST: u32 = 25;

/// Whether the request of a message may leave, decided once by whoever is
/// first: the send's task or the actor at the bound's end.
pub(super) struct Leave {
    state: AtomicU8,
    said: RoomSaid,
}

impl Leave {
    const HERE: u8 = 0;
    const LEFT: u8 = 1;
    const STAYS: u8 = 2;

    fn new(said: RoomSaid) -> Arc<Self> {
        Arc::new(Self {
            state: AtomicU8::new(Self::HERE),
            said,
        })
    }

    fn settle(&self, to: u8) -> bool {
        (self.state)
            .compare_exchange(Self::HERE, to, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    /// Asked right before the request; `false`: nothing may leave.
    pub(super) fn leaves(&self) -> bool {
        self.said.lets_text_leave() && self.settle(Self::LEFT)
    }

    /// `true`: nothing of it left, and nothing will.
    fn stays(&self) -> bool {
        self.settle(Self::STAYS)
    }
}

/// What a reply answers, for a look that is still to be made: before its first
/// request the message must be found in the reply's room and thread.
#[derive(Clone, PartialEq, Eq)]
pub(in crate::account) struct Answers {
    pub(in crate::account) id: String,
    pub(in crate::account) sender: Option<String>,
}

impl Answers {
    fn is(&self, m: &Message, rid: &str, tmid: Option<&str>) -> bool {
        m.id == self.id
            && m.rid == rid
            && m.tmid.as_deref().filter(|t| !t.is_empty()) == tmid
            && m.hidden != Some(true)
            && self
                .sender
                .as_deref()
                .is_none_or(|s| m.u.username.as_deref() == Some(s))
    }

    /// Asks for the message; `Ok(false)`: it is not there.
    pub(super) async fn found(
        &self,
        rest: &RestClient,
        rid: &str,
        tmid: Option<&str>,
    ) -> rocketchat::Result<bool> {
        match rest.get_message(&self.id).await {
            Ok(m) => Ok(self.is(&m, rid, tmid)),
            Err(e) if is_message_gone(&e) => Ok(false),
            Err(e) => Err(e),
        }
    }
}

pub(crate) enum QuickCmd {
    Reply {
        note: QuickNote,
        text: Zeroizing<String>,
        within: Duration,
        reply: Reply<QuickReply>,
    },
    Read {
        note: QuickNote,
        within: Duration,
        reply: Reply<QuickRead>,
    },
    Offered {
        rid: String,
        within: Duration,
        reply: Reply<bool>,
    },
}

pub(crate) struct QuickDone {
    seq: u64,
    what: What,
}

enum What {
    /// The bound's end.
    Due,
    Looked(Box<Look>),
    /// Whether the reply's message is on the disk.
    Stored(bool),
    /// What the server says of the notification's messages, and what was known
    /// of the room when it was asked.
    Newer(Kept, Result<Shown, FfiError>),
    /// The request that marks the room unread again ended.
    Asked,
    Marked(Result<(), FfiError>),
}

/// What the server said before a reply.
struct Look {
    room: rocketchat::Result<(RoomSaid, Room)>,
    /// Read for a room the workspace does not know.
    sub: Option<Subscription>,
    found: rocketchat::Result<bool>,
}

/// Whether a mark may go out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Newer {
    /// Nothing came after what the notification showed.
    None,
    /// Something did, or it cannot be told, or the person marked it unread.
    Leave,
    /// Nothing came, and the room is marked unread: its last seen time (ms).
    Marked(i64),
}

/// What the server says of a notification's room.
#[derive(Debug, Clone, Copy)]
struct Shown {
    newer: Newer,
    /// The room is read there.
    read: bool,
    /// A system message that marks a room unread came later.
    notice: bool,
}

impl From<Newer> for Shown {
    fn from(newer: Newer) -> Self {
        Self {
            newer,
            read: false,
            notice: false,
        }
    }
}

/// What this process does to keep a room unread (`rustket_core::unseen`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Kept {
    /// The last seen time (ms) it is kept from.
    from: Option<i64>,
    /// The one a request of ours left.
    left: Option<i64>,
}

impl Kept {
    fn of(actor: &Actor, rid: &str) -> Self {
        Self {
            from: actor.ws.kept_unread_from(rid),
            left: actor.ws.left_unread_here(rid),
        }
    }
}

struct Job {
    seq: u64,
    note: QuickNote,
    due: Instant,
    kind: Kind,
}

enum Kind {
    Reply {
        text: Zeroizing<String>,
        step: Step,
        reply: Reply<QuickReply>,
    },
    Read {
        begun: bool,
        /// Its request; it goes with the call.
        mark: Option<Mark>,
        reply: Reply<QuickRead>,
    },
}

/// The task of a mark, which ends with this: once its call was answered,
/// nothing of it leaves any more.
struct Mark(tokio::task::AbortHandle);

impl Drop for Mark {
    fn drop(&mut self) {
        self.0.abort();
    }
}

enum Step {
    /// Waits for the account, its saved data or an earlier reply to the room.
    Parked,
    Looking,
    /// Its message was made.
    Made {
        id: String,
        leave: Option<Arc<Leave>>,
        stored: Option<bool>,
        /// It waits in the queue: only the disk is still to answer.
        waits: bool,
    },
}

/// A text for the message field of a room, once the account is there.
struct Field {
    user: String,
    rid: String,
    tmid: Option<String>,
    text: Zeroizing<String>,
}

/// `Account.reply_offered`, until the account's data was read.
struct Offer {
    seq: u64,
    rid: String,
    reply: Reply<bool>,
}

#[derive(Default)]
pub(super) struct Quick {
    next: u64,
    offers: Vec<Offer>,
    jobs: Vec<Job>,
    fields: Vec<Field>,
}

fn known_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID_LEN
}

fn checked(note: &QuickNote) -> Result<(), FfiError> {
    let ids = [&note.user_id, &note.room_id, &note.message_id];
    let all = ids.into_iter().chain(&note.thread_id);
    if all.into_iter().all(|id| known_id(id)) {
        Ok(())
    } else {
        Err(FfiError::invalid_argument("an id of the notification"))
    }
}

pub(super) fn handle(actor: &mut Actor, cmd: QuickCmd) {
    match cmd {
        QuickCmd::Reply {
            note,
            text,
            within,
            reply,
        } => {
            let kind = Kind::Reply {
                text,
                step: Step::Parked,
                reply,
            };
            begin(actor, note, within, kind);
        }
        QuickCmd::Read {
            note,
            within,
            reply,
        } => begin(
            actor,
            note,
            within,
            Kind::Read {
                begun: false,
                mark: None,
                reply,
            },
        ),
        QuickCmd::Offered { rid, within, reply } => {
            let seq = number(actor);
            actor.rooms.quick.offers.push(Offer { seq, rid, reply });
            // `pass` answers it, at once where nothing is still being read.
            wake_at(actor, seq, Instant::now() + within);
        }
    }
}

/// Whether a reply to `rid` may work, as far as the workspace knows.
fn offered(actor: &Actor, rid: &str) -> bool {
    if !actor.is_signed_in() {
        return !matches!(actor.phase, AccountPhase::SignedOut { .. });
    }
    // Its saved data is still being read.
    let Some(entry) = actor.ws.room(rid) else {
        return true;
    };
    !omnichannel(entry.room_type())
        && !outgoing::reply_refused(&actor.ws, rid)
        && room_writable(actor, rid).is_ok()
}

fn offer(actor: &mut Actor, o: Offer) {
    let offered = known_id(&o.rid) && offered(actor, &o.rid);
    answer(actor, o.reply, Ok(offered));
}

/// Whether the account, or what it saved, is still to be read.
fn still_read(actor: &Actor) -> bool {
    if actor.credentials.is_none() {
        return matches!(
            actor.phase,
            AccountPhase::Restoring | AccountPhase::WaitingForSecrets
        );
    }
    kept::is_reading(actor) || unsent::to_open(actor) || cache::is_opening(actor)
}

fn omnichannel(t: RoomType) -> bool {
    matches!(t, RoomType::Livechat | RoomType::Voip)
}

fn begin(actor: &mut Actor, note: QuickNote, within: Duration, kind: Kind) {
    let seq = number(actor);
    let due = Instant::now() + within;
    let refused = checked(&note).err();
    actor.rooms.quick.jobs.push(Job {
        seq,
        note,
        due,
        kind,
    });
    if let Some(e) = refused {
        return give_up(actor, seq, &e);
    }
    if within < LEAST {
        return self::due(actor, seq);
    }
    wake_at(actor, seq, due);
}

fn number(actor: &mut Actor) -> u64 {
    actor.rooms.quick.next += 1;
    actor.rooms.quick.next
}

fn wake_at(actor: &Actor, seq: u64, due: Instant) {
    // Not one of the actor's timers: a suspension ends those.
    let tx = actor.done_tx.clone();
    tokio::spawn(async move {
        tokio::time::sleep_until(due).await;
        let what = What::Due;
        let _ = tx.send(Done::Room(RoomDone::Quick(QuickDone { seq, what })));
    });
}

fn job(actor: &mut Actor, seq: u64) -> Option<&mut Job> {
    actor.rooms.quick.jobs.iter_mut().find(|j| j.seq == seq)
}

fn take(actor: &mut Actor, seq: u64) -> Option<Job> {
    let jobs = &mut actor.rooms.quick.jobs;
    let at = jobs.iter().position(|j| j.seq == seq)?;
    Some(jobs.remove(at))
}

/// Ends a reply.
fn replied(actor: &mut Actor, seq: u64, how: QuickReply) {
    if let Some(Job {
        kind: Kind::Reply { reply, .. },
        ..
    }) = take(actor, seq)
    {
        tracing::debug!(server = %actor.sid, how = how.name(), "a reply from a notification");
        answer(actor, reply, Ok(how));
    }
}

/// Ends a mark.
fn read(actor: &mut Actor, seq: u64, how: QuickRead) {
    if let Some(Job {
        kind: Kind::Read { reply, .. },
        ..
    }) = take(actor, seq)
    {
        tracing::debug!(server = %actor.sid, how = how.name(), "a mark from a notification");
        answer(actor, reply, Ok(how));
    }
}

/// Ends either with `e`: nothing was sent, nothing marked.
fn give_up(actor: &mut Actor, seq: u64, e: &FfiError) {
    let error = ErrorInfo::from(e);
    match job(actor, seq).map(|j| &j.kind) {
        Some(Kind::Reply { .. }) => replied(actor, seq, QuickReply::NotSent { error }),
        Some(Kind::Read { mark, .. }) => {
            if mark.is_some()
                && let Some(note) = job(actor, seq).map(|j| j.note.clone())
                && note.thread_id.is_none()
            {
                actor.ws.reading_failed(&note.room_id);
            }
            read(actor, seq, QuickRead::Failed { error });
        }
        None => {}
    }
}

/// Ends a reply that was not made: its text goes into the message field of its
/// room or thread, behind what is there; `NotSent` with `e` where the account
/// has no such room.
fn into_field(actor: &mut Actor, seq: u64, e: &FfiError) {
    let Some(Job {
        note,
        kind: Kind::Reply { text, .. },
        ..
    }) = job(actor, seq)
    else {
        return;
    };
    let (rid, tmid) = (note.room_id.clone(), note.thread_id.clone());
    let text = text.clone();
    if actor.ws.subscription(&rid).is_none() || room_writable(actor, &rid).is_err() {
        return give_up(actor, seq, e);
    }
    add_draft(actor, &rid, tmid.as_deref(), &text);
    replied(actor, seq, QuickReply::InField);
}

/// Ends a reply that did not begin in its time: nothing was asked for it.
fn too_late(actor: &mut Actor, seq: u64) {
    let Some(Job {
        note,
        kind: Kind::Reply { text, .. },
        ..
    }) = job(actor, seq)
    else {
        return;
    };
    let (note, text) = (note.clone(), text.clone());
    match ready(actor, &note.user_id) {
        Ready::No(e) => give_up(actor, seq, &e),
        Ready::Yes(_) => match refuses(actor, &note, &text) {
            Err(why) => refuse(actor, seq, why),
            Ok(()) => into_field(actor, seq, &FfiError::Timeout),
        },
        Ready::Wait => {
            let fields = &mut actor.rooms.quick.fields;
            let kept = fields.len() < MAX_FIELDS;
            if kept {
                fields.push(Field {
                    user: note.user_id,
                    rid: note.room_id,
                    tmid: note.thread_id,
                    text,
                });
            }
            // The secrets may stay closed for longer than the process lives.
            if kept && !matches!(actor.phase, AccountPhase::WaitingForSecrets) {
                replied(actor, seq, QuickReply::InField);
            } else {
                give_up(actor, seq, &FfiError::Timeout);
            }
        }
    }
}

fn add_draft(actor: &mut Actor, rid: &str, tmid: Option<&str>, text: &str) {
    let draft = match actor.ws.draft(rid, tmid) {
        Some(d) if !d.trim().is_empty() => Zeroizing::new(format!("{d}\n{text}")),
        _ => Zeroizing::new(text.to_owned()),
    };
    actor.ws.set_draft(rid, tmid, &draft);
}

/// Whether a call for `user` may begin.
enum Ready {
    Yes(RestClient),
    Wait,
    No(FfiError),
}

fn ready(actor: &mut Actor, user: &str) -> Ready {
    let reading = still_read(actor);
    let Some(credentials) = actor.credentials.clone() else {
        return if reading {
            Ready::Wait
        } else {
            Ready::No(FfiError::NotSignedIn)
        };
    };
    // The notification is of the user it was shown for.
    if credentials.user_id != user {
        return Ready::No(FfiError::NotSignedIn);
    }
    if reading {
        return Ready::Wait;
    }
    if let Err(e) = actor.check_cleartext() {
        return Ready::No(e);
    }
    if let Some(rest) = actor.rest.clone() {
        return Ready::Yes(rest);
    }
    match session::client(actor) {
        Ok(rest) => {
            rest.set_credentials(Some(credentials));
            actor.rest = Some(rest.clone());
            Ready::Yes(rest)
        }
        Err(e) => Ready::No(e),
    }
}

/// Before the queue's pass and the offline cache's: begins what can begin, so
/// that a message made here is written with the batch.
pub(in crate::account) fn pass(actor: &mut Actor) {
    fields(actor);
    if !actor.rooms.quick.offers.is_empty() && !still_read(actor) {
        for o in std::mem::take(&mut actor.rooms.quick.offers) {
            offer(actor, o);
        }
    }
    if actor.rooms.quick.jobs.is_empty() {
        return;
    }
    let seqs: Vec<u64> = actor.rooms.quick.jobs.iter().map(|j| j.seq).collect();
    for seq in seqs {
        let jobs = &actor.rooms.quick.jobs;
        let Some(at) = jobs.iter().position(|j| j.seq == seq) else {
            continue;
        };
        let j = &jobs[at];
        match &j.kind {
            Kind::Reply {
                step: Step::Parked, ..
            } => {
                // One reply of a room after the other.
                let earlier = jobs[..at].iter().any(|o| {
                    matches!(o.kind, Kind::Reply { .. }) && o.note.room_id == j.note.room_id
                });
                if earlier {
                    continue;
                }
            }
            Kind::Reply {
                step: Step::Made { id, .. },
                ..
            } => {
                // The server's copy came, or its room went (one the person
                // discarded ended in `ended`).
                if actor.ws.outbox_item(id).is_none() {
                    let id = id.clone();
                    let how = if actor.ws.subscription(&j.note.room_id).is_some() {
                        QuickReply::Sent { id }
                    } else {
                        QuickReply::Unsure { id }
                    };
                    replied(actor, seq, how);
                }
                continue;
            }
            Kind::Read { begun: false, .. } => {}
            Kind::Reply { .. } | Kind::Read { .. } => continue,
        }
        let (user, reads) = (j.note.user_id.clone(), matches!(j.kind, Kind::Read { .. }));
        match ready(actor, &user) {
            Ready::Wait => {}
            Ready::No(e) => give_up(actor, seq, &e),
            Ready::Yes(rest) if reads => look_newer(actor, seq, rest),
            Ready::Yes(rest) => begin_reply(actor, seq, rest),
        }
    }
}

/// The account is not ready any more: the look is made again when it is.
fn park(actor: &mut Actor, seq: u64) {
    match job(actor, seq).map(|j| &mut j.kind) {
        Some(Kind::Reply { step, .. }) => *step = Step::Parked,
        Some(Kind::Read { begun, .. }) => *begun = false,
        None => {}
    }
}

/// Texts of calls that ended before the account was there.
fn fields(actor: &mut Actor) {
    if actor.rooms.quick.fields.is_empty() {
        return;
    }
    for f in std::mem::take(&mut actor.rooms.quick.fields) {
        match ready(actor, &f.user) {
            Ready::Wait => actor.rooms.quick.fields.push(f),
            Ready::No(_) => {}
            Ready::Yes(_) if actor.ws.subscription(&f.rid).is_some() => {
                add_draft(actor, &f.rid, f.tmid.as_deref(), &f.text);
            }
            // The saved data may not name the room yet.
            Ready::Yes(_) if !is_live(actor) => actor.rooms.quick.fields.push(f),
            Ready::Yes(_) => {}
        }
    }
}

/// How long a look may take for a call that ends at `due`; `None`: too late.
fn look_for(due: Instant) -> Option<Duration> {
    let left = due.saturating_duration_since(Instant::now());
    left.checked_sub(REST).map(|l| l.min(LOOK))
}

// --- a reply ------------------------------------------------------------------

/// The refusals this device knows, in the order of `rooms::send`; `Err` with
/// `true`: the text goes into the message field.
fn refuses(actor: &Actor, note: &QuickNote, text: &str) -> Result<(), (FfiError, bool)> {
    let typed = compose::typed(text);
    if typed.is_empty() {
        return Err((FfiError::invalid_argument("the message is empty"), false));
    }
    let rid = note.room_id.as_str();
    if let Some(entry) = actor.ws.room(rid) {
        if omnichannel(entry.room_type()) {
            let refusal = Refusal::RoomNotWritable;
            return Err((FfiError::Refused { refusal }, false));
        }
        if actor.ws.subscription(rid).is_some() {
            room_writable(actor, rid).map_err(|e| (e, false))?;
        }
        if let Some(tmid) = note.thread_id.as_deref() {
            threads::accepts_reply(actor, rid, tmid).map_err(|e| (e, false))?;
        }
    }
    if compose::parse_slash(&typed).is_some() {
        return Err((super::command_refused(), true));
    }
    let max = actor.ws.settings().max_message_size();
    if compose::quoting_text(text, &[], max).is_err() {
        let max = u32::try_from(max).unwrap_or(u32::MAX);
        return Err((FfiError::MessageTooLong { max }, true));
    }
    if outgoing::reply_refused(&actor.ws, rid) {
        return Err((FfiError::EncryptionRequired, true));
    }
    Ok(())
}

fn refuse(actor: &mut Actor, seq: u64, (e, field): (FfiError, bool)) {
    if field {
        into_field(actor, seq, &e);
    } else {
        give_up(actor, seq, &e);
    }
}

fn answers(note: &QuickNote) -> Answers {
    Answers {
        id: note.message_id.clone(),
        sender: note.sender_username.clone(),
    }
}

/// The rooms are followed: a decision needs no look.
fn is_live(actor: &Actor) -> bool {
    actor.ws.rooms_are_live() && !is_catching_up(actor)
}

fn begin_reply(actor: &mut Actor, seq: u64, rest: RestClient) {
    let Some(Job {
        note,
        due,
        kind: Kind::Reply { text, .. },
        ..
    }) = job(actor, seq)
    else {
        return;
    };
    let (note, due, text) = (note.clone(), *due, text.clone());
    if let Err(why) = refuses(actor, &note, &text) {
        return refuse(actor, seq, why);
    }
    let (rid, tmid) = (note.room_id.clone(), note.thread_id.clone());
    if is_live(actor) && holds(actor, &note) {
        let now = RoomSaid::of(&Room::default(), Moment::now());
        if outgoing::reply_next(&mut actor.ws, &rid, None, true) == Some(PlainNext::Go) {
            return make(actor, seq, rest, Some(now));
        }
    }
    let Some(wait) = look_for(due) else {
        return into_field(actor, seq, &FfiError::Timeout);
    };
    if let Some(Job {
        kind: Kind::Reply { step, .. },
        ..
    }) = job(actor, seq)
    {
        *step = Step::Looking;
    }
    if lifecycle::is_suspended(actor) {
        // The network may have changed unseen since.
        session::renew_rest(actor);
    }
    let unknown = actor.ws.subscription(&rid).is_none();
    let answers = answers(&note);
    let tx = actor.done_tx.clone();
    tokio::spawn(async move {
        let asked = Moment::now();
        let until = Instant::now() + wait;
        let late = |what| Err(rocketchat::Error::Timeout(what));
        let room = async {
            let r = tokio::time::timeout_at(until, rest.rooms_info(&rid)).await;
            r.unwrap_or_else(|_| late("rooms.info"))
                .map(|r| (RoomSaid::of(&r, asked), r))
        };
        let sub = async {
            if !unknown {
                return None;
            }
            let r = tokio::time::timeout_at(until, rest.subscriptions_get_one(&rid)).await;
            r.ok()?.ok().filter(|s| s.rid == rid)
        };
        let found = async {
            let r = answers.found(&rest, &rid, tmid.as_deref());
            let r = tokio::time::timeout_at(until, r).await;
            r.unwrap_or_else(|_| Err(rocketchat::Error::Timeout("chat.getMessage")))
        };
        let (room, sub, found) = tokio::join!(room, sub, found);
        let what = What::Looked(Box::new(Look { room, sub, found }));
        let _ = tx.send(Done::Room(RoomDone::Quick(QuickDone { seq, what })));
    });
}

/// Whether the workspace holds the message the notification showed, where it
/// said it is.
fn holds(actor: &Actor, note: &QuickNote) -> bool {
    let id = note.message_id.as_str();
    let tmid = note.thread_id.as_deref();
    let room = actor.ws.timeline(&note.room_id).and_then(|t| t.get(id));
    let item = room.or_else(|| actor.ws.thread(tmid?)?.get(id));
    item.is_some_and(|i| answers(note).is(&i.message, &note.room_id, tmid))
}

/// Whether `room` is the one the notification named.
fn is_room(note: &QuickNote, room: &Room) -> bool {
    let kind = match room.t {
        RoomType::Channel => RoomKind::Channel,
        RoomType::Private => RoomKind::Private,
        RoomType::Direct => RoomKind::Direct,
        RoomType::Livechat | RoomType::Voip => RoomKind::Omnichannel,
        _ => return false,
    };
    let name = room.name.as_deref().map(|n| label(n, MAX_LABEL));
    room.id == note.room_id
        && note.room_kind.is_none_or(|k| k == kind)
        && (note.room_name.is_none() || note.room_name == name)
}

/// Whether the request brought no word of the server: a failure in passing, or
/// a 401 that is not Rocket.Chat's own (a gateway's page says nothing of the
/// sign-in).
fn no_word(e: &rocketchat::Error) -> bool {
    e.is_passing() || is_a_gateways(e)
}

fn is_a_gateways(e: &rocketchat::Error) -> bool {
    e.is_unauthorized() && !e.is_not_logged_in()
}

/// `e` for the host: only the server's own word says that the sign-in is over.
fn told(e: &rocketchat::Error) -> FfiError {
    if is_a_gateways(e) {
        FfiError::NotConnected
    } else {
        FfiError::of_action(e)
    }
}

fn looked(actor: &mut Actor, seq: u64, look: Look) {
    let Some(Job {
        note,
        kind:
            Kind::Reply {
                step: Step::Looking,
                text,
                ..
            },
        ..
    }) = job(actor, seq)
    else {
        return;
    };
    let (note, text) = (note.clone(), text.clone());
    let rid = note.room_id.clone();
    let user = note.user_id.clone();
    let rest = match ready(actor, &user) {
        Ready::Yes(rest) => rest,
        Ready::Wait => return park(actor, seq),
        Ready::No(e) => return give_up(actor, seq, &e),
    };
    let gone = FfiError::Refused {
        refusal: Refusal::MessageGone,
    };
    let Look { room, sub, found } = look;
    // The sign-in is over, and the message fields go with it.
    let errors = [room.as_ref().err(), found.as_ref().err()];
    if let Some(e) = errors.into_iter().flatten().find(|e| e.is_not_logged_in()) {
        return give_up(actor, seq, &told(e));
    }
    let mut said = None;
    let mut passing = None;
    match room {
        Ok((word, room)) => {
            let named = is_room(&note, &room);
            let served = omnichannel(room.t);
            // A room the person is not in is not taken in. Before the name and
            // the kind are compared: the text of a room that is encrypted by
            // now stays off the disk also in the message field.
            let encrypted = room.encrypted == Some(true);
            let member = sub.is_some() || actor.ws.subscription(&rid).is_some();
            let taken = room.id == rid && !served && member;
            if taken && (encrypted || !is_live(actor) || actor.ws.room(&rid).is_none()) {
                open::apply(&mut actor.ws, Opened { room, sub });
            }
            if !named {
                return into_field(actor, seq, &gone);
            }
            if served {
                let refusal = Refusal::RoomNotWritable;
                return give_up(actor, seq, &FfiError::Refused { refusal });
            }
            said = Some(word);
        }
        Err(e) if no_word(&e) => passing = Some(e),
        Err(e) => return into_field(actor, seq, &FfiError::of_action(&e)),
    }
    match found {
        Ok(true) => {}
        Ok(false) => return into_field(actor, seq, &gone),
        Err(e) if no_word(&e) => passing = passing.or(Some(e)),
        Err(e) => return into_field(actor, seq, &FfiError::of_action(&e)),
    }
    // Read again: the room may be known only now.
    if let Err(why) = refuses(actor, &note, &text) {
        return refuse(actor, seq, why);
    }
    if actor.ws.subscription(&rid).is_none() {
        let e = passing.map_or(FfiError::UnknownRoom, |e| told(&e));
        return give_up(actor, seq, &e);
    }
    match outgoing::reply_next(&mut actor.ws, &rid, said, false) {
        None => into_field(actor, seq, &FfiError::EncryptionRequired),
        Some(PlainNext::Go) if passing.is_none() => make(actor, seq, rest, said),
        // The server could not be asked: as written without a connection,
        // where the workspace knows the room.
        Some(_) if outgoing::room_known(&actor.ws, &rid) => make(actor, seq, rest, None),
        Some(_) => into_field(actor, seq, &FfiError::NotConnected),
    }
}

/// Makes the reply's message. `said`: the word it leaves on now; without one
/// it waits, and what it answers is looked for before it goes.
fn make(actor: &mut Actor, seq: u64, rest: RestClient, said: Option<RoomSaid>) {
    let Some(Job {
        note,
        kind: Kind::Reply { text, .. },
        ..
    }) = job(actor, seq)
    else {
        return;
    };
    let (note, typed) = (note.clone(), text.clone());
    let max = actor.ws.settings().max_message_size();
    let Ok(text) = compose::quoting_text(&typed, &[], max) else {
        return into_field(actor, seq, &FfiError::invalid_argument("the text"));
    };
    let (rid, tmid) = (note.room_id.as_str(), note.thread_id.as_deref());
    let mut m = actor.ws.new_local_message(rid, &text, tmid, false);
    if m.u.id.is_empty() {
        // The saved data did not say who this is.
        m.u.id.clone_from(&note.user_id);
    }
    let id = m.id.clone();
    let gate = unsent::gate(actor);
    let stored = unsent::stored(actor, &id);
    let going = &actor.rooms.sends.going;
    // The order of the room holds, but nothing sends it behind the other by
    // itself without a connection: the word would be old by then.
    let ahead = send_queue::ahead_of(&actor.ws, &m, |id| going.contains_key(id));
    actor.ws.add_pending(m.clone());
    let leave = said.filter(|_| ahead.is_none()).map(Leave::new);
    if let Some(leave) = &leave {
        spawn_send(
            actor,
            rest,
            &m,
            SendHow::Plain,
            false,
            gate,
            Some(leave.clone()),
        );
    } else {
        if said.is_none() {
            actor.rooms.sends.looks.insert(id.clone(), answers(&note));
        }
        let why = ahead.map_or(WaitFor::Connection, |_| WaitFor::InFlight);
        actor.ws.mark_pending_waiting(rid, tmid, &id, why);
    }
    if let Some(Job {
        kind: Kind::Reply { step, .. },
        ..
    }) = job(actor, seq)
    {
        *step = Step::Made {
            id,
            waits: leave.is_none(),
            leave,
            stored: None,
        };
    }
    let tx = actor.done_tx.clone();
    tokio::spawn(async move {
        let what = What::Stored(stored.await.unwrap_or(false));
        let _ = tx.send(Done::Room(RoomDone::Quick(QuickDone { seq, what })));
    });
}

/// How the send of message `id` ended, once its row shows it.
pub(super) enum Ended {
    Sent,
    /// The person discarded it; the server may have it.
    Discarded,
    /// It waits in the queue.
    Waits,
    /// It is left to the person. `signed_out`: the server's own word that the
    /// sign-in is over.
    Refused {
        error: ErrorInfo,
        signed_out: bool,
    },
}

/// The send of message `id` ended.
pub(super) fn ended(actor: &mut Actor, id: &str, how: Ended) {
    let mut jobs = actor.rooms.quick.jobs.iter_mut();
    let made = jobs.find_map(|j| match &mut j.kind {
        Kind::Reply {
            step: Step::Made { id: i, waits, .. },
            ..
        } if i == id => Some((j.seq, waits)),
        _ => None,
    });
    let Some((seq, waits)) = made else {
        return;
    };
    let id = id.to_owned();
    match how {
        Ended::Sent => replied(actor, seq, QuickReply::Sent { id }),
        Ended::Discarded => replied(actor, seq, QuickReply::Unsure { id }),
        Ended::Refused { error, signed_out } => {
            let how = if signed_out {
                QuickReply::NotSent { error }
            } else {
                QuickReply::Refused { id, error }
            };
            replied(actor, seq, how);
        }
        Ended::Waits => {
            *waits = true;
            kept_if_stored(actor, seq, false);
        }
    }
}

/// Ends a reply whose message waits, or whose time is over (`now`), by what is
/// known of the disk: only one that stands there outlives the process. One
/// whose request left without an answer may have arrived.
fn kept_if_stored(actor: &mut Actor, seq: u64, now: bool) {
    let step = match job(actor, seq).map(|j| &j.kind) {
        Some(Kind::Reply { step, .. }) => step,
        _ => return,
    };
    let Step::Made {
        id, stored, waits, ..
    } = step
    else {
        return;
    };
    let (id, stored, waits) = (id.clone(), *stored, *waits);
    if !waits || actor.rooms.sends.unsure(&id) {
        return replied(actor, seq, QuickReply::Unsure { id });
    }
    let ws = &actor.ws;
    let stays = ws
        .outbox_item(&id)
        .is_some_and(|i| persistable(ws, &i.message, true));
    match stored {
        Some(true) if stays => replied(actor, seq, QuickReply::Kept { id }),
        None if !now => {}
        _ => replied(actor, seq, QuickReply::Unsure { id }),
    }
}

// --- a mark -------------------------------------------------------------------

fn look_newer(actor: &mut Actor, seq: u64, rest: RestClient) {
    let Some(j) = job(actor, seq) else { return };
    let (note, due) = (j.note.clone(), j.due);
    let Some(wait) = look_for(due) else {
        return give_up(actor, seq, &FfiError::Timeout);
    };
    if let Some(Job {
        kind: Kind::Read { begun, .. },
        ..
    }) = job(actor, seq)
    {
        *begun = true;
    }
    if lifecycle::is_suspended(actor) {
        session::renew_rest(actor);
    }
    let kept = Kept::of(actor, &note.room_id);
    let tx = actor.done_tx.clone();
    tokio::spawn(async move {
        let asked = tokio::time::timeout(wait, looked_newer(&rest, &note, kept.from)).await;
        let what = What::Newer(kept, asked.unwrap_or(Err(FfiError::Timeout)));
        let _ = tx.send(Done::Room(RoomDone::Quick(QuickDone { seq, what })));
    });
}

async fn looked_newer(
    rest: &RestClient,
    note: &QuickNote,
    kept: Option<i64>,
) -> Result<Shown, FfiError> {
    match newer(rest, note, kept).await {
        Err(e) if is_message_gone(&e) => Ok(Newer::Leave.into()),
        r => r.map_err(|e| told(&e)),
    }
}

/// Whether something came after the notification's last message, by the
/// server's clock alone. `kept`: the last seen time (ms) the room is kept unread
/// from here, which counts where the server has it as read.
async fn newer(
    rest: &RestClient,
    note: &QuickNote,
    kept: Option<i64>,
) -> rocketchat::Result<Shown> {
    let rid = note.room_id.as_str();
    if let Some(tmid) = note.thread_id.as_deref() {
        let (shown, parent) =
            tokio::try_join!(rest.get_message(&note.message_id), rest.get_message(tmid))?;
        let there = shown.rid == rid && parent.rid == rid && shown.tmid.as_deref() == Some(tmid);
        let last = parent.tlm.map(|t| t.timestamp_millis());
        let at = shown.ts.map(|t| t.timestamp_millis());
        // Whose the newest reply is the parent does not say.
        return Ok(match (last, at) {
            (Some(last), Some(at)) if there && last <= at => Newer::None.into(),
            _ => Newer::Leave.into(),
        });
    }
    let (shown, sub, page) = tokio::try_join!(
        rest.get_message(&note.message_id),
        rest.subscriptions_get_one(rid),
        rest.load_history(rid, None, NEWEST, None),
    )?;
    let Some(at) = shown.ts.map(|t| t.timestamp_millis()) else {
        return Ok(Newer::Leave.into());
    };
    // A thread's reply shown as the room's: the push did not name the thread.
    let in_thread =
        shown.tmid.as_deref().is_some_and(|t| !t.is_empty()) && shown.tshow != Some(true);
    if shown.rid != rid || sub.rid != rid || in_thread {
        return Ok(Newer::Leave.into());
    }
    let after = |m: &&Message| m.ts.is_none_or(|t| t.timestamp_millis() > at);
    let others = |m: &Message| m.u.id != note.user_id && m.hidden != Some(true);
    let theirs = |m: &Message| others(m) && !m.is_system();
    let notice = |m: &Message| others(m) && m.is_system() && marks_unread(m);
    let read = !sub.alert && sub.unread == 0;
    let found = |newer| Shown {
        newer,
        read,
        notice: page.messages.iter().filter(after).any(notice),
    };
    let whole = page.raw_len < NEWEST as usize
        || page
            .raw_oldest_ts
            .is_some_and(|t| t.timestamp_millis() <= at);
    if !whole || page.dropped + page.refused > 0 || page.messages.iter().filter(after).any(theirs) {
        return Ok(found(Newer::Leave));
    }
    // "Mark unread" leaves the last reading a millisecond before the message it
    // was asked from (`setAsUnreadByRoomIdAndUserId`), on any device.
    let ls = if read {
        kept
    } else {
        sub.ls.map(|t| t.timestamp_millis())
    };
    let Some(first) = ls.map(|ls| ls + 1) else {
        return Ok(found(Newer::None));
    };
    let is_first = |m: &Message| m.ts.is_some_and(|t| t.timestamp_millis() == first);
    if first == at || page.messages.iter().any(is_first) {
        return Ok(found(Newer::Marked(first - 1)));
    }
    let covered = page
        .raw_oldest_ts
        .is_some_and(|t| t.timestamp_millis() <= first);
    if !covered && page.raw_len >= NEWEST as usize {
        let at_first = rest.load_history(rid, RcDate::from_millis(first), 3, None);
        if at_first.await?.messages.iter().any(is_first) {
            return Ok(found(Newer::Marked(first - 1)));
        }
    }
    Ok(found(Newer::None))
}

/// Whether a mark may go out over what the server said. A room that is kept
/// unread, or was, is judged also by the system messages that mark one unread.
fn may_mark(shown: &Shown, kept: Kept) -> bool {
    let ours = kept.from.is_some() || kept.left.is_some();
    let free = match shown.newer {
        Newer::None => true,
        Newer::Leave => false,
        Newer::Marked(at) => kept.left == Some(at),
    };
    free && !(ours && shown.notice)
}

fn told_newer(actor: &mut Actor, seq: u64, before: Kept, result: Result<Shown, FfiError>) {
    let Some(j) = job(actor, seq) else { return };
    let note = j.note.clone();
    let shown = match result {
        Ok(shown) => shown,
        Err(e) => return give_up(actor, seq, &e),
    };
    let kept = Kept::of(actor, &note.room_id);
    // Read by a message that goes out by itself: the room is marked unread again
    // after it.
    let as_read = shown.read && before.from.is_none();
    let again = as_read && kept != before;
    if as_read && !again {
        return read(actor, seq, QuickRead::Read);
    }
    let judged = Kept {
        from: before.from.or(kept.from),
        ..kept
    };
    if !again && !may_mark(&shown, judged) {
        return read(actor, seq, QuickRead::LeftUnread);
    }
    let rest = match ready(actor, &note.user_id) {
        Ready::Yes(rest) => rest,
        Ready::Wait => return park(actor, seq),
        Ready::No(e) => return give_up(actor, seq, &e),
    };
    if again {
        return look_newer(actor, seq, rest);
    }
    let rid = note.room_id.clone();
    let mut place = None;
    if note.thread_id.is_none() {
        let by_hand = |o: &super::OpenRoom| o.handles.values().any(|h| h.left.is_some());
        if unread::on_its_way(&mut actor.rooms.turns, &rid)
            || actor.rooms.rooms.get(&rid).is_some_and(by_hand)
        {
            return read(actor, seq, QuickRead::LeftUnread);
        }
        // Behind the request that marks the room unread again, if that has left:
        // it would undo this one. That may take long, so it is looked again, and
        // the room is kept unread until then.
        if let Some(end) = actor.ws.stop_asking(&rid) {
            let tx = actor.done_tx.clone();
            tokio::spawn(async move {
                over(Some(end)).await;
                let what = What::Asked;
                let _ = tx.send(Done::Room(RoomDone::Quick(QuickDone { seq, what })));
            });
            return;
        }
        // A "mark unread" from now on goes after it.
        place = Some(unread::read_place(actor, &rid));
    }
    // Beside a mark of the open room or thread, never behind it: it would
    // leave after this call and cover what came meanwhile.
    let tx = actor.done_tx.clone();
    let task = tokio::spawn(async move {
        let marked = match note.thread_id.as_deref() {
            Some(tmid) => rest.read_thread(tmid).await,
            None => rest.subscriptions_read_with(&rid, false).await,
        };
        let what = What::Marked(marked.map_err(|e| told(&e)));
        drop(place);
        let _ = tx.send(Done::Room(RoomDone::Quick(QuickDone { seq, what })));
    });
    let mine = Mark(task.abort_handle());
    if let Some(Job {
        kind: Kind::Read { mark, .. },
        ..
    }) = job(actor, seq)
    {
        *mark = Some(mine);
    }
}

// --- the ends -----------------------------------------------------------------

pub(super) fn done(actor: &mut Actor, QuickDone { seq, what }: QuickDone) {
    match what {
        What::Due => due(actor, seq),
        What::Looked(look) => looked(actor, seq, *look),
        What::Newer(kept, r) => told_newer(actor, seq, kept, r),
        // The batch's pass looks again.
        What::Asked => park(actor, seq),
        What::Marked(Ok(())) => read(actor, seq, QuickRead::Read),
        What::Marked(Err(e)) => give_up(actor, seq, &e),
        What::Stored(there) => {
            if let Some(Job {
                kind:
                    Kind::Reply {
                        step: Step::Made { stored, waits, .. },
                        ..
                    },
                ..
            }) = job(actor, seq)
            {
                *stored = Some(there);
                if *waits {
                    kept_if_stored(actor, seq, false);
                }
            }
        }
    }
}

/// The bound is over: decided now, once.
fn due(actor: &mut Actor, seq: u64) {
    let offers = &mut actor.rooms.quick.offers;
    if let Some(at) = offers.iter().position(|o| o.seq == seq) {
        let o = offers.remove(at);
        return offer(actor, o);
    }
    let Some(j) = job(actor, seq) else { return };
    let note = j.note.clone();
    let Kind::Reply { step, .. } = &j.kind else {
        return give_up(actor, seq, &FfiError::Timeout);
    };
    match step {
        Step::Parked => too_late(actor, seq),
        Step::Looking => into_field(actor, seq, &FfiError::Timeout),
        Step::Made { id, leave, .. } => {
            let (id, leave) = (id.clone(), leave.clone());
            // What did not leave yet does not leave on this word any more.
            if leave.is_some_and(|l| l.stays()) {
                actor.rooms.sends.going.remove(&id);
                let tmid = note.thread_id.as_deref();
                let why = WaitFor::Connection;
                (actor.ws).mark_pending_waiting(&note.room_id, tmid, &id, why);
                if let Some(Kind::Reply {
                    step: Step::Made { waits, .. },
                    ..
                }) = job(actor, seq).map(|j| &mut j.kind)
                {
                    *waits = true;
                }
            }
            kept_if_stored(actor, seq, true);
        }
    }
}

/// The workspace goes: a call that only waited for the account goes on waiting
/// (a restored account's sign-in replaces it too), the others end.
pub(super) fn workspace_replaced(actor: &mut Actor) {
    let waits = |k: &Kind| {
        matches!(
            k,
            Kind::Reply {
                step: Step::Parked,
                ..
            } | Kind::Read { begun: false, .. }
        )
    };
    let jobs = actor.rooms.quick.jobs.iter().filter(|j| !waits(&j.kind));
    for seq in jobs.map(|j| j.seq).collect::<Vec<_>>() {
        let made = match job(actor, seq).map(|j| &j.kind) {
            Some(Kind::Reply {
                step: Step::Made { id, leave, .. },
                ..
            }) if leave.as_ref().is_some_and(|l| !l.stays()) => Some(id.clone()),
            _ => None,
        };
        match made {
            // It is on its way, and nobody hears how it ends.
            Some(id) => replied(actor, seq, QuickReply::Unsure { id }),
            None => give_up(actor, seq, &FfiError::NotSignedIn),
        }
    }
}

/// What the message with this id answers, when that is still to be looked for.
pub(in crate::account) fn answers_of<'a>(rooms: &'a RoomsState, id: &str) -> Option<&'a Answers> {
    rooms.sends.looks.get(id)
}

#[uniffi::export]
impl Account {
    /// Sends `text`, typed into a notification of this account, to the room or
    /// thread of `note` (made of the push's `PushNote` and the last message the
    /// notification shows). Works while the app is suspended and in a process
    /// a push started; no session begins. Answers within `within_ms` and a
    /// moment (never waits longer for the server or the disk), then once and
    /// for all: what it says was not sent never goes out later. Under 2 s it
    /// asks nobody and puts the text into the message field (`InField`).
    ///
    /// The server is asked first, for at most 4 s, whether the room is still
    /// not encrypted and whether `note`'s message is in it (from the sender and
    /// in the room the push named: anybody who holds the device token can write
    /// a push). A reply goes out readable or not at all, never into an
    /// encrypted room. A cancelled call stops only the wait.
    pub async fn quick_reply(
        &self,
        note: QuickNote,
        text: String,
        within_ms: u32,
    ) -> Result<QuickReply, FfiError> {
        let text = Zeroizing::new(text);
        let within = Duration::from_millis(within_ms.into());
        self.ask(|reply| {
            Cmd::Room(RoomCmd::Quick(QuickCmd::Reply {
                note,
                text,
                within,
                reply,
            }))
        })
        .await
    }

    /// Marks the room of `note` as read (its unread threads stay), or its
    /// thread, within `within_ms`; `note.message_id` is the last message the
    /// notification shows, one of the person's own included. Nothing is marked
    /// when something came after that message, or when the person marked the
    /// room unread (`LeftUnread`; what the core itself left unread after a
    /// message that went out by itself is marked); a message that comes between the look and
    /// the mark is still covered by it. Nothing is tried again later, and once
    /// this answered no request leaves any more.
    pub async fn quick_read(&self, note: QuickNote, within_ms: u32) -> Result<QuickRead, FfiError> {
        let within = Duration::from_millis(within_ms.into());
        self.ask(|reply| {
            Cmd::Room(RoomCmd::Quick(QuickCmd::Read {
                note,
                within,
                reply,
            }))
        })
        .await
    }

    /// Whether a notification of room `room_id` offers a reply, as far as the
    /// phone knows: not in an encrypted room, one the person cannot write to,
    /// an omnichannel room, or when nobody is signed in. True for a room that
    /// is not known: `quick_reply` asks the server. After a start it answers
    /// once the account and its saved data were read, or after `within_ms` with
    /// what is known then. No request is made.
    pub async fn reply_offered(&self, room_id: String, within_ms: u32) -> Result<bool, FfiError> {
        let within = Duration::from_millis(within_ms.into());
        self.ask(|reply| {
            Cmd::Room(RoomCmd::Quick(QuickCmd::Offered {
                rid: room_id,
                within,
                reply,
            }))
        })
        .await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
