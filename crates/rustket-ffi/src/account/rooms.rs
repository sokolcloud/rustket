//! Open rooms (design 3.8, 3.9): opening and closing, the room watch, history
//! pages, sending, reading, publishing timelines, and downloading assets.
//!
//! A room is open while it has at least one handle (`crate::room::Room`).
//! The workspace timeline, the watch, the history pages and the read marks
//! are per room; the observer, the slot and the visibility per handle. Every
//! reply of a room command and every `on_closed` waits in
//! `RoomsState::answers` until the batch's timelines, account state and room
//! list are published ([`flush`]), so a caller never sees an answer before
//! the state that shows it.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use rocketchat::models::{Message, OutgoingMessage, RoomType};
use rocketchat::rest::HistoryCursor;
use rocketchat::session::{RoomWatch, log_safe};
use rocketchat::{RestClient, ServerUrl};
use rustket_core::Dirty;
use rustket_core::e2e::outgoing::{self, Mode};
use rustket_core::permissions::{self, PostBlock};
use rustket_core::reads::{mark_clears, newest_from_others};
use rustket_core::timeline::{DeliveryState, PageTicket};
use rustket_core::typing::TypingLabel;
use rustket_core::workspace::Changes;
use tokio::sync::oneshot;

use super::Account;
use super::actor::{Actor, Cmd, Done, Reply};
use crate::dto::timeline::{self as dto, Asset, RoomClosedReason, TimelineInput, TimelineSnapshot};
use crate::error::ErrorInfo;
use crate::room::{Room, RoomObserver, RoomShared};
use crate::{FfiError, runtime};

/// The most `Account.fetch_asset` reads.
const MAX_ASSET_BYTES: u64 = 8 * 1024 * 1024;

/// The longest `Account.fetch_asset` takes, on top of the limit between reads.
const ASSET_DEADLINE: Duration = Duration::from_secs(120);

/// Query parameters that carry credentials; removed from an asset URL so
/// that the download always runs as this account.
const CREDENTIAL_PARAMS: [&str; 4] = ["rc_uid", "rc_token", "rc_rid", "rc_room_type"];

/// Room commands, sent by `Account.open_room` and the `Room` handles.
pub(crate) enum RoomCmd {
    Open {
        rid: String,
        handle: u64,
        shared: Arc<RoomShared>,
        reply: Reply<()>,
    },
    Close {
        handle: u64,
    },
    Visible {
        handle: u64,
        visible: bool,
    },
    Older {
        handle: u64,
        reply: Reply<bool>,
    },
    Send {
        handle: u64,
        text: String,
        reply: Reply<String>,
    },
    Retry {
        handle: u64,
        id: String,
        reply: Reply<()>,
    },
    Discard {
        handle: u64,
        id: String,
    },
    Read {
        handle: u64,
        threads: bool,
        reply: Reply<()>,
    },
    /// The account's REST client, for `fetch_asset`.
    Rest {
        reply: Reply<RestClient>,
    },
}

/// Results of spawned room work. Watches are checked against the session
/// generation, everything else against the workspace epoch only.
pub(crate) enum RoomDone {
    Watched {
        generation: u64,
        rid: String,
        result: Box<rocketchat::Result<RoomWatch>>,
    },
    Page {
        epoch: u64,
        rid: String,
        ticket: PageTicket,
        cursor: HistoryCursor,
        result: rocketchat::Result<Vec<Message>>,
    },
    Sent {
        epoch: u64,
        rid: String,
        id: String,
        result: Box<rocketchat::Result<Message>>,
    },
    MarkedRead {
        epoch: u64,
        rid: String,
        /// The number of the request (`RoomsState::next_read`).
        read: u64,
        result: rocketchat::Result<()>,
    },
}

type Answer = Box<dyn FnOnce() + Send>;

/// The open rooms, their watches and the failed sends.
#[derive(Default)]
pub(super) struct RoomsState {
    rooms: BTreeMap<String, OpenRoom>,
    /// Handle number to its room.
    handles: HashMap<u64, String>,
    /// Failed sends by room, then message id; kept after a room closes (its
    /// pending messages stay in the workspace) while the message is failed.
    failed: HashMap<String, HashMap<String, ErrorInfo>>,
    /// Orders handles by opening (`kept_unread`).
    next_seq: u64,
    /// Numbers read requests (`ReadState::in_flight`).
    next_read: u64,
    /// The shared settings read for `prefs_rev`.
    prefs: Option<(u64, Prefs)>,
    /// Replies and `on_closed` calls held until the batch is published.
    answers: Vec<Answer>,
}

struct Handle {
    shared: Arc<RoomShared>,
    visible: bool,
    seq: u64,
    /// Nothing was published to it yet.
    fresh: bool,
}

/// What a timeline snapshot was last built from.
#[derive(Clone, PartialEq, Eq)]
struct Key {
    epoch: u64,
    timeline: Option<((u64, u64), u64)>,
    /// `SETTINGS`, `PERMISSIONS`, `ROLES`, `EMOJI`, `ME`, each on its own
    /// (see `view.rs`).
    revisions: [u64; 5],
    /// The `PRESENCE` revision in a direct room (its header shows the
    /// partner's presence), 0 elsewhere.
    presence: u64,
    /// The room's typing line.
    typing: Option<TypingLabel>,
    room_rev: u64,
    failed_rev: u64,
    history_error: Option<ErrorInfo>,
    real_names: Option<bool>,
}

#[derive(Default)]
struct OpenRoom {
    handles: BTreeMap<u64, Handle>,
    /// The watch and the session generation it belongs to.
    watch: Option<(u64, RoomWatch)>,
    /// A watch is being obtained under this session generation.
    watching: Option<u64>,
    /// The error of the last history page, while the timeline shows it failed.
    history_error: Option<ErrorInfo>,
    /// `load_older` callers waiting for the page in flight.
    older: Vec<Reply<bool>>,
    /// Grows whenever the room's entry (room, subscription) changed.
    room_rev: u64,
    /// Grows with every change of the room's failed sends.
    failed_rev: u64,
    key: Option<Key>,
    last: Option<TimelineSnapshot>,
    /// The timeline epoch at the first open: history loaded under it counts
    /// as seen by the read mark of the open.
    open_epoch: Option<(u64, u64)>,
    read: ReadState,
}

/// The desktop's read-mark bookkeeping (`RoomView`), without a viewport.
#[derive(Default)]
struct ReadState {
    /// The number of the request in flight.
    in_flight: Option<u64>,
    /// Callers of the request in flight.
    waiters: Vec<Reply<()>>,
    /// An automatic mark was asked for meanwhile.
    again: bool,
    /// An explicit mark asked for meanwhile (with threads when any caller
    /// asked so) and its callers.
    queued: Option<(bool, Vec<Reply<()>>)>,
    /// The room was unread when a handle was opened and not marked since.
    on_show: bool,
    /// Newest message from others (ms) counted as read.
    marked_upto: Option<i64>,
    /// `marked_upto` and `on_show` before the request in flight.
    undo: Option<(Option<i64>, bool)>,
}

impl OpenRoom {
    fn visible(&self) -> bool {
        self.handles.values().any(|h| h.visible)
    }

    /// The callers waiting for a page and for read marks.
    fn take_waiters(&mut self) -> (Vec<Reply<bool>>, Vec<Reply<()>>) {
        let mut reads = std::mem::take(&mut self.read.waiters);
        if let Some((_, w)) = self.read.queued.take() {
            reads.extend(w);
        }
        (std::mem::take(&mut self.older), reads)
    }
}

fn answer<T: Send + 'static>(actor: &mut Actor, reply: Reply<T>, result: Result<T, FfiError>) {
    actor.rooms.answers.push(Box::new(move || {
        let _ = reply.send(result);
    }));
}

pub(super) fn handle(actor: &mut Actor, cmd: RoomCmd) {
    match cmd {
        RoomCmd::Open {
            rid,
            handle,
            shared,
            reply,
        } => {
            let r = open(actor, rid, handle, shared);
            answer(actor, reply, r);
        }
        RoomCmd::Close { handle } => close_handle(actor, handle),
        RoomCmd::Visible { handle, visible } => set_visible(actor, handle, visible),
        RoomCmd::Older { handle, reply } => older(actor, handle, reply),
        RoomCmd::Send {
            handle,
            text,
            reply,
        } => {
            let r = send(actor, handle, &text);
            answer(actor, reply, r);
        }
        RoomCmd::Retry { handle, id, reply } => {
            let r = retry(actor, handle, &id);
            answer(actor, reply, r);
        }
        RoomCmd::Discard { handle, id } => {
            if let Some(rid) = actor.rooms.handles.get(&handle).cloned() {
                discard(actor, &rid, &id);
            }
        }
        RoomCmd::Read {
            handle,
            threads,
            reply,
        } => explicit_read(actor, handle, threads, reply),
        RoomCmd::Rest { reply } => {
            // An asset is new traffic: refused for a cleartext server the
            // host does not allow (now), also during a running session.
            let checked = if actor.is_signed_in() {
                actor.check_cleartext()
            } else {
                Ok(())
            };
            let r = checked.and_then(|()| actor.rest.clone().ok_or(FfiError::NotSignedIn));
            answer(actor, reply, r);
        }
    }
}

pub(super) fn done(actor: &mut Actor, done: RoomDone) {
    match done {
        RoomDone::Watched {
            generation,
            rid,
            result,
        } => watched(actor, generation, &rid, *result),
        RoomDone::Page {
            epoch,
            rid,
            ticket,
            cursor,
            result,
        } => {
            if epoch == actor.epoch {
                page_done(actor, &rid, ticket, cursor, result);
            }
        }
        RoomDone::Sent {
            epoch,
            rid,
            id,
            result,
        } => {
            if epoch == actor.epoch {
                sent(actor, &rid, &id, *result);
            }
        }
        RoomDone::MarkedRead {
            epoch,
            rid,
            read,
            result,
        } => {
            if epoch == actor.epoch {
                marked_read(actor, &rid, read, result);
            }
        }
    }
}

/// The rids of the open rooms (a resync brings their timelines up to date).
pub(super) fn open_rids(actor: &Actor) -> Vec<String> {
    actor.rooms.rooms.keys().cloned().collect()
}

/// A session became ready, reconnected or finished a sync: open rooms get
/// their watch back, reopen a timeline the workspace dropped, and load the
/// first page again when it is missing or failed (`RoomView::on_reconnect`).
/// A visible room that is unread is marked read (an automatic mark that
/// failed offline is retried).
pub(super) fn on_reconnect(actor: &mut Actor) {
    for rid in open_rids(actor) {
        ensure_watch(actor, &rid);
        let needs_history = !permissions::preview_blocked(&actor.ws, &rid)
            && actor
                .ws
                .timeline(&rid)
                .is_none_or(|t| !t.pagination.loaded || t.pagination.error.is_some());
        if actor.ws.timeline(&rid).is_none() {
            actor.ws.open_room(&rid);
        }
        if needs_history {
            let _ = start_page(actor, &rid);
        }
        if readable(actor, &rid) && (show_due(actor, &rid) || wants_auto_read(actor, &rid)) {
            auto_read(actor, &rid);
        }
    }
}

/// The session goes (the app is suspended): every open room drops its
/// watch, which unsubscribes; the next session's [`on_reconnect`] watches
/// again.
pub(super) fn drop_watches(actor: &mut Actor) {
    for room in actor.rooms.rooms.values_mut() {
        room.watch = None;
        room.watching = None;
    }
}

/// The history of `rid` was replaced: an open room reloads its first page.
pub(super) fn room_reset(actor: &mut Actor, rid: &str) {
    if !actor.rooms.rooms.contains_key(rid) {
        return;
    }
    if actor.ws.timeline(rid).is_none() {
        actor.ws.open_room(rid);
    }
    if start_page(actor, rid) != PageStart::Started {
        release_older(actor, rid);
    }
}

/// The workspace is about to be replaced (sign-in, sign-out, a session the
/// server ended): every open room ends with `on_closed(SignedOut)`, and the
/// failed sends of the old workspace go with it.
pub(super) fn workspace_replaced(actor: &mut Actor) {
    let rooms = std::mem::take(&mut actor.rooms.rooms);
    actor.rooms.handles.clear();
    actor.rooms.failed.clear();
    for (_, mut room) in rooms {
        for h in room.handles.values() {
            end_later(actor, &h.shared, RoomClosedReason::SignedOut);
        }
        let (older, reads) = room.take_waiters();
        for w in older {
            answer(actor, w, Err(FfiError::NotSignedIn));
        }
        for w in reads {
            answer(actor, w, Err(FfiError::NotSignedIn));
        }
    }
}

/// After each batch: rooms that left the workspace end, the room changes
/// are applied, visible rooms are marked read, failed-send records of
/// messages no longer failed go, and timelines are published.
pub(super) fn after_changes(actor: &mut Actor, changes: &Changes) {
    let gone: Vec<String> = actor
        .rooms
        .rooms
        .keys()
        .filter(|rid| actor.ws.room(rid).is_none())
        .cloned()
        .collect();
    for rid in gone {
        end_room(actor, &rid, RoomClosedReason::Gone);
    }
    for rid in open_rids(actor) {
        room_changed(actor, &rid, changes);
    }
    if changes.areas.contains(Dirty::TIMELINES) || !changes.rooms.is_empty() {
        prune_failed(actor);
    }
    publish(actor);
}

/// The last step of a batch, after the account state and the room list are
/// published: the held replies and `on_closed` calls go out.
pub(super) fn flush(actor: &mut Actor) {
    for a in std::mem::take(&mut actor.rooms.answers) {
        a();
    }
}

/// The room kept in the Unread section after it was read (the room of the
/// most recently opened visible handle).
pub(super) fn kept_unread(actor: &Actor) -> Option<String> {
    actor
        .rooms
        .rooms
        .iter()
        .flat_map(|(rid, r)| {
            r.handles
                .values()
                .filter(|h| h.visible)
                .map(move |h| (h.seq, rid))
        })
        .max()
        .map(|(_, rid)| rid.clone())
}

// --- open and close ---------------------------------------------------------

fn open(
    actor: &mut Actor,
    rid: String,
    handle: u64,
    shared: Arc<RoomShared>,
) -> Result<(), FfiError> {
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    if actor.ws.room(&rid).is_none() {
        return Err(FfiError::UnknownRoom);
    }
    actor.rooms.next_seq += 1;
    let seq = actor.rooms.next_seq;
    if !actor.rooms.rooms.contains_key(&rid) {
        let epoch = actor.ws.open_room(&rid).epoch();
        let room = OpenRoom {
            open_epoch: Some(epoch),
            read: ReadState {
                on_show: actor.ws.subscription(&rid).is_some_and(mark_clears),
                ..ReadState::default()
            },
            ..OpenRoom::default()
        };
        actor.rooms.rooms.insert(rid.clone(), room);
        ensure_watch(actor, &rid);
        // A channel the server does not let non-members read: no history.
        if !permissions::preview_blocked(&actor.ws, &rid) {
            let _ = start_page(actor, &rid);
        }
    }
    // A handle that joins an open room arms the mark on show again, as a
    // desktop open does.
    let unread = actor.ws.subscription(&rid).is_some_and(mark_clears);
    if let Some(room) = actor.rooms.rooms.get_mut(&rid) {
        room.read.on_show |= unread;
        room.handles.insert(
            handle,
            Handle {
                shared,
                visible: false,
                seq,
                fresh: true,
            },
        );
    }
    actor.rooms.handles.insert(handle, rid);
    Ok(())
}

/// Removes `handle`; the last handle of a room closes the room.
fn close_handle(actor: &mut Actor, handle: u64) {
    let Some(rid) = actor.rooms.handles.remove(&handle) else {
        return;
    };
    let Some(room) = actor.rooms.rooms.get_mut(&rid) else {
        return;
    };
    room.handles.remove(&handle);
    if room.handles.is_empty() {
        close_room(actor, &rid);
    }
}

/// Drops the watch and the timeline (as `RoomView::close`); pending sends
/// stay in the workspace's outbox and still settle. Returns the room with
/// its remaining handles.
fn close_room(actor: &mut Actor, rid: &str) -> Option<OpenRoom> {
    let mut room = actor.rooms.rooms.remove(rid)?;
    for h in room.handles.keys() {
        actor.rooms.handles.remove(h);
    }
    room.watch = None;
    actor.ws.close_room(rid);
    // A previewed room (never joined) leaves no trace in the workspace.
    actor.ws.forget_preview(rid);
    let (older, reads) = room.take_waiters();
    for w in older {
        answer(actor, w, Err(FfiError::UnknownRoom));
    }
    for w in reads {
        answer(actor, w, Err(FfiError::UnknownRoom));
    }
    Some(room)
}

/// The room left the workspace: its handles end with `reason`.
fn end_room(actor: &mut Actor, rid: &str, reason: RoomClosedReason) {
    if let Some(room) = close_room(actor, rid) {
        for h in room.handles.values() {
            end_later(actor, &h.shared, reason);
        }
    }
    actor.rooms.failed.remove(rid);
}

/// Ends a handle with `on_closed(reason)` once the batch is published.
fn end_later(actor: &mut Actor, shared: &Arc<RoomShared>, reason: RoomClosedReason) {
    let shared = shared.clone();
    actor
        .rooms
        .answers
        .push(Box::new(move || shared.end(reason)));
}

// --- the watch --------------------------------------------------------------

/// Starts obtaining the watch of `rid` when there is a session, the room has
/// no watch of this session and none is being obtained.
fn ensure_watch(actor: &mut Actor, rid: &str) {
    let Some(session) = actor.session.handle.clone() else {
        return;
    };
    let generation = actor.session.generation;
    let Some(room) = actor.rooms.rooms.get_mut(rid) else {
        return;
    };
    if room.watch.as_ref().is_some_and(|(g, _)| *g == generation)
        || room.watching == Some(generation)
    {
        return;
    }
    room.watching = Some(generation);
    let (tx, rid) = (actor.done_tx.clone(), rid.to_owned());
    tokio::spawn(async move {
        let result = Box::new(session.session().watch_room(&rid).await);
        let _ = tx.send(Done::Room(RoomDone::Watched {
            generation,
            rid,
            result,
        }));
    });
}

fn watched(actor: &mut Actor, generation: u64, rid: &str, result: rocketchat::Result<RoomWatch>) {
    let current = actor.session.generation;
    // A watch nobody needs any more is dropped here, which unsubscribes.
    let Some(room) = actor.rooms.rooms.get_mut(rid) else {
        return;
    };
    if room.watching == Some(generation) {
        room.watching = None;
    }
    if generation != current {
        return;
    }
    match result {
        Ok(w) => room.watch = Some((generation, w)),
        Err(e) => {
            tracing::warn!(server = %actor.sid, rid, error = %log_safe(&e), "room watch failed");
        }
    }
}

// --- history ----------------------------------------------------------------

#[derive(PartialEq, Eq)]
enum PageStart {
    Started,
    /// Loading already, or the start of the room was reached.
    Nothing,
    NoRest,
}

/// Requests the next older page of `rid` on the account's REST client.
fn start_page(actor: &mut Actor, rid: &str) -> PageStart {
    let Some(rest) = actor.rest.clone() else {
        return PageStart::NoRest;
    };
    let Some((mut cursor, ticket)) = actor.ws.begin_load_older_ticket(rid) else {
        return PageStart::Nothing;
    };
    let (tx, epoch, rid) = (actor.done_tx.clone(), actor.epoch, rid.to_owned());
    tokio::spawn(async move {
        let result = cursor.next_page(&rest).await;
        let _ = tx.send(Done::Room(RoomDone::Page {
            epoch,
            rid,
            ticket,
            cursor,
            result,
        }));
    });
    PageStart::Started
}

fn older(actor: &mut Actor, handle: u64, reply: Reply<bool>) {
    let Some(rid) = actor.rooms.handles.get(&handle).cloned() else {
        return answer(actor, reply, Err(FfiError::UnknownRoom));
    };
    match start_page(actor, &rid) {
        PageStart::NoRest => answer(actor, reply, Err(FfiError::NotConnected)),
        PageStart::Nothing => answer(actor, reply, Ok(false)),
        PageStart::Started => {
            if let Some(room) = actor.rooms.rooms.get_mut(&rid) {
                room.older.push(reply);
            }
        }
    }
}

/// Answers the `load_older` callers of `rid` with `false` when no page is
/// in flight for them any more.
fn release_older(actor: &mut Actor, rid: &str) {
    let loading = actor
        .ws
        .timeline(rid)
        .is_some_and(|t| t.pagination.loading_before);
    if loading {
        return;
    }
    let waiters = actor
        .rooms
        .rooms
        .get_mut(rid)
        .map(|r| std::mem::take(&mut r.older))
        .unwrap_or_default();
    for w in waiters {
        answer(actor, w, Ok(false));
    }
}

fn page_done(
    actor: &mut Actor,
    rid: &str,
    ticket: PageTicket,
    cursor: HistoryCursor,
    result: rocketchat::Result<Vec<Message>>,
) {
    let (result, error) = match result {
        Ok(ms) => (Ok(ms), None),
        Err(e) => {
            tracing::warn!(server = %actor.sid, rid, error = %log_safe(&e), "history page failed");
            (Err(log_safe(&e)), Some(FfiError::from(&e)))
        }
    };
    let shown_before = dto::shown_count(&actor.ws, rid);
    // A page of an earlier timeline (reset, closed, reopened) is dropped.
    if !actor
        .ws
        .finish_load_older_ticket(rid, ticket, cursor, result)
    {
        release_older(actor, rid);
        return;
    }
    let shown_after = dto::shown_count(&actor.ws, rid);
    let epoch_now = actor.ws.timeline(rid).map(|t| t.epoch());
    let newest = newest_from_others(&actor.ws, rid);
    let sub = actor
        .ws
        .subscription(rid)
        .map(|s| (mark_clears(s), s.ls.map(|d| d.timestamp_millis())));
    let Some(room) = actor.rooms.rooms.get_mut(rid) else {
        return;
    };
    room.history_error = error.as_ref().map(ErrorInfo::from);
    // As `RoomView`: history loaded under the open's epoch counts as seen
    // once the open's read mark went out (or nothing was unread); while the
    // room is unread and no mark is in flight, only up to `ls`.
    if !room.read.on_show
        && room.open_epoch.is_some()
        && room.open_epoch == epoch_now
        && let Some((clears, ls)) = sub
    {
        let seen = if clears && room.read.in_flight.is_none() {
            newest.min(ls)
        } else {
            newest
        };
        room.read.marked_upto = room.read.marked_upto.max(seen);
    }
    if let Some(e) = error {
        let waiters = std::mem::take(&mut room.older);
        for w in waiters {
            answer(actor, w, Err(e.clone()));
        }
        return;
    }
    // A page that shows nothing new (thread replies, hidden system
    // messages): the next one at once.
    let empty = shown_after <= shown_before
        && actor
            .ws
            .timeline(rid)
            .is_some_and(|t| t.pagination.has_more_before);
    if empty && start_page(actor, rid) == PageStart::Started {
        return;
    }
    let waiters = actor
        .rooms
        .rooms
        .get_mut(rid)
        .map(|r| std::mem::take(&mut r.older))
        .unwrap_or_default();
    for w in waiters {
        answer(actor, w, Ok(true));
    }
}

// --- sending ----------------------------------------------------------------

fn handle_rid(actor: &Actor, handle: u64) -> Result<String, FfiError> {
    actor
        .rooms
        .handles
        .get(&handle)
        .cloned()
        .ok_or(FfiError::UnknownRoom)
}

/// Why a room state blocks posting, for `InvalidArgument`.
fn block_reason(b: PostBlock) -> &'static str {
    match b {
        PostBlock::NotSubscribed => "the user is not a member of the room",
        PostBlock::Archived => "the room is archived",
        PostBlock::Muted => "the user is muted in the room",
        PostBlock::ReadOnly => "the room is read-only",
        PostBlock::Blocker => "the user blocked the other user",
        PostBlock::Blocked => "the other user blocked the user",
    }
}

fn send(actor: &mut Actor, handle: u64, text: &str) -> Result<String, FfiError> {
    let rid = handle_rid(actor, handle)?;
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    let text = text.trim();
    if text.is_empty() {
        return Err(FfiError::invalid_argument("the message is empty"));
    }
    room_accepts(actor, &rid)?;
    let max = actor.ws.settings().max_message_size();
    if text.encode_utf16().count() > max {
        return Err(FfiError::MessageTooLong {
            max: u32::try_from(max).unwrap_or(u32::MAX),
        });
    }
    let Some(rest) = actor.rest.clone() else {
        return Err(FfiError::NotConnected);
    };
    let m = actor.ws.new_local_message(&rid, text, None, false);
    let id = m.id.clone();
    spawn_send(actor, rest, &m);
    actor.ws.add_pending(m);
    Ok(id)
}

/// The rule of the header's `SendAvailability`: the room accepts posts from
/// this user and is not encrypted.
fn room_accepts(actor: &Actor, rid: &str) -> Result<(), FfiError> {
    if let Some(block) = permissions::post_block(&actor.ws, rid) {
        return Err(FfiError::invalid_argument(block_reason(block)));
    }
    if !matches!(outgoing::mode(&actor.ws, rid), Mode::Plain) {
        return Err(FfiError::EncryptionRequired);
    }
    Ok(())
}

/// Sends `m` with its own id; the result settles the pending row.
fn spawn_send(actor: &Actor, rest: RestClient, m: &Message) {
    let out = OutgoingMessage {
        id: Some(m.id.clone()),
        rid: m.rid.clone(),
        msg: m.msg.clone(),
        tmid: m.tmid.clone(),
        tshow: m.tshow,
        ..OutgoingMessage::default()
    };
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    let (rid, id) = (m.rid.clone(), m.id.clone());
    tokio::spawn(async move {
        let result = Box::new(rest.send_message(&out).await);
        let _ = tx.send(Done::Room(RoomDone::Sent {
            epoch,
            rid,
            id,
            result,
        }));
    });
}

/// The pending (sending or failed) message `id` of `rid`.
struct Pending {
    tmid: Option<String>,
    failed: bool,
    message: Message,
}

fn pending(actor: &Actor, rid: &str, id: &str) -> Option<Pending> {
    actor
        .ws
        .pending_messages(rid)
        .into_iter()
        .find(|i| i.message.id == id)
        .map(|i| Pending {
            tmid: i.message.tmid.clone(),
            failed: matches!(i.state, DeliveryState::Failed { .. }),
            message: i.message.clone(),
        })
}

/// Records (`Some`) or forgets the error of a failed send.
fn set_failed(actor: &mut Actor, rid: &str, id: &str, error: Option<ErrorInfo>) {
    let failed = &mut actor.rooms.failed;
    let changed = match error {
        Some(e) => {
            failed
                .entry(rid.to_owned())
                .or_default()
                .insert(id.to_owned(), e);
            true
        }
        None => {
            let removed = failed.get_mut(rid).is_some_and(|m| m.remove(id).is_some());
            if failed.get(rid).is_some_and(HashMap::is_empty) {
                failed.remove(rid);
            }
            removed
        }
    };
    if changed && let Some(room) = actor.rooms.rooms.get_mut(rid) {
        room.failed_rev += 1;
    }
}

/// Keeps only the failed-send records whose message is still failed (one
/// confirmed by a page or the stream, or dropped with its room, goes).
fn prune_failed(actor: &mut Actor) {
    if actor.rooms.failed.is_empty() {
        return;
    }
    let ws = &actor.ws;
    let rs = &mut actor.rooms;
    rs.failed.retain(|rid, records| {
        let failed: Vec<&str> = ws
            .pending_messages(rid)
            .into_iter()
            .filter(|i| matches!(i.state, DeliveryState::Failed { .. }))
            .map(|i| i.message.id.as_str())
            .collect();
        let before = records.len();
        records.retain(|id, _| failed.contains(&id.as_str()));
        if records.len() != before
            && let Some(room) = rs.rooms.get_mut(rid)
        {
            room.failed_rev += 1;
        }
        !records.is_empty()
    });
}

fn sent(actor: &mut Actor, rid: &str, id: &str, result: rocketchat::Result<Message>) {
    match result {
        Ok(echo) => {
            set_failed(actor, rid, id, None);
            actor.ws.apply_message(echo);
        }
        Err(e) => {
            tracing::warn!(server = %actor.sid, rid, error = %log_safe(&e), "sending a message failed");
            // Discarded meanwhile: nothing to mark.
            if let Some(p) = pending(actor, rid, id) {
                actor
                    .ws
                    .mark_pending_failed(rid, p.tmid.as_deref(), id, &log_safe(&e));
                set_failed(actor, rid, id, Some(ErrorInfo::from(&e)));
            }
        }
    }
}

fn retry(actor: &mut Actor, handle: u64, id: &str) -> Result<(), FfiError> {
    let rid = handle_rid(actor, handle)?;
    if !actor.is_signed_in() {
        return Err(FfiError::NotSignedIn);
    }
    let Some(p) = pending(actor, &rid, id) else {
        return Err(FfiError::invalid_argument(
            "no message of this room waits to be sent with this id",
        ));
    };
    if !p.failed {
        // Still on its way.
        return Ok(());
    }
    // The room may have changed since the first attempt; the row stays
    // failed when it refuses.
    room_accepts(actor, &rid)?;
    let Some(rest) = actor.rest.clone() else {
        return Err(FfiError::NotConnected);
    };
    actor.ws.mark_pending_sending(&rid, p.tmid.as_deref(), id);
    set_failed(actor, &rid, id, None);
    spawn_send(actor, rest, &p.message);
    Ok(())
}

fn discard(actor: &mut Actor, rid: &str, id: &str) {
    let Some(p) = pending(actor, rid, id) else {
        return;
    };
    actor.ws.discard_pending(rid, p.tmid.as_deref(), id);
    set_failed(actor, rid, id, None);
}

// --- reading ----------------------------------------------------------------

/// `RoomView::wants_auto_read`: the room is unread and a message from someone
/// else newer than the last read mark arrived, or only the alert is set
/// without unread threads.
fn wants_auto_read(actor: &Actor, rid: &str) -> bool {
    let Some(sub) = actor.ws.subscription(rid) else {
        return false;
    };
    if sub.unread == 0 {
        return sub.alert && !sub.has_unread_threads();
    }
    let upto = actor.rooms.rooms.get(rid).and_then(|r| r.read.marked_upto);
    newest_from_others(&actor.ws, rid) > upto
}

/// The mark a handle's opening asked for is still due: the flag is armed and
/// a read still clears the subscription (it was not read elsewhere meanwhile).
fn show_due(actor: &Actor, rid: &str) -> bool {
    actor.rooms.rooms.get(rid).is_some_and(|r| r.read.on_show)
        && actor.ws.subscription(rid).is_some_and(mark_clears)
}

/// A handle of the room is visible, the user is a member and the workspace
/// is not the offline cache.
fn readable(actor: &Actor, rid: &str) -> bool {
    actor.rooms.rooms.get(rid).is_some_and(OpenRoom::visible)
        && !actor.ws.from_cache()
        && actor.ws.subscription(rid).is_some()
}

/// Sends `subscriptions.read` for `rid`, answered to `waiters`.
fn send_read(actor: &mut Actor, rid: &str, threads: bool, waiters: Vec<Reply<()>>) {
    let Some(rest) = actor.rest.clone() else {
        for w in waiters {
            answer(actor, w, Err(FfiError::NotConnected));
        }
        return;
    };
    let newest = newest_from_others(&actor.ws, rid);
    let Some(room) = actor.rooms.rooms.get_mut(rid) else {
        return;
    };
    actor.rooms.next_read += 1;
    let read = actor.rooms.next_read;
    let r = &mut room.read;
    r.in_flight = Some(read);
    r.waiters = waiters;
    r.undo = Some((r.marked_upto, r.on_show));
    r.on_show = false;
    r.marked_upto = r.marked_upto.max(newest);
    let (tx, epoch, rid) = (actor.done_tx.clone(), actor.epoch, rid.to_owned());
    tokio::spawn(async move {
        let result = rest.subscriptions_read_with(&rid, threads).await;
        let _ = tx.send(Done::Room(RoomDone::MarkedRead {
            epoch,
            rid,
            read,
            result,
        }));
    });
}

/// The automatic mark (unread threads stay): one request at a time.
fn auto_read(actor: &mut Actor, rid: &str) {
    let Some(room) = actor.rooms.rooms.get_mut(rid) else {
        return;
    };
    if room.read.in_flight.is_some() {
        room.read.again = true;
        return;
    }
    send_read(actor, rid, false, Vec::new());
}

fn explicit_read(actor: &mut Actor, handle: u64, threads: bool, reply: Reply<()>) {
    let rid = match handle_rid(actor, handle) {
        Ok(rid) => rid,
        Err(e) => return answer(actor, reply, Err(e)),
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
    let Some(room) = actor.rooms.rooms.get_mut(&rid) else {
        return answer(actor, reply, Err(FfiError::UnknownRoom));
    };
    if room.read.in_flight.is_some() {
        let queued = room.read.queued.get_or_insert_with(|| (false, Vec::new()));
        queued.0 |= threads;
        queued.1.push(reply);
        return;
    }
    send_read(actor, &rid, threads, vec![reply]);
}

fn marked_read(actor: &mut Actor, rid: &str, read: u64, result: rocketchat::Result<()>) {
    let result = result.map_err(|e| {
        tracing::debug!(server = %actor.sid, rid, error = %log_safe(&e), "subscriptions.read failed");
        FfiError::from(&e)
    });
    // A request of a room closed meanwhile settles nothing of a reopened one.
    let Some(room) = actor
        .rooms
        .rooms
        .get_mut(rid)
        .filter(|r| r.read.in_flight == Some(read))
    else {
        return;
    };
    let r = &mut room.read;
    r.in_flight = None;
    let undo = r.undo.take();
    if result.is_err()
        && let Some((upto, on_show)) = undo
    {
        // Not marked: the next change or reconnect tries again (not right
        // away, the network may be down).
        r.marked_upto = upto;
        r.on_show |= on_show;
    }
    let waiters = std::mem::take(&mut r.waiters);
    let queued = r.queued.take();
    let again = std::mem::take(&mut r.again);
    for w in waiters {
        answer(actor, w, result.clone());
    }
    if let Some((threads, waiters)) = queued {
        send_read(actor, rid, threads, waiters);
    } else if again && result.is_ok() && readable(actor, rid) && wants_auto_read(actor, rid) {
        // A message that arrived meanwhile may have been counted after the
        // mark.
        send_read(actor, rid, false, Vec::new());
    }
}

/// Visibility of `handle`. A room that becomes visible moves its unread
/// divider to the subscription's `ls`, then is marked read when it was
/// unread when a handle was opened or is unread now. A handle shown while
/// another already shows the room marks only what its own opening asked for.
/// Without a viewport a visible room counts as seen, so `mark_read_on_open`
/// plays no part.
fn set_visible(actor: &mut Actor, handle: u64, visible: bool) {
    let Some(rid) = actor.rooms.handles.get(&handle).cloned() else {
        return;
    };
    let Some(room) = actor.rooms.rooms.get_mut(&rid) else {
        return;
    };
    let was = room.visible();
    let Some(h) = room.handles.get_mut(&handle) else {
        return;
    };
    let shown = visible && !h.visible;
    h.visible = visible;
    if !shown {
        return;
    }
    if !was {
        actor.ws.refresh_unread_since(&rid);
    }
    let due = show_due(actor, &rid);
    if !due && let Some(room) = actor.rooms.rooms.get_mut(&rid) {
        // Read elsewhere since the handle was opened: nothing is due.
        room.read.on_show = false;
    }
    if !readable(actor, &rid) {
        return;
    }
    if due || (!was && wants_auto_read(actor, &rid)) {
        auto_read(actor, &rid);
    }
}

/// The desktop's `RoomView::on_changes` and the automatic mark of
/// `after_update`, for one open room.
fn room_changed(actor: &mut Actor, rid: &str, changes: &Changes) {
    let entry_changed = changes.rooms.contains(rid);
    let visible = actor.rooms.rooms.get(rid).is_some_and(OpenRoom::visible);
    if entry_changed {
        let sub = actor.ws.subscription(rid);
        // The server says the room is read: everything up to `ls` was seen.
        let read_ls = sub
            .filter(|s| s.unread == 0 && !s.alert)
            .and_then(|s| s.ls)
            .map(|d| d.timestamp_millis());
        let unread = sub.is_some_and(|s| s.unread > 0 || s.alert);
        if let Some(room) = actor.rooms.rooms.get_mut(rid) {
            room.room_rev += 1;
            if read_ls.is_some() {
                room.read.marked_upto = room.read.marked_upto.max(read_ls);
            }
        }
        // While nobody looks at the room, the unread divider follows `ls`.
        if !visible && unread {
            actor.ws.refresh_unread_since(rid);
        }
        // Joined after a preview the server refused to show: the history.
        let unloaded = actor.ws.timeline(rid).is_some_and(|t| {
            !t.pagination.loaded && !t.pagination.loading_before && t.pagination.error.is_none()
        });
        if unloaded && !permissions::preview_blocked(&actor.ws, rid) {
            let _ = start_page(actor, rid);
        }
    }
    if (entry_changed || changes.timelines.contains(rid))
        && readable(actor, rid)
        && wants_auto_read(actor, rid)
    {
        auto_read(actor, rid);
    }
}

// --- publishing -------------------------------------------------------------

/// The shared settings the open rooms follow (`UiPrefs` fields).
#[derive(Clone, Copy, Default)]
struct Prefs {
    real_names: Option<bool>,
}

/// The shared settings, read again when they changed.
fn prefs(actor: &mut Actor) -> Prefs {
    let rev = actor
        .with_app(|app| app.prefs_rev.load(Ordering::Acquire))
        .unwrap_or_default();
    match actor.rooms.prefs {
        Some((r, p)) if r == rev => p,
        _ => {
            // Read under the config lock, used outside it.
            let p = actor
                .with_app(|app| {
                    app.config
                        .read(|c| Prefs {
                            real_names: c.ui.use_real_names,
                        })
                        .ok()
                })
                .flatten()
                .unwrap_or_default();
            actor.rooms.prefs = Some((rev, p));
            p
        }
    }
}

/// Publishes the timeline of every open room whose input changed, and the
/// current one to handles that have none yet.
fn publish(actor: &mut Actor) {
    if actor.rooms.rooms.is_empty() {
        return;
    }
    let real_names = prefs(actor).real_names;
    let revisions = [
        Dirty::SETTINGS,
        Dirty::PERMISSIONS,
        Dirty::ROLES,
        Dirty::EMOJI,
        Dirty::ME,
    ]
    .map(|area| actor.ws.revision(area));
    let presence = actor.ws.revision(Dirty::PRESENCE);
    let empty = HashMap::new();
    let now = Instant::now();
    let ws = &actor.ws;
    let rs = &mut actor.rooms;
    for (rid, room) in &mut rs.rooms {
        let direct = ws
            .room(rid)
            .is_some_and(|e| e.room_type() == RoomType::Direct);
        let key = Key {
            epoch: actor.epoch,
            timeline: ws.timeline(rid).map(|t| (t.epoch(), t.version())),
            revisions,
            presence: if direct { presence } else { 0 },
            typing: ws.typing().label(rid, None, now, ws.username()),
            room_rev: room.room_rev,
            failed_rev: room.failed_rev,
            history_error: room.history_error.clone(),
            real_names,
        };
        if room.key.as_ref() != Some(&key) {
            let snapshot = dto::snapshot(&TimelineInput {
                ws: &actor.ws,
                url: &actor.url,
                rid,
                failed: rs.failed.get(rid).unwrap_or(&empty),
                history_error: room.history_error.as_ref(),
                real_names,
                now,
            });
            room.key = Some(key);
            if let Some(s) = snapshot
                && room.last.as_ref() != Some(&s)
            {
                for h in room.handles.values_mut() {
                    h.fresh = false;
                    h.shared.timeline.put(s.clone());
                }
                room.last = Some(s);
            }
        }
        if let Some(s) = &room.last {
            for h in room.handles.values_mut().filter(|h| h.fresh) {
                h.fresh = false;
                h.shared.timeline.put(s.clone());
            }
        }
    }
}

// --- assets -----------------------------------------------------------------

/// `raw` without credential parameters, when it is one of this server's
/// file or image routes. The URL is never echoed: it may carry credentials.
fn asset_url(server: &ServerUrl, raw: &str) -> Result<String, FfiError> {
    let refused = || FfiError::invalid_argument("not a file or image address of this server");
    let mut u = url::Url::parse(raw.trim()).map_err(|_| refused())?;
    let all: Vec<(String, String)> = u
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let kept: Vec<&(String, String)> = all
        .iter()
        .filter(|(k, _)| !CREDENTIAL_PARAMS.contains(&k.as_str()))
        .collect();
    if kept.len() != all.len() {
        if kept.is_empty() {
            u.set_query(None);
        } else {
            u.query_pairs_mut()
                .clear()
                .extend_pairs(kept.iter().map(|(k, v)| (k, v)));
        }
    }
    let url = u.to_string();
    if !server.is_credentialed_asset(&url) {
        return Err(refused());
    }
    Ok(url)
}

/// A download error without the URL (reqwest's texts quote it).
fn asset_error(e: &rocketchat::Error) -> FfiError {
    let failed = || "the download failed".to_owned();
    match FfiError::from(e) {
        FfiError::Network { .. } => FfiError::Network { reason: failed() },
        FfiError::Internal { .. } => FfiError::Internal { reason: failed() },
        FfiError::Tls { .. } => FfiError::Tls { reason: failed() },
        // A missing file, not a missing server.
        FfiError::NotRocketChat => FfiError::Server {
            reason: "the server has no such file".to_owned(),
        },
        FfiError::InvalidUrl { .. } => FfiError::InvalidUrl {
            reason: "the download was redirected to an address that is not allowed".to_owned(),
        },
        other => other,
    }
}

fn too_large() -> FfiError {
    FfiError::Unsupported {
        reason: format!(
            "the file is larger than {} MiB",
            MAX_ASSET_BYTES / 1024 / 1024
        ),
    }
}

async fn download(rest: &RestClient, url: &str) -> Result<Asset, FfiError> {
    let dl = rest.download(url).await.map_err(|e| asset_error(&e))?;
    if dl.content_length.is_some_and(|n| n > MAX_ASSET_BYTES) {
        return Err(too_large());
    }
    let content_type = dl.content_type.clone();
    let mut bytes = Vec::new();
    let mut stream = std::pin::pin!(dl.stream());
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| asset_error(&e))?;
        if (bytes.len() + chunk.len()) as u64 > MAX_ASSET_BYTES {
            return Err(too_large());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(Asset {
        bytes,
        content_type,
    })
}

// --- the exported calls -----------------------------------------------------

#[uniffi::export]
impl Account {
    /// Opens room `rid` (a room of the room list) and returns a handle of it;
    /// `observer` gets its timelines and, at most once, `on_closed` (see
    /// `RoomObserver`). The first timeline is published (`Room.snapshot`)
    /// before this returns; the first page of history follows. `NotSignedIn`
    /// when signed out, `UnknownRoom` for a room the account does not have.
    /// Several handles may be open on one room.
    pub async fn open_room(
        &self,
        rid: String,
        observer: Arc<dyn RoomObserver>,
    ) -> Result<Arc<Room>, FfiError> {
        let shared = RoomShared::new(self.shared.notify.clone(), observer);
        // Made first: when the caller stops waiting, dropping it closes the
        // handle the actor may have opened meanwhile.
        let room = Arc::new(Room::new(rid.clone(), self.shared.clone(), shared.clone()));
        let handle = room.handle();
        self.ask(|reply| {
            Cmd::Room(RoomCmd::Open {
                rid,
                handle,
                shared,
                reply,
            })
        })
        .await?;
        Ok(room)
    }

    /// Downloads an image or file of this server (an avatar, an upload, a
    /// custom emoji: the URLs of timelines, headers and room lists) with the
    /// account's credentials, which never leave Rust. Any other URL is
    /// `InvalidArgument`; the `rc_uid`, `rc_token`, `rc_rid` and
    /// `rc_room_type` parameters are removed first. At most 8 MiB: a larger
    /// file is `Unsupported`. `NotSignedIn` when signed out. `Timeout` when
    /// the download takes longer than 120 s in all (besides the limit on a
    /// server that stops sending). Cancelling the call (Kotlin) stops the
    /// download.
    pub async fn fetch_asset(&self, url: String) -> Result<Asset, FfiError> {
        let (reply, rx) = oneshot::channel();
        self.send(Cmd::Room(RoomCmd::Rest { reply }))?;
        runtime::run(async move {
            let rest = rx.await.map_err(|_| FfiError::AccountStopped)??;
            let url = asset_url(rest.server(), &url)?;
            tokio::time::timeout(ASSET_DEADLINE, download(&rest, &url))
                .await
                .map_err(|_| FfiError::Timeout)?
        })
        .await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::account::restore::StartMode;
    use crate::{HostDirs, Rustket};

    struct Quiet;

    impl RoomObserver for Quiet {
        fn on_timeline(&self, _: TimelineSnapshot) -> Result<(), FfiError> {
            Ok(())
        }
        fn on_closed(&self, _: RoomClosedReason) -> Result<(), FfiError> {
            Ok(())
        }
    }

    fn wait(f: impl Fn() -> bool) {
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while !f() {
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// Polls `fut` from a plain thread, as a foreign executor would.
    fn block_on<T: Send + 'static>(fut: impl Future<Output = T> + Send + 'static) -> T {
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap()
                .block_on(fut)
        })
        .join()
        .unwrap()
    }

    /// A handle the running actor never opened (as one of an actor that
    /// stopped and was restarted) answers `UnknownRoom`; while the account
    /// is stopped, `AccountStopped`. Only a unit test can make the actor
    /// panic (`Cmd::Panic`).
    #[test]
    fn stale_handle_after_restart_is_unknown_room() {
        let base = crate::test_dirs::base("rooms");
        let dir = |n: &str| base.join(n).to_string_lossy().into_owned();
        let rk = Rustket::with_memory_secrets(HostDirs {
            config_dir: dir("config"),
            data_dir: dir("data"),
            cache_dir: dir("cache"),
        })
        .unwrap();
        let app = rk.shared.clone();
        runtime::runtime()
            .unwrap()
            .block_on(app.config.load())
            .unwrap();
        // Accepts connections and never answers.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let sid = app
            .config
            .edit(|c| c.add_server(rustket_core::config::ServerEntry::new(url, "Chat")))
            .unwrap();
        let account = app
            .spawn_account(
                sid,
                StartMode::SignedOut {
                    meta: Some(rustket_core::login::LoginMeta::default()),
                },
            )
            .unwrap();
        let stale = || {
            Arc::new(Room::new(
                "r1".into(),
                account.shared.clone(),
                RoomShared::new(account.shared.notify.clone(), Arc::new(Quiet)),
            ))
        };
        let older = |room: &Arc<Room>| {
            let room = room.clone();
            block_on(async move { room.load_older().await })
        };
        let room = stale();
        assert_eq!(older(&room), Err(FfiError::UnknownRoom));

        account.send(Cmd::Panic).unwrap();
        wait(|| account.shared.is_stopped());
        assert_eq!(older(&room), Err(FfiError::AccountStopped));
        account.reconnect();
        wait(|| !account.shared.is_stopped());
        for room in [room, stale()] {
            assert_eq!(older(&room), Err(FfiError::UnknownRoom));
            let r = room.clone();
            assert_eq!(
                block_on(async move { r.send_text("hi".into()).await }),
                Err(FfiError::UnknownRoom)
            );
            let r = room.clone();
            assert_eq!(
                block_on(async move { r.mark_read(true).await }),
                Err(FfiError::UnknownRoom)
            );
            let r = room.clone();
            assert_eq!(
                block_on(async move { r.retry_send("m".into()).await }),
                Err(FfiError::UnknownRoom)
            );
            room.set_visible(true);
            room.discard("m".into());
            room.detach();
            assert_eq!(older(&room), Err(FfiError::UnknownRoom));
        }
        drop(listener);
    }

    #[test]
    fn asset_url_strips_credentials_and_refuses_other_routes() {
        let server = ServerUrl::parse("https://chat.example.com/sub").unwrap();
        assert_eq!(
            asset_url(
                &server,
                "https://chat.example.com/sub/file-upload/f1/a.png?rc_uid=u&rc_token=t&download"
            )
            .unwrap(),
            "https://chat.example.com/sub/file-upload/f1/a.png?download="
        );
        assert_eq!(
            asset_url(
                &server,
                "https://chat.example.com/sub/avatar/bob?rc_rid=r&rc_room_type=d"
            )
            .unwrap(),
            "https://chat.example.com/sub/avatar/bob"
        );
        assert_eq!(
            asset_url(&server, "https://chat.example.com/sub/avatar/bob?etag=1").unwrap(),
            "https://chat.example.com/sub/avatar/bob?etag=1"
        );
        for bad in [
            "https://chat.example.com/sub/api/v1/logout",
            "https://other.example.com/sub/avatar/bob",
            "https://u:p@chat.example.com/sub/avatar/bob",
            "/sub/avatar/bob",
            "not a url",
        ] {
            let e = asset_url(&server, bad).unwrap_err();
            assert!(matches!(e, FfiError::InvalidArgument { .. }), "{bad}");
            assert!(!e.to_string().contains("example"), "{e}");
        }
    }
}
