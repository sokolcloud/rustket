//! A random walk of one room against the real reading code (rule B): the
//! connection is cut, messages come live or are missed and filled in by a
//! sync, older pages load, the user scrolls, jumps and leaves the screen,
//! marks fail, and so do first pages; some rooms were never read (no last seen
//! time). The host of the walk follows the guide's one rule: when the
//! snapshot it lays out has another `viewing`, it forgets what it reported
//! and reports the rows on screen. It lays snapshots out late and one after
//! the other, and at times it reports the rows of an old layout again. A list at
//! its end follows new rows without a jump, however many came (as Android's
//! does); only the user's jump hides and shows the room. Two handles show the
//! room, each with a list of its own, and what they tell the actor waits in its
//! queue at times while messages, a sync or a page come. Messages are deleted
//! and the room is read or marked unread elsewhere, at times right after a mark
//! from here, whose own change then comes in the same batch or never.
//!
//! Every message from someone else that an automatic mark makes read counts
//! as seen: it was in the room's published rows when the oldest unread one of
//! them was on screen (in a room never read: the first page is loaded). The
//! one exception is a message the server had announced by then and that was
//! still on its way (`docs/mobile.md`, open items). Every second room counts
//! its messages, each announced before it comes. And at the end no room stays
//! unread whose rows were all shown.

use std::collections::{HashMap, HashSet, VecDeque};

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
const SEEDS: u64 = 15;
/// A walk that a kept range or a kept `ls_due` fails after a "mark unread".
const UNREAD_ELSEWHERE: u64 = 217;
/// A walk that a failed mark tried again fails, as the message the server
/// counted meanwhile has not come yet.
const COUNTED_FIRST: u64 = 356;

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

/// One handle of the room and the list drawn from it.
struct Host {
    handle: u64,
    shared: Arc<RoomShared>,
    /// Published and not laid out yet, oldest first.
    queue: VecDeque<Arc<TimelineSnapshot>>,
    laid: Option<Arc<TimelineSnapshot>>,
    reported: HashSet<(String, bool)>,
    /// The id of the bottom row on screen; `None`: the list's end.
    anchor: Option<String>,
    visible: bool,
}

impl Host {
    fn new(actor: &mut Actor, handle: u64) -> Self {
        let shared = RoomShared::new(actor.shared.notify_handle(), Arc::new(Quiet));
        assert_eq!(open(actor, RID.into(), handle, shared.clone()), Ok(()));
        Self {
            handle,
            shared,
            queue: VecDeque::new(),
            laid: None,
            reported: HashSet::new(),
            anchor: None,
            visible: false,
        }
    }
}

/// Where a message stands in the timeline: its time and its id.
type Place = (i64, String);

fn place(m: &Message) -> Place {
    (ts(m), m.id.clone())
}

/// What a host told the actor.
enum Told {
    Shown(u64, String, u64),
    Visible(u64, bool),
}

struct Walk {
    actor: Actor,
    rng: Rng,
    seed: u64,
    /// The steps so far, for a failure's text.
    steps: Vec<&'static str>,
    // The server.
    clock: i64,
    history: Vec<Message>,
    /// 0: never read, the subscription has none.
    ls: i64,
    /// The server counts every message (a direct conversation).
    counts: bool,
    /// Its number of unread messages, which a deletion does not lower.
    number: u64,
    /// Marked unread elsewhere and not read since: one unread is counted.
    counted: bool,
    /// The last seen time at the end of the last batch.
    heard: i64,
    /// Up to where the marks from here reached whose change was not heard yet.
    covered: Option<i64>,
    /// No more "mark unread" after a mark.
    finishing: bool,
    // The connection.
    up: bool,
    /// The sync running since a reconnect.
    syncing: Option<SyncStart>,
    /// Messages announced by the subscription and not delivered yet.
    late: Vec<Message>,
    /// An own message on its way: its id.
    own: Option<String>,
    /// Messages sent so far.
    count: usize,
    /// Deleted while the connection was down.
    deleted: Vec<String>,
    // The hosts: the one that acts and the other one.
    host: Host,
    other: Host,
    /// Told and not handled yet, in order; kept while `held`.
    told: VecDeque<Told>,
    held: bool,
    /// The oldest and the newest row each handle reported, with the number of
    /// the viewing current then, since something ended what was reported: the
    /// handle shown again, rows filled in, a reconnect, a suspension, the room
    /// marked unread elsewhere.
    seen: HashMap<u64, (Place, Place)>,
    /// The messages that count as seen, with their time: what was published
    /// when the first unread one was on screen.
    read: HashMap<String, i64>,
    /// The messages only announced when rows were reported: the subscription's
    /// number held them already when others were counted as seen
    /// (`docs/mobile.md`, open items).
    announced: HashSet<String>,
    /// Up to where the user asked for a mark, without and with the messages
    /// only announced then, and `ls` then.
    asked: Option<([i64; 2], i64)>,
}

impl Walk {
    fn new(app: &Arc<crate::AppShared>, rest: &RestClient, seed: u64) -> Self {
        let mut actor = live_actor(app, &format!("walk-{seed}"));
        let base = RcDate::now().timestamp_millis() - 1_000_000;
        let host = Host::new(&mut actor, 1);
        let other = Host::new(&mut actor, 2);
        actor.rest = Some(rest.clone());
        actor.ws.apply_connection(ConnectionState::Connected);
        let mut w = Self {
            actor,
            rng: Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
            seed,
            steps: Vec::new(),
            clock: base,
            history: Vec::new(),
            ls: 0,
            counts: seed.is_multiple_of(2),
            number: 0,
            counted: false,
            heard: 0,
            covered: None,
            finishing: false,
            up: true,
            syncing: None,
            late: Vec::new(),
            own: None,
            count: 0,
            deleted: Vec::new(),
            host,
            other,
            told: VecDeque::new(),
            held: false,
            seen: HashMap::new(),
            read: HashMap::new(),
            announced: HashSet::new(),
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
        w.number = w.unread_since_ls();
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
        let id = format!("{}-{:03}", self.rng.below(10), self.count);
        self.count += 1;
        let mut m = message(&id);
        m.u.id = user.into();
        m.ts = RcDate::from_millis(self.clock);
        m.updated_at = m.ts;
        m
    }

    /// The oldest of [`Self::unread`], in the timeline's order.
    fn first_unread(&self, announced: bool) -> Option<&Message> {
        self.unread(announced).min_by_key(|m| place(m))
    }

    /// The messages from someone else newer than `ls` and than what the user
    /// asked to mark (`announced`: also what was only announced then).
    fn unread(&self, announced: bool) -> impl Iterator<Item = &Message> {
        let from = match self.asked {
            Some((upto, ls)) if ls == self.known_ls() => self.ls.max(upto[usize::from(announced)]),
            _ => self.ls,
        };
        self.history
            .iter()
            .filter(move |m| m.u.id != "u1" && ts(m) > from)
    }

    /// The actor hears that message `id` was on screen.
    fn reported(&mut self, handle: u64, id: &str) {
        let Some(at) = self.history.iter().find(|m| m.id == id).map(place) else {
            return;
        };
        let range = self.seen.entry(handle).or_insert((at.clone(), at.clone()));
        range.0 = range.0.clone().min(at.clone());
        range.1 = range.1.clone().max(at);
    }

    /// A row was on screen, or the view passed over it.
    fn passed(&self, at: &Place) -> bool {
        self.seen.values().any(|(lo, hi)| lo <= at && at <= hi)
    }

    /// The unread messages that count as seen now: once the oldest one of the
    /// published rows, or the oldest that did not count yet, was on screen or
    /// passed over in this viewing, all of them.
    fn count_read(&self) -> Vec<(String, i64)> {
        let Some(rows) = self.host.shared.timeline.get() else {
            return Vec::new();
        };
        let published: HashSet<&str> = rows.rows.iter().map(|r| r.id.as_str()).collect();
        let ls = self.known_ls();
        // What the user asked to mark, without and with what was only
        // announced then, holds until another last seen time is heard.
        let from = match self.asked {
            Some((upto, at)) if at == ls => upto.map(|u| u.max(ls)),
            _ => [ls; 2],
        };
        let mut counted = Vec::new();
        for from in from {
            let unread = |m: &&Message| m.u.id != "u1" && ts(m) > from;
            let rows = self.history.iter().filter(unread);
            let rows = rows.filter(|m| published.contains(m.id.as_str()));
            let new = rows.clone().filter(|m| !self.read.contains_key(&m.id));
            let first = [rows.clone().map(place).min(), new.clone().map(place).min()];
            if first.iter().flatten().any(|at| self.passed(at)) {
                counted.extend(new.map(|m| (m.id.clone(), ts(m))));
            }
        }
        counted
    }

    /// The number of the viewing the actor is in: published, or about to be.
    fn viewing(&self) -> u64 {
        self.actor.rooms.rooms[RID].read.viewing
    }

    fn unread_since_ls(&self) -> u64 {
        let unread = |m: &&Message| m.u.id != "u1" && ts(m) > self.ls;
        self.history.iter().filter(unread).count() as u64
    }

    /// The server streams the subscription as it is.
    fn subscription(&mut self) {
        let alert = self.unread_since_ls() > 0 || self.counts && self.number > 0;
        // Marked unread elsewhere: only what is on screen from now on counts.
        // The very last seen time heard before tells nothing.
        let below = self.counted
            && self.heard != self.ls
            && (self.covered > Some(self.ls) || self.read.values().any(|at| *at > self.ls));
        if self.heard > self.ls || below {
            self.seen.clear();
            self.read.clear();
        }
        self.clock += 1;
        let sub = Subscription {
            id: "s1".into(),
            rid: RID.into(),
            name: "one".into(),
            t: RoomType::Channel,
            open: true,
            alert,
            unread: match self.counts {
                true => self.number,
                false => u64::from(alert && self.counted),
            },
            ls: RcDate::from_millis(self.ls).filter(|_| self.ls > 0),
            updated_at: RcDate::from_millis(self.clock),
            ..Default::default()
        };
        self.actor.ws.apply_subscription(Change::Updated, sub);
    }

    /// The last seen time the actor has; 0: none.
    fn known_ls(&self) -> i64 {
        let ls = self.actor.ws.subscription(RID).and_then(|s| s.ls);
        ls.map_or(0, |d| d.timestamp_millis())
    }

    /// The end of a batch, then the answer of a mark it sent.
    fn settle(&mut self) {
        self.batch();
        while let Some(read) = self.in_flight() {
            self.judge();
            let ok = self.up && self.rng.below(3) > 0;
            self.answer_mark(read, ok);
            self.batch();
            if !ok {
                break;
            }
        }
    }

    fn batch(&mut self) {
        // The first unread one may have moved to a row reported before.
        let counted = self.count_read();
        self.actor.after_batch();
        if !counted.is_empty() {
            let late = self.late.iter().map(|m| m.id.clone());
            self.announced.extend(late);
            self.read.extend(counted);
        }
        self.heard = self.known_ls();
        self.covered = self.covered.filter(|c| self.heard < *c);
        self.published();
    }

    fn in_flight(&self) -> Option<u64> {
        self.actor.rooms.rooms[RID].read.in_flight
    }

    fn loaded(&self) -> bool {
        self.actor.ws.timeline(RID).unwrap().pagination.loaded
    }

    /// A mark went out: every message it makes read counts as seen, or the
    /// room was never read, as far as is known here, and its first page is
    /// loaded.
    fn judge(&self) {
        if self.known_ls() == 0 && self.loaded() {
            return;
        }
        // Until an announced message comes, nothing tells it from the ones
        // the user asked to mark; once it was seen it counts as any other.
        let counts = |m: &Message| self.read.contains_key(&m.id) || self.announced.contains(&m.id);
        let unseen = [false, true].map(|a| self.unread(a).find(|m| !counts(m)));
        assert!(
            unseen.iter().any(Option::is_none),
            "seed {}: marked while {:?} was never on screen, after {:?}",
            self.seed,
            unseen[1].map(|m| &m.id),
            self.steps
        );
    }

    fn answer_mark(&mut self, read: u64, ok: bool) {
        let result = if ok {
            self.clock += 1;
            self.ls = self.clock;
            self.counted = false;
            self.number = 0;
            self.covered = self.covered.max(newest_from_others(&self.actor.ws, RID));
            match self.rng.below(8) {
                // Marked unread elsewhere at once: both changes in one batch.
                0 if !self.finishing => {
                    self.subscription();
                    self.unread_elsewhere();
                }
                // The mark's own change is lost.
                1 if !self.finishing => self.unread_elsewhere(),
                2 if !self.finishing => {}
                _ => self.subscription(),
            }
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
        self.number += u64::from(user == "u2");
        if !self.up {
            return;
        }
        // Rocket.Chat announces a message it does not count only while the
        // alert is off; of one not announced nobody can know before it comes.
        let alert = !self.counts && self.actor.ws.subscription(RID).is_some_and(|s| s.alert);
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

    /// The app is suspended: its session ends.
    fn suspend(&mut self) {
        self.up = false;
        self.syncing = None;
        self.late.clear();
        self.seen.clear();
        drop_watches(&mut self.actor);
    }

    /// Read up to some message elsewhere, or marked unread from it.
    fn read_elsewhere(&mut self) {
        let at = self.rng.below(self.history.len());
        let ls = ts(&self.history[at]);
        self.counted = ls < self.ls;
        self.ls = ls;
        // A "mark unread" leaves one, whatever comes after it.
        self.number = match self.counted {
            true => 1,
            false => self.unread_since_ls(),
        };
        if self.up {
            self.subscription();
        }
    }

    /// Marked unread elsewhere right after a mark from here.
    fn unread_elsewhere(&mut self) {
        self.read_elsewhere();
        self.steps.push("(marked unread after the mark)");
    }

    /// One of the newest messages is deleted.
    fn delete(&mut self) {
        let back = 1 + self.rng.below(12.min(self.history.len() - 1));
        let gone = self.history.remove(self.history.len() - back);
        self.late.retain(|m| m.id != gone.id);
        if self.up {
            self.actor.ws.apply_message_deleted(RID, &gone.id);
        } else {
            self.deleted.push(gone.id);
        }
    }

    fn reconnect(&mut self) {
        if self.up {
            return;
        }
        self.up = true;
        self.seen.clear();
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
        if !updated.is_empty() {
            self.seen.clear();
        }
        let rs = RoomSync {
            rid: RID.into(),
            updated,
            deleted: std::mem::take(&mut self.deleted),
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

    // --- the hosts --------------------------------------------------------

    /// The other host acts from now on.
    fn swap(&mut self) {
        std::mem::swap(&mut self.host, &mut self.other);
    }

    fn tell(&mut self, told: Told) {
        self.told.push_back(told);
        if !self.held {
            self.hear(usize::MAX);
        }
    }

    /// The actor handles the next `n` things it was told.
    fn hear(&mut self, n: usize) {
        for _ in 0..n {
            match self.told.pop_front() {
                Some(Told::Shown(handle, id, viewing)) => {
                    if viewing == self.viewing() {
                        self.reported(handle, &id);
                        let late = self.late.iter().map(|m| m.id.clone());
                        self.announced.extend(late);
                        self.read.extend(self.count_read());
                    }
                    message_shown(&mut self.actor, handle, &id, viewing);
                }
                Some(Told::Visible(handle, visible)) => {
                    if visible {
                        self.seen.remove(&handle);
                    }
                    set_visible(&mut self.actor, handle, visible);
                }
                None => return,
            }
        }
    }

    /// Everything told is handled, and at once from now on.
    fn release(&mut self) {
        self.held = false;
        self.hear(usize::MAX);
    }

    /// The index of the bottom row on screen.
    fn bottom(&self) -> usize {
        let rows = self.host.laid.as_ref().map_or(&[][..], |t| &t.rows);
        let end = rows.len().saturating_sub(1);
        let at = |id: &String| rows.iter().position(|r| r.id == *id);
        self.host.anchor.as_ref().and_then(at).unwrap_or(end)
    }

    fn on_screen(&self) -> Vec<(String, bool)> {
        let Some(t) = self.host.laid.as_ref().filter(|t| !t.rows.is_empty()) else {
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
        let Some(viewing) = self.host.laid.as_ref().map(|t| t.viewing) else {
            return;
        };
        if !self.host.visible {
            return;
        }
        let rows = self.on_screen();
        self.host.reported.retain(|r| rows.contains(r));
        for row in rows {
            if self.host.reported.insert(row.clone()) {
                self.tell(Told::Shown(self.host.handle, row.0, viewing));
            }
        }
    }

    /// Each host takes its handle's snapshot when it is another one.
    fn published(&mut self) {
        self.take_published();
        self.swap();
        self.take_published();
        self.swap();
    }

    fn take_published(&mut self) {
        let next = self.host.shared.timeline.get().unwrap();
        let last = self.host.queue.back().or(self.host.laid.as_ref());
        if last.is_none_or(|last| !Arc::ptr_eq(last, &next)) {
            self.host.queue.push_back(next);
        }
    }

    /// Lays out the newest snapshot. A list at its end follows it.
    fn lay_out(&mut self) {
        self.published();
        self.lay_out_next(self.host.queue.len());
    }

    /// Lays out the `n`th snapshot not laid out yet.
    fn lay_out_next(&mut self, n: usize) {
        let next = self.host.queue.drain(..n).next_back();
        if let Some(next) = next {
            if self.host.laid.as_ref().map(|t| t.viewing) != Some(next.viewing) {
                self.host.reported.clear();
            }
            self.host.laid = Some(next);
            // The row the list stood at is gone: it goes to its end, a jump.
            let rows = &self.host.laid.as_ref().unwrap().rows;
            let gone = |id: &String| !rows.iter().any(|r| r.id == *id);
            if self.host.anchor.as_ref().is_some_and(gone) {
                return self.jump_to(None);
            }
        }
        self.report();
    }

    /// Lays out one of the snapshots not laid out yet: the host is behind.
    fn lay_out_some(&mut self) {
        if !self.host.queue.is_empty() {
            let n = 1 + self.rng.below(self.host.queue.len());
            self.lay_out_next(n);
        }
    }

    fn jump_to(&mut self, anchor: Option<String>) {
        self.host.anchor = anchor;
        if self.host.visible {
            self.tell(Told::Visible(self.host.handle, false));
            self.tell(Told::Visible(self.host.handle, true));
        }
        self.host.reported.clear();
        self.report();
    }

    fn jump(&mut self) {
        let n = self.host.laid.as_ref().map_or(0, |t| t.rows.len());
        if n > 0 {
            let at = self.rng.below(n);
            let id = self.host.laid.as_ref().map(|t| t.rows[at].id.clone());
            self.jump_to(id.filter(|_| at + 1 < n));
        }
    }

    fn scroll(&mut self, up: bool) {
        let rows = self.host.laid.as_ref().map_or(0, |t| t.rows.len());
        let at = self.bottom();
        let at = if up { at.saturating_sub(1) } else { at + 1 };
        self.host.anchor =
            (at + 1 < rows).then(|| self.host.laid.as_ref().unwrap().rows[at].id.clone());
        self.report();
    }

    fn show(&mut self, visible: bool) {
        if self.host.visible != visible {
            self.host.visible = visible;
            self.host.reported.clear();
            self.tell(Told::Visible(self.host.handle, visible));
            self.report();
        }
    }

    fn ask(&mut self) {
        self.release();
        let (tx, _rx) = oneshot::channel();
        explicit_read(&mut self.actor, 1, false, tx);
        let newest = newest_from_others(&self.actor.ws, RID).unwrap_or(0);
        let announced = self.late.iter().map(ts).max().unwrap_or(0);
        // It holds for the last seen time known here, not one the server has
        // from elsewhere meanwhile.
        self.asked = Some(([newest, newest.max(announced)], self.known_ls()));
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
        // The last reports are on their way while the sync is applied.
        self.held |= self.rng.below(2) == 0;
        if self.held {
            self.live();
            self.settle();
            self.lay_out_some();
        }
        self.synced();
        self.settle();
        self.release();
        self.settle();
        if late {
            self.lay_out_some();
        } else if self.rng.below(2) == 0 {
            self.host.reported.clear();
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
        if self.rng.below(4) == 0 {
            self.swap();
        }
        let name = match self.rng.below(36) {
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
                self.host.reported.clear();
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
            26 | 27 => {
                self.held = true;
                "reports wait"
            }
            28 => {
                let n = self.rng.below(self.told.len() + 1);
                self.hear(n);
                "some reports handled"
            }
            29 | 30 => {
                self.release();
                "reports handled"
            }
            31 | 32 => {
                self.read_elsewhere();
                "read elsewhere"
            }
            33 | 34 => {
                self.delete();
                "deleted"
            }
            35 => {
                self.suspend();
                "suspended"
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
        self.release();
        self.finishing = true;
        // A room marked unread elsewhere is marked with the next message.
        let m = self.next_message("u2");
        self.history.push(m);
        self.number += 1;
        self.swap();
        self.show(false);
        self.swap();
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
        let first = self.host.laid.as_ref().unwrap().rows[0].id.clone();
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
/// published (rooms unread at the end); and `room_filled` starting no new
/// viewing unless a reported range had to go; and a "mark unread" keeping the
/// range or what a mark from here covered, or seen only by a last seen time
/// that went back ([`UNREAD_ELSEWHERE`]); and `reading::judge` without the
/// number of unread messages ([`COUNTED_FIRST`]).
#[test]
fn no_wrong_mark_and_no_room_left_unread() {
    let (_rk, app, listener) = app();
    let _rt = runtime::runtime().unwrap().enter();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    // Its requests go unanswered: the walk answers the marks itself.
    let tls = rocketchat::TlsConfig::new().build().unwrap();
    let rest = RestClient::new(ServerUrl::parse(&url).unwrap(), &tls).unwrap();
    for seed in (1..=SEEDS).chain([UNREAD_ELSEWHERE, COUNTED_FIRST]) {
        let mut w = Walk::new(&app, &rest, seed);
        for _ in 0..80 {
            w.step();
        }
        w.finish();
    }
}
