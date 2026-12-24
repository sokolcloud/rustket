//! A random walk of one room against the real reading code (rule B): the
//! connection is cut, messages come live or are missed and filled in by a
//! sync, older pages load, the user scrolls, jumps and leaves the screen,
//! marks fail, and so do first pages; some rooms were never read (no last seen
//! time). The host of the walk follows the guide's one rule: when the
//! snapshot it lays out has another `viewing`, it forgets what it reported
//! and reports the rows on screen. It lays snapshots out late and one after
//! the other, and at times it reports the rows of an old layout again. A list at
//! its end follows new rows without a jump, however many came (as Android's
//! does); only the user's jump hides and shows the room.
//!
//! No automatic mark may go out while the oldest message from someone else
//! the server holds as unread was never on screen (in a room never read:
//! while the first page is not loaded), and at the end no room stays unread
//! whose rows were all shown.

use std::collections::{HashSet, VecDeque};

use rocketchat::models::Subscription;
use rustket_core::workspace::Change;

use super::*;
use crate::account::actor::tests::app;
use crate::account::cache::tests::{live_actor, message};

const RID: &str = "r1";
/// Rows on screen at once.
const SCREEN: usize = 3;
const PAGE: usize = 8;
/// Walks, 80 steps each (a few seconds in all).
const SEEDS: u64 = 10;

struct Quiet;

impl RoomObserver for Quiet {
    fn on_timeline(&self, _: TimelineSnapshot) -> Result<(), FfiError> {
        Ok(())
    }
    fn on_closed(&self, _: RoomClosedReason) -> Result<(), FfiError> {
        Ok(())
    }
    fn on_uploads(&self, _: Vec<crate::dto::upload::UploadRow>) -> Result<(), FfiError> {
        Ok(())
    }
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

struct Walk {
    actor: Actor,
    shared: Arc<RoomShared>,
    rng: Rng,
    seed: u64,
    /// The steps so far, for a failure's text.
    steps: Vec<&'static str>,
    // The server.
    clock: i64,
    history: Vec<Message>,
    /// 0: never read, the subscription has none.
    ls: i64,
    // The connection.
    up: bool,
    /// The sync running since a reconnect.
    syncing: Option<SyncStart>,
    /// Messages announced by the subscription and not delivered yet.
    late: Vec<Message>,
    /// An own message on its way: its id.
    own: Option<String>,
    // The host.
    /// Published and not laid out yet, oldest first.
    queue: VecDeque<Arc<TimelineSnapshot>>,
    laid: Option<Arc<TimelineSnapshot>>,
    reported: HashSet<(String, bool)>,
    /// The id of the bottom row on screen; `None`: the list's end.
    anchor: Option<String>,
    visible: bool,
    /// Rows that were on screen.
    seen: HashSet<String>,
    /// Up to where the user asked for a mark, without and with the messages
    /// only announced then, and `ls` then.
    asked: Option<([i64; 2], i64)>,
}

impl Walk {
    fn new(app: &Arc<crate::AppShared>, rest: &RestClient, seed: u64) -> Self {
        let mut actor = live_actor(app, &format!("walk-{seed}"));
        let base = RcDate::now().timestamp_millis() - 1_000_000;
        let shared = RoomShared::new(actor.shared.notify_handle(), Arc::new(Quiet));
        assert_eq!(open(&mut actor, RID.into(), 1, shared.clone()), Ok(()));
        actor.rest = Some(rest.clone());
        actor.ws.apply_connection(ConnectionState::Connected);
        let mut w = Self {
            actor,
            shared,
            rng: Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
            seed,
            steps: Vec::new(),
            clock: base,
            history: Vec::new(),
            ls: 0,
            up: true,
            syncing: None,
            late: Vec::new(),
            own: None,
            queue: VecDeque::new(),
            laid: None,
            reported: HashSet::new(),
            anchor: None,
            visible: false,
            seen: HashSet::new(),
            asked: None,
        };
        for _ in 0..20 {
            let m = w.next_message("u2");
            w.history.push(m);
        }
        let read = w.rng.below(20);
        if !seed.is_multiple_of(3) {
            w.ls = ts(&w.history[read]);
        }
        w.subscription();
        // A room never read is walked before its first page is in.
        if w.ls > 0 {
            w.page();
        }
        w.settle();
        w.lay_out();
        w
    }

    fn next_message(&mut self, user: &str) -> Message {
        // Some messages share a millisecond with the one before.
        self.clock += if self.rng.below(4) == 0 { 0 } else { 1_000 };
        // Not in the order of their ids.
        let id = format!("{}-{:03}", self.rng.below(10), self.history.len());
        let mut m = message(&id);
        m.u.id = user.into();
        m.ts = RcDate::from_millis(self.clock);
        m.updated_at = m.ts;
        m
    }

    /// The oldest message from someone else newer than `ls` and than what
    /// the user asked to mark (`announced`: also what was only announced
    /// then), in the timeline's order.
    fn first_unread(&self, announced: bool) -> Option<&Message> {
        let from = match self.asked {
            Some((upto, ls)) if ls == self.ls => self.ls.max(upto[usize::from(announced)]),
            _ => self.ls,
        };
        self.history
            .iter()
            .filter(|m| m.u.id != "u1" && ts(m) > from)
            .min_by_key(|m| (ts(m), m.id.clone()))
    }

    /// The server streams the subscription as it is.
    fn subscription(&mut self) {
        let alert = self
            .history
            .iter()
            .any(|m| m.u.id != "u1" && ts(m) > self.ls);
        self.clock += 1;
        let sub = Subscription {
            id: "s1".into(),
            rid: RID.into(),
            name: "one".into(),
            t: RoomType::Channel,
            open: true,
            alert,
            ls: RcDate::from_millis(self.ls).filter(|_| self.ls > 0),
            updated_at: RcDate::from_millis(self.clock),
            ..Default::default()
        };
        self.actor.ws.apply_subscription(Change::Updated, sub);
    }

    /// The end of a batch, then the answer of a mark it sent.
    fn settle(&mut self) {
        self.actor.after_batch();
        self.published();
        while let Some(read) = self.in_flight() {
            self.judge();
            let ok = self.up && self.rng.below(3) > 0;
            self.answer_mark(read, ok);
            self.actor.after_batch();
            self.published();
            if !ok {
                break;
            }
        }
    }

    fn in_flight(&self) -> Option<u64> {
        self.actor.rooms.rooms[RID].read.in_flight
    }

    fn loaded(&self) -> bool {
        self.actor.ws.timeline(RID).unwrap().pagination.loaded
    }

    /// A mark went out: the first unread message was on screen, or the room
    /// was never read and its first page is loaded.
    fn judge(&self) {
        if self.ls == 0 && self.loaded() {
            return;
        }
        // Until an announced message comes, nothing tells it from the ones
        // the user asked to mark; once it was seen it counts as any other.
        let unread = [false, true].map(|a| self.first_unread(a));
        assert!(
            unread
                .iter()
                .any(|m| m.is_none_or(|m| self.seen.contains(&m.id))),
            "seed {}: marked while {:?} was never on screen, after {:?}",
            self.seed,
            unread[1].map(|m| &m.id),
            self.steps
        );
    }

    fn answer_mark(&mut self, read: u64, ok: bool) {
        let result = if ok {
            self.clock += 1;
            self.ls = self.clock;
            self.subscription();
            Ok(())
        } else {
            Err(rocketchat::Error::Timeout("the walk"))
        };
        marked_read(&mut self.actor, RID, read, result);
    }

    fn live(&mut self) {
        let user = if self.rng.below(4) == 0 { "u1" } else { "u2" };
        let m = self.next_message(user);
        self.history.push(m.clone());
        if !self.up {
            return;
        }
        // Rocket.Chat announces a plain message only while the alert is off;
        // of one not announced nobody can know before it comes.
        let alert = self.actor.ws.subscription(RID).is_some_and(|s| s.alert);
        if !alert {
            self.subscription();
        }
        if !alert && self.rng.below(3) == 0 {
            self.late.push(m);
        } else {
            self.deliver();
            self.actor.ws.apply_message(m);
        }
    }

    fn deliver(&mut self) {
        for m in std::mem::take(&mut self.late) {
            self.actor.ws.apply_message(m);
        }
    }

    fn send_own(&mut self) {
        if self.own.is_none() {
            let m = self.actor.ws.new_local_message(RID, "own", None, false);
            self.own = Some(m.id.clone());
            self.actor.ws.add_pending(m);
        } else if self.up
            && let Some(id) = self.own.take()
        {
            let mut m = self.next_message("u1");
            m.id = id;
            self.history.push(m.clone());
            self.actor.ws.apply_message(m);
        }
    }

    fn cut(&mut self) {
        self.up = false;
        self.syncing = None;
        self.late.clear();
        start_catch_up(&mut self.actor);
    }

    fn reconnect(&mut self) {
        if self.up {
            return;
        }
        self.up = true;
        start_catch_up(&mut self.actor);
        self.syncing = Some(sync_started(&mut self.actor));
        on_reconnect(&mut self.actor, true);
    }

    fn synced(&mut self) {
        let Some(started) = self.syncing.take() else {
            return;
        };
        self.late.clear();
        let timeline = self.actor.ws.timeline(RID).unwrap();
        // The loaded window only, as `chat.syncMessages` since its time.
        let oldest = timeline.oldest().map_or(i64::MAX, ts);
        let missed =
            |m: &&Message| ts(m) >= oldest && timeline.get(&m.id).is_none_or(|i| i.is_pending());
        let updated: Vec<Message> = self.history.iter().filter(missed).cloned().collect();
        let rs = RoomSync {
            rid: RID.into(),
            updated,
            deleted: Vec::new(),
            dropped: 0,
            refused: 0,
            raw_newest_updated: None,
        };
        let syncs = [Ok(rs.clone())];
        let before = before_sync(&self.actor, &[RID.to_owned()], &syncs, started);
        self.subscription();
        self.actor.ws.apply_room_sync(rs);
        sync_filled(&mut self.actor, before);
        on_reconnect(&mut self.actor, false);
    }

    /// The next older page; a first one fails at times.
    fn page(&mut self) {
        let first = !self.loaded();
        let timeline = self.actor.ws.timeline(RID).unwrap();
        let loading = timeline.pagination.loading_before;
        let oldest = timeline.oldest().filter(|_| !first);
        let below = oldest.map_or(i64::MAX, ts);
        let mut older: Vec<Message> = self
            .history
            .iter()
            .filter(|m| ts(m) < below)
            .cloned()
            .collect();
        older.sort_by_key(|m| (ts(m), m.id.clone()));
        let from = older.len().saturating_sub(PAGE);
        // No page ends between two messages of one millisecond.
        let from = (0..=from)
            .rev()
            .find(|&i| i == 0 || ts(&older[i - 1]) < ts(&older[i]))
            .unwrap_or(0);
        // A reconnect asked for the first page already: this is its answer.
        let asked = loading.then(|| HistoryCursor::new(RID, PAGE as u32));
        if let Some(cursor) = asked.or_else(|| self.actor.ws.begin_load_older(RID)) {
            let page = if first && self.rng.below(3) == 0 {
                Err("the walk".to_owned())
            } else {
                Ok(older.split_off(from))
            };
            self.actor.ws.finish_load_older(RID, cursor, page);
        }
    }

    // --- the host ---------------------------------------------------------

    /// The index of the bottom row on screen.
    fn bottom(&self) -> usize {
        let rows = self.laid.as_ref().map_or(&[][..], |t| &t.rows);
        let end = rows.len().saturating_sub(1);
        let at = |id: &String| rows.iter().position(|r| r.id == *id);
        self.anchor.as_ref().and_then(at).unwrap_or(end)
    }

    fn on_screen(&self) -> Vec<(String, bool)> {
        let Some(t) = self.laid.as_ref().filter(|t| !t.rows.is_empty()) else {
            return Vec::new();
        };
        let bottom = self.bottom();
        t.rows[(bottom + 1).saturating_sub(SCREEN)..=bottom]
            .iter()
            .map(|r| (r.id.clone(), r.delivery != crate::Delivery::Sent))
            .collect()
    }

    /// Reports the rows on screen that were not reported.
    fn report(&mut self) {
        let Some(viewing) = self.laid.as_ref().map(|t| t.viewing) else {
            return;
        };
        if !self.visible {
            return;
        }
        let rows = self.on_screen();
        self.reported.retain(|r| rows.contains(r));
        for row in rows {
            self.seen.insert(row.0.clone());
            if self.reported.insert(row.clone()) {
                message_shown(&mut self.actor, 1, &row.0, viewing);
            }
        }
    }

    /// Takes the room's snapshot when it is another one.
    fn published(&mut self) {
        let next = self.shared.timeline.get().unwrap();
        let last = self.queue.back().or(self.laid.as_ref());
        if last.is_none_or(|last| !Arc::ptr_eq(last, &next)) {
            self.queue.push_back(next);
        }
    }

    /// Lays out the newest snapshot. A list at its end follows it.
    fn lay_out(&mut self) {
        self.published();
        self.lay_out_next(self.queue.len());
    }

    /// Lays out the `n`th snapshot not laid out yet.
    fn lay_out_next(&mut self, n: usize) {
        if let Some(next) = self.queue.drain(..n).next_back() {
            if self.laid.as_ref().map(|t| t.viewing) != Some(next.viewing) {
                self.reported.clear();
            }
            self.laid = Some(next);
        }
        self.report();
    }

    /// Lays out one of the snapshots not laid out yet: the host is behind.
    fn lay_out_some(&mut self) {
        if !self.queue.is_empty() {
            let n = 1 + self.rng.below(self.queue.len());
            self.lay_out_next(n);
        }
    }

    fn jump_to(&mut self, anchor: Option<String>) {
        self.anchor = anchor;
        if self.visible {
            set_visible(&mut self.actor, 1, false);
            set_visible(&mut self.actor, 1, true);
        }
        self.reported.clear();
        self.report();
    }

    fn jump(&mut self) {
        let n = self.laid.as_ref().map_or(0, |t| t.rows.len());
        if n > 0 {
            let at = self.rng.below(n);
            let id = self.laid.as_ref().map(|t| t.rows[at].id.clone());
            self.jump_to(id.filter(|_| at + 1 < n));
        }
    }

    fn scroll(&mut self, up: bool) {
        let rows = self.laid.as_ref().map_or(0, |t| t.rows.len());
        let at = self.bottom();
        let at = if up { at.saturating_sub(1) } else { at + 1 };
        self.anchor = (at + 1 < rows).then(|| self.laid.as_ref().unwrap().rows[at].id.clone());
        self.report();
    }

    fn show(&mut self, visible: bool) {
        if self.visible != visible {
            self.visible = visible;
            self.reported.clear();
            set_visible(&mut self.actor, 1, visible);
            self.report();
        }
    }

    fn ask(&mut self) {
        let (tx, _rx) = oneshot::channel();
        explicit_read(&mut self.actor, 1, false, tx);
        let newest = newest_from_others(&self.actor.ws, RID).unwrap_or(0);
        let announced = self.late.iter().map(ts).max().unwrap_or(0);
        self.asked = Some(([newest, newest.max(announced)], self.ls));
        // The user's own mark: not judged.
        if let Some(read) = self.in_flight() {
            let ok = self.up && self.rng.below(3) == 0;
            self.answer_mark(read, ok);
        }
    }

    /// Messages missed in a cut, at times one that comes live before the sync
    /// fills them in. The room is on screen at its end. The layout of the
    /// reconnect is made in time or (`late`) only after the sync, and at times
    /// reported again then.
    fn outage(&mut self, late: bool) {
        self.show(true);
        self.jump_to(None);
        self.settle();
        self.lay_out();
        self.settle();
        self.cut();
        for _ in 0..5 {
            self.live();
        }
        self.settle();
        self.reconnect();
        self.settle();
        if self.rng.below(2) == 0 {
            self.live();
            self.deliver();
            self.settle();
        }
        if !late {
            self.lay_out();
            self.settle();
        }
        self.synced();
        self.settle();
        if late {
            self.lay_out_some();
        } else if self.rng.below(2) == 0 {
            self.reported.clear();
            self.report();
        }
        self.settle();
        self.lay_out();
    }

    /// The room is shown at its end and more messages than the screen holds
    /// come before its layouts are made.
    fn burst(&mut self) {
        self.show(true);
        self.jump_to(None);
        self.settle();
        for _ in 0..5 {
            self.live();
            self.settle();
        }
        self.lay_out_some();
        self.settle();
        self.lay_out();
    }

    fn step(&mut self) {
        let name = match self.rng.below(26) {
            0..=3 => {
                self.live();
                "message"
            }
            4 => {
                self.deliver();
                "delivered"
            }
            5 => {
                self.send_own();
                "own"
            }
            6 if self.up => {
                self.cut();
                "cut"
            }
            6 | 7 => {
                self.reconnect();
                "reconnect"
            }
            8 | 9 => {
                self.synced();
                "sync"
            }
            10..=12 => {
                self.lay_out_some();
                "layout"
            }
            13 => {
                // A host that takes the account's state for a new viewing.
                self.reported.clear();
                self.report();
                "old layout reported"
            }
            14 | 15 => {
                self.scroll(true);
                "up"
            }
            16 => {
                self.scroll(false);
                "down"
            }
            17 => {
                self.jump();
                "jump"
            }
            18 => {
                self.page();
                "page"
            }
            19 => {
                self.ask();
                "mark read"
            }
            20 => {
                self.outage(true);
                "outage, reported late"
            }
            21 => {
                self.outage(false);
                "outage"
            }
            24 | 25 => {
                self.burst();
                "burst"
            }
            22 => {
                self.show(false);
                "hidden"
            }
            _ => {
                self.show(true);
                "shown"
            }
        };
        self.steps.push(name);
        self.settle();
    }

    /// Everything arrives, the user scrolls from the oldest loaded row to
    /// the newest, and marks go through: nothing may stay unread.
    fn finish(&mut self) {
        self.cut();
        self.settle();
        self.reconnect();
        self.settle();
        self.synced();
        self.settle();
        while !self.loaded()
            || self.ls > 0 && self.actor.ws.timeline(RID).unwrap().unloaded_after(self.ls)
        {
            self.page();
            self.settle();
        }
        self.show(true);
        self.settle();
        self.lay_out();
        self.settle();
        let first = self.laid.as_ref().unwrap().rows[0].id.clone();
        self.jump_to(Some(first));
        self.settle();
        for _ in 0..self.history.len() + 2 {
            if self.first_unread(false).is_none() {
                return;
            }
            self.lay_out();
            self.settle();
            self.scroll(false);
            self.settle();
        }
        // A mark that failed is tried again at the next occasion.
        for _ in 0..40 {
            if self.first_unread(false).is_none() {
                return;
            }
            self.cut();
            self.reconnect();
            self.synced();
            self.settle();
            self.lay_out();
            self.settle();
        }
        let room = &self.actor.rooms.rooms[RID];
        panic!(
            "seed {}: unread at the end ({:?}), after {:?}",
            self.seed,
            judge(&self.actor, RID, room),
            self.steps
        );
    }
}

fn ts(m: &Message) -> i64 {
    dto::ts_ms(m)
}

/// Seen to catch, each by itself: `message_shown` without the check of
/// `viewing`, `follow_first` without its new number, the dismissal of
/// `mark_read` covering what came later, and a new number that is not
/// published (rooms unread at the end).
#[test]
fn no_wrong_mark_and_no_room_left_unread() {
    let (_rk, app, listener) = app();
    let _rt = runtime::runtime().unwrap().enter();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    // Its requests go unanswered: the walk answers the marks itself.
    let tls = rocketchat::TlsConfig::new().build().unwrap();
    let rest = RestClient::new(ServerUrl::parse(&url).unwrap(), &tls).unwrap();
    for seed in 1..=SEEDS {
        let mut w = Walk::new(&app, &rest, seed);
        for _ in 0..80 {
            w.step();
        }
        w.finish();
    }
}
