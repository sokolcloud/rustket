//! What others wrote in a room while a message of the user goes out by itself
//! ([`crate::send_queue`]). The server marks the sender's whole room as read
//! for every message that is no reply (`updateUsersSubscriptions`), also for
//! one that leaves with nobody looking at the room. So the rule:
//!
//! - A room that is unread when such a message goes out is kept unread
//!   ([`SendQueue::keep_unseen`](crate::send_queue::SendQueue::keep_unseen)),
//!   unless it is on screen and its first unread message was seen, or a read
//!   mark sent from here is on its way.
//! - Once the last message of the room that is on its way has its answer, the
//!   server is asked to mark the room unread from the oldest message of
//!   someone else that is later than the last seen time from before
//!   ([`Ask`]): one request, not repeated when it fails.
//! - "Too many requests" is no failure: the room stays kept, without a request
//!   under way, and is asked for anew, from the first unseen message of then,
//!   once the server's wait is over. Until then no such request of the account
//!   leaves, and after it at most `BATCH` in each `PERIOD` while more rooms wait. A
//!   room waits for at most `MAX_WAITING`, and is given up at the answer that
//!   makes `MAX_LIMITED`. After the second it waits for the server's whole
//!   minute: the time named was too short (this device's clock is ahead).
//! - From the send to the end of that request the subscription's reading is
//!   held back ([`Unseen::incoming`]): the room keeps its mark, its numbers and
//!   its last seen time here. At most [`HOLD`] after the server's reading came,
//!   or after the end of such a wait.
//!
//! No request when the person read the room meanwhile:
//! - here: every read mark says so before it goes out
//!   ([`Workspace::reading_here`](crate::Workspace::reading_here)), and when it
//!   failed ([`Workspace::reading_failed`](crate::Workspace::reading_failed));
//! - with a message of their own word in the room, which reads it as always;
//! - on another device: a last seen time from before the message, or a second
//!   one after it and before the next message (the send makes one). What came
//!   after that reading and before a later message of the user is still kept
//!   unread.
//!
//! The first two stop a request that has not left yet (`Word`).
//!
//! Where that cannot be told, no request either: the connection was lost or
//! made anew, the app was suspended, the send has no answer. Not noticed is a
//! reading elsewhere whose change comes after the request went out, and one that
//! the server does not tell of: it has the room as read until the request, and a
//! client sends no read mark for such a room. The room is unread once more then,
//! after a wait for the limit up to `MAX_WAITING` later.
//!
//! A "mark unread" of the person on this device
//! ([`Workspace::marking_unread_here`](crate::Workspace::marking_unread_here))
//! goes after the request under way, and stands over the readings of the
//! messages on their way: the room is kept unread from there. Where it crosses
//! a reading or another mark, the one that the server tells of last stands. One
//! that failed
//! ([`Workspace::marking_unread_failed`](crate::Workspace::marking_unread_failed))
//! changes nothing: a room that waits for the limit is not given up for a mark
//! before that is known.
//!
//! The server leaves the room with `unread: 1` and without its mentions
//! (`setAsUnreadByRoomIdAndUserId`), as after a "mark unread" of the person's.
//! What was left from here is known until the room is read again or the process
//! ends ([`Workspace::left_unread_here`](crate::Workspace::left_unread_here)).

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};

use rocketchat::models::{History, Message, Subscription};
use rocketchat::rest::HistoryOptions;
use rocketchat::{RcDate, RestClient};
use tokio::sync::{Notify, watch};

use crate::reads::RATE_LIMIT_PAUSE;

/// Longest time a subscription's reading is held back.
pub const HOLD: Duration = Duration::from_secs(5);
/// Longest wait for the room's first unread message: marked much later, the
/// room may have been read elsewhere.
const FIND_WAIT: Duration = Duration::from_secs(10);
/// Messages asked for to find it. With more unread ones the server names the
/// first.
const PAGE: u32 = 50;
/// Longest wait after "too many requests", whatever the server names.
const MAX_PAUSE: Duration = Duration::from_secs(60);
/// The server takes ten calls of a route from one address in this time
/// (`API_Enable_Rate_Limiter_Limit_Time_Default`), refused ones included.
const PERIOD: Duration = Duration::from_secs(60);
/// Requests in one [`PERIOD`] after a wait: the rest of the ten is for the
/// marks of the person, which use the same route.
const BATCH: usize = 6;
/// "Too many requests" a room is told before it is given up.
const MAX_LIMITED: u32 = 3;
/// Longest time a room waits because of the limit.
const MAX_WAITING: Duration = Duration::from_secs(180);
/// Readings noted per room; more are not ours.
const MAX_READS: usize = 32;

/// Whether the request that marks a room unread may leave, decided once by
/// whoever is first: the request, or a reading of the room.
#[derive(Debug)]
struct Word {
    /// The last seen time (ms) it leaves; `None`: it does not leave.
    said: OnceLock<Option<i64>>,
    stopped: Notify,
    /// The last seen time (ms) it looks from.
    from: i64,
    /// An earlier request of ours left that one.
    ours: bool,
}

impl Word {
    fn new(from: i64, ours: bool) -> Self {
        Self {
            said: OnceLock::new(),
            stopped: Notify::new(),
            from,
            ours,
        }
    }

    /// Asked right before the request, which leaves the last seen time `at`.
    fn leaves(&self, at: i64) -> bool {
        self.said.set(Some(at)).is_ok()
    }

    /// `true`: no request left, and none will.
    fn stops(&self) -> bool {
        let stops = self.said.set(None).is_ok();
        if stops {
            self.stopped.notify_one();
        }
        stops
    }

    /// The last seen time (ms) the request left, unless a "mark unread" of the
    /// person's was there already. Of one that did not leave (yet): what the
    /// request before it left.
    fn left(&self) -> Option<i64> {
        match self.said.get() {
            Some(Some(at)) => (*at != self.from || self.ours).then_some(*at),
            _ => self.ours.then_some(self.from),
        }
    }
}

/// The request under way of a kept room.
#[derive(Debug, Clone)]
struct Asked {
    number: u64,
    /// Ends with the request.
    end: watch::Receiver<()>,
    /// Gone once its [`Answer`] was heard, or will not come.
    told: Weak<()>,
    word: Arc<Word>,
}

/// A room kept unread.
#[derive(Debug, Clone)]
struct Kept {
    /// The last seen time (ms) from before the sends.
    ls: i64,
    /// The latest one known when the person marked the room unread here: what
    /// is not later is from before that.
    known: i64,
    /// The subscription of that time.
    base: Box<Subscription>,
    /// The server's, held back.
    held: Option<Box<Subscription>>,
    /// When the hold ends.
    until: Option<Instant>,
    /// It ended.
    over: bool,
    /// Read elsewhere: nothing is held back any more.
    read: bool,
    /// The last seen times (ms) after `ls` that the server told of, as they
    /// came.
    reads: Vec<i64>,
    /// The last seen times (ms) that the "mark unread" sent from here leave, each
    /// with how many of `reads` were told when it was sent (`usize::MAX`: the
    /// room was unread from an earlier message then).
    marked: Vec<(usize, i64)>,
    /// The times (ms) of what was done here before those and may be told only
    /// now, one of `reads` each: messages sent, a read mark (0).
    earlier: Vec<i64>,
    /// The times (ms) of the messages that went out since, by the server.
    sends: Vec<i64>,
    /// The messages on their way: the stream may bring one before its answer,
    /// and the next goes out then.
    going: Vec<String>,
    ask: Option<Asked>,
    /// How many of its requests were too many for the server.
    limited: u32,
    /// Since when it waits because of that, for its own or another room's.
    waits: Option<Instant>,
}

impl Kept {
    /// Its request may leave as soon as the server takes one.
    fn is_due(&self) -> bool {
        self.going.is_empty() && self.ask.is_none()
    }

    /// No request before `until`: the hold is longer by that. `false`: it
    /// would wait for too long.
    fn wait(&mut self, until: Instant, now: Instant) -> bool {
        let since = *self.waits.get_or_insert(now);
        if self.limited >= MAX_LIMITED || until > since + MAX_WAITING {
            return false;
        }
        if !self.over {
            self.until = Some(until + HOLD);
        }
        true
    }

    /// Marked unread, which leaves the last seen time `ls`: what was told before
    /// is over, with the messages it read the room for.
    fn restart(&mut self, ls: i64) {
        self.ls = ls;
        let known = self.reads.drain(..).fold(self.known, i64::max);
        self.known = known;
        self.sends.retain(|at| *at > known);
        self.earlier.retain(|at| *at > known);
        self.marked.retain(|(_, at)| *at != ls);
        for (told, _) in self.marked.iter_mut().filter(|(n, _)| *n < usize::MAX) {
            *told = 0;
        }
    }

    /// The last seen time from which on the room is to be unread again. `None`:
    /// no message read the room after that.
    fn from(&self) -> Option<i64> {
        let (from, since, _) = self.unexplained();
        (self.reads.len() < MAX_READS && since < self.sends.len()).then_some(from)
    }

    /// The last seen time of the last reading or "mark unread" that no message
    /// sent from here explains (one each, not before it), else the one from
    /// before the sends; how many messages went out before it; and whether it is
    /// a "mark unread" of this device.
    fn unexplained(&self) -> (i64, usize, bool) {
        let (mut from, mut since, mut sent) = (self.ls, 0, 0);
        // Which of `marked` it is.
        let mut by = (self.marked.iter()).position(|(told, at)| *told == 0 && *at == self.ls);
        let mut earlier = self.earlier.clone();
        // The reading of a message on its way may be told before its answer.
        let mut going = self.going.len();
        for n in 0..=self.reads.len() {
            for (i, (told, at)) in self.marked.iter().enumerate() {
                if *told == n && *at < from {
                    (from, since, by) = (*at, sent, Some(i));
                }
            }
            let Some(r) = self.reads.get(n) else { break };
            let before = self.sends.iter().filter(|s| *s <= r).count();
            if before > sent {
                sent = before;
            } else if let Some(n) = earlier.iter().position(|e| e <= r) {
                earlier.remove(n);
            } else if before == self.sends.len() && going > 0 {
                going -= 1;
            } else {
                let mark = self.marked.iter().rposition(|(_, at)| at == r);
                // One marked from here is unread from an earlier message still, or
                // from the one that was marked after it.
                if mark.is_none() || *r < from && by <= mark {
                    (from, since, by) = (*r, sent, mark);
                }
            }
        }
        (from, since, by.is_some())
    }
}

/// A "mark unread" on its way.
#[derive(Debug, Clone, Copy)]
struct MarkedUnread {
    /// The last seen time (ms) it leaves.
    at: i64,
    since: Instant,
    /// A read mark went out before it that the server had not told of.
    read: bool,
    /// Else the room was unread from an earlier message, and the server does
    /// nothing.
    lowers: bool,
}

/// The rooms kept unread, of one connection.
#[derive(Debug, Clone, Default)]
pub struct Unseen {
    rooms: HashMap<String, Kept>,
    /// Rooms a read mark was sent for that the server has not told of, with the
    /// last seen time (ms) it was sent at.
    marked: HashMap<String, i64>,
    /// Rooms a "mark unread" was sent for that the server has not told of.
    unread: HashMap<String, MarkedUnread>,
    /// The times (ms) of messages sent from here into rooms not kept, whose
    /// readings the server has not told of, and when they were answered. After
    /// [`HOLD`] it does not any more.
    sent: HashMap<String, Vec<(i64, Instant)>>,
    /// The messages on their way, by room, kept unread or not.
    going: HashMap<String, Vec<String>>,
    /// The latest last seen time (ms) the server told of, by room.
    latest: HashMap<String, i64>,
    /// The last request of each room ([`Self::left_here`]).
    words: HashMap<String, Arc<Word>>,
    /// The server had too many requests: none leaves before this time.
    quiet: Option<Instant>,
    connection: u64,
    next: u64,
}

/// The last seen time (ms); of a room that was never opened, when it was joined.
pub(crate) fn seen_at(sub: &Subscription) -> Option<i64> {
    sub.ls.or(sub.ts).map(|d| d.timestamp_millis())
}

/// What a room's subscription is once its hold ended.
type Released = Option<Subscription>;

impl Unseen {
    /// Message `id` goes out by itself into a room, kept unread or not.
    pub(crate) fn leaving(&mut self, rid: &str, id: &str) {
        let going = self.going.entry(rid.to_owned()).or_default();
        if !going.iter().any(|g| g == id) {
            going.push(id.to_owned());
        }
    }

    /// Message `id` goes out by itself into the room of `sub`.
    pub(crate) fn sending(&mut self, sub: &Subscription, id: &str) {
        self.leaving(&sub.rid, id);
        let Some(ls) = seen_at(sub) else { return };
        // Its request ended without a word. A send always has one
        // (`Self::sent`), however late.
        let lost = |k: &Kept| {
            let ended = |a: &Asked| a.told.strong_count() == 0;
            k.over && k.ask.as_ref().is_some_and(ended)
        };
        if self.rooms.get(&sub.rid).is_some_and(lost) {
            self.rooms.remove(&sub.rid);
        }
        if let Some(k) = self.rooms.get_mut(&sub.rid) {
            if let Some(ask) = k.ask.take() {
                ask.word.stops();
                let told = self.latest.get(&sub.rid).copied().unwrap_or(ls);
                // Read elsewhere or marked unread here since it was asked.
                k.ls = k.unexplained().0;
                k.earlier.append(&mut k.sends);
                k.earlier.retain(|at| *at > told);
                // Told again with the next change, it is no reading of its own.
                k.known = k.known.max(told);
                // A "mark unread" sent since it was asked may be told only now.
                k.marked.retain(|(_, at)| !k.reads.contains(at));
                for (n, _) in &mut k.marked {
                    *n = usize::MAX;
                }
                k.reads.clear();
            }
            // One request after the last.
            k.going.push(id.to_owned());
            return;
        }
        let late = |(_, since): &&(i64, Instant)| since.elapsed() < HOLD;
        let sent = self.sent.get(&sub.rid).into_iter().flatten().filter(late);
        let mut earlier: Vec<i64> = sent.map(|(at, _)| *at).collect();
        let unread = self.unread.get(&sub.rid);
        let unread = unread.filter(|m| m.since.elapsed() < FIND_WAIT);
        let mut base = Box::new(sub.clone());
        if let Some(m) = unread.filter(|m| m.lowers) {
            let at = if m.read { m.at } else { ls.min(m.at) };
            earlier.extend(m.read.then_some(0));
            (base.ls, base.alert) = (RcDate::from_millis(at), true);
        } else if !(sub.alert || sub.unread > 0) || self.marked.get(&sub.rid) >= Some(&ls) {
            return;
        }
        let kept = Kept {
            ls: seen_at(&base).unwrap_or(ls),
            known: ls,
            base,
            held: None,
            until: None,
            over: false,
            read: false,
            reads: Vec::new(),
            marked: (unread.iter())
                .map(|m| (if m.lowers { 0 } else { usize::MAX }, m.at))
                .collect(),
            earlier,
            sends: Vec::new(),
            going: self.going.get(&sub.rid).cloned().unwrap_or_default(),
            ask: None,
            limited: 0,
            waits: None,
        };
        self.rooms.insert(sub.rid.clone(), kept);
    }

    /// The send of message `id` ended: the server has it since `at` (ms), or
    /// not that anybody knows. The room's last seen time is `ls` now.
    pub(crate) fn sent(&mut self, rid: &str, id: &str, at: Option<i64>, ls: Option<i64>) {
        if let Some(going) = self.going.get_mut(rid) {
            going.retain(|g| g != id);
            if going.is_empty() {
                self.going.remove(rid);
            }
        }
        let Some(k) = self.rooms.get_mut(rid) else {
            if let Some(at) = at.filter(|at| ls < Some(*at)) {
                self.note_sent(rid, at);
            }
            return;
        };
        let Some(n) = k.going.iter().position(|g| g == id) else {
            return;
        };
        k.going.remove(n);
        // One that was there before read nothing now.
        k.sends.extend(at.filter(|at| *at > k.ls.max(k.known)));
    }

    /// The server tells of `sub`. Where the person read the room since a request
    /// of ours, a "mark unread" from the same message is theirs: what the request
    /// left is forgotten.
    pub(crate) fn told(&mut self, sub: &Subscription) {
        let (Some(left), Some(ls)) = (self.left_here(&sub.rid), seen_at(sub)) else {
            return;
        };
        let read = if let Some(k) = self.rooms.get(&sub.rid) {
            let now = |a: &Asked| a.word.said.get() == Some(&Some(ls));
            ls == left && k.unexplained().0 > left && !k.ask.as_ref().is_some_and(now)
        } else {
            // The reading of a message from here may be told only now.
            let sent = self.sent.get(&sub.rid);
            ls > left && !sent.is_some_and(|s| s.iter().any(|(at, _)| *at <= ls))
        };
        if read {
            self.words.remove(&sub.rid);
        }
    }

    /// The server's subscription of a kept room: what is shown of it.
    pub(crate) fn incoming(&mut self, sub: Subscription) -> Subscription {
        let told = |m: &MarkedUnread| seen_at(&sub) == Some(m.at);
        if self.unread.get(&sub.rid).is_some_and(told) {
            self.unread.remove(&sub.rid);
        }
        if let Some(ls) = seen_at(&sub) {
            let latest = self.latest.entry(sub.rid.clone()).or_insert(ls);
            *latest = ls.max(*latest);
        }
        let own = |s: &Vec<(i64, Instant)>| s.iter().any(|(at, _)| Some(*at) <= seen_at(&sub));
        let own = self.sent.get(&sub.rid).is_some_and(own);
        if let (Some(m), Some(ls)) = (self.marked.get_mut(&sub.rid), seen_at(&sub))
            && ls > *m
        {
            if own {
                // The reading of a message; that of the mark comes after it.
                *m = ls;
            } else {
                self.marked.remove(&sub.rid);
            }
        }
        if let Some(sent) = self.sent.get_mut(&sub.rid) {
            sent.retain(|(at, since)| Some(*at) > seen_at(&sub) && since.elapsed() < HOLD);
            if sent.is_empty() {
                self.sent.remove(&sub.rid);
            }
        }
        let Some(k) = self.rooms.get_mut(&sub.rid) else {
            return sub;
        };
        let Some(ls) = seen_at(&sub) else { return sub };
        if let Some(h) = &mut k.held
            && h.updated_at.is_some()
            && h.updated_at == sub.updated_at
            && seen_at(&k.base) == Some(ls)
        {
            // What is shown, changed on this device: the server said nothing.
            **h = Subscription {
                ls: h.ls,
                alert: h.alert,
                unread: h.unread,
                user_mentions: h.user_mentions,
                group_mentions: h.group_mentions,
                ..sub.clone()
            };
            return sub;
        }
        let marked = k.marked.iter().any(|(_, at)| *at == ls);
        if ls <= k.known && !marked && k.reads.is_empty() && k.earlier.contains(&0) {
            // From before the read mark.
            return sub;
        }
        let own = k.earlier.iter().position(|at| *at > 0 && *at <= ls);
        if let Some(n) = own.filter(|_| ls <= k.ls && !marked && k.reads.is_empty()) {
            // A message from before the "mark unread" that the room is kept from.
            k.earlier.remove(n);
            k.known = ls.max(k.known);
            return sub;
        }
        if ls <= k.ls {
            // Not read, or marked unread from an earlier message elsewhere.
            k.restart(ls);
            *k.base = sub.clone();
            k.held = None;
            return sub;
        }
        if ls > k.known && k.reads.last() != Some(&ls) && k.reads.len() < MAX_READS {
            k.reads.push(ls);
        }
        if k.over || k.read {
            return sub;
        }
        let shown = Subscription {
            ls: k.base.ls,
            alert: k.base.alert || sub.alert,
            unread: k.base.unread.max(sub.unread),
            user_mentions: k.base.user_mentions.max(sub.user_mentions),
            group_mentions: k.base.group_mentions.max(sub.group_mentions),
            ..sub.clone()
        };
        k.held = Some(Box::new(sub));
        k.until.get_or_insert_with(|| Instant::now() + HOLD);
        shown
    }

    /// A message of `at` (ms) went out: its reading may be told only later.
    fn note_sent(&mut self, rid: &str, at: i64) {
        if self.latest.get(rid).is_none_or(|told| *told < at) {
            let sent = self.sent.entry(rid.to_owned()).or_default();
            sent.push((at, Instant::now()));
        }
    }

    /// The room is not kept any more, and its request does not leave if it has
    /// not yet.
    pub(crate) fn drop_room(&mut self, rid: &str) -> Released {
        if let Some(ask) = self.rooms.get(rid).and_then(|k| k.ask.as_ref()) {
            ask.word.stops();
        }
        self.take_room(rid)
    }

    /// The room is not kept any more; its request goes on.
    pub(crate) fn take_room(&mut self, rid: &str) -> Released {
        let k = self.rooms.remove(rid)?;
        if (self.left_here(rid)).is_some_and(|left| k.unexplained().0 > left) {
            // Read elsewhere since (`Self::told`).
            self.words.remove(rid);
        }
        for at in k.sends {
            self.note_sent(rid, at);
        }
        k.held.map(|s| *s)
    }

    /// A read mark of the room, whose last seen time is `ls`, goes out.
    pub(crate) fn note_marked(&mut self, rid: &str, ls: Option<i64>) {
        self.unread.remove(rid);
        if let Some(ls) = ls {
            self.marked.insert(rid.to_owned(), ls);
        }
    }

    /// The read mark of the room failed, as far as is known.
    pub(crate) fn mark_failed(&mut self, rid: &str) {
        self.marked.remove(rid);
    }

    /// The last seen time (ms) that a request of ours left in the room, where a
    /// "mark unread" of the person's leaves the same.
    pub(crate) fn left_here(&self, rid: &str) -> Option<i64> {
        self.words.get(rid)?.left()
    }

    /// The last seen time (ms) from which on the room is kept unread.
    pub(crate) fn kept_from(&self, rid: &str) -> Option<i64> {
        self.rooms.get(rid).map(|k| k.unexplained().0)
    }

    /// The person marks the room unread, which leaves the last seen time `at`
    /// (ms); `None`: the server chooses it. The room's is `ls` now.
    pub(crate) fn note_unread(&mut self, rid: &str, ls: Option<i64>, at: Option<i64>) {
        self.words.remove(rid);
        let read = self.marked.remove(rid);
        let before = self.unread.remove(rid);
        let read = before.is_some_and(|m| m.read) || read.is_some() && read >= ls;
        let going = self.going.contains_key(rid);
        if let Some(at) = at {
            let m = MarkedUnread {
                at,
                since: Instant::now(),
                read,
                lowers: ls > Some(at) || read || going || self.sent.contains_key(rid),
            };
            self.unread.insert(rid.to_owned(), m);
        }
    }

    /// The person marks the room unread from a message of `ts` (ms) while one is
    /// on its way, or before the room's own request has its answer: a message
    /// reads the room maybe after it, and the request may be one too many. So
    /// the room is kept from there, if it is not unread from an earlier one
    /// already. `false`: it is not kept.
    pub(crate) fn keep_from(&mut self, rid: &str, ts: i64) -> bool {
        let Some(k) = self.rooms.get_mut(rid) else {
            return false;
        };
        if k.marked.len() < MAX_READS {
            k.marked.push((k.reads.len(), ts - 1));
        }
        true
    }

    /// The "mark unread" from a message of `ts` (ms) failed.
    pub(crate) fn unread_failed(&mut self, rid: &str, ts: i64) {
        let at = ts - 1;
        if self.unread.get(rid).is_some_and(|m| m.at == at) {
            self.unread.remove(rid);
        }
        if let Some(k) = self.rooms.get_mut(rid)
            && let Some(n) = k.marked.iter().rposition(|(_, m)| *m == at)
        {
            k.marked.remove(n);
        }
    }

    /// Until when the kept room `rid`, which waits because of the limit, is not
    /// given up for a "mark unread" of the person's: that may be one too many
    /// as well.
    fn marks_until(&self, rid: &str, k: &Kept) -> Option<Instant> {
        let sent = self.unread.get(rid)?.since;
        let gives_up = k.is_due() && k.from().is_none() && k.unexplained().2;
        (k.waits.is_some() && gives_up).then(|| sent + FIND_WAIT)
    }

    /// The person marked the room of `sub` unread: it is kept from there over a
    /// message on its way, also when it was read till then.
    pub(crate) fn keep_going(&mut self, sub: &Subscription) {
        if self.unread.contains_key(&sub.rid)
            && !self.rooms.contains_key(&sub.rid)
            && let Some(id) = self.going.get(&sub.rid).and_then(|g| g.last().cloned())
        {
            self.sending(sub, &id);
        }
    }

    /// The end of the request under way for `rid`.
    pub(crate) fn asking(&self, rid: &str) -> Option<watch::Receiver<()>> {
        let ask = self.rooms.get(rid)?.ask.as_ref()?;
        ask.end.has_changed().is_ok().then(|| ask.end.clone())
    }

    /// The room is read here: the end of its request if that has left already;
    /// else it does not leave.
    pub(crate) fn stop_asking(&self, rid: &str) -> Option<watch::Receiver<()>> {
        let ask = self.rooms.get(rid)?.ask.as_ref()?;
        if ask.word.stops() {
            return None;
        }
        self.asking(rid)
    }

    /// A message that goes by itself waits for the answer of the request, which
    /// its reading would undo; no longer than the hold.
    pub(crate) fn holds_sends(&self, rid: &str) -> bool {
        (self.rooms.get(rid)).is_some_and(|k| k.ask.is_some() && !k.over)
    }

    /// The rooms kept unread, with the messages on their way from here.
    pub(crate) fn rooms(&self) -> impl Iterator<Item = (&str, &[String])> {
        (self.rooms.iter()).map(|(rid, k)| (rid.as_str(), &k.going[..]))
    }

    /// `true` once per connection: nothing of an earlier one can be told apart.
    pub(crate) fn other_connection(&mut self, connection: u64) -> bool {
        let other = std::mem::replace(&mut self.connection, connection) != connection;
        if other {
            self.marked.clear();
            self.unread.clear();
            self.sent.clear();
            self.latest.clear();
            self.going.clear();
        }
        other
    }

    /// The rooms whose last message has its answer: the request for each, or
    /// what to show of one that needs none. While the server has too many
    /// requests there is none, after it a few.
    pub(crate) fn due(&mut self, me: &str, now: Instant) -> (Vec<Ask>, Vec<Subscription>) {
        let (mut asks, mut released) = (Vec::new(), Vec::new());
        let mut rids: Vec<(bool, Option<Instant>, String)> = (self.rooms.iter())
            .filter(|(_, k)| k.is_due())
            .map(|(rid, k)| (k.waits.is_none(), k.waits, rid.clone()))
            .collect();
        // Those that wait longest first.
        rids.sort_unstable();
        let mut places = match self.quiet {
            None => usize::MAX,
            Some(until) if until > now => 0,
            Some(_) => {
                self.quiet = None;
                BATCH
            }
        };
        for (_, _, rid) in rids {
            let marks = (self.rooms.get(&rid)).and_then(|k| self.marks_until(&rid, k));
            if marks.is_some_and(|until| until > now) {
                continue;
            }
            let Some(k) = self.rooms.get_mut(&rid) else {
                continue;
            };
            let Some(from) = k.from() else {
                if !k.unexplained().2 {
                    // Read after it.
                    self.unread.remove(&rid);
                }
                released.extend(self.drop_room(&rid));
                continue;
            };
            let Some(ls) = RcDate::from_millis(from) else {
                continue;
            };
            if from != k.ls {
                // Read elsewhere: maybe nothing is unread any more.
                k.read = true;
                released.extend(k.held.take().map(|s| *s));
            }
            if places == 0 {
                let until = *self.quiet.get_or_insert(now + PERIOD);
                if !k.wait(until, now) {
                    released.extend(self.drop_room(&rid));
                }
                continue;
            }
            places -= 1;
            k.ls = from;
            if let Some(m) = self.unread.get_mut(&rid) {
                // The request speaks for it.
                m.lowers = false;
            }
            self.next += 1;
            let (end, ended) = watch::channel(());
            let told = Arc::new(());
            let ours = self.words.get(&rid).and_then(|w| w.left()) == Some(from);
            let word = Arc::new(Word::new(from, ours));
            k.ask = Some(Asked {
                number: self.next,
                end: ended,
                told: Arc::downgrade(&told),
                word: word.clone(),
            });
            self.words.insert(rid.clone(), word.clone());
            k.until.get_or_insert_with(|| now + HOLD);
            asks.push(Ask {
                rid,
                ls,
                me: me.to_owned(),
                number: self.next,
                word,
                told,
                end,
            });
        }
        (asks, released)
    }

    /// The request ended: what to show of the room.
    pub(crate) fn answered(&mut self, a: Answer) -> Released {
        let mine = |k: &Kept| k.ask.as_ref().is_some_and(|ask| ask.number == a.number);
        let mine = self.rooms.get(&a.rid).is_some_and(mine);
        if let Marked::Limited(pause) = a.marked {
            let again = self.rooms.get(&a.rid).is_some_and(|k| k.limited > 0);
            self.limited(&a, if again { MAX_PAUSE } else { pause });
            if mine && self.waits(&a.rid) {
                return None;
            }
        }
        if !mine {
            return None;
        }
        let held = self.drop_room(&a.rid);
        if matches!(a.marked, Marked::Yes(Some(_))) {
            // It is later than their readings: those are not told any more.
            self.sent.remove(&a.rid);
        }
        match a.marked {
            Marked::No | Marked::Limited(_) => held,
            // The stream brings the server's record, if it has not yet.
            Marked::Yes(None) => held.filter(|s| s.alert || s.unread > 0),
            Marked::Yes(Some(sub)) => {
                let newer = |h: &Subscription| h.updated_at > sub.updated_at;
                Some(held.filter(newer).unwrap_or(*sub))
            }
        }
    }

    /// The server had too many requests at that of `a`, which left nothing, and
    /// takes none for `pause`.
    fn limited(&mut self, a: &Answer, pause: Duration) {
        self.quiet = self.quiet.max(Some(Instant::now() + pause));
        let asked = self.words.get(&a.rid);
        if asked.is_some_and(|w| Arc::ptr_eq(w, &a.word)) {
            // What the one before it left still holds.
            let word = Arc::new(Word::new(a.word.from, a.word.ours));
            self.words.insert(a.rid.clone(), word);
        }
    }

    /// The request of the kept room `rid` was one too many: whether it waits for
    /// another.
    fn waits(&mut self, rid: &str) -> bool {
        let (Some(k), Some(until)) = (self.rooms.get_mut(rid), self.quiet) else {
            return false;
        };
        k.ask = None;
        k.limited += 1;
        k.wait(until, Instant::now())
    }

    /// When the next hold ends, or the wait of a room for its request or for the
    /// answer to a "mark unread".
    pub(crate) fn until(&self) -> Option<Instant> {
        let held = self.rooms.values().filter(|k| !k.over);
        let waits = self.rooms.values().any(Kept::is_due);
        let asks = self.quiet.filter(|_| waits);
        let marks = (self.rooms.iter()).filter_map(|(rid, k)| self.marks_until(rid, k));
        held.filter_map(|k| k.until).chain(asks).chain(marks).min()
    }

    /// The holds that ended: what to show of their rooms.
    pub(crate) fn expire(&mut self, now: Instant) -> Vec<Subscription> {
        let mut released = Vec::new();
        for k in self.rooms.values_mut() {
            if !k.over && k.until.is_some_and(|at| at <= now) {
                k.over = true;
                released.extend(k.held.take().map(|s| *s));
            }
        }
        released
    }
}

/// The request that marks a room unread again. A read mark of the room stops it,
/// or waits for its end once it has left.
#[derive(Debug)]
pub struct Ask {
    rid: String,
    ls: RcDate,
    me: String,
    number: u64,
    word: Arc<Word>,
    told: Arc<()>,
    end: watch::Sender<()>,
}

/// Waits for the end of the request that marks a room unread again
/// ([`Workspace::reading_here`](crate::Workspace::reading_here)).
pub async fn over(end: Option<watch::Receiver<()>>) {
    if let Some(mut end) = end {
        while end.changed().await.is_ok() {}
    }
}

#[derive(Debug, Clone)]
enum Marked {
    No,
    /// Too many requests: none for that long.
    Limited(Duration),
    /// With the subscription as the server has it since.
    Yes(Option<Box<Subscription>>),
}

/// What became of an [`Ask`].
#[derive(Debug, Clone)]
pub struct Answer {
    rid: String,
    number: u64,
    marked: Marked,
    word: Arc<Word>,
    _told: Arc<()>,
}

fn refused(e: &rocketchat::Error) -> Marked {
    let rocketchat::Error::RateLimited { retry_after, .. } = e else {
        return Marked::No;
    };
    // None left by this device's clock: the two clocks differ.
    let named = retry_after.filter(|d| !d.is_zero());
    let pause = named.unwrap_or(RATE_LIMIT_PAUSE);
    Marked::Limited(pause.clamp(Duration::from_secs(1), MAX_PAUSE))
}

impl Ask {
    pub fn rid(&self) -> &str {
        &self.rid
    }

    /// Finds the first unread message and marks the room unread from it, unless
    /// the room is read here before that leaves.
    pub async fn run(self, rest: RestClient) -> Answer {
        let stopped = async {
            self.word.stopped.notified().await;
            Ok(false)
        };
        let marked = tokio::select! {
            biased;
            r = stopped => r,
            r = self.mark(&rest) => r,
        };
        drop(self.end);
        let marked = match marked {
            Ok(true) => {
                let sub = rest.subscriptions_get_one(&self.rid).await.ok();
                Marked::Yes(sub.filter(|s| s.rid == self.rid).map(Box::new))
            }
            Ok(false) => Marked::No,
            Err(e) => {
                tracing::debug!(rid = self.rid, error = %e, "the room could not be kept unread");
                refused(&e)
            }
        };
        Answer {
            rid: self.rid,
            number: self.number,
            marked,
            word: self.word,
            _told: self.told,
        }
    }

    async fn mark(&self, rest: &RestClient) -> rocketchat::Result<bool> {
        let opts = HistoryOptions {
            limit: PAGE,
            last_seen: Some(self.ls),
            ..HistoryOptions::default()
        };
        let page = tokio::time::timeout(FIND_WAIT, rest.load_history_with(&self.rid, &opts))
            .await
            .unwrap_or(Err(rocketchat::Error::Timeout("rooms.history")))?;
        let Some((id, at)) = first_unseen(&page, self.ls, &self.me) else {
            return Ok(false);
        };
        // The server leaves the last seen time before that message.
        if !self.word.leaves(at - 1) {
            return Ok(false);
        }
        rest.subscriptions_unread(&self.rid, Some(id)).await?;
        Ok(true)
    }
}

/// System messages that the server marks the room unread for, for everybody but
/// their sender (`updateUsersSubscriptions`). From Rocket.Chat 8.9.1: every type
/// of `IMessage`'s list was looked up where the server makes it. These go
/// through `sendMessage` (a conference call), `saveSystemMessageAndNotifyUser`
/// (omnichannel: a chat's start, transfer and closing) or are handed to
/// `afterSaveMessageAsync` (a discussion somebody starts; the pointer to a
/// conference's own discussion is only saved, and cannot be told from it).
/// All others are made with `saveSystemMessage` alone, which marks nothing
/// (joins, roles, topics, pins, holds and priorities of omnichannel chats), are
/// not made any more, or are no system message (`e2e`). `rm` is what a deleted
/// message becomes. A pin that the Slack bridge copies goes through
/// `sendMessage` and counts as a pin here.
const NOTIFYING: [&str; 5] = [
    "videoconf",
    "discussion-created",
    "livechat-started",
    "livechat_transfer_history",
    "livechat-close",
];

/// Whether `m` may have marked its room unread for everybody but its sender.
pub fn marks_unread(m: &Message) -> bool {
    !m.is_system() || m.t.as_deref().is_some_and(|t| NOTIFYING.contains(&t))
}

/// The id and the time (ms) of the oldest message later than `ls` that may have
/// marked the room unread for `me`. One older than the page the server names
/// only by the first: when that is the user's own, the page's oldest; when it is
/// a system message of someone else, that one if the page has another.
fn first_unseen<'a>(page: &'a History, ls: RcDate, me: &str) -> Option<(&'a str, i64)> {
    let theirs = |m: &&Message| m.u.id != me && m.hidden != Some(true) && m.ts > Some(ls);
    let first = page.first_unread.as_deref().filter(theirs);
    let all = first.into_iter().chain(&page.messages);
    let oldest = all
        .filter(theirs)
        .filter(|m| marks_unread(m))
        .min_by_key(|m| m.ts)?;
    let oldest_there = page.messages.iter().filter_map(|m| m.ts).min();
    let before = first.filter(|m| m.ts < oldest_there);
    let m = before.unwrap_or(oldest);
    Some((m.id.as_str(), m.ts?.timestamp_millis()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
