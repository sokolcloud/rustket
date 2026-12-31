//! Read marks queued and paced for the server's rate limits, one request at
//! a time per account. DDP `readMessages` / `readThreads` are limited per
//! connection and method (10 / 10 s by default); REST `subscriptions.read`
//! per IP and route (10 / 60 s), so REST is only the fallback: without a
//! live DDP connection, or on a server without the methods.
//!
//! The queue is pure: the app sends what [`ReadQueue::next`] hands out and
//! reports the result with [`ReadQueue::finish`]. Callers tag requests with
//! an origin `O` and get it back in [`Done`].
//!
//! The read-state rules the app applies before queueing: [`newest_from_others`],
//! [`mark_clears`], [`MarkedUpto`], [`counted_since`], [`room_read_due`],
//! [`newest_reply_from_others`] and [`thread_read_due`].

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::Workspace;
use crate::unseen::marks_unread;

/// Time between two DDP read marks (under 10 per 10 s).
pub const DDP_INTERVAL: Duration = Duration::from_millis(1200);
/// Time between two REST read marks (under 10 per 60 s).
pub const REST_INTERVAL: Duration = Duration::from_secs(7);
/// Pause after a rate-limit answer without a reset time.
pub const RATE_LIMIT_PAUSE: Duration = Duration::from_secs(10);
/// Longest pause the queue accepts from the server.
pub const MAX_PAUSE: Duration = Duration::from_secs(300);
/// Attempts per request (rate limits and network errors) before it fails.
pub const MAX_TRIES: u32 = 3;
/// First wait after a network error (doubled per attempt).
const TRANSIENT_PAUSE: Duration = Duration::from_secs(5);

/// One read mark.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ReadReq {
    /// Room `rid`; `threads`: its unread threads too.
    Room { rid: String, threads: bool },
    /// Thread `tmid` of room `rid`.
    Thread { rid: String, tmid: String },
}

impl ReadReq {
    pub fn rid(&self) -> &str {
        match self {
            ReadReq::Room { rid, .. } | ReadReq::Thread { rid, .. } => rid,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Ddp,
    Rest,
}

impl Transport {
    pub fn interval(self) -> Duration {
        match self {
            Transport::Ddp => DDP_INTERVAL,
            Transport::Rest => REST_INTERVAL,
        }
    }
}

/// How a sent request ended, as far as the queue cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    /// Retry after the server's reset time (or [`RATE_LIMIT_PAUSE`]).
    RateLimited(Option<Duration>),
    /// The server has no such DDP method: use REST from now on.
    MethodMissing,
    /// Network error or timeout: retried with back-off.
    Transient,
    Failed,
}

impl Outcome {
    pub fn of(r: &Result<(), rocketchat::Error>) -> Self {
        match r {
            Ok(()) => Outcome::Ok,
            Err(e) => Self::from_error(e),
        }
    }

    pub fn from_error(e: &rocketchat::Error) -> Self {
        use rocketchat::Error;
        match e {
            Error::RateLimited { retry_after, .. } => Outcome::RateLimited(*retry_after),
            e if e.is_method_not_found() => Outcome::MethodMissing,
            e if e.is_transient() => Outcome::Transient,
            // E.g. the DDP connection dropped before the result arrived.
            Error::Http(_) | Error::Io(_) => Outcome::Transient,
            _ => Outcome::Failed,
        }
    }
}

/// A queued request and everyone waiting for it.
#[derive(Debug, Clone, PartialEq)]
pub struct Item<O> {
    pub req: ReadReq,
    pub origins: Vec<O>,
    tries: u32,
}

/// Identifies the request in flight; a stale [`ReadQueue::finish`] is ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ticket(u64);

/// What to do now.
#[derive(Debug, Clone, PartialEq)]
pub enum Next {
    /// Nothing to send (empty, a request in flight, or a timer is pending).
    Idle,
    /// Call [`ReadQueue::wake`] after this long, then [`ReadQueue::next`].
    Wait(Duration),
    /// Send `req` over `via`, then call [`ReadQueue::finish`] with `ticket`.
    Send {
        req: ReadReq,
        via: Transport,
        ticket: Ticket,
    },
}

/// A request that ended (sent, or given up).
#[derive(Debug, Clone, PartialEq)]
pub struct Done<O> {
    pub req: ReadReq,
    pub origins: Vec<O>,
    pub ok: bool,
}

#[derive(Debug)]
pub struct ReadQueue<O> {
    queue: VecDeque<Item<O>>,
    in_flight: Option<(Item<O>, Transport, Ticket)>,
    next_ticket: u64,
    not_before: Option<Instant>,
    /// A [`Next::Wait`] was handed out and not woken yet.
    waiting: bool,
    /// The server lacks the DDP methods: REST only.
    rest_only: bool,
}

impl<O> Default for ReadQueue<O> {
    fn default() -> Self {
        Self {
            queue: VecDeque::new(),
            in_flight: None,
            next_ticket: 0,
            not_before: None,
            waiting: false,
            rest_only: false,
        }
    }
}

impl<O: Clone + PartialEq> ReadQueue<O> {
    /// Queues `req` for `origin`. A request for the same room or thread
    /// already waiting takes the origin instead (a room read with threads
    /// covers one without).
    pub fn push(&mut self, req: ReadReq, origin: O) {
        for item in &mut self.queue {
            let merged = match (&mut item.req, &req) {
                (a, b) if a == b => true,
                (
                    ReadReq::Room { rid: a, threads },
                    ReadReq::Room {
                        rid: b,
                        threads: more,
                    },
                ) if a == b => {
                    *threads |= *more;
                    true
                }
                _ => false,
            };
            if merged {
                if !item.origins.contains(&origin) {
                    item.origins.push(origin);
                }
                return;
            }
        }
        self.queue.push_back(Item {
            req,
            origins: vec![origin],
            tries: 0,
        });
    }

    /// The next step; `ddp_up`: the session's DDP connection is live.
    pub fn next(&mut self, now: Instant, ddp_up: bool) -> Next {
        if self.in_flight.is_some() || self.waiting || self.queue.is_empty() {
            return Next::Idle;
        }
        if let Some(at) = self.not_before.filter(|at| *at > now) {
            self.waiting = true;
            return Next::Wait(at - now);
        }
        let Some(item) = self.queue.pop_front() else {
            return Next::Idle;
        };
        let via = if ddp_up && !self.rest_only {
            Transport::Ddp
        } else {
            Transport::Rest
        };
        self.next_ticket += 1;
        let ticket = Ticket(self.next_ticket);
        self.not_before = Some(now + via.interval());
        let req = item.req.clone();
        self.in_flight = Some((item, via, ticket));
        Next::Send { req, via, ticket }
    }

    /// The timer of a [`Next::Wait`] fired.
    pub fn wake(&mut self) {
        self.waiting = false;
    }

    /// The request of `ticket` ended with `outcome`. Returns it when it is
    /// done for good (a retry puts it back at the front).
    pub fn finish(&mut self, ticket: Ticket, outcome: Outcome, now: Instant) -> Option<Done<O>> {
        if self.in_flight.as_ref().is_none_or(|(_, _, t)| *t != ticket) {
            return None;
        }
        let (mut item, via, _) = self.in_flight.take()?;
        let pause = match outcome {
            Outcome::Ok => return Some(done(item, true)),
            Outcome::Failed => return Some(done(item, false)),
            Outcome::MethodMissing if via == Transport::Ddp => {
                self.rest_only = true;
                self.not_before = Some(now);
                self.queue.push_front(item);
                return None;
            }
            Outcome::MethodMissing => return Some(done(item, false)),
            Outcome::RateLimited(d) => d
                .unwrap_or(RATE_LIMIT_PAUSE)
                .clamp(Duration::from_secs(1), MAX_PAUSE),
            Outcome::Transient => TRANSIENT_PAUSE * 2u32.pow(item.tries.min(6)),
        };
        item.tries += 1;
        if item.tries >= MAX_TRIES {
            return Some(done(item, false));
        }
        self.not_before = Some(now + pause.min(MAX_PAUSE));
        self.queue.push_front(item);
        None
    }

    /// Whether a request of `origin` is queued or in flight.
    pub fn has_origin(&self, origin: &O) -> bool {
        self.in_flight
            .iter()
            .map(|(i, _, _)| i)
            .chain(self.queue.iter())
            .any(|i| i.origins.contains(origin))
    }

    /// Gives up every queued request (no session to send them with); the
    /// one in flight still ends through [`Self::finish`].
    pub fn fail_queued(&mut self) -> Vec<Done<O>> {
        self.queue.drain(..).map(|i| done(i, false)).collect()
    }

    pub fn is_idle(&self) -> bool {
        self.in_flight.is_none() && self.queue.is_empty()
    }

    /// Drops everything (sign-out); a late `finish` is ignored.
    pub fn clear(&mut self) {
        let ticket = self.next_ticket;
        *self = Self::default();
        self.next_ticket = ticket;
    }
}

fn done<O>(item: Item<O>, ok: bool) -> Done<O> {
    Done {
        req: item.req,
        origins: item.origins,
        ok,
    }
}

/// `ts` (ms) of the newest message from someone else in the room timeline
/// (own and pending messages never make a room unread; like the web's read
/// state manager).
pub fn newest_from_others(ws: &Workspace, rid: &str) -> Option<i64> {
    newest_in(ws, ws.timeline(rid)?)
}

/// `ts` (ms) of the newest reply from someone else in thread `tmid`'s
/// timeline (pending and own replies never count; the parent is not a
/// reply).
pub fn newest_reply_from_others(ws: &Workspace, tmid: &str) -> Option<i64> {
    newest_in(ws, ws.thread(tmid)?)
}

fn newest_in(ws: &Workspace, t: &crate::timeline::Timeline) -> Option<i64> {
    let me = ws.user_id();
    t.iter()
        .rev()
        .filter(|i| !i.is_pending() && me != Some(i.message.u.id.as_str()))
        .find_map(|i| i.message.ts)
        .map(|d| d.timestamp_millis())
}

/// Whether a loaded message of someone else is one that the server counts as
/// unread by the last seen time `ls` (ms). Never when `ls` is what "mark as
/// unread" leaves, the time just before a loaded message (`unreadMessages.ts`;
/// for a whole room its last one of any kind, so `ls` can move ahead with it).
pub fn counted_since(ws: &Workspace, rid: &str, ls: Option<i64>) -> bool {
    let Some(t) = ws.timeline(rid) else {
        return false;
    };
    let me = ws.user_id();
    let mut counted = false;
    for m in t
        .iter()
        .rev()
        .filter(|i| !i.is_pending())
        .map(|i| &i.message)
    {
        let Some(ts) = m.ts.map(|d| d.timestamp_millis()) else {
            continue;
        };
        if Some(ts) <= ls {
            break;
        }
        if ls.is_some_and(|ls| ls.checked_add(1) == Some(ts)) {
            return false;
        }
        counted |= me != Some(m.u.id.as_str()) && m.tmid.is_none() && marks_unread(m);
    }
    counted
}

/// Whether a read mark (without threads) clears anything the sidebar
/// shows: the room is unread, or only the alert is set without unread
/// threads (the server keeps the alert of unread threads). The web sends
/// `subscriptions.read` whenever `alert || unread` (its read state
/// manager); with read receipts on, [`room_read_due`] follows it.
pub fn mark_clears(sub: &rocketchat::models::Subscription) -> bool {
    sub.unread > 0 || (sub.alert && !sub.has_unread_threads())
}

/// Up to where (ms) the messages from others in an open room need no automatic
/// read mark: a mark sent from here covered them, the server says they are read,
/// or they came with the history of a room that was not unread. An unread mark
/// made elsewhere brings no newer message, so it is not undone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MarkedUpto {
    upto: Option<i64>,
    history: Option<History>,
}

/// History that counted as read by the subscription known when it came. That one
/// may be the older of the two: saved, or its event on its way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct History {
    /// [`MarkedUpto::upto`] without it.
    before: Option<i64>,
    /// The subscription's last seen time then.
    ls: Option<i64>,
    /// The room was unread, and its read mark on its way.
    marking: bool,
}

impl MarkedUpto {
    pub fn get(self) -> Option<i64> {
        self.upto
    }

    /// A read mark goes out: it covers what is loaded, up to `newest`.
    pub fn sent(&mut self, newest: Option<i64>) {
        self.upto = self.upto.max(newest);
        self.history = None;
    }

    /// A page of history came under the timeline the room was opened with;
    /// `newest`: of the messages loaded now, `ls`: the last seen time known.
    /// `unread`: a read mark would clear something; `marking`: one is on its way.
    pub fn loaded(&mut self, newest: Option<i64>, ls: Option<i64>, unread: bool, marking: bool) {
        if unread && !marking {
            // Only what the server counts as seen is.
            self.upto = self.upto.max(newest.min(ls));
            return;
        }
        self.history = Some(History {
            before: self.history.map_or(self.upto, |h| h.before),
            ls,
            marking: unread,
        });
        self.upto = self.upto.max(newest);
    }

    /// The subscription changed: `ls` is its last seen time, `read` whether the
    /// server says that the room is read up to it, `unread` whether a read mark
    /// would clear something (both with read receipts and an alert that only
    /// threads hold). `counted`: [`counted_since`] `ls`.
    pub fn follow(
        &mut self,
        ls: Option<i64>,
        read: bool,
        unread: bool,
        counted: impl FnOnce() -> bool,
    ) {
        if read {
            self.upto = self.upto.max(ls);
        }
        let Some(h) = &mut self.history else {
            return;
        };
        // With an alert that only threads hold as well: read elsewhere, the room
        // keeps it.
        if (read || !unread) && ls >= h.ls {
            h.before = h.before.max(ls);
            h.ls = ls;
            h.marking = false;
        }
        // An unread mark made elsewhere moves `ls` back.
        let later = ls > h.ls || ls == h.ls && !h.marking;
        if unread && later && counted() {
            self.upto = h.before.max(ls);
            self.history = None;
        }
    }
}

/// How many unread messages the server counted in a room when what was loaded
/// of it counted as seen: a mark that waits, or failed, stands for no more.
/// Rocket.Chat stores a message, streams the subscription that counts it and
/// only then the message (`sendMessage.ts`, `notifyUsersOnMessage.ts`), so a
/// higher number tells of one nobody saw while everything loaded was.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SeenCount {
    seen: u64,
    /// The subscription's number and last seen time, as last followed.
    now: u64,
    ls: Option<rocketchat::RcDate>,
}

impl SeenCount {
    pub fn of(sub: &rocketchat::models::Subscription) -> Self {
        Self {
            seen: sub.unread,
            now: sub.unread,
            ls: sub.ls,
        }
    }

    /// With what the server is known to count of the loaded messages where it has
    /// counted none yet: a page can come before the number (a room opened from a
    /// notification). A number is taken as it is: "mark as unread" leaves 1,
    /// however many messages follow.
    pub fn of_loaded(ws: &Workspace, rid: &str) -> Self {
        let Some(sub) = ws.subscription(rid) else {
            return Self::default();
        };
        let mut count = Self::of(sub);
        if sub.unread == 0 {
            count.seen = surely_counted(ws, sub);
        }
        count
    }

    /// The number fell or the last seen time moved (messages read elsewhere): the
    /// next message counts from there.
    pub fn follow(&mut self, sub: &rocketchat::models::Subscription) {
        if sub.unread < self.now || sub.ls != self.ls {
            self.seen = self.seen.min(sub.unread);
        }
        self.now = sub.unread;
        self.ls = sub.ls;
    }

    /// A message was counted since. Never known where the server counts
    /// mentions only and this was none.
    pub fn exceeded(self, sub: &rocketchat::models::Subscription) -> bool {
        sub.unread > self.seen
    }
}

/// How many of the loaded messages of `sub`'s room raise its number of unread
/// messages (`updateUsersSubscriptions`). Fewer where it is not certain: `@all`
/// and `@here` do not when somebody else is named beside them, a name may have
/// come with an edit, which is never counted, a call's own pointer to its
/// discussion is not, and highlights are not looked for.
fn surely_counted(ws: &Workspace, sub: &rocketchat::models::Subscription) -> u64 {
    use crate::inbox::{is_group_mention, mentions_me};
    use rocketchat::models::RoomType;
    let (setting, default) = match sub.t {
        RoomType::Direct => ("Unread_Count_DM", "all_messages"),
        RoomType::Livechat => ("Unread_Count_Omni", "all_messages"),
        _ => ("Unread_Count", "user_and_group_mentions_only"),
    };
    let setting = ws.settings().str(setting).unwrap_or(default);
    let all = setting == "all_messages";
    let named = all || setting != "group_mentions_only";
    let (Some(t), Some(ls)) = (ws.timeline(&sub.rid), sub.ls) else {
        return 0;
    };
    let me = ws.user_id().unwrap_or_default();
    let username = ws.username().unwrap_or_default();
    let raises = |m: &rocketchat::models::Message| {
        me != m.u.id
            && m.tmid.is_none()
            && marks_unread(m)
            && !is_group_mention(m)
            && m.t.as_deref() != Some("discussion-created")
            && (all || named && m.edited_at.is_none() && mentions_me(m, username, me))
    };
    t.iter()
        .rev()
        .filter(|i| !i.is_pending())
        .map(|i| &i.message)
        .take_while(|m| m.ts.is_none_or(|ts| ts > ls))
        .filter(|m| m.ts.is_some() && raises(m))
        .fold(0, |n, _| n + 1)
}

/// Whether the automatic room read (without threads) is due: unread > 0
/// and a message from someone else newer than `marked_upto`; or the alert
/// without unread threads; or, with read receipts on, the alert with unread
/// threads and a message from someone else newer than `marked_upto` (the
/// server keeps the thread alert, `readMessages.ts`, but moves `ls`, which
/// the receipts count).
pub fn room_read_due(
    sub: &rocketchat::models::Subscription,
    receipts: bool,
    newest_from_others: Option<i64>,
    marked_upto: Option<i64>,
) -> bool {
    let newer = newest_from_others > marked_upto;
    if sub.unread > 0 {
        return newer;
    }
    if !sub.alert {
        return false;
    }
    !sub.has_unread_threads() || (receipts && newer)
}

/// Whether the open thread is due a read mark: listed in `tunread`, or,
/// with read receipts on, a reply from someone else newer than
/// `marked_upto` is loaded (the web marks a thread read on every first
/// page and every new reply).
pub fn thread_read_due(
    listed: bool,
    receipts: bool,
    newest_from_others: Option<i64>,
    marked_upto: Option<i64>,
) -> bool {
    listed || (receipts && newest_from_others > marked_upto)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn room(rid: &str, threads: bool) -> ReadReq {
        ReadReq::Room {
            rid: rid.into(),
            threads,
        }
    }

    fn send(q: &mut ReadQueue<u8>, now: Instant, ddp: bool) -> (ReadReq, Transport, Ticket) {
        match q.next(now, ddp) {
            Next::Send { req, via, ticket } => (req, via, ticket),
            other => panic!("expected a send, got {other:?}"),
        }
    }

    #[test]
    fn one_at_a_time_paced_per_transport() {
        let t0 = Instant::now();
        let mut q = ReadQueue::default();
        q.push(room("a", true), 1);
        q.push(room("b", true), 1);
        let (req, via, ticket) = send(&mut q, t0, true);
        assert_eq!((req, via), (room("a", true), Transport::Ddp));
        // In flight: nothing else goes out.
        assert_eq!(q.next(t0, true), Next::Idle);
        let d = q.finish(ticket, Outcome::Ok, t0).unwrap();
        assert!(d.ok && d.origins == [1]);
        assert_eq!(q.next(t0, true), Next::Wait(DDP_INTERVAL));
        // The timer is pending: no second one.
        assert_eq!(q.next(t0, true), Next::Idle);
        q.wake();
        let t1 = t0 + DDP_INTERVAL;
        let (req, via, ticket) = send(&mut q, t1, false);
        assert_eq!((req, via), (room("b", true), Transport::Rest));
        assert!(q.finish(ticket, Outcome::Ok, t1).unwrap().ok);
        assert!(q.is_idle());
        q.push(room("c", false), 2);
        assert_eq!(q.next(t1, true), Next::Wait(REST_INTERVAL));
    }

    #[test]
    fn duplicates_merge_and_threads_win() {
        let t0 = Instant::now();
        let mut q = ReadQueue::default();
        q.push(room("a", false), 1);
        q.push(room("a", true), 2);
        q.push(room("a", false), 2);
        let thread = ReadReq::Thread {
            rid: "a".into(),
            tmid: "t".into(),
        };
        q.push(thread.clone(), 3);
        assert!(q.has_origin(&2) && q.has_origin(&3) && !q.has_origin(&4));
        let (req, _, ticket) = send(&mut q, t0, true);
        assert_eq!(req, room("a", true));
        let d = q.finish(ticket, Outcome::Ok, t0).unwrap();
        assert_eq!(d.origins, [1, 2]);
        q.wake();
        let (req, _, _) = send(&mut q, t0 + DDP_INTERVAL, true);
        assert_eq!(req, thread);
        assert_eq!(req.rid(), "a");
    }

    #[test]
    fn rate_limits_pause_and_give_up_after_three_tries() {
        let t0 = Instant::now();
        let mut q = ReadQueue::default();
        q.push(room("a", true), 1);
        let (_, _, ticket) = send(&mut q, t0, true);
        let limited = Outcome::RateLimited(Some(Duration::from_secs(30)));
        assert!(q.finish(ticket, limited, t0).is_none());
        assert_eq!(q.next(t0, true), Next::Wait(Duration::from_secs(30)));
        q.wake();
        let t1 = t0 + Duration::from_secs(30);
        let (req, _, ticket) = send(&mut q, t1, true);
        assert_eq!(req, room("a", true), "the same request is retried");
        // Without a reset time: the default pause; a huge one is capped.
        assert!(q.finish(ticket, Outcome::RateLimited(None), t1).is_none());
        assert_eq!(q.next(t1, true), Next::Wait(RATE_LIMIT_PAUSE));
        q.wake();
        let t2 = t1 + RATE_LIMIT_PAUSE;
        let (_, _, ticket) = send(&mut q, t2, true);
        let huge = Outcome::RateLimited(Some(Duration::from_secs(9999)));
        let d = q.finish(ticket, huge, t2).unwrap();
        assert!(!d.ok);
        assert!(q.is_idle());
    }

    #[test]
    fn missing_method_switches_to_rest_for_good() {
        let t0 = Instant::now();
        let mut q = ReadQueue::default();
        q.push(room("a", true), 1);
        q.push(room("b", true), 1);
        let (_, via, ticket) = send(&mut q, t0, true);
        assert_eq!(via, Transport::Ddp);
        assert!(q.finish(ticket, Outcome::MethodMissing, t0).is_none());
        let (req, via, ticket) = send(&mut q, t0, true);
        assert_eq!((req, via), (room("a", true), Transport::Rest));
        // REST has no such failure: it is final there.
        assert!(!q.finish(ticket, Outcome::MethodMissing, t0).unwrap().ok);
        q.wake();
        let (_, via, _) = send(&mut q, t0 + REST_INTERVAL, true);
        assert_eq!(via, Transport::Rest);
    }

    #[test]
    fn failures_transients_and_stale_results() {
        let t0 = Instant::now();
        let mut q = ReadQueue::default();
        q.push(room("a", true), 1);
        let (_, _, ticket) = send(&mut q, t0, true);
        assert!(q.finish(ticket, Outcome::Transient, t0).is_none());
        assert_eq!(q.next(t0, true), Next::Wait(TRANSIENT_PAUSE));
        q.wake();
        let t1 = t0 + TRANSIENT_PAUSE;
        let (_, _, ticket) = send(&mut q, t1, true);
        // A stale ticket changes nothing.
        assert!(q.finish(Ticket(999), Outcome::Ok, t1).is_none());
        assert!(!q.finish(ticket, Outcome::Failed, t1).unwrap().ok);
        // Cleared while in flight: the late result is dropped.
        q.push(room("b", true), 2);
        q.wake();
        let (_, _, ticket) = send(&mut q, t1 + DDP_INTERVAL, true);
        q.clear();
        assert!(q.finish(ticket, Outcome::Ok, t1).is_none());
        assert!(q.is_idle() && !q.has_origin(&2));
        q.push(room("c", true), 3);
        q.push(room("d", true), 3);
        let failed = q.fail_queued();
        assert_eq!(failed.len(), 2);
        assert!(failed.iter().all(|d| !d.ok && d.origins == [3]));
        assert!(q.is_idle());
    }

    #[test]
    fn outcomes_from_errors() {
        use rocketchat::Error;
        assert_eq!(Outcome::of(&Ok(())), Outcome::Ok);
        let limited = Error::RateLimited {
            retry_after: Some(Duration::from_secs(4)),
            message: None,
        };
        assert_eq!(
            Outcome::of(&Err(limited)),
            Outcome::RateLimited(Some(Duration::from_secs(4)))
        );
        let missing = Error::from_method_error(rocketchat::MethodError {
            error: Some(serde_json::json!(404)),
            ..Default::default()
        });
        assert_eq!(Outcome::of(&Err(missing)), Outcome::MethodMissing);
        assert_eq!(Outcome::of(&Err(Error::Timeout("x"))), Outcome::Transient);
        let io = Error::Io(std::io::Error::other("gone"));
        assert_eq!(Outcome::of(&Err(io)), Outcome::Transient);
        let denied = Error::from_method_error(rocketchat::MethodError {
            error: Some(serde_json::json!("error-room-does-not-exist")),
            ..Default::default()
        });
        assert_eq!(Outcome::of(&Err(denied)), Outcome::Failed);
    }

    fn alerted(unread: u64, threads: &[&str]) -> rocketchat::models::Subscription {
        use crate::test_util::sub;
        let mut s = sub("r", "room", rocketchat::models::RoomType::Channel);
        s.unread = unread;
        s.alert = true;
        s.tunread = Some(threads.iter().map(|t| (*t).to_owned()).collect());
        s
    }

    /// Seen to catch: the number not lowered by a read elsewhere (the message
    /// after it not told).
    #[test]
    fn a_higher_number_than_the_one_seen_tells_of_a_new_message() {
        let mut seen = SeenCount::of(&alerted(3, &[]));
        assert!(!seen.exceeded(&alerted(3, &[])));
        assert!(seen.exceeded(&alerted(4, &[])));
        seen.follow(&alerted(4, &[]));
        assert!(seen.exceeded(&alerted(4, &[])));
        seen.follow(&alerted(1, &[]));
        assert!(!seen.exceeded(&alerted(1, &[])));
        assert!(seen.exceeded(&alerted(2, &[])));
    }

    /// What the server will count of the loaded messages, before it says so.
    #[test]
    fn what_is_loaded_counts_before_the_server_says_so() {
        use crate::test_util::{me, msg, room};
        use crate::workspace::Change;
        use rocketchat::models::{Mention, RoomType};
        let name = |id: &str| Mention {
            id: id.into(),
            username: Some(id.into()),
            ..Default::default()
        };
        // For each message who wrote it and whom it names.
        let with = |t: RoomType,
                    setting: Option<(&str, &str)>,
                    unread: u64,
                    rows: &[(&str, &[&str])],
                    change: &dyn Fn(&mut rocketchat::models::Message)| {
            let mut ws = Workspace::new();
            ws.apply_me(me("me", "me"));
            if let Some((id, value)) = setting {
                ws.apply_setting(
                    Change::Updated,
                    rocketchat::models::Setting {
                        id: id.into(),
                        value: value.into(),
                        ..Default::default()
                    },
                );
            }
            ws.apply_room(Change::Inserted, room("r", "room", t));
            let mut sub = alerted(unread, &[]);
            sub.rid = "r".into();
            sub.t = t;
            sub.ls = rocketchat::RcDate::from_millis(150);
            ws.apply_subscription(Change::Inserted, sub);
            ws.open_room("r");
            for (at, (uid, names)) in (100..).step_by(100).zip(rows) {
                let mut m = msg(&format!("m{at}"), "r", at, uid);
                m.mentions = Some(names.iter().map(|n| name(n)).collect());
                change(&mut m);
                ws.apply_message(m);
            }
            SeenCount::of_loaded(&ws, "r").seen
        };
        let seen = |t, setting, rows| with(t, setting, 0, rows, &|_| ());
        use RoomType::*;
        // The first is older than the last seen time.
        let plain: &[(&str, &[&str])] = &[("bob", &[]), ("bob", &[]), ("me", &[]), ("bob", &[])];
        assert_eq!(seen(Direct, None, plain), 2);
        assert_eq!(seen(Livechat, None, plain), 2);
        assert_eq!(seen(Channel, None, plain), 0);
        assert_eq!(
            seen(Direct, Some(("Unread_Count_DM", "mentions_only")), plain),
            0
        );
        assert_eq!(
            seen(Private, Some(("Unread_Count", "all_messages")), plain),
            2
        );
        let named: &[(&str, &[&str])] = &[("bob", &["me"]), ("bob", &["me"]), ("bob", &["eve"])];
        assert_eq!(seen(Channel, None, named), 1);
        assert_eq!(
            seen(
                Channel,
                Some(("Unread_Count", "group_mentions_only")),
                named
            ),
            0
        );
        // `@all` beside another name counts for that one alone.
        let all: &[(&str, &[&str])] = &[("bob", &[]), ("bob", &["all", "eve"])];
        assert_eq!(seen(Channel, None, all), 0);
        assert_eq!(seen(Direct, None, all), 0);
        // A number is the server's word: "mark as unread" leaves 1.
        assert_eq!(with(Direct, None, 1, plain, &|_| ()), 1);
        assert_eq!(with(Direct, None, 7, plain, &|_| ()), 7);
        // A name that came with an edit is not counted, the message was.
        let edited = |m: &mut rocketchat::models::Message| m.edited_at = m.ts;
        assert_eq!(with(Channel, None, 0, named, &edited), 0);
        assert_eq!(with(Direct, None, 0, named, &edited), 2);
        let pointer = |m: &mut rocketchat::models::Message| m.t = Some("discussion-created".into());
        assert_eq!(with(Direct, None, 0, plain, &pointer), 0);
    }

    /// Seen to catch: a number that the server has not raised yet lowered by any
    /// other change.
    #[test]
    fn a_number_ahead_of_the_server_stays_until_the_server_lowers_its_own() {
        let ahead = SeenCount {
            seen: 1,
            ..SeenCount::of(&alerted(0, &[]))
        };
        let mut seen = ahead;
        seen.follow(&alerted(0, &[]));
        seen.follow(&alerted(1, &[]));
        assert!(!seen.exceeded(&alerted(1, &[])));
        assert!(seen.exceeded(&alerted(2, &[])));
        seen.follow(&alerted(0, &[]));
        assert!(seen.exceeded(&alerted(1, &[])));
        // Read elsewhere before the server counted it here.
        let mut seen = ahead;
        let mut read = alerted(0, &[]);
        read.ls = rocketchat::RcDate::from_millis(9_000);
        seen.follow(&read);
        read.unread = 1;
        assert!(seen.exceeded(&read));
    }

    #[test]
    fn room_read_due_follows_unread_alert_and_receipts() {
        // Unread: only a newer message from others is due (an unread mark
        // made elsewhere stays), with or without receipts.
        for receipts in [false, true] {
            let s = alerted(2, &[]);
            assert!(room_read_due(&s, receipts, Some(5), Some(4)));
            assert!(room_read_due(&s, receipts, Some(5), None));
            assert!(!room_read_due(&s, receipts, Some(5), Some(5)));
            assert!(!room_read_due(&s, receipts, None, None));
        }
        // Alert without unread threads: always due.
        for receipts in [false, true] {
            assert!(room_read_due(&alerted(0, &[]), receipts, None, Some(9)));
        }
        // Alert with unread threads: only with receipts, once per newer
        // message from others.
        let s = alerted(0, &["t"]);
        assert!(!room_read_due(&s, false, Some(5), Some(4)));
        assert!(room_read_due(&s, true, Some(5), Some(4)));
        assert!(!room_read_due(&s, true, Some(5), Some(5)));
        assert!(room_read_due(&s, true, Some(6), Some(5)));
        assert!(!room_read_due(&s, true, None, None));
        // Nothing set: never.
        let mut quiet = alerted(0, &["t"]);
        quiet.alert = false;
        assert!(!room_read_due(&quiet, true, Some(5), None));
    }

    #[test]
    fn thread_read_due_follows_tunread_and_receipts() {
        assert!(thread_read_due(true, false, None, Some(3)));
        assert!(thread_read_due(true, true, None, Some(3)));
        assert!(!thread_read_due(false, false, Some(5), None));
        assert!(thread_read_due(false, true, Some(5), None));
        assert!(thread_read_due(false, true, Some(5), Some(4)));
        assert!(!thread_read_due(false, true, Some(5), Some(5)));
        assert!(!thread_read_due(false, true, None, None));
    }

    /// What the server says of the room: read, unread, an alert that only threads
    /// hold, and that one with read receipts on.
    #[derive(Debug, Clone, Copy)]
    enum Says {
        Read,
        Unread,
        Threads,
        ThreadsWithReceipts,
    }

    fn follow(m: &mut MarkedUpto, ls: Option<i64>, says: Says, counted: bool) {
        let read = matches!(says, Says::Read | Says::ThreadsWithReceipts);
        let unread = matches!(says, Says::Unread | Says::ThreadsWithReceipts);
        m.follow(ls, read, unread, || counted);
    }

    /// History that came before the word of the server that it holds an unread
    /// message is not read by that; an unread mark made elsewhere moves the last
    /// seen time back and is kept.
    #[test]
    fn history_counts_as_read_until_the_server_counts_a_message() {
        use Says::*;
        let (page, ls) = (Some(200), Some(10));
        let loaded = |ls, unread, marking| {
            let mut m = MarkedUpto::default();
            m.loaded(page, ls, unread, marking);
            m
        };
        let read = loaded(ls, false, false);
        assert_eq!(read.get(), page);
        // The changes that follow: the last seen time, what the room is by them,
        // whether the server counted a loaded message since.
        for (changes, upto) in [
            (vec![(10, Unread, true)], 10),
            (vec![(10, ThreadsWithReceipts, true)], 10),
            // Read elsewhere while a thread keeps the alert, then marked as
            // unread from a reply there.
            (vec![(250, Threads, true), (150, Unread, true)], 200),
            // Any other change of the room comes first.
            (vec![(10, Read, true), (10, Unread, true)], 10),
            (vec![(10, Threads, true), (10, Unread, true)], 10),
            // Read elsewhere up to 150, and a message since.
            (vec![(150, Unread, true)], 150),
            (vec![(150, Read, true), (150, Unread, true)], 150),
            (vec![(300, Read, true), (300, Unread, true)], 300),
            // What the server counted is not here yet.
            (vec![(10, Unread, false)], 200),
            (vec![(10, ThreadsWithReceipts, false)], 200),
            (vec![(10, Unread, false), (10, Unread, true)], 10),
            // Marked as unread elsewhere, after a reply in a thread too.
            (vec![(9, Unread, true)], 200),
            (vec![(150, Read, true), (100, Unread, true)], 200),
            (vec![(300, Read, true), (100, Unread, true)], 300),
            (vec![(10, Threads, true), (9, Unread, true)], 200),
        ] {
            let mut m = read;
            for (ls, says, counted) in &changes {
                follow(&mut m, Some(*ls), *says, *counted);
            }
            assert_eq!(m.get(), Some(upto), "{changes:?}");
        }
        // Never read before.
        let mut m = loaded(None, false, false);
        follow(&mut m, None, Unread, true);
        assert_eq!(m.get(), None);
        // A second page changes nothing of it.
        let mut m = read;
        m.loaded(page, ls, false, false);
        follow(&mut m, ls, Unread, true);
        assert_eq!(m.get(), ls);
    }

    #[test]
    fn history_beside_a_read_mark() {
        use Says::*;
        let (page, ls) = (Some(200), Some(10));
        // Unread and no mark on its way: only what the server says.
        let mut m = MarkedUpto::default();
        m.loaded(page, ls, true, false);
        assert_eq!(m.get(), ls);
        // One is: its own change comes later, also as one with the next message.
        let mut m = MarkedUpto::default();
        m.sent(None);
        m.loaded(page, ls, true, true);
        follow(&mut m, ls, Unread, true);
        assert_eq!(m.get(), page, "the mark has not come there yet");
        let mut other = m;
        follow(&mut m, Some(150), Unread, true);
        assert_eq!(m.get(), Some(150));
        follow(&mut other, Some(150), Read, true);
        assert_eq!(other.get(), page);
        follow(&mut other, Some(150), Unread, true);
        assert_eq!(other.get(), Some(150));
        // Whatever a mark covers stays covered.
        let mut m = MarkedUpto::default();
        m.loaded(page, ls, false, false);
        m.sent(page);
        follow(&mut m, ls, Unread, true);
        assert_eq!(m.get(), page);
    }

    #[test]
    fn counted_since_knows_what_the_server_counts() {
        use crate::test_util::{me, msg, room};
        use crate::workspace::Change;
        use rocketchat::models::RoomType;
        let since = |ls: Option<i64>, rows: &[(&str, &str, Option<&str>)]| {
            let mut ws = Workspace::new();
            ws.apply_me(me("me", "me"));
            ws.apply_room(Change::Inserted, room("r", "room", RoomType::Channel));
            ws.open_room("r");
            for (at, (uid, t, tmid)) in (100..).step_by(100).zip(rows) {
                let mut m = msg(&format!("m{at}"), "r", at, uid);
                m.t = (!t.is_empty()).then(|| (*t).to_owned());
                m.tmid = tmid.map(str::to_owned);
                m.tshow = tmid.map(|_| true);
                ws.apply_message(m);
            }
            assert_eq!(ws.timeline("r").unwrap().iter().count(), rows.len());
            counted_since(&ws, "r", ls)
        };
        let plain = ("bob", "", None);
        for (ls, rows, counted) in [
            (Some(150), vec![plain, plain], true),
            (None, vec![plain], true),
            (Some(100), vec![plain], false),
            (Some(250), vec![plain, plain], false),
            // Not what makes a room unread.
            (Some(10), vec![("me", "", None)], false),
            (Some(10), vec![("bob", "uj", None)], false),
            (Some(10), vec![("bob", "", Some("p"))], false),
            (Some(10), vec![("bob", "videoconf", None)], true),
            (Some(10), vec![("bob", "e2e", None)], true),
            (Some(10), vec![plain, ("bob", "uj", None)], true),
            // Marked as unread from a message, or the room by its last one.
            (Some(99), vec![plain, plain], false),
            (Some(199), vec![plain, plain], false),
            (Some(199), vec![plain, ("bob", "uj", None)], false),
            (Some(199), vec![plain, ("me", "", None), plain], false),
        ] {
            assert_eq!(since(ls, &rows), counted, "{ls:?} {rows:?}");
        }
        assert!(!counted_since(&Workspace::new(), "r", None));
    }

    #[test]
    fn newest_from_others_skips_own_and_pending_messages() {
        use crate::test_util::{me, msg, room};
        use crate::workspace::Change;
        use rocketchat::models::RoomType;
        let mut ws = Workspace::new();
        ws.apply_me(me("me", "me"));
        ws.apply_room(Change::Inserted, room("r", "room", RoomType::Channel));
        ws.open_room("r");
        ws.apply_message(msg("p", "r", 1, "bob"));
        ws.open_thread("r", "p");
        assert_eq!(
            newest_reply_from_others(&ws, "p"),
            None,
            "the parent is no reply"
        );
        assert_eq!(newest_from_others(&ws, "r"), Some(1));
        let reply = |id: &str, ms: i64, uid: &str| {
            let mut m = msg(id, "r", ms, uid);
            m.tmid = Some("p".into());
            m
        };
        ws.apply_message(reply("a", 2, "bob"));
        ws.apply_message(reply("b", 3, "me"));
        ws.add_pending(reply("c", 4, "bob"));
        assert!(ws.thread("p").unwrap().iter().any(|i| i.is_pending()));
        assert_eq!(newest_reply_from_others(&ws, "p"), Some(2));
        ws.apply_message(msg("own", "r", 5, "me"));
        assert_eq!(newest_from_others(&ws, "r"), Some(1));
        assert_eq!(newest_reply_from_others(&ws, "other"), None);
    }
}
