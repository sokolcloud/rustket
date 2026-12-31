//! Open threads (design F4, part 1): `Account.open_thread`, thread handles,
//! the parent fetch, the thread's pages, replies, the read rule and the
//! mark by call.
//!
//! A thread is a `Room` handle on an [`OpenThread`] in its room's
//! [`OpenRoom::threads`]. The room stays open under its threads ("kept"
//! when it has no room handle of its own): its watch brings deletions and
//! typing, its timeline the sync mark.
//!
//! The read rule (design F4 section 3, [`ThreadRead`], [`rule`]): the server
//! keeps no read position per thread, only whether the subscription lists
//! it (`tunread`, `tunreadUser`, `tunreadGroup`), and `chat.readThread`
//! unlists it whole. A listed thread is marked once its newest reply the
//! server sent (N) was reported on screen through a visible handle of it in
//! the current viewing, and the facade has accounted for every reply the
//! server announced: Rocket.Chat lists a thread, moves the subscription's
//! `lr` and the parent's `tlm` before it broadcasts the reply, and a reply
//! with links only after its preview parser ran, so a later reply can
//! arrive before an earlier one. A reply the facade holds therefore never
//! stands for an announced one. A listing or an `lr` move ("the state") is
//! accounted for only by a read of the thread's newest replies sent after
//! it: the server's answer to a question (`chat.getThreadMessages`, newest
//! first), or the thread's first page when it was requested after the
//! state. A `tlm` newer than N ("the gap") is accounted for by holding that
//! reply or by a read sent while the parent carried that `tlm`. Whether the
//! thread holds a reply from someone else newer than what it held when the
//! state came ("explained") only decides when the question goes: at once,
//! or after a grace period (3 s) otherwise; never sooner than a grace
//! period after the previous question's answer. A reply of someone else
//! that a question's answer or a sync fills in at or below the newest report
//! ("a fill-in") holds the mark until it is reported. Rows of the table
//! ([`Row`]):
//! - (a) the room catches up (a reconnect or a resume whose sync has not
//!   been applied): waits;
//! - (b) the thread's first page is not loaded: waits;
//! - (c) accounted for, N or a fill-in not reported in this viewing: waits
//!   for the report;
//! - (d) accounted for, N and every fill-in reported: marks;
//! - (e) not accounted for: asks (at once when explained, otherwise after
//!   the grace period), then reads itself again with the answer.
//!
//! The rule is read at the end of every batch ([`changed`]); the occasions
//! that retry a failed mark or question (a new viewing, a reconnect or the
//! end of a sync, a new reply in the thread) are recorded where they
//! happen. A visible thread never makes its room visible and never marks
//! it; `Room.mark_read` on a thread handle shares the rule's one request at
//! a time.

use std::collections::BTreeSet;

use super::*;
use rustket_core::Workspace;
use rustket_core::e2e::shown::Shown;
use rustket_core::timeline::thread::page_count;
use rustket_core::timeline::{Timeline, TimelineItem};

use crate::account::calls::cards::CallCards;
use crate::account::reading::{Position, position};
use crate::dto::rich::{only_quote_link, without_quote_lines};
use crate::dto::text::LocalizedText;
use crate::error::is_message_gone;

/// Replies a thread page asks for (`chat.getThreadMessages`, never 0).
const PAGE_SIZE: u64 = 50;

/// Replies the read rule's question asks for (the newest ones).
const QUESTION_SIZE: u64 = 50;

/// What a handle number is a handle of (`rooms::handle_of`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HandleKind {
    Room,
    Thread(String),
}

impl HandleKind {
    pub(crate) fn tmid(&self) -> Option<&str> {
        match self {
            Self::Room => None,
            Self::Thread(t) => Some(t),
        }
    }
}

/// An `open_thread` waiting for the `chat.getMessage` of an id the facade
/// did not hold.
pub(in crate::account) struct Opening {
    rid: String,
    /// The id the caller passed (at most `MAX_ID_LEN` bytes).
    id: String,
    shared: Arc<RoomShared>,
    pub(in crate::account) reply: Reply<()>,
    /// The number of its request (`RoomsState::next_fetch`).
    fetch: u64,
}

/// One open thread of an open room.
#[derive(Default)]
pub(in crate::account) struct OpenThread {
    pub(super) handles: BTreeMap<u64, Handle>,
    parent: ParentState,
    /// The parent was taken by a deletion and no fetch has shown it exists
    /// since: `send` is refused `MessageGone` (the server would store the
    /// reply as an orphan nobody reaches).
    parent_deleted: bool,
    /// The error of the thread's last page, while its timeline shows it.
    history_error: Option<ErrorInfo>,
    /// `load_older` callers waiting for the page in flight.
    older: Vec<Reply<bool>>,
    /// Pages asked in a row by a page that showed nothing
    /// (`rooms::PAGES_BY_THEMSELVES`).
    chain: u32,
    /// `load_older` callers waiting for a parent fetch (no page was left).
    parent_waiters: Vec<Reply<bool>>,
    /// A handle of the thread sent a reply since it was opened (the
    /// also-send default turns off under `default`).
    sent_here: bool,
    /// The title and the parent's `_updatedAt` (ms) it was made from.
    title: Option<(Option<i64>, LocalizedText)>,
    key: Option<ThreadKey>,
    /// The last published snapshot, shared with the handles' slots.
    last: Option<Arc<TimelineSnapshot>>,
    mark: Mark,
    read: ThreadRead,
}

impl OpenThread {
    fn visible(&self) -> bool {
        self.handles.values().any(|h| h.visible)
    }
}

/// Where the thread's parent stands.
#[derive(Default)]
enum ParentState {
    /// The thread's timeline holds it.
    Known,
    /// A fetch is in flight: its number (`RoomsState::next_fetch`).
    Fetching(u64),
    /// The last fetch failed with something other than Rocket.Chat's "no
    /// such message"; not asked again before `not_before` (a rate limit).
    Failed {
        error: FfiError,
        not_before: Option<Instant>,
    },
    /// Not held and not asked (yet, or no client).
    #[default]
    Unknown,
}

impl ParentState {
    /// A parent not held is on its way: asked for, or not asked yet while a
    /// session is being made, whose start asks for it ([`on_reconnect`]).
    /// Without one nothing asks: a host's progress line would never end.
    fn loading(&self, connecting: bool) -> bool {
        match self {
            Self::Fetching(_) => true,
            Self::Unknown => connecting,
            Self::Known | Self::Failed { .. } => false,
        }
    }
}

/// The thread's `chat.readThread` requests, of the read rule and of
/// `Room.mark_read` on its handles: one at a time, a call meanwhile waits
/// for the next one (the rule reads itself again after the answer).
#[derive(Default)]
struct Mark {
    /// The number of the request in flight (`RoomsState::next_read`).
    in_flight: Option<u64>,
    /// The room's subscription `_updatedAt` (ms) when it was sent.
    sending: Option<Option<i64>>,
    /// N then ([`newest`]).
    n: Option<Position>,
    waiters: Vec<Reply<()>>,
    queued: Vec<Reply<()>>,
    /// The guard: the subscription's `_updatedAt` when the last request
    /// that succeeded was sent. While the subscription still has it, the
    /// rule marks nothing: the answer can come before the subscription
    /// change that unlists the thread, which always comes (Rocket.Chat's
    /// `readThread` stamps the subscription).
    guard: Option<Option<i64>>,
    /// The last request failed, sent while N was at this position: the rule
    /// sends no other until an occasion ([`occasion`]) or a newer N.
    failed: Option<Option<Position>>,
}

/// A question of a thread on its way ([`ask`]).
struct Asking {
    /// Its number (`RoomsState::next_question`).
    question: u64,
    /// When it was sent ([`stamp`]).
    stamp: u64,
    /// The parent's `tlm` (ms) then.
    tlm: Option<i64>,
    /// N, the thread's newest reply, then.
    n: Option<Position>,
}

/// A thread's timeline as a viewing belongs to it: its epoch and whether it
/// shows saved rows.
type TimelineMark = ((u64, u64), bool);

/// The read rule's state of one open thread (design F4 section 3.1).
#[derive(Default)]
struct ThreadRead {
    /// What the facade knew when it last learnt that a reply may have come:
    /// armed on the listing, re-armed on an `lr` move, cleared when the
    /// subscription no longer lists the thread.
    state: Option<ThreadState>,
    /// The room's `lr` (ms) when the rule last read it.
    lr: Option<Option<i64>>,
    /// The timeline the current viewing belongs to: a reset, a reload and
    /// the end of saved rows start the viewing over.
    timeline: Option<TimelineMark>,
    /// The number of the current viewing (`TimelineSnapshot.viewing`): a
    /// report made in another one counts nothing.
    viewing: u64,
    /// The newest position reported through a visible handle in the
    /// current viewing.
    seen: Option<Position>,
    /// Fill-ins: replies of someone else, shown and sent, that a question's
    /// answer or a sync brought at or below `seen` while the thread did not
    /// hold them, the oldest ones when there are more than fit. Each holds
    /// the mark until a visible handle reports it; it goes when it is no
    /// longer such a row, and with the viewing or the state.
    /// At most [`QUESTION_SIZE`] ids, each at most `MAX_ID_LEN` bytes.
    fills: BTreeSet<String>,
    /// The question in flight.
    asking: Option<Asking>,
    /// The first page in flight: its stamp and the parent's `tlm` then. It
    /// is a read of the newest replies like a question's.
    first_page: Option<(u64, Option<i64>)>,
    /// The newest read answered (a question, or a first page): its stamp
    /// and the parent's `tlm` when it was sent.
    asked: Option<(u64, Option<i64>)>,
    /// When the last question answered or failed (the rooms' clock): the
    /// next goes no sooner than a grace period after it.
    answered: Option<Instant>,
    /// The last question, asked with N at this position, failed: none until
    /// an occasion or a newer N.
    question_failed: Option<Option<Position>>,
    /// The grace period of a thread not accounted for.
    grace: Option<ThreadGrace>,
}

impl ThreadRead {
    /// A read of the newest replies sent at `stamp`, while the parent
    /// carried `tlm`, answered: the newest such read counts.
    fn answered_read(&mut self, stamp: u64, tlm: Option<i64>) {
        if self.asked.is_none_or(|(s, _)| s < stamp) {
            self.asked = Some((stamp, tlm));
        }
    }
}

/// [`ThreadRead::state`]. `since` is a stamp ([`stamp`]): a question or a
/// first page counts as after it when its stamp is larger.
#[derive(Clone, Copy, Debug)]
struct ThreadState {
    since: u64,
    /// N's position when armed; `None` while the first page is not loaded.
    /// After a first page requested after `since` it is `i64::MIN`, after
    /// one requested before it N. A reply from someone else newer than it
    /// makes the state "explained": the question goes at once.
    held: Option<i64>,
    /// A first page in flight was requested before `since`.
    page_before: bool,
}

/// The read rule's wait before a question: from when the thread was first
/// not accounted for while it could ask, until `due`. Its timer runs on
/// `Actor::timers`; dropped (timer aborted) once the thread is accounted
/// for, asks or can no longer ask.
struct ThreadGrace {
    /// When it started (the rooms' clock, [`now`]).
    since: Instant,
    /// When the question may go (the timer's end): a grace period after
    /// `since`, at once when explained, and never sooner than a grace
    /// period after the previous question's answer.
    due: Instant,
    /// The number of the period (`RoomsState::next_grace`).
    seq: u64,
    /// Its timer fired.
    over: bool,
    timer: AbortHandle,
}

impl Drop for ThreadGrace {
    fn drop(&mut self) {
        self.timer.abort();
    }
}

/// The rows of the read rule's table, for the debug line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    CatchingUp,
    NotLoaded,
    Newest,
    Marks,
    Unexplained,
}

/// What a thread snapshot was last built from.
#[derive(Clone, PartialEq, Eq)]
struct ThreadKey {
    epoch: u64,
    timeline: Option<((u64, u64), u64)>,
    revisions: [u64; 5],
    presence: u64,
    typing: Option<TypingLabel>,
    room_rev: u64,
    failed_rev: u64,
    history_error: Option<ErrorInfo>,
    parent_error: Option<ErrorInfo>,
    parent_loading: bool,
    sent_here: bool,
    /// `ThreadRead::viewing`: a new number is published by itself.
    viewing: u64,
    real_names: Option<bool>,
    scheme: IndicatorScheme,
    e2e_rev: u64,
    calls_rev: u64,
}

/// The parts of a snapshot key every open thread of a room shares with it.
pub(super) struct Common<'a> {
    pub(super) epoch: u64,
    /// `E2eState::rev` (the header's encryption).
    pub(super) e2e_rev: u64,
    /// The account's decryption of shown messages.
    pub(super) shown: &'a Shown,
    /// `CallsState::rev` (the rows' call cards).
    pub(super) calls_rev: u64,
    pub(super) calls: &'a CallCards,
    pub(super) on_disk: &'a dyn Fn(&str) -> bool,
    pub(super) revisions: [u64; 5],
    pub(super) presence: u64,
    pub(super) real_names: Option<bool>,
    pub(super) scheme: IndicatorScheme,
    pub(super) now: Instant,
    /// A session is being made ([`on_reconnect`] follows it).
    pub(super) connecting: bool,
}

fn gone() -> FfiError {
    FfiError::Refused {
        refusal: Refusal::MessageGone,
    }
}

pub(super) fn threads_off() -> FfiError {
    FfiError::Refused {
        refusal: Refusal::ThreadsOff,
    }
}

// --- opening ----------------------------------------------------------------

/// Refusals 1 to 3 of `open_thread`, checked at the call and again when a
/// fetch answers (also of `Room.thread_list` and `follow_thread`).
pub(super) fn room_checks(actor: &Actor, rid: &str) -> Result<(), FfiError> {
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    let Some(entry) = actor.ws.room(rid) else {
        return Err(FfiError::UnknownRoom);
    };
    if !actor.ws.settings().threads_enabled() {
        return Err(threads_off());
    }
    if matches!(entry.room_type(), RoomType::Livechat | RoomType::Voip) {
        return Err(FfiError::Refused {
            refusal: Refusal::NotAllowed,
        });
    }
    Ok(())
}

/// What `open_thread` needs of a message.
struct Found {
    id: String,
    rid: String,
    tmid: Option<String>,
    sent: bool,
}

impl Found {
    fn of(m: &Message, sent: bool) -> Self {
        Self {
            id: m.id.clone(),
            rid: m.rid.clone(),
            tmid: m.tmid.clone(),
            sent,
        }
    }
}

/// Message `id` (at most `MAX_ID_LEN` bytes) where the facade holds it: the
/// room's timeline, the open threads of the room (replies and parents), a
/// thread an open list of the room shows (O14: its parent is fetched after
/// the answer, as for a parent the timeline does not hold), then a thread
/// already open on that id.
fn local(actor: &Actor, rid: &str, id: &str) -> Option<Found> {
    let ws = &actor.ws;
    let sent_item = |i: &TimelineItem| {
        Found::of(
            &i.message,
            matches!(i.state, DeliveryState::Sent) && !ws.is_ephemeral(&i.message.rid, id),
        )
    };
    if let Some(i) = ws.timeline(rid).and_then(|t| t.get(id)) {
        return Some(sent_item(i));
    }
    let open = actor.rooms.rooms.get(rid).map(|r| &r.threads);
    for tmid in open.into_iter().flat_map(BTreeMap::keys) {
        let Some(t) = ws.thread(tmid) else { continue };
        if let Some(i) = t.get(id) {
            return Some(sent_item(i));
        }
        if let Some(p) = t.parent().filter(|p| p.id == id) {
            return Some(Found::of(p, true));
        }
    }
    let listed = actor
        .rooms
        .rooms
        .get(rid)
        .is_some_and(|r| r.lists.values().any(|l| l.holds(id)));
    if listed {
        return Some(Found {
            id: id.to_owned(),
            rid: rid.to_owned(),
            tmid: None,
            sent: true,
        });
    }
    ws.thread(id).map(|t| Found {
        id: id.to_owned(),
        rid: t.rid().to_owned(),
        tmid: None,
        sent: true,
    })
}

/// The thread `f` opens in room `rid`: its own, or a reply's parent's.
/// Refusals 4 and 5.
fn target(rid: &str, f: &Found) -> Result<String, FfiError> {
    if f.rid != rid {
        return Err(gone());
    }
    let tmid = match &f.tmid {
        // One step only: the server never chains threads.
        Some(t) if t.len() > MAX_ID_LEN => return Err(gone()),
        Some(t) => t.clone(),
        None => f.id.clone(),
    };
    if !f.sent {
        return Err(FfiError::Refused {
            refusal: Refusal::NotSent,
        });
    }
    Ok(tmid)
}

/// `RoomCmd::OpenThread`.
pub(super) fn open(
    actor: &mut Actor,
    rid: String,
    id: String,
    handle: u64,
    shared: Arc<RoomShared>,
    reply: Reply<()>,
) {
    let r = room_checks(actor, &rid).and_then(|()| {
        // Longer than any message's id: nothing looked up or sent.
        if id.len() > MAX_ID_LEN {
            return Err(gone());
        }
        Ok(local(actor, &rid, &id))
    });
    match r {
        Err(e) => answer(actor, reply, Err(e)),
        Ok(Some(found)) => {
            let r = target(&rid, &found)
                .and_then(|tmid| finish(actor, &rid, &tmid, None, handle, shared));
            answer(actor, reply, r);
        }
        Ok(None) => {
            let Some(rest) = actor.rest.clone() else {
                return answer(actor, reply, Err(FfiError::NotConnected));
            };
            actor.rooms.next_fetch += 1;
            let fetch = actor.rooms.next_fetch;
            let (tx, epoch, asked) = (actor.done_tx.clone(), actor.epoch, id.clone());
            tokio::spawn(async move {
                let result = Box::new(rest.get_message(&asked).await);
                let _ = tx.send(Done::Room(RoomDone::Resolved {
                    epoch,
                    handle,
                    fetch,
                    result,
                }));
            });
            actor.rooms.opening.insert(
                handle,
                Opening {
                    rid,
                    id,
                    shared,
                    reply,
                    fetch,
                },
            );
        }
    }
}

/// The `chat.getMessage` of an [`Opening`] answered: refusals 1 to 3 again,
/// then the thread opens, or the refusal is the answer. A caller that
/// stopped waiting left no `Opening`: nothing happens.
pub(super) fn resolved(
    actor: &mut Actor,
    handle: u64,
    fetch: u64,
    result: rocketchat::Result<Message>,
) {
    if actor
        .rooms
        .opening
        .get(&handle)
        .is_none_or(|o| o.fetch != fetch)
    {
        return;
    }
    let Some(o) = actor.rooms.opening.remove(&handle) else {
        return;
    };
    let r = room_checks(actor, &o.rid).and_then(|()| match result {
        Err(e) => {
            let error = if is_message_gone(&e) {
                gone()
            } else {
                FfiError::of_action(&e)
            };
            let kind = ErrorInfo::from(&error).kind;
            tracing::debug!(server = %actor.sid, rid = o.rid, kind = ?kind, "thread message fetch failed");
            Err(error)
        }
        Ok(m) if m.id != o.id => Err(gone()),
        Ok(m) => {
            let tmid = target(&o.rid, &Found::of(&m, true))?;
            let parent = (m.id == tmid).then_some(m);
            finish(actor, &o.rid, &tmid, parent, handle, o.shared)
        }
    });
    answer(actor, o.reply, r);
}

/// Opens thread `tmid` of room `rid` (the room kept open when it is not)
/// and adds `handle` to it. `parent`: the parent as just fetched.
fn finish(
    actor: &mut Actor,
    rid: &str,
    tmid: &str,
    parent: Option<Message>,
    handle: u64,
    shared: Arc<RoomShared>,
) -> Result<(), FfiError> {
    // Ids are the server's: a thread of another room on this id is not it.
    if actor.ws.thread(tmid).is_some_and(|t| t.rid() != rid) {
        return Err(gone());
    }
    ensure_room(actor, rid, false);
    if actor.ws.thread(tmid).is_none() {
        actor.ws.open_thread(rid, tmid);
    }
    if let Some(p) = parent {
        actor.ws.apply_message(p);
    }
    let _ = shared.tmid.set(tmid.to_owned());
    actor.rooms.next_seq += 1;
    let seq = actor.rooms.next_seq;
    let Some(room) = actor.rooms.rooms.get_mut(rid) else {
        return Err(FfiError::UnknownRoom);
    };
    let new = !room.threads.contains_key(tmid);
    let thread = room.threads.entry(tmid.to_owned()).or_default();
    thread.handles.insert(
        handle,
        Handle {
            shared,
            visible: false,
            seq,
            fresh: true,
            left: None,
        },
    );
    actor.rooms.handles.insert(
        handle,
        HandleOf::Thread {
            rid: rid.to_owned(),
            tmid: tmid.to_owned(),
        },
    );
    tracing::debug!(server = %actor.sid, rid, tmid, handle, new, "thread opened");
    if new {
        // A listing the open already sees is armed before the first page is
        // asked for: that page, asked after it, accounts for it.
        let f = facts(actor, rid, tmid);
        read_state(actor, rid, tmid, &f);
        let _ = start_page(actor, rid, tmid);
        if parent_held(actor, tmid) {
            set_parent(actor, rid, tmid, ParentState::Known);
        } else {
            fetch_parent(actor, rid, tmid);
        }
    }
    Ok(())
}

/// Answers `UnknownRoom` to the opens of rooms that left the workspace.
pub(super) fn openings_gone(actor: &mut Actor) {
    let gone: Vec<u64> = actor
        .rooms
        .opening
        .iter()
        .filter(|(_, o)| actor.ws.room(&o.rid).is_none())
        .map(|(h, _)| *h)
        .collect();
    for h in gone {
        if let Some(o) = actor.rooms.opening.remove(&h) {
            answer(actor, o.reply, Err(FfiError::UnknownRoom));
        }
    }
}

/// Room `rid` ended: its opens still resolving answer `UnknownRoom`.
pub(super) fn openings_of_room_end(actor: &mut Actor, rid: &str) {
    let of_room: Vec<u64> = actor
        .rooms
        .opening
        .iter()
        .filter(|(_, o)| o.rid == rid)
        .map(|(h, _)| *h)
        .collect();
    for h in of_room {
        if let Some(o) = actor.rooms.opening.remove(&h) {
            answer(actor, o.reply, Err(FfiError::UnknownRoom));
        }
    }
}

// --- closing ----------------------------------------------------------------

/// Removes thread handle `handle`; the last one closes the thread (the
/// caller closes the room when nothing else keeps it).
pub(super) fn close_handle(actor: &mut Actor, rid: &str, tmid: &str, handle: u64) {
    let Some(room) = actor.rooms.rooms.get_mut(rid) else {
        return;
    };
    let Some(t) = room.threads.get_mut(tmid) else {
        return;
    };
    t.handles.remove(&handle);
    if t.handles.is_empty()
        && let Some(mut t) = room.threads.remove(tmid)
    {
        close(actor, tmid, &mut t);
    }
}

/// Closes thread `tmid`: its handles leave the actor, its timeline the
/// workspace, its waiters are answered `UnknownRoom`. A mark in flight still
/// completes on the server; its answer settles nothing.
pub(super) fn close(actor: &mut Actor, tmid: &str, t: &mut OpenThread) {
    for h in t.handles.keys() {
        actor.rooms.handles.remove(h);
    }
    actor.ws.close_thread(tmid);
    answer_all(actor, t, &FfiError::UnknownRoom);
}

/// Ends thread `t` (already out of its room) with `on_closed(reason)` and
/// answers its waiters `error`.
pub(super) fn end(actor: &mut Actor, mut t: OpenThread, reason: RoomClosedReason, error: FfiError) {
    for h in t.handles.values() {
        end_later(actor, &h.shared, reason);
    }
    answer_all(actor, &mut t, &error);
}

fn answer_all(actor: &mut Actor, t: &mut OpenThread, error: &FfiError) {
    let older: Vec<Reply<bool>> = std::mem::take(&mut t.older)
        .into_iter()
        .chain(std::mem::take(&mut t.parent_waiters))
        .collect();
    for w in older {
        answer(actor, w, Err(error.clone()));
    }
    let marks: Vec<Reply<()>> = std::mem::take(&mut t.mark.waiters)
        .into_iter()
        .chain(std::mem::take(&mut t.mark.queued))
        .collect();
    for w in marks {
        answer(actor, w, Err(error.clone()));
    }
}

/// The thread's parent no longer exists: its handles end with
/// `on_closed(ThreadGone)` after the publish, then the room closes when
/// nothing else keeps it.
fn thread_gone(actor: &mut Actor, rid: &str, tmid: &str) {
    let Some(mut t) = actor
        .rooms
        .rooms
        .get_mut(rid)
        .and_then(|r| r.threads.remove(tmid))
    else {
        return;
    };
    tracing::debug!(server = %actor.sid, rid, tmid, "thread parent gone");
    close(actor, tmid, &mut t);
    for h in t.handles.values() {
        end_later(actor, &h.shared, RoomClosedReason::ThreadGone);
    }
    close_if_unused(actor, rid);
}

/// A call of `Room.recover_thread`. No `Debug`: the draft is the user's.
pub(crate) struct Recover {
    pub(crate) handle: u64,
    pub(crate) tmid: String,
    /// What the host's field holds; `None`: the core's draft counts.
    pub(crate) draft: Option<String>,
    /// `draft` comes from a saved state and was not compared with the core's.
    pub(crate) restored: bool,
    pub(crate) reply: Reply<Option<String>>,
}

pub(super) fn recover(actor: &mut Actor, ask: Recover) {
    let Recover {
        handle,
        tmid,
        draft,
        restored,
        reply,
    } = ask;
    let r = recovered(actor, handle, &tmid, draft, restored);
    answer(actor, reply, r);
}

/// Moves what thread `tmid` leaves to the person in front of its room's draft:
/// the drafts and the discarded messages change in one turn, so in one write.
fn recovered(
    actor: &mut Actor,
    handle: u64,
    tmid: &str,
    draft: Option<String>,
    restored: bool,
) -> Result<Option<String>, FfiError> {
    let (rid, _) = handle_of(actor, handle)?;
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    if actor.ws.room(&rid).is_none() {
        return Err(FfiError::UnknownRoom);
    }
    if tmid.len() > MAX_ID_LEN {
        return Err(gone());
    }
    let ws = &actor.ws;
    let mut left: Vec<&Message> = ws
        .outbox_items()
        .filter(|i| i.needs_user())
        .map(|i| &i.message)
        .filter(|m| m.rid == rid && m.tmid.as_deref() == Some(tmid))
        .collect();
    left.sort_by_key(|m| (m.ts, &m.id));
    let core = ws.draft(&rid, Some(tmid));
    let draft = draft
        .as_deref()
        .filter(|d| !(restored && outlived(d, core, ws.draft(&rid, None))))
        .or(core)
        .unwrap_or_default();
    let parts: Vec<&str> = left
        .iter()
        .map(|m| typed_text(&m.msg))
        .chain([draft])
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .collect();
    let text = parts.join("\n");
    let ids: Vec<String> = left.iter().map(|m| m.id.clone()).collect();
    // A host that keeps no drafts has them in its field alone.
    if !text.is_empty() && unsent::wanted(actor).drafts {
        let whole = match actor.ws.draft(&rid, None) {
            Some(d) => format!("{text}\n{d}"),
            None => text.clone(),
        };
        actor.ws.set_draft(&rid, None, &whole);
    }
    actor.ws.set_draft(&rid, Some(tmid), "");
    for id in &ids {
        discard(actor, &rid, id);
    }
    tracing::debug!(server = %actor.sid, rid, messages = ids.len(), "a thread's text recovered");
    Ok((!text.is_empty()).then_some(text))
}

/// Whether the saved text `d` of a thread's field is no longer the newest: the
/// thread's draft holds it whole, or it moved into the room's draft before.
fn outlived(d: &str, thread: Option<&str>, room: Option<&str>) -> bool {
    let lines = |s: &str| format!("\n{s}\n");
    thread.is_some_and(|t| t.contains(d))
        || room.is_some_and(|r| lines(r).contains(&lines(d.trim())))
}

/// The text of a pending message without the links of what it quotes or
/// forwards.
fn typed_text(msg: &str) -> &str {
    let text = without_quote_lines(msg);
    if only_quote_link(text).is_some() {
        return "";
    }
    text
}

// --- the session and changes ------------------------------------------------

/// The tmids of the open threads of `rid`.
fn tmids(actor: &Actor, rid: &str) -> Vec<String> {
    actor
        .rooms
        .rooms
        .get(rid)
        .map(|r| r.threads.keys().cloned().collect())
        .unwrap_or_default()
}

fn thread_mut<'a>(actor: &'a mut Actor, rid: &str, tmid: &str) -> Option<&'a mut OpenThread> {
    actor.rooms.rooms.get_mut(rid)?.threads.get_mut(tmid)
}

fn parent_held(actor: &Actor, tmid: &str) -> bool {
    actor.ws.thread(tmid).and_then(Timeline::parent).is_some()
}

/// The `tlm` (ms) of the parent thread `tmid` holds, when it holds one.
fn parent_tlm(actor: &Actor, tmid: &str) -> Option<i64> {
    actor
        .ws
        .thread(tmid)
        .and_then(Timeline::parent)
        .and_then(|p| p.tlm)
        .map(|d| d.timestamp_millis())
}

fn set_parent(actor: &mut Actor, rid: &str, tmid: &str, state: ParentState) {
    if let Some(t) = thread_mut(actor, rid, tmid) {
        t.parent = state;
    }
}

/// A session became ready, reconnected or finished a sync (as the room's
/// `on_reconnect`): every open thread of `rid` gets its timeline back, its
/// first page again when it is missing or failed, and a missing or failed
/// parent fetched (not before a rate limit's wait). An occasion for the
/// read rule to retry; `reconnected` (a new connection): a new viewing.
pub(super) fn on_reconnect(actor: &mut Actor, rid: &str, reconnected: bool) {
    for tmid in tmids(actor, rid) {
        occasion(actor, rid, &tmid, reconnected);
        if actor.ws.thread(&tmid).is_none() {
            actor.ws.open_thread(rid, &tmid);
        }
        let needs_page = actor
            .ws
            .thread(&tmid)
            .is_some_and(|t| !t.pagination.loaded || t.pagination.error.is_some());
        if needs_page {
            let _ = start_page(actor, rid, &tmid);
        }
        if !parent_held(actor, &tmid) {
            fetch_parent(actor, rid, &tmid);
        }
    }
}

/// The history of `rid` was replaced (its threads with it): every open
/// thread loads its first page again.
pub(super) fn room_reset(actor: &mut Actor, rid: &str) {
    for tmid in tmids(actor, rid) {
        occasion(actor, rid, &tmid, true);
        if actor.ws.thread(&tmid).is_none() {
            actor.ws.open_thread(rid, &tmid);
        }
        if start_page(actor, rid, &tmid) != PageStart::Started {
            release_older(actor, rid, &tmid);
        }
        if !parent_held(actor, &tmid) {
            fetch_parent(actor, rid, &tmid);
        }
    }
}

/// The session goes (the app is suspended): every open thread's viewing
/// starts over and its grace period goes (the room catches up meanwhile,
/// row (a)).
pub(super) fn suspended(actor: &mut Actor) {
    for rid in open_rids(actor) {
        for tmid in tmids(actor, &rid) {
            new_viewing(actor, &rid, &tmid);
            if let Some(t) = thread_mut(actor, &rid, &tmid) {
                t.read.grace = None;
            }
        }
    }
}

/// The viewing of thread `tmid` starts over: what was reported before counts
/// no more, and so do the fill-ins.
fn new_viewing(actor: &mut Actor, rid: &str, tmid: &str) {
    if let Some(t) = thread_mut(actor, rid, tmid) {
        t.read.seen = None;
        t.read.fills.clear();
    }
    next_viewing(actor, rid, tmid);
}

/// A new number for the viewing of thread `tmid` (as `rooms::next_viewing`).
fn next_viewing(actor: &mut Actor, rid: &str, tmid: &str) {
    actor.rooms.viewings += 1;
    let viewing = actor.rooms.viewings;
    if let Some(t) = thread_mut(actor, rid, tmid) {
        t.read.viewing = viewing;
    }
}

/// A new viewing of thread `tmid` when its timeline was reset or reloaded,
/// or the first page replaced its saved rows.
fn follow_timeline(actor: &mut Actor, rid: &str, tmid: &str) {
    let mark = actor.ws.thread(tmid).filter(|t| t.rid() == rid);
    let mark = mark.map(|t| (t.epoch(), t.has_seeded()));
    let Some(t) = thread_mut(actor, rid, tmid) else {
        return;
    };
    if t.read.timeline != mark {
        t.read.timeline = mark;
        new_viewing(actor, rid, tmid);
    }
}

/// An occasion to retry a failed mark or question: a reconnect, the end of
/// a sync, a new viewing. `viewing`: the viewing also starts over (what was
/// reported before counts no more, and so do the fill-ins).
fn occasion(actor: &mut Actor, rid: &str, tmid: &str, viewing: bool) {
    if let Some(t) = thread_mut(actor, rid, tmid) {
        t.mark.failed = None;
        t.read.question_failed = None;
    }
    if viewing {
        new_viewing(actor, rid, tmid);
    }
}

/// After each batch, for the open threads of `rid`: a parent the timeline
/// lost (a deletion: a reset keeps it) is fetched once to tell whether the
/// thread still exists, and replies are refused meanwhile; a parent that
/// arrived ends that. Then the read rule ([`rule`]).
pub(super) fn changed(actor: &mut Actor, rid: &str) {
    for tmid in tmids(actor, rid) {
        if actor.ws.thread(&tmid).is_none() {
            // Dropped with a full load: `on_reconnect` reopens it.
            continue;
        }
        let held = parent_held(actor, &tmid);
        let Some(t) = thread_mut(actor, rid, &tmid) else {
            continue;
        };
        match (&t.parent, held) {
            (ParentState::Known, false) => {
                t.parent_deleted = true;
                t.parent = ParentState::Unknown;
                fetch_parent(actor, rid, &tmid);
            }
            (ParentState::Known, true) => {}
            (_, true) => {
                // A copy arrived (the stream, a sync): it exists.
                t.parent_deleted = false;
                if !matches!(t.parent, ParentState::Fetching(_)) {
                    t.parent = ParentState::Known;
                }
            }
            (_, false) => {}
        }
        rule(actor, rid, &tmid);
    }
}

// --- the parent -------------------------------------------------------------

/// A fetch of the parent of open thread `tmid` of `rid` is in flight.
pub(super) fn parent_fetching(actor: &Actor, rid: &str, tmid: &str) -> bool {
    actor
        .rooms
        .rooms
        .get(rid)
        .and_then(|r| r.threads.get(tmid))
        .is_some_and(|t| matches!(t.parent, ParentState::Fetching(_)))
}

/// Fetches the parent of open thread `tmid` unless a fetch is in flight, a
/// rate limit's wait is not over or there is no client. Returns whether a
/// fetch is in flight afterwards.
fn fetch_parent(actor: &mut Actor, rid: &str, tmid: &str) -> bool {
    let now = now(actor);
    let rest = actor.rest.clone();
    actor.rooms.next_fetch += 1;
    let fetch = actor.rooms.next_fetch;
    let Some(t) = thread_mut(actor, rid, tmid) else {
        return false;
    };
    match &t.parent {
        ParentState::Fetching(_) => return true,
        ParentState::Failed {
            not_before: Some(at),
            ..
        } if *at > now => return false,
        _ => {}
    }
    let Some(rest) = rest else {
        if !matches!(t.parent, ParentState::Failed { .. }) {
            t.parent = ParentState::Unknown;
        }
        return false;
    };
    t.parent = ParentState::Fetching(fetch);
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let (rid, tmid) = (rid.to_owned(), tmid.to_owned());
    tokio::spawn(async move {
        let result = Box::new(rest.get_message(&tmid).await);
        let _ = tx.send(Done::Room(RoomDone::Parent {
            epoch,
            rid,
            tmid,
            fetch,
            result,
        }));
    });
    true
}

/// A parent fetch answered. Only Rocket.Chat's own "no such message", or a
/// parent of another room, ends the thread (`ThreadGone`); every other
/// failure is shown (`parent_error`) and retried at the next occasion.
pub(super) fn parent_done(
    actor: &mut Actor,
    rid: &str,
    tmid: &str,
    fetch: u64,
    result: rocketchat::Result<Message>,
) {
    let current = actor
        .rooms
        .rooms
        .get(rid)
        .and_then(|r| r.threads.get(tmid))
        .is_some_and(|t| matches!(t.parent, ParentState::Fetching(f) if f == fetch));
    if !current {
        return;
    }
    let now = now(actor);
    let outcome: Result<(), FfiError> = match result {
        Ok(m) if m.id == tmid && m.rid != rid => {
            tracing::debug!(server = %actor.sid, rid, tmid, "thread parent of another room");
            return thread_gone(actor, rid, tmid);
        }
        Ok(m) if m.id == tmid => {
            actor.ws.apply_message(m);
            Ok(())
        }
        Ok(_) => Err(FfiError::Internal {
            reason: "the server answered another message".into(),
        }),
        Err(e) if is_message_gone(&e) => return thread_gone(actor, rid, tmid),
        Err(e) => {
            let error = FfiError::of_action(&e);
            let not_before = match &e {
                rocketchat::Error::RateLimited {
                    retry_after: Some(d),
                    ..
                } => Some(now + *d),
                _ => None,
            };
            let kind = ErrorInfo::from(&error).kind;
            tracing::debug!(server = %actor.sid, rid, tmid, kind = ?kind, "thread parent fetch failed");
            if let Some(t) = thread_mut(actor, rid, tmid) {
                t.parent = ParentState::Failed {
                    error: error.clone(),
                    not_before,
                };
            }
            Err(error)
        }
    };
    let held = parent_held(actor, tmid);
    let Some(t) = thread_mut(actor, rid, tmid) else {
        return;
    };
    if outcome.is_ok() {
        t.parent = if held {
            t.parent_deleted = false;
            ParentState::Known
        } else {
            ParentState::Unknown
        };
    }
    let waiters = std::mem::take(&mut t.parent_waiters);
    let r = outcome.map(|()| held);
    for w in waiters {
        answer(actor, w, r.clone());
    }
}

// --- pages ------------------------------------------------------------------

/// Requests the next older page of thread `tmid` (newest first, offset from
/// the newest reply, a few loaded replies again); a new chain of pages asked by themselves starts with
/// it.
pub(super) fn start_page(actor: &mut Actor, rid: &str, tmid: &str) -> PageStart {
    start_page_as(actor, rid, tmid, false)
}

/// [`start_page`]; `by_itself`: asked because the page before showed
/// nothing (one more of its chain).
fn start_page_as(actor: &mut Actor, rid: &str, tmid: &str, by_itself: bool) -> PageStart {
    let Some(rest) = actor.rest.clone() else {
        return PageStart::NoRest;
    };
    let first = actor.ws.thread(tmid).is_some_and(|t| !t.pagination.loaded);
    let Some((offset, ticket)) = actor.ws.begin_load_thread_ticket(tmid) else {
        return PageStart::Nothing;
    };
    if first {
        // A read of the newest replies, asked after the current state: it
        // accounts for the state once it applies (row (b) holds until then).
        let tlm = parent_tlm(actor, tmid);
        let stamp = stamp(actor);
        if let Some(t) = thread_mut(actor, rid, tmid) {
            t.read.first_page = Some((stamp, tlm));
            if let Some(st) = t.read.state.as_mut() {
                st.held = None;
                st.page_before = false;
            }
        }
    }
    if let Some(t) = thread_mut(actor, rid, tmid) {
        t.chain = if by_itself {
            t.chain.saturating_add(1)
        } else {
            0
        };
    }
    super::reveal::count(actor, rid, Some(tmid));
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let (rid, tmid) = (rid.to_owned(), tmid.to_owned());
    let count = page_count(offset, PAGE_SIZE);
    tokio::spawn(async move {
        let result = rest.thread_messages_latest(&tmid, offset, count).await;
        let _ = tx.send(Done::Room(RoomDone::ThreadPage {
            epoch,
            rid,
            tmid,
            ticket,
            result,
        }));
    });
    PageStart::Started
}

fn shown_replies(actor: &Actor, rid: &str, tmid: &str) -> usize {
    let shown = dto::shown_filter(&actor.ws, rid);
    actor
        .ws
        .thread(tmid)
        .map_or(0, |t| t.iter().filter(|i| shown(&i.message)).count())
}

/// The thread handle `handle`: its room and thread.
fn thread_of(actor: &Actor, handle: u64) -> Option<(String, String)> {
    match actor.rooms.handles.get(&handle) {
        Some(HandleOf::Thread { rid, tmid }) => Some((rid.clone(), tmid.clone())),
        _ => None,
    }
}

/// `Room.load_older` on a thread handle: the next older page; with a failed
/// parent also the parent again (the desktop's Retry). With no page left it
/// answers after that fetch: `true` once the parent is published.
pub(super) fn older(actor: &mut Actor, handle: u64, reply: Reply<bool>) {
    let Some((rid, tmid)) = thread_of(actor, handle) else {
        return answer(actor, reply, Err(FfiError::UnknownRoom));
    };
    if !actor.ws.settings().threads_enabled() {
        return answer(actor, reply, Err(threads_off()));
    }
    let failed = actor
        .rooms
        .rooms
        .get(&rid)
        .and_then(|r| r.threads.get(&tmid))
        .is_some_and(|t| matches!(t.parent, ParentState::Failed { .. }));
    let fetching = failed && fetch_parent(actor, &rid, &tmid);
    match start_page(actor, &rid, &tmid) {
        PageStart::Started => {
            if let Some(t) = thread_mut(actor, &rid, &tmid) {
                t.older.push(reply);
            }
        }
        PageStart::NoRest => answer(actor, reply, Err(FfiError::NotConnected)),
        PageStart::Nothing if fetching => {
            if let Some(t) = thread_mut(actor, &rid, &tmid) {
                t.parent_waiters.push(reply);
            }
        }
        PageStart::Nothing => {
            let waiting = actor
                .rooms
                .rooms
                .get(&rid)
                .and_then(|r| r.threads.get(&tmid))
                .and_then(|t| match &t.parent {
                    // A rate limit's wait is not over.
                    ParentState::Failed { error, .. } if failed => Some(error.clone()),
                    _ => None,
                });
            answer(actor, reply, waiting.map_or(Ok(false), Err));
        }
    }
}

/// Answers the `load_older` callers of a thread with `false` when no page is
/// in flight for them any more.
fn release_older(actor: &mut Actor, rid: &str, tmid: &str) {
    if actor
        .ws
        .thread(tmid)
        .is_some_and(|t| t.pagination.loading_before)
    {
        return;
    }
    let waiters = thread_mut(actor, rid, tmid)
        .map(|t| std::mem::take(&mut t.older))
        .unwrap_or_default();
    for w in waiters {
        answer(actor, w, Ok(false));
    }
}

/// A thread page answered. A failure is shown without the server's text; a
/// page refused because the parent does not exist asks the parent to tell.
/// A page that shows nothing new (hidden replies) asks the next at once,
/// but only when it added a reply the thread did not hold (a server that
/// repeats a page is not asked it again). So does a page the core dropped
/// because it did not adjoin the loaded replies, or one on its way to a gap
/// (`Pagination::asks_again`), whatever is shown (the desktop asks again
/// too). At most `rooms::PAGES_BY_THEMSELVES` in a row.
pub(super) fn page_done(
    actor: &mut Actor,
    rid: &str,
    tmid: &str,
    ticket: PageTicket,
    result: rocketchat::Result<Paginated<Message>>,
) {
    let (result, error) = match result {
        Ok(p) => (Ok(p), None),
        Err(e) => {
            let error = FfiError::of_action(&e);
            let kind = ErrorInfo::from(&error).kind;
            tracing::warn!(server = %actor.sid, rid, kind = ?kind, "thread page failed");
            (Err("loading the page failed".to_owned()), Some(error))
        }
    };
    // The first page replaces what was shown before it.
    let first = actor.ws.thread(tmid).is_some_and(|t| !t.pagination.loaded);
    let before = if first {
        0
    } else {
        shown_replies(actor, rid, tmid)
    };
    if !actor.ws.finish_load_thread_ticket(tmid, ticket, result) {
        // A page of an earlier timeline (reset, closed, reopened).
        release_older(actor, rid, tmid);
        return;
    }
    let after = shown_replies(actor, rid, tmid);
    let loaded = actor.ws.thread(tmid).is_some_and(|t| t.pagination.loaded);
    let Some(t) = thread_mut(actor, rid, tmid) else {
        return;
    };
    t.history_error = error.as_ref().map(ErrorInfo::from);
    // The first page in: a read of the newest replies, as a question's
    // answer (without the fill-ins: it starts the thread's rows).
    if let Some((stamp, tlm)) = t.read.first_page.take()
        && error.is_none()
        && loaded
    {
        t.read.answered_read(stamp, tlm);
    }
    if let Some(e) = error {
        let waiters = std::mem::take(&mut t.older);
        for w in waiters {
            answer(actor, w, Err(e.clone()));
        }
        super::reveal::fail(actor, rid, Some(tmid), &e);
        super::first_page_later(actor, rid, Some(tmid));
        // `error-invalid-message`: the parent may be gone, or the refusal
        // passing; only its fetch tells.
        if e == gone() {
            fetch_parent(actor, rid, tmid);
        }
        return;
    }
    let (more, added, again) = actor.ws.thread(tmid).map_or((false, false, false), |t| {
        let p = &t.pagination;
        (p.has_more_before, p.last_page_added > 0, p.asks_again())
    });
    let chain = thread_mut(actor, rid, tmid).map_or(0, |t| t.chain);
    if (again || (added && after <= before))
        && more
        && chain < super::PAGES_BY_THEMSELVES
        && start_page_as(actor, rid, tmid, true) == PageStart::Started
    {
        return;
    }
    let waiters = thread_mut(actor, rid, tmid)
        .map(|t| std::mem::take(&mut t.older))
        .unwrap_or_default();
    for w in waiters {
        answer(actor, w, Ok(true));
    }
}

// --- writing ----------------------------------------------------------------

/// A reply to thread `tmid` of `rid` may go out: threads are on, and the
/// thread's parent was not taken by a deletion that no fetch has undone.
pub(super) fn accepts_reply(actor: &Actor, rid: &str, tmid: &str) -> Result<(), FfiError> {
    if !actor.ws.settings().threads_enabled() {
        return Err(threads_off());
    }
    let deleted = actor
        .rooms
        .rooms
        .get(rid)
        .and_then(|r| r.threads.get(tmid))
        .is_some_and(|t| t.parent_deleted);
    if deleted {
        return Err(gone());
    }
    Ok(())
}

/// A handle of thread `tmid` sent a reply (the also-send default).
pub(super) fn sent_here(actor: &mut Actor, rid: &str, tmid: &str) {
    if let Some(t) = thread_mut(actor, rid, tmid) {
        t.sent_here = true;
    }
}

// --- visibility and marks ---------------------------------------------------

/// `Room.set_visible` on a thread handle: the handle's visibility only.
/// Never the room's: no room mark, no room viewing. A thread shown again
/// fetches a missing or failed parent (not before a rate limit's wait).
pub(super) fn set_visible(actor: &mut Actor, handle: u64, visible: bool) {
    let Some((rid, tmid)) = thread_of(actor, handle) else {
        return;
    };
    let Some(t) = thread_mut(actor, &rid, &tmid) else {
        return;
    };
    let was = t.visible();
    let handle_was = t
        .handles
        .get_mut(&handle)
        .map(|h| std::mem::replace(&mut h.visible, visible));
    let shown = !was && t.visible();
    if was != t.visible() {
        tracing::debug!(server = %actor.sid, rid, tmid, handle, visible, "thread visibility");
    }
    if shown {
        // Shown again: a new viewing of the read rule (reports of hidden
        // handles never count), and an occasion to retry.
        occasion(actor, &rid, &tmid, true);
        if !parent_held(actor, &tmid) {
            fetch_parent(actor, &rid, &tmid);
        }
    } else if visible && handle_was == Some(false) {
        // As `rooms::set_visible`: what this handle reported while it was
        // hidden was ignored, so its host reports again.
        next_viewing(actor, &rid, &tmid);
    }
}

/// `Room.renew_viewing` on a thread handle: a visible one hidden and shown.
pub(super) fn renew_viewing(actor: &mut Actor, handle: u64) {
    let visible = thread_of(actor, handle)
        .and_then(|(rid, tmid)| thread_mut(actor, &rid, &tmid))
        .and_then(|t| t.handles.get(&handle))
        .is_some_and(|h| h.visible);
    if visible {
        set_visible(actor, handle, false);
        set_visible(actor, handle, true);
    }
}

/// The position of thread row `id` that a report counts: a sent reply
/// the thread shows (not pending, not ephemeral), or the parent. `None` for
/// anything else.
fn shown_position(ws: &Workspace, rid: &str, tmid: &str, id: &str) -> Option<Position> {
    let t = ws.thread(tmid).filter(|t| t.rid() == rid)?;
    let shown = dto::shown_filter(ws, rid);
    if let Some(i) = t.get(id) {
        return (!i.is_pending() && !ws.is_ephemeral(rid, id) && shown(&i.message))
            .then(|| position(&i.message));
    }
    t.parent().filter(|p| p.id == id && shown(p)).map(position)
}

/// `Room.message_shown` on a thread handle: row `id` of the thread was on
/// screen. Counted for the read rule only while that handle is visible and
/// for a row it counts ([`shown_position`]): it raises the newest report and
/// settles a fill-in. It never reaches the room's reading state. Ignored
/// while the thread shows saved rows (`TimelineSnapshot::saved_rows`), and
/// when `viewing` is not the number of the thread's current viewing (as
/// `rooms::message_shown`): the host reports again once it laid out the
/// snapshot of the current one. A report that counts asks for the row's call
/// (`calls::shown`).
pub(super) fn message_shown(actor: &mut Actor, handle: u64, id: &str, viewing: u64) {
    let Some((rid, tmid)) = thread_of(actor, handle) else {
        return;
    };
    // The timeline may have been replaced earlier in this batch.
    follow_timeline(actor, &rid, &tmid);
    if thread_mut(actor, &rid, &tmid).map(|t| t.read.viewing) != Some(viewing) {
        tracing::trace!(server = %actor.sid, rid, tmid, handle, "thread row reported: another viewing");
        return;
    }
    if actor
        .ws
        .thread(&tmid)
        .is_some_and(|t| t.rid() == rid && t.has_seeded())
    {
        tracing::trace!(server = %actor.sid, rid, tmid, handle, "thread row reported: saved rows shown");
        return;
    }
    if id.len() > MAX_ID_LEN {
        // Longer than any row's id: unknown, before any lookup.
        tracing::trace!(server = %actor.sid, rid, tmid, handle, "thread row reported: not a row");
        return;
    }
    let Some(at) = shown_position(&actor.ws, &rid, &tmid, id) else {
        // The id is the host's input, not logged.
        tracing::trace!(server = %actor.sid, rid, tmid, handle, "thread row reported: not a row");
        return;
    };
    let Some(t) = thread_mut(actor, &rid, &tmid) else {
        return;
    };
    let ms = at.0;
    if !t.handles.get(&handle).is_some_and(|h| h.visible) {
        tracing::trace!(server = %actor.sid, rid, tmid, handle, id, at = ms, "thread row reported: handle hidden");
        return;
    }
    t.read.seen = t.read.seen.take().max(Some(at));
    t.read.fills.remove(id);
    tracing::trace!(server = %actor.sid, rid, tmid, handle, id, at = ms, "thread row reported");
    crate::account::calls::shown(actor, &rid, Some(&tmid), id);
}

/// `Room.mark_read` on a thread handle: `chat.readThread` now, answered
/// after the server's answer. One request per thread at a time; a call
/// meanwhile waits for the next one.
pub(super) fn explicit_read(actor: &mut Actor, handle: u64, reply: Reply<()>) {
    let Some((rid, tmid)) = thread_of(actor, handle) else {
        return answer(actor, reply, Err(FfiError::UnknownRoom));
    };
    if !actor.is_signed_in() {
        return answer(actor, reply, Err(FfiError::NotSignedIn));
    }
    // A previewed room has nothing to mark.
    if actor.ws.subscription(&rid).is_none() {
        return answer(actor, reply, Ok(()));
    }
    if actor.rest.is_none() {
        return answer(actor, reply, Err(FfiError::NotConnected));
    }
    tracing::debug!(server = %actor.sid, rid, tmid, handle, "explicit thread mark");
    let Some(t) = thread_mut(actor, &rid, &tmid) else {
        return answer(actor, reply, Err(FfiError::UnknownRoom));
    };
    if t.mark.in_flight.is_some() {
        t.mark.queued.push(reply);
        return;
    }
    send_mark(actor, &rid, &tmid, vec![reply]);
}

/// Sends `chat.readThread` for thread `tmid` of `rid`, answered to
/// `waiters` (none for the read rule's mark).
fn send_mark(actor: &mut Actor, rid: &str, tmid: &str, waiters: Vec<Reply<()>>) {
    let Some(rest) = actor.rest.clone() else {
        for w in waiters {
            answer(actor, w, Err(FfiError::NotConnected));
        }
        return;
    };
    let updated = actor
        .ws
        .subscription(rid)
        .and_then(|s| s.updated_at)
        .map(|d| d.timestamp_millis());
    let n = newest(&actor.ws, rid, tmid).0;
    actor.rooms.next_read += 1;
    let read = actor.rooms.next_read;
    let Some(t) = thread_mut(actor, rid, tmid) else {
        return;
    };
    t.mark.in_flight = Some(read);
    t.mark.sending = Some(updated);
    t.mark.n = n;
    t.mark.waiters = waiters;
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let (rid, tmid) = (rid.to_owned(), tmid.to_owned());
    tokio::spawn(async move {
        let result = rest.read_thread(&tmid).await;
        let _ = tx.send(Done::Room(RoomDone::ThreadMarked {
            epoch,
            rid,
            tmid,
            read,
            result,
        }));
    });
}

/// A `chat.readThread` answered: its callers get the answer, a call made
/// meanwhile sends the next one. One that succeeded sets the guard; one
/// that failed keeps the read rule from marking until an occasion or a
/// newer reply (never at once: the network may be down). The rule reads
/// itself again at the end of the batch. One of a thread closed meanwhile
/// settles nothing.
pub(super) fn marked(
    actor: &mut Actor,
    rid: &str,
    tmid: &str,
    read: u64,
    result: rocketchat::Result<()>,
) {
    let result = result.map_err(|e| {
        let error = FfiError::of_action(&e);
        let kind = ErrorInfo::from(&error).kind;
        tracing::debug!(server = %actor.sid, rid, tmid, kind = ?kind, "chat.readThread failed");
        error
    });
    let Some(t) = thread_mut(actor, rid, tmid).filter(|t| t.mark.in_flight == Some(read)) else {
        return;
    };
    t.mark.in_flight = None;
    let sending = t.mark.sending.take();
    let n = t.mark.n.take();
    if result.is_ok() {
        t.mark.guard = sending;
        t.mark.failed = None;
    } else {
        t.mark.failed = Some(n);
    }
    let waiters = std::mem::take(&mut t.mark.waiters);
    let queued = std::mem::take(&mut t.mark.queued);
    for w in waiters {
        answer(actor, w, result.clone());
    }
    if !queued.is_empty() {
        send_mark(actor, rid, tmid, queued);
    }
}

// --- the read rule ------------------------------------------------------------

/// What the read rule reads of the workspace for one open thread.
struct Facts {
    /// The room's subscription lists the thread (`tunread`, `tunreadUser`
    /// or `tunreadGroup`).
    listed: bool,
    /// The subscription's `lr` and `_updatedAt` (ms).
    lr: Option<i64>,
    updated: Option<i64>,
    /// The thread's first page is loaded; a page is loading.
    loaded: bool,
    loading: bool,
    /// N, and the time (ms) of the newest sent reply from someone else
    /// ([`newest`]); read only while the thread is listed.
    n: Option<Position>,
    others: Option<i64>,
    /// The parent's `tlm` (ms), when the parent is known.
    tlm: Option<i64>,
    /// The rule may mark and ask: a visible handle, threads on, not an
    /// omnichannel room, a REST client, not the offline cache, a
    /// subscription.
    can: bool,
    /// The room catches up (row (a)).
    catching_up: bool,
}

/// A stamp: orders the read rule's states, first pages and questions.
fn stamp(actor: &mut Actor) -> u64 {
    actor.rooms.stamps += 1;
    actor.rooms.stamps
}

/// Whether subscription `s` lists thread `tmid` (at most `MAX_ID_LEN`
/// bytes) as unread. One pass over the three lists, no copy.
fn listed(s: &rocketchat::models::Subscription, tmid: &str) -> bool {
    [&s.tunread, &s.tunread_user, &s.tunread_group]
        .into_iter()
        .flatten()
        .flatten()
        .any(|t| t == tmid)
}

/// N, the newest row of thread `tmid` the server sent (the newest reply the
/// thread shows that is not pending, failed or ephemeral; with none, the
/// parent when known and shown), and the newest such reply from someone
/// other than the user (its time in ms).
fn newest(ws: &Workspace, rid: &str, tmid: &str) -> (Option<Position>, Option<i64>) {
    let Some(t) = ws.thread(tmid).filter(|t| t.rid() == rid) else {
        return (None, None);
    };
    let shown = dto::shown_filter(ws, rid);
    let me = ws.user_id();
    let mut sent = t
        .iter()
        .rev()
        .filter(|i| !i.is_pending() && !ws.is_ephemeral(rid, &i.message.id) && shown(&i.message));
    let first = sent.next();
    let n = first
        .map(|i| position(&i.message))
        .or_else(|| t.parent().filter(|p| shown(p)).map(position));
    let others = first
        .into_iter()
        .chain(sent)
        .find(|i| Some(i.message.u.id.as_str()) != me)
        .map(|i| dto::ts_ms(&i.message));
    (n, others)
}

fn facts(actor: &Actor, rid: &str, tmid: &str) -> Facts {
    let ws = &actor.ws;
    let sub = ws.subscription(rid);
    let t = ws.thread(tmid).filter(|t| t.rid() == rid);
    let listed = sub.is_some_and(|s| listed(s, tmid));
    let (n, others) = if listed {
        newest(ws, rid, tmid)
    } else {
        (None, None)
    };
    let room = actor.rooms.rooms.get(rid);
    let visible = room
        .and_then(|r| r.threads.get(tmid))
        .is_some_and(OpenThread::visible);
    let omnichannel = ws
        .room(rid)
        .is_some_and(|e| matches!(e.room_type(), RoomType::Livechat | RoomType::Voip));
    Facts {
        listed,
        lr: sub.and_then(|s| s.lr).map(|d| d.timestamp_millis()),
        updated: sub.and_then(|s| s.updated_at).map(|d| d.timestamp_millis()),
        loaded: t.is_some_and(|t| t.pagination.loaded),
        loading: t.is_some_and(|t| t.pagination.loading_before),
        n,
        others,
        tlm: t
            .and_then(Timeline::parent)
            .and_then(|p| p.tlm)
            .map(|d| d.timestamp_millis()),
        can: visible
            && ws.settings().threads_enabled()
            && !omnichannel
            && actor.rest.is_some()
            && !ws.from_cache()
            && sub.is_some(),
        catching_up: room.is_some_and(|r| r.read.catching_up.is_some()),
    }
}

/// The read rule's state of thread `tmid` (design 3.1): armed when the
/// thread is listed and has none, re-armed when the room's `lr` moved since
/// the rule last read it, cleared when it is not listed. A state armed
/// before the first page is loaded takes `held` when that page applied.
fn read_state(actor: &mut Actor, rid: &str, tmid: &str, f: &Facts) {
    follow_timeline(actor, rid, tmid);
    let newest = f.n.as_ref().map_or(i64::MIN, |n| n.0);
    let since = actor.rooms.stamps + 1;
    let Some(t) = thread_mut(actor, rid, tmid) else {
        return;
    };
    let r = &mut t.read;
    let moved = r.lr.is_some_and(|lr| lr != f.lr);
    r.lr = Some(f.lr);
    if !f.listed {
        r.state = None;
        r.fills.clear();
        return;
    }
    let armed = r.state.is_none() || moved;
    if armed {
        r.state = Some(ThreadState {
            since,
            held: f.loaded.then_some(newest),
            page_before: !f.loaded && f.loading,
        });
    }
    if let Some(st) = r.state.as_mut()
        && st.held.is_none()
        && f.loaded
    {
        // The first page applied: one asked after the state saw every reply
        // saved before its signal; one asked before it may lack it.
        st.held = Some(if st.page_before { newest } else { i64::MIN });
    }
    if armed {
        tracing::trace!(server = %actor.sid, rid, tmid, moved, "thread read state armed");
        actor.rooms.stamps = since;
    }
}

/// The read rule of open thread `tmid` of `rid` (design 3.2), read at the end
/// of every batch: marks (row (d)), asks the server (row (e) once its wait
/// is over) or waits.
fn rule(actor: &mut Actor, rid: &str, tmid: &str) {
    let f = facts(actor, rid, tmid);
    read_state(actor, rid, tmid, &f);
    let now = now(actor);
    let grace = actor.rooms.grace.unwrap_or(UNEXPLAINED_GRACE);
    // A fill-in that is no longer a shown, sent row of the thread (deleted,
    // hidden) waits for no report.
    let fills = thread_mut(actor, rid, tmid)
        .map(|t| std::mem::take(&mut t.read.fills))
        .unwrap_or_default();
    let fills: BTreeSet<String> = fills
        .into_iter()
        .filter(|id| shown_position(&actor.ws, rid, tmid, id).is_some())
        .collect();
    let Some(t) = thread_mut(actor, rid, tmid) else {
        return;
    };
    t.read.fills = fills;
    // Any change of the subscription lifts the guard.
    if t.mark.guard.is_some_and(|g| g != f.updated) {
        t.mark.guard = None;
    }
    // A newer reply is an occasion to retry.
    if t.mark.failed.as_ref().is_some_and(|at| f.n > *at) {
        t.mark.failed = None;
    }
    if t.read.question_failed.as_ref().is_some_and(|at| f.n > *at) {
        t.read.question_failed = None;
    }
    let ready = f.can && t.mark.in_flight.is_none() && t.mark.guard.is_none();
    let Some(st) = t.read.state.filter(|_| ready) else {
        t.read.grace = None;
        return;
    };
    // A reply held newer than what the thread held when the state came: the
    // announced reply has probably arrived, so the question need not wait.
    // It never accounts for the state: a later reply can overtake an
    // earlier one that the preview parser holds back.
    let explained = st.held.is_some_and(|h| f.others.is_some_and(|o| o > h));
    let row = if f.catching_up {
        Row::CatchingUp
    } else if !f.loaded {
        Row::NotLoaded
    } else {
        let asked = t.read.asked.is_some_and(|(s, _)| s > st.since);
        let gap = f
            .tlm
            .is_some_and(|tlm| f.n.as_ref().is_none_or(|n| tlm > n.0))
            && t.read.asked.is_none_or(|(_, at)| at != f.tlm);
        if asked && !gap {
            let reported = f.n.is_some() && t.read.seen >= f.n;
            if reported && t.read.fills.is_empty() {
                Row::Marks
            } else {
                Row::Newest
            }
        } else {
            Row::Unexplained
        }
    };
    if row != Row::Unexplained {
        t.read.grace = None;
    }
    match row {
        Row::Marks if t.mark.failed.is_none() => {
            log_thread_mark(actor, rid, tmid, row, &f, false);
            send_mark(actor, rid, tmid, Vec::new());
        }
        Row::Unexplained => {
            if t.read.asking.is_some() {
                return;
            }
            if t.read.question_failed.is_some() {
                t.read.grace = None;
                return;
            }
            // A re-arm or a new gap does not restart the wait; becoming
            // explained shortens it; the previous answer spaces it.
            let since = t.read.grace.as_ref().map_or(now, |g| g.since);
            let spaced = t.read.answered.map(|a| a + grace);
            let due = if explained {
                now.min(since + grace)
            } else {
                since + grace
            };
            let due = spaced.map_or(due, |s| due.max(s));
            let (over, alive) = t
                .read
                .grace
                .as_ref()
                .filter(|g| g.due == due)
                .map_or((false, false), |g| (g.over, !g.timer.is_finished()));
            if t.read.grace.is_none() {
                tracing::debug!(server = %actor.sid, rid, tmid, explained, "the thread waits for its reply");
            }
            if !over && now < due {
                if !alive {
                    // A new wait, a new end, or its timer went
                    // (`Actor::timers` aborted at a suspension).
                    arm_grace(actor, rid, tmid, since, due, due - now);
                }
                return;
            }
            ask(actor, rid, tmid, &f);
        }
        _ => {}
    }
}

/// Starts (or restarts) the wait of thread `tmid`, begun at `since`, ending
/// at `due`, with `left` of it to run.
fn arm_grace(
    actor: &mut Actor,
    rid: &str,
    tmid: &str,
    since: Instant,
    due: Instant,
    left: Duration,
) {
    actor.rooms.next_grace += 1;
    let seq = actor.rooms.next_grace;
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let (r, tm) = (rid.to_owned(), tmid.to_owned());
    let timer = actor.timers.spawn(async move {
        tokio::time::sleep(left).await;
        let _ = tx.send(Done::Room(RoomDone::ThreadGraceOver {
            epoch,
            rid: r,
            tmid: tm,
            seq,
        }));
    });
    let grace = ThreadGrace {
        since,
        due,
        seq,
        over: false,
        timer,
    };
    match thread_mut(actor, rid, tmid) {
        Some(t) => t.read.grace = Some(grace),
        None => drop(grace),
    }
}

/// The grace period `seq` of thread `tmid` ended: the rule asks at the end
/// of the batch.
pub(super) fn grace_over(actor: &mut Actor, rid: &str, tmid: &str, seq: u64) {
    if let Some(g) = thread_mut(actor, rid, tmid)
        .and_then(|t| t.read.grace.as_mut())
        .filter(|g| g.seq == seq)
    {
        g.over = true;
    }
}

/// The question (row (e)): the thread's newest replies, newest first. One
/// at a time; the next not before a grace period from its answer.
fn ask(actor: &mut Actor, rid: &str, tmid: &str, f: &Facts) {
    let Some(rest) = actor.rest.clone() else {
        return;
    };
    let stamp = stamp(actor);
    actor.rooms.next_question += 1;
    let question = actor.rooms.next_question;
    let Some(t) = thread_mut(actor, rid, tmid) else {
        return;
    };
    t.read.grace = None;
    t.read.asking = Some(Asking {
        question,
        stamp,
        tlm: f.tlm,
        n: f.n.clone(),
    });
    log_thread_mark(actor, rid, tmid, Row::Unexplained, f, true);
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let (rid, tmid) = (rid.to_owned(), tmid.to_owned());
    tokio::spawn(async move {
        let result = rest.thread_messages_latest(&tmid, 0, QUESTION_SIZE).await;
        let _ = tx.send(Done::Room(RoomDone::ThreadAsked {
            epoch,
            rid,
            tmid,
            question,
            result,
        }));
    });
}

/// An open thread before messages of its room are applied ([`filled`]).
pub(super) struct ThreadBefore {
    tmid: String,
    /// Its newest reply ([`newest`]).
    n: Option<Position>,
    /// It showed a reply being sent.
    pending: bool,
    /// The replies of someone else among the messages that it did not hold.
    new: Vec<String>,
}

/// [`ThreadBefore`] of every open thread of `rid`, before `messages` of that
/// room are applied.
pub(super) fn before<'a>(
    actor: &Actor,
    rid: &str,
    messages: impl IntoIterator<Item = &'a Message> + Clone,
) -> Vec<ThreadBefore> {
    tmids(actor, rid)
        .iter()
        .map(|tmid| thread_before(actor, rid, tmid, messages.clone()))
        .collect()
}

fn thread_before<'a>(
    actor: &Actor,
    rid: &str,
    tmid: &str,
    messages: impl IntoIterator<Item = &'a Message>,
) -> ThreadBefore {
    let t = actor.ws.thread(tmid);
    let me = actor.ws.user_id();
    let new = messages
        .into_iter()
        .filter(|m| m.rid == rid && m.tmid.as_deref() == Some(tmid) && m.id.len() <= MAX_ID_LEN)
        .filter(|m| me != Some(m.u.id.as_str()) && t.is_none_or(|t| t.get(&m.id).is_none()))
        .map(|m| m.id.clone())
        .collect();
    ThreadBefore {
        tmid: tmid.to_owned(),
        n: newest(&actor.ws, rid, tmid).0,
        pending: t.is_some_and(|t| t.pending().next().is_some()),
        new,
    }
}

/// The messages of `b` were applied: the replies that took their place at or
/// below the thread's newest make a new number of the viewing, and those at or
/// below its newest report are fill-ins.
pub(super) fn filled(actor: &mut Actor, rid: &str, b: &ThreadBefore) {
    let mut new: Vec<(Position, &String)> = b
        .new
        .iter()
        .filter_map(|id| Some((shown_position(&actor.ws, rid, &b.tmid, id)?, id)))
        .collect();
    new.sort_unstable();
    if (new.iter()).any(|(at, _)| b.pending || b.n.as_ref().is_some_and(|n| at <= n)) {
        // A report still to come of rows laid out without it says nothing of
        // it: the host reports the new layout.
        next_viewing(actor, rid, &b.tmid);
    }
    let Some(t) = thread_mut(actor, rid, &b.tmid) else {
        return;
    };
    let read = &mut t.read;
    let room = (QUESTION_SIZE as usize).saturating_sub(read.fills.len());
    let below = |at: &Position| read.seen.as_ref().is_some_and(|s| at <= s);
    let fills = new.iter().filter(|(at, _)| below(at)).take(room);
    read.fills.extend(fills.map(|(_, id)| (*id).clone()));
}

/// The server answered question `question` of thread `tmid`, taken only by
/// the open thread that asked it. Its replies are applied as the stream's
/// are; the state counts as asked. A reply of someone else it brought that
/// the thread did not hold, shown and sent, at or below the newest report
/// is a fill-in: the mark waits for its report. A failure (its kind logged)
/// leaves the thread waiting until an occasion or a newer reply.
pub(super) fn asked(
    actor: &mut Actor,
    rid: &str,
    tmid: &str,
    question: u64,
    result: rocketchat::Result<Paginated<Message>>,
) {
    let now = now(actor);
    let Some(t) = thread_mut(actor, rid, tmid) else {
        return;
    };
    let Some(asked) = t.read.asking.take_if(|a| a.question == question) else {
        return;
    };
    t.read.answered = Some(now);
    match result {
        Ok(page) => {
            t.read.answered_read(asked.stamp, asked.tlm);
            let replies = page.items.len();
            let before = thread_before(actor, rid, tmid, &page.items);
            for m in page.items {
                // Only the replies of this thread: a server answering
                // anything else is not taken at its word.
                if m.rid == rid && m.tmid.as_deref() == Some(tmid) && m.id.len() <= MAX_ID_LEN {
                    actor.ws.apply_message(m);
                }
            }
            filled(actor, rid, &before);
            let filled = thread_mut(actor, rid, tmid).map_or(0, |t| t.read.fills.len());
            tracing::debug!(server = %actor.sid, rid, tmid, replies, filled, "thread question answered");
        }
        Err(e) => {
            // At the N it asked with: a reply that came meanwhile is a newer
            // one.
            t.read.question_failed = Some(asked.n);
            let kind = ErrorInfo::from(&FfiError::of_action(&e)).kind;
            tracing::debug!(server = %actor.sid, rid, tmid, kind = ?kind, "thread question failed");
        }
    }
}

/// The debug line of an automatic thread mark (`question` false) or a
/// question about to go out: the row, the thread's id, the positions the
/// rule judged by (`held`, the newest reported, N, the parent's `tlm`) and
/// the number of fill-ins. Ids, times and counts only: no text, no name, no
/// fill-in's id.
fn log_thread_mark(actor: &Actor, rid: &str, tmid: &str, row: Row, f: &Facts, question: bool) {
    if !tracing::enabled!(tracing::Level::DEBUG) {
        return;
    }
    let Some(t) = actor.rooms.rooms.get(rid).and_then(|r| r.threads.get(tmid)) else {
        return;
    };
    let held = t.read.state.and_then(|s| s.held).filter(|h| *h != i64::MIN);
    let row = match row {
        Row::CatchingUp => "a",
        Row::NotLoaded => "b",
        Row::Newest => "c",
        Row::Marks => "d",
        Row::Unexplained => "e",
    };
    let ms = |p: &Option<Position>| p.as_ref().map(|p| p.0);
    let (seen, n, tlm, filled) = (ms(&t.read.seen), ms(&f.n), f.tlm, t.read.fills.len());
    if question {
        tracing::debug!(server = %actor.sid, rid, tmid, row, held = ?held, newest = ?seen, n = ?n, tlm = ?tlm, filled, "thread question");
    } else {
        tracing::debug!(server = %actor.sid, rid, tmid, row, held = ?held, newest = ?seen, n = ?n, tlm = ?tlm, filled, "automatic thread mark");
    }
}

// --- publishing -------------------------------------------------------------

/// Publishes the snapshot of every open thread of `room` whose input
/// changed, and the current one to handles that have none yet.
pub(super) fn publish(
    ws: &Workspace,
    url: &ServerUrl,
    rid: &str,
    room: &mut OpenRoom,
    failed: &HashMap<String, FailedSend>,
    c: &Common<'_>,
) {
    let (room_rev, failed_rev) = (room.room_rev, room.failed_rev);
    for (tmid, t) in &mut room.threads {
        let timeline = ws.thread(tmid).filter(|th| th.rid() == rid);
        let parent_error = match &t.parent {
            ParentState::Failed { error, .. } => Some(ErrorInfo::from(error)),
            _ => None,
        };
        let parent_loading =
            timeline.is_some_and(|th| th.parent().is_none()) && t.parent.loading(c.connecting);
        let key = ThreadKey {
            epoch: c.epoch,
            timeline: timeline.map(|th| (th.epoch(), th.version())),
            revisions: c.revisions,
            presence: c.presence,
            typing: ws.typing().label(rid, Some(tmid), c.now, ws.username()),
            room_rev,
            failed_rev,
            history_error: t.history_error.clone(),
            parent_error: parent_error.clone(),
            parent_loading,
            sent_here: t.sent_here,
            viewing: t.read.viewing,
            real_names: c.real_names,
            scheme: c.scheme,
            e2e_rev: c.e2e_rev,
            calls_rev: c.calls_rev,
        };
        if t.key.as_ref() != Some(&key) {
            let parent = timeline.and_then(Timeline::parent);
            let stamp = parent
                .and_then(|p| p.updated_at)
                .map(|d| d.timestamp_millis());
            // An encrypted parent's title is made again: it may have been
            // decrypted since.
            let encrypted = parent.is_some_and(Message::is_encrypted);
            let title = match &t.title {
                Some((s, title))
                    if s.is_some() && *s == stamp && parent.is_some() && !encrypted =>
                {
                    title.clone()
                }
                _ => {
                    let title = dto::thread_title(parent, c.shown);
                    t.title = Some((stamp, title.clone()));
                    title
                }
            };
            let snapshot = dto::thread_snapshot(&dto::ThreadInput {
                ws,
                url,
                rid,
                tmid,
                failed,
                history_error: t.history_error.as_ref(),
                parent_error,
                parent_loading,
                real_names: c.real_names,
                now: c.now,
                scheme: c.scheme,
                viewing: t.read.viewing,
                title,
                also_send_default: also_send_default(ws, timeline, t.sent_here),
                shown: c.shown,
                calls: c.calls,
                on_disk: c.on_disk,
            });
            t.key = Some(key);
            if let Some(s) = snapshot
                && t.last.as_deref() != Some(&s)
            {
                let s = Arc::new(s);
                for h in t.handles.values_mut() {
                    h.fresh = false;
                    h.shared.timeline.put(s.clone());
                }
                t.last = Some(s);
            }
        }
        if let Some(s) = &t.last {
            for h in t.handles.values_mut().filter(|h| h.fresh) {
                h.fresh = false;
                h.shared.timeline.put(s.clone());
            }
        }
    }
}

/// `ThreadInfo.also_send_default`: unknown until the reply count is (the
/// parent known, or the first page in); then the user's preference, under
/// `default` on only for a thread without replies that no handle of it
/// replied to since it was opened.
fn also_send_default(ws: &Workspace, t: Option<&Timeline>, sent_here: bool) -> Option<bool> {
    let t = t?;
    let parent = t.parent();
    if parent.is_none() && !t.pagination.loaded {
        return None;
    }
    let loaded = t.iter().filter(|i| !i.is_pending()).count() as u64;
    let count = parent.and_then(|p| p.tcount).unwrap_or(0).max(loaded);
    let on = compose::also_send_default(ws, Some(count));
    Some(on && !(sent_here && compose::also_send_preference(ws) != "always"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use rocketchat::models::Paginated;
    use rustket_core::cache::{CachedTimeline, TimelineKey};
    use rustket_core::workspace::ConnectionState;

    use super::*;
    use crate::account::actor::tests::{app, next_done};
    use crate::account::cache;
    use crate::account::cache::tests::{live_actor, message, save_timeline};
    use crate::room::{RoomObserver, RoomShared};

    /// A parent not asked for is on its way only while a session is being
    /// made: offline, or after a refused start, nothing asks for it.
    #[test]
    fn a_parent_nobody_asks_for_is_not_loading() {
        let failed = ParentState::Failed {
            error: FfiError::NotConnected,
            not_before: None,
        };
        for (state, connecting, offline) in [
            (ParentState::Fetching(1), true, true),
            (ParentState::Unknown, true, false),
            (ParentState::Known, false, false),
            (failed, false, false),
        ] {
            assert_eq!(
                (state.loading(true), state.loading(false)),
                (connecting, offline)
            );
        }
    }

    struct Quiet;

    impl RoomObserver for Quiet {
        fn on_timeline(&self, _: TimelineSnapshot) -> Result<(), FfiError> {
            Ok(())
        }
        fn on_closed(&self, _: crate::dto::timeline::RoomClosedReason) -> Result<(), FfiError> {
            Ok(())
        }
        fn on_uploads(&self, _: Vec<crate::dto::upload::UploadRow>) -> Result<(), FfiError> {
            Ok(())
        }
    }

    /// Reply `id` of thread `p1` in room `r1`, at `ts` (ms).
    fn reply(id: &str, ts: i64) -> Message {
        let mut m = message(id);
        m.tmid = Some("p1".into());
        m.ts = rocketchat::RcDate::from_millis(ts);
        m
    }

    /// The published `parent_loading` follows the connection while nobody
    /// asks for the parent, and a held parent ends it with its fetch still
    /// in flight. Seen to catch: any open room taken as connecting, and the
    /// held parent not looked at.
    #[test]
    fn the_published_parent_loading_follows_the_connection_and_the_parent() {
        let (_rk, app, _listener) = app();
        let mut actor = live_actor(&app, "thread-parent-loading");
        assert!(actor.rest.is_none());
        let _rt = runtime::runtime().unwrap().enter();
        let shared = RoomShared::new(actor.shared.notify_handle(), Arc::new(Quiet));
        // Opened as from a reply: the parent is not held.
        finish(&mut actor, "r1", "p1", None, 1, shared.clone()).unwrap();
        let published = |actor: &mut Actor| {
            super::super::publish(actor);
            let s = shared.timeline.get().unwrap();
            let thread = s.thread.as_ref().unwrap();
            assert_eq!(thread.parent_error, None);
            (thread.parent.is_some(), thread.parent_loading)
        };
        let reconnecting = ConnectionState::Reconnecting {
            attempt: 1,
            reason: None,
        };
        for (connection, loading) in [
            (ConnectionState::Disconnected, false),
            (ConnectionState::Connecting, true),
            (ConnectionState::Connected, false),
            (reconnecting, true),
            (ConnectionState::Disconnected, false),
        ] {
            let name = format!("{connection:?}");
            actor.ws.apply_connection(connection);
            assert_eq!(published(&mut actor), (false, loading), "{name}");
        }
        set_parent(&mut actor, "r1", "p1", ParentState::Fetching(7));
        assert_eq!(published(&mut actor), (false, true));
        // The stream brings the parent before the fetch answers.
        actor.ws.apply_message(message("p1"));
        assert!(parent_fetching(&actor, "r1", "p1"));
        assert_eq!(published(&mut actor), (true, false));
    }

    /// The published rows of a thread exist once: its handles' slots and
    /// the actor's last snapshot share them, also for a handle opened later;
    /// an unchanged snapshot is not published again. Seen to catch: a copy
    /// per handle, and a publish of an equal snapshot.
    #[test]
    fn the_handles_of_a_thread_share_the_published_rows() {
        let (_rk, app, _listener) = app();
        let mut actor = live_actor(&app, "thread-rows-shared");
        actor.ws.open_room("r1");
        let cursor = actor.ws.begin_load_older("r1").unwrap();
        actor
            .ws
            .finish_load_older("r1", cursor, Ok(vec![message("p1")]));
        let _rt = runtime::runtime().unwrap().enter();
        let handle = |actor: &mut Actor, n| {
            let shared = RoomShared::new(actor.shared.notify_handle(), Arc::new(Quiet));
            let (tx, _rx) = tokio::sync::oneshot::channel();
            open(actor, "r1".into(), "p1".into(), n, shared.clone(), tx);
            super::super::publish(actor);
            shared
        };
        let first = handle(&mut actor, 1);
        let second = handle(&mut actor, 2);
        // A change of the thread: its page.
        actor.ws.begin_load_thread("p1").unwrap();
        actor.ws.finish_load_thread(
            "p1",
            Ok(Paginated {
                items: vec![reply("p1-r1", 2_000)],
                count: 1,
                offset: 0,
                total: 1,
                raw_len: 1,
                refused: 0,
                dropped: 0,
            }),
        );
        super::super::publish(&mut actor);
        let third = handle(&mut actor, 3);
        let shared = |actor: &Actor| {
            let last = actor.rooms.rooms["r1"].threads["p1"].last.clone().unwrap();
            for h in [&first, &second, &third] {
                assert!(Arc::ptr_eq(&last, &h.timeline.get().unwrap()), "a copy");
            }
            last
        };
        let last = shared(&actor);
        assert_eq!(last.rows.len(), 1);
        actor.rooms.rooms.get_mut("r1").unwrap().room_rev += 1;
        super::super::publish(&mut actor);
        assert!(Arc::ptr_eq(&last, &shared(&actor)), "published unchanged");
    }

    /// While thread `p1` shows
    /// saved replies (a live account that is not connected, so not the
    /// offline cache), a report records nothing; once the first page
    /// replaced them, a report counts. Seen to catch: the thread's guard
    /// removed, or keyed on `from_cache()`.
    #[test]
    fn thread_reports_of_saved_rows_change_nothing() {
        let (_rk, app, _listener) = app();
        let mut actor = live_actor(&app, "thread-seen-saved");
        let parent = message("p1");
        let replies = vec![reply("p1-r1", 2_000), reply("p1-r2", 3_000)];
        // The parent is a row of the room.
        actor.ws.open_room("r1");
        let cursor = actor.ws.begin_load_older("r1").unwrap();
        actor
            .ws
            .finish_load_older("r1", cursor, Ok(vec![parent.clone()]));
        save_timeline(
            &actor,
            CachedTimeline {
                key: TimelineKey::thread("r1", "p1"),
                parent: Some(parent),
                messages: replies.clone(),
            },
        );
        let shared = RoomShared::new(actor.shared.notify_handle(), Arc::new(Quiet));
        let (tx, _rx) = tokio::sync::oneshot::channel();
        {
            let _rt = runtime::runtime().unwrap().enter();
            open(&mut actor, "r1".into(), "p1".into(), 1, shared, tx);
            assert!(
                actor.rooms.handles.contains_key(&1),
                "the thread did not open"
            );
            cache::pass(&mut actor);
        }
        let Done::Cache(seed) = next_done(&mut actor) else {
            panic!("not the seed");
        };
        cache::done(&mut actor, seed);
        assert!(!actor.ws.from_cache());
        assert!(actor.ws.thread("p1").is_some_and(Timeline::has_seeded));
        let seen = |a: &Actor| a.rooms.rooms["r1"].threads["p1"].read.seen.clone();
        let viewing = |a: &Actor| a.rooms.rooms["r1"].threads["p1"].read.viewing;
        let _rt = runtime::runtime().unwrap().enter();
        set_visible(&mut actor, 1, true);
        let saved = viewing(&actor);
        message_shown(&mut actor, 1, "p1-r2", saved);
        assert_eq!(seen(&actor), None, "a saved reply was recorded as seen");

        // The first page replaces them.
        actor.ws.begin_load_thread("p1").unwrap();
        actor.ws.finish_load_thread(
            "p1",
            Ok(Paginated {
                items: replies,
                count: 2,
                offset: 0,
                total: 2,
                raw_len: 2,
                refused: 0,
                dropped: 0,
            }),
        );
        assert!(!actor.ws.thread("p1").is_some_and(Timeline::has_seeded));
        // Laid out from the saved rows, handled after the page: nothing.
        message_shown(&mut actor, 1, "p1-r2", saved);
        assert_eq!(seen(&actor), None, "a report of the saved layout counted");
        let now = viewing(&actor);
        message_shown(&mut actor, 1, "p1-r2", now);
        assert_eq!(seen(&actor), Some((3_000, "p1-r2".into())));
    }
}
