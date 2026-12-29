use std::time::Instant;

use rocketchat::RcDate;
use rocketchat::models::{
    CustomEmoji, CustomUserStatus, Message, Permission, Role, Room, ServerInfo, Setting,
    Subscription, User, UserStatus,
};

use crate::e2e::memory::Why;
use crate::timeline::{DeliveryState, Timeline};
use crate::uikit::UiKitStore;

use super::{Change, ConnectionState, Dirty, NEW_MESSAGE_WINDOW_MS, Workspace, is_older};

impl Workspace {
    // --- realtime: user, server, settings ---------------------------------------

    /// The current user's document, newer than all that was told before (the
    /// session's own re-reads: [`Self::apply_me_read`]). Its status also
    /// updates the presence cache that [`Self::my_status`] reads.
    pub fn apply_me(&mut self, me: User) {
        self.me_unconfirmed = false;
        self.edit_me(me);
    }

    /// The user's document with what they saved from here. The rest of it, the
    /// status too, is still as it was, so it is no `/me` of the session
    /// ([`Self::me_unconfirmed`]).
    pub fn edit_me(&mut self, me: User) {
        self.me_generation += 1;
        let m = self.realtime.next();
        self.realtime.me = Some(m);
        if me.status.is_some() {
            self.realtime.presence.insert(me.id.clone(), m);
        }
        if let Some(status) = me.status
            && self.presence.update(
                &me.id,
                me.username.as_deref(),
                status,
                Some(me.status_text.as_deref().unwrap_or("")),
            )
        {
            self.mark(Dirty::PRESENCE);
        }
        if self.me.as_ref() != Some(&me) {
            self.me = Some(me);
            self.mark(Dirty::ME);
            // The user, or the service rooms their preferences bind, changed.
            self.refresh_service_data();
        }
    }

    pub fn apply_server_info(&mut self, info: ServerInfo) {
        if self.server_info.as_ref() != Some(&info) {
            self.server_info = Some(info);
            self.mark(Dirty::SERVER_INFO);
        }
    }

    /// A settings stream event. Only public ones are kept: the private stream
    /// (`private-settings-changed`) carries admin-only values in clear, server
    /// secrets included, and this store is written to the offline cache.
    pub fn apply_setting_event(&mut self, change: Change, setting: Setting, public: bool) {
        if public {
            self.apply_setting(change, setting);
        }
    }

    /// Realtime change of a public setting (kept over REST snapshots that
    /// started earlier).
    pub fn apply_setting(&mut self, change: Change, setting: Setting) {
        let m = self.realtime.next();
        let e2e = setting.id == "E2E_Enable";
        match change {
            Change::Removed => {
                self.realtime.settings.insert(setting.id.clone(), (m, None));
                self.settings.remove(&setting.id);
            }
            _ => {
                self.realtime
                    .settings
                    .insert(setting.id.clone(), (m, Some(setting.clone())));
                self.settings.set(setting);
            }
        }
        if e2e {
            self.note_e2e_settings();
        }
        self.mark(Dirty::SETTINGS);
    }

    /// Realtime permission change (kept over REST snapshots that started earlier).
    pub fn apply_permission(&mut self, change: Change, p: Permission) {
        let m = self.realtime.next();
        match change {
            Change::Removed => {
                self.realtime.permissions.insert(p.id.clone(), (m, None));
                self.permissions.remove(&p.id);
            }
            _ => {
                self.realtime
                    .permissions
                    .insert(p.id.clone(), (m, Some(p.roles.clone())));
                if self.permissions.get(&p.id) == Some(&p.roles) {
                    return;
                }
                self.permissions.insert(p.id, p.roles);
            }
        }
        self.mark(Dirty::PERMISSIONS);
    }

    /// Realtime role change (kept over REST snapshots that started earlier).
    pub fn apply_role(&mut self, change: Change, role: Role) {
        let m = self.realtime.next();
        match change {
            Change::Removed => {
                self.realtime.roles.insert(role.id.clone(), (m, None));
                self.roles.remove(&role.id);
            }
            _ => {
                self.realtime
                    .roles
                    .insert(role.id.clone(), (m, Some(role.clone())));
                self.roles.insert(role.id.clone(), role);
            }
        }
        self.mark(Dirty::ROLES);
    }

    /// Re-applies settings, permissions and roles changed in realtime after a
    /// snapshot (started at `started`) was requested.
    pub(super) fn reapply_realtime_config(&mut self, started: Option<Instant>) {
        let marks = &self.realtime;
        let settings: Vec<(String, Option<Setting>)> = marks
            .settings
            .iter()
            .filter(|(_, (m, _))| marks.after(Some(m), started))
            .map(|(k, (_, v))| (k.clone(), v.clone()))
            .collect();
        let permissions: Vec<(String, Option<Vec<String>>)> = marks
            .permissions
            .iter()
            .filter(|(_, (m, _))| marks.after(Some(m), started))
            .map(|(k, (_, v))| (k.clone(), v.clone()))
            .collect();
        let roles: Vec<(String, Option<Role>)> = marks
            .roles
            .iter()
            .filter(|(_, (m, _))| marks.after(Some(m), started))
            .map(|(k, (_, v))| (k.clone(), v.clone()))
            .collect();
        for (id, v) in settings {
            match v {
                Some(s) => self.settings.set(s),
                None => {
                    self.settings.remove(&id);
                }
            }
            self.mark(Dirty::SETTINGS);
        }
        for (id, v) in permissions {
            match v {
                Some(r) => {
                    self.permissions.insert(id, r);
                }
                None => {
                    self.permissions.remove(&id);
                }
            }
            self.mark(Dirty::PERMISSIONS);
        }
        for (id, v) in roles {
            match v {
                Some(r) => {
                    self.roles.insert(id, r);
                }
                None => {
                    self.roles.remove(&id);
                }
            }
            self.mark(Dirty::ROLES);
        }
    }

    /// The current user's global roles changed (`roles-change` with scope `Users`)
    /// or a room role changed (`scope` = rid; updates the subscription's roles).
    pub fn apply_user_role_change(
        &mut self,
        uid: &str,
        role: &str,
        added: bool,
        scope: Option<&str>,
    ) {
        if self.user_id() != Some(uid) {
            return;
        }
        let edit = |roles: &mut Option<Vec<String>>| {
            let list = roles.get_or_insert_with(Vec::new);
            let has = list.iter().any(|r| r == role);
            if added && !has {
                list.push(role.to_owned());
                true
            } else if !added && has {
                list.retain(|r| r != role);
                true
            } else {
                false
            }
        };
        match scope {
            Some(rid) if rid != "Users" => {
                if let Some(sub) = self.rooms.get_mut(rid).and_then(|e| e.sub.as_mut())
                    && edit(&mut sub.roles)
                {
                    self.mark_room(rid);
                    self.mark(Dirty::PERMISSIONS);
                }
            }
            _ => {
                // The session reads the user again after this event.
                self.realtime.me = Some(self.realtime.next());
                if let Some(me) = self.me.as_mut()
                    && edit(&mut me.roles)
                {
                    self.mark(Dirty::ME | Dirty::PERMISSIONS);
                }
            }
        }
    }

    /// A custom emoji changed in realtime.
    pub fn apply_custom_emoji(&mut self, change: Change, e: CustomEmoji) {
        let key = if e.id.is_empty() { &e.name } else { &e.id };
        let mark = self.realtime.next();
        self.realtime
            .emoji
            .insert(key.clone(), (mark, change, e.clone()));
        self.set_custom_emoji(change, e);
    }

    /// Emoji events received after `started` win over a list read before.
    pub(super) fn reapply_realtime_emoji(&mut self, started: Option<Instant>) {
        let marks = &self.realtime;
        let mut later: Vec<_> = marks
            .emoji
            .values()
            .filter(|(m, ..)| marks.after(Some(m), started))
            .cloned()
            .collect();
        later.sort_by_key(|(m, ..)| m.seq);
        for (_, change, e) in later {
            self.set_custom_emoji(change, e);
        }
    }

    pub(super) fn set_custom_emoji(&mut self, change: Change, e: CustomEmoji) {
        match change {
            Change::Removed => {
                if !self.emoji.remove(&e.id) && !self.emoji.remove(&e.name) {
                    return;
                }
            }
            _ => self.emoji.upsert(e),
        }
        self.mark(Dirty::EMOJI);
    }

    pub fn apply_custom_status(&mut self, change: Change, s: CustomUserStatus) {
        match change {
            Change::Removed => {
                self.custom_statuses.remove(&s.id);
            }
            _ => {
                self.custom_statuses.insert(s.id.clone(), s);
            }
        }
        self.mark(Dirty::CUSTOM_STATUSES);
    }

    /// A status whose text (if any) is whole: the user's own, or one
    /// already checked. See [`Self::apply_user_status_marked`].
    pub fn apply_user_status(
        &mut self,
        uid: &str,
        username: Option<&str>,
        status: UserStatus,
        status_text: Option<&str>,
    ) {
        self.apply_user_status_marked(uid, username, status, status_text, false);
    }

    /// A status from the stream; `status_text_cut`: its text was cut to its
    /// bound. For the own user a text sets the profile's lock on the status
    /// text (`bounded.status_text_cut`) to that mark, so a whole text clears
    /// what a cut one set.
    pub fn apply_user_status_marked(
        &mut self,
        uid: &str,
        username: Option<&str>,
        status: UserStatus,
        status_text: Option<&str>,
        status_text_cut: bool,
    ) {
        let m = self.realtime.next();
        self.realtime.presence.insert(uid.to_owned(), m);
        if self.presence.update(uid, username, status, status_text) {
            self.mark(Dirty::PRESENCE);
            if self.user_id() == Some(uid) {
                if let Some(me) = self.me.as_mut() {
                    me.status = Some(status);
                    if let Some(t) = status_text {
                        me.status_text = (!t.is_empty()).then(|| t.to_owned());
                        me.bounded.status_text_cut = status_text_cut;
                    }
                }
                self.mark(Dirty::ME);
            }
        }
    }

    pub fn apply_connection(&mut self, state: ConnectionState) {
        if self.connection != state {
            if state != ConnectionState::Connected {
                self.typing.clear();
                self.mark(Dirty::TYPING);
                if self.feeds.mark_all_stale() {
                    self.mark(Dirty::FEEDS);
                }
            }
            self.connection = state;
            self.mark(Dirty::CONNECTION);
        }
    }

    pub fn apply_logged_out(&mut self) {
        self.apply_connection(ConnectionState::LoggedOut);
        if self.thread_index.clear() {
            self.mark(Dirty::THREAD_INDEX);
        }
    }

    // --- realtime: rooms and subscriptions --------------------------------------

    /// A realtime subscription change. A copy older than the stored one (by
    /// `_updatedAt`) is ignored; ties apply.
    pub fn apply_subscription(&mut self, change: Change, sub: Subscription) {
        let m = self.realtime.next();
        if change == Change::Removed {
            self.realtime.rooms.remove(&sub.rid);
            self.realtime.removed.insert(sub.rid.clone(), m);
            self.remove_subscription(&sub.rid);
            return;
        }
        self.realtime.removed.remove(&sub.rid);
        self.realtime.rooms.insert(sub.rid.clone(), m);
        self.cached_rooms.remove(&sub.rid);
        let rid = sub.rid.clone();
        self.note_subscription(&sub);
        let entry = self.rooms.entry(rid.clone()).or_default();
        if let Some(old) = entry.sub.as_ref()
            && is_older(sub.updated_at, old.updated_at)
        {
            return;
        }
        self.unseen.told(&sub);
        self.store_subscription(&rid, sub);
    }

    /// The user left or was removed: drops the room, its timelines, typing and
    /// pending messages.
    pub(super) fn remove_subscription(&mut self, rid: &str) {
        let name = self.room_label(rid);
        self.unseen.drop_room(rid);
        if self.rooms.remove(rid).is_some() {
            self.mark_room(rid);
        }
        self.drop_room_timelines(rid, name);
        self.index_remove_room(rid);
    }

    /// The room's shown name (its id when unknown).
    fn room_label(&self, rid: &str) -> String {
        self.rooms
            .get(rid)
            .map(|e| e.fname().unwrap_or(e.name()).to_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| rid.to_owned())
    }

    pub(super) fn drop_room_timelines(&mut self, rid: &str, name: String) {
        if self.feeds.drop_room(rid) {
            self.mark(Dirty::FEEDS);
        }
        self.later_forget_room(rid);
        let mut unsent = 0;
        let mut dropped = Vec::new();
        self.outbox.retain(|_, i| {
            let m = &i.message;
            let gone = m.rid == rid;
            if gone {
                dropped.push((m.id.clone(), m.tmid.clone(), m.ts));
            }
            // One on its way may arrive all the same.
            unsent += usize::from(gone && !matches!(i.state, DeliveryState::Sending));
            !gone
        });
        self.note_gone(rid, &name, dropped);
        self.end_kept_edits(rid, &name);
        if unsent > 0 {
            // The app tells the user (`take_dropped_unsent`).
            self.dropped_unsent.push((name.clone(), unsent));
        }
        let before = self.scheduled.len();
        let dropped = self.scheduled.retain_rooms(|r| r != rid);
        let (outbox, scheduled) = (&self.outbox, &self.scheduled);
        self.seals
            .retain(|id, _| outbox.contains_key(id) || scheduled.get(id).is_some());
        if dropped {
            // The app tells the user (`take_dropped_scheduled`).
            self.dropped_scheduled
                .push((name, before - self.scheduled.len()));
            self.mark(Dirty::SCHEDULED);
        }
        self.ephemeral.remove(rid);
        self.forget_behind(rid);
        if self.timelines.remove(rid).is_some() {
            self.mark_timeline(rid);
        }
        let threads: Vec<String> = self
            .threads
            .iter()
            .filter(|(_, t)| t.rid() == rid)
            .map(|(k, _)| k.clone())
            .collect();
        for tmid in threads {
            self.threads.remove(&tmid);
            self.mark_thread(&tmid);
        }
    }

    /// A realtime room change (same rules as [`Self::apply_subscription`]).
    pub fn apply_room(&mut self, change: Change, room: Room) {
        let m = self.realtime.next();
        if change == Change::Removed {
            self.realtime.rooms.remove(&room.id);
            self.realtime.removed.insert(room.id.clone(), m);
            self.remove_room(&room.id);
            return;
        }
        self.realtime.removed.remove(&room.id);
        self.realtime.rooms.insert(room.id.clone(), m);
        self.cached_rooms.remove(&room.id);
        self.note_room_copy(&room);
        let rid = room.id.clone();
        let entry = self.rooms.entry(rid.clone()).or_default();
        if let Some(old) = entry.room.as_ref()
            && is_older(room.updated_at, old.updated_at)
        {
            return;
        }
        if room.encrypted == Some(true) {
            self.encryption.take_back(&rid, Why::RoomOff);
        }
        if entry.room.as_ref() == Some(&room) {
            return;
        }
        entry.room = Some(room);
        self.mark_room(&rid);
    }

    /// Drops a room that is only known because it was previewed (no
    /// subscription: opened from the directory or the quick switcher without
    /// joining): the room entry, its timelines and pending messages. Joined
    /// rooms are left alone. Returns whether something was dropped.
    pub fn forget_preview(&mut self, rid: &str) -> bool {
        if !self.rooms.get(rid).is_some_and(|e| e.sub.is_none()) {
            return false;
        }
        self.realtime.rooms.remove(rid);
        self.remove_room(rid);
        true
    }

    pub(super) fn remove_room(&mut self, rid: &str) {
        let name = self.room_label(rid);
        self.remove_room_labelled(rid, name);
    }

    /// [`Self::remove_room`] of a room whose entry no longer holds its name
    /// (`name`: as it was shown; empty for its id).
    pub(super) fn remove_room_labelled(&mut self, rid: &str, name: String) {
        let name = if name.is_empty() {
            rid.to_owned()
        } else {
            name
        };
        if self.rooms.remove(rid).is_some() {
            self.mark_room(rid);
        }
        self.drop_room_timelines(rid, name);
        self.index_remove_room(rid);
    }

    // --- realtime: messages -------------------------------------------------------

    /// A new or changed message from a REST call result (a send, an edit, an
    /// upload, a fetched message). Updates the room timeline and the thread
    /// timeline if they are open; a parent update (`tcount`, `tlm`, `replies`)
    /// reaches both. Confirms a pending message with the same `_id`. A newly
    /// created message stops its author's typing indicator. It does not move
    /// the room's catch-up time (`Timeline::last_updated_at`): that it reached
    /// the client says nothing about the rest of the room.
    pub fn apply_message(&mut self, m: Message) {
        self.apply_message_from(m, true, false);
    }

    /// [`Self::apply_message`] for a message from the stream
    /// (`__my_messages__`): it also moves the catch-up time of its timelines
    /// unless events may have been missed (`Timeline::is_held`).
    pub fn apply_stream_message(&mut self, m: Message) {
        self.apply_message_from(m, true, true);
    }

    /// `live`: the message came from the stream ([`Self::apply_stream_message`]).
    pub(super) fn apply_message_from(&mut self, m: Message, realtime: bool, live: bool) {
        // How a deletion arrives of a thread's parent, and of every message
        // while the server shows that there was one.
        if m.t.as_deref() == Some("rm") {
            self.note_deleted(&m.rid, &m.id);
        }
        self.settle_gone(&m.id);
        // Before the hidden check: a parent that becomes hidden leaves the
        // index, a hidden message leaves the inbox feeds.
        self.index_message(&m);
        let me = self
            .me
            .as_ref()
            .and_then(|u| Some((u.username.as_deref()?, u.id.as_str())));
        if self.feeds.apply(&m, me) {
            self.mark(Dirty::FEEDS);
        }
        self.later_observe(&m);
        if m.hidden == Some(true) {
            return;
        }
        if m.tmid.is_none() && m.tcount.is_some() {
            self.changes.parents.insert(m.id.clone(), m.clone());
            self.mark(Dirty::PARENTS);
        }
        let rid = m.rid.clone();
        self.forget_ephemeral(&rid, &m.id);
        if self.outbox.remove(&m.id).is_some() {
            self.mark(Dirty::TIMELINES);
        }
        self.unseal(&m.id);
        if realtime && self.is_newly_created(&m) {
            let name = self.activity_name(&m.u).map(str::to_owned);
            if let Some(name) = name
                && self
                    .typing
                    .apply(&rid, m.tmid.as_deref(), &name, &[], Instant::now())
            {
                self.mark(Dirty::TYPING);
            }
        }
        if let Some(tmid) = m.tmid.clone()
            && let Some(t) = self.threads.get_mut(&tmid)
            && t.upsert_from(m.clone(), live)
        {
            self.mark_thread(&tmid);
        }
        if let Some(t) = self.threads.get_mut(&m.id)
            && t.upsert_from(m.clone(), live)
        {
            let id = m.id.clone();
            self.mark_thread(&id);
        }
        if let Some(t) = self.timelines.get_mut(&rid)
            && t.upsert_from(m, live)
        {
            self.mark_timeline(&rid);
        }
    }

    /// A message that was just created rather than an update of an existing one
    /// (edit, reaction, thread counters, URL preview of an old message).
    fn is_newly_created(&self, m: &Message) -> bool {
        if m.edited_at.is_some() {
            return false;
        }
        let shown = self
            .timelines
            .get(&m.rid)
            .is_some_and(|t| t.contains(&m.id))
            || m.tmid
                .as_ref()
                .and_then(|t| self.threads.get(t))
                .is_some_and(|t| t.contains(&m.id));
        if shown {
            return false;
        }
        match (m.ts, m.updated_at) {
            (Some(ts), Some(u)) => {
                u.timestamp_millis() - ts.timestamp_millis() < NEW_MESSAGE_WINDOW_MS
            }
            _ => true,
        }
    }

    /// Tells the lists kept outside the workspace that message `id` was deleted
    /// ([`Changes::deleted`]).
    pub fn note_deleted(&mut self, rid: &str, id: &str) {
        let timelines = self.timelines.get(rid).into_iter();
        let threads = self.threads.values().filter(|t| t.rid() == rid);
        let feed = self.feeds.feed(rid).into_iter().flat_map(|f| f.messages());
        let copy = timelines
            .chain(threads)
            .find_map(|t| {
                let parent = t.parent().filter(|p| p.id == id);
                parent.or_else(|| t.get(id).map(|i| &i.message))
            })
            .or_else(|| feed.into_iter().find(|m| m.id == id))
            .or_else(|| self.later_message(id));
        let files = copy.map(|m| {
            let files = m.files.iter().flatten().chain(&m.file);
            files.map(|f| f.id.clone()).collect()
        });
        let deleted = self.changes.deleted.entry(id.to_owned()).or_default();
        rid.clone_into(&mut deleted.rid);
        // Told twice, it or its files may be gone from here the second time.
        let known = deleted.files.take().filter(|f| !f.is_empty());
        deleted.files = known.or(files);
        self.mark(Dirty::DELETED);
    }

    pub fn apply_message_deleted(&mut self, rid: &str, id: &str) {
        self.note_deleted(rid, id);
        self.settle_gone(id);
        if let Some(deleted) = self.changes.deleted.get_mut(id) {
            deleted.erased = true;
        }
        self.forget_ephemeral(rid, id);
        self.later_remove(id);
        self.forget_kept_edits(rid, id);
        if self.feeds.remove(rid, id) {
            self.mark(Dirty::FEEDS);
        }
        if self.thread_index.remove_message(rid, id) {
            self.mark(Dirty::THREAD_INDEX);
        }
        if let Some(t) = self.timelines.get_mut(rid)
            && t.remove(id)
        {
            self.mark_timeline(rid);
        }
        let mut changed = Vec::new();
        for (tmid, t) in self.threads.iter_mut().filter(|(_, t)| t.rid() == rid) {
            if t.remove(id) {
                changed.push(tmid.clone());
            }
        }
        for tmid in changed {
            self.mark_thread(&tmid);
        }
    }

    /// `messagesRead`: the server marked read, for good, every message of `rid`
    /// before `until` (exclusive, like the server's `ts: {$lt: until}`) that a
    /// room-level event covers (no `tmid`, or `tshow`), or with `tmid` every
    /// reply of that thread before `until`. A missing `until` changes nothing.
    pub fn apply_messages_read(&mut self, rid: &str, until: Option<RcDate>, tmid: Option<&str>) {
        let Some(until) = until.map(|d| d.timestamp_millis()) else {
            return;
        };
        match tmid {
            None => {
                if let Some(t) = self.timelines.get_mut(rid)
                    && t.mark_read_before(until) > 0
                {
                    self.mark_timeline(rid);
                }
                // Copies in the room's open threads: the parent and `tshow` replies.
                let changed: Vec<String> = self
                    .threads
                    .iter_mut()
                    .filter(|(_, t)| t.rid() == rid)
                    .filter_map(|(id, t)| {
                        (t.mark_read_where(until, |m| m.tmid.is_none() || m.tshow == Some(true))
                            > 0)
                        .then(|| id.clone())
                    })
                    .collect();
                for id in changed {
                    self.mark_thread(&id);
                }
            }
            Some(tmid) => {
                if let Some(t) = self.threads.get_mut(tmid)
                    && t.rid() == rid
                    && t.mark_read_before(until) > 0
                {
                    self.mark_thread(tmid);
                }
                // The room's copies of that thread's `tshow` replies.
                if let Some(t) = self.timelines.get_mut(rid)
                    && t.mark_read_where(until, |m| m.tmid.as_deref() == Some(tmid)) > 0
                {
                    self.mark_timeline(rid);
                }
            }
        }
    }

    /// `user-activity` event (empty `activities` = stopped).
    pub fn apply_user_activity(
        &mut self,
        rid: &str,
        username: &str,
        activities: &[String],
        tmid: Option<&str>,
    ) {
        self.apply_user_activity_at(rid, username, activities, tmid, Instant::now());
    }

    pub fn apply_user_activity_at(
        &mut self,
        rid: &str,
        username: &str,
        activities: &[String],
        tmid: Option<&str>,
        now: Instant,
    ) {
        if self.is_my_activity_name(username) {
            return;
        }
        if self.typing.apply(rid, tmid, username, activities, now) {
            self.mark(Dirty::TYPING);
        }
    }

    /// Expires stale typing indicators; schedule with `typing().next_expiry()`.
    pub fn expire_typing(&mut self, now: Instant) {
        if self.typing.expire(now) {
            self.mark(Dirty::TYPING);
        }
    }

    // --- ephemeral messages and UIKit ----------------------------------------------

    /// An ephemeral message (`SessionEvent::EphemeralMessage`): upserted like any
    /// message (by `_id`, room and thread timelines), and flagged as ephemeral
    /// while that version is the one shown. The flag is dropped when a message
    /// with the same `_id` arrives any other way (stream, history, sync), is
    /// deleted, or the room timeline is closed or reset.
    pub fn apply_ephemeral_message(&mut self, m: Message) {
        if m.hidden == Some(true) {
            return;
        }
        let (rid, id) = (m.rid.clone(), m.id.clone());
        let tmid = m.tmid.clone();
        let shown = m.clone();
        self.apply_message_from(m, true, false);
        let stored = |t: Option<&Timeline>| {
            t.and_then(|t| t.get(&id))
                .is_some_and(|i| i.message == shown)
        };
        let in_room = stored(self.timelines.get(&rid));
        let in_thread = stored(tmid.as_ref().and_then(|t| self.threads.get(t)));
        if in_room || in_thread {
            self.ephemeral.entry(rid.clone()).or_default().insert(id);
            self.mark_timeline(&rid);
        }
    }

    /// Whether the shown version of message `mid` in `rid` arrived as an
    /// ephemeral message (never derived from message fields).
    pub fn is_ephemeral(&self, rid: &str, mid: &str) -> bool {
        self.ephemeral.get(rid).is_some_and(|s| s.contains(mid))
    }

    fn forget_ephemeral(&mut self, rid: &str, id: &str) {
        if let Some(set) = self.ephemeral.get_mut(rid)
            && set.remove(id)
        {
            if set.is_empty() {
                self.ephemeral.remove(rid);
            }
            self.mark_timeline(rid);
        }
    }

    /// UIKit state (open views, triggers, action buttons, app translations).
    pub fn uikit(&self) -> &UiKitStore {
        &self.uikit
    }

    pub fn uikit_mut(&mut self) -> &mut UiKitStore {
        &mut self.uikit
    }

    /// Video-conference data (block info cache, capabilities, license).
    pub fn videoconf(&self) -> &crate::videoconf::VideoConfStore {
        &self.videoconf
    }

    pub fn videoconf_mut(&mut self) -> &mut crate::videoconf::VideoConfStore {
        &mut self.videoconf
    }
}
