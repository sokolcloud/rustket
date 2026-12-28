//! Scheduled messages of the workspace (`crate::scheduled`).

use std::collections::HashMap;

use rocketchat::RcDate;

use crate::e2e::outgoing;
use crate::scheduled::{Due, Scheduled, ScheduledQueue};

use super::timelines::time_after;
use super::{Dirty, Seal, Workspace};

impl Workspace {
    /// The account's scheduled messages.
    pub fn scheduled(&self) -> &ScheduledQueue {
        &self.scheduled
    }

    /// Schedules a new local message ([`Self::new_local_message`]) for
    /// `send_at` (UTC ms). In an encrypted room it is sealed
    /// ([`Self::seal_text`]).
    pub fn schedule_message(&mut self, message: rocketchat::models::Message, send_at: i64) {
        self.seal_text(&message.id, &message.rid);
        self.scheduled.insert(Scheduled::new(message, send_at));
        self.mark(Dirty::SCHEDULED);
    }

    /// Puts back an entry read from the offline cache (unless one with its
    /// id is there).
    pub fn restore_scheduled(&mut self, s: Scheduled) {
        if self.scheduled.get(s.id()).is_some() {
            return;
        }
        self.scheduled.insert(s);
        self.mark(Dirty::SCHEDULED);
    }

    /// A due message (its pending entry `message`) failed for good: it
    /// leaves the outbox and its timeline and waits again with the
    /// scheduled ones as missed, for the user to send, reschedule or
    /// delete. Its send time is its local time (when it fell due).
    pub fn return_failed_scheduled(&mut self, message: rocketchat::models::Message, error: &str) {
        let (rid, tmid, id) = (
            message.rid.clone(),
            message.tmid.clone(),
            message.id.clone(),
        );
        let seal = self.seals.get(&id).copied();
        self.discard_pending(&rid, tmid.as_deref(), &id);
        if let Some(seal) = seal {
            self.seals.insert(id, seal);
        }
        let send_at = message
            .ts
            .map(|t| t.timestamp_millis())
            .unwrap_or_else(|| chrono::Utc::now().timestamp_millis());
        self.scheduled
            .insert(Scheduled::failed(message, send_at, error.to_owned()));
        self.mark(Dirty::SCHEDULED);
    }

    pub fn reschedule(&mut self, id: &str, at_ms: i64) -> bool {
        let done = self.scheduled.reschedule(id, at_ms);
        if done {
            self.mark(Dirty::SCHEDULED);
        }
        done
    }

    /// Replaces the text of a scheduled message. A new text counts as written
    /// now: in an encrypted room it is sealed ([`Self::seal_text`]), also in
    /// one that cannot be sent to at the moment.
    pub fn set_scheduled_text(&mut self, id: &str, text: &str) -> bool {
        let done = self.scheduled.set_text(id, text);
        if done {
            if let Some(rid) = self.scheduled.get(id).map(|s| s.message.rid.clone()) {
                if matches!(outgoing::mode(self, &rid), outgoing::Mode::Blocked) {
                    let seal = match outgoing::blocked(self, &rid) {
                        outgoing::Blocked::Ask(why) => Seal::Question(why),
                        outgoing::Blocked::NoKey if !outgoing::settings(self).allow_unencrypted => {
                            Seal::Encrypted
                        }
                        // The room may turn out to be a plain one.
                        _ => Seal::Asks,
                    };
                    self.set_seal(id, seal);
                } else {
                    self.seal_text(id, &rid);
                }
            }
            self.mark(Dirty::SCHEDULED);
        }
        done
    }

    pub fn remove_scheduled(&mut self, id: &str) -> Option<Scheduled> {
        let s = self.take_scheduled(id);
        if s.is_some() {
            self.unseal(id);
        }
        s
    }

    fn take_scheduled(&mut self, id: &str) -> Option<Scheduled> {
        let s = self.scheduled.remove(id);
        if s.is_some() {
            self.mark(Dirty::SCHEDULED);
        }
        s
    }

    /// [`ScheduledQueue::catching_up`].
    pub fn scheduled_catching_up(&mut self, now_ms: i64, on: bool) {
        self.scheduled.catching_up(now_ms, on);
    }

    /// Takes the entries due now ([`ScheduledQueue::take_due`]); the ones
    /// taken carry `now_ms` as their local time, in their order and after the
    /// unsent ones of their room (the server stamps the real one).
    pub fn take_due_scheduled(&mut self, now_ms: i64, online: bool) -> Due {
        let mut due = self.scheduled.take_due(now_ms, online);
        if !due.send.is_empty() || !due.missed.is_empty() {
            self.mark(Dirty::SCHEDULED);
        }
        let mut last: HashMap<String, RcDate> = HashMap::new();
        for s in &mut due.send {
            let Some(now) = RcDate::from_millis(now_ms) else {
                continue;
            };
            let rid = &s.message.rid;
            let ts = last
                .get(rid)
                .map_or_else(|| self.local_time(rid, now), |l| time_after(*l, now));
            last.insert(rid.clone(), ts);
            s.message.ts = Some(ts);
        }
        due
    }

    /// Whether scheduled messages are kept on disk (set by the app); new
    /// ones are refused without it, they would be lost on quitting.
    pub fn scheduled_storage(&self) -> bool {
        self.scheduled_storage
    }

    pub fn set_scheduled_storage(&mut self, on: bool) {
        self.scheduled_storage = on;
    }

    /// Scheduled messages dropped because their room went (left, removed):
    /// `(room name, count)`, once.
    pub fn take_dropped_scheduled(&mut self) -> Vec<(String, usize)> {
        std::mem::take(&mut self.dropped_scheduled)
    }

    /// Messages that waited or had failed, dropped because their room went:
    /// `(room name, count)`, once.
    pub fn take_dropped_unsent(&mut self) -> Vec<(String, usize)> {
        std::mem::take(&mut self.dropped_unsent)
    }

    /// Keeps entry `id` (one with an open edit or reschedule dialog) from
    /// going out; every other entry is released.
    pub fn hold_scheduled(&mut self, id: Option<&str>) {
        if self.scheduled.hold_only(id) {
            self.mark(Dirty::SCHEDULED);
        }
    }

    /// Records the status the user chose (`users.setStatus` succeeded):
    /// `statusDefault` and the shown status and text.
    pub fn apply_my_status(&mut self, status: rocketchat::models::UserStatus, text: Option<&str>) {
        let Some(uid) = self.user_id().map(str::to_owned) else {
            return;
        };
        let username = self.username().map(str::to_owned);
        if let Some(me) = self.me.as_mut() {
            me.status_default = Some(status);
        }
        self.apply_user_status(&uid, username.as_deref(), status, text);
    }

    /// When the server clears user `uid`'s status (`statusExpiresAt`: set
    /// here, by another client, or cleared by the server). Only the current
    /// user's is kept.
    pub fn apply_status_expiry(&mut self, uid: &str, at: Option<RcDate>) {
        if self.user_id() != Some(uid) {
            return;
        }
        if let Some(me) = self.me.as_mut()
            && me.status_expires_at != at
        {
            me.status_expires_at = at;
            self.mark(Dirty::ME);
        }
    }

    /// When the server clears the current user's status, if that is still
    /// ahead of `now_ms`.
    pub fn my_status_expiry(&self, now_ms: i64) -> Option<RcDate> {
        self.me
            .as_ref()?
            .status_expires_at
            .filter(|at| at.timestamp_millis() > now_ms)
    }

    /// Whether the server clears statuses itself (`users.setStatus` takes
    /// `expiresAt`): Rocket.Chat [`STATUS_EXPIRY_SINCE`] or later, or the
    /// user has a server-side expiry already. Otherwise "Clear after" is
    /// done by this app (`crate::quiet::StatusExpiry`).
    ///
    /// [`STATUS_EXPIRY_SINCE`]: rocketchat::rest::STATUS_EXPIRY_SINCE
    pub fn status_expiry_on_server(&self) -> bool {
        self.me
            .as_ref()
            .is_some_and(|m| m.status_expires_at.is_some())
            || self
                .server_version()
                .is_some_and(|v| v >= rocketchat::rest::STATUS_EXPIRY_SINCE)
    }

    /// The status the user chose (`crate::quiet::chosen_status`).
    pub fn my_chosen_status(&self) -> Option<rocketchat::models::UserStatus> {
        crate::quiet::chosen_status(
            self.me.as_ref().and_then(|m| m.status_default),
            self.my_status(),
        )
    }

    /// Takes one entry out to be sent now, whatever its time.
    pub fn take_scheduled_now(&mut self, id: &str, now_ms: i64) -> Option<Scheduled> {
        let mut s = self.take_scheduled(id)?;
        if let Some(now) = RcDate::from_millis(now_ms) {
            s.message.ts = Some(self.local_time(&s.message.rid, now));
        }
        Some(s)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use rocketchat::models::{Room, Subscription, UserStatus};

    use crate::sync::InitialData;
    use crate::timeline::WaitFor;
    use crate::workspace::{Change, Workspace};

    #[test]
    fn leaving_a_room_reports_its_dropped_messages() {
        let mut ws = Workspace::new();
        ws.apply_initial(InitialData {
            me: rocketchat::models::User {
                id: "me".into(),
                username: Some("me".into()),
                ..Default::default()
            },
            subscriptions: vec![Subscription {
                id: "s1".into(),
                rid: "R1".into(),
                name: "general".into(),
                ..Default::default()
            }],
            rooms: vec![Room {
                id: "R1".into(),
                name: Some("general".into()),
                ..Default::default()
            }],
            ..Default::default()
        });
        for t in ["a", "b"] {
            let m = ws.new_local_message("R1", t, None, false);
            ws.schedule_message(m, 1_000);
        }
        let m = ws.new_local_message("R2", "c", None, false);
        ws.schedule_message(m, 1_000);
        ws.apply_subscription(
            Change::Removed,
            Subscription {
                rid: "R1".into(),
                ..Default::default()
            },
        );
        assert_eq!(ws.scheduled().len(), 1);
        assert_eq!(ws.take_dropped_scheduled(), [("general".to_owned(), 2)]);
        assert!(ws.take_dropped_scheduled().is_empty());
    }

    /// A room gone from a later initial load (left while the app was off)
    /// is reported by its name, not its id.
    #[test]
    fn a_room_gone_from_the_initial_load_is_reported_by_name() {
        let me = rocketchat::models::User {
            id: "me".into(),
            username: Some("me".into()),
            ..Default::default()
        };
        let mut ws = Workspace::new();
        ws.apply_initial(InitialData {
            me: me.clone(),
            subscriptions: vec![Subscription {
                id: "s1".into(),
                rid: "R1".into(),
                name: "general".into(),
                ..Default::default()
            }],
            rooms: vec![Room {
                id: "R1".into(),
                name: Some("general".into()),
                ..Default::default()
            }],
            ..Default::default()
        });
        let m = ws.new_local_message("R1", "a", None, false);
        ws.schedule_message(m, 1_000);
        for (id, waits) in [("w", true), ("s", false)] {
            let mut m = ws.new_local_message("R1", "b", None, false);
            m.id = id.into();
            ws.add_pending(m);
            if waits {
                ws.mark_pending_waiting("R1", None, id, WaitFor::Connection);
            }
        }
        ws.apply_initial(InitialData {
            me,
            ..Default::default()
        });
        assert!(ws.scheduled().is_empty());
        assert_eq!(ws.take_dropped_scheduled(), [("general".to_owned(), 1)]);
        // One on its way is not told: it may arrive.
        assert_eq!(ws.take_dropped_unsent(), [("general".to_owned(), 1)]);
        assert!(ws.take_dropped_unsent().is_empty());
    }

    #[test]
    fn the_chosen_status_is_recorded() {
        let mut ws = Workspace::new();
        ws.apply_me(rocketchat::models::User {
            id: "me".into(),
            username: Some("me".into()),
            status: Some(UserStatus::Offline),
            ..Default::default()
        });
        assert_eq!(ws.my_chosen_status(), None, "offline: not known");
        ws.apply_my_status(UserStatus::Busy, None);
        assert_eq!(ws.my_chosen_status(), Some(UserStatus::Busy));
        assert_eq!(ws.me().unwrap().status_default, Some(UserStatus::Busy));
    }
}
