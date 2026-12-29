//! The queue of messages that are sent by themselves: those written without a
//! connection, those whose send failed in passing and those written behind one
//! of their room that waits or is on its way. The rule only: which message may
//! go now, what the others wait for ([`WaitFor`]), when a failed one is tried
//! again and when it is left to the user. The app runs the sends, keeps their
//! tasks in [`SendQueue::sending`] and says what became of them.
//!
//! - A message that waits is `DeliveryState::Failed { waiting: Some(_) }` in
//!   the workspace; one with an error is left to the user and not in the queue.
//! - Whether a message goes out encrypted, plain or not at all is decided by
//!   `e2e::outgoing::message_mode` when its turn comes.
//! - One that may have arrived is looked up before it is sent again
//!   ([`look_up`]).

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use rocketchat::models::Message;
use rocketchat::{Error, RcDate, RestClient};

use crate::Workspace;
use crate::cache::account::live;
use crate::e2e::outgoing::{self, Mode, held_by_seal, held_for, message_mode};
use crate::timeline::{DeliveryState, TimelineItem, WaitFor};
use crate::unseen::Ask;

/// Tries of a queued message failing in passing (network, 5xx, rate limit)
/// while connected before it is left failed: these go out with nobody
/// watching.
pub const MAX_SEND_TRIES: u32 = 5;
/// Longest wait an answer's `Retry-After` is given: a proxy may ask for hours.
pub const MAX_RETRY_AFTER: Duration = Duration::from_secs(600);
/// First wait of a queued message that failed in passing.
pub const RETRY_FIRST_MS: i64 = 15_000;
/// Longest wait for the next try once the connection was made anew.
pub const RETRY_RECONNECTED_MS: i64 = 3_000;
/// Rooms whose queued messages are sent at the same time by themselves (the
/// server takes five messages a second of a user).
pub const MAX_SENDING: usize = 4;
/// How far before a message's local time deletions are looked up: the device's
/// clock may be ahead of the server's by minutes or by a wrong time zone.
pub(crate) const DELETED_LOOKBACK_MS: i64 = 24 * 60 * 60 * 1000;

/// Wait before the next try of a queued message after `tries` transient
/// failures: 15 s doubling, at most 5 min (at least what a rate limit asks,
/// up to [`MAX_RETRY_AFTER`]).
pub fn retry_delay_ms(tries: u32, e: &Error) -> i64 {
    let backoff = backoff_ms(tries);
    match e {
        Error::RateLimited {
            retry_after: Some(d),
            ..
        } => backoff.max(i64::try_from((*d).min(MAX_RETRY_AFTER).as_millis()).unwrap_or(i64::MAX)),
        _ => backoff,
    }
}

fn backoff_ms(tries: u32) -> i64 {
    (RETRY_FIRST_MS << tries.saturating_sub(1).min(5)).min(300_000)
}

/// Whether a queued message whose send failed with `e` while connected
/// waits for another try, after `tries` failed tries before.
pub fn retries(e: &Error, tries: u32) -> bool {
    e.is_passing() && tries < MAX_SEND_TRIES
}

/// The newest message of the room of new message `m` that is not sent and has
/// to go before it: one that waits, or one on its way (`in_flight`: a send of
/// it runs). `None`: `m` goes out at once. (In a room whose key is missing
/// while the server allows plaintext only one on its way holds others: what
/// waits there waits for the user. Nor does a message that waits only because
/// it was written for an encrypted room.)
pub fn ahead_of(ws: &Workspace, m: &Message, in_flight: impl Fn(&str) -> bool) -> Option<String> {
    let asks = matches!(outgoing::mode(ws, &m.rid), Mode::Unencrypted);
    ws.outbox_items()
        .filter(|i| {
            i.message.rid == m.rid
                && (i.is_waiting() && !asks && !held_by_seal(ws, &i.message)
                    || i.state == DeliveryState::Sending && in_flight(&i.message.id))
        })
        .max_by_key(|i| (i.message.ts, &i.message.id))
        .map(|i| i.message.id.clone())
}

/// A send that is not the queue's failed with `e` in passing: message `id`
/// (a reply in `tmid`) waits in the queue from now on, and a rate limit holds
/// everything that goes out by itself.
pub fn failed_in_passing(
    ws: &mut Workspace,
    rid: &str,
    tmid: Option<&str>,
    id: &str,
    e: &Error,
    now: i64,
) {
    if matches!(e, Error::RateLimited { .. }) {
        ws.note_send_pause(now + retry_delay_ms(1, e));
    }
    ws.mark_pending_waiting(rid, tmid, id, WaitFor::Connection);
}

/// What the queue is judged by ([`SendQueue::take_turns`]).
#[derive(Debug, Clone, Copy)]
pub struct Moment {
    /// The device's clock (UTC ms).
    pub now: i64,
    /// The server answers and the rooms' state was brought up to date since
    /// (`Workspace::is_up_to_date`): messages go out by themselves.
    pub connected: bool,
    /// There is a client to send with.
    pub client: bool,
}

/// A message whose turn it is. It is marked as being sent.
#[derive(Debug, Clone)]
pub struct Turn {
    pub message: Message,
    /// How it goes out: never [`Mode::Blocked`].
    pub mode: Mode,
    /// It may have arrived before (and been deleted since): [`look_up`].
    pub check_first: bool,
    /// Sent on the user's word.
    pub by_user: bool,
    /// Nobody asked for it now: neither the user's word, nor just written
    /// behind one on its way.
    pub by_itself: bool,
}

/// The queue of one account. `T` is the app's handle of a running send.
#[derive(Debug)]
pub struct SendQueue<T> {
    /// Ids sent without an answer, also by an earlier run (possibly
    /// delivered, possibly deleted since).
    pub unconfirmed: HashSet<String>,
    /// Outbox ids to send once the server is reachable.
    pub queued: HashSet<String>,
    /// Queued ids written while the message before them (its id) was being
    /// sent: once that one is sent they go out as from the composer. If it
    /// was not, or the app was suspended meanwhile ([`SendQueue::suspended`]),
    /// they are ordinary queued ones.
    pub after: HashMap<String, String>,
    /// Queued ids the user wants sent now: they wait neither for `retry`
    /// nor for the realtime connection. `true`: the row said that it goes out
    /// unencrypted.
    pub now: HashMap<String, bool>,
    /// Those of `now` that an earlier pass held behind one on its way, and
    /// those from before a suspension.
    held: HashSet<String>,
    /// Outbox ids being sent by this queue, with their tasks.
    pub sending: HashMap<String, T>,
    /// Queued ids that came from the scheduled queue (a final failure is
    /// announced: nobody watches them go out).
    pub scheduled: HashSet<String>,
    /// Failures in passing per queued id.
    pub tries: HashMap<String, u32>,
    /// When a queued id that failed in passing is tried again (UTC ms).
    pub retry: HashMap<String, i64>,
    /// No queued message is sent before this (UTC ms): the rate limit.
    pub paused: Option<i64>,
    /// The connection (`Workspace::connection_number`) whose resync was last
    /// seen to have arrived.
    caught_up: u64,
}

impl<T> Default for SendQueue<T> {
    fn default() -> Self {
        Self {
            unconfirmed: HashSet::new(),
            queued: HashSet::new(),
            after: HashMap::new(),
            now: HashMap::new(),
            held: HashSet::new(),
            sending: HashMap::new(),
            scheduled: HashSet::new(),
            tries: HashMap::new(),
            retry: HashMap::new(),
            paused: None,
            caught_up: 0,
        }
    }
}

impl<T> SendQueue<T> {
    /// When queued message `id` may go out by itself (UTC ms).
    pub fn due(&self, id: &str) -> Option<i64> {
        self.retry.get(id).copied().max(self.paused)
    }

    /// When the next queued message is tried again after a transient failure
    /// (UTC ms, after `now`), for the app's timer.
    pub fn retry_at(&self, now: i64) -> Option<i64> {
        self.queued
            .iter()
            .filter_map(|id| self.due(id))
            .filter(|at| *at > now)
            .min()
    }

    /// A queued message was sent, dropped or given up.
    pub fn forget(&mut self, id: &str) {
        self.queued.remove(id);
        self.after.remove(id);
        self.now.remove(id);
        self.scheduled.remove(id);
        self.tries.remove(id);
        self.retry.remove(id);
    }

    /// Brings the queue in step with the outbox: a waiting message is in it,
    /// one left for the user is not. Takes the composers' notes.
    pub fn follow(&mut self, ws: &mut Workspace) {
        let notes = ws.take_send_notes();
        self.unconfirmed.extend(notes.unanswered);
        self.paused = self.paused.max(notes.not_before);
        self.after.extend(notes.after);
        for (id, plain) in notes.now {
            // The user's word starts the count again.
            self.tries.remove(&id);
            self.held.remove(&id);
            self.now.insert(id, plain);
        }
        let mut ids = HashSet::new();
        for i in ws.outbox_items() {
            let id = i.message.id.as_str();
            ids.insert(id);
            if i.is_waiting() {
                if !self.queued.contains(id) {
                    self.queued.insert(id.to_owned());
                }
            } else if i.is_unsent() {
                self.forget(id);
            }
        }
        self.queued.retain(|id| ids.contains(id.as_str()));
        self.after.retain(|id, _| ids.contains(id.as_str()));
        self.now.retain(|id, _| ids.contains(id.as_str()));
        self.held.retain(|id| self.now.contains_key(id));
        self.retry.retain(|id, _| ids.contains(id.as_str()));
        self.tries.retain(|id, _| ids.contains(id.as_str()));
        self.unconfirmed.retain(|id| ids.contains(id.as_str()));
    }

    /// The first pass after the resync of connection number `connection`: what
    /// kept the server from taking the queued messages may be over, so their
    /// count starts again and none waits long. The rate limit's pause stays.
    pub fn after_reconnect(&mut self, connection: u64, now: i64) {
        if std::mem::replace(&mut self.caught_up, connection) == connection {
            return;
        }
        self.tries.clear();
        self.sooner(now + RETRY_RECONNECTED_MS);
    }

    /// The app is suspended: a room may be encrypted from now on without this
    /// device knowing. What was written or said before is not enough any more
    /// to send without a connection, neither the user's word nor a place
    /// behind a message on its way; the messages wait for the rooms' state.
    pub fn suspended(&mut self, ws: &mut Workspace) {
        // Also what was said since the last pass.
        self.follow(ws);
        self.after.clear();
        self.held.extend(self.now.keys().cloned());
        ws.let_all_go();
    }

    /// No wait is longer than [`MAX_RETRY_AFTER`]: a time beyond it is of a
    /// clock that was set back since.
    fn bound_waits(&mut self, now: i64) {
        let longest = i64::try_from(MAX_RETRY_AFTER.as_millis()).unwrap_or(i64::MAX);
        let latest = now.saturating_add(longest);
        self.sooner(latest);
        self.paused = self.paused.map(|t| t.min(latest));
    }

    fn sooner(&mut self, at: i64) {
        for t in self.retry.values_mut() {
            *t = at.min(*t);
        }
    }

    /// The sends of `ids` began on an earlier connection and are given up
    /// without an answer: it may never come, since the client got new
    /// connections and a request under way stays on its old one until it times
    /// out. They may have arrived, so each is looked up when its turn comes.
    /// Asked for once the rooms are up to date: until then a request that is
    /// well still brings its answer.
    pub fn give_up(&mut self, ws: &mut Workspace, ids: impl IntoIterator<Item = String>) {
        for id in ids {
            self.sending.remove(&id);
            let pending = ws
                .outbox_item(&id)
                .map(|i| (i.message.rid.clone(), i.message.tmid.clone()));
            let Some((rid, tmid)) = pending else {
                // The stream or the resync brought the message itself.
                self.forget(&id);
                continue;
            };
            ws.mark_pending_waiting(&rid, tmid.as_deref(), &id, WaitFor::Connection);
            self.retry.remove(&id);
            self.unconfirmed.insert(id.clone());
            self.queued.insert(id);
        }
    }

    /// The queued messages that may go now, the oldest of each room; says on
    /// the others what they wait for ([`WaitFor`]). One message of a room is on
    /// its way at a time, a new one of the composer included (`in_flight`: a
    /// send of it runs), and holds the older and the newer ones, so that the
    /// server keeps their order. By themselves they go out while connected;
    /// those the user wants now wait for neither that nor a retry, only for the
    /// one of their room on its way, and the word is kept meanwhile, but only
    /// while connected: later the room may be encrypted without this device
    /// knowing, so the message then waits like the others. In a room that is
    /// known to be encrypted and has no key here the word to send readable
    /// stays, and counts again with the connection. Those written behind one
    /// that was being sent, once it is sent, for neither as well, unless the app
    /// was suspended since ([`Self::suspended`]). One that goes out only
    /// encrypted (`Workspace::is_sealed`) waits until its room encrypts. Nothing
    /// goes out on saved data, which may not know that the room was encrypted
    /// since; there, and in a room that cannot be written to, the user's word
    /// is not kept for later.
    ///
    /// The wait for one on its way ends with its answer or the time limits of
    /// its requests (the look-up before it and after a refusal have their
    /// own), and once the connection was made anew with
    /// [`Self::give_up`].
    ///
    /// The app starts a send for each and puts its handle into
    /// [`Self::sending`] at once.
    pub fn take_turns(
        &mut self,
        ws: &mut Workspace,
        at: Moment,
        in_flight: impl Fn(&str) -> bool,
    ) -> Vec<Turn> {
        let mut turns: Vec<Turn> = Vec::new();
        self.bound_waits(at.now);
        if self.queued.is_empty() {
            return turns;
        }
        // What changes on the others, written once the look is over: this runs
        // after every batch, so nothing of the outbox is copied for it.
        let mut marks: Vec<(String, WaitFor)> = Vec::new();
        let live = live(ws);
        let client = at.client && live;
        if !client {
            self.now.clear();
        }
        let mut items: Vec<&TimelineItem> = ws.outbox_items().collect();
        items.sort_by(|a, b| (a.message.ts, &a.message.id).cmp(&(b.message.ts, &b.message.id)));
        // Messages not on their way: one written behind such a one is an
        // ordinary queued one from now on.
        let mut stays: HashSet<&str> = items
            .iter()
            .filter(|i| i.is_unsent())
            .map(|i| i.message.id.as_str())
            .collect();
        // Rooms with a message on its way, whatever its time.
        let mut busy: HashSet<&str> = items
            .iter()
            .filter(|i| i.state == DeliveryState::Sending)
            .filter(|i| self.sending.contains_key(&i.message.id) || in_flight(&i.message.id))
            .map(|i| i.message.rid.as_str())
            .collect();
        // What the later messages of a room wait for.
        let mut ahead: HashMap<&str, WaitFor> =
            busy.iter().map(|rid| (*rid, WaitFor::InFlight)).collect();
        for item in items {
            let m = &item.message;
            let (id, rid) = (m.id.as_str(), m.rid.as_str());
            let Some(shown) = item.state.waiting() else {
                continue;
            };
            if !self.queued.contains(id) {
                continue;
            }
            if self
                .after
                .get(id)
                .is_some_and(|a| stays.contains(a.as_str()))
            {
                self.after.remove(id);
            }
            let mode = live.then(|| message_mode(ws, m));
            if !at.connected
                && (busy.contains(rid) || self.held.contains(id))
                && !matches!(mode, Some(Mode::Unencrypted))
            {
                self.now.remove(id);
            }
            let word = self.now.get(id).copied();
            let why = match &mode {
                None => Some(WaitFor::Connection),
                // Not ready to encrypt (keys loading, room key missing, room
                // state unknown, encryption off for one that needs it): never
                // downgraded.
                Some(Mode::Blocked) => {
                    self.now.remove(id);
                    Some(held_for(ws, m))
                }
                // The server allows plaintext: as the composer, but only on
                // the word of a user whom the row told so.
                Some(Mode::Unencrypted) if word != Some(true) => {
                    self.now.remove(id);
                    Some(if held_by_seal(ws, m) {
                        WaitFor::Consent
                    } else {
                        WaitFor::RoomKey
                    })
                }
                Some(_) if word.is_some() => {
                    if busy.contains(rid) {
                        self.held.insert(id.to_owned());
                        Some(WaitFor::InFlight)
                    } else {
                        let old = self.held.contains(id) && !self.after.contains_key(id);
                        (old && !at.connected).then_some(WaitFor::Connection)
                    }
                }
                Some(_) if self.after.contains_key(id) => ahead.get(rid).copied(),
                Some(_) if !at.connected => Some(WaitFor::Connection),
                // The room is being marked unread again: this one reads it.
                Some(_) if ws.unseen.holds_sends(rid) => Some(WaitFor::InFlight),
                Some(_) => ahead
                    .get(rid)
                    .copied()
                    .or_else(|| (self.due(id) > Some(at.now)).then_some(WaitFor::NextTry))
                    .or_else(|| {
                        (self.sending.len() + turns.len() >= MAX_SENDING)
                            .then_some(WaitFor::InFlight)
                    }),
            };
            let mode = match (why, mode) {
                (None, Some(mode)) if client => mode,
                (why, _) => {
                    let why = why.unwrap_or(WaitFor::Connection);
                    if why != WaitFor::InFlight {
                        self.after.remove(id);
                        stays.insert(id);
                    }
                    if why != shown {
                        marks.push((id.to_owned(), why));
                    }
                    if !held_by_seal(ws, m) {
                        ahead.entry(rid).or_insert(WaitFor::Earlier);
                    }
                    continue;
                }
            };
            self.now.remove(id);
            let behind = self.after.remove(id).is_some();
            busy.insert(rid);
            ahead.insert(rid, WaitFor::InFlight);
            turns.push(Turn {
                check_first: self.unconfirmed.contains(id),
                by_user: word.is_some(),
                by_itself: word.is_none() && !behind,
                mode,
                message: m.clone(),
            });
        }
        for (id, why) in marks {
            let place = ws
                .outbox_item(&id)
                .map(|i| (i.message.rid.clone(), i.message.tmid.clone()));
            if let Some((rid, tmid)) = place {
                ws.mark_pending_waiting(&rid, tmid.as_deref(), &id, why);
            }
        }
        for t in &turns {
            let m = &t.message;
            ws.mark_pending_sending(&m.rid, m.tmid.as_deref(), &m.id);
        }
        turns
    }

    /// What others wrote and nobody saw stays unread although messages go out
    /// by themselves ([`crate::unseen`]): after every [`Self::take_turns`], with
    /// its `turns`. `seen`: room `rid` is on screen and its first unread
    /// message was seen. The app runs the requests ([`Ask::run`]) and hands in
    /// their answers ([`Workspace::unseen_answered`]) and the end of every send
    /// of this queue ([`Workspace::unseen_sent`]).
    #[must_use]
    pub fn keep_unseen(
        &self,
        ws: &mut Workspace,
        turns: &[Turn],
        seen: impl Fn(&str) -> bool,
    ) -> Vec<Ask> {
        // What came meanwhile cannot be told from what was missed.
        if ws.unseen.other_connection(ws.connection_number()) {
            ws.let_all_go();
        }
        // A message on the user's word reads its room, as from the composer.
        let kept: HashMap<&str, &[String]> = ws.unseen.rooms().collect();
        let word: Vec<String> = (ws.outbox_items())
            .filter(|i| i.state == DeliveryState::Sending && i.message.tmid.is_none())
            .filter(|i| {
                let id = i.message.id.as_str();
                let turn = turns.iter().find(|t| t.message.id == id);
                kept.get(i.message.rid.as_str()).is_some_and(|going| {
                    !going.iter().any(|g| g == id) && !turn.is_some_and(|t| t.by_itself)
                })
            })
            .map(|i| i.message.rid.clone())
            .collect();
        for rid in word {
            ws.let_go(&rid);
        }
        // A reply reads no room, also one shown in it.
        for t in turns.iter().filter(|t| t.by_itself) {
            let m = &t.message;
            if m.tmid.is_some() {
                continue;
            }
            if seen(&m.rid) {
                ws.let_go(&m.rid);
                ws.unseen.leaving(&m.rid, &m.id);
            } else if let Some(sub) = ws.subscription(&m.rid).cloned() {
                ws.unseen.sending(&sub, &m.id);
            }
        }
        ws.unseen_due()
    }

    /// Queued message `id` was sent.
    pub fn sent(&mut self, id: &str, now: i64) {
        self.forget(id);
        // The server answers: the others need not wait long (one of them may
        // be what it fails on).
        self.paused = None;
        self.sooner(now + RETRY_FIRST_MS);
        self.unconfirmed.remove(id);
    }

    /// The queue's send of message `id` (a reply in `tmid`) failed with `e`;
    /// `connected`: the realtime connection stands. `true`: it waits, for the
    /// connection or for the next try. `false`: it is the user's now, and the
    /// app marks it as failed ([`Self::forget`]).
    #[must_use]
    #[allow(clippy::too_many_arguments)]
    pub fn failed(
        &mut self,
        ws: &mut Workspace,
        rid: &str,
        tmid: Option<&str>,
        id: &str,
        e: &Error,
        connected: bool,
        now: i64,
    ) -> bool {
        if e.may_have_arrived() {
            self.unconfirmed.insert(id.to_owned());
        }
        if e.is_passing() && !connected {
            // The connection went away meanwhile: it waits.
            ws.mark_pending_waiting(rid, tmid, id, WaitFor::Connection);
            return true;
        }
        if !retries(e, self.tried(id)) {
            return false;
        }
        // A blip (network, server overloaded): tried again later, as it goes
        // out with nobody watching.
        let at = self.next_try(id, now, |tries| retry_delay_ms(tries, e));
        if matches!(e, Error::RateLimited { .. }) {
            self.paused = self.paused.max(Some(at));
        }
        ws.mark_pending_waiting(rid, tmid, id, WaitFor::Connection);
        true
    }

    /// Nothing of message `id` left the device when its turn came: it waits
    /// for another one, as after a failure in passing. `false`: tried too often.
    #[must_use]
    pub fn again(
        &mut self,
        ws: &mut Workspace,
        rid: &str,
        tmid: Option<&str>,
        id: &str,
        now: i64,
    ) -> bool {
        if self.tried(id) >= MAX_SEND_TRIES {
            return false;
        }
        self.next_try(id, now, backoff_ms);
        ws.mark_pending_waiting(rid, tmid, id, WaitFor::Connection);
        true
    }

    fn tried(&self, id: &str) -> u32 {
        self.tries.get(id).copied().unwrap_or(0)
    }

    /// Counts a failed try and says when the next one is.
    fn next_try(&mut self, id: &str, now: i64, wait: impl Fn(u32) -> i64) -> i64 {
        let tries = self.tried(id) + 1;
        self.tries.insert(id.to_owned(), tries);
        let at = now + wait(tries);
        self.retry.insert(id.to_owned(), at);
        at
    }
}

/// How a message that may have arrived is looked for.
#[derive(Debug, Clone, Copy, Default)]
pub struct LookUp<'a> {
    /// The user's id: a stored message of someone else is not the one looked
    /// for. `None`: not checked.
    pub me: Option<&'a str>,
    /// The longest wait for each answer; `None`: the client's own.
    pub wait: Option<Duration>,
    /// The device's clock (UTC ms), where a message's time may be ahead of it.
    pub now: Option<i64>,
    /// Sent on the user's word: a deletion that cannot be looked up does not
    /// stop it.
    pub by_user: bool,
}

/// What became of an earlier send of a message.
#[derive(Debug)]
pub enum Earlier {
    /// The server has it.
    Stored(Box<Message>),
    /// It was delivered and deleted since: sent again it would come back.
    Deleted,
    /// The server cannot be asked now.
    Unknown(Error),
}

/// The message as the server has it; a hidden one was deleted (a server that
/// keeps deleted messages).
pub fn found(m: Message) -> Earlier {
    if m.hidden == Some(true) {
        Earlier::Deleted
    } else {
        Earlier::Stored(Box::new(m))
    }
}

async fn within<R>(
    wait: Option<Duration>,
    what: &'static str,
    ask: impl Future<Output = rocketchat::Result<R>>,
) -> rocketchat::Result<R> {
    match wait {
        None => ask.await,
        Some(wait) => tokio::time::timeout(wait, ask)
            .await
            .unwrap_or(Err(Error::Timeout(what))),
    }
}

/// Message `id` of room `rid` on the server; `None` when the message with this
/// id is another one.
pub async fn stored(
    rest: &RestClient,
    rid: &str,
    id: &str,
    how: LookUp<'_>,
) -> rocketchat::Result<Option<Message>> {
    let there = within(how.wait, "chat.getMessage", rest.get_message(id)).await?;
    let same = there.rid == rid && how.me.is_none_or(|me| there.id == id && there.u.id == me);
    Ok(same.then_some(there))
}

/// Asked before message `id` of `rid`, written at `ts`, is sent again although
/// it may have arrived. `None`: it is not there, so it goes out.
pub async fn look_up(
    rest: &RestClient,
    rid: &str,
    id: &str,
    ts: Option<RcDate>,
    how: LookUp<'_>,
) -> Option<Earlier> {
    match stored(rest, rid, id, how).await {
        Ok(Some(there)) => return Some(found(there)),
        // Not known yet: looked up again at the next try.
        Err(e) if e.is_passing() => return Some(Earlier::Unknown(e)),
        _ => {}
    }
    let ts = ts.map(|t| t.timestamp_millis());
    // A time ahead of the device's clock: it was set back since.
    let written = match (ts, how.now) {
        (Some(ts), Some(now)) => Some(ts.min(now)),
        (ts, now) => ts.or(now),
    };
    let since = written.map_or(0, |at| at.saturating_sub(DELETED_LOOKBACK_MS));
    let since = RcDate::from_millis(since).or_else(|| RcDate::from_millis(0))?;
    let sync = rest.chat_sync_messages(rid, since);
    match within(how.wait, "chat.syncMessages", sync).await {
        Ok(sync) if sync.deleted.iter().any(|d| d.id == id) => Some(Earlier::Deleted),
        Ok(_) => None,
        // In a busy room this can fail each time: the user's word is enough,
        // the server refuses an id it has.
        Err(_) if how.by_user => None,
        Err(e) => Some(Earlier::Unknown(e)),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests;
