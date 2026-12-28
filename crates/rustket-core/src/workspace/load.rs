use std::collections::HashSet;
use std::time::Instant;

use rocketchat::RcDate;
use rocketchat::models::{Message, Room, Subscription, User, UserStatus};

use crate::e2e::memory::Why;
use crate::settings::Settings;
use crate::sync::{DeltaData, InitialData, Owed, Parts, RoomSync};
use crate::timeline::{Newest, Timeline, TimelineItem};

use super::{Change, ConnectionState, Dirty, ParentSource, RealtimeMarks, Workspace, is_newer};

impl Workspace {
    // --- bulk loads -----------------------------------------------------------

    /// Applies a fresh [`InitialData`]. Settings, permissions, roles, custom emoji
    /// and statuses are replaced, each if it arrived; one that did not stays
    /// as it was and is owed ([`Self::owed`]), except the settings encryption
    /// goes by: they count as unknown until the server says them again
    /// (encrypted rooms fail closed, `e2e::outgoing::mode`). Rooms and subscriptions are merged: a snapshot
    /// entry replaces a stored one only when strictly newer, entries the realtime
    /// stream removed after the snapshot started stay removed, and stored entries
    /// missing from the snapshot are dropped (with their timelines, recorded in
    /// [`Changes`]) unless realtime events touched them after the snapshot
    /// started. Presence and status changed in realtime meanwhile are kept.
    /// Loaded room timelines (and their threads) that may have missed events
    /// are reset so they reload from the newest message. Drafts and pending
    /// messages are kept.
    pub fn apply_initial(&mut self, data: InitialData) {
        let InitialData {
            me,
            server_info,
            settings,
            e2e_settings,
            permissions,
            roles,
            subscriptions,
            rooms,
            custom_emoji,
            custom_statuses,
            presence,
            presence_full,
            next_since,
            started_at,
            warnings: _,
            mut owed,
        } = data;
        if !owed.parts.contains(Parts::ME) && !self.snapshot_me(me, started_at) {
            self.keep_me_owed(&mut owed);
        }
        if server_info.is_some() {
            self.server_info = server_info;
        }
        if let Some(settings) = settings {
            self.settings = Settings::from_list(settings);
        } else {
            self.forget_e2e_settings();
            for s in e2e_settings {
                self.settings.set(s);
            }
        }
        // Without an answer now, the next request asks for the whole table.
        self.permissions_since = next_since.filter(|_| permissions.is_some());
        self.emoji_since = next_since.filter(|_| custom_emoji.is_some());
        self.owed = owed;
        self.partners_answered.clear();
        if let Some(permissions) = permissions {
            self.permissions = permissions.into_iter().map(|p| (p.id, p.roles)).collect();
        }
        if let Some(roles) = roles {
            self.roles = roles.into_iter().map(|r| (r.id.clone(), r)).collect();
        }
        self.reapply_realtime_config(started_at);
        self.note_e2e_settings();

        let newest_sub = subscriptions.iter().filter_map(|s| s.updated_at).max();
        let newest_room = rooms.iter().filter_map(|r| r.updated_at).max();
        let snapshot_subs: HashSet<String> = subscriptions.iter().map(|s| s.rid.clone()).collect();
        let snapshot_rooms: HashSet<String> = rooms.iter().map(|r| r.id.clone()).collect();
        for s in subscriptions {
            self.snapshot_subscription(s, started_at);
        }
        for r in rooms {
            self.snapshot_room(r, started_at);
        }
        // Kept although missing from the snapshot: touched by realtime after it
        // started (when the start is unknown: since the last snapshot, and newer
        // than the snapshot's own list).
        let keep = |marks: &RealtimeMarks, rid: &str, d: Option<RcDate>, newest: Option<RcDate>| {
            marks.after(marks.rooms.get(rid), started_at)
                && (started_at.is_some() || is_newer(d, newest))
        };
        let mut gone = Vec::new();
        for (rid, e) in &mut self.rooms {
            // Its name before it is cleared (scheduled messages dropped with
            // the room are reported by name).
            let label = e.fname().unwrap_or(e.name()).to_owned();
            if !snapshot_subs.contains(rid)
                && e.sub
                    .as_ref()
                    .is_some_and(|s| !keep(&self.realtime, rid, s.updated_at, newest_sub))
            {
                e.sub = None;
            }
            if !snapshot_rooms.contains(rid)
                && e.room
                    .as_ref()
                    .is_some_and(|r| !keep(&self.realtime, rid, r.updated_at, newest_room))
            {
                e.room = None;
            }
            if e.sub.is_none() && e.room.is_none() {
                gone.push((rid.clone(), label));
            }
        }
        for (rid, label) in gone {
            self.remove_room_labelled(&rid, label);
        }
        if let Some(custom_emoji) = custom_emoji {
            self.emoji.set_all(custom_emoji);
            self.reapply_realtime_emoji(started_at);
        }
        if let Some(statuses) = custom_statuses {
            self.custom_statuses = statuses.into_iter().map(|s| (s.id.clone(), s)).collect();
        }
        self.snapshot_presence(&presence, presence_full, started_at);
        // Loaded timelines may have missed messages while no stream was
        // connected (a reload over an earlier session): load them again (what
        // they show stays until then, `Timeline::reset`). So are those whose
        // first page was asked before this session's streams and is still in
        // flight: its answer would not end the catch-up. One
        // whose first page was asked with these streams whole missed nothing
        // (it is not held) and stays, unless a thread of its room is loaded
        // or its page is in flight: threads have no such mark.
        let threads: HashSet<&str> = self
            .threads
            .values()
            .filter(|t| t.pagination.loaded || t.pagination.loading_before)
            .map(|t| t.rid())
            .collect();
        let stale: Vec<String> = self
            .timelines
            .iter()
            .filter(|(rid, t)| {
                (t.pagination.loaded && (t.is_held() || threads.contains(rid.as_str())))
                    || (t.pagination.loading_before && !self.whole_since(t.request_whole()))
            })
            .map(|(k, _)| k.clone())
            .collect();
        for rid in stale {
            self.reset_room_timelines(&rid);
        }
        if next_since.is_some() {
            self.last_sync = next_since;
        }
        self.from_cache = false;
        self.cached_rooms.clear();
        let rooms = &self.rooms;
        let lr = |rid: &str| {
            rooms
                .get(rid)
                .and_then(|e| e.sub.as_ref())
                .and_then(|s| s.lr)
        };
        if self.thread_index.confirm_restored(lr) {
            self.mark(Dirty::THREAD_INDEX);
        }
        // Service rooms the snapshot dropped.
        self.refresh_service_data();
        self.realtime.snapshot_applied();
        self.changes.rooms.extend(self.rooms.keys().cloned());
        self.mark(Dirty::ALL);
    }

    // --- offline cache ----------------------------------------------------------

    /// Shows the offline cache of this account until the server's initial
    /// load arrives ([`Self::from_cache`]). Only applies to a workspace that
    /// holds no server data yet (no initial load, no rooms); values the
    /// session already delivered (`me`, settings) are kept. Presence is not
    /// cached. The initial load then replaces every cached room and
    /// subscription (also on an `_updatedAt` tie) and drops those the server
    /// no longer lists. Returns whether the cache was applied. The saved user
    /// is taken in any case where none is known: a load that waits for one
    /// runs again (`SyncDriver::user_came`).
    pub fn apply_cached(&mut self, state: crate::cache::CachedState) -> bool {
        let crate::cache::CachedState {
            me,
            server_info,
            settings,
            permissions,
            roles,
            subscriptions,
            rooms,
            custom_emoji,
            custom_statuses,
            saved_at: _,
            threads,
            later,
            service_copies,
        } = state;
        let user_came = self.me.is_none() && me.is_some();
        if user_came {
            // Not connected: the own status is not known.
            self.me = me.map(|mut m| {
                m.status = Some(UserStatus::Offline);
                m
            });
            if self.connection == ConnectionState::Connected {
                self.take_chosen_status(RcDate::now());
            }
        }
        // What the server said of a room or of all of them is newer: saved
        // rooms beside it would show as current, or bring back what is gone.
        if self.last_sync.is_some() || !self.rooms.is_empty() {
            if user_came {
                self.mark(Dirty::ME);
                self.refresh_service_data();
            }
            return false;
        }
        if self.server_info.is_none() {
            self.server_info = server_info;
        }
        if self.settings.is_empty() {
            self.settings = Settings::from_list(settings);
        }
        if self.permissions.is_empty() {
            self.permissions = permissions.into_iter().map(|p| (p.id, p.roles)).collect();
        }
        if self.roles.is_empty() {
            self.roles = roles.into_iter().map(|r| (r.id.clone(), r)).collect();
        }
        if self.emoji.is_empty() {
            self.emoji.set_all(custom_emoji);
        }
        if self.custom_statuses.is_empty() {
            self.custom_statuses = custom_statuses
                .into_iter()
                .map(|s| (s.id.clone(), s))
                .collect();
        }
        for s in subscriptions {
            let rid = s.rid.clone();
            self.note_subscription(&s);
            self.rooms.entry(rid.clone()).or_default().sub = Some(s);
            self.cached_rooms.insert(rid);
        }
        for r in rooms {
            let rid = r.id.clone();
            // A saved state takes no answer back.
            self.note_room_copy(&r);
            self.rooms.entry(rid.clone()).or_default().room = Some(r);
            self.cached_rooms.insert(rid);
        }
        // The last readable copies of the bound service rooms: used only for
        // a room the binding names that reads as unreadable (the refresh
        // drops the others).
        self.service_fallback = service_copies
            .into_iter()
            .filter(|(rid, _)| !rid.is_empty() && rid.len() <= rocketchat::bound::MAX_ID)
            .collect();
        // Flagged threads are pinned before the threads are restored.
        self.refresh_service_data();
        // The settings may have come with the cache: stars are restored
        // only while pins are on.
        self.apply_starred_threads();
        self.restore_threads(threads);
        self.apply_later_tracking();
        self.restore_later(later);
        self.from_cache = true;
        self.changes.rooms.extend(self.rooms.keys().cloned());
        self.mark(Dirty::ALL);
        true
    }

    /// The workspace shows the offline cache: the server's initial load has
    /// not arrived yet. Automatic read marks wait until it has.
    pub fn from_cache(&self) -> bool {
        self.from_cache
    }

    /// Shows cached messages in the open room (`tmid: None`) or thread
    /// timeline before its first page arrived (see [`Timeline::seed_cached`]).
    /// Returns whether anything was added.
    pub fn seed_cached_messages(
        &mut self,
        rid: &str,
        tmid: Option<&str>,
        parent: Option<Message>,
        messages: Vec<Message>,
    ) -> bool {
        let connected = !self.from_cache() && *self.connection() == ConnectionState::Connected;
        let newest = self.newest_known(rid, tmid);
        match tmid {
            None => {
                let changed = self.timelines.get_mut(rid).is_some_and(|t| {
                    let changed = t.seed_cached(None, messages);
                    t.note_seeded(connected, newest);
                    changed
                });
                if changed {
                    self.mark_timeline(rid);
                }
                changed
            }
            Some(tmid) => {
                if let Some(p) = parent.as_ref().filter(|p| p.id == tmid && p.rid == rid) {
                    self.index_parents_from(std::slice::from_ref(p), ParentSource::Cached);
                }
                let changed = self
                    .threads
                    .get_mut(tmid)
                    .filter(|t| t.rid() == rid)
                    .is_some_and(|t| {
                        let tlm = parent.as_ref().and_then(|p| p.tlm);
                        let changed = t.seed_cached(parent, messages);
                        let at = newest.at.max(tlm);
                        t.note_seeded(connected, Newest { at, last: None });
                        changed
                    });
                if changed {
                    self.mark_thread(tmid);
                }
                changed
            }
        }
    }

    /// The newest message room `rid`, or its thread `tmid`, is known to have.
    fn newest_known(&self, rid: &str, tmid: Option<&str>) -> Newest {
        if let Some(tmid) = tmid {
            let parent = self.thread(tmid).and_then(Timeline::parent);
            return Newest {
                at: parent.and_then(|p| p.tlm),
                last: None,
            };
        }
        let room = self.room(rid).and_then(|e| e.room.as_ref());
        let last = room.and_then(|r| r.last_message.as_deref());
        Newest {
            at: room.and_then(|r| r.lm),
            last: last.map(|m| (m.id.clone(), m.updated_at)),
        }
    }

    /// After changes: whether room `rid` or one of its open threads got newer
    /// than its saved rows ([`Timeline::saved_rows_behind`]).
    pub fn note_newer(&mut self, rid: &str) {
        if self.timeline(rid).is_some_and(Timeline::has_saved) {
            let newest = self.newest_known(rid, None);
            if let Some(t) = self.timelines.get_mut(rid) {
                t.note_newer(newest);
            }
        }
        for t in self.threads.values_mut() {
            if t.rid() == rid && t.has_saved() {
                let at = t.parent().and_then(|p| p.tlm);
                t.note_newer(Newest { at, last: None });
            }
        }
    }

    /// The first page of the room, or of its thread `tmid`, failed with
    /// [`page_refused`](crate::timeline::page_refused): the saved rows are not
    /// shown any longer. `with_parent`: nor the thread's first message, which
    /// the server did not confirm either.
    pub fn refuse_page(&mut self, rid: &str, tmid: Option<&str>, with_parent: bool) {
        match tmid {
            None => {
                if let Some(t) = self.timelines.get_mut(rid) {
                    t.refuse(false);
                    self.mark_timeline(rid);
                }
            }
            Some(tmid) => {
                if let Some(t) = self.threads.get_mut(tmid) {
                    t.refuse(with_parent);
                    self.mark_thread(tmid);
                }
            }
        }
    }

    /// Every local message not yet confirmed by the server (all rooms).
    pub fn outbox_items(&self) -> impl Iterator<Item = &TimelineItem> + '_ {
        self.outbox.values()
    }

    /// The pending message `id`.
    pub fn outbox_item(&self, id: &str) -> Option<&TimelineItem> {
        self.outbox.get(id)
    }

    /// Encryption counts as unknown until the server says these again.
    fn forget_e2e_settings(&mut self) {
        for id in crate::e2e::E2E_SETTING_IDS {
            self.settings.remove(id);
        }
    }

    /// Merges a [`DeltaData`] (after a reconnect), with the same guards as
    /// [`Self::apply_initial`].
    pub fn apply_delta(&mut self, mut d: DeltaData) {
        let started = d.started_at;
        if let Some(me) = d.me.take()
            && !self.snapshot_me(me, started)
        {
            self.keep_me_owed(&mut d.owed);
        }
        for s in std::mem::take(&mut d.subscriptions.update) {
            self.snapshot_subscription(s, started);
        }
        for removed in std::mem::take(&mut d.subscriptions.remove) {
            let rid = removed.rid.clone().or_else(|| {
                self.rooms
                    .values()
                    .find(|e| e.sub.as_ref().is_some_and(|s| s.id == removed.id))
                    .map(|e| e.rid().to_owned())
            });
            let Some(rid) = rid else { continue };
            // A subscription re-created after the removal (new `_id`, updated
            // later, or touched by realtime meanwhile) stays.
            let stale = self
                .subscription(&rid)
                .is_some_and(|s| s.id != removed.id || is_newer(s.updated_at, removed.deleted_at))
                || self.realtime.after(self.realtime.rooms.get(&rid), started);
            if !stale {
                self.remove_subscription(&rid);
            }
        }
        for r in std::mem::take(&mut d.rooms.update) {
            self.snapshot_room(r, started);
        }
        for removed in std::mem::take(&mut d.rooms.remove) {
            let recreated = self
                .room(&removed.id)
                .and_then(|e| e.room.as_ref())
                .is_some_and(|r| is_newer(r.updated_at, removed.deleted_at))
                || self
                    .realtime
                    .after(self.realtime.rooms.get(&removed.id), started);
            if !recreated {
                self.remove_room(&removed.id);
            }
        }
        // A room may have become encrypted since: with E2E off as last known
        // its texts would go out plain. Unknown blocks encrypted rooms only,
        // until the app's fetch of these few settings or the owed one.
        if d.settings.is_none()
            && d.owed.parts.contains(Parts::SETTINGS)
            && self.settings.bool("E2E_Enable") == Some(false)
        {
            self.forget_e2e_settings();
            self.mark(Dirty::SETTINGS);
        }
        let next_since = d.next_since;
        // A sync asks for everyone.
        self.partners_answered.clear();
        self.apply_parts(d);
        if next_since.is_some() {
            self.last_sync = next_since;
        }
        self.realtime.snapshot_applied();
        self.mark(Dirty::SYNC);
    }

    /// Applies the owed parts asked alone (`sync::fetch_owed`): no sync
    /// (rooms, subscriptions and [`Self::last_sync`] stay).
    pub fn apply_owed(&mut self, mut d: DeltaData) {
        if let Some(me) = d.me.take()
            && !self.snapshot_me(me, d.started_at)
        {
            self.keep_me_owed(&mut d.owed);
        }
        // The owed parts not asked now.
        let left = self.owed.parts.without(self.owed.retry);
        self.apply_parts(d);
        self.owed.parts = self.owed.parts | left;
    }

    /// The optional parts of a delta but `me`: each that arrived; what did
    /// not is owed. An area is marked only when something in it differs.
    fn apply_parts(&mut self, d: DeltaData) {
        let started = d.started_at;
        self.owed = d.owed;
        if d.owed.partners_only {
            self.partners_answered.extend(d.partners_answered);
        } else {
            self.partners_answered.clear();
        }
        if d.server_info.is_some() && self.server_info != d.server_info {
            self.server_info = d.server_info;
            self.mark(Dirty::SERVER_INFO);
        }
        if let Some(p) = d.permissions {
            if d.permissions_full {
                let all = p.update.into_iter().map(|p| (p.id, p.roles)).collect();
                if self.permissions != all {
                    self.permissions = all;
                    self.mark(Dirty::PERMISSIONS);
                }
            } else {
                for perm in p.update {
                    if self.permissions.get(&perm.id) != Some(&perm.roles) {
                        self.permissions.insert(perm.id, perm.roles);
                        self.mark(Dirty::PERMISSIONS);
                    }
                }
                for removed in p.remove {
                    if self.permissions.remove(&removed.id).is_some() {
                        self.mark(Dirty::PERMISSIONS);
                    }
                }
            }
            self.permissions_since = self.permissions_since.max(d.parts_since);
        }
        if let Some(e) = d.custom_emoji {
            if d.custom_emoji_full {
                if self.emoji.set_all(e.update) {
                    self.mark(Dirty::EMOJI);
                }
            } else {
                for emoji in e.update {
                    self.set_custom_emoji(Change::Updated, emoji);
                }
                for removed in e.remove {
                    if self.emoji.remove(&removed.id) {
                        self.mark(Dirty::EMOJI);
                    }
                }
            }
            self.reapply_realtime_emoji(started);
            self.emoji_since = self.emoji_since.max(d.parts_since);
        }
        if let Some(settings) = d.settings {
            let all = Settings::from_list(settings);
            if self.settings != all {
                self.settings = all;
                self.mark(Dirty::SETTINGS);
            }
        }
        if let Some(roles) = d.roles {
            let all = roles.into_iter().map(|r| (r.id.clone(), r)).collect();
            if self.roles != all {
                self.roles = all;
                self.mark(Dirty::ROLES);
            }
        }
        if let Some(statuses) = d.custom_statuses {
            let all = statuses.into_iter().map(|s| (s.id.clone(), s)).collect();
            if self.custom_statuses != all {
                self.custom_statuses = all;
                self.mark(Dirty::CUSTOM_STATUSES);
            }
        }
        self.reapply_realtime_config(started);
        self.note_e2e_settings();
        self.snapshot_presence(&d.presence, d.presence_full, started);
    }

    /// A subscription from a REST snapshot: skipped when realtime removed the
    /// room after the snapshot started; replaces a stored copy only when strictly
    /// newer (Rocket.Chat's realtime unread patch keeps the old `_updatedAt`, so
    /// on a tie the stored realtime copy is the newer one).
    fn snapshot_subscription(&mut self, sub: Subscription, started: Option<Instant>) {
        if self
            .realtime
            .after(self.realtime.removed.get(&sub.rid), started)
        {
            return;
        }
        let rid = sub.rid.clone();
        self.note_subscription(&sub);
        let cached = self.cached_rooms.contains(&rid);
        let entry = self.rooms.entry(rid.clone()).or_default();
        if let Some(old) = entry.sub.as_ref()
            && old.updated_at.is_some()
            && !cached
            && !is_newer(sub.updated_at, old.updated_at)
        {
            return;
        }
        if entry.sub.as_ref() == Some(&sub) {
            return;
        }
        entry.sub = Some(sub);
        self.note_room(&rid);
        self.mark_room(&rid);
    }

    /// A room from a REST snapshot (same rules as [`Self::snapshot_subscription`]).
    fn snapshot_room(&mut self, room: Room, started: Option<Instant>) {
        if self
            .realtime
            .after(self.realtime.removed.get(&room.id), started)
        {
            return;
        }
        let rid = room.id.clone();
        self.note_room_copy(&room);
        let cached = self.cached_rooms.contains(&rid);
        let entry = self.rooms.entry(rid.clone()).or_default();
        if let Some(old) = entry.room.as_ref()
            && old.updated_at.is_some()
            && !cached
            && !is_newer(room.updated_at, old.updated_at)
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

    /// The user a `/me` of the session brought, asked at `asked`
    /// (`SessionEvent::MeChanged`): what was told since stays, as over the
    /// user of a sync.
    pub fn apply_me_read(&mut self, me: User, asked: Instant) {
        self.me_generation += 1;
        self.snapshot_me(me, Some(asked));
    }

    /// A login the server accepted, without `/me`: it brings the user from
    /// "offline" to the status they chose, or to "online" once that one ran
    /// out. What the server says next replaces it.
    pub(crate) fn take_chosen_status(&mut self, now: RcDate) {
        if self.my_status() != UserStatus::Offline {
            return;
        }
        let Some(me) = self.me.as_mut() else {
            return;
        };
        let over = me.status_expires_at.is_some_and(|at| at <= now);
        let status = me
            .status_default
            .filter(|s| !over && *s != UserStatus::Unknown)
            .unwrap_or(UserStatus::Online);
        me.status = Some(status);
        let (id, username) = (me.id.clone(), me.username.clone());
        self.presence.update(&id, username.as_deref(), status, None);
        self.mark(Dirty::ME);
        self.mark(Dirty::PRESENCE);
    }

    /// `me` as asked from the server at `started`: a status the stream or the
    /// user changed since is kept, and so is the whole user when one asked for
    /// later is known, or one of their roles changed since: the session reads
    /// `/me` after each such change, and this one may be of before. One that is
    /// taken settles the owed `/me`. Returns whether it was.
    fn snapshot_me(&mut self, mut me: User, started: Option<Instant>) -> bool {
        let same = self.me.as_ref().is_some_and(|m| m.id == me.id);
        if same && self.realtime.after(self.realtime.me.as_ref(), started) {
            return false;
        }
        self.me_unconfirmed = false;
        self.owed.settle(Parts::ME);
        // The user asked for last stays, whichever answer comes last.
        if let Some(at) = started {
            let seq = self.realtime.next().seq;
            self.realtime.me = Some(super::Mark { seq, at });
        }
        if self
            .realtime
            .after(self.realtime.presence.get(&me.id), started)
            && let Some(cur) = self.me.as_ref().filter(|m| m.id == me.id)
        {
            me.status = cur.status;
            me.status_default = cur.status_default;
            me.status_expires_at = cur.status_expires_at;
            me.status_text = cur.status_text.clone();
            me.bounded.status_text_cut = cur.bounded.status_text_cut;
        } else if let Some(status) = me.status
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
        true
    }

    /// A sync's `/me` was dropped ([`Self::snapshot_me`]): where one was owed,
    /// or none was read since the session's start, it stays owed by `owed`,
    /// what that sync leaves.
    fn keep_me_owed(&self, owed: &mut Owed) {
        if self.owed.parts.contains(Parts::ME) || self.me_unconfirmed {
            owed.owe(Parts::ME);
        }
    }

    /// Presence from a REST snapshot. With `full`, everyone missing from the list
    /// is offline. Users whose status the stream changed after the snapshot
    /// started are left alone; so is the current user (see [`Self::snapshot_me`]).
    fn snapshot_presence(
        &mut self,
        list: &[rocketchat::models::UserSummary],
        full: bool,
        started: Option<Instant>,
    ) {
        let touched = |w: &Self, uid: &str| w.realtime.after(w.realtime.presence.get(uid), started);
        let mut changed = false;
        if full {
            let listed: HashSet<&str> = list.iter().map(|u| u.id.as_str()).collect();
            let my_id = self.user_id().map(str::to_owned);
            let absent: Vec<String> = self
                .presence
                .user_ids()
                .filter(|id| !listed.contains(id) && Some(*id) != my_id.as_deref())
                .filter(|id| !touched(self, id))
                .map(str::to_owned)
                .collect();
            for id in absent {
                changed |= self.presence.update(&id, None, UserStatus::Offline, None);
            }
        }
        for u in list {
            if !touched(self, &u.id) {
                changed |= self.presence.update_from_summary(u);
            }
        }
        if changed {
            self.mark(Dirty::PRESENCE);
        }
    }

    /// Applies a `chat.syncMessages` result to the room's open timelines. The
    /// room timeline is reset (so it reloads from the newest message; see
    /// `Timeline::pagination.loaded`) when entries were dropped, or when the
    /// server hides deleted messages without reporting them to the sync
    /// ([`Settings::deletions_invisible_to_sync`]). Refused entries reset
    /// nothing: a reload would refuse them again.
    pub fn apply_room_sync(&mut self, s: RoomSync) {
        if s.dropped > 0 || self.settings.deletions_invisible_to_sync() {
            self.reset_room_timelines(&s.rid);
        }
        for m in s.updated {
            self.apply_message_from(m, false, false);
        }
        for id in &s.deleted {
            self.apply_message_deleted(&s.rid, id);
        }
    }
}
