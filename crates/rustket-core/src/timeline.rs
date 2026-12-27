//! Message timelines of a room or a thread.
//!
//! Messages are ordered by `(ts, _id)` and deduplicated by `_id`. A room timeline
//! holds top-level messages and thread replies sent with `tshow` ("also send to
//! channel"); a thread timeline holds the replies of one thread plus its parent.
//! Local pending messages (client `_id` from `rocketchat::ids::random_id`) live in
//! the same ordering with a [`DeliveryState`] and are replaced when the server
//! echo with the same `_id` arrives.
//!
//! A server copy older than the stored one (by `_updatedAt`) never replaces it,
//! so a REST result read before a realtime update cannot roll it back.
//!
//! A room timeline only shows a contiguous range of history: from the newest
//! message down to the oldest loaded page (the *window*). Rocket.Chat broadcasts
//! changes to old messages (reactions, edits, thread-parent counters) and
//! `chat.syncMessages` returns them; such a message is updated when it is already
//! shown and ignored otherwise, so it never extends the window and leaves no gap
//! above it. Pagination always continues from the window's oldest edge.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::{DateTime, TimeZone, Utc};
use rocketchat::RcDate;
use rocketchat::models::Message;
use rocketchat::rest::HistoryCursor;

use crate::e2e::outgoing::Blocked;

pub mod thread;

/// Default page size for history requests.
pub const PAGE_SIZE: u32 = 50;

static NEXT_TIMELINE_ID: AtomicU64 = AtomicU64::new(1);

/// Identifies one page request: the timeline instance and the request number.
/// A result whose ticket is no longer the outstanding request (the timeline was
/// reset, closed and reopened, or a newer request replaced it) is dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PageTicket {
    timeline: u64,
    request: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum DeliveryState {
    /// Known to the server.
    #[default]
    Sent,
    /// Local message waiting for the server.
    Sending,
    /// Not sent; the UI offers retry/discard.
    Failed {
        /// Why; empty while it waits.
        error: String,
        /// It is sent by itself (the app's queue) once this is over.
        waiting: Option<WaitFor>,
    },
}

impl DeliveryState {
    /// What it waits for until it is sent by itself.
    pub fn waiting(&self) -> Option<WaitFor> {
        match self {
            DeliveryState::Failed { waiting, .. } => *waiting,
            _ => None,
        }
    }
}

/// What a message that is sent by itself waits for; the apps word it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WaitFor {
    /// The connection, and the state of its room after a reconnect.
    Connection,
    /// An earlier message that is being sent.
    InFlight,
    /// An earlier message of its room that waits itself.
    Earlier,
    /// The next try after a failure in passing.
    NextTry,
    /// Its encrypted room can be sent to again.
    Room(Blocked),
    /// The room key. The server allows plaintext: sent now, it goes out
    /// unencrypted.
    RoomKey,
    /// Encryption: the message only goes out encrypted, and its room or its
    /// server has it off.
    Encryption,
    /// The user's word: it was written while its room was encrypted without a
    /// key, and encryption is off now. Sent now, it goes out unencrypted.
    Consent,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TimelineItem {
    pub message: Message,
    pub state: DeliveryState,
}

impl TimelineItem {
    pub fn is_pending(&self) -> bool {
        self.state != DeliveryState::Sent
    }

    /// What it waits for until it is sent by itself.
    pub fn waiting(&self) -> Option<WaitFor> {
        self.state.waiting()
    }

    /// Waits to be sent by itself.
    pub fn is_waiting(&self) -> bool {
        self.waiting().is_some()
    }

    /// Not sent, and only the user can send it again.
    pub fn is_unsent(&self) -> bool {
        matches!(self.state, DeliveryState::Failed { waiting: None, .. })
    }

    /// Not sent, and left to the user: also one that would go out by itself
    /// only if encryption, off now, is switched on again, or on their word.
    pub fn needs_user(&self) -> bool {
        self.is_unsent()
            || matches!(
                self.waiting(),
                Some(WaitFor::Encryption | WaitFor::Consent | WaitFor::Room(Blocked::Ask(_)))
            )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimelineKind {
    Room,
    Thread { tmid: String },
}

/// Cursor for loading older messages.
#[derive(Debug, Clone)]
pub enum PageCursor {
    /// Room history via `loadHistory`.
    History(HistoryCursor),
}

#[derive(Debug, Clone, Default)]
pub struct Pagination {
    /// More messages exist before the oldest loaded one (assumed until proven otherwise).
    pub has_more_before: bool,
    pub loading_before: bool,
    /// At least one page was loaded.
    pub loaded: bool,
    /// Error of the last page request.
    pub error: Option<String>,
    /// Messages the last successful page added to this timeline. A room history
    /// page can consist of thread replies only (hidden here); when this is 0 and
    /// `has_more_before` is still true, load the next page right away.
    pub last_page_added: usize,
    cursor: Option<PageCursor>,
    /// `ts` (ms) of the oldest message of the loaded window, `i64::MIN` once
    /// the start of the room (thread) is reached. `None` before the first page
    /// (thread: before the first one with a readable reply).
    window_floor: Option<i64>,
    /// Thread: how far the pages have come.
    walk: Option<thread::Walk>,
    /// Thread: the offset of the outstanding request.
    thread_offset: u64,
    /// The outstanding page request.
    in_flight: Option<u64>,
    /// Messages the server deleted while the request was outstanding, or before
    /// the first page: dropped from the page, and never seeded
    /// ([`Timeline::seed_cached`]).
    deleted_in_flight: HashSet<String>,
    /// The server said that the first page is not for this user
    /// ([`Timeline::refuse`]): nothing is seeded until it is asked again.
    refused: bool,
    /// First page: messages the server sent while the request was
    /// outstanding, which the page may lack or bring as they were before.
    changed_in_flight: HashSet<String>,
    /// Thread: loaded replies deleted while the request was outstanding.
    shift_in_flight: u64,
    /// Thread: the last page was not seen to adjoin the loaded replies and
    /// was dropped.
    pub last_page_dropped: bool,
    /// How often the first page failed in a row.
    first_failed: u32,
}

impl Pagination {
    /// Thread: the last page was dropped, or the pages are filling a gap, so
    /// that it brought no reply older than the loaded ones: the next one is to
    /// be asked for at once. Comes to an end by itself.
    pub fn asks_again(&self) -> bool {
        let reached = self.walk.as_ref().map(|w| w.reached);
        self.has_more_before && (self.last_page_dropped || reached > self.window_floor)
    }

    /// The `ts` (ms) the pages have come down to without a gap: the window's
    /// floor, or, while the pages of a thread fill a gap, how far the filling
    /// has come. `None` before a page said so.
    fn reached(&self) -> Option<i64> {
        let floor = self.window_floor?;
        Some(self.walk.as_ref().map_or(floor, |w| w.reached.max(floor)))
    }
}

/// A first page that failed over rows it was to replace
/// ([`Timeline::failed_first_page`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FailedFirstPage {
    epoch: (u64, u64),
    /// How often in a row, for the wait before it is asked again.
    pub times: u32,
}

/// The newest message a room or thread is known to have: its time, and its id
/// with its last change where the server names it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Newest {
    pub at: Option<RcDate>,
    pub last: Option<(String, Option<RcDate>)>,
}

impl Newest {
    /// A later message, or the same one changed since.
    fn is_after(&self, old: &Self) -> bool {
        let updated = |n: &Self| n.last.as_ref().and_then(|(_, u)| *u);
        self.at > old.at || (self.at == old.at && updated(self) > updated(old))
    }
}

/// How the rows from the offline cache stand to the room or thread.
#[derive(Debug, Clone)]
struct Saved {
    /// The server was connected when they were seeded.
    connected: bool,
    /// They lack messages only the first page brings.
    behind: bool,
    /// What was known when that was last looked at.
    newest: Newest,
    /// Made the room newer since, and is not here (yet).
    missing: Option<Newest>,
}

/// Whether a failed first page says that the room or thread is not (any more)
/// for this user to read: what is saved of it is not shown then. A failure in
/// passing, a limit, a session that ended or an answer too large say nothing of
/// the kind. The kinds: `error-not-allowed` (also of `loadHistory`), 403 and
/// 404 of `rooms.history` as the API answers them, with an `error` (what stands
/// before the server answers with a page or without one), and the codes for a
/// room or a thread's first message that is gone.
pub fn page_refused(e: &rocketchat::Error) -> bool {
    use crate::inbox::load::{Class, classify};
    match classify(e) {
        Class::NotAllowed => true,
        Class::Other => {
            matches!(
                e,
                rocketchat::Error::Api {
                    status: 403 | 404,
                    error: Some(_),
                    ..
                }
            ) || matches!(
                e.api_error_code(),
                Some("error-invalid-message" | "error-invalid-room" | "error-room-not-found")
            )
        }
        Class::RateLimited(_) | Class::Transient | Class::NotFound => false,
    }
}

type Key = (i64, String);

fn ts_ms(m: &Message) -> i64 {
    m.ts.or(m.updated_at).map_or(0, |d| d.timestamp_millis())
}

#[derive(Debug, Clone)]
pub struct Timeline {
    rid: String,
    kind: TimelineKind,
    items: BTreeMap<Key, TimelineItem>,
    index: HashMap<String, i64>,
    /// Thread parent (thread timelines only).
    parent: Option<Message>,
    pub pagination: Pagination,
    /// Subscription `ls` captured when the room was opened.
    unread_since: Option<RcDate>,
    /// The catch-up time (server clock): this timeline holds every change of
    /// its loaded window up to it, so `chat.syncMessages` asks from here. Only
    /// evidence of that moves it: a stream message while no event can have
    /// been missed, the first page, a room sync asked from it
    /// (`sync::driver::apply_resync`). A REST result (an own send, an older
    /// page) proves nothing about the rest of the room and leaves it alone.
    /// One fallback: after an empty or failed first page it is set from the
    /// room's own times, else from the clock less a margin, if still unset
    /// (`Workspace::finish_load_older_ticket`).
    /// A thread timeline keeps it too, but nothing reads it there.
    last_updated_at: Option<RcDate>,
    /// Events may have been missed since the catch-up time was set (a lost
    /// connection or stream, a resync): stream messages no longer move it
    /// until a catch-up that started afterwards ends ([`Self::release`]).
    held: bool,
    /// Newest `_updatedAt` of the stream messages applied while held.
    held_newest: Option<RcDate>,
    /// The catch-up generation in which the last page was requested while no
    /// event could have been missed (`Workspace::begin_load_older_ticket`),
    /// else `None`.
    request_whole: Option<u64>,
    version: u64,
    id: u64,
    next_request: u64,
    /// Number of [`Self::reset`] calls.
    resets: u64,
    /// Ids of messages shown but not trusted: from the offline cache
    /// ([`Self::seed_cached`]) or from before a reload ([`Self::reset`]);
    /// dropped when the first page from the server arrives.
    seeded: HashSet<String>,
    /// Some of them came from the offline cache.
    from_cache: bool,
    /// What is known of those until the first page replaces them.
    saved: Option<Saved>,
    /// Read floor (ms): every message this timeline accepts with `ts` before it
    /// has been marked read by the server (`messagesRead`). Raised by
    /// [`Self::mark_read_before`], applied in [`Self::put`], kept by
    /// [`Self::reset`]. The thread parent is stored outside `put` and gets none.
    read_until: Option<i64>,
}

impl Timeline {
    pub fn new_room(rid: impl Into<String>) -> Self {
        Self::new(rid.into(), TimelineKind::Room)
    }

    pub fn new_thread(rid: impl Into<String>, tmid: impl Into<String>) -> Self {
        Self::new(rid.into(), TimelineKind::Thread { tmid: tmid.into() })
    }

    fn new(rid: String, kind: TimelineKind) -> Self {
        Self {
            rid,
            kind,
            items: BTreeMap::new(),
            index: HashMap::new(),
            parent: None,
            pagination: Pagination {
                has_more_before: true,
                ..Default::default()
            },
            unread_since: None,
            last_updated_at: None,
            held: false,
            held_newest: None,
            request_whole: None,
            version: 0,
            id: NEXT_TIMELINE_ID.fetch_add(1, Ordering::Relaxed),
            next_request: 0,
            resets: 0,
            seeded: HashSet::new(),
            from_cache: false,
            saved: None,
            read_until: None,
        }
    }

    /// Changes when the timeline is replaced (reset, or a new timeline for
    /// the same room): history loaded under another epoch is a reload.
    pub fn epoch(&self) -> (u64, u64) {
        (self.id, self.resets)
    }

    pub fn rid(&self) -> &str {
        &self.rid
    }

    pub fn kind(&self) -> &TimelineKind {
        &self.kind
    }

    pub fn tmid(&self) -> Option<&str> {
        match &self.kind {
            TimelineKind::Thread { tmid } => Some(tmid),
            TimelineKind::Room => None,
        }
    }

    /// Increments on every change; use it to memoise derived views.
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn parent(&self) -> Option<&Message> {
        self.parent.as_ref()
    }

    pub fn last_updated_at(&self) -> Option<RcDate> {
        self.last_updated_at
    }

    fn bump(&mut self) {
        self.version = self.version.wrapping_add(1);
    }

    /// Whether `m` belongs here (room: not a thread reply unless `tshow`; thread:
    /// a reply of this thread).
    pub fn accepts(&self, m: &Message) -> bool {
        if m.rid != self.rid {
            return false;
        }
        match &self.kind {
            TimelineKind::Room => m.tmid.is_none() || m.tshow == Some(true),
            TimelineKind::Thread { tmid } => m.tmid.as_deref() == Some(tmid.as_str()),
        }
    }

    /// Whether `m` is an older copy of what is stored (by `_updatedAt`).
    fn is_stale(&self, m: &Message) -> bool {
        let stored = match &self.kind {
            TimelineKind::Thread { tmid } if &m.id == tmid => self.parent.as_ref(),
            _ => self
                .get(&m.id)
                .filter(|i| !i.is_pending())
                .map(|i| &i.message),
        };
        matches!(
            (stored.and_then(|s| s.updated_at), m.updated_at),
            (Some(old), Some(new)) if new < old
        )
    }

    /// Whether a message that is not shown yet lies inside the loaded window
    /// (always true before the first page).
    fn in_window(&self, m: &Message) -> bool {
        match self.pagination.window_floor {
            Some(floor) => ts_ms(m) >= floor,
            None => true,
        }
    }

    /// A stream message: the catch-up time moves to its `_updatedAt` unless
    /// held.
    fn note_updated(&mut self, m: &Message) {
        let Some(u) = m.updated_at else {
            return;
        };
        if self.held {
            self.held_newest = self.held_newest.max(Some(u));
        } else {
            self.advance(Some(u));
        }
    }

    /// Moves the catch-up time forward to `at`.
    pub(crate) fn advance(&mut self, at: Option<RcDate>) {
        if at > self.last_updated_at {
            self.last_updated_at = at;
        }
    }

    /// Whether events may have been missed since the catch-up time was set.
    pub fn is_held(&self) -> bool {
        self.held
    }

    /// Events may have been missed from now on: the catch-up time stays
    /// where it is until [`Self::release`].
    pub(crate) fn hold(&mut self) {
        self.held = true;
    }

    /// A catch-up that started after the last missed event ended (the client
    /// has every change up to now): the stream messages applied meanwhile
    /// move the catch-up time again.
    pub(crate) fn release(&mut self) {
        if std::mem::take(&mut self.held) {
            let newest = self.held_newest.take();
            self.advance(newest);
        }
    }

    pub(crate) fn request_whole(&self) -> Option<u64> {
        self.request_whole
    }

    pub(crate) fn set_request_whole(&mut self, generation: Option<u64>) {
        self.request_whole = generation;
    }

    /// Inserts or replaces a message from the stream (see [`Self::upsert_from`]);
    /// it moves the catch-up time unless held. Tests only: production code
    /// says where a message came from.
    #[cfg(test)]
    pub(crate) fn upsert(&mut self, m: Message) -> bool {
        self.upsert_from(m, true)
    }

    /// Inserts or replaces a server message. `_hidden` messages and copies older
    /// than the stored one are ignored; a message that no longer belongs here is
    /// removed; a room message outside the loaded window is only updated when
    /// already shown. `live`: it came from the stream, whose messages move the
    /// catch-up time (a REST result, a page or a sync does not). Returns
    /// whether anything changed.
    pub(crate) fn upsert_from(&mut self, m: Message, live: bool) -> bool {
        if m.hidden == Some(true) || self.is_stale(&m) {
            return false;
        }
        if let TimelineKind::Thread { tmid } = &self.kind
            && &m.id == tmid
        {
            // Ids are client-chosen: a message of another room is never
            // this thread's parent.
            if m.rid != self.rid {
                return false;
            }
            if live {
                self.note_updated(&m);
            }
            if self.parent.as_ref() == Some(&m) {
                return false;
            }
            self.parent = Some(m);
            self.bump();
            return true;
        }
        if !self.accepts(&m) {
            return self.remove(&m.id);
        }
        if live {
            self.note_updated(&m);
        }
        if self.pagination.in_flight.is_some() && !self.pagination.loaded {
            self.pagination.changed_in_flight.insert(m.id.clone());
        }
        if !self.contains(&m.id) && !self.in_window(&m) {
            return false;
        }
        self.put(m, DeliveryState::Sent)
    }

    fn put(&mut self, mut m: Message, state: DeliveryState) -> bool {
        if let Some(floor) = self.read_until
            && m.unread == Some(true)
            && m.ts.is_some_and(|ts| ts.timestamp_millis() < floor)
        {
            m.unread = None;
        }
        let ts = ts_ms(&m);
        if let Some(old_ts) = self.index.get(&m.id).copied() {
            let key = (old_ts, m.id.clone());
            if let Some(old) = self.items.get(&key)
                && old.message == m
                && old.state == state
            {
                return false;
            }
            self.items.remove(&key);
        }
        self.index.insert(m.id.clone(), ts);
        self.items
            .insert((ts, m.id.clone()), TimelineItem { message: m, state });
        self.bump();
        true
    }

    /// The server deleted message `id`, or it is not of this timeline any more:
    /// a page on its way does not bring it back.
    pub fn remove(&mut self, id: &str) -> bool {
        if self.pagination.in_flight.is_some() || !self.pagination.loaded {
            self.pagination.deleted_in_flight.insert(id.to_owned());
        }
        self.take_out(id)
    }

    fn take_out(&mut self, id: &str) -> bool {
        if let TimelineKind::Thread { tmid } = &self.kind
            && tmid == id
            && self.parent.take().is_some()
        {
            self.bump();
            return true;
        }
        match self.index.remove(id) {
            Some(ts) => {
                let removed = self.items.remove(&(ts, id.to_owned()));
                // Moved the server positions of every older reply.
                if matches!(self.kind, TimelineKind::Thread { .. })
                    && self.pagination.in_flight.is_some()
                    && removed.as_ref().is_some_and(|i| !i.is_pending())
                {
                    self.pagination.shift_in_flight += 1;
                }
                self.bump();
                true
            }
            None => false,
        }
    }

    /// Adds messages (any order) like a page: through [`Self::upsert_from`],
    /// leaving the catch-up time alone.
    pub fn extend(&mut self, messages: impl IntoIterator<Item = Message>) -> bool {
        self.extend_counting(messages) > 0
    }

    /// Adds a page: its messages do not move the catch-up time (the first
    /// page does that, [`Self::finish_older`]).
    fn extend_counting(&mut self, messages: impl IntoIterator<Item = Message>) -> usize {
        let mut added = 0;
        for m in messages {
            let new = !self.contains(&m.id);
            if self.upsert_from(m, false) && new {
                added += 1;
            }
        }
        added
    }

    /// Adds a local message in `Sending` state (its `ts` should be "now").
    pub fn insert_pending(&mut self, m: Message) -> bool {
        self.put(m, DeliveryState::Sending)
    }

    /// Re-inserts a pending item kept outside the timeline (the workspace outbox)
    /// unless the message is already present.
    pub fn restore_pending(&mut self, item: TimelineItem) -> bool {
        if self.contains(&item.message.id) || !item.is_pending() {
            return false;
        }
        self.put(item.message, item.state)
    }

    pub fn mark_failed(&mut self, id: &str, error: impl Into<String>) -> bool {
        self.set_state(
            id,
            DeliveryState::Failed {
                error: error.into(),
                waiting: None,
            },
        )
    }

    /// Not sent, but sent again by itself later.
    pub fn mark_waiting(&mut self, id: &str, waiting: WaitFor) -> bool {
        self.set_state(
            id,
            DeliveryState::Failed {
                error: String::new(),
                waiting: Some(waiting),
            },
        )
    }

    /// Back to `Sending` (retry).
    pub fn mark_sending(&mut self, id: &str) -> bool {
        self.set_state(id, DeliveryState::Sending)
    }

    fn set_state(&mut self, id: &str, state: DeliveryState) -> bool {
        let Some(ts) = self.index.get(id).copied() else {
            return false;
        };
        match self.items.get_mut(&(ts, id.to_owned())) {
            Some(item) if item.is_pending() && item.state != state => {
                item.state = state;
                self.bump();
                true
            }
            _ => false,
        }
    }

    /// Removes a pending (not yet sent) message. It may have arrived: the
    /// server's copy comes with a page like any other.
    pub fn discard_pending(&mut self, id: &str) -> bool {
        if self.get(id).is_some_and(TimelineItem::is_pending) {
            self.take_out(id)
        } else {
            false
        }
    }

    pub fn get(&self, id: &str) -> Option<&TimelineItem> {
        let ts = self.index.get(id)?;
        self.items.get(&(*ts, id.to_owned()))
    }

    pub fn contains(&self, id: &str) -> bool {
        self.index.contains_key(id)
    }

    /// Items oldest first.
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &TimelineItem> + '_ {
        self.items.values()
    }

    pub fn messages(&self) -> impl DoubleEndedIterator<Item = &Message> + '_ {
        self.items.values().map(|i| &i.message)
    }

    /// Newest message one can react to: delivered, not a system message
    /// (removed messages included) and, in a room timeline (`in_thread`
    /// false), not a thread reply shown in the channel.
    pub fn last_reactable(&self, in_thread: bool) -> Option<&Message> {
        self.items
            .values()
            .rev()
            .filter(|i| i.state == DeliveryState::Sent)
            .map(|i| &i.message)
            .find(|m| !m.is_system() && (in_thread || m.tmid.is_none()))
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn oldest(&self) -> Option<&Message> {
        self.messages().next()
    }

    pub fn newest(&self) -> Option<&Message> {
        self.messages().next_back()
    }

    pub fn pending(&self) -> impl Iterator<Item = &TimelineItem> + '_ {
        self.items.values().filter(|i| i.is_pending())
    }

    /// `messagesRead` for this whole timeline: every message with `ts` before
    /// `until` (ms, exclusive) is read, and the read floor rises to `until`.
    /// Walks only the range between the old floor and `until` (below the floor
    /// every item is already read). Returns the number of messages changed.
    pub(crate) fn mark_read_before(&mut self, until: i64) -> usize {
        let old = self.read_until.unwrap_or(i64::MIN);
        if until <= old {
            return 0;
        }
        self.read_until = Some(until);
        let mut changed = 0;
        for item in self
            .items
            .range_mut((old, String::new())..(until, String::new()))
            .map(|(_, i)| i)
        {
            if item.message.unread == Some(true) && item.message.ts.is_some() {
                item.message.unread = None;
                changed += 1;
            }
        }
        if changed > 0 {
            self.bump();
        }
        changed
    }

    /// `messagesRead` for some of this timeline's messages (`pred`): those with
    /// `ts` before `until` (ms, exclusive), thread parent included, are read.
    /// The read floor stays. Returns the number of messages changed.
    pub(crate) fn mark_read_where(&mut self, until: i64, pred: impl Fn(&Message) -> bool) -> usize {
        let due = |m: &Message| {
            m.unread == Some(true)
                && m.ts.is_some_and(|ts| ts.timestamp_millis() < until)
                && pred(m)
        };
        let mut changed = 0;
        if let Some(p) = self.parent.as_mut()
            && due(p)
        {
            p.unread = None;
            changed += 1;
        }
        for item in self
            .items
            .range_mut(..(until, String::new()))
            .map(|(_, i)| i)
        {
            if due(&item.message) {
                item.message.unread = None;
                changed += 1;
            }
        }
        if changed > 0 {
            self.bump();
        }
        changed
    }

    /// Rewrites messages in place (thread parent included), e.g. to show the
    /// decrypted content of end-to-end encrypted messages. `f` returns whether
    /// it changed the message; the version is bumped if any did. `_id`, `ts`
    /// and `tmid` must not be changed.
    pub fn rewrite(&mut self, f: &mut dyn FnMut(&mut Message) -> bool) -> bool {
        let mut changed = false;
        if let Some(p) = self.parent.as_mut() {
            changed |= f(p);
        }
        for item in self.items.values_mut() {
            changed |= f(&mut item.message);
        }
        if changed {
            self.bump();
        }
        changed
    }

    /// Starts the history over, e.g. when a sync reports more changes than can
    /// be applied incrementally or an import added messages; the next
    /// [`Self::begin_load_older`] starts again at the newest message.
    /// The server's messages stay on screen until its page replaces them all,
    /// not trusted, as those of the offline cache ([`Self::seed_cached`]).
    /// Results of requests made before the reset are dropped. The read floor
    /// stays: the server's marks do not come back.
    pub fn reset(&mut self) {
        self.seeded = self
            .items
            .values()
            .filter(|i| !i.is_pending())
            .map(|i| i.message.id.clone())
            .collect();
        self.from_cache &= !self.seeded.is_empty();
        self.pagination = Pagination {
            has_more_before: true,
            ..Default::default()
        };
        self.last_updated_at = None;
        self.held_newest = None;
        self.resets += 1;
        self.bump();
    }

    // --- offline cache ----------------------------------------------------------

    /// Shows messages from the offline cache before the first page arrived
    /// (no-op once a page was loaded). They are not trusted: the first page
    /// from the server replaces all of them, so a message deleted or edited
    /// meanwhile never stays. The `chat.syncMessages` watermark is left
    /// alone. Returns whether anything was added.
    pub fn seed_cached(&mut self, parent: Option<Message>, messages: Vec<Message>) -> bool {
        if self.pagination.loaded || self.pagination.refused {
            return false;
        }
        let watermark = self.last_updated_at;
        let mut changed = false;
        if let (TimelineKind::Thread { tmid }, Some(p)) = (&self.kind, parent)
            && self.parent.is_none()
            && &p.id == tmid
        {
            self.parent = Some(p);
            changed = true;
        }
        for m in messages {
            if self.contains(&m.id)
                || self.pagination.deleted_in_flight.contains(&m.id)
                || !self.accepts(&m)
                || m.hidden == Some(true)
            {
                continue;
            }
            let id = m.id.clone();
            if self.put(m, DeliveryState::Sent) {
                self.seeded.insert(id);
                self.from_cache = true;
                changed = true;
            }
        }
        self.last_updated_at = watermark;
        if changed {
            self.bump();
        }
        changed
    }

    /// Whether messages are shown that are not trusted: from the offline
    /// cache or from before a reload. Nothing is read from them.
    pub fn has_seeded(&self) -> bool {
        !self.seeded.is_empty()
    }

    /// The first page failed, is not asked again yet, and rows that are not
    /// trusted stand in its place: to be asked again after a while. A value
    /// taken earlier that is still the current one: nobody asked meanwhile.
    pub fn failed_first_page(&self) -> Option<FailedFirstPage> {
        let p = &self.pagination;
        let due = p.error.is_some() && !p.loaded && !p.loading_before && self.has_seeded();
        due.then(|| FailedFirstPage {
            epoch: self.epoch(),
            times: p.first_failed,
        })
    }

    /// Whether messages from the offline cache are shown.
    pub fn shows_cached(&self) -> bool {
        self.from_cache && self.has_seeded()
    }

    /// Whether they are, and were seeded while the server was connected: the
    /// first page was on its way then already.
    pub fn seeded_connected(&self) -> bool {
        self.shows_cached() && self.saved.as_ref().is_some_and(|s| s.connected)
    }

    /// Whether the room (or thread) has newer messages than the saved rows, as
    /// far as is known: decided when they were seeded, and again when it got
    /// newer ([`Self::note_newer`]).
    pub fn saved_rows_behind(&self) -> bool {
        let saved = self.saved.as_ref().filter(|_| self.shows_cached());
        saved.is_some_and(|s| s.behind || s.missing.is_some())
    }

    /// Saved rows were seeded, with the server connected or not, while `newest`
    /// was known.
    pub(crate) fn note_seeded(&mut self, connected: bool, newest: Newest) {
        if !self.shows_cached() || self.saved.is_some() {
            return;
        }
        self.saved = Some(Saved {
            connected,
            behind: !self.saved_reach(&newest),
            newest,
            missing: None,
        });
    }

    /// `newest` is known now. A message that made the room newer and is not
    /// here may still come by the stream; when the room got newer again
    /// without it, or comes with a later change of it, only the page tells
    /// what else is missing. So too where the server names no message (a
    /// thread).
    pub(crate) fn note_newer(&mut self, newest: Newest) {
        let Some(mut saved) = self.saved.take() else {
            return;
        };
        if saved.missing.as_ref().is_some_and(|m| self.has_just(m)) {
            saved.missing = None;
        }
        if newest.is_after(&saved.newest) && !self.has(&newest) {
            saved.behind |= saved.missing.is_some();
            saved.missing = Some(newest.clone());
        }
        saved.newest = newest;
        self.saved = Some(saved);
    }

    pub(crate) fn has_saved(&self) -> bool {
        self.saved.is_some()
    }

    /// The very message `newest` names is here, unchanged since: it came as the
    /// room got newer by it.
    fn has_just(&self, newest: &Newest) -> bool {
        newest.last.as_ref().is_some_and(|(id, updated)| {
            self.get(id)
                .is_some_and(|i| i.message.updated_at == *updated)
        })
    }

    /// The very message `newest` names is here, as it is now.
    fn has(&self, newest: &Newest) -> bool {
        match (&newest.last, newest.at) {
            (Some((id, updated)), _) => self
                .get(id)
                .is_some_and(|i| i.message.updated_at >= *updated),
            (None, Some(at)) => {
                let at = at.timestamp_millis();
                let mut same = self.items.range((at, String::new())..);
                same.next().is_some_and(|((ts, _), _)| *ts == at)
            }
            (None, None) => true,
        }
    }

    /// Whether the saved rows alone are as new as `newest`.
    fn saved_reach(&self, newest: &Newest) -> bool {
        let saved = |i: &&TimelineItem| self.seeded.contains(&i.message.id);
        let last = self.items.values().rev().find(saved);
        let held = newest
            .last
            .as_ref()
            .is_none_or(|(id, _)| self.seeded.contains(id) && self.has(newest));
        let reach = last.and_then(|i| i.message.ts) >= newest.at;
        newest.at.is_some() && reach && held
    }

    /// The server said that this room or thread is not for the user to read:
    /// the saved rows go, and none are seeded until the page is asked again.
    pub(crate) fn refuse(&mut self, with_parent: bool) {
        self.pagination.refused = true;
        if with_parent && self.parent.take().is_some() {
            self.bump();
        }
        if self.shows_cached() {
            self.pagination.changed_in_flight.clear();
            self.drop_seeded();
        }
    }

    /// Rows of the offline cache stand where the first page will: it is on its
    /// way or still to be asked, and has not failed.
    pub fn cached_awaits_page(&self) -> bool {
        self.shows_cached() && !self.pagination.loaded && self.pagination.error.is_none()
    }

    /// Whether `ticket` is the request on its way.
    pub fn is_outstanding(&self, ticket: PageTicket) -> bool {
        ticket.timeline == self.id && self.pagination.in_flight == Some(ticket.request)
    }

    /// The time (ms) of the oldest row the first page replaces.
    pub fn oldest_seeded(&self) -> Option<i64> {
        let seeded = |i: &&TimelineItem| self.seeded.contains(&i.message.id);
        self.items.values().find(seeded).map(|i| ts_ms(&i.message))
    }

    /// Drops the messages that are not trusted (the first page from the
    /// server arrived). Messages delivered in realtime meanwhile stay, and so
    /// does the new state of one that changed while the page was asked.
    fn drop_seeded(&mut self) {
        let changed = std::mem::take(&mut self.pagination.changed_in_flight);
        self.from_cache = false;
        self.saved = None;
        if self.seeded.is_empty() {
            return;
        }
        let seeded = std::mem::take(&mut self.seeded);
        self.items.retain(|(_, id), item| {
            item.is_pending() || !seeded.contains(id) || changed.contains(id)
        });
        self.index = self
            .items
            .keys()
            .map(|(ts, id)| (id.clone(), *ts))
            .collect();
        self.bump();
    }

    // --- unread divider -------------------------------------------------------

    /// Captures the subscription's last-seen time when the room is opened.
    pub fn set_unread_since(&mut self, ls: Option<RcDate>) {
        if self.unread_since != ls {
            self.unread_since = ls;
            self.bump();
        }
    }

    pub fn unread_since(&self) -> Option<RcDate> {
        self.unread_since
    }

    /// Id of the first message after the captured `ls` not sent by `me`; the
    /// unread divider goes above it.
    pub fn unread_divider(&self, me: &str) -> Option<&str> {
        let ls = self.unread_since?.timestamp_millis();
        self.items
            .range((ls + 1, String::new())..)
            .map(|(_, i)| i)
            .find(|i| !i.is_pending() && i.message.u.id != me)
            .map(|i| i.message.id.as_str())
    }

    /// The oldest message newer than `since` (ms) not sent by `me` that
    /// `shown` accepts (pending messages never count): the first unread
    /// message for the last-seen time `since`.
    pub fn first_unread_after(
        &self,
        since: i64,
        me: &str,
        shown: impl Fn(&Message) -> bool,
    ) -> Option<&TimelineItem> {
        self.items
            .range((since.saturating_add(1), String::new())..)
            .map(|(_, i)| i)
            .find(|i| !i.is_pending() && i.message.u.id != me && shown(&i.message))
    }

    /// The loaded messages newer than `since` (ms) not sent by `me` that
    /// `shown` accepts, oldest first (see [`Self::first_unread_after`]).
    pub fn unread_after<'a>(
        &'a self,
        since: i64,
        me: &'a str,
        shown: impl Fn(&Message) -> bool + 'a,
    ) -> impl Iterator<Item = &'a TimelineItem> + 'a {
        self.items
            .range((since.saturating_add(1), String::new())..)
            .map(|(_, i)| i)
            .filter(move |i| !i.is_pending() && i.message.u.id != me && shown(&i.message))
    }

    /// Whether messages newer than `since` (ms) may exist older than the
    /// loaded history (Rocket.Chat's `unreadNotLoaded`), or in a gap of a
    /// thread that is being filled; always true before the first page.
    pub fn unloaded_after(&self, since: i64) -> bool {
        let p = &self.pagination;
        p.reached()
            .is_none_or(|reached| p.has_more_before && reached > since)
    }

    /// The `ts` (ms) from which on the history is loaded, the value
    /// [`Self::unloaded_after`] compares with; others at exactly this time
    /// may be missing. `None` while no page has said it, and once the start
    /// of the room (thread) is reached.
    pub fn loaded_from(&self) -> Option<i64> {
        let p = &self.pagination;
        p.reached()
            .filter(|r| p.has_more_before && !matches!(*r, i64::MIN | i64::MAX))
    }

    // --- pagination -----------------------------------------------------------

    /// Starts loading older room history. Returns the cursor to run
    /// (`HistoryCursor::next_page`) or `None` when already loading or at the start.
    /// Continues from the loaded window's oldest edge; without a loaded page it
    /// starts at the newest message (never below messages that merely arrived in
    /// realtime or are pending with a client-clock `ts`).
    pub fn begin_load_older(&mut self) -> Option<HistoryCursor> {
        self.begin_load_older_ticket().map(|(c, _)| c)
    }

    /// [`Self::begin_load_older`] with a ticket for [`Self::finish_load_older_ticket`].
    pub fn begin_load_older_ticket(&mut self) -> Option<(HistoryCursor, PageTicket)> {
        if self.pagination.loading_before || !self.pagination.has_more_before {
            return None;
        }
        let cursor = match &self.pagination.cursor {
            Some(PageCursor::History(c)) => c.clone(),
            _ => HistoryCursor::new(self.rid.clone(), PAGE_SIZE),
        };
        let ticket = self.start_request();
        Some((cursor, ticket))
    }

    fn start_request(&mut self) -> PageTicket {
        self.next_request += 1;
        self.pagination.in_flight = Some(self.next_request);
        if self.pagination.loaded {
            self.pagination.deleted_in_flight.clear();
        }
        self.pagination.changed_in_flight.clear();
        self.pagination.shift_in_flight = 0;
        self.pagination.last_page_dropped = false;
        self.pagination.refused = false;
        self.pagination.loading_before = true;
        self.bump();
        PageTicket {
            timeline: self.id,
            request: self.next_request,
        }
    }

    /// Ends the outstanding request if `ticket` is it (`None`: whichever is
    /// outstanding). Returns false for a stale result, which must be dropped.
    fn end_request(&mut self, ticket: Option<PageTicket>) -> bool {
        let current = match (ticket, self.pagination.in_flight) {
            (_, None) => false,
            (None, Some(_)) => true,
            (Some(t), Some(r)) => t.timeline == self.id && t.request == r,
        };
        if current {
            self.pagination.in_flight = None;
            self.pagination.loading_before = false;
        }
        current
    }

    /// Completes [`Self::begin_load_older`] with the advanced cursor. Dropped when
    /// no request is outstanding (e.g. the timeline was reset meanwhile); use the
    /// ticket variant to also tell apart requests made before a reset.
    pub fn finish_load_older(
        &mut self,
        cursor: HistoryCursor,
        result: Result<Vec<Message>, String>,
    ) -> bool {
        self.finish_older(None, cursor, result)
    }

    /// Completes [`Self::begin_load_older_ticket`]; a stale ticket is dropped.
    /// Returns whether the result was applied.
    pub fn finish_load_older_ticket(
        &mut self,
        ticket: PageTicket,
        cursor: HistoryCursor,
        result: Result<Vec<Message>, String>,
    ) -> bool {
        self.finish_older(Some(ticket), cursor, result)
    }

    fn page_failed(&mut self, error: String) {
        self.pagination.error = Some(error);
        if !self.pagination.loaded {
            self.pagination.first_failed = self.pagination.first_failed.saturating_add(1);
        }
    }

    fn finish_older(
        &mut self,
        ticket: Option<PageTicket>,
        cursor: HistoryCursor,
        result: Result<Vec<Message>, String>,
    ) -> bool {
        if !self.end_request(ticket) {
            return false;
        }
        match result {
            Ok(mut messages) => {
                let deleted = std::mem::take(&mut self.pagination.deleted_in_flight);
                self.pagination.error = None;
                let first = !self.pagination.loaded;
                if first {
                    self.drop_seeded();
                }
                let floor = if cursor.is_done() {
                    i64::MIN
                } else {
                    let oldest = messages.iter().filter(|m| m.ts.is_some()).map(ts_ms).min();
                    match (oldest, self.pagination.window_floor) {
                        (Some(o), Some(f)) => o.min(f),
                        (Some(o), None) => o,
                        (None, f) => f.unwrap_or(i64::MIN),
                    }
                };
                self.pagination.window_floor = Some(floor);
                if first {
                    // Refused messages of the page count: no sync asks for them again.
                    self.advance(newest_update(&messages).max(cursor.last_raw_newest_updated()));
                }
                messages.retain(|m| !deleted.contains(&m.id));
                self.pagination.last_page_added = self.extend_counting(messages);
                if first {
                    self.prune_below_window();
                }
                self.pagination.loaded = true;
                self.pagination.has_more_before = !cursor.is_done();
                self.pagination.cursor = Some(PageCursor::History(cursor));
            }
            Err(e) => self.page_failed(e),
        }
        self.bump();
        true
    }

    /// Drops server messages below the window (they arrived in realtime before
    /// the first page and would show above a gap).
    fn prune_below_window(&mut self) {
        let Some(floor) = self.pagination.window_floor else {
            return;
        };
        let before = self.items.len();
        self.items
            .retain(|(ts, _), item| item.is_pending() || *ts >= floor);
        if self.items.len() != before {
            self.index = self
                .items
                .keys()
                .map(|(ts, id)| (id.clone(), *ts))
                .collect();
        }
    }

    /// Sets the `chat.syncMessages` watermark when no message provided one (an
    /// empty room), so a resync still asks for messages posted meanwhile.
    pub fn set_sync_watermark_if_missing(&mut self, at: RcDate) {
        if self.last_updated_at.is_none() {
            self.last_updated_at = Some(at);
        }
    }
}

/// The newest `_updatedAt` of `messages`: the client holds every change of
/// their room up to it once a newest page or a room sync brought them.
pub(crate) fn newest_update(messages: &[Message]) -> Option<RcDate> {
    messages.iter().filter_map(|m| m.updated_at).max()
}

// --- grouping helpers ----------------------------------------------------------

/// `None` when the local time is outside chrono's range (`date_naive()` panics there).
fn local_day<Tz: TimeZone>(d: DateTime<Utc>, tz: &Tz) -> Option<chrono::NaiveDate> {
    rocketchat::date::local_date(&d.with_timezone(tz))
}

/// Whether `cur` starts a new local day relative to `prev` (or is the first message).
pub fn is_new_day<Tz: TimeZone>(prev: Option<&Message>, cur: &Message, tz: &Tz) -> bool {
    let (Some(p), Some(c)) = (prev.and_then(|p| p.ts), cur.ts) else {
        return prev.is_none();
    };
    local_day(p.0, tz) != local_day(c.0, tz)
}

/// Whether `cur` continues `prev`'s group (no avatar/name header):
/// [`continues_author`], on the same local day, and `cur` is not the first unread
/// message.
pub fn is_sequential<Tz: TimeZone>(
    prev: &Message,
    cur: &Message,
    grouping_period_secs: i64,
    tz: &Tz,
    unread_divider: Option<&str>,
) -> bool {
    unread_divider != Some(cur.id.as_str())
        && continues_author(prev, cur, grouping_period_secs)
        && !is_new_day(Some(prev), cur, tz)
}

/// The part of [`is_sequential`] that hangs on the two messages alone: same
/// author, alias, avatar and emoji, `cur` less than `grouping_period_secs` after
/// `prev` and not before it, neither a system message nor ungroupable, both in the
/// same thread (or neither). An empty author id continues nothing.
pub fn continues_author(prev: &Message, cur: &Message, grouping_period_secs: i64) -> bool {
    if prev.is_system() || cur.is_system() {
        return false;
    }
    if prev.groupable == Some(false) || cur.groupable == Some(false) {
        return false;
    }
    // An author id the gate emptied.
    if prev.u.id.is_empty()
        || prev.u.id != cur.u.id
        || prev.alias != cur.alias
        || prev.avatar != cur.avatar
        || prev.emoji != cur.emoji
    {
        return false;
    }
    if prev.tmid != cur.tmid {
        return false;
    }
    let (Some(p), Some(c)) = (prev.ts, cur.ts) else {
        return false;
    };
    let diff = c.timestamp_millis().saturating_sub(p.timestamp_millis());
    diff >= 0 && diff < grouping_period_secs.saturating_mul(1000)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::test_util::{fixture, msg, ts};
    use chrono::FixedOffset;
    use rocketchat::models::History;
    use rocketchat::models::Paginated;

    fn unread(id: &str, rid: &str, ms: i64) -> Message {
        let mut m = msg(id, rid, ms, "u");
        m.unread = Some(true);
        m
    }

    fn is_unread(t: &Timeline, id: &str) -> bool {
        t.get(id).unwrap().message.unread == Some(true)
    }

    #[test]
    fn room_event_clears_before_until_strictly() {
        let mut t = Timeline::new_room("r");
        t.extend([unread("a", "r", 1000), unread("b", "r", 2000)]);
        assert_eq!(t.mark_read_before(2000), 1);
        assert!(!is_unread(&t, "a"));
        assert!(is_unread(&t, "b"), "ts == until stays unread");
    }

    #[test]
    fn smaller_until_after_larger_changes_nothing() {
        let mut t = Timeline::new_room("r");
        t.extend([unread("a", "r", 1000), unread("b", "r", 3000)]);
        assert_eq!(t.mark_read_before(2000), 1);
        let v = t.version();
        assert_eq!(t.mark_read_before(1500), 0);
        assert_eq!(t.mark_read_before(2000), 0);
        assert_eq!(t.version(), v);
        assert!(is_unread(&t, "b"));
    }

    #[test]
    fn second_event_walks_only_new_range() {
        let mut t = Timeline::new_room("r");
        t.extend([unread("a", "r", 1000), unread("b", "r", 2000)]);
        assert_eq!(t.mark_read_before(1500), 1);
        // An item below the floor that is unread again (put bypassed) is not
        // walked: the floor guarantees everything below it is read.
        let key = (1000, "a".to_owned());
        t.items.get_mut(&key).unwrap().message.unread = Some(true);
        assert_eq!(t.mark_read_before(2500), 1);
        assert!(is_unread(&t, "a"));
        assert!(!is_unread(&t, "b"));
    }

    #[test]
    fn message_after_until_stays_unread() {
        let mut t = Timeline::new_room("r");
        t.mark_read_before(2000);
        t.upsert(unread("a", "r", 2000));
        t.upsert(unread("b", "r", 3000));
        assert!(is_unread(&t, "a"));
        assert!(is_unread(&t, "b"));
    }

    #[test]
    fn stale_page_after_event_stays_read() {
        let mut t = Timeline::new_room("r");
        t.extend([unread("a", "r", 1000)]);
        assert_eq!(t.mark_read_before(2000), 1);
        let v = t.version();
        // A page asked before the event: same `_updatedAt`, still unread.
        assert!(!t.extend([unread("a", "r", 1000)]));
        assert!(!is_unread(&t, "a"));
        assert_eq!(t.version(), v);
    }

    #[test]
    fn copy_below_floor_is_read() {
        let mut t = Timeline::new_room("r");
        t.mark_read_before(2000);
        let mut edited = unread("a", "r", 1000);
        edited.updated_at = Some(ts(5000));
        assert!(t.upsert(edited));
        assert!(!is_unread(&t, "a"));
        let mut pending = unread("p", "r", 1500);
        pending.temp = Some(true);
        t.insert_pending(pending);
        assert!(!is_unread(&t, "p"));
    }

    #[test]
    fn newer_copy_without_unread_is_read() {
        let mut t = Timeline::new_room("r");
        t.extend([unread("a", "r", 1000)]);
        let mut read = msg("a", "r", 1000, "u");
        read.updated_at = Some(ts(1500));
        assert!(t.upsert(read));
        assert!(!is_unread(&t, "a"));
    }

    #[test]
    fn seed_after_event_stays_read() {
        let mut t = Timeline::new_room("r");
        t.mark_read_before(2000);
        assert!(t.seed_cached(None, vec![unread("a", "r", 1000), unread("b", "r", 3000)]));
        assert!(!is_unread(&t, "a"));
        assert!(is_unread(&t, "b"));
    }

    fn ids(t: &Timeline) -> Vec<&str> {
        t.messages().map(|m| m.id.as_str()).collect()
    }

    /// Answers the request of `ticket` with `page`.
    fn answer(t: &mut Timeline, ticket: PageTicket, page: Vec<Message>) -> bool {
        t.finish_load_older_ticket(ticket, HistoryCursor::new("r", PAGE_SIZE), Ok(page))
    }

    fn page() -> Vec<Message> {
        (1..=4)
            .map(|i| msg(&format!("m{i}"), "r", i * 1000, "u"))
            .collect()
    }

    /// The rows stay over a reload, not trusted, until its page replaces all
    /// of them; a page that fails leaves them, an empty one does not.
    #[test]
    fn rows_stay_until_the_page_of_a_reload() {
        let loaded = || {
            let mut t = Timeline::new_room("r");
            let (_, ticket) = t.begin_load_older_ticket().unwrap();
            assert!(answer(&mut t, ticket, page()));
            t.insert_pending(msg("mine", "r", 9000, "me"));
            assert!(!t.has_seeded());
            t.reset();
            assert_eq!(ids(&t), ["m1", "m2", "m3", "m4", "mine"]);
            assert!(t.has_seeded() && !t.shows_cached() && !t.pagination.loaded);
            assert_eq!(t.last_updated_at(), None);
            t
        };
        let mut t = loaded();
        let (c, ticket) = t.begin_load_older_ticket().unwrap();
        assert!(t.finish_load_older_ticket(ticket, c, Err("offline".into())));
        assert_eq!(t.len(), 5);
        assert!(t.has_seeded() && t.pagination.error.is_some());
        // Reset again before a page came: nothing goes, nothing is trusted.
        t.reset();
        assert_eq!(t.len(), 5);
        let (_, ticket) = t.begin_load_older_ticket().unwrap();
        let mut now = page();
        now.remove(1);
        now[0].msg = "edited".into();
        now.push(msg("m5", "r", 5000, "u"));
        assert!(answer(&mut t, ticket, now));
        assert_eq!(ids(&t), ["m1", "m3", "m4", "m5", "mine"]);
        assert_eq!(t.get("m1").unwrap().message.msg, "edited");
        assert!(!t.has_seeded() && t.pagination.loaded);

        let mut t = loaded();
        let (_, ticket) = t.begin_load_older_ticket().unwrap();
        assert!(answer(&mut t, ticket, Vec::new()));
        assert_eq!(ids(&t), ["mine"]);
    }

    /// What changed while the page of a reload was on its way is right after
    /// it, though the page was read before: an edit, a deletion, a new
    /// message. Seen red (the edit) without `changed_in_flight`.
    #[test]
    fn changes_during_the_page_of_a_reload_stay() {
        let mut t = Timeline::new_room("r");
        let (_, ticket) = t.begin_load_older_ticket().unwrap();
        assert!(answer(&mut t, ticket, page()));
        t.reset();
        let (_, ticket) = t.begin_load_older_ticket().unwrap();
        let mut edited = msg("m2", "r", 2000, "u");
        edited.msg = "edited".into();
        edited.updated_at = Some(ts(9000));
        assert!(t.upsert(edited));
        assert!(t.remove("m3"));
        assert!(t.upsert(msg("m5", "r", 5000, "u")));
        assert!(t.has_seeded(), "one change does not make the rest trusted");
        assert!(answer(&mut t, ticket, page()));
        assert_eq!(ids(&t), ["m1", "m2", "m4", "m5"]);
        assert_eq!(t.get("m2").unwrap().message.msg, "edited");
    }

    /// A request notes only its own time: a row edited while a page was out
    /// that failed, and deleted unheard since, goes with the next page.
    #[test]
    fn a_change_during_a_failed_page_does_not_outlive_it() {
        let mut t = Timeline::new_room("r");
        let (_, ticket) = t.begin_load_older_ticket().unwrap();
        assert!(answer(&mut t, ticket, page()));
        t.reset();
        let (c, ticket) = t.begin_load_older_ticket().unwrap();
        let mut edited = msg("m2", "r", 2000, "u");
        edited.msg = "edited".into();
        edited.updated_at = Some(ts(9000));
        assert!(t.upsert(edited));
        assert!(t.finish_load_older_ticket(ticket, c, Err("offline".into())));
        let (_, ticket) = t.begin_load_older_ticket().unwrap();
        let mut now = page();
        now.remove(1);
        assert!(answer(&mut t, ticket, now));
        assert_eq!(ids(&t), ["m1", "m3", "m4"]);
    }

    /// Only a first page that failed over rows not trusted is to be asked
    /// again, once per failure, and each failure in a row is counted.
    #[test]
    fn a_failed_first_page_over_kept_rows_is_due_again() {
        let fail = |t: &mut Timeline| {
            let (c, ticket) = t.begin_load_older_ticket().unwrap();
            assert_eq!(t.failed_first_page(), None, "being asked");
            assert!(t.finish_load_older_ticket(ticket, c, Err("busy".into())));
            t.failed_first_page()
        };
        let mut t = Timeline::new_room("r");
        assert_eq!(fail(&mut t), None, "no rows");
        let (_, ticket) = t.begin_load_older_ticket().unwrap();
        assert!(answer(&mut t, ticket, page()));
        t.pagination.has_more_before = true;
        assert_eq!(fail(&mut t), None, "an older page");
        t.reset();
        assert_eq!(t.failed_first_page(), None, "not asked yet");
        let first = fail(&mut t).unwrap();
        let second = fail(&mut t).unwrap();
        assert_eq!((first.times, second.times), (1, 2));
        t.reset();
        assert_ne!(fail(&mut t), Some(first), "another reload");
        let (_, ticket) = t.begin_load_older_ticket().unwrap();
        assert!(answer(&mut t, ticket, page()));
        assert_eq!(t.failed_first_page(), None);
    }

    /// Rows of the offline cache stay such over a reload; the page ends it.
    #[test]
    fn cached_rows_are_told_from_kept_ones() {
        let mut t = Timeline::new_room("r");
        assert!(t.seed_cached(None, page()));
        assert!(t.shows_cached());
        t.reset();
        assert!(t.shows_cached());
        let (_, ticket) = t.begin_load_older_ticket().unwrap();
        assert!(answer(&mut t, ticket, page()));
        assert!(!t.shows_cached());
        t.reset();
        assert!(t.has_seeded() && !t.shows_cached());
    }

    #[test]
    fn floor_survives_reset() {
        let mut t = Timeline::new_room("r");
        t.mark_read_before(2000);
        t.reset();
        t.extend([unread("a", "r", 1000)]);
        assert!(!is_unread(&t, "a"));
    }

    #[test]
    fn parent_gets_no_floor() {
        let mut t = Timeline::new_thread("r", "p");
        let mut reply = unread("a", "r", 1000);
        reply.tmid = Some("p".into());
        t.extend([reply.clone()]);
        assert_eq!(t.mark_read_before(2000), 1);
        t.upsert(unread("p", "r", 500));
        assert_eq!(t.parent().unwrap().unread, Some(true));
        // A newer, still unread copy of the reply stays read.
        reply.updated_at = Some(ts(3000));
        t.upsert(reply);
        assert!(!is_unread(&t, "a"));
    }

    #[test]
    fn mark_read_where_reads_parent_and_matches_only() {
        let mut t = Timeline::new_thread("r", "p");
        t.upsert(unread("p", "r", 500));
        let mut a = unread("a", "r", 1000);
        a.tmid = Some("p".into());
        let mut b = a.clone();
        b.id = "b".into();
        b.tshow = Some(true);
        b.ts = Some(ts(1100));
        b.updated_at = b.ts;
        t.extend([a, b]);
        assert_eq!(
            t.mark_read_where(500, |m| m.tmid.is_none()),
            0,
            "ts == until stays"
        );
        assert_eq!(t.parent().unwrap().unread, Some(true));
        let n = t.mark_read_where(2000, |m| m.tmid.is_none() || m.tshow == Some(true));
        assert_eq!(n, 2);
        assert_eq!(t.parent().unwrap().unread, None);
        assert!(is_unread(&t, "a"));
        assert!(!is_unread(&t, "b"));
        // No floor: a later copy of `a` keeps its flag.
        assert_eq!(t.read_until, None);
    }

    #[test]
    fn last_reactable_skips_pending_system_and_replies() {
        let mut t = Timeline::new_room("r");
        assert!(t.last_reactable(false).is_none());
        t.upsert(msg("a", "r", 1000, "u"));
        let mut reply = msg("b", "r", 2000, "u");
        reply.tmid = Some("a".into());
        reply.tshow = Some(true);
        assert!(t.upsert(reply));
        let mut joined = msg("c", "r", 3000, "u");
        joined.t = Some("uj".into());
        t.upsert(joined);
        let mut removed = msg("d", "r", 4000, "u");
        removed.t = Some("rm".into());
        t.upsert(removed);
        let mut encrypted = msg("e", "r", 5000, "u");
        encrypted.t = Some("e2e".into());
        t.upsert(encrypted);
        t.insert_pending(msg("f", "r", 6000, "me"));
        t.insert_pending(msg("g", "r", 7000, "me"));
        t.mark_failed("g", "boom");
        assert_eq!(t.last_reactable(false).map(|m| m.id.as_str()), Some("e"));
        t.remove("e");
        assert_eq!(t.last_reactable(false).map(|m| m.id.as_str()), Some("a"));
        // In a thread every reply counts.
        assert_eq!(t.last_reactable(true).map(|m| m.id.as_str()), Some("b"));
    }

    #[test]
    fn epoch_changes_on_reset_and_per_timeline() {
        let mut t = Timeline::new_room("r");
        let e = t.epoch();
        t.upsert(msg("a", "r", 1000, "u"));
        assert_eq!(t.epoch(), e);
        t.reset();
        assert_ne!(t.epoch(), e);
        assert_ne!(Timeline::new_room("r").epoch(), t.epoch());
    }

    #[test]
    fn ordering_and_dedup() {
        let mut t = Timeline::new_room("r");
        assert!(t.upsert(msg("b", "r", 2000, "u")));
        assert!(t.upsert(msg("a", "r", 1000, "u")));
        assert!(t.upsert(msg("c", "r", 2000, "u")));
        assert!(!t.upsert(msg("a", "r", 1000, "u")));
        let ids: Vec<_> = t.messages().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "c"]);
        // Edit replaces in place.
        let mut e = msg("b", "r", 2000, "u");
        e.msg = "edited".into();
        e.updated_at = Some(ts(5000));
        assert!(t.upsert(e));
        assert_eq!(t.len(), 3);
        assert_eq!(t.get("b").unwrap().message.msg, "edited");
        assert_eq!(t.last_updated_at(), Some(ts(5000)));
        assert!(t.remove("a"));
        assert!(!t.remove("a"));
        assert_eq!(t.oldest().unwrap().id, "b");
        assert_eq!(t.newest().unwrap().id, "c");
        // Other room ignored, hidden ignored.
        assert!(!t.upsert(msg("x", "other", 1, "u")));
        let mut h = msg("h", "r", 10, "u");
        h.hidden = Some(true);
        assert!(!t.upsert(h));
    }

    #[test]
    fn thread_replies() {
        let mut room = Timeline::new_room("r");
        let mut th = Timeline::new_thread("r", "p");
        let parent = msg("p", "r", 1000, "u");
        let mut reply = msg("r1", "r", 2000, "u");
        reply.tmid = Some("p".into());
        let mut shown = msg("r2", "r", 3000, "u");
        shown.tmid = Some("p".into());
        shown.tshow = Some(true);
        for m in [parent.clone(), reply.clone(), shown.clone()] {
            room.upsert(m.clone());
            th.upsert(m);
        }
        let ids: Vec<_> = room.messages().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["p", "r2"]);
        let ids: Vec<_> = th.messages().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["r1", "r2"]);
        assert_eq!(th.parent().unwrap().id, "p");
        // Parent update (tcount) applies to both.
        let mut p2 = parent;
        p2.tcount = Some(2);
        assert!(room.upsert(p2.clone()));
        assert!(th.upsert(p2));
        assert_eq!(th.parent().unwrap().tcount, Some(2));
        assert_eq!(room.get("p").unwrap().message.tcount, Some(2));
    }

    #[test]
    fn thread_takes_its_parent_only_from_its_room() {
        let mut th = Timeline::new_thread("r", "p");
        let (epoch, version) = (th.epoch(), th.version());
        for live in [true, false] {
            assert!(!th.upsert_from(msg("p", "other", 1000, "u"), live));
        }
        assert!(th.parent().is_none());
        assert_eq!((th.epoch(), th.version()), (epoch, version));
        assert!(th.upsert(msg("p", "r", 1000, "u")));
        let mut foreign = msg("p", "other", 1000, "u");
        foreign.msg = "not the parent".into();
        foreign.updated_at = Some(ts(5000));
        assert!(!th.upsert(foreign));
        assert_eq!(th.parent().unwrap().rid, "r");
    }

    #[test]
    fn pending_reconciliation() {
        let mut t = Timeline::new_room("r");
        t.upsert(msg("a", "r", 1000, "u"));
        let id = rocketchat::ids::random_id();
        let local = msg(&id, "r", 9000, "me");
        assert!(t.insert_pending(local));
        assert_eq!(t.get(&id).unwrap().state, DeliveryState::Sending);
        assert!(t.mark_failed(&id, "network"));
        assert_eq!(
            t.get(&id).unwrap().state,
            DeliveryState::Failed {
                error: "network".into(),
                waiting: None,
            }
        );
        assert!(t.mark_sending(&id));
        // Server echo with the same id and the server's ts.
        let echo = msg(&id, "r", 8000, "me");
        assert!(t.upsert(echo));
        assert_eq!(t.len(), 2);
        let item = t.get(&id).unwrap();
        assert_eq!(item.state, DeliveryState::Sent);
        assert_eq!(item.message.ts, Some(ts(8000)));
        assert!(!t.mark_failed(&id, "x"));
        assert!(!t.discard_pending(&id));
        assert_eq!(t.pending().count(), 0);
    }

    #[test]
    fn unread_divider() {
        let mut t = Timeline::new_room("r");
        t.upsert(msg("a", "r", 1000, "u"));
        t.upsert(msg("b", "r", 2000, "me"));
        t.upsert(msg("c", "r", 3000, "u"));
        assert_eq!(t.unread_divider("me"), None);
        t.set_unread_since(Some(ts(1000)));
        assert_eq!(t.unread_divider("me"), Some("c"));
        t.set_unread_since(Some(ts(500)));
        assert_eq!(t.unread_divider("me"), Some("a"));
        t.set_unread_since(Some(ts(3000)));
        assert_eq!(t.unread_divider("me"), None);
    }

    #[test]
    fn first_unread_and_unloaded_history() {
        let mut t = Timeline::new_room("r");
        assert!(t.unloaded_after(0), "nothing loaded yet");
        let c = t.begin_load_older().unwrap();
        t.finish_load_older(
            c,
            Ok(vec![
                msg("a", "r", 1000, "u"),
                msg("b", "r", 2000, "me"),
                msg("c", "r", 3000, "u"),
                msg("d", "r", 4000, "u"),
            ]),
        );
        assert!(t.pagination.has_more_before);
        let first = |t: &Timeline, since, skip: &str| {
            t.first_unread_after(since, "me", |m| m.id != skip)
                .map(|i| i.message.id.clone())
        };
        assert_eq!(first(&t, 1000, "").as_deref(), Some("c"));
        assert_eq!(first(&t, 1000, "c").as_deref(), Some("d"), "hidden skipped");
        assert_eq!(first(&t, 4000, ""), None);
        assert_eq!(t.unread_after(1000, "me", |_| true).count(), 2);
        // Older than the loaded page: maybe more unread before it.
        assert!(t.unloaded_after(500));
        assert!(!t.unloaded_after(1000));
        assert!(!t.unloaded_after(3500));
        // The start of the room is loaded: nothing more.
        t.pagination.has_more_before = false;
        assert!(!t.unloaded_after(0));
    }

    /// The time follows the pages, one of hidden replies too, and no row
    /// that came another way. Seen red with the oldest row's time.
    #[test]
    fn loaded_from_follows_the_pages() {
        let mut t = Timeline::new_room("r");
        t.insert_pending(msg("own", "r", 100, "me"));
        t.upsert(msg("live", "r", 5000, "u"));
        assert_eq!(t.loaded_from(), None, "no page yet");
        let c = t.begin_load_older().unwrap();
        assert_eq!(t.loaded_from(), None);
        t.finish_load_older(c, Ok(vec![msg("a", "r", 4000, "u")]));
        assert_eq!(t.loaded_from(), Some(4000));
        // The server's copy of an own message above the pages.
        assert!(t.upsert_from(msg("own", "r", 100, "me"), false));
        assert_eq!(t.get("own").unwrap().state, DeliveryState::Sent);
        assert_eq!(t.loaded_from(), Some(4000));
        let mut hidden = msg("reply", "r", 3000, "u");
        hidden.tmid = Some("p".into());
        let c = t.begin_load_older().unwrap();
        t.finish_load_older(c, Ok(vec![hidden]));
        assert_eq!(t.pagination.last_page_added, 0);
        assert_eq!(t.loaded_from(), Some(3000));
        // A failed page moves nothing.
        let c = t.begin_load_older().unwrap();
        t.finish_load_older(c, Err("offline".into()));
        assert_eq!(t.loaded_from(), Some(3000));
        t.reset();
        assert_eq!(t.loaded_from(), None, "loaded again");
    }

    /// Neither the start of the room nor a first page without a message that
    /// has a time gives one out. Seen red without the filter.
    #[test]
    fn loaded_from_is_never_a_made_up_time() {
        let mut t = Timeline::new_room("r");
        let c = t.begin_load_older().unwrap();
        t.finish_load_older(c, Ok(vec![]));
        assert!(t.pagination.loaded && t.pagination.has_more_before);
        assert_eq!(t.loaded_from(), None);
        let mut t = Timeline::new_room("r");
        let c = t.begin_load_older().unwrap();
        t.finish_load_older(c, Ok(vec![msg("a", "r", 4000, "u")]));
        t.pagination.has_more_before = false;
        assert_eq!(t.loaded_from(), None, "the start of the room");
    }

    #[test]
    fn history_fixture_and_pagination() {
        let v = fixture("load_history.json");
        let h: History = serde_json::from_value(v["result"].clone())
            .or_else(|_| serde_json::from_value(v.clone()))
            .unwrap();
        assert!(!h.messages.is_empty());
        let rid = h.messages[0].rid.clone();
        let mut t = Timeline::new_room(rid.clone());
        let cursor = t.begin_load_older().unwrap();
        assert!(t.begin_load_older().is_none(), "already loading");
        t.finish_load_older(cursor, Ok(h.messages.clone()));
        assert!(t.pagination.loaded);
        assert!(!t.pagination.loading_before);
        // Sorted ascending.
        let tss: Vec<i64> = t.messages().map(ts_ms).collect();
        let mut sorted = tss.clone();
        sorted.sort();
        assert_eq!(tss, sorted);
        // Error path keeps state.
        let c = t.begin_load_older().unwrap();
        t.finish_load_older(c, Err("boom".into()));
        assert_eq!(t.pagination.error.as_deref(), Some("boom"));
    }

    #[test]
    fn stale_copies_are_ignored() {
        let mut t = Timeline::new_room("r");
        let mut v2 = msg("x", "r", 1000, "u");
        v2.msg = "v2".into();
        v2.updated_at = Some(ts(5000));
        assert!(t.upsert(v2));
        let mut v1 = msg("x", "r", 1000, "u");
        v1.msg = "v1".into();
        v1.updated_at = Some(ts(4000));
        assert!(!t.upsert(v1));
        assert_eq!(t.get("x").unwrap().message.msg, "v2");
        // Same for a thread parent.
        let mut th = Timeline::new_thread("r", "p");
        let mut p = msg("p", "r", 1000, "u");
        p.tcount = Some(2);
        p.updated_at = Some(ts(3000));
        assert!(th.upsert(p));
        let mut old = msg("p", "r", 1000, "u");
        old.tcount = Some(1);
        old.updated_at = Some(ts(2000));
        assert!(!th.upsert(old));
        assert_eq!(th.parent().unwrap().tcount, Some(2));
    }

    #[test]
    fn pending_message_does_not_anchor_history_cursor() {
        let mut t = Timeline::new_room("r");
        t.insert_pending(msg("local", "r", 1000, "me"));
        let c = t.begin_load_older().unwrap();
        let dbg = format!("{c:?}");
        assert!(dbg.contains("before: None"), "{dbg}");
        // A failed first page does not anchor it either.
        t.finish_load_older(c, Err("offline".into()));
        t.upsert(msg("old", "r", 500, "u"));
        let c = t.begin_load_older().unwrap();
        assert!(format!("{c:?}").contains("before: None"));
    }

    #[test]
    fn window_and_last_page_added() {
        let mut t = Timeline::new_room("r");
        t.insert_pending(msg("local", "r", 100, "me"));
        let c = t.begin_load_older().unwrap();
        let mut reply = msg("reply", "r", 9000, "u");
        reply.tmid = Some("p".into());
        t.finish_load_older(c.clone(), Ok(vec![reply, msg("a", "r", 8000, "u")]));
        assert_eq!(
            t.pagination.last_page_added, 1,
            "the thread reply is hidden"
        );
        assert!(t.contains("local"), "pending items are never pruned");
        // Below the window: ignored; inside: inserted.
        assert!(!t.upsert(msg("old", "r", 7000, "u")));
        assert!(t.upsert(msg("new", "r", 9500, "u")));
    }

    #[test]
    fn thread_offset_follows_deleted_replies() {
        let reply = |id: &str, ms: i64| {
            let mut m = msg(id, "r", ms, "u");
            m.tmid = Some("p".into());
            m
        };
        let page = |items: Vec<Message>, offset: u64, total: u64| Paginated {
            raw_len: items.len(),
            count: items.len() as u64,
            items,
            offset,
            total,
            refused: 0,
            dropped: 0,
        };
        let mut t = Timeline::new_thread("r", "p");
        assert_eq!(t.begin_load_thread(), Some(0));
        // Newest first: r5, r4, r3 of six replies.
        t.finish_load_thread(Ok(page(
            vec![reply("r5", 6), reply("r4", 5), reply("r3", 4)],
            0,
            6,
        )));
        assert!(t.pagination.has_more_before);
        // Below the loaded window: an edit of an unloaded reply is ignored.
        assert!(!t.upsert(reply("r1", 2)));
        // A realtime reply and a deleted one keep the offset in step; a page
        // repeats one loaded reply (r3).
        assert!(t.upsert(reply("r9", 100)));
        assert!(t.remove("r4"));
        assert_eq!(t.begin_load_thread(), Some(2));
        // That reply is deleted while the page is outstanding: the page is
        // dropped and asked again.
        assert!(t.remove("r3"));
        assert!(t.finish_load_thread(Ok(page(vec![reply("r1", 2)], 2, 5))));
        assert!(!t.contains("r1"));
        assert!(t.pagination.has_more_before && t.pagination.last_page_dropped);
        assert_eq!(t.begin_load_thread(), Some(0));
        t.finish_load_thread(Ok(page(
            vec![
                reply("r9", 100),
                reply("r5", 6),
                reply("r2", 3),
                reply("r1", 2),
                reply("r0", 1),
            ],
            0,
            5,
        )));
        assert!(!t.pagination.has_more_before);
        let ids: Vec<&str> = t.messages().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["r0", "r1", "r2", "r5", "r9"]);
        // Everything is loaded: any old reply is inside the window again.
        assert!(t.upsert(reply("late-edit", 0)));
        assert_eq!(t.begin_load_thread(), None);
    }

    /// Refused replies (too large to load) hold server positions like
    /// unparsable ones: the next offset passes them.
    #[test]
    fn thread_offset_passes_refused_replies() {
        let reply = |id: &str, ms: i64| {
            let mut m = msg(id, "r", ms, "u");
            m.tmid = Some("p".into());
            m
        };
        let mut t = Timeline::new_thread("r", "p");
        assert_eq!(t.begin_load_thread(), Some(0));
        t.finish_load_thread(Ok(Paginated {
            items: vec![reply("r5", 6), reply("r3", 4)],
            count: 3,
            offset: 0,
            total: 6,
            raw_len: 3,
            refused: 1,
            dropped: 0,
        }));
        assert!(t.pagination.has_more_before);
        // Three positions, less the one repeated.
        assert_eq!(t.begin_load_thread(), Some(2));
    }

    #[test]
    fn thread_pagination() {
        let mut t = Timeline::new_thread("r", "p");
        // A reply that arrived before the first page: the page starts at 0.
        let mut early = msg("r3", "r", 3, "u");
        early.tmid = Some("p".into());
        t.upsert(early.clone());
        assert_eq!(t.begin_load_thread(), Some(0));
        let mut m = msg("r2", "r", 2, "u");
        m.tmid = Some("p".into());
        t.finish_load_thread(Ok(Paginated {
            items: vec![early, m.clone()],
            count: 2,
            offset: 0,
            total: 3,
            raw_len: 2,
            refused: 0,
            dropped: 0,
        }));
        assert!(t.pagination.has_more_before);
        assert_eq!(t.begin_load_thread(), Some(1));
        t.finish_load_thread(Ok(Paginated {
            items: vec![m],
            count: 1,
            offset: 1,
            total: 2,
            raw_len: 1,
            refused: 0,
            dropped: 0,
        }));
        assert!(!t.pagination.has_more_before);
        assert_eq!(t.begin_load_thread(), None);
    }

    #[test]
    fn sequential_rules() {
        let utc = Utc;
        let a = msg("a", "r", 1_000_000, "u");
        let b = msg("b", "r", 1_060_000, "u");
        assert!(is_sequential(&a, &b, 300, &utc, None));
        assert!(!is_sequential(&a, &b, 30, &utc, None), "outside period");
        assert!(
            !is_sequential(&a, &b, 300, &utc, Some("b")),
            "unread divider"
        );
        let other = msg("b", "r", 1_060_000, "v");
        assert!(!is_sequential(&a, &other, 300, &utc, None));
        let mut sys = b.clone();
        sys.t = Some("uj".into());
        assert!(!is_sequential(&a, &sys, 300, &utc, None));
        let mut alias = b.clone();
        alias.alias = Some("bot".into());
        assert!(!is_sequential(&a, &alias, 300, &utc, None));
        let mut reply = b.clone();
        reply.tmid = Some("x".into());
        assert!(!is_sequential(&a, &reply, 300, &utc, None));
        let mut ungroup = b.clone();
        ungroup.groupable = Some(false);
        assert!(!is_sequential(&a, &ungroup, 300, &utc, None));
        // Author ids the gate emptied: two authors, never one group.
        let mut first = msg("a", "r", 1_000_000, "");
        first.u.username = Some("x".into());
        let mut second = msg("b", "r", 1_060_000, "");
        second.u.username = Some("y".into());
        assert!(
            !is_sequential(&first, &second, 300, &utc, None),
            "emptied author ids"
        );
        second.u.username = Some("x".into());
        assert!(
            !is_sequential(&first, &second, 300, &utc, None),
            "emptied author ids of one username"
        );
    }

    /// Each field on either side: a difference breaks the group, and where both
    /// messages may carry the value, the same value on both does not.
    #[test]
    fn continues_author_field_by_field() {
        type Set = fn(&mut Message);
        const PERIOD: i64 = 300;
        let a = msg("a", "r", 1_000_000, "u");
        let b = msg("b", "r", 1_060_000, "u");
        assert!(continues_author(&a, &b, PERIOD));

        // (field, change, whether two messages that both carry it continue)
        let fields: [(&str, Set, bool); 10] = [
            ("t", |m| m.t = Some("uj".into()), false),
            ("removed", |m| m.t = Some("rm".into()), false),
            ("groupable", |m| m.groupable = Some(false), false),
            ("author", |m| m.u.id = "v".into(), true),
            ("empty author", |m| m.u.id = String::new(), false),
            ("alias", |m| m.alias = Some("bot".into()), true),
            ("avatar", |m| m.avatar = Some("/a.png".into()), true),
            ("emoji", |m| m.emoji = Some(":x:".into()), true),
            ("tmid", |m| m.tmid = Some("p".into()), true),
            ("no time", |m| m.ts = None, false),
        ];
        for (name, set, both) in fields {
            let (mut a2, mut b2) = (a.clone(), b.clone());
            set(&mut a2);
            assert!(!continues_author(&a2, &b, PERIOD), "{name} on the first");
            set(&mut b2);
            assert!(!continues_author(&a, &b2, PERIOD), "{name} on the second");
            assert_eq!(continues_author(&a2, &b2, PERIOD), both, "{name} on both");
        }

        // What takes no part: the name, an encrypted type, `groupable` true.
        let mut c = b.clone();
        c.u.username = Some("renamed".into());
        c.u.name = Some("Renamed".into());
        c.t = Some("e2e".into());
        c.groupable = Some(true);
        assert!(continues_author(&a, &c, PERIOD));
        assert!(continues_author(&c, &c, PERIOD));

        // The time: from the same moment to just under the period, never back.
        let at = |ms| msg("b", "r", ms, "u");
        assert!(continues_author(&a, &at(1_000_000), PERIOD));
        assert!(continues_author(&a, &at(1_299_999), PERIOD));
        assert!(!continues_author(&a, &at(1_300_000), PERIOD));
        assert!(!continues_author(&a, &at(999_999), PERIOD));
        assert!(!continues_author(&a, &at(1_000_000), 0));
        assert!(!continues_author(&a, &b, -1));
        assert!(continues_author(&a, &b, i64::MAX));
    }

    /// The day and the divider are `is_sequential`'s own.
    #[test]
    fn continues_author_knows_no_day_and_no_divider() {
        // 2026-01-01 23:59:30 and 2026-01-02 00:00:30 UTC.
        let a = msg("a", "r", 1_767_311_970_000, "u");
        let b = msg("b", "r", 1_767_312_030_000, "u");
        assert!(continues_author(&a, &b, 300));
        assert!(!is_sequential(&a, &b, 300, &Utc, None));
        let moscow = FixedOffset::east_opt(3 * 3600).unwrap();
        assert!(is_sequential(&a, &b, 300, &moscow, None));
        assert!(!is_sequential(&a, &b, 300, &moscow, Some("b")));
        assert!(is_sequential(&a, &b, 300, &moscow, Some("a")));
    }

    #[test]
    fn day_boundaries_in_local_time() {
        // 2026-01-01 23:30 UTC and 2026-01-02 00:10 UTC.
        let base = chrono::NaiveDate::from_ymd_opt(2026, 1, 1)
            .unwrap()
            .and_hms_opt(23, 30, 0)
            .unwrap()
            .and_utc()
            .timestamp_millis();
        let a = msg("a", "r", base, "u");
        let b = msg("b", "r", base + 40 * 60 * 1000, "u");
        let utc = Utc;
        let moscow = FixedOffset::east_opt(3 * 3600).unwrap();
        assert!(is_new_day(Some(&a), &b, &utc));
        assert!(!is_new_day(Some(&a), &b, &moscow));
        assert!(is_new_day(None, &a, &utc));
        assert!(!is_sequential(&a, &b, 3600, &utc, None));
        assert!(is_sequential(&a, &b, 3600, &moscow, None));
    }

    /// Dates the parser now rejects, built directly: the local date is out
    /// of chrono's range and `date_naive()` would panic.
    #[test]
    fn day_grouping_survives_dates_at_chrono_limits() {
        let east = FixedOffset::east_opt(3 * 3600).unwrap();
        let west = FixedOffset::west_opt(5 * 3600).unwrap();
        let normal = msg("n", "r", 1_794_067_677_488, "u");
        for (ms, tz) in [
            (8_210_266_876_799_000_i64, east),
            (-8_334_601_228_800_000, west),
        ] {
            let at = RcDate(DateTime::from_timestamp_millis(ms).unwrap());
            assert_eq!(local_day(at.0, &tz), None);
            let mut a = msg("a", "r", 0, "u");
            a.ts = Some(at);
            let mut b = a.clone();
            b.id = "b".into();
            assert!(is_new_day(Some(&normal), &a, &tz));
            assert!(is_new_day(Some(&a), &normal, &tz));
            assert!(!is_new_day(Some(&a), &b, &tz));
            assert!(is_new_day(None, &a, &tz));
            assert!(is_sequential(&a, &b, 300, &tz, None));
            assert!(!is_sequential(&normal, &a, 300, &tz, None));
            assert!(!is_sequential(&a, &normal, 300, &tz, None));
        }
    }

    /// A message deleted before the saved rows came, whether the page was
    /// asked by then or not, is not among them, nor in the page.
    #[test]
    fn a_deleted_message_is_not_seeded() {
        for asked_before in [true, false] {
            let mut t = Timeline::new_room("r");
            let early = asked_before.then(|| t.begin_load_older_ticket().unwrap());
            t.remove("a");
            let (c, ticket) = early.unwrap_or_else(|| t.begin_load_older_ticket().unwrap());
            assert!(t.is_outstanding(ticket));
            let rows = || vec![msg("a", "r", 1000, "u"), msg("b", "r", 2000, "u")];
            assert!(t.seed_cached(None, rows()));
            assert!(!t.contains("a") && t.contains("b"));
            assert!(t.cached_awaits_page());
            assert_eq!(t.oldest_seeded(), Some(2000));
            assert!(t.finish_load_older_ticket(ticket, c, Ok(rows())));
            assert!(!t.contains("a") && t.contains("b") && !t.is_outstanding(ticket));
            assert!(!t.cached_awaits_page() && t.oldest_seeded().is_none());
        }
    }

    fn newest(ms: i64, last: Option<(&str, i64)>) -> Newest {
        Newest {
            at: Some(ts(ms)),
            last: last.map(|(id, at)| (id.to_owned(), Some(ts(at)))),
        }
    }

    /// Whether saved rows lack messages is decided from them alone; what comes
    /// by the stream afterwards does not fill the gap. As new as the room, they
    /// lack nothing when a message comes, whether the room says so before or
    /// after, unless another one that made the room newer did not come.
    #[test]
    fn saved_rows_behind_their_room() {
        let seeded = |known: Newest| {
            let mut t = Timeline::new_room("r");
            t.seed_cached(None, vec![msg("a", "r", 1000, "u")]);
            t.note_seeded(true, known);
            t
        };
        for (known, behind) in [
            (newest(1000, None), false),
            (newest(1000, Some(("a", 1000))), false),
            (newest(1000, Some(("a", 2000))), true),
            (newest(3000, None), true),
            (Newest::default(), true),
        ] {
            assert_eq!(
                seeded(known.clone()).saved_rows_behind(),
                behind,
                "{known:?}"
            );
        }

        let mut t = seeded(newest(3000, Some(("c", 3000))));
        t.upsert(msg("d", "r", 4000, "u"));
        t.note_newer(newest(4000, Some(("d", 4000))));
        assert!(t.saved_rows_behind(), "a stream message over a gap");

        for last in [true, false] {
            let known = |id, ms| newest(ms, last.then_some((id, ms)));
            for room_first in [true, false] {
                let mut t = seeded(known("a", 1000));
                if room_first {
                    t.note_newer(known("b", 2000));
                    assert!(t.saved_rows_behind());
                }
                t.upsert(msg("b", "r", 2000, "u"));
                t.note_newer(known("b", 2000));
                // A thread names no message: which one it lacked is not known.
                let unsure = room_first && !last;
                assert_eq!(t.saved_rows_behind(), unsure, "{last} {room_first}");
            }
            let mut t = seeded(known("a", 1000));
            t.note_newer(known("b", 2000));
            t.upsert(msg("c", "r", 3000, "u"));
            t.note_newer(known("c", 3000));
            assert!(t.saved_rows_behind(), "b never came");
            t.note_newer(known("d", 4000));
            t.upsert(msg("d", "r", 4000, "u"));
            t.note_newer(known("d", 4000));
            assert!(t.saved_rows_behind(), "b still did not");
        }

        // Missed without a connection, then changed: what was missed before it
        // is not here.
        let mut t = seeded(newest(1000, Some(("a", 1000))));
        t.note_newer(newest(4000, Some(("d", 4000))));
        let mut reacted = msg("d", "r", 4000, "u");
        reacted.updated_at = RcDate::from_millis(9000);
        t.upsert(reacted);
        t.note_newer(newest(4000, Some(("d", 4000))));
        assert!(t.saved_rows_behind(), "a changed copy over a gap");
        t.note_newer(newest(4000, Some(("d", 9000))));
        assert!(t.saved_rows_behind(), "the room says so too");

        let (c, ticket) = t.begin_load_older_ticket().unwrap();
        t.finish_load_older_ticket(ticket, c, Ok(vec![msg("a", "r", 1000, "u")]));
        assert!(!t.saved_rows_behind() && !t.has_saved());
    }

    /// The person's own discard says nothing of the server: a message that had
    /// arrived is in the page.
    #[test]
    fn a_discarded_message_that_had_arrived_is_in_the_page() {
        for on_its_way in [false, true] {
            let mut t = Timeline::new_room("r");
            t.insert_pending(msg("own", "r", 5000, "me"));
            let early = on_its_way.then(|| t.begin_load_older_ticket().unwrap());
            assert!(t.discard_pending("own"));
            let (c, ticket) = early.unwrap_or_else(|| t.begin_load_older_ticket().unwrap());
            let page = vec![msg("own", "r", 5000, "me"), msg("a", "r", 1000, "u")];
            assert!(t.finish_load_older_ticket(ticket, c, Ok(page)));
            assert_eq!(ids(&t), ["a", "own"]);
        }
    }

    /// The kinds of [`page_refused`].
    #[test]
    fn refusals_of_a_first_page() {
        use rocketchat::Error;
        let api = |status, code: Option<&str>| Error::Api {
            status,
            error: code.map(str::to_owned),
            error_type: code.filter(|c| c.starts_with("error-")).map(str::to_owned),
            message: None,
            details: None,
        };
        let status = |status| Error::Status {
            status,
            body: String::new(),
        };
        for (e, refused) in [
            (api(403, Some("unauthorized")), true),
            (api(404, Some("Resource not found")), true),
            (api(403, None), false),
            (api(404, None), false),
            (api(400, Some("error-not-allowed")), true),
            (api(200, Some("error-not-allowed")), true),
            (api(400, Some("error-invalid-message")), true),
            (api(400, Some("error-invalid-room")), true),
            (api(400, Some("error-room-not-found")), true),
            (api(400, Some("error-invalid-params")), false),
            (api(400, None), false),
            (api(408, None), false),
            (api(500, Some("error-not-allowed")), false),
            (api(503, None), false),
            (status(403), false),
            (status(404), false),
            (status(408), false),
            (status(502), false),
            (
                Error::Unauthorized {
                    message: None,
                    code: None,
                },
                false,
            ),
            (
                Error::RateLimited {
                    retry_after: None,
                    message: None,
                },
                false,
            ),
            (Error::Timeout("history"), false),
            (Error::Io(std::io::Error::other("gone")), false),
            (Error::Refused, false),
            (Error::BodyTooLarge, false),
        ] {
            assert_eq!(page_refused(&e), refused, "{e:?}");
        }
    }

    /// A refused page takes the saved rows with it, those the stream changed
    /// too; none are seeded until it is asked again.
    #[test]
    fn a_refused_page_drops_saved_rows() {
        let rows = || vec![msg("a", "r", 1000, "u"), msg("b", "r", 2000, "u")];
        let mut t = Timeline::new_room("r");
        t.seed_cached(None, rows());
        t.insert_pending(msg("own", "r", 5000, "me"));
        let (c, ticket) = t.begin_load_older_ticket().unwrap();
        let mut edited = msg("b", "r", 2000, "u");
        edited.updated_at = Some(ts(3000));
        t.upsert(edited);
        t.finish_load_older_ticket(ticket, c, Err("no".into()));
        t.refuse(false);
        assert_eq!(ids(&t), ["own"]);
        assert!(!t.seed_cached(None, rows()) && t.failed_first_page().is_none());
        let _ = t.begin_load_older_ticket().unwrap();
        assert!(t.seed_cached(None, rows()));
    }
}
