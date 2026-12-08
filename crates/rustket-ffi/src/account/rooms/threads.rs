//! Open threads (design F4, part 1): `Account.open_thread`, thread handles,
//! the parent fetch, the thread's pages, replies and the mark by call.
//!
//! A thread is a `Room` handle on an [`OpenThread`] in its room's
//! [`OpenRoom::threads`]. The room stays open under its threads ("kept"
//! when it has no room handle of its own): its watch brings deletions and
//! typing, its timeline the sync mark. A thread is never marked read by
//! itself in this version: `Room.mark_read` on a thread handle sends
//! `chat.readThread`, nothing else does (the read rule is a later change,
//! [`changed`] and [`message_shown`] are where it hooks in).

use super::*;
use rustket_core::Workspace;
use rustket_core::timeline::{Timeline, TimelineItem};

use crate::dto::text::LocalizedText;
use crate::error::is_message_gone;

/// Replies a thread page asks for (`chat.getThreadMessages`, never 0).
const PAGE_SIZE: u64 = 50;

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
    /// `load_older` callers waiting for a parent fetch (no page was left).
    parent_waiters: Vec<Reply<bool>>,
    /// A handle of the thread sent a reply since it was opened (the
    /// also-send default turns off under `default`).
    sent_here: bool,
    /// The title and the parent's `_updatedAt` (ms) it was made from.
    title: Option<(Option<i64>, LocalizedText)>,
    key: Option<ThreadKey>,
    last: Option<TimelineSnapshot>,
    mark: Mark,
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

/// `Room.mark_read` on the thread's handles: one `chat.readThread` at a
/// time, a call meanwhile waits for the next one.
#[derive(Default)]
struct Mark {
    in_flight: Option<u64>,
    waiters: Vec<Reply<()>>,
    queued: Vec<Reply<()>>,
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
    sent_here: bool,
    real_names: Option<bool>,
    scheme: IndicatorScheme,
}

/// The parts of a snapshot key every open thread of a room shares with it.
pub(super) struct Common {
    pub(super) epoch: u64,
    pub(super) revisions: [u64; 5],
    pub(super) presence: u64,
    pub(super) real_names: Option<bool>,
    pub(super) scheme: IndicatorScheme,
    pub(super) now: Instant,
}

fn gone() -> FfiError {
    FfiError::Refused {
        refusal: Refusal::MessageGone,
    }
}

fn threads_off() -> FfiError {
    FfiError::Refused {
        refusal: Refusal::ThreadsOff,
    }
}

// --- opening ----------------------------------------------------------------

/// Refusals 1 to 3 of `open_thread`, checked at the call and again when a
/// fetch answers.
fn room_checks(actor: &Actor, rid: &str) -> Result<(), FfiError> {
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
/// room's timeline, the open threads of the room (replies and parents),
/// then a thread already open on that id.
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

fn set_parent(actor: &mut Actor, rid: &str, tmid: &str, state: ParentState) {
    if let Some(t) = thread_mut(actor, rid, tmid) {
        t.parent = state;
    }
}

/// A session became ready, reconnected or finished a sync (as the room's
/// `on_reconnect`): every open thread of `rid` gets its timeline back, its
/// first page again when it is missing or failed, and a missing or failed
/// parent fetched (not before a rate limit's wait).
pub(super) fn on_reconnect(actor: &mut Actor, rid: &str) {
    for tmid in tmids(actor, rid) {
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

/// After each batch, for the open threads of `rid`: a parent the timeline
/// lost (a deletion: a reset keeps it) is fetched once to tell whether the
/// thread still exists, and replies are refused meanwhile; a parent that
/// arrived ends that. The read rule (a later change) hooks in here.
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
    }
}

// --- the parent -------------------------------------------------------------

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
/// the newest reply).
fn start_page(actor: &mut Actor, rid: &str, tmid: &str) -> PageStart {
    let Some(rest) = actor.rest.clone() else {
        return PageStart::NoRest;
    };
    let Some((offset, ticket)) = actor.ws.begin_load_thread_ticket(tmid) else {
        return PageStart::Nothing;
    };
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let (rid, tmid) = (rid.to_owned(), tmid.to_owned());
    tokio::spawn(async move {
        let result = rest.thread_messages_latest(&tmid, offset, PAGE_SIZE).await;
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
/// A page that shows nothing new (hidden replies) asks the next at once.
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
    let before = shown_replies(actor, rid, tmid);
    if !actor.ws.finish_load_thread_ticket(tmid, ticket, result) {
        // A page of an earlier timeline (reset, closed, reopened).
        release_older(actor, rid, tmid);
        return;
    }
    let after = shown_replies(actor, rid, tmid);
    let Some(t) = thread_mut(actor, rid, tmid) else {
        return;
    };
    t.history_error = error.as_ref().map(ErrorInfo::from);
    if let Some(e) = error {
        let waiters = std::mem::take(&mut t.older);
        for w in waiters {
            answer(actor, w, Err(e.clone()));
        }
        // `error-invalid-message`: the parent may be gone, or the refusal
        // passing; only its fetch tells.
        if e == gone() {
            fetch_parent(actor, rid, tmid);
        }
        return;
    }
    let more = actor
        .ws
        .thread(tmid)
        .is_some_and(|t| t.pagination.has_more_before);
    if after <= before && more && start_page(actor, rid, tmid) == PageStart::Started {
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
    if let Some(h) = t.handles.get_mut(&handle) {
        h.visible = visible;
    }
    let shown = !was && t.visible();
    if was != t.visible() {
        tracing::debug!(server = %actor.sid, rid, tmid, handle, visible, "thread visibility");
    }
    // The read rule's viewing starts here (a later change).
    if shown && !parent_held(actor, &tmid) {
        fetch_parent(actor, &rid, &tmid);
    }
}

/// `Room.message_shown` on a thread handle: accepted and, until the read
/// rule exists, unused. It never reaches the room's reading state.
pub(super) fn message_shown(actor: &mut Actor, handle: u64, id: &str) {
    let Some((rid, tmid)) = thread_of(actor, handle) else {
        return;
    };
    if id.len() > MAX_ID_LEN {
        return;
    }
    // The read rule (a later change) counts the report here.
    tracing::trace!(server = %actor.sid, rid, tmid, handle, "thread row reported");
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

fn send_mark(actor: &mut Actor, rid: &str, tmid: &str, waiters: Vec<Reply<()>>) {
    let Some(rest) = actor.rest.clone() else {
        for w in waiters {
            answer(actor, w, Err(FfiError::NotConnected));
        }
        return;
    };
    actor.rooms.next_read += 1;
    let read = actor.rooms.next_read;
    let Some(t) = thread_mut(actor, rid, tmid) else {
        return;
    };
    t.mark.in_flight = Some(read);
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
/// meanwhile sends the next one. One of a thread closed meanwhile settles
/// nothing.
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
    let waiters = std::mem::take(&mut t.mark.waiters);
    let queued = std::mem::take(&mut t.mark.queued);
    for w in waiters {
        answer(actor, w, result.clone());
    }
    if !queued.is_empty() {
        send_mark(actor, rid, tmid, queued);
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
    failed: &HashMap<String, ErrorInfo>,
    c: &Common,
) {
    let (room_rev, failed_rev) = (room.room_rev, room.failed_rev);
    for (tmid, t) in &mut room.threads {
        let timeline = ws.thread(tmid).filter(|th| th.rid() == rid);
        let parent_error = match &t.parent {
            ParentState::Failed { error, .. } => Some(ErrorInfo::from(error)),
            _ => None,
        };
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
            sent_here: t.sent_here,
            real_names: c.real_names,
            scheme: c.scheme,
        };
        if t.key.as_ref() != Some(&key) {
            let parent = timeline.and_then(Timeline::parent);
            let stamp = parent
                .and_then(|p| p.updated_at)
                .map(|d| d.timestamp_millis());
            let title = match &t.title {
                Some((s, title)) if s.is_some() && *s == stamp && parent.is_some() => title.clone(),
                _ => {
                    let title = dto::thread_title(parent);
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
                real_names: c.real_names,
                now: c.now,
                scheme: c.scheme,
                title,
                also_send_default: also_send_default(ws, timeline, t.sent_here),
            });
            t.key = Some(key);
            if let Some(s) = snapshot
                && t.last.as_ref() != Some(&s)
            {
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
