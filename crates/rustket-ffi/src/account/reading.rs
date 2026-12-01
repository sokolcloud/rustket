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
//! The facade has no viewport, only the rows the host reports
//! (`Room.message_shown`, one message at a time, in any order). [`Seen`]
//! keeps the oldest and the newest position reported during the room's
//! current viewing; the first unread counts as seen when it lies between
//! them, inclusive (its own row reported, or rows on both sides of it, as a
//! fast scroll reports them). A list that opens at the bottom and reports
//! its newest rows does not reach it. The range starts over whenever it
//! could otherwise bracket a first unread it never showed:
//! - no handle of the room is visible any more: it starts over when one
//!   becomes visible again (`rooms::set_visible`; while none is, reports
//!   are ignored and nothing is marked);
//! - the first unread changed to a message newer than every report of the
//!   range ([`Seen::follow`]): the room was marked read (here or elsewhere)
//!   and something new arrived, the server moved `ls` past the reports, or
//!   every earlier unread message went. Such a message came after the
//!   reports or was never between them;
//! - a suspension and a reconnect (`rooms::drop_watches`, and
//!   `rooms::on_reconnect` for a new connection, but not for the session a
//!   resume started: the suspension restarted it), and a room opened again
//!   (a new `OpenRoom`);
//! - a sync that filled in a message at or below the newest report, or
//!   replaced the room's timeline (`rooms::sync_filled`, [`Seen::filled`]):
//!   rows reported after a reconnect, before its resync ended, may bracket
//!   messages that were missing then. A row the timeline held but did not
//!   show and that the sync makes shown counts as filled in (only when the
//!   same sync changes which rows are hidden: an edit cannot move a row).
//!   The end of a sync that brought nothing at or below the newest report
//!   keeps the range.
//!
//! A first unread the range covered is noted as seen when it is (at the
//! report, and when a read mark goes out: [`Seen::note`]) and stays seen
//! across such a restart as long as it is the first unread, as the
//! desktop's `seen_first_unread` does: a mark that failed (offline), also
//! one in flight across the restart, is retried at the next change, the
//! reconnect or the next show, as under rule A. Unlike the desktop's, it is
//! forgotten once the server's `ls` reaches it ([`Seen::read_upto`]): a
//! "mark unread" made elsewhere from that message waits for its row again.
//! That needs the server's `ls` at or past what was marked to reach the
//! facade: when the subscription change of the mark is lost (a suspension
//! or a reconnect right after it) and the next `ls` seen is already an
//! earlier one from a "mark unread", nothing is forgotten (nor
//! `ReadState.ls_due`) and such a room can be marked without that row.
//!
//! The rule, for a visible room whose subscription says unread (`unread`,
//! or `alert` without unread threads), no explicit mark asked for since its
//! last seen time and a last seen time to measure from
//! ([`awaiting_first_unread`], which answers with a [`Wait`]):
//!
//! | Row | The timeline and the session | Rule B |
//! |-----|------------------------------|--------|
//! | (a) | a catch-up that can still bring rows into the timeline is outstanding (`ReadState::catching_up`) | waits ([`Wait::CatchingUp`]) |
//! | (b) | unread messages may be older than the loaded page ([`FirstUnread`]'s `not_loaded`) | waits ([`Wait::NotLoaded`]); the host pages back |
//! | (c) | a message from someone else newer than the read position is loaded and shown: the oldest is the first unread | waits until the range covers it ([`Wait::FirstUnread`]), then marks |
//! | (d) | such messages are loaded, none is shown (hidden rows only) | marks, as rule A |
//! | (e) | no loaded row explains the unread state | waits three seconds, then asks the server ([`Wait::Unexplained`], `rooms::ask`) |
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
//! Rows that enter the timeline outside a sync keep the range (an import,
//! `rooms::room_reset`; rows unhidden by a setting or the room's hidden
//! system message types); such a row can become a first unread inside it
//! only when the reported rows newer than `ls` are all the user's own or
//! hidden (`docs/mobile.md`, open items).
//!
//! Any other change of the first unread keeps the range; it covers the new
//! one only if the reports passed over it: the first unread loaded by
//! `load_older` (it is older than every row reported while it was not), an
//! older one that became shown, a newer one within the range because the
//! first went (deleted, hidden) or `ls` moved to it, and the same one
//! measured from another time (the server's `ls` after a mark sent from
//! here).
//!
//! The desktop's rule lives in its room view (`crates/rustket/src/room/mod.rs`,
//! `RoomView::awaiting_first_unread`, and `room/timeline.rs`,
//! `first_unread`, `unread_not_loaded`), which the facade cannot call; it is
//! implemented again here against the workspace and `rustket_core`'s
//! timeline. Where it differs:
//! - After a mark sent from here, the first unread is measured from what
//!   that mark covered until the server's new `ls` reaches it
//!   (`ReadState.ls_due`), so a message that came meanwhile still waits for
//!   its report (the desktop counts it once its row is on screen at the
//!   bottom); from `ls` alone afterwards, so a "mark unread" elsewhere
//!   waits for the divider's row.
//! - The desktop marks only while its view is at the bottom; the facade has
//!   no viewport and marks once the first unread is covered.
//! - The desktop marks while its E2E cover or an expanded thread panel
//!   hides the room; the facade has neither (as under rule A).

use std::sync::Arc;
use std::sync::atomic::Ordering;

use rustket_core::Workspace;

use crate::dto::timeline::{shown_filter, ts_ms};
use crate::{AppShared, Rustket};

/// Where the first unread message of an open room stands, by the timeline
/// alone (whether the room is unread at all is [`awaiting_first_unread`]'s
/// business).
#[derive(Clone, Copy, Default, Debug)]
pub(super) struct FirstUnread {
    /// Measured from `ls`, or from what a read mark sent from here covers
    /// while the server's new `ls` is on its way; `false` without `ls` or
    /// without a timeline.
    measured: bool,
    /// The position of the oldest loaded shown message from someone else
    /// newer than that time: the row after the unread divider when the room
    /// was shown (rows the timeline does not show never count).
    at: Option<i64>,
    /// Unread messages may be older than the loaded history.
    not_loaded: bool,
    /// The time the first unread is measured from (ms).
    from: i64,
    /// The position of the newest loaded message from someone else newer
    /// than that time, shown or not (a hidden system message, a `command`):
    /// a loaded row that explains the room's unread state (rows (c), (d)).
    explains: Option<i64>,
}

impl FirstUnread {
    /// The time the first unread is measured from (ms): what row (e)'s
    /// question asks the server about.
    pub(super) fn from(&self) -> i64 {
        self.from
    }
}

/// The first unread message of `rid` for its last seen time and `marked`
/// (`ReadState.ls_due`: what a mark sent from here covers until the
/// server's `ls` reaches it).
pub(super) fn first_unread(ws: &Workspace, rid: &str, marked: Option<i64>) -> FirstUnread {
    let ls = ws
        .subscription(rid)
        .and_then(|s| s.ls)
        .map(|d| d.timestamp_millis());
    let (Some(ls), Some(t)) = (ls, ws.timeline(rid)) else {
        return FirstUnread::default();
    };
    let from = marked.map_or(ls, |m| m.max(ls));
    let me = ws.user_id().unwrap_or_default();
    FirstUnread {
        measured: true,
        at: t
            .first_unread_after(from, me, shown_filter(ws, rid))
            .map(|i| ts_ms(&i.message)),
        not_loaded: t.unloaded_after(from),
        from,
        explains: t
            .unread_after(from, me, |_| true)
            .last()
            .map(|i| ts_ms(&i.message)),
    }
}

/// What the visible handles of a room reported during its current viewing:
/// the oldest and the newest position, and the first unread position they
/// were last compared with (see the module doc for when it starts over).
#[derive(Clone, Copy, Default, Debug)]
pub(super) struct Seen {
    first: Option<i64>,
    range: Option<(i64, i64)>,
    /// The first unread noted as seen ([`Seen::note`]): it stays seen,
    /// across new viewings too, while it is the first unread (its mark
    /// failed or is on its way), as the desktop's `seen_first_unread`, until
    /// the server's `ls` reaches it ([`Seen::read_upto`]).
    earlier: Option<i64>,
}

impl Seen {
    /// A new viewing: the range starts over (a first unread noted as seen
    /// stays seen).
    pub(super) fn restart(&mut self, now: FirstUnread) {
        self.first = now.at;
        self.range = None;
    }

    /// Notes the first unread `now` as seen when the range covers it (the
    /// desktop's `note_first_unread_seen`): at every report, and before a
    /// read mark raises what the first unread is measured from.
    pub(super) fn note(&mut self, now: FirstUnread) {
        if self.covers(now) {
            self.earlier = now.at;
        }
    }

    /// The server's last seen time `ls` reached the first unread noted as
    /// seen: it is read, and a later "mark unread" from it waits for its row
    /// again.
    pub(super) fn read_upto(&mut self, ls: Option<i64>) {
        if ls.is_some() && ls >= self.earlier {
            self.earlier = None;
        }
    }

    /// A sync filled in a message at position `at` (one the timeline did
    /// not show before): the range was collected without it and starts
    /// over when `at` is at or below its newest report.
    pub(super) fn filled(&mut self, at: i64) {
        if self.range.is_some_and(|(_, hi)| at <= hi) {
            self.range = None;
        }
    }

    /// Follows the first unread `now`: the range starts over when it moved
    /// to a message newer than every report (one that arrived after them).
    pub(super) fn follow(&mut self, now: FirstUnread) {
        if now.at != self.first
            && now
                .at
                .is_some_and(|at| self.range.is_some_and(|(_, hi)| hi < at))
        {
            self.range = None;
        }
        self.first = now.at;
    }

    /// A visible handle reported the row at position `at`.
    pub(super) fn report(&mut self, now: FirstUnread, at: i64) {
        self.follow(now);
        self.range = Some(
            self.range
                .map_or((at, at), |(lo, hi)| (lo.min(at), hi.max(at))),
        );
        self.note(now);
    }

    /// Whether the first unread `now` lies within the range, or was noted
    /// as seen.
    fn covers(&self, now: FirstUnread) -> bool {
        now.at.is_some_and(|at| {
            self.earlier == Some(at) || self.range.is_some_and(|(lo, hi)| lo <= at && at <= hi)
        })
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

/// What rule B waits for (the module doc's table).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Wait {
    /// Nothing: an automatic mark may go out (rows (c) once covered, (d),
    /// (e) once the server answered with nothing; or the room is not
    /// unread, was dismissed with `mark_read`, has no last seen time or no
    /// timeline).
    No,
    /// Row (a): a catch-up is outstanding.
    CatchingUp,
    /// Row (b): unread messages may be older than the loaded page.
    NotLoaded,
    /// Row (c): the first unread was not between the reports yet.
    FirstUnread,
    /// Row (e): no loaded row explains the unread state and the server has
    /// not answered for it (the room waits its grace period, then asks).
    Unexplained,
}

/// Rule B's wait (the desktop's `RoomView::awaiting_first_unread`), read
/// from the module doc's table for room `rid`: unread (`unread`, or only
/// `alert` where the server counts mentions only, without unread threads),
/// no explicit mark asked for since its last seen time `ls`
/// (`dismissed_ls`), a last seen time and a timeline (without them nothing
/// waits: a room nobody of this account has read yet, such as a new group,
/// is marked as under rule A, as on the desktop). Then, in this order: (a)
/// `catching_up`; (b) unread messages older than the loaded history; (c)
/// the first unread message `now`, until `seen` covers it; (d) only hidden
/// unread rows: no wait; (e) no loaded row explains the state, until
/// `answered` (the state the server answered with nothing to load for) is
/// the subscription's current one.
pub(super) fn awaiting_first_unread(
    ws: &Workspace,
    rid: &str,
    now: FirstUnread,
    seen: &Seen,
    dismissed_ls: Option<Option<i64>>,
    catching_up: bool,
    answered: Option<UnreadState>,
) -> Wait {
    let Some(sub) = ws.subscription(rid) else {
        return Wait::No;
    };
    if sub.unread == 0 && (!sub.alert || sub.has_unread_threads()) {
        return Wait::No;
    }
    if dismissed_ls == Some(sub.ls.map(|d| d.timestamp_millis())) || !now.measured {
        return Wait::No;
    }
    if catching_up {
        return Wait::CatchingUp;
    }
    if now.not_loaded {
        return Wait::NotLoaded;
    }
    match now.at {
        Some(_) if seen.covers(now) => Wait::No,
        Some(_) => Wait::FirstUnread,
        None if now.explains.is_some()
            || answered.is_some() && answered == unread_state(ws, rid) =>
        {
            Wait::No
        }
        None => Wait::Unexplained,
    }
}

/// The timeline position of message `id` of `rid` when it is a row the
/// host can show: loaded, shown, not pending (a pending row's time is the
/// device's clock). `None` for anything else, an id no longer in the
/// timeline included.
pub(super) fn shown_position(ws: &Workspace, rid: &str, id: &str) -> Option<i64> {
    let item = ws.timeline(rid)?.get(id)?;
    (!item.is_pending() && shown_filter(ws, rid)(&item.message)).then(|| ts_ms(&item.message))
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
