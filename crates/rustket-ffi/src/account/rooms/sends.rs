//! What is sent by itself: the core's queue (`rustket_core::send_queue`, the
//! desktop's rule) in an account. A message written while the server cannot be
//! reached, one whose send failed in passing and one behind another of its room
//! wait there and go out from [`pass`], at the end of every batch.
//!
//! - By themselves they go out only while the session is connected and the
//!   rooms are up to date since, so never while the app is suspended, nor
//!   behind a message that was on its way at the suspension, nor on the answer
//!   of a look-up that ran then ([`suspending`]).
//! - Whether one goes encrypted, plain or not at all is the core's
//!   `outgoing::message_mode`, asked when its turn comes.
//! - A send of an earlier connection that got no answer is given up once the
//!   rooms are up to date; the message is looked up before it goes again.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rocketchat::models::Message;
use rustket_core::e2e::outgoing::{self, Mode};
use rustket_core::send_queue::{self, Moment, SendQueue, Turn};
use rustket_core::timeline::WaitFor;
use rustket_core::workspace::ConnectionState;
use tokio::task::AbortHandle;

use super::{RoomDone, SendError, SendHow, set_failed, spawn_send, unread, wall_now};
use crate::account::actor::{Actor, Done};
use crate::account::cache::unsent;
use crate::account::{kept, lifecycle};
use crate::dto::timeline::FailedSend;
use crate::{ErrorInfo, FfiError};

/// A send whose result is not in.
pub(super) struct Going {
    /// Dropped with the entry: a task that has not sent yet (it waits for the
    /// disk, or asks first) does not then. `None`: the app was suspended while
    /// it asked.
    pub(super) _wanted: Option<Arc<()>>,
    /// It asks the server before it sends: an earlier attempt may have
    /// arrived, or what it answers is still to be looked for.
    pub(super) asks: bool,
    /// Tells it from an earlier send of the same message.
    pub(super) number: u64,
    /// `Workspace::connection_number` when it began.
    pub(super) connection: u64,
    pub(super) task: AbortHandle,
}

/// The sends of an account.
#[derive(Default)]
pub(in crate::account) struct Sends {
    pub(super) queue: SendQueue<()>,
    /// By message id: discarded, settled by the stream or signed out, an entry
    /// goes.
    pub(super) going: std::collections::HashMap<String, Going>,
    /// Replies from notifications made while the server could not be asked, by
    /// message id: what each answers is looked for before it goes.
    pub(super) looks: std::collections::HashMap<String, super::quick::Answers>,
    /// Pending messages whose id the host gave (`SendOptions.id`) or that were
    /// read from the disk: a refusal may say that an earlier process sent it.
    pub(super) given: HashSet<String>,
    next: u64,
    /// When the next message that failed in passing is tried again.
    wake: Option<Instant>,
}

impl Sends {
    /// The number of a send that starts now.
    pub(super) fn number(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// Whether the result of send `number` of message `id` is waited for.
    pub(super) fn is_current(&self, id: &str, number: u64) -> bool {
        self.going.get(id).is_some_and(|g| g.number == number)
    }

    /// Message `id` is settled.
    pub(super) fn forget(&mut self, id: &str) {
        self.going.remove(id);
        self.looks.remove(id);
        self.given.remove(id);
        self.queue.sending.remove(id);
        self.queue.unconfirmed.remove(id);
        self.queue.forget(id);
    }

    /// Whether an attempt to send pending message `id` may have arrived.
    pub(super) fn unsure(&self, id: &str) -> bool {
        self.queue.unconfirmed.contains(id)
    }

    /// Keeps what belongs to a pending message.
    pub(super) fn prune(&mut self, ws: &rustket_core::Workspace) {
        let q = &mut self.queue;
        if self.going.is_empty()
            && q.sending.is_empty()
            && q.unconfirmed.is_empty()
            && self.looks.is_empty()
            && self.given.is_empty()
        {
            return;
        }
        let pending: HashSet<&str> = ws.outbox_items().map(|i| i.message.id.as_str()).collect();
        self.going.retain(|id, _| pending.contains(id.as_str()));
        self.looks.retain(|id, _| pending.contains(id.as_str()));
        self.given.retain(|id| pending.contains(id.as_str()));
        q.sending.retain(|id, ()| pending.contains(id.as_str()));
        q.unconfirmed.retain(|id| pending.contains(id.as_str()));
    }
}

/// When the actor looks at the queue again without another input.
pub(in crate::account) fn wake(actor: &Actor) -> Option<Instant> {
    actor.rooms.sends.wake
}

/// Message `id` of `rid`, sent from here, has its answer: one that went out by
/// itself may have read its room (`rustket_core::unseen`).
pub(super) fn ended(actor: &mut Actor, rid: &str, id: &str, result: &Result<Message, SendError>) {
    let at = result.as_ref().ok().and_then(|m| m.ts);
    actor
        .ws
        .unseen_sent(rid, id, at.map(|at| at.timestamp_millis()));
}

/// Keeps rooms unread that nobody read while a message of `turns` went out by
/// itself (`SendQueue::keep_unseen`), with a request after the last one that
/// takes its place among the room's own marks.
fn keep_unseen(actor: &mut Actor, turns: &[Turn]) {
    let seen: HashSet<String> = (turns.iter())
        .map(|t| &t.message.rid)
        .filter(|rid| super::readable(actor, rid))
        .cloned()
        .collect();
    let queue = &actor.rooms.sends.queue;
    let asks = queue.keep_unseen(&mut actor.ws, turns, |rid| seen.contains(rid));
    let Some(rest) = actor.rest.clone().filter(|_| !asks.is_empty()) else {
        return;
    };
    for ask in asks {
        let mut place = unread::unread_place(actor, ask.rid(), false);
        let (rest, tx, epoch) = (rest.clone(), actor.done_tx.clone(), actor.epoch);
        tokio::spawn(async move {
            place.come().await;
            let answer = ask.run(rest).await;
            let _ = tx.send(Done::Room(RoomDone::Unseen { epoch, answer }));
        });
    }
}

/// [`wake`] came: the batch's [`pass`] looks.
pub(in crate::account) fn woken(actor: &mut Actor) {
    actor.rooms.sends.wake = None;
}

pub(super) fn now_ms(actor: &Actor) -> i64 {
    wall_now(actor).timestamp_millis()
}

fn connected(actor: &Actor) -> bool {
    !lifecycle::is_suspended(actor)
        && actor.session.handle.is_some()
        && *actor.ws.connection() == ConnectionState::Connected
}

/// The app is about to be suspended (`SendQueue::suspended`). A send that asks
/// first may still learn that its message is there, but sends nothing any more:
/// the room may be encrypted by the answer. It waits then
/// ([`SendError::Suspended`]).
pub(super) fn suspending(actor: &mut Actor) {
    let sends = &mut actor.rooms.sends;
    sends.queue.suspended(&mut actor.ws);
    for g in sends.going.values_mut().filter(|g| g.asks) {
        g._wanted = None;
    }
}

/// Before the batch's pass over the offline cache, which writes what changes
/// here: sends the messages whose turn it is and says on the others what they
/// wait for.
pub(in crate::account) fn pass(actor: &mut Actor) {
    actor.rooms.sends.wake = None;
    // Until the memory of encrypted rooms is read nothing is decided.
    if !actor.is_signed_in() || kept::is_reading(actor) {
        return;
    }
    actor.ws.end_holds(Instant::now());
    let now = now_ms(actor);
    let up = connected(actor) && actor.ws.last_sync().is_some() && actor.ws.is_up_to_date();
    let rest = actor.rest.clone();
    let (ws, sends) = (&mut actor.ws, &mut actor.rooms.sends);
    sends.queue.follow(ws);
    let mut given_up = Vec::new();
    if up {
        let connection = ws.connection_number();
        sends.queue.after_reconnect(connection, now);
        let old: Vec<String> = (sends.going.iter())
            .filter(|(_, g)| g.connection != connection)
            .map(|(id, _)| id.clone())
            .collect();
        for id in &old {
            if let Some(g) = sends.going.remove(id) {
                g.task.abort();
            }
        }
        if !old.is_empty() {
            tracing::debug!(server = %actor.sid, sends = old.len(), "sends without an answer are given up");
        }
        given_up.clone_from(&old);
        sends.queue.give_up(ws, old);
    }
    // "Send now" into an encrypted room as plain text holds while this device
    // knows that it has no key (`dto::encryption::send_mode`).
    let blocked: Vec<String> = (ws.outbox_items())
        .filter(|i| sends.queue.now.get(&i.message.id) == Some(&true))
        .filter(|i| {
            matches!(
                crate::dto::encryption::send_mode(ws, &i.message.rid),
                Mode::Blocked
            )
        })
        .map(|i| i.message.id.clone())
        .collect();
    for id in blocked {
        sends.queue.now.remove(&id);
    }
    let moment = Moment {
        now,
        connected: up,
        client: rest.is_some(),
    };
    let going = &sends.going;
    let turns = sends
        .queue
        .take_turns(ws, moment, |id| going.contains_key(id));
    if up {
        let wait = sends.queue.retry_at(now).map(|at| at.saturating_sub(now));
        sends.wake = wait
            .and_then(|ms| u64::try_from(ms).ok())
            .and_then(|ms| Instant::now().checked_add(Duration::from_millis(ms)));
    }
    let given_up: Vec<(String, String)> = (ws.outbox_items())
        .filter(|i| given_up.contains(&i.message.id))
        .map(|i| (i.message.rid.clone(), i.message.id.clone()))
        .collect();
    for (rid, id) in given_up {
        let record = FailedSend {
            error: ErrorInfo::from(&FfiError::NotConnected),
            maybe_sent: true,
        };
        set_failed(actor, &rid, &id, Some(record));
    }
    keep_unseen(actor, &turns);
    let hold = actor.ws.holds_until();
    let sends = &mut actor.rooms.sends;
    sends.wake = sends.wake.into_iter().chain(hold).min();
    let Some(rest) = rest else { return };
    for turn in turns {
        let Turn {
            message: m,
            mode,
            check_first: _,
            by_user,
            by_itself: _,
        } = turn;
        let how = match mode {
            Mode::Encrypt(mgr) => SendHow::Encrypt(mgr),
            Mode::Plain | Mode::Unencrypted => SendHow::Plain,
            // `take_turns` gives no blocked one, and nothing of one leaves.
            Mode::Blocked => {
                let why = outgoing::held_for(&actor.ws, &m);
                (actor.ws).mark_pending_waiting(&m.rid, m.tmid.as_deref(), &m.id, why);
                continue;
            }
        };
        actor.rooms.sends.queue.sending.insert(m.id.clone(), ());
        set_failed(actor, &m.rid, &m.id, None);
        let gate = unsent::gate(actor);
        spawn_send(actor, rest.clone(), &m, how, by_user, gate, None);
    }
}

/// Whether new message `m`, not in the outbox yet, waits instead of going out
/// at once, and for what: an earlier one of its room (its id), or the rooms'
/// state (saved data does not know whether the room was encrypted since).
pub(super) fn waits(actor: &Actor, m: &Message) -> Option<(WaitFor, Option<String>)> {
    let going = &actor.rooms.sends.going;
    let ahead = send_queue::ahead_of(&actor.ws, m, |id| going.contains_key(id));
    if ahead.is_some() {
        return Some((WaitFor::InFlight, ahead));
    }
    (!rustket_core::cache::account::live(&actor.ws)).then_some((WaitFor::Connection, None))
}

/// The send of pending message `id` failed with `e`: whether it waits in the
/// queue now. Otherwise the person decides.
pub(super) fn failed(
    actor: &mut Actor,
    rid: &str,
    tmid: Option<&str>,
    id: &str,
    e: &SendError,
) -> bool {
    let now = now_ms(actor);
    let connected = connected(actor);
    let (ws, q) = (&mut actor.ws, &mut actor.rooms.sends.queue);
    let queued = q.sending.remove(id).is_some();
    if matches!(e, SendError::Unclear(_)) {
        q.unconfirmed.insert(id.to_owned());
    }
    match e {
        SendError::Server(e) | SendError::Unclear(e) if queued => {
            q.failed(ws, rid, tmid, id, e, connected, now)
        }
        SendError::Server(e) | SendError::Unclear(e) => {
            if e.may_have_arrived() {
                q.unconfirmed.insert(id.to_owned());
            }
            let passing = e.is_passing();
            if passing {
                send_queue::failed_in_passing(ws, rid, tmid, id, e, now);
            }
            passing
        }
        SendError::NotStored(_) => {
            q.unconfirmed.remove(id);
            false
        }
        // The keys went away between the turn and the send (a suspension, a
        // new session): it waits for them, a text that is too large does not.
        SendError::NotEncrypted => {
            let text = (ws.outbox_item(id))
                .map(|i| i.message.msg.clone())
                .unwrap_or_default();
            !outgoing::too_large(ws, rid, &text) && q.again(ws, rid, tmid, id, now)
        }
        SendError::Suspended => {
            ws.mark_pending_waiting(rid, tmid, id, WaitFor::Connection);
            true
        }
        SendError::NotYet if queued => q.again(ws, rid, tmid, id, now),
        SendError::NotYet => {
            ws.mark_pending_waiting(rid, tmid, id, WaitFor::Connection);
            true
        }
        SendError::Deleted | SendError::NotThere => false,
    }
}
