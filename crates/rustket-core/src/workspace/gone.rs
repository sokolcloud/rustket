//! Messages not confirmed by the server whose room went (left, removed,
//! deleted): what the outbox no longer holds stays known by its ids, for a
//! host that keeps a copy of its own. In memory only.

use std::sync::Arc;

use rocketchat::RcDate;

use super::{Dirty, Workspace};

/// Kept of them, the newest.
pub const MAX_GONE_UNSENT: usize = 500;

/// A message dropped from the outbox with its room. Its text is not held.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoneUnsent {
    pub id: String,
    /// When it was written.
    pub ts: Option<RcDate>,
    pub rid: Arc<str>,
    /// The thread it was written in.
    pub tmid: Option<String>,
    /// The name the room had, when one was known.
    pub room_name: Option<Arc<str>>,
}

/// Id, thread and time of a message dropped with its room.
pub(super) type Dropped = (String, Option<String>, Option<RcDate>);

impl Workspace {
    /// The messages dropped with their rooms that the server has not confirmed
    /// since, also those that were on their way, the oldest first.
    pub fn gone_unsent(&self) -> &[GoneUnsent] {
        &self.gone_unsent
    }

    /// [`Self::gone_unsent`] of an earlier workspace of the same session.
    pub fn restore_gone_unsent(&mut self, gone: Vec<GoneUnsent>) {
        self.gone_unsent = gone;
    }

    /// Message `id` is known to have reached the server, or is pending again.
    pub fn settle_gone(&mut self, id: &str) {
        self.gone_unsent.retain(|g| g.id != id);
    }

    /// Pending messages were dropped with room `rid`, shown as `name`
    /// (its id when no name is known).
    pub(super) fn note_gone(&mut self, rid: &str, name: &str, dropped: Vec<Dropped>) {
        if dropped.is_empty() {
            return;
        }
        let rid: Arc<str> = rid.into();
        let room_name: Option<Arc<str>> = (*name != *rid).then(|| name.into());
        let gone = &mut self.gone_unsent;
        gone.extend(dropped.into_iter().map(|(id, tmid, ts)| GoneUnsent {
            id,
            ts,
            rid: rid.clone(),
            tmid,
            room_name: room_name.clone(),
        }));
        gone.sort_by(|a, b| (a.ts, &a.id).cmp(&(b.ts, &b.id)));
        let over = gone.len().saturating_sub(MAX_GONE_UNSENT);
        gone.drain(..over);
    }

    /// Drops the pending messages of rooms the workspace does not know, for a
    /// host that read them from the disk: call it once the server's rooms are
    /// in ([`crate::cache::account::live`]).
    pub fn drop_unsent_of_unknown_rooms(&mut self) {
        let mut unknown: Vec<String> = (self.outbox.values())
            .map(|i| &i.message.rid)
            .filter(|rid| !self.rooms.contains_key(*rid))
            .cloned()
            .collect();
        unknown.sort_unstable();
        unknown.dedup();
        for rid in unknown {
            self.drop_room_timelines(&rid, rid.clone());
            self.mark(Dirty::TIMELINES);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::Change;
    use super::*;
    use rocketchat::models::{Message, Subscription};

    fn joined(ws: &mut Workspace, rid: &str, name: &str) -> Subscription {
        let sub = Subscription {
            id: format!("s-{rid}"),
            rid: rid.into(),
            name: name.into(),
            ..Default::default()
        };
        ws.apply_subscription(Change::Inserted, sub.clone());
        sub
    }

    fn pending(ws: &mut Workspace, rid: &str, id: &str, at: i64) -> Message {
        let m = Message {
            id: id.into(),
            rid: rid.into(),
            msg: "text".into(),
            ts: RcDate::from_millis(at),
            ..Default::default()
        };
        ws.add_pending(m.clone());
        m
    }

    fn ids(ws: &Workspace) -> Vec<&str> {
        ws.gone_unsent().iter().map(|g| g.id.as_str()).collect()
    }

    /// Named in the order of writing, with the name the room had, until the
    /// server's copy comes (hidden or in a page too) or the same id is written
    /// again; the room's return alone changes nothing.
    #[test]
    fn a_message_dropped_with_its_room_stays_known() {
        let mut ws = Workspace::new();
        let sub = joined(&mut ws, "R1", "general");
        let m = pending(&mut ws, "R1", "c", 3);
        let hidden = pending(&mut ws, "R1", "a", 1);
        pending(&mut ws, "R1", "b", 2);
        ws.apply_subscription(Change::Removed, sub.clone());
        assert_eq!(ws.outbox_items().count(), 0);
        assert_eq!(ids(&ws), ["a", "b", "c"]);
        let names = ws.gone_unsent().iter().map(|g| g.room_name.as_deref());
        assert!(names.eq([Some("general"); 3]));

        ws.apply_subscription(Change::Inserted, sub);
        assert_eq!(ids(&ws), ["a", "b", "c"]);
        ws.apply_message(Message {
            hidden: Some(true),
            ..hidden
        });
        assert_eq!(ids(&ws), ["b", "c"]);
        pending(&mut ws, "R1", "b", 2);
        assert_eq!(ids(&ws), ["c"]);
        ws.open_room("R1");
        let (cursor, ticket) = ws.begin_load_older_ticket("R1").unwrap();
        assert!(ws.finish_load_older_ticket("R1", ticket, cursor, Ok(vec![m])));
        assert!(ids(&ws).is_empty());
    }

    /// The server deletes only what it had.
    #[test]
    fn a_deletion_settles_one() {
        let mut ws = Workspace::new();
        let sub = joined(&mut ws, "R1", "general");
        pending(&mut ws, "R1", "a", 1);
        ws.apply_subscription(Change::Removed, sub);
        ws.apply_message_deleted("R1", "a");
        assert!(ids(&ws).is_empty());
    }

    /// A room without a name, or not known at all, gives none.
    #[test]
    fn no_id_stands_for_a_name() {
        let mut ws = Workspace::new();
        let sub = joined(&mut ws, "R1", "");
        pending(&mut ws, "R1", "a", 1);
        pending(&mut ws, "R2", "b", 2);
        ws.apply_subscription(Change::Removed, sub);
        assert_eq!(ids(&ws), ["a"]);
        ws.drop_unsent_of_unknown_rooms();
        assert_eq!(ids(&ws), ["a", "b"]);
        assert!(ws.gone_unsent().iter().all(|g| g.room_name.is_none()));
    }

    #[test]
    fn a_threads_message_keeps_its_thread() {
        let mut ws = Workspace::new();
        let sub = joined(&mut ws, "R1", "general");
        pending(&mut ws, "R1", "a", 1);
        ws.add_pending(Message {
            id: "b".into(),
            rid: "R1".into(),
            tmid: Some("t".into()),
            ts: RcDate::from_millis(2),
            ..Default::default()
        });
        ws.apply_subscription(Change::Removed, sub);
        let threads = ws.gone_unsent().iter().map(|g| g.tmid.as_deref());
        assert!(threads.eq([None, Some("t")]));
    }

    #[test]
    fn the_newest_are_kept() {
        let mut ws = Workspace::new();
        let sub = joined(&mut ws, "R1", "general");
        for i in 0..=MAX_GONE_UNSENT {
            pending(&mut ws, "R1", &format!("m{i}"), i as i64);
        }
        ws.apply_subscription(Change::Removed, sub);
        assert_eq!(ids(&ws).len(), MAX_GONE_UNSENT);
        assert_eq!(ids(&ws)[0], "m1");
    }
}
