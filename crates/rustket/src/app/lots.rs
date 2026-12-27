//! A lot of a session's events: applied one after the other, with one pass
//! ([`App::pass`]) after them all. Where a pass between two of them would leave
//! another end, it runs there too, or the part of it that compares before and
//! after does ([`App::between_events`]).

use std::collections::HashSet;

use iced::Task;
use rocketchat::session::{ChangeKind, SessionEvent};
use rustket_core::{Dirty, ServerId};

use super::App;
use crate::message::Message;
use crate::room::UpdateCtx;
use crate::session::{Lot, ServerEvent};
use crate::workspace::ServerState;

/// What the events since the last pass did.
#[derive(Default)]
struct SincePass {
    /// One was applied.
    applied: bool,
    /// Rooms whose record or subscription changed.
    changed: HashSet<String>,
    /// Rooms that went.
    removed: HashSet<String>,
}

impl SincePass {
    fn note(&mut self, ev: &ServerEvent) {
        self.applied = true;
        self.removed.extend(removed_room(ev).map(str::to_owned));
        if let ServerEvent::Event(e) = ev {
            match &**e {
                SessionEvent::SubscriptionChanged { sub, .. } => {
                    self.changed.insert(sub.rid.clone());
                }
                SessionEvent::RoomChanged { room, .. } => {
                    self.changed.insert(room.id.clone());
                }
                _ => {}
            }
        }
    }

    /// Whether the pass owed for the events so far has to run before `ev`.
    fn is_due_before(&self, ev: &ServerEvent) -> bool {
        use SessionEvent as E;
        if !self.applied {
            return false;
        }
        let ServerEvent::Event(e) = ev else {
            // The end of the session: what was learnt is kept, and read marks
            // go out while it is there.
            return !matches!(ev, ServerEvent::Ready(_));
        };
        match &**e {
            // The workspace goes, and with it what no pass has saved.
            E::LoggedOut { .. } | E::ForceLogout { .. } => true,
            // A room that comes back is a new one: its view and its keys go
            // first.
            E::SubscriptionChanged { sub, .. } => self.removed.contains(&sub.rid),
            E::RoomChanged { room, .. } => self.removed.contains(&room.id),
            // The encryption gets the request at once, the room's key with the
            // pass.
            E::E2EKeyRequest { rid, .. } => self.changed.contains(rid),
            _ => false,
        }
    }
}

fn removed_room(ev: &ServerEvent) -> Option<&str> {
    let ServerEvent::Event(e) = ev else {
        return None;
    };
    match &**e {
        SessionEvent::SubscriptionChanged {
            kind: ChangeKind::Removed,
            sub,
        } => Some(&sub.rid),
        SessionEvent::RoomChanged {
            kind: ChangeKind::Removed,
            room,
        } => Some(&room.id),
        _ => None,
    }
}

/// The room whose messages, counts or read marks `ev` may change.
fn room_of(ev: &ServerEvent) -> Option<&str> {
    use SessionEvent as E;
    let ServerEvent::Event(e) = ev else {
        return None;
    };
    match &**e {
        E::Message { message, .. } | E::EphemeralMessage(message) => Some(&message.rid),
        E::Notification(n) => Some(&n.payload.rid),
        E::SubscriptionChanged { sub, .. } => Some(&sub.rid),
        E::RoomChanged { room, .. } => Some(&room.id),
        E::MessageDeleted { rid, .. } | E::MessagesRead { rid, .. } => Some(rid),
        E::MessagesDeletedBulk(b) => Some(&b.rid),
        _ => None,
    }
}

/// What the omnichannel state is computed from: it judges the next event by it.
fn omni_inputs(s: &ServerState) -> u64 {
    s.workspace
        .revision(Dirty::ME | Dirty::SETTINGS | Dirty::PERMISSIONS | Dirty::ROLES)
}

impl App {
    /// The server is there, signed in and on the session `generation`.
    fn session_state(&self, sid: &ServerId, generation: u64) -> Option<&ServerState> {
        self.servers.get(sid).filter(|s| s.is_session(generation))
    }

    pub(super) fn on_server_lot(
        &mut self,
        sid: ServerId,
        generation: u64,
        lot: Lot,
    ) -> Task<Message> {
        let mut tasks = Vec::new();
        let mut since = SincePass::default();
        let mut events = lot.events.into_iter().peekable();
        while let Some(ev) = events.next() {
            if since.is_due_before(&ev) {
                tasks.push(self.pass());
                since = SincePass::default();
            }
            let Some(s) = self.session_state(&sid, generation) else {
                tracing::debug!(server = %sid, "dropping events of an old session");
                break;
            };
            since.note(&ev);
            if events.peek().is_none() {
                // The pass of the message follows.
                tasks.push(self.apply_server_event(&sid, ev));
                break;
            }
            let connection = s.workspace.connection().clone();
            let omni = omni_inputs(s);
            let rid = room_of(&ev).map(str::to_owned);
            let closes = removed_room(&ev).is_some_and(|rid| s.rooms.contains_key(rid));
            tasks.push(self.apply_server_event(&sid, ev));
            let Some(s) = self.session_state(&sid, generation) else {
                continue;
            };
            // Coming back is told by the state before; the view of a room that
            // went takes no more part.
            if closes || *s.workspace.connection() != connection {
                tasks.push(self.pass());
                since = SincePass::default();
                continue;
            }
            if omni_inputs(s) != omni {
                tasks.push(self.omni_after_update());
            }
            if let Some(rid) = rid {
                tasks.push(self.between_events(&sid, &rid));
            }
        }
        Task::batch(tasks)
    }

    fn apply_server_event(&mut self, sid: &ServerId, ev: ServerEvent) -> Task<Message> {
        let omni = self.omni_on_event(sid, &ev);
        Task::batch([omni, self.on_server_event(sid.clone(), ev)])
    }

    /// After an event of room `rid` that others follow: what they may take
    /// back before the pass sees it (a room read and unread again).
    fn between_events(&mut self, sid: &ServerId, rid: &str) -> Task<Message> {
        let Some(s) = self.servers.get_mut(sid) else {
            return Task::none();
        };
        let mut tasks = Vec::new();
        if let Some(rv) = s.rooms.get_mut(rid) {
            let mut ctx = UpdateCtx {
                server_id: &s.id,
                server: &s.url,
                rid,
                workspace: &mut s.workspace,
                session: s.session.as_ref(),
                images: &self.images,
                prefs: &self.config.ui,
            };
            let marks = rv.after_event(&mut ctx);
            tasks.push(Self::room_task(sid, s.generation, rid, marks));
        }
        if s.active_room.as_deref() == Some(rid) {
            super::after_update::track_open(s, &self.config.ui);
        }
        if !self.desktop.notifications.is_empty() {
            let closed = self.desktop.notifications.sync_read(sid, &s.workspace);
            tasks.push(closed.map(Message::Desktop));
        }
        Task::batch(tasks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pass comes before a room that went is told of again, not before the
    /// other rooms of the lot, nor before its first event.
    #[test]
    fn a_room_that_comes_back_waits_for_a_pass() {
        let sub = |kind, rid: &str| {
            let sub = Box::new(super::super::dm_reply_tests::sub(
                rid,
                rid,
                rocketchat::models::RoomType::Channel,
            ));
            ServerEvent::Event(Box::new(SessionEvent::SubscriptionChanged { kind, sub }))
        };
        let mut since = SincePass::default();
        assert!(!since.is_due_before(&ServerEvent::Ended));
        since.note(&sub(ChangeKind::Removed, "a"));
        assert!(!since.is_due_before(&sub(ChangeKind::Inserted, "b")));
        assert!(since.is_due_before(&sub(ChangeKind::Inserted, "a")));
        assert!(since.is_due_before(&ServerEvent::Ended));
    }

    /// The key of a room comes to the encryption before a request for it.
    #[test]
    fn a_request_for_a_key_waits_for_the_rooms_pass() {
        let asks = |rid: &str| {
            ServerEvent::Event(Box::new(SessionEvent::E2EKeyRequest {
                rid: rid.into(),
                key_id: "k".into(),
            }))
        };
        let sub = Box::new(super::super::dm_reply_tests::sub(
            "a",
            "a",
            rocketchat::models::RoomType::Channel,
        ));
        let kind = ChangeKind::Updated;
        let mut since = SincePass::default();
        since.note(&ServerEvent::Event(Box::new(
            SessionEvent::SubscriptionChanged { kind, sub },
        )));
        assert!(since.is_due_before(&asks("a")));
        assert!(!since.is_due_before(&asks("b")));
    }
}
