//! The two rules for marking a room read, chosen by the shared config's
//! `ui.mark_read_on_open` (the desktop's setting of the same name, so both
//! apps and the desktop mean the same by it; the config's default is off):
//!
//! - On (rule A, "when the room is on screen"): a visible room counts as
//!   seen; `rooms.rs` marks it as it always did.
//! - Off (rule B, "when the first unread was seen", the desktop's default
//!   and Rocket.Chat's rule): a visible unread room waits until its first
//!   unread message was on screen, or the view passed over it, while the
//!   room was visible; from then on it is marked as under rule A.
//!   [`awaiting_first_unread`] is that wait; `rooms::readable` asks it, so
//!   no automatic mark (on show, on a new message, after a reconnect or a
//!   resume, after a mark in flight) goes around it. `Room.mark_read`
//!   stays explicit and never waits.
//!
//! Under both rules a room marked unread here (`Room.mark_unread`) is marked
//! by no handle that was open then: `rooms/unread.rs`.
//!
//! The facade has no viewport, only the rows the host reports
//! (`Room.message_shown`, one message at a time, in any order). [`Seen`]
//! keeps the oldest and the newest position ([`Position`]: the time and the
//! id, as the timeline orders its rows) each handle reported during the room's
//! current viewing; the first unread counts as seen when it lies between
//! those of one handle, inclusive (its own row reported, or rows on both
//! sides of it, as a fast scroll reports them). A list that opens at the bottom and reports
//! its newest rows does not reach it. The range starts over whenever it
//! could otherwise bracket a first unread it never showed:
//! - no handle of the room is visible any more: it starts over when one
//!   becomes visible again (`rooms::set_visible`; while none is, reports
//!   are ignored and nothing is marked); a handle shown while another one
//!   shows the room starts its own range over only;
//! - the first unread changed to a message newer than every report of the
//!   range ([`Seen::follow`]): the room was marked read (here or elsewhere)
//!   and something new arrived, the server moved `ls` past the reports, or
//!   every earlier unread message went. Such a message came after the
//!   reports or was never between them;
//! - the first unread changed to a message that took its place among the rows
//!   shown (`rooms::follow_first`): one the server sent late (it holds a
//!   message with a link back until it has the preview), one older than an own
//!   message confirmed before it, or a row unhidden: the reports on both sides
//!   of it were made without it;
//! - a suspension and a reconnect (`rooms::drop_watches`, and
//!   `rooms::on_reconnect` for a new connection, but not for the session a
//!   resume started: the suspension restarted it), and a room opened again
//!   (a new `OpenRoom`);
//! - a sync, the answer to a question of row (e) or a page that filled in a
//!   message, wherever it stands and whatever was reported, or a sync that
//!   replaced the room's timeline (`rooms::sync_filled`,
//!   `rooms::room_filled`): the rows on both sides of it may be reported from
//!   a layout without it, or one before it and one after. A row the timeline
//!   held but did not show and that the sync makes shown counts as filled in
//!   (only when the same sync changes which rows are hidden: an edit cannot
//!   move a row). The end of a sync that brought no row keeps the range, and
//!   so does a page of older rows (one fills in only what shares the
//!   millisecond of the oldest row held);
//! - the first page of history, also in place of saved rows
//!   (`rooms::follow_timeline`);
//! - a last seen time that went back, or changed and stays below what a mark
//!   sent from here covered, a "mark unread" made elsewhere
//!   (`rooms::follow_first`): only what is on screen from then on counts, and
//!   nothing stays counted as seen.
//!
//! A report may arrive late: the host laid its rows out before the restart
//! and hands them in after it, with messages filled in between them by then.
//! So every viewing has a number (`ReadState::viewing`, in the snapshot as
//! `TimelineSnapshot.viewing`), a report names the one its rows were laid out
//! under, and one of another viewing counts nothing (`rooms::message_shown`).
//! The number is new at each of the restarts above, and whenever another
//! message becomes the first unread that the reports do not cover, reported
//! rows or none (`rooms::follow_first`): a layout from before it came may still
//! be reported, and its rows would be the lower end of a range that ends below
//! the message. So every snapshot of the current number shows the first unread,
//! and reports of one number on both sides of it mean that the view passed over
//! it. The change is seen before the snapshot that brings the message is
//! published, so the message's own report has the new number already. Only a
//! first unread that an older page brought keeps the number: every layout
//! without it holds newer rows alone. A new number is published by itself, and
//! the host answers it with the rows on screen: it has no other occasion to
//! report again.
//!
//! Once the range covers the first unread, every unread message the published
//! timeline holds at that moment counts as seen with it ([`Seen::count`],
//! `rooms::count_seen`), as a mark sent at once would cover them, and the
//! first unread is the oldest one that does not. So a mark that has to wait
//! (row (a), an earlier one on its way) or that failed (it is tried again at
//! the next change, the reconnect or the next show, as under rule A) goes out
//! only while nothing came since: a later message, whether live, filled in by a
//! sync or with a time below what was seen, waits for its own report, and the
//! mark then goes out for all. What counts as seen stays across every new
//! viewing, by the messages' ids, until the server's `ls` reaches it
//! ([`Seen::follow_subscription`]) or a "mark unread" made elsewhere ends it
//! ([`Seen::unseen`]). What a mark on its way covers is `ReadState.ls_due`.
//! When the mark's own subscription change comes in one batch with the "mark
//! unread", or is lost (a suspension or a reconnect right after the mark), the
//! new `ls` below what the mark covered shows it
//! (`rooms::ReadState::marked_unread`). Only a "mark unread" with the very `ls`
//! known before such a mark is not seen: the room is then marked with the next
//! message, without that row.
//!
//! The rule, for a visible room whose subscription says unread (`unread`,
//! or `alert` without unread threads), not [`Dismissed`] by an explicit mark
//! asked for since its last seen time (which covers what was there then: a
//! message that came later is waited for from there on, and the mark that
//! failed is not repeated over it) and a last seen time to measure from
//! ([`awaiting_first_unread`], which answers with a [`Wait`]). A room without
//! a last seen time waits only for its first page (on its way, or failed), as
//! row (b): before it nothing of the room was on screen.
//!
//! | Row | The timeline and the session | Rule B |
//! |-----|------------------------------|--------|
//! | (a) | a catch-up that can still bring rows into the timeline is outstanding (`ReadState::catching_up`) | waits ([`Wait::CatchingUp`]) |
//! | (b) | unread messages may be older than the loaded page ([`FirstUnread`]'s `not_loaded`) | waits ([`Wait::NotLoaded`]); the host pages back |
//! | (c) | a message from someone else newer than the read position is loaded and shown: the oldest is the first unread | waits until the range covers it ([`Wait::FirstUnread`]), then for the first one that came since; with none, marks |
//! | (d) | such messages are loaded, none is shown (hidden rows only) | marks, as rule A |
//! | (e) | no loaded row explains the unread state, or all of them count as seen and the subscription counts more unread messages than it did then ([`SeenCount`]) | waits three seconds, then asks the server ([`Wait::Unexplained`], `rooms::ask`) |
//!
//! Row (e): the facade cannot tell whether the message is still on its way
//! (Rocket.Chat sends a message's subscription change before the message)
//! or there is nothing to load (it was deleted, or the alert has another
//! cause, such as the user's own rename). It first waits a grace period of
//! three seconds from when the room first saw this unread state
//! ([`UnreadState`]) unexplained while it could ask (`rooms::Grace`): the
//! message normally arrives meanwhile and (c) or (d) takes over with no
//! question, so a visible room the user reads along costs no request per
//! message. One period per room; a new unread state restarts it; it is
//! dropped when the room is hidden, detached, signed out, at a catch-up
//! after a reconnect or a suspension (row (a)), or when the state is
//! explained. When it ends and the state is still the current one and
//! still unexplained, the room asks the
//! server: its messages since the read position (`chat.syncMessages`, the
//! core's `sync::sync_room`, the room sync of a resync), requested after
//! the state was seen, so the message that caused it is in the answer
//! unless it is gone. `rooms::answered` applies the answer and the table is
//! read again: with the messages loaded, (c) or (d); with nothing that
//! explains the state, the state counts as explained (`answered`) and the
//! room is marked, as the desktop marks it: at once if it can be, otherwise
//! at the next occasion (shown again, the end of a catch-up, its page
//! loaded again, a later change) while the subscription is still in that
//! state (`rooms::wants_auto_read`). A failed question leaves the room
//! waiting; it is asked again, after a new grace period, at the next
//! occasion that is certain to come (a sync applied, a new viewing: the
//! room shown again, a reconnect, a resume), never in a loop. One question
//! at a time per room, none while (a) or (b) holds or a mark sent from here
//! is outstanding (its subscription change explains the state), and a later
//! unread state (the read position, the count or the alert changed) needs
//! its own answer; a subscription change that leaves them as they were (a
//! favourite, notification preferences) is the same state. Every question
//! ends: its answer is taken only by the room that asked (a closed room, a
//! reopened one, another workspace drop it), a hidden room keeps it for
//! when it is shown again.
//!
//! A row that takes its place among the reported ones without becoming the
//! first unread then keeps the range (a late message, an import, rows
//! unhidden): when every unread row before it goes or is read elsewhere, it
//! can be the first unread inside it. So can a row that a list at its end
//! skipped while it followed new ones (`docs/mobile.md`, open items).
//!
//! Any other change of the first unread keeps the range; it covers the new
//! one only if the reports passed over it: the first unread loaded by
//! `load_older` (it is older than every row reported while it was not), a
//! newer one within the range because the first went (deleted, hidden) or
//! `ls` moved forward to it, and the same one measured from another time (the
//! server's `ls` after a mark sent from here).
//!
//! The desktop's rule lives in its room view (`crates/rustket/src/room/mod.rs`,
//! `RoomView::awaiting_first_unread`, and `room/timeline.rs`,
//! `first_unread`, `unread_not_loaded`), which the facade cannot call; it is
//! implemented again here against the workspace and `rustket_core`'s
//! timeline. Where it differs:
//! - After a mark sent from here, the first unread is measured from what
//!   that mark covered until the server's new `ls` reaches it or a "mark
//!   unread" elsewhere ends that (`ReadState.ls_due`), so a message that came
//!   meanwhile still waits for its report (the desktop counts it once its row
//!   is on screen at the bottom); from `ls` alone afterwards, so a "mark unread" elsewhere
//!   waits for the divider's row.
//! - The desktop marks only while its view is at the bottom; the facade has
//!   no viewport and marks once the first unread is covered.
//! - The desktop marks while its E2E cover or an expanded thread panel
//!   hides the room; the facade has neither (as under rule A).

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use rocketchat::models::{Message, Subscription};
use rustket_core::Workspace;
use rustket_core::reads::{SeenCount, newest_from_others};

use crate::dto::timeline::{shown_filter, ts_ms};
use crate::{AppShared, Rustket};

/// A row's place in its timeline, as the core orders rows: its time (ms),
/// then its id.
pub(super) type Position = (i64, String);

/// Where the first unread message of an open room stands, by the timeline
/// alone (whether the room is unread at all is [`awaiting_first_unread`]'s
/// business).
#[derive(Clone, Default, Debug)]
pub(super) struct FirstUnread {
    /// Measured from `ls`, or from what a read mark sent from here covers
    /// while the server's new `ls` is on its way, or from what was there
    /// when `mark_read` was called ([`Dismissed`]); `false` without `ls` or
    /// without a timeline.
    measured: bool,
    /// The position of the oldest loaded shown message from someone else
    /// newer than that time that does not count as seen yet ([`Seen::count`]):
    /// the row after the unread divider when the room was shown (rows the
    /// timeline does not show never count).
    at: Option<Position>,
    /// Unread messages may be older than the loaded history; without `ls`:
    /// the first page is not loaded.
    not_loaded: bool,
    /// The time the first unread is measured from (ms).
    from: i64,
    /// The time (ms) of the newest loaded message from someone else newer
    /// than that time, shown or not (a hidden system message, a `command`):
    /// a loaded row that explains the room's unread state (rows (c), (d)).
    explains: Option<i64>,
    /// A shown message newer than that time counts as seen
    /// ([`Seen::count`]): its mark did not go through yet.
    counted: bool,
}

impl FirstUnread {
    /// The time the first unread is measured from (ms): what row (e)'s
    /// question asks the server about.
    pub(super) fn from(&self) -> i64 {
        self.from
    }

    /// The position of the first unread row, when one is loaded and shown.
    pub(super) fn at(&self) -> Option<&Position> {
        self.at.as_ref()
    }

    /// Unread messages may be older than the loaded history (row (b)).
    pub(super) fn not_loaded(&self) -> bool {
        self.not_loaded
    }
}

/// The place of `m` in its timeline.
pub(super) fn position(m: &Message) -> Position {
    (ts_ms(m), m.id.clone())
}

/// The first unread message of `rid` for its last seen time, `marked`
/// (`ReadState::covered`: what a mark sent from here covers until the
/// server's `ls` reaches it, or what was there when `mark_read` was called)
/// and what counts as `seen`.
pub(super) fn first_unread(
    ws: &Workspace,
    rid: &str,
    marked: Option<i64>,
    seen: &Seen,
) -> FirstUnread {
    let ls = ws
        .subscription(rid)
        .and_then(|s| s.ls)
        .map(|d| d.timestamp_millis());
    let t = ws.timeline(rid);
    let (Some(ls), Some(t)) = (ls, t) else {
        return FirstUnread {
            not_loaded: t.is_none_or(|t| !t.pagination.loaded),
            ..FirstUnread::default()
        };
    };
    let from = marked.map_or(ls, |m| m.max(ls));
    let me = ws.user_id().unwrap_or_default();
    let shown = shown_filter(ws, rid);
    FirstUnread {
        measured: true,
        at: t
            .first_unread_after(from, me, |m| shown(m) && !seen.counts(&m.id))
            .map(|i| position(&i.message)),
        counted: !seen.counted.is_empty()
            && t.first_unread_after(from, me, |m| shown(m) && seen.counts(&m.id))
                .is_some(),
        not_loaded: t.unloaded_after(from),
        from,
        explains: t
            .unread_after(from, me, |_| true)
            .last()
            .map(|i| ts_ms(&i.message)),
    }
}

/// What the visible handles of a room reported during its current viewing:
/// the oldest and the newest position of each, and the first unread position
/// they were last compared with (see the module doc for when it starts over).
#[derive(Clone, Default, Debug)]
pub(super) struct Seen {
    first: Option<Position>,
    /// By handle: two views of the room do not bracket what neither showed.
    ranges: BTreeMap<u64, (Position, Position)>,
    /// The messages that count as seen while their mark waits, is on its way
    /// or failed ([`Seen::count`]), by id, with their time (ms): across new
    /// viewings too, until the server's `ls` reaches them
    /// ([`Seen::follow_subscription`]).
    counted: HashMap<String, i64>,
    /// The subscription's number of unread messages when they were counted.
    number: SeenCount,
}

impl Seen {
    /// A new viewing: the range starts over (what counts as seen stays).
    pub(super) fn restart(&mut self, now: FirstUnread) {
        self.first = now.at;
        self.ranges.clear();
    }

    /// The room was marked unread elsewhere: nothing stays seen.
    pub(super) fn unseen(&mut self) {
        self.counted.clear();
    }

    /// `handle` is shown again, or gone: what it reported counts no more.
    pub(super) fn forget(&mut self, handle: u64) {
        self.ranges.remove(&handle);
    }

    /// The oldest and the newest position a handle reported in this viewing,
    /// for the debug lines.
    pub(super) fn reported(&self) -> Option<&(Position, Position)> {
        self.ranges.values().next()
    }

    /// The first unread was on screen: `rows`, the unread messages the
    /// published timeline held then, count as seen with it, as a read mark
    /// sent at once would have covered them. A message that is not among them
    /// (it came later, wherever it stands) waits for its own row; `number`
    /// tells of one that is only announced.
    pub(super) fn count(&mut self, rows: impl IntoIterator<Item = Position>, number: SeenCount) {
        self.counted
            .extend(rows.into_iter().map(|(ts, id)| (id, ts)));
        self.number = number;
    }

    /// Whether message `id` counts as seen.
    fn counts(&self, id: &str) -> bool {
        self.counted.contains_key(id)
    }

    /// Every unread message that `sub` counts and the timeline holds counts as
    /// seen, by the first unread `now`.
    pub(super) fn all(&self, now: &FirstUnread, sub: &Subscription) -> bool {
        now.at.is_none() && now.counted && !self.number.exceeded(sub)
    }

    /// The time (ms) of the newest message that counts as seen and is older
    /// than the first unread `now`: the unread divider of a room shown again
    /// stands below it, as after the mark.
    pub(super) fn counted_before(&self, now: &FirstUnread) -> Option<i64> {
        let end = now.at.as_ref().map_or(i64::MAX, |at| at.0);
        self.counted.values().copied().filter(|ts| *ts < end).max()
    }

    /// Whether a message newer than `ls` (ms) counts as seen.
    pub(super) fn counts_after(&self, ls: i64) -> bool {
        self.counted.values().any(|ts| *ts > ls)
    }

    /// Follows the subscription: what its last seen time reached is read, and
    /// a later "mark unread" from it waits for its row again.
    pub(super) fn follow_subscription(&mut self, sub: &Subscription) {
        if let Some(ls) = sub.ls.map(|d| d.timestamp_millis()) {
            self.counted.retain(|_, ts| *ts > ls);
        }
        self.number.follow(sub);
    }

    /// A message the timeline did not show before took its place at position
    /// `at`: a range collected without it starts over when `at` is at or
    /// below its newest report.
    pub(super) fn filled(&mut self, at: &Position) {
        self.ranges.retain(|_, (_, hi)| at > hi);
    }

    /// The first unread `now` is not the one it last followed.
    pub(super) fn moved(&self, now: &FirstUnread) -> bool {
        now.at != self.first
    }

    /// Follows the first unread `now`: a range starts over when it moved to
    /// a message newer than every report of it (one that arrived after them).
    pub(super) fn follow(&mut self, now: &FirstUnread) {
        if self.moved(now)
            && let Some(at) = &now.at
        {
            self.ranges.retain(|_, (_, hi)| at <= hi);
        }
        self.first.clone_from(&now.at);
    }

    /// Visible `handle` reported the row at position `at`.
    pub(super) fn report(&mut self, now: &FirstUnread, handle: u64, at: Position) {
        self.follow(now);
        let (lo, hi) = self
            .ranges
            .entry(handle)
            .or_insert_with(|| (at.clone(), at.clone()));
        if at < *lo {
            *lo = at;
        } else if at > *hi {
            *hi = at;
        }
    }

    /// Whether the first unread `now` lies between the oldest and the newest
    /// report of a handle.
    pub(super) fn covers(&self, now: &FirstUnread) -> bool {
        now.at
            .as_ref()
            .is_some_and(|at| self.ranges.values().any(|(lo, hi)| lo <= at && at <= hi))
    }
}

/// The unread state of a subscription, as row (e) asks the server about it
/// (`rooms::ask`): its `ls`, `unread` and `alert`, so an answer for one
/// state never settles a later one. Not its `_updatedAt`: a change that
/// leaves these as they were (a favourite, notification preferences) asks
/// nothing new. Rocket.Chat 8.9 sends no subscription change for a plain
/// message while `alert` is already set (`notifyUsersOnMessage`), and a
/// counted one changes `unread`.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) struct UnreadState {
    ls: Option<i64>,
    unread: u64,
    alert: bool,
}

/// The unread state of `rid`'s subscription, if it has one.
pub(super) fn unread_state(ws: &Workspace, rid: &str) -> Option<UnreadState> {
    ws.subscription(rid).map(|s| UnreadState {
        ls: s.ls.map(|d| d.timestamp_millis()),
        unread: s.unread,
        alert: s.alert,
    })
}

/// What was in a room when the user asked for its mark (`Room.mark_read`):
/// rule B waits for nothing of it any more, whatever became of the mark
/// (as the desktop's `Dismissed`, `room/mod.rs`), until `ls` changes. What came later
/// waits as usual.
#[derive(Clone, Copy, Debug)]
pub(super) struct Dismissed {
    /// The subscription's state then.
    state: UnreadState,
    /// The time (ms) of the newest loaded message from someone else then;
    /// with none loaded, the room's last message.
    upto: Option<i64>,
}

impl Dismissed {
    /// What is in `rid` now; `None` without a subscription.
    pub(super) fn now(ws: &Workspace, rid: &str) -> Option<Self> {
        let state = unread_state(ws, rid)?;
        let last = || {
            let room = ws.room(rid)?.room.as_ref()?;
            room.lm.map(|d| d.timestamp_millis())
        };
        Some(Self {
            state,
            upto: newest_from_others(ws, rid).or_else(last),
        })
    }

    /// Up to where nothing is waited for, while `ls` is the one of then.
    pub(super) fn upto(&self, ls: Option<i64>) -> Option<i64> {
        self.upto.filter(|_| self.state.ls == ls)
    }
}

/// What rule B waits for (the module doc's table).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Wait {
    /// Nothing: an automatic mark may go out (rows (c) once covered, (d),
    /// (e) once the server answered with nothing; or the room is not
    /// unread, was dismissed with `mark_read`, or has no last seen time and
    /// its first page is loaded).
    No,
    /// Row (a): a catch-up is outstanding.
    CatchingUp,
    /// Row (b): unread messages may be older than the loaded page, or the
    /// first page is not loaded.
    NotLoaded,
    /// Row (c): the first unread was not between the reports yet.
    FirstUnread,
    /// Row (e): no loaded row explains the unread state and the server has
    /// not answered for it (the room waits its grace period, then asks).
    Unexplained,
}

/// Which row of the module doc's table (or which condition before it)
/// decides rule B for a room: [`judge`]'s answer, named in the debug line of
/// every automatic mark and behind the timeline's reading state.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Row {
    /// No subscription: a previewed room.
    NoSubscription,
    /// The subscription says read (or unread only by its threads).
    NotUnread,
    /// `mark_read` was asked for at this last seen time and nothing says
    /// that anything came since.
    Dismissed,
    /// The same, but messages that came since may be missing (row (a), or
    /// row (b) with no such row loaded): the automatic retry of the mark
    /// waits, the user is shown no wait.
    DismissedMissing(Wait),
    /// No last seen time, the first page loaded: nothing to wait for.
    Unmeasured,
    /// (a)
    CatchingUp,
    /// (b)
    NotLoaded,
    /// (c), the first unread was seen, and no message came that does not
    /// count as seen with it ([`Seen::count`]).
    Seen,
    /// (c), the first unread was not reported yet.
    FirstUnread,
    /// (d): only rows the timeline does not show explain the state.
    Hidden,
    /// (e), answered by the server with nothing to load.
    Answered,
    /// (e), waiting for its message or the server's answer.
    Unexplained,
}

impl Row {
    /// What rule B waits for at this row.
    pub(super) fn wait(self) -> Wait {
        match self {
            Self::CatchingUp => Wait::CatchingUp,
            Self::NotLoaded => Wait::NotLoaded,
            Self::FirstUnread => Wait::FirstUnread,
            Self::Unexplained => Wait::Unexplained,
            Self::DismissedMissing(wait) => wait,
            Self::NoSubscription
            | Self::NotUnread
            | Self::Dismissed
            | Self::Unmeasured
            | Self::Seen
            | Self::Hidden
            | Self::Answered => Wait::No,
        }
    }

    /// The row's name in the debug lines.
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::NoSubscription => "no subscription",
            Self::NotUnread => "not unread",
            Self::Dismissed => "dismissed by mark_read",
            Self::DismissedMissing(_) => "dismissed by mark_read, messages may be missing",
            Self::Unmeasured => "no last seen time",
            Self::CatchingUp => "(a) catching up",
            Self::NotLoaded => "(b) not loaded",
            Self::Seen => "(c) first unread seen",
            Self::FirstUnread => "(c) first unread not reported",
            Self::Hidden => "(d) only hidden rows",
            Self::Answered => "(e) answered with nothing",
            Self::Unexplained => "(e) unexplained",
        }
    }
}

/// Rule B's row (the desktop's `RoomView::awaiting_first_unread`), read
/// from the module doc's table for room `rid`: unread (`unread`, or only
/// `alert` where the server counts mentions only, without unread threads),
/// a last seen time (without one, a room nobody of this account has read yet,
/// such as a new group, waits for its first page only and is then marked as
/// under rule A, as on the desktop), not `dismissed` by an explicit mark
/// with nothing newer since (`now` is measured from what that mark covered,
/// `ReadState::covered`; an unread state that changed since says that
/// something came, though its message is still on its way). Then, in this
/// order: (a)
/// `catching_up`; (b) unread messages older than the loaded history; (c)
/// the first unread message `now`, until `seen` covers it; (d) only hidden
/// unread rows: no wait; (e) no loaded row explains the state, until
/// `answered` (the state the server answered with nothing to load for) is
/// the subscription's current one.
pub(super) fn judge(
    ws: &Workspace,
    rid: &str,
    now: &FirstUnread,
    seen: &Seen,
    dismissed: Option<&Dismissed>,
    catching_up: bool,
    answered: Option<UnreadState>,
) -> Row {
    let Some(sub) = ws.subscription(rid) else {
        return Row::NoSubscription;
    };
    if sub.unread == 0 && (!sub.alert || sub.has_unread_threads()) {
        return Row::NotUnread;
    }
    if !now.measured && !now.not_loaded {
        return Row::Unmeasured;
    }
    let state = unread_state(ws, rid);
    if now.explains.is_none() && dismissed.is_some_and(|d| state == Some(d.state)) {
        return if catching_up {
            Row::DismissedMissing(Wait::CatchingUp)
        } else if now.not_loaded {
            Row::DismissedMissing(Wait::NotLoaded)
        } else {
            Row::Dismissed
        };
    }
    if catching_up {
        return Row::CatchingUp;
    }
    if now.not_loaded {
        return Row::NotLoaded;
    }
    match &now.at {
        Some(_) if seen.covers(now) => Row::Seen,
        Some(_) => Row::FirstUnread,
        None if seen.all(now, sub) => Row::Seen,
        None if now.explains.is_some() && !now.counted => Row::Hidden,
        None if answered.is_some() && answered == state => Row::Answered,
        None => Row::Unexplained,
    }
}

/// Rule B's wait: [`judge`]'s row, as a [`Wait`].
pub(super) fn awaiting_first_unread(
    ws: &Workspace,
    rid: &str,
    now: &FirstUnread,
    seen: &Seen,
    dismissed: Option<&Dismissed>,
    catching_up: bool,
    answered: Option<UnreadState>,
) -> Wait {
    judge(ws, rid, now, seen, dismissed, catching_up, answered).wait()
}

/// The timeline position of message `id` of `rid` when it is a row the
/// host can show: loaded, shown, not pending (a pending row's time is the
/// device's clock). `None` for anything else, an id no longer in the
/// timeline included.
pub(super) fn shown_position(ws: &Workspace, rid: &str, id: &str) -> Option<Position> {
    let item = ws.timeline(rid)?.get(id)?;
    (!item.is_pending() && shown_filter(ws, rid)(&item.message)).then(|| position(&item.message))
}

impl AppShared {
    /// `ui.mark_read_on_open`; rule B (off) when the config cannot be read.
    pub(crate) fn mark_read_on_open(&self) -> bool {
        self.config
            .read(|c| c.ui.mark_read_on_open)
            .unwrap_or(false)
    }

    fn set_mark_read_on_open(self: &Arc<Self>, on: bool) {
        let changed = self.config.edit(|c| {
            let changed = c.ui.mark_read_on_open != on;
            c.ui.mark_read_on_open = on;
            changed
        });
        match changed {
            Ok(true) => {
                self.prefs_rev.fetch_add(1, Ordering::AcqRel);
                super::prefs_changed(self.account_handles());
            }
            Ok(false) => {}
            Err(e) => tracing::debug!(error = %e, "the reading rule was not saved"),
        }
    }
}

#[uniffi::export]
impl Rustket {
    /// The rule for marking a room read, shared with the desktop app (its
    /// setting "mark read on open", `ui.mark_read_on_open`; off by default):
    /// `true` marks a room read whenever it is visible (`Room.set_visible`)
    /// or changes while visible; `false` (Rocket.Chat's rule) marks a
    /// visible room read only once its first unread message was on screen,
    /// or the view passed over it (`Room.message_shown`). The default
    /// before `start`.
    pub fn mark_read_on_open(&self) -> bool {
        self.shared.mark_read_on_open()
    }

    /// Saves the rule for marking a room read (see `mark_read_on_open`); it
    /// applies at once to every account and open room. Switched on, a
    /// visible room that waited for its first unread message is marked now.
    /// Ignored before `start`.
    pub fn set_mark_read_on_open(&self, on: bool) {
        self.shared.set_mark_read_on_open(on);
    }
}
