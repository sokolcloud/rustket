//! The rooms kept unread while a message goes out by itself
//! ([`crate::unseen`]).

use std::time::Instant;

use rocketchat::models::Subscription;
use tokio::sync::watch;

use super::{Workspace, is_older};
use crate::unseen::{Answer, Ask};

impl Workspace {
    /// A read mark of `rid` goes out on this device, asked for or by itself:
    /// the room is not kept unread any more. The request that marks it unread
    /// again does not leave; one that has left goes first (its end).
    pub fn reading_here(&mut self, rid: &str) -> Option<watch::Receiver<()>> {
        let before = self.unseen.stop_asking(rid);
        self.let_go(rid);
        let ls = self.seen_until(rid);
        self.unseen.note_marked(rid, ls);
        before
    }

    /// Before a read mark of `rid` that first looks at the server once more: the
    /// request that marks the room unread again does not leave; `Some`: it has
    /// left, its end. The room stays kept.
    pub fn stop_asking(&self, rid: &str) -> Option<watch::Receiver<()>> {
        self.unseen.stop_asking(rid)
    }

    /// The read mark of `rid` that [`Self::reading_here`] was told of failed: a
    /// message that goes out by itself keeps the room unread as before.
    pub fn reading_failed(&mut self, rid: &str) {
        self.unseen.mark_failed(rid);
    }

    /// The last seen time (ms) that the request after a message that went out by
    /// itself left in `rid`: no "mark unread" of the person's, which leaves the
    /// same. Known of the requests of this process alone.
    pub fn left_unread_here(&self, rid: &str) -> Option<i64> {
        self.unseen.left_here(rid)
    }

    /// The last seen time (ms) from which on `rid` is kept unread over a message
    /// that goes out by itself, whatever the server says of it meanwhile; `None`:
    /// it is not kept.
    pub fn kept_unread_from(&self, rid: &str) -> Option<i64> {
        self.unseen.kept_from(rid)
    }

    /// The person marks `rid` unread from a message of `ts` (ms): their word
    /// comes after the request under way (its end), and stands while a message
    /// is on its way.
    pub fn marking_unread_here(
        &mut self,
        rid: &str,
        ts: Option<i64>,
    ) -> Option<watch::Receiver<()>> {
        let before = self.unseen.asking(rid);
        if !ts.is_some_and(|ts| self.unseen.keep_from(rid, ts))
            && let Some(sub) = self.unseen.take_room(rid)
        {
            self.release(sub);
        }
        let ls = self.seen_until(rid);
        self.unseen.note_unread(rid, ls, ts.map(|ts| ts - 1));
        if let Some(sub) = self.rooms.get(rid).and_then(|e| e.sub.as_ref()) {
            self.unseen.keep_going(sub);
        }
        before
    }

    /// The "mark unread" of `rid` that [`Self::marking_unread_here`] was told of
    /// failed: the room is kept unread as before it.
    pub fn marking_unread_failed(&mut self, rid: &str, ts: Option<i64>) {
        if let Some(ts) = ts {
            self.unseen.unread_failed(rid, ts);
        }
    }

    fn seen_until(&self, rid: &str) -> Option<i64> {
        crate::unseen::seen_at(self.subscription(rid)?)
    }

    /// The send of message `id`, which went out by itself, ended: `at` is the
    /// server's time (ms) of the message when it has it.
    pub fn unseen_sent(&mut self, rid: &str, id: &str, at: Option<i64>) {
        let ls = self.seen_until(rid);
        self.unseen.sent(rid, id, at, ls);
    }

    /// The end of an [`Ask`].
    pub fn unseen_answered(&mut self, a: Answer) {
        if let Some(sub) = self.unseen.answered(a) {
            self.release(sub);
        }
    }

    /// When [`Self::end_holds`] has something to do, or a request that waits for
    /// the server's limit may leave
    /// ([`SendQueue::keep_unseen`](crate::send_queue::SendQueue::keep_unseen)).
    pub fn holds_until(&self) -> Option<Instant> {
        self.unseen.until()
    }

    /// Shows what was held back for too long.
    pub fn end_holds(&mut self, now: Instant) {
        for sub in self.unseen.expire(now) {
            self.release(sub);
        }
    }

    /// No room is kept unread any more.
    pub(crate) fn let_all_go(&mut self) {
        let rids: Vec<String> = self.unseen.rooms().map(|(r, _)| r.to_owned()).collect();
        for rid in rids {
            self.let_go(&rid);
        }
    }

    pub(crate) fn let_go(&mut self, rid: &str) {
        if let Some(sub) = self.unseen.drop_room(rid) {
            self.release(sub);
        }
    }

    pub(crate) fn unseen_due(&mut self) -> Vec<Ask> {
        let me = self.user_id().unwrap_or_default().to_owned();
        let (asks, released) = self.unseen.due(&me, Instant::now());
        for sub in released {
            self.release(sub);
        }
        asks
    }

    /// Stores what the server said of a room that is still there.
    fn release(&mut self, sub: Subscription) {
        let rid = sub.rid.clone();
        let Some(old) = self.rooms.get(&rid).and_then(|e| e.sub.as_ref()) else {
            return;
        };
        if !is_older(sub.updated_at, old.updated_at) {
            self.store_subscription(&rid, sub);
        }
    }

    pub(super) fn store_subscription(&mut self, rid: &str, sub: Subscription) {
        let sub = self.unseen.incoming(sub);
        let entry = self.rooms.entry(rid.to_owned()).or_default();
        if entry.sub.as_ref() == Some(&sub) {
            return;
        }
        entry.sub = Some(sub);
        self.note_room(rid);
        self.mark_room(rid);
    }
}
