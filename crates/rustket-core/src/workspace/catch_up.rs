//! The catch-up time of open rooms (`Timeline::last_updated_at`): from what
//! a resync's `chat.syncMessages` asks. It means "the client holds every
//! change of the loaded window up to here", never "the newest thing seen":
//! while events may be missing (from a lost connection or stream, a resync
//! or a new session on) stream messages do not move it, until a catch-up
//! that started after the last such sign ends for the room.

use std::collections::BTreeSet;

use rocketchat::session::{ResyncReason, streams};

use crate::sync::RoomSync;
use crate::timeline::newest_update;

use super::Workspace;

/// Signs of missed events and the catch-ups that answer them.
#[derive(Debug, Clone, Default)]
pub(super) struct CatchUp {
    /// Number of signs so far.
    generation: u64,
    /// The last sign was a loss (a connection or a stream down, a `Resync`
    /// while either lasts): stream messages may still be missing. Cleared by
    /// a sign that the streams are whole again (a `Resync` when neither
    /// lasts, a new session's `Ready`).
    missing: bool,
    /// The connection was lost and its subscriptions are not all renewed
    /// yet: set by the loss and by a `Resync` sent before they are
    /// (`complete: false`), cleared by the session's `Resync` once they are
    /// (or a new session's `Ready`). A `Lagged`, `Overflow` or `TokenRefused`
    /// `Resync` leaves it as it is.
    renewing: bool,
    /// The session's last `Degraded` named a stream that brings timeline
    /// changes of every room ([`Feeds::Every`]); cleared by one that names
    /// none (or a new session's `Ready`).
    down: bool,
    /// The rooms whose own streams are down: set by a `Degraded` that names
    /// them ([`Feeds::Room`]), cleared by the next one that does not (or a
    /// new session's `Ready`).
    down_rooms: BTreeSet<String>,
    /// The open rooms that may lack what their own streams would have
    /// brought: set while a room is one of `down_rooms`, cleared by the first
    /// resync that starts after it is none (the session sends a `Resync`
    /// once the streams are back), or when the room is closed.
    behind: BTreeSet<String>,
    /// The generation in which the open rooms' times were last read for a
    /// resync while the streams were whole ([`crate::sync::driver::room_marks`]).
    read: Option<u64>,
    /// Number of connections lost and made so far.
    link: u64,
    /// `link` when the last initial load or resync started, and when the
    /// last one that arrived did.
    asked: u64,
    arrived: u64,
    /// `link` as of the last sign that stands for another connection: not
    /// that of a `Reconnected` sent again once the streams are whole.
    made: u64,
    /// Number of signs so far that a change of some room may have been missed:
    /// a connection lost, a new session, every `Resync`, a stream that brings
    /// the rooms ([`brings_rooms`]) down or back.
    missed: u64,
    /// `missed` when the last initial load or resync started, and when the
    /// last one that arrived did.
    missed_asked: u64,
    missed_arrived: u64,
    /// The session's last `Degraded` named a stream that brings the rooms;
    /// cleared as `down` is.
    rooms_down: bool,
    /// The connection's `Reconnected` came before its streams were whole:
    /// another one follows on the same connection.
    announced: bool,
}

impl Workspace {
    /// The connection was lost: events may have been missed and may still
    /// be. Every open room keeps its catch-up time until a resync that starts
    /// after the streams are whole again brings it up to date.
    pub(crate) fn connection_lost(&mut self) {
        self.catch_up.renewing = true;
        self.catch_up.missed += 1;
        self.new_link();
        self.catch_up_sign(true);
    }

    /// The session's set of streams that are down (`Degraded`). One that
    /// brings timeline changes is a loss, a room's own stream for that room
    /// alone; the end of it is not a sign (the session's `Resync` follows
    /// when a stream is back).
    pub(crate) fn streams_down(&mut self, streams: &[String]) {
        let rooms_down = streams.iter().any(|s| brings_rooms(s));
        if rooms_down || self.catch_up.rooms_down {
            self.catch_up.missed += 1;
        }
        self.catch_up.rooms_down = rooms_down;
        self.catch_up.down = false;
        self.catch_up.down_rooms.clear();
        for s in streams {
            match feeds_timelines(s) {
                Feeds::Every => self.catch_up.down = true,
                Feeds::Room(rid) => {
                    self.catch_up.down_rooms.insert(rid.to_owned());
                }
                Feeds::Nothing => {}
            }
        }
        for rid in &self.catch_up.down_rooms {
            if let Some(t) = self.timelines.get_mut(rid) {
                t.hold();
                self.catch_up.behind.insert(rid.clone());
            }
        }
        if self.catch_up.down {
            self.catch_up_sign(true);
        }
    }

    /// Whether the timeline of `rid`, opened now, is held: events may be
    /// missing, of every room or of this one.
    pub(super) fn holds_opened(&mut self, rid: &str) -> bool {
        let down = self.catch_up.down_rooms.contains(rid);
        if down {
            self.catch_up.behind.insert(rid.to_owned());
        }
        down || !self.streams_are_whole()
    }

    /// The timeline of `rid` is closed: nothing of it is missing any more.
    pub(super) fn forget_behind(&mut self, rid: &str) {
        self.catch_up.behind.remove(rid);
    }

    /// A `Resync`: events may have been missed. The streams are whole from
    /// now on unless the connection's subscriptions are not all renewed
    /// (`complete: false`, or none since the loss for a `Lagged`, `Overflow`
    /// or `TokenRefused` one) or the stream of every room's messages is down.
    pub(crate) fn resync_sign(&mut self, reason: &ResyncReason, complete: bool) {
        self.catch_up.missed += 1;
        if !complete {
            self.catch_up.renewing = true;
        } else if matches!(
            reason,
            ResyncReason::Reconnected | ResyncReason::StreamsRestored
        ) {
            self.catch_up.renewing = false;
        }
        if matches!(reason, ResyncReason::Reconnected) {
            if self.catch_up.announced {
                self.catch_up.link += 1;
            } else {
                self.new_link();
            }
            self.catch_up.announced = !complete;
        }
        let missing = self.catch_up.renewing || self.catch_up.down;
        self.catch_up_sign(missing);
    }

    /// A new session is ready: what happened before it was not streamed; its
    /// streams are subscribed (its own `Degraded` follows if one is down).
    pub(crate) fn session_ready(&mut self) {
        self.catch_up.renewing = false;
        self.catch_up.down = false;
        self.catch_up.down_rooms.clear();
        self.catch_up.behind.clear();
        self.catch_up.rooms_down = false;
        self.catch_up.missed += 1;
        self.rooms_said.new_session();
        self.new_link();
        self.catch_up_sign(false);
    }

    /// A connection was lost or made.
    fn new_link(&mut self) {
        self.catch_up.link += 1;
        self.catch_up.made = self.catch_up.link;
        self.catch_up.announced = false;
    }

    /// Changes whenever the connection is lost or made. The session gives
    /// its REST client new connections at a loss, so what was asked under
    /// another number may hang on a dead one.
    pub fn connection_number(&self) -> u64 {
        self.catch_up.made
    }

    /// The last initial load or resync started before the connection was
    /// lost or made anew.
    pub fn sync_is_outlived(&self) -> bool {
        self.catch_up.asked < self.catch_up.made
    }

    /// An initial load or a resync starts (for a resync
    /// [`crate::sync::driver::room_marks`] notes it).
    pub fn note_sync_started(&mut self) {
        self.catch_up.asked = self.catch_up.link;
        self.catch_up.missed_asked = self.catch_up.missed;
    }

    /// The initial load or the resync's delta arrived.
    pub(crate) fn note_sync_arrived(&mut self) {
        self.catch_up.arrived = self.catch_up.asked;
        self.catch_up.missed_arrived = self.catch_up.missed_asked;
    }

    /// The rooms are as the server had them after this connection was made:
    /// a load or resync that started since has arrived. What is decided by
    /// a room's state with nobody watching (whether a message goes out
    /// encrypted) waits for it. Events missed on a connection that lasts do
    /// not count: [`Self::rooms_are_live`].
    pub fn is_up_to_date(&self) -> bool {
        self.catch_up.arrived == self.catch_up.link
    }

    /// A live connection keeps the rooms current, and what was missed before
    /// it or on it has arrived: no stream that brings the rooms is down, and a
    /// load or resync that started after the last sign of missed events (a
    /// `Resync`, such a stream back) has arrived, the subscriptions of the
    /// connection renewed. Otherwise a room may have changed unseen. Another
    /// stream counts while it is down after a reconnect, until all are renewed,
    /// and on a connection that lasts once one came back before it: the session
    /// does not name those still pending. Only for a decision that can ask the
    /// server instead: a stream may stay down for long.
    pub fn rooms_are_live(&self) -> bool {
        let c = &self.catch_up;
        *self.connection() == super::ConnectionState::Connected
            && self.is_up_to_date()
            && !c.renewing
            && !c.rooms_down
            && c.missed_arrived == c.missed
    }

    fn catch_up_sign(&mut self, missing: bool) {
        self.catch_up.generation += 1;
        self.catch_up.missing = missing;
        for t in self.timelines.values_mut() {
            t.hold();
        }
    }

    /// The streams have been whole since the last sign: what arrives now
    /// misses nothing.
    pub(super) fn streams_are_whole(&self) -> bool {
        !self.catch_up.missing
    }

    /// The generation of a request started now that sees everything after
    /// it (streams whole), else `None`.
    pub(super) fn whole_generation(&self) -> Option<u64> {
        self.streams_are_whole().then_some(self.catch_up.generation)
    }

    /// No sign since a request of generation `g` started while the streams
    /// were whole.
    pub(super) fn whole_since(&self, g: Option<u64>) -> bool {
        g.is_some() && g == self.whole_generation()
    }

    /// [`Self::whole_since`] for room `rid`, whose own streams may be missing
    /// something.
    pub(super) fn room_whole_since(&self, rid: &str, g: Option<u64>) -> bool {
        self.whole_since(g) && !self.catch_up.behind.contains(rid)
    }

    /// The open rooms' times are read for a resync's room syncs, which bring
    /// what the rooms whose streams are back have missed.
    pub(crate) fn note_room_marks_read(&mut self) {
        self.catch_up.read = self.whole_generation();
        let down = &self.catch_up.down_rooms;
        self.catch_up.behind.retain(|rid| down.contains(rid));
    }

    /// Room `rid` is still catching up after a resync whose times were read
    /// with the streams whole and no sign since: its room sync failed, or it
    /// had no time then, and no first page asked since will end it (an older
    /// page does not). No further resync is coming for it (one is for a room
    /// whose own streams are down).
    pub(crate) fn left_behind(&self, rid: &str) -> bool {
        self.timelines.get(rid).is_some_and(|t| {
            t.is_held()
                && self.room_whole_since(rid, self.catch_up.read)
                && !(t.pagination.loading_before
                    && !t.pagination.loaded
                    && self.whole_since(t.request_whole()))
        })
    }

    /// Applies one room sync of a resync, asked from the room's catch-up
    /// time: it brought every change of the room since, so that time moves
    /// to its newest change, a refused one included (else every resync would
    /// ask for it again); when no sign came since its times were read while
    /// the streams were whole, its own too, the room's catch-up ends.
    pub(crate) fn apply_resync_room(&mut self, s: RoomSync) {
        let rid = s.rid.clone();
        let newest = newest_update(&s.updated).max(s.raw_newest_updated);
        let epoch = self.timelines.get(&rid).map(|t| t.epoch());
        let ends = self.room_whole_since(&rid, self.catch_up.read);
        self.apply_room_sync(s);
        let Some(t) = self.timelines.get_mut(&rid) else {
            return;
        };
        // A timeline reset by this sync has nothing it can trust yet: its
        // first page gives it a time.
        if Some(t.epoch()) == epoch && t.last_updated_at().is_some() {
            t.advance(newest);
        }
        if ends {
            t.release();
        }
    }
}

/// Whether stream `name` (as in `Degraded`) brings what the rooms of the
/// workspace and their encryption go by: the rooms, the subscriptions, the
/// settings.
fn brings_rooms(name: &str) -> bool {
    let Some((stream, event)) = name.split_once(':') else {
        return false;
    };
    match stream {
        streams::NOTIFY_USER => matches!(
            event.rsplit_once('/'),
            Some((_, "rooms-changed" | "subscriptions-changed"))
        ),
        streams::NOTIFY_ALL => event == "public-settings-changed",
        _ => false,
    }
}

/// Whose timelines a stream changes.
#[derive(Debug, PartialEq, Eq)]
enum Feeds<'a> {
    Nothing,
    Room(&'a str),
    Every,
}

/// Whether events of stream `name` (`"<stream>:<event>"`, as in `Degraded`)
/// change a timeline in a way `chat.syncMessages` brings back: the message
/// streams and a room's deletions, imports and read marks.
fn feeds_timelines(name: &str) -> Feeds<'_> {
    if let Some(event) = name
        .strip_prefix(streams::NOTIFY_ROOM)
        .and_then(|rest| rest.strip_prefix(':'))
    {
        return match event.rsplit_once('/') {
            Some((
                rid,
                "deleteMessage" | "deleteMessageBulk" | "messagesImported" | "messagesRead",
            )) => Feeds::Room(rid),
            _ => Feeds::Nothing,
        };
    }
    match name.strip_prefix(streams::ROOM_MESSAGES) {
        Some(rest) if rest.starts_with(':') => Feeds::Every,
        _ => Feeds::Nothing,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::{Feeds, ResyncReason, Workspace, feeds_timelines};

    #[test]
    fn timeline_streams() {
        assert_eq!(
            feeds_timelines("stream-room-messages:__my_messages__"),
            Feeds::Every
        );
        for s in [
            "stream-notify-room:r1/deleteMessage",
            "stream-notify-room:r1/deleteMessageBulk",
            "stream-notify-room:r1/messagesImported",
            "stream-notify-room:r1/messagesRead",
        ] {
            assert_eq!(feeds_timelines(s), Feeds::Room("r1"), "{s}");
        }
        for s in [
            "stream-notify-room:r1/user-activity",
            "stream-notify-room-users:r1/deleteMessage",
            "stream-notify-user:me/notification",
            "stream-notify-logged:user-status",
            "stream-room-messages-x:y",
        ] {
            assert_eq!(feeds_timelines(s), Feeds::Nothing, "{s}");
        }
    }

    /// A `Reconnected` that follows on the same connection, once its streams
    /// are whole, is a sign of missed events but no new connection: what was
    /// asked since the first is not outlived.
    #[test]
    fn the_connection_number_follows_the_connection() {
        let reconnected = |ws: &mut Workspace, complete| {
            ws.resync_sign(&ResyncReason::Reconnected, complete);
        };
        let mut ws = Workspace::new();
        ws.session_ready();
        ws.note_sync_started();
        assert!(!ws.sync_is_outlived());
        let mut last = ws.connection_number();
        ws.connection_lost();
        assert!(ws.sync_is_outlived());
        assert_ne!(std::mem::replace(&mut last, ws.connection_number()), last);
        ws.note_sync_started();
        reconnected(&mut ws, false);
        assert!(ws.sync_is_outlived(), "asked while it was down");
        assert_ne!(ws.connection_number(), last);
        last = ws.connection_number();
        ws.note_sync_started();
        ws.note_sync_arrived();
        reconnected(&mut ws, true);
        assert_eq!(ws.connection_number(), last);
        assert!(!ws.sync_is_outlived());
        assert!(!ws.is_up_to_date(), "the streams were not whole");
        ws.resync_sign(&ResyncReason::Overflow, true);
        assert_eq!(ws.connection_number(), last);
        reconnected(&mut ws, true);
        assert_ne!(ws.connection_number(), last);
    }

    /// Rooms are live once what the connection missed has arrived, and only
    /// while it lasts.
    #[test]
    fn rooms_are_live_after_the_sync_of_a_connection() {
        use super::super::ConnectionState as C;
        let mut ws = Workspace::new();
        assert!(!ws.rooms_are_live());
        ws.session_ready();
        ws.apply_connection(C::Connected);
        assert!(!ws.rooms_are_live());
        ws.note_sync_started();
        ws.note_sync_arrived();
        assert!(ws.rooms_are_live());
        ws.apply_connection(C::Disconnected);
        assert!(!ws.rooms_are_live(), "suspended");
        ws.apply_connection(C::Connected);
        ws.connection_lost();
        assert!(!ws.rooms_are_live());
    }

    /// Events missed on a connection that lasts: the rooms are live again once
    /// a sync that started after the last sign has arrived and no stream that
    /// brings them is down. `is_up_to_date`, which sends wait for, stays.
    /// Seen red with the connection alone.
    #[test]
    fn rooms_are_not_live_while_events_may_be_missing() {
        use super::super::ConnectionState as C;
        let live = || {
            let mut ws = Workspace::new();
            ws.session_ready();
            ws.apply_connection(C::Connected);
            ws.note_sync_started();
            ws.note_sync_arrived();
            assert!(ws.rooms_are_live());
            ws
        };
        let sync = |ws: &mut Workspace| {
            ws.note_sync_started();
            ws.note_sync_arrived();
        };
        for reason in [
            ResyncReason::Overflow,
            ResyncReason::Lagged {
                stream: "s".into(),
                dropped: 1,
            },
            ResyncReason::StreamsRestored,
            ResyncReason::TokenRefused,
        ] {
            let mut ws = live();
            // One that runs already does not count.
            ws.note_sync_started();
            ws.resync_sign(&reason, true);
            assert!(!ws.rooms_are_live(), "{reason:?}");
            ws.note_sync_arrived();
            assert!(!ws.rooms_are_live(), "{reason:?}");
            assert!(ws.is_up_to_date(), "{reason:?}");
            sync(&mut ws);
            assert!(ws.rooms_are_live(), "{reason:?}");
        }
        // Resynced before the subscriptions were all renewed: once more after.
        let mut ws = live();
        ws.connection_lost();
        ws.resync_sign(&ResyncReason::Reconnected, false);
        sync(&mut ws);
        assert!(ws.is_up_to_date() && !ws.rooms_are_live());
        ws.resync_sign(&ResyncReason::Reconnected, true);
        assert!(!ws.rooms_are_live());
        sync(&mut ws);
        assert!(ws.rooms_are_live());
        for name in [
            "stream-notify-user:me/rooms-changed",
            "stream-notify-user:me/subscriptions-changed",
            "stream-notify-all:public-settings-changed",
        ] {
            let mut ws = live();
            ws.streams_down(&[name.to_owned()]);
            assert!(!ws.rooms_are_live(), "{name}");
            sync(&mut ws);
            assert!(!ws.rooms_are_live(), "{name} is still down");
            ws.streams_down(&[]);
            assert!(!ws.rooms_are_live(), "{name}: before its resync");
            assert!(ws.is_up_to_date(), "{name}");
            ws.resync_sign(&ResyncReason::StreamsRestored, true);
            sync(&mut ws);
            assert!(ws.rooms_are_live(), "{name}");
            ws.streams_down(&[name.to_owned()]);
            ws.session_ready();
            sync(&mut ws);
            assert!(ws.rooms_are_live(), "{name}: a new session");
        }
        for name in [
            "stream-room-messages:__my_messages__",
            "stream-room-messages:r1",
            "stream-notify-room:r1/deleteMessage",
            "stream-notify-user:me/notification",
            "stream-notify-logged:user-status",
        ] {
            let mut ws = live();
            ws.streams_down(&[name.to_owned()]);
            assert!(ws.rooms_are_live(), "{name}");
        }
    }

    /// The bulk unset of `messagesRead` moves `_updatedAt`, so a sync from a
    /// held catch-up time brings back what a lost event would have said.
    #[test]
    fn messages_read_stream_feeds_timelines() {
        let mut ws = Workspace::new();
        ws.open_room("r1");
        assert!(!ws.timeline("r1").unwrap().is_held());
        ws.streams_down(&["stream-notify-room:r1/messagesRead".to_owned()]);
        assert!(ws.timeline("r1").unwrap().is_held());
    }
}
