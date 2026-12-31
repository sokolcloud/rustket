use rocketchat::RcDate;
use rocketchat::models::{Message, Paginated};
use rocketchat::rest::HistoryCursor;

use crate::e2e::memory::Why;
use crate::e2e::outgoing;
use crate::send_queue::DELETED_LOOKBACK_MS;
use crate::timeline::{DeliveryState, PageTicket, Timeline, TimelineItem, WaitFor};

use super::{Dirty, Seal, Workspace};

impl Workspace {
    // --- timelines ----------------------------------------------------------------

    /// Opens (or re-opens) a room timeline, captures the subscription's `ls` for
    /// the unread divider and restores the room's pending messages.
    pub fn open_room(&mut self, rid: &str) -> &Timeline {
        let ls = self.subscription(rid).and_then(|s| s.ls);
        let hold = !self.timelines.contains_key(rid) && self.holds_opened(rid);
        let t = self.timelines.entry(rid.to_owned()).or_insert_with(|| {
            let mut t = Timeline::new_room(rid);
            // Opened while events may be missing: like the open rooms.
            if hold {
                t.hold();
            }
            t
        });
        t.set_unread_since(ls);
        for item in self.outbox.values() {
            if t.accepts(&item.message) {
                t.restore_pending(item.clone());
            }
        }
        self.mark_timeline(rid);
        &self.timelines[rid]
    }

    /// Moves the unread divider of an open room to the subscription's
    /// current `ls` (the room became unread while nobody looked at it).
    pub fn refresh_unread_since(&mut self, rid: &str) {
        self.refresh_unread_since_past(rid, None);
    }

    /// The same, but below what was read here up to `read` (ms) when the
    /// server does not know of it yet.
    pub fn refresh_unread_since_past(&mut self, rid: &str, read: Option<i64>) {
        let ls = self.subscription(rid).and_then(|s| s.ls);
        let read = read.filter(|r| ls.is_some_and(|ls| ls.timestamp_millis() < *r));
        let ls = read.and_then(RcDate::from_millis).or(ls);
        let Some(t) = self.timelines.get_mut(rid) else {
            return;
        };
        if t.unread_since() != ls {
            t.set_unread_since(ls);
            self.mark_timeline(rid);
        }
    }

    /// Reloads a room's history (e.g. `MessagesImported`): the next
    /// `begin_load_older` / `begin_load_thread` of the open room and thread
    /// timelines starts over, and its page replaces the rows, which stay
    /// until then, not trusted ([`Timeline::reset`]).
    pub fn reset_room_timelines(&mut self, rid: &str) {
        self.ephemeral.remove(rid);
        if let Some(t) = self.timelines.get_mut(rid) {
            t.reset();
            self.mark_timeline(rid);
        }
        let threads: Vec<String> = self
            .threads
            .iter()
            .filter(|(_, t)| t.rid() == rid)
            .map(|(k, _)| k.clone())
            .collect();
        for tmid in threads {
            if let Some(t) = self.threads.get_mut(&tmid) {
                t.reset();
            }
            self.mark_thread(&tmid);
        }
    }

    /// Forgets a room timeline (memory); it is reloaded on the next open.
    /// Pending messages survive in the outbox.
    pub fn close_room(&mut self, rid: &str) {
        self.ephemeral.remove(rid);
        self.forget_behind(rid);
        if self.timelines.remove(rid).is_some() {
            self.mark_timeline(rid);
        }
    }

    /// Opens a thread timeline; the parent is taken from the room timeline
    /// (else the thread index) if known.
    pub fn open_thread(&mut self, rid: &str, tmid: &str) -> &Timeline {
        let parent = self
            .timelines
            .get(rid)
            .and_then(|t| t.get(tmid))
            .map(|i| i.message.clone())
            .or_else(|| {
                self.thread_index
                    .parent(tmid)
                    .filter(|p| p.rid == rid)
                    .cloned()
            });
        let t = self
            .threads
            .entry(tmid.to_owned())
            .or_insert_with(|| Timeline::new_thread(rid, tmid));
        if let Some(p) = parent.as_ref() {
            t.upsert_from(p.clone(), false);
        }
        for item in self.outbox.values() {
            if t.accepts(&item.message) {
                t.restore_pending(item.clone());
            }
        }
        self.mark_thread(tmid);
        if let Some(p) = parent {
            self.index_parents(&[p]);
        }
        &self.threads[tmid]
    }

    pub fn close_thread(&mut self, tmid: &str) {
        if self.threads.remove(tmid).is_some() {
            self.mark_thread(tmid);
        }
    }

    /// See [`Timeline::begin_load_older`]. Prefer [`Self::begin_load_older_ticket`]:
    /// without a ticket a page requested before a reset or a close/reopen cannot
    /// always be told apart from the current one.
    pub fn begin_load_older(&mut self, rid: &str) -> Option<HistoryCursor> {
        self.begin_load_older_ticket(rid).map(|(c, _)| c)
    }

    /// Starts a history request; pass the ticket to [`Self::finish_load_older_ticket`].
    pub fn begin_load_older_ticket(&mut self, rid: &str) -> Option<(HistoryCursor, PageTicket)> {
        let whole = self.whole_generation();
        let t = self.timelines.get_mut(rid)?;
        let c = t.begin_load_older_ticket();
        if c.is_some() {
            t.set_request_whole(whole);
            self.mark_timeline(rid);
        }
        c
    }

    /// Completes a history request (dropped when none is outstanding).
    pub fn finish_load_older(
        &mut self,
        rid: &str,
        cursor: HistoryCursor,
        result: Result<Vec<Message>, String>,
    ) {
        self.finish_older(rid, None, cursor, result);
    }

    /// Completes [`Self::begin_load_older_ticket`]; a stale result (the timeline
    /// was reset, closed or replaced meanwhile) is dropped. Returns whether it
    /// was applied.
    pub fn finish_load_older_ticket(
        &mut self,
        rid: &str,
        ticket: PageTicket,
        cursor: HistoryCursor,
        result: Result<Vec<Message>, String>,
    ) -> bool {
        self.finish_older(rid, Some(ticket), cursor, result)
    }

    fn finish_older(
        &mut self,
        rid: &str,
        ticket: Option<PageTicket>,
        cursor: HistoryCursor,
        result: Result<Vec<Message>, String>,
    ) -> bool {
        let watermark = self.room_watermark(rid);
        let asked = self.timelines.get(rid).and_then(Timeline::request_whole);
        let whole = self.room_whole_since(rid, asked);
        let Some(t) = self.timelines.get_mut(rid) else {
            return false;
        };
        // The newest page, asked while no event could be missed and none was
        // since: the room's catch-up ends with it.
        let ends = whole && !t.pagination.loaded && result.is_ok();
        let ids: Vec<String> = result
            .as_ref()
            .map(|ms| ms.iter().map(|m| m.id.clone()).collect())
            .unwrap_or_default();
        let parents: Vec<Message> = if self.thread_index.indexing() {
            result
                .as_ref()
                .map(|ms| {
                    ms.iter()
                        .filter(|m| m.tmid.is_none() && m.tcount.is_some())
                        .cloned()
                        .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let applied = match ticket {
            Some(tk) => t.finish_load_older_ticket(tk, cursor, result),
            None => t.finish_load_older(cursor, result),
        };
        if applied {
            if let Some(w) = watermark {
                t.set_sync_watermark_if_missing(w);
            }
            if ends {
                t.release();
            }
            self.confirm_delivered(&ids);
            self.mark_timeline(rid);
            self.index_parents(&parents);
        }
        applied
    }

    /// When the server last changed room `rid` or the user's subscription to it,
    /// by its own clock.
    pub(crate) fn room_updated(&self, rid: &str) -> Option<RcDate> {
        let e = self.rooms.get(rid)?;
        let room = e.room.as_ref().and_then(|r| r.updated_at);
        room.max(e.sub.as_ref().and_then(|s| s.updated_at))
    }

    /// A server time not later than now that bounds the room's history, used as
    /// the sync watermark of a timeline without messages.
    fn room_watermark(&self, rid: &str) -> Option<RcDate> {
        let e = self.rooms.get(rid);
        let r = e.and_then(|e| e.room.as_ref());
        let s = e.and_then(|e| e.sub.as_ref());
        [
            r.and_then(|r| r.updated_at),
            r.and_then(|r| r.lm),
            s.and_then(|s| s.updated_at),
            s.and_then(|s| s.ts),
        ]
        .into_iter()
        .flatten()
        .max()
        .or_else(|| Some(RcDate(RcDate::now().0 - crate::sync::CLOCK_SKEW_MARGIN)))
    }

    /// Server copies of pending messages arrived (e.g. in a page): they are sent.
    /// Persisted copies also end the ephemeral trust of a message with that id.
    fn confirm_delivered(&mut self, ids: &[String]) {
        if !self.ephemeral.is_empty() {
            let mut changed = false;
            for set in self.ephemeral.values_mut() {
                for id in ids {
                    changed |= set.remove(id);
                }
            }
            self.ephemeral.retain(|_, s| !s.is_empty());
            if changed {
                self.mark(Dirty::TIMELINES);
            }
        }
        let before = self.outbox.len();
        for id in ids {
            self.outbox.remove(id);
            self.unseal(id);
            self.settle_gone(id);
        }
        if self.outbox.len() != before {
            self.mark(Dirty::TIMELINES);
        }
    }

    /// See [`Timeline::begin_load_thread`]; prefer [`Self::begin_load_thread_ticket`].
    pub fn begin_load_thread(&mut self, tmid: &str) -> Option<u64> {
        self.begin_load_thread_ticket(tmid).map(|(o, _)| o)
    }

    /// Starts a thread page request; pass the ticket to [`Self::finish_load_thread_ticket`].
    /// The offset counts from the newest reply: request it with
    /// `RestClient::thread_messages_latest` (not the oldest-first
    /// `thread_messages`) and `timeline::thread::page_count` replies.
    pub fn begin_load_thread_ticket(&mut self, tmid: &str) -> Option<(u64, PageTicket)> {
        let o = self.threads.get_mut(tmid)?.begin_load_thread_ticket();
        if o.is_some() {
            self.mark_thread(tmid);
        }
        o
    }

    /// Completes a thread page request (dropped when none is outstanding).
    pub fn finish_load_thread(&mut self, tmid: &str, result: Result<Paginated<Message>, String>) {
        self.finish_thread(tmid, None, result);
    }

    /// Completes [`Self::begin_load_thread_ticket`]; a stale result is dropped.
    pub fn finish_load_thread_ticket(
        &mut self,
        tmid: &str,
        ticket: PageTicket,
        result: Result<Paginated<Message>, String>,
    ) -> bool {
        self.finish_thread(tmid, Some(ticket), result)
    }

    fn finish_thread(
        &mut self,
        tmid: &str,
        ticket: Option<PageTicket>,
        result: Result<Paginated<Message>, String>,
    ) -> bool {
        let rid = self.threads.get(tmid).map(|t| t.rid().to_owned());
        let watermark = rid.as_deref().and_then(|r| self.room_watermark(r));
        let Some(t) = self.threads.get_mut(tmid) else {
            return false;
        };
        let ids: Vec<String> = result
            .as_ref()
            .map(|p| p.items.iter().map(|m| m.id.clone()).collect())
            .unwrap_or_default();
        let newest_reply = result.as_ref().ok().and_then(|p| {
            p.items
                .iter()
                .filter(|m| m.hidden != Some(true))
                .filter_map(|m| m.ts)
                .max()
        });
        let applied = match ticket {
            Some(tk) => t.finish_load_thread_ticket(tk, result),
            None => t.finish_load_thread(result),
        };
        if applied {
            if let Some(w) = watermark {
                t.set_sync_watermark_if_missing(w);
            }
            let parent = t.parent().cloned();
            // A dropped page brought no server copy of a pending reply.
            if !t.pagination.last_page_dropped {
                self.confirm_delivered(&ids);
            }
            self.mark_thread(tmid);
            if let Some(p) = parent {
                self.index_parents(&[p]);
            }
            if self.thread_index.bump_activity(tmid, newest_reply) {
                self.mark(Dirty::THREAD_INDEX);
            }
        }
        applied
    }

    /// The local time of a message written in `rid` at `now`: after that of
    /// every message of the room that is not sent yet, also when the device's
    /// clock was set back since, to the millisecond the outbox keeps. One left
    /// to the user, or waiting for what only the user or the room's encryption
    /// brings, may stay for days and holds no other: it does not hand on a time
    /// so far ahead that a deletion would be looked for only from after the
    /// writing (`send_queue::look_up`). The server's time replaces it.
    pub(crate) fn local_time(&self, rid: &str, now: RcDate) -> RcDate {
        self.outbox
            .values()
            .filter(|i| i.message.rid == rid)
            .filter_map(|i| {
                let stays = matches!(
                    i.waiting(),
                    Some(WaitFor::Consent | WaitFor::Encryption | WaitFor::RoomKey)
                );
                Some((i.is_unsent() || stays, i.message.ts?))
            })
            .filter(|(left, ts)| {
                let ahead = ts.timestamp_millis().saturating_sub(now.timestamp_millis());
                !left || ahead <= DELETED_LOOKBACK_MS
            })
            .map(|(_, ts)| ts)
            .max()
            .map_or(now, |newest| time_after(newest, now))
    }

    /// Builds a local message for the composer (client `_id`, author = me, ts =
    /// now, after the unsent ones of the room: [`Self::local_time`]).
    pub fn new_local_message(
        &self,
        rid: &str,
        text: &str,
        tmid: Option<&str>,
        tshow: bool,
    ) -> Message {
        let u = self
            .me
            .as_ref()
            .map(|m| rocketchat::models::UserRef {
                id: m.id.clone(),
                username: m.username.clone(),
                name: m.name.clone(),
            })
            .unwrap_or_default();
        Message {
            id: rocketchat::ids::random_id(),
            rid: rid.to_owned(),
            msg: text.to_owned(),
            ts: Some(self.local_time(rid, RcDate::now())),
            u,
            tmid: tmid.map(str::to_owned),
            tshow: (tmid.is_some() && tshow).then_some(true),
            temp: Some(true),
            ..Default::default()
        }
    }

    /// Adds a pending message to the outbox and the open room/thread timelines.
    /// In an encrypted room it is sealed ([`Self::seal_text`]).
    pub fn add_pending(&mut self, m: Message) {
        self.seal_text(&m.id, &m.rid);
        self.settle_gone(&m.id);
        self.outbox.insert(
            m.id.clone(),
            TimelineItem {
                message: m.clone(),
                state: DeliveryState::Sending,
            },
        );
        self.mark(Dirty::TIMELINES);
        if let Some(tmid) = m.tmid.clone()
            && let Some(t) = self.threads.get_mut(&tmid)
            && t.insert_pending(m.clone())
        {
            self.mark_thread(&tmid);
        }
        let rid = m.rid.clone();
        if let Some(t) = self.timelines.get_mut(&rid)
            && t.accepts(&m)
            && t.insert_pending(m)
        {
            self.mark_timeline(&rid);
        }
    }

    /// The text of message `id` is written now for room `rid`: what the room
    /// asks of it stays ([`Self::is_sealed`], [`Self::asks_before_plain`]). A
    /// seal it has is never weakened.
    pub(super) fn seal_text(&mut self, id: &str, rid: &str) {
        let seal = match outgoing::mode(self, rid) {
            outgoing::Mode::Encrypt(_) => Seal::Encrypted,
            outgoing::Mode::Unencrypted => Seal::Asks,
            // The composer accepts nothing in a blocked room: a message
            // written before is only waiting there.
            outgoing::Mode::Plain | outgoing::Mode::Blocked => return,
        };
        self.set_seal(id, seal);
    }

    /// The person had pending message `id` sent again and it was accepted for
    /// encryption: from now on it goes out encrypted or not at all
    /// ([`Self::is_sealed`]).
    pub fn seal_encrypted(&mut self, id: &str) {
        self.set_seal(id, Seal::Encrypted);
    }

    pub(super) fn set_seal(&mut self, id: &str, seal: Seal) {
        let kept = match self.seals.get(id) {
            Some(Seal::Encrypted) => true,
            Some(Seal::Asks) => matches!(seal, Seal::Question(_)),
            Some(Seal::Question(_)) | None => false,
        };
        if !kept {
            self.seals.insert(id.to_owned(), seal);
        }
    }

    /// The person agreed to readable text in `rid`: what was written there
    /// under that question ([`Seal::Question`]) needs no second word.
    pub(super) fn unseal_answered(&mut self, rid: &str, why: Why) {
        let (outbox, scheduled) = (&self.outbox, &self.scheduled);
        self.seals.retain(|id, seal| {
            let in_room = outbox
                .get(id)
                .map(|i| &i.message)
                .or_else(|| scheduled.get(id).map(|s| &s.message))
                .is_some_and(|m| m.rid == rid);
            *seal != Seal::Question(why) || !in_room
        });
    }

    /// Message `id` left the outbox or the schedule: its seal goes unless it
    /// is in the other.
    pub(super) fn unseal(&mut self, id: &str) {
        if !self.outbox.contains_key(id) && self.scheduled.get(id).is_none() {
            self.seals.remove(id);
        }
    }

    /// Whether pending or scheduled message `id` was accepted, or sent once,
    /// while its room encrypted: it goes out encrypted or waits, whatever the
    /// room is now ([`outgoing::message_mode`]), and is not written to disk.
    pub fn is_sealed(&self, id: &str) -> bool {
        self.seals.get(id) == Some(&Seal::Encrypted)
    }

    /// Whether pending or scheduled message `id` was accepted while its room
    /// was encrypted without a usable key: unencrypted it goes out only on the
    /// user's word, whatever the room is now, and is not written to disk.
    pub fn asks_before_plain(&self, id: &str) -> bool {
        matches!(self.seals.get(id), Some(Seal::Asks | Seal::Question(_)))
    }

    /// Whether the text of `id` was written while its room had an open question:
    /// the yes to it lets the text go ([`Self::agree_to_readable`]).
    pub fn waits_for_answer(&self, id: &str) -> bool {
        matches!(self.seals.get(id), Some(Seal::Question(_)))
    }

    fn for_pending(&mut self, rid: &str, tmid: Option<&str>, f: impl Fn(&mut Timeline) -> bool) {
        if let Some(tmid) = tmid
            && let Some(t) = self.threads.get_mut(tmid)
            && f(t)
        {
            self.mark_thread(tmid);
        }
        if let Some(t) = self.timelines.get_mut(rid)
            && f(t)
        {
            self.mark_timeline(rid);
        }
    }

    fn set_outbox_state(&mut self, id: &str, state: DeliveryState) {
        if let Some(item) = self.outbox.get_mut(id)
            && item.state != state
        {
            item.state = state;
            self.mark(Dirty::TIMELINES);
        }
    }

    pub fn mark_pending_failed(&mut self, rid: &str, tmid: Option<&str>, id: &str, error: &str) {
        self.set_outbox_state(
            id,
            DeliveryState::Failed {
                error: error.to_owned(),
                waiting: None,
            },
        );
        self.for_pending(rid, tmid, |t| t.mark_failed(id, error));
    }

    /// The message is sent by itself once `waiting` is over.
    pub fn mark_pending_waiting(
        &mut self,
        rid: &str,
        tmid: Option<&str>,
        id: &str,
        waiting: WaitFor,
    ) {
        self.set_outbox_state(
            id,
            DeliveryState::Failed {
                error: String::new(),
                waiting: Some(waiting),
            },
        );
        self.for_pending(rid, tmid, |t| t.mark_waiting(id, waiting));
    }

    /// The send of pending message `id` got no answer: the server may have
    /// it, so it is looked up before it is sent again.
    pub fn note_unanswered(&mut self, id: &str) {
        self.send_notes.unanswered.insert(id.to_owned());
    }

    /// New pending message `id` waits only for `ahead`, which is being sent.
    /// One that the composer sends unencrypted into an encrypted room keeps the
    /// user's word for that.
    pub fn note_behind(&mut self, id: &str, ahead: &str) {
        let asks = self.outbox.get(id).is_some_and(|i| {
            matches!(
                outgoing::mode(self, &i.message.rid),
                outgoing::Mode::Unencrypted
            )
        });
        if asks {
            self.note_send_now(id, true);
        }
        self.send_notes
            .after
            .insert(id.to_owned(), ahead.to_owned());
    }

    /// The user wants pending message `id` sent now. `plain`: the row said
    /// that it goes out unencrypted ([`WaitFor::RoomKey`], [`WaitFor::Consent`]).
    pub fn note_send_now(&mut self, id: &str, plain: bool) {
        self.send_notes.now.insert(id.to_owned(), plain);
    }

    /// The server's rate limit turned a send away: nothing is sent by itself
    /// before `at` (UTC ms).
    pub fn note_send_pause(&mut self, at: i64) {
        self.send_notes.not_before = self.send_notes.not_before.max(Some(at));
    }

    /// What the queue of unsent messages has not taken yet, once.
    pub fn take_send_notes(&mut self) -> super::SendNotes {
        std::mem::take(&mut self.send_notes)
    }

    /// Rooms holding a message left to the user ([`TimelineItem::needs_user`]);
    /// `true` when all of them are replies shown only in their threads.
    pub fn rooms_with_unsent(&self) -> std::collections::BTreeMap<String, bool> {
        let mut rooms = std::collections::BTreeMap::new();
        for i in self.outbox.values().filter(|i| i.needs_user()) {
            let m = &i.message;
            let in_thread = m.tmid.is_some() && m.tshow != Some(true);
            *rooms.entry(m.rid.clone()).or_insert(true) &= in_thread;
        }
        rooms
    }

    /// Whether thread `tmid` holds a reply left to the user.
    pub fn thread_has_unsent(&self, tmid: &str) -> bool {
        self.outbox
            .values()
            .any(|i| i.needs_user() && i.message.tmid.as_deref() == Some(tmid))
    }

    /// The message is being sent; in a room that encrypts it is sealed
    /// ([`Self::is_sealed`]).
    pub fn mark_pending_sending(&mut self, rid: &str, tmid: Option<&str>, id: &str) {
        if matches!(outgoing::mode(self, rid), outgoing::Mode::Encrypt(_)) {
            self.seals.insert(id.to_owned(), Seal::Encrypted);
        }
        self.set_outbox_state(id, DeliveryState::Sending);
        self.for_pending(rid, tmid, |t| t.mark_sending(id));
    }

    pub fn discard_pending(&mut self, rid: &str, tmid: Option<&str>, id: &str) {
        if self.outbox.remove(id).is_some() {
            self.mark(Dirty::TIMELINES);
        }
        self.unseal(id);
        self.for_pending(rid, tmid, |t| t.discard_pending(id));
    }
}

/// `now`, or the millisecond after `earlier` when that is not later.
pub(super) fn time_after(earlier: RcDate, now: RcDate) -> RcDate {
    let last = earlier.timestamp_millis();
    if now.timestamp_millis() > last {
        return now;
    }
    RcDate::from_millis(last.saturating_add(1)).unwrap_or(earlier)
}
