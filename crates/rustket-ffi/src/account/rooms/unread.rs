//! `Room.mark_unread`: the room is unread again from one of its messages on
//! (`subscriptions.unread`), and stays so.
//!
//! The room's open handles are "left" from the call on ([`super::Handle`]):
//! they show the room but count for no viewing, so nothing marks it read
//! while its page still stands there: neither the host's own `set_visible`
//! (the menu that closes gives the page its focus back), a report of a row,
//! a new message, a reconnect nor a resume (`rooms::readable` asks
//! `OpenRoom::visible`). A handle opened later is a new viewing and reads as
//! always; so does an explicit `mark_read` on a handle that was left.
//!
//! The own subscription shows the change at once, as the server will have
//! it: the room list has it before any answer. A refusal puts it back. A room
//! shown unread already because it is kept so (`rustket_core::unseen`) changes
//! only with the server's answer.
//!
//! A "mark unread" goes out after the read marks of its room on their way,
//! whichever handles asked, and later read marks after it ([`Turns`]): one
//! of them would otherwise undo it, or be undone.

use std::collections::HashMap;

use rocketchat::models::Subscription;
use rustket_core::Change;
use tokio::sync::watch;

use super::super::actor::{Actor, Done, Reply};
use super::targets::member_sub;
use super::{RoomDone, answer};
use crate::FfiError;

/// The requests of each room on their way that others have to wait for.
pub(super) type Turns = HashMap<String, Turn>;

/// Of one room: the last "mark unread", and the read marks sent since.
/// A sender goes with the end of its request.
#[derive(Default)]
pub(super) struct Turn {
    unread: Option<watch::Receiver<()>>,
    /// The person asked for it, or for one it waits for.
    by_hand: bool,
    reads: Vec<watch::Receiver<()>>,
}

impl Turn {
    fn live(&mut self) -> bool {
        let live = |t: &watch::Receiver<()>| t.has_changed().is_ok();
        self.reads.retain(live);
        self.unread = self.unread.take().filter(live);
        self.by_hand &= self.unread.is_some();
        self.unread.is_some() || !self.reads.is_empty()
    }
}

/// The place of one request: those before it, and what the ones after it
/// wait for, until this is dropped.
pub(super) struct Place {
    before: Vec<watch::Receiver<()>>,
    _mine: watch::Sender<()>,
}

impl Place {
    /// Ends once the requests before this one were answered.
    pub(super) async fn come(&mut self) {
        for mut before in std::mem::take(&mut self.before) {
            while before.changed().await.is_ok() {}
        }
    }
}

/// The place of a read mark of `rid`: after a "mark unread", beside the
/// other read marks. The room is not kept unread any more
/// (`Workspace::reading_here`).
pub(super) fn read_place(actor: &mut Actor, rid: &str) -> Place {
    // Its request has a place too.
    let _ = actor.ws.reading_here(rid);
    let turns = &mut actor.rooms.turns;
    turns.retain(|_, t| t.live());
    let (mine, rx) = watch::channel(());
    let turn = turns.entry(rid.to_owned()).or_default();
    turn.reads.push(rx);
    Place {
        before: turn.unread.iter().cloned().collect(),
        _mine: mine,
    }
}

/// Whether a "mark unread" of the person's of `rid` has no answer yet.
pub(super) fn on_its_way(turns: &mut Turns, rid: &str) -> bool {
    turns.get_mut(rid).is_some_and(|t| t.live() && t.by_hand)
}

/// The place of a "mark unread" of `rid`, also of the one after a message that
/// went out by itself (`sends::keep_unseen`): after everything before it.
pub(super) fn unread_place(actor: &mut Actor, rid: &str, by_hand: bool) -> Place {
    let turns = &mut actor.rooms.turns;
    turns.retain(|_, t| t.live());
    let (mine, rx) = watch::channel(());
    let turn = turns.entry(rid.to_owned()).or_default();
    turn.by_hand |= by_hand;
    let mut before = std::mem::take(&mut turn.reads);
    before.extend(turn.unread.replace(rx));
    Place {
        before,
        _mine: mine,
    }
}

/// The end of a request.
pub(crate) struct UnreadDone {
    epoch: u64,
    rid: String,
    /// The number of the call (`RoomsState::next_unread`).
    seq: u64,
    /// The time (ms) of the message.
    ts: i64,
    /// The subscription before the call and as the call left it.
    changed: Option<Box<(Subscription, Subscription)>>,
    result: rocketchat::Result<()>,
    /// The subscription as the server has it afterwards.
    after: Option<Box<rocketchat::Result<Option<Subscription>>>>,
    reply: Reply<()>,
}

/// The subscription as the server leaves it (`setAsUnreadByRoomIdAndUserId`):
/// one unread message, last seen just before the first unread one (`ts`,
/// ms). `None` where the server changes nothing: that message is unread
/// already.
fn marked(sub: &Subscription, ts: i64) -> Option<Subscription> {
    let ls = sub.ls?.timestamp_millis();
    if ts >= ls {
        return None;
    }
    Some(Subscription {
        open: true,
        alert: true,
        unread: 1,
        ls: rocketchat::RcDate::from_millis(ts - 1),
        ..sub.clone()
    })
}

/// Marks `rid` unread from message `id` (sent at `ts` ms), which the caller
/// checked.
pub(in crate::account) fn start(
    actor: &mut Actor,
    rid: String,
    id: String,
    ts: i64,
    reply: Reply<()>,
) {
    let Some(rest) = actor.rest.clone() else {
        return answer(actor, reply, Err(FfiError::NotConnected));
    };
    actor.rooms.next_unread += 1;
    let seq = actor.rooms.next_unread;
    if let Some(room) = actor.rooms.rooms.get_mut(&rid) {
        for h in room.handles.values_mut() {
            h.left = Some(seq);
        }
        // Marks asked for before this and not sent yet: this one is what the
        // person wants now.
        let r = &mut room.read;
        r.again = false;
        if let Some((_, waiters)) = r.queued.take() {
            r.waiters.extend(waiters);
        }
    }
    // Its request has a place too.
    let _ = actor.ws.marking_unread_here(&rid, Some(ts));
    let kept = actor.ws.kept_unread_from(&rid).is_some();
    let changed = actor.ws.subscription(&rid).and_then(|before| {
        let after = marked(before, ts).filter(|_| !(kept && before.alert))?;
        Some(Box::new((before.clone(), after)))
    });
    if let Some(c) = &changed {
        actor.ws.apply_subscription(Change::Updated, c.1.clone());
    }
    let mut place = unread_place(actor, &rid, true);
    let (tx, epoch) = (actor.done_tx.clone(), actor.epoch);
    tokio::spawn(async move {
        place.come().await;
        let result = rest.subscriptions_unread(&rid, Some(&id)).await;
        let after = match &result {
            Ok(()) => Some(Box::new(member_sub(&rest, &rid).await)),
            Err(_) => None,
        };
        let _ = tx.send(Done::Room(RoomDone::Unread(UnreadDone {
            epoch,
            rid,
            seq,
            ts,
            changed,
            result,
            after,
            reply,
        })));
    });
}

pub(super) fn done(actor: &mut Actor, done: UnreadDone) {
    let UnreadDone {
        epoch,
        rid,
        seq,
        ts,
        changed,
        result,
        after,
        reply,
    } = done;
    let result = result.map_err(|e| FfiError::of_action(&e));
    if epoch == actor.epoch {
        match (&result, after.map(|a| *a)) {
            (Ok(()), Some(Ok(Some(sub)))) if sub.rid == rid => {
                actor.ws.apply_subscription(Change::Updated, sub);
            }
            // The stream brings the server's record.
            (Ok(()), _) => {}
            (Err(_), _) => {
                actor.ws.marking_unread_failed(&rid, Some(ts));
                refused(actor, &rid, seq, changed.as_deref());
            }
        }
    }
    answer(actor, reply, result);
}

/// The server did not mark the room: its subscription is what it was, unless
/// it changed since, and the handles this call left count again.
fn refused(actor: &mut Actor, rid: &str, seq: u64, changed: Option<&(Subscription, Subscription)>) {
    if let Some((before, after)) = changed
        && actor.ws.subscription(rid).is_some_and(|s| s == after)
    {
        actor.ws.apply_subscription(Change::Updated, before.clone());
    }
    let mut again = false;
    if let Some(room) = actor.rooms.rooms.get_mut(rid) {
        for h in room.handles.values_mut().filter(|h| h.left == Some(seq)) {
            h.left = None;
            again = true;
        }
    }
    if again {
        super::new_viewing(actor, rid);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rocketchat::RcDate;

    #[test]
    fn a_message_unread_already_changes_nothing() {
        let sub = Subscription {
            ls: RcDate::from_millis(1_000),
            alert: false,
            unread: 0,
            ..Default::default()
        };
        assert!(marked(&sub, 1_000).is_none());
        assert!(marked(&sub, 2_000).is_none());
        let m = marked(&sub, 900).unwrap();
        assert_eq!((m.unread, m.alert, m.open), (1, true, true));
        assert_eq!(m.ls.map(|d| d.timestamp_millis()), Some(899));
        assert!(marked(&Subscription::default(), 900).is_none());
    }
}
