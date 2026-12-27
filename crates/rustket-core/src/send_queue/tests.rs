use rocketchat::models::{Room, RoomType, Setting};

use super::*;
use crate::e2e::memory::Why;
use crate::e2e::outgoing::Blocked;
use crate::sync::InitialData;
use crate::test_util::{me, msg, sub};
use crate::workspace::Change;

const NOW: i64 = 1_000_000;

fn at(now: i64, connected: bool) -> Moment {
    Moment {
        now,
        connected,
        client: true,
    }
}

fn room(rid: &str, encrypted: bool) -> Room {
    Room {
        id: rid.into(),
        t: RoomType::Private,
        name: Some(rid.into()),
        encrypted: Some(encrypted),
        ..Default::default()
    }
}

fn setting(ws: &mut Workspace, id: &str, v: bool) {
    ws.apply_setting(
        Change::Updated,
        Setting {
            id: id.into(),
            value: serde_json::json!(v),
            ..Default::default()
        },
    );
}

const ROOMS: [&str; 6] = ["a", "b", "c", "d", "e", "f"];

/// A workspace the server has loaded, end-to-end encryption on.
fn live_ws() -> Workspace {
    let mut ws = Workspace::new();
    ws.apply_initial(InitialData {
        me: me("me", "me"),
        subscriptions: ROOMS.map(|r| sub(r, r, RoomType::Private)).into(),
        rooms: ROOMS.map(|r| room(r, false)).into(),
        next_since: RcDate::from_millis(1),
        ..Default::default()
    });
    setting(&mut ws, "E2E_Enable", true);
    setting(&mut ws, "E2E_Allow_Unencrypted_Messages", false);
    ws
}

/// Message `id` waits in `rid`, written at `ms`.
fn waits(ws: &mut Workspace, id: &str, rid: &str, ms: i64) {
    ws.add_pending(msg(id, rid, ms, "me"));
    ws.mark_pending_waiting(rid, None, id, WaitFor::Connection);
}

fn state(ws: &Workspace, id: &str) -> Option<DeliveryState> {
    ws.outbox_items()
        .find(|i| i.message.id == id)
        .map(|i| i.state.clone())
}

fn waiting(ws: &Workspace, id: &str) -> Option<WaitFor> {
    state(ws, id).and_then(|s| s.waiting())
}

fn pass(q: &mut SendQueue<()>, ws: &mut Workspace, at: Moment) -> Vec<String> {
    q.follow(ws);
    let turns = q.take_turns(ws, at, |_| false);
    for t in &turns {
        q.sending.insert(t.message.id.clone(), ());
    }
    turns.into_iter().map(|t| t.message.id).collect()
}

fn blip() -> Error {
    Error::Timeout("chat.sendMessage")
}

fn refusal() -> Error {
    Error::Api {
        status: 400,
        error: Some("error-not-allowed".into()),
        error_type: None,
        message: None,
        details: None,
    }
}

fn limited(secs: u64) -> Error {
    Error::RateLimited {
        retry_after: Some(Duration::from_secs(secs)),
        message: None,
    }
}

/// What one message does in each state of its account.
#[test]
fn a_message_goes_or_says_what_it_waits_for() {
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Is {
        Plain,
        /// Encrypted since, without a key here.
        Encrypted,
        /// The same where the server allows plaintext, the key known missing.
        SwitchedOff,
    }
    let go = None;
    let conn = Some(WaitFor::Connection);
    let next = Some(WaitFor::NextTry);
    let no_key = Some(WaitFor::Room(Blocked::NoKey));
    let ask = Some(WaitFor::Room(Blocked::Ask(Why::RoomOff)));
    // connected, client, room, paused, retry later, the user's word
    for (connected, client, is, paused, later, word, wants) in [
        (true, true, Is::Plain, false, false, false, go),
        (false, true, Is::Plain, false, false, false, conn),
        (false, true, Is::Plain, false, false, true, go),
        (true, false, Is::Plain, false, false, false, conn),
        (true, false, Is::Plain, false, false, true, conn),
        (true, true, Is::Plain, true, false, false, next),
        (true, true, Is::Plain, false, true, false, next),
        (true, true, Is::Plain, true, true, true, go),
        (true, true, Is::Encrypted, false, false, false, no_key),
        (true, true, Is::Encrypted, false, false, true, no_key),
        (false, true, Is::Encrypted, false, false, true, no_key),
        (true, true, Is::SwitchedOff, false, false, false, ask),
        (true, true, Is::SwitchedOff, false, false, true, ask),
    ] {
        let what = format!("{connected} {client} {is:?} {paused} {later} {word}");
        let mut ws = live_ws();
        let mut q = SendQueue::default();
        waits(&mut ws, "m", "a", 1);
        if is != Is::Plain {
            ws.apply_room(Change::Updated, room("a", true));
        }
        if is == Is::SwitchedOff {
            ws.apply_room(Change::Updated, room("a", false));
        }
        q.follow(&mut ws);
        q.paused = paused.then_some(NOW + 1);
        if later {
            q.retry.insert("m".into(), NOW + 1);
        }
        if word {
            ws.note_send_now("m", false);
        }
        let moment = Moment {
            now: NOW,
            connected,
            client,
        };
        let went = pass(&mut q, &mut ws, moment);
        assert_eq!(went.is_empty(), wants.is_some(), "{what}");
        assert_eq!(waiting(&ws, "m"), wants, "{what}");
        // The word is not kept for later.
        assert!(q.now.is_empty(), "{what}");
    }
}

/// Saved data may not know that the room was encrypted since: nothing goes
/// out on it, not even on the user's word.
#[test]
fn nothing_goes_out_on_saved_data() {
    let mut ws = Workspace::new();
    let mut q = SendQueue::default();
    waits(&mut ws, "m", "a", 1);
    ws.note_send_now("m", true);
    assert!(pass(&mut q, &mut ws, at(NOW, true)).is_empty());
    assert_eq!(waiting(&ws, "m"), Some(WaitFor::Connection));
}

#[test]
fn a_room_sends_one_at_a_time_oldest_first() {
    let mut ws = live_ws();
    let mut q = SendQueue::default();
    waits(&mut ws, "a2", "a", 2);
    waits(&mut ws, "a1", "a", 1);
    waits(&mut ws, "b1", "b", 3);
    assert_eq!(pass(&mut q, &mut ws, at(NOW, true)), ["a1", "b1"]);
    assert_eq!(waiting(&ws, "a2"), Some(WaitFor::InFlight));
    assert!(pass(&mut q, &mut ws, at(NOW, true)).is_empty());
    // The user's word waits for the queue's own send too.
    ws.note_send_now("a2", false);
    assert!(pass(&mut q, &mut ws, at(NOW, true)).is_empty());
    ws.apply_message(msg("a1", "a", 1, "me"));
    q.sending.remove("a1");
    q.sent("a1", NOW);
    assert_eq!(pass(&mut q, &mut ws, at(NOW, true)), ["a2"]);
}

/// One that waits holds the later ones of its room, not those of others, and
/// not when only its own seal holds it.
#[test]
fn a_waiting_message_holds_the_later_ones_of_its_room() {
    let mut ws = live_ws();
    let mut q = SendQueue::default();
    for (id, rid, ms) in [("a1", "a", 1), ("a2", "a", 2), ("b1", "b", 3)] {
        waits(&mut ws, id, rid, ms);
    }
    q.follow(&mut ws);
    q.retry.insert("a1".into(), NOW + 1);
    assert_eq!(pass(&mut q, &mut ws, at(NOW, true)), ["b1"]);
    assert_eq!(waiting(&ws, "a1"), Some(WaitFor::NextTry));
    assert_eq!(waiting(&ws, "a2"), Some(WaitFor::Earlier));
    assert_eq!(pass(&mut q, &mut ws, at(NOW + 1, true)), ["a1"]);
}

#[test]
fn at_most_four_rooms_are_sent_to_at_once() {
    let mut ws = live_ws();
    let mut q = SendQueue::default();
    for (i, r) in (1..).zip(ROOMS) {
        waits(&mut ws, &format!("m{i}"), r, i);
    }
    assert_eq!(pass(&mut q, &mut ws, at(NOW, true)).len(), MAX_SENDING);
    assert_eq!(waiting(&ws, "m5"), Some(WaitFor::InFlight));
}

/// One written behind a message that is being sent goes out once that is sent,
/// also without a connection; after a failure it waits like the others.
#[test]
fn one_written_behind_another_follows_it() {
    for sent in [true, false] {
        let mut ws = live_ws();
        let mut q = SendQueue::<()>::default();
        ws.add_pending(msg("m1", "a", 1, "me"));
        let m2 = msg("m2", "a", 2, "me");
        assert_eq!(ahead_of(&ws, &m2, |_| false), None);
        assert_eq!(ahead_of(&ws, &m2, |id| id == "m1").as_deref(), Some("m1"));
        waits(&mut ws, "m2", "a", 2);
        ws.note_behind("m2", "m1");
        q.follow(&mut ws);
        let first = q.take_turns(&mut ws, at(NOW, false), |id| id == "m1");
        assert!(first.is_empty());
        assert_eq!(waiting(&ws, "m2"), Some(WaitFor::InFlight));
        if sent {
            ws.apply_message(msg("m1", "a", 1, "me"));
        } else {
            failed_in_passing(&mut ws, "a", None, "m1", &blip(), NOW);
        }
        let went = pass(&mut q, &mut ws, at(NOW, false));
        assert_eq!(went.len(), usize::from(sent));
        if !sent {
            assert_eq!(waiting(&ws, "m1"), Some(WaitFor::Connection));
            assert_eq!(waiting(&ws, "m2"), Some(WaitFor::Connection));
        }
    }
}

/// Which failures are tried again, how often and when.
#[test]
fn failures_are_judged() {
    let mut ws = live_ws();
    let mut q = SendQueue::default();
    waits(&mut ws, "m", "a", 1);
    let mut now = NOW;
    let failed = |q: &mut SendQueue<()>, ws: &mut Workspace, e: &Error, up, now| {
        q.sending.remove("m");
        q.failed(ws, "a", None, "m", e, up, now)
    };
    for tries in 1..=MAX_SEND_TRIES {
        assert_eq!(pass(&mut q, &mut ws, at(now, true)), ["m"], "try {tries}");
        assert!(failed(&mut q, &mut ws, &blip(), true, now));
        let due = q.retry_at(now).unwrap();
        assert_eq!(due, now + retry_delay_ms(tries, &blip()));
        assert!(pass(&mut q, &mut ws, at(due - 1, true)).is_empty());
        assert!(q.unconfirmed.contains("m"), "it may have arrived");
        now = due;
    }
    // Without the connection a failure counts nothing.
    assert_eq!(pass(&mut q, &mut ws, at(now, true)), ["m"]);
    assert!(failed(&mut q, &mut ws, &blip(), false, now));
    assert_eq!(waiting(&ws, "m"), Some(WaitFor::Connection));
    q.retry.clear();
    assert_eq!(pass(&mut q, &mut ws, at(now, true)), ["m"]);
    assert!(!failed(&mut q, &mut ws, &blip(), true, now), "given up");
    // A new connection starts the count again.
    q.after_reconnect(7, now);
    assert!(failed(&mut q, &mut ws, &blip(), true, now));
    q.after_reconnect(8, now);
    assert_eq!(q.retry_at(now), Some(now + RETRY_RECONNECTED_MS));
    // A refusal is the user's at once.
    assert!(!failed(&mut q, &mut ws, &refusal(), true, now));
    assert!(!failed(&mut q, &mut ws, &refusal(), false, now));
}

/// One whose turn came to nothing waits as after a failure, and not for ever.
#[test]
fn a_turn_that_sent_nothing_counts_as_a_try() {
    let mut ws = live_ws();
    let mut q = SendQueue::default();
    waits(&mut ws, "m", "a", 1);
    let mut now = NOW;
    for pause in [15_000, 30_000, 60_000, 120_000, 240_000] {
        assert_eq!(pass(&mut q, &mut ws, at(now, true)), ["m"]);
        q.sending.remove("m");
        assert!(q.again(&mut ws, "a", None, "m", now));
        assert_eq!(pass(&mut q, &mut ws, at(now, true)), [""; 0]);
        assert_eq!(waiting(&ws, "m"), Some(WaitFor::NextTry));
        assert_eq!(q.retry_at(now), Some(now + pause));
        now += pause;
    }
    assert_eq!(pass(&mut q, &mut ws, at(now, true)), ["m"]);
    q.sending.remove("m");
    assert!(!q.again(&mut ws, "a", None, "m", now));
    assert!(!q.unconfirmed.contains("m"));
}

/// A rate limit holds everything, a reconnect does not shorten it, and an
/// answer ends it.
#[test]
fn a_rate_limit_holds_every_room() {
    let mut ws = live_ws();
    let mut q = SendQueue::default();
    waits(&mut ws, "a1", "a", 1);
    assert_eq!(pass(&mut q, &mut ws, at(NOW, true)), ["a1"]);
    waits(&mut ws, "b1", "b", 2);
    q.sending.clear();
    assert!(q.failed(&mut ws, "a", None, "a1", &limited(60), true, NOW));
    q.after_reconnect(3, NOW);
    let later = at(NOW + 59_999, true);
    assert!(pass(&mut q, &mut ws, later).is_empty());
    assert_eq!(waiting(&ws, "b1"), Some(WaitFor::NextTry));
    assert_eq!(q.retry_at(NOW), Some(NOW + 60_000));
    assert_eq!(pass(&mut q, &mut ws, at(NOW + 60_000, true)), ["a1", "b1"]);

    // The same for a send that was not the queue's.
    let mut ws = live_ws();
    let mut q = SendQueue::default();
    ws.add_pending(msg("a1", "a", 1, "me"));
    failed_in_passing(&mut ws, "a", None, "a1", &limited(60), NOW);
    waits(&mut ws, "b1", "b", 2);
    assert!(pass(&mut q, &mut ws, at(NOW + 59_999, true)).is_empty());
    q.sent("other", NOW);
    assert_eq!(pass(&mut q, &mut ws, at(NOW, true)), ["a1", "b1"]);
}

/// A send of an earlier connection without an answer is looked up first; one
/// that arrived meanwhile is only forgotten.
#[test]
fn a_send_given_up_is_looked_up() {
    let mut ws = live_ws();
    let mut q = SendQueue::default();
    waits(&mut ws, "a1", "a", 1);
    waits(&mut ws, "b1", "b", 2);
    assert_eq!(pass(&mut q, &mut ws, at(NOW, true)).len(), 2);
    ws.apply_message(msg("b1", "b", 2, "me"));
    q.give_up(&mut ws, ["a1".to_owned(), "b1".to_owned()]);
    assert!(q.sending.is_empty() && !q.queued.contains("b1"));
    q.follow(&mut ws);
    let turns = q.take_turns(&mut ws, at(NOW, true), |_| false);
    assert_eq!(turns.len(), 1);
    assert!(turns[0].check_first && !turns[0].by_user);
}

/// xorshift64*: the same walk for the same seed everywhere.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n
    }
}

/// A send under way in the walk.
struct Running {
    rid: String,
    queue: bool,
    connection: u64,
    check_first: bool,
}

/// An account whose app does what the apps do, and the server's side.
struct Walk {
    rng: Rng,
    ws: Workspace,
    q: SendQueue<()>,
    now: i64,
    connected: bool,
    connection: u64,
    written: i64,
    running: HashMap<String, Running>,
    /// Ids the server has, and those deleted there since.
    stored: HashSet<String>,
    deleted: HashSet<String>,
    /// Ids an attempt of which had no answer.
    unsure: HashSet<String>,
    encrypted: HashSet<String>,
    log: Vec<String>,
}

impl Walk {
    fn new(seed: u64) -> Self {
        Self {
            rng: Rng(seed),
            ws: live_ws(),
            q: SendQueue::default(),
            now: NOW,
            connected: true,
            connection: 1,
            written: 0,
            running: HashMap::new(),
            stored: HashSet::new(),
            deleted: HashSet::new(),
            unsure: HashSet::new(),
            encrypted: HashSet::new(),
            log: Vec::new(),
        }
    }

    fn start(&mut self, id: &str, rid: &str, queue: bool, check_first: bool) {
        assert_eq!(
            check_first,
            self.unsure.contains(id),
            "{id}: {:?}",
            self.log
        );
        assert!(!self.encrypted.contains(rid), "{id}: {:?}", self.log);
        self.running.insert(
            id.to_owned(),
            Running {
                rid: rid.to_owned(),
                queue,
                connection: self.connection,
                check_first,
            },
        );
    }

    fn write(&mut self) {
        let rid = ROOMS[self.rng.below(3)];
        if self.encrypted.contains(rid) {
            // The composer accepts nothing there.
            return;
        }
        self.written += 1;
        let id = format!("m{:03}", self.written);
        self.log.push(format!("write {id} in {rid}"));
        let m = msg(&id, rid, self.written, "me");
        let ahead = ahead_of(&self.ws, &m, |id| self.running.contains_key(id));
        self.ws.add_pending(m);
        if let Some(ahead) = ahead {
            self.ws.note_behind(&id, &ahead);
            self.ws
                .mark_pending_waiting(rid, None, &id, WaitFor::InFlight);
        } else {
            self.start(&id, rid, false, false);
        }
    }

    /// One send ends as the dice say.
    fn answer(&mut self) {
        let mut ids: Vec<String> = self.running.keys().cloned().collect();
        ids.sort();
        if ids.is_empty() {
            return;
        }
        let id = ids[self.rng.below(ids.len())].clone();
        let run = self.running.remove(&id).unwrap();
        self.q.sending.remove(&id);
        let r = &run.rid;
        if run.check_first && self.deleted.contains(&id) {
            self.log.push(format!("{id} was deleted"));
            self.q.forget(&id);
            self.ws.discard_pending(r, None, &id);
            return;
        }
        let e = match self.rng.below(if self.connected { 6 } else { 4 }) {
            0 => blip(),
            1 => limited(30),
            2 => refusal(),
            // It arrived, and the answer is lost.
            3 => {
                assert!(!self.deleted.contains(&id), "{id} is back: {:?}", self.log);
                self.stored.insert(id.clone());
                blip()
            }
            _ => {
                self.log.push(format!("{id} sent"));
                assert!(!self.deleted.contains(&id), "{id} is back: {:?}", self.log);
                self.stored.insert(id.clone());
                self.unsure.remove(&id);
                let ts = self.ws.outbox_items().find(|i| i.message.id == id);
                let ts = ts.map(|i| i.message.ts.unwrap().timestamp_millis());
                if let Some(ts) = ts {
                    self.ws.apply_message(msg(&id, r, ts, "me"));
                }
                if run.queue {
                    self.q.sent(&id, self.now);
                }
                return;
            }
        };
        self.log.push(format!("{id} fails: {e}"));
        if state(&self.ws, &id).is_none() {
            return; // Discarded meanwhile.
        }
        if e.may_have_arrived() {
            self.unsure.insert(id.clone());
        }
        let left = if run.queue {
            !self
                .q
                .failed(&mut self.ws, r, None, &id, &e, self.connected, self.now)
        } else {
            if e.may_have_arrived() {
                self.ws.note_unanswered(&id);
            }
            if e.is_passing() {
                failed_in_passing(&mut self.ws, r, None, &id, &e, self.now);
            }
            !e.is_passing()
        };
        if left {
            self.log.push(format!("{id} is left to the user"));
            self.ws.mark_pending_failed(r, None, &id, "refused");
        }
    }

    fn lose_or_make_the_connection(&mut self) {
        self.connected = !self.connected;
        self.log.push(format!("connected: {}", self.connected));
        if !self.connected {
            return;
        }
        self.connection += 1;
        self.q.after_reconnect(self.connection, self.now);
        let now = self.connection;
        let old: Vec<String> = (self.running.iter())
            .filter(|(_, r)| r.connection != now)
            .map(|(id, _)| id.clone())
            .collect();
        for id in &old {
            self.running.remove(id);
            if state(&self.ws, id).is_some() {
                self.unsure.insert(id.clone());
            }
        }
        self.q.give_up(&mut self.ws, old);
    }

    fn some_unsent(&mut self) -> Option<(String, String)> {
        let mut ids: Vec<_> = (self.ws.outbox_items())
            .filter(|i| i.state != DeliveryState::Sending)
            .map(|i| (i.message.id.clone(), i.message.rid.clone()))
            .collect();
        ids.sort();
        (!ids.is_empty()).then(|| ids[self.rng.below(ids.len())].clone())
    }

    fn step(&mut self) {
        match self.rng.below(20) {
            0..=5 => self.write(),
            6..=11 => self.answer(),
            12 => self.lose_or_make_the_connection(),
            13 => self.now += 20_000,
            14 => {
                // The room is encrypted now; the third one only.
                if self.encrypted.insert("c".into()) {
                    self.log.push("c encrypts".into());
                    self.ws.apply_room(Change::Updated, room("c", true));
                }
            }
            15 => {
                if let Some((id, rid)) = self.some_unsent() {
                    self.log.push(format!("discard {id}"));
                    self.ws.discard_pending(&rid, None, &id);
                    self.unsure.remove(&id);
                }
            }
            16 => {
                if let Some((id, rid)) = self.some_unsent() {
                    self.log.push(format!("now {id}"));
                    let shown = waiting(&self.ws, &id).unwrap_or(WaitFor::Connection);
                    self.ws.note_send_now(&id, false);
                    self.ws.mark_pending_waiting(&rid, None, &id, shown);
                }
            }
            17 => {
                // Someone deletes a message whose sender does not know that it
                // arrived; nothing of it is under way.
                let mut ids: Vec<String> = (self.unsure.intersection(&self.stored))
                    .filter(|id| !self.running.contains_key(*id))
                    .cloned()
                    .collect();
                ids.sort();
                if !ids.is_empty() {
                    let id = ids.swap_remove(self.rng.below(ids.len()));
                    self.log.push(format!("{id} deleted there"));
                    self.stored.remove(&id);
                    self.deleted.insert(id);
                }
            }
            _ => {}
        }
        self.pass();
    }

    fn pass(&mut self) {
        self.q.follow(&mut self.ws);
        let before: Vec<TimelineItem> = self.ws.outbox_items().cloned().collect();
        let due: HashMap<String, Option<i64>> = (before.iter())
            .map(|i| (i.message.id.clone(), self.q.due(&i.message.id)))
            .collect();
        let after = self.q.after.clone();
        let running = &self.running;
        let moment = at(self.now, self.connected);
        let turns = self
            .q
            .take_turns(&mut self.ws, moment, |id| running.contains_key(id));
        for t in turns {
            let (id, rid) = (t.message.id.clone(), t.message.rid.clone());
            self.log.push(format!("turn {id} by_user {}", t.by_user));
            let log = &self.log;
            assert!(matches!(t.mode, Mode::Plain), "{id}: {log:?}");
            // The user may have sent a later one first. Ids grow with the time.
            let ahead = |queue: bool| {
                let mut running = self.running.iter();
                running.any(|(o, r)| r.rid == rid && *o < id && (r.queue || !queue))
            };
            assert!(!ahead(true), "{id}: {log:?}");
            if !t.by_user {
                assert!(!ahead(false), "{id}: {log:?}");
                let earlier = before
                    .iter()
                    .any(|i| i.message.rid == rid && i.is_waiting() && i.message.ts < t.message.ts);
                assert!(!earlier, "{id} before an earlier one: {log:?}");
                if !after.contains_key(&id) {
                    assert!(self.connected, "{id}: {log:?}");
                    assert!(due[&id] <= Some(self.now), "{id}: {log:?}");
                }
            }
            self.q.sending.insert(id.clone(), ());
            self.start(&id, &rid, true, t.check_first);
        }
    }

    /// Every message ends: the server answers, the connection stays.
    fn settle(&mut self) {
        if !self.connected {
            self.lose_or_make_the_connection();
        }
        for _ in 0..2_000 {
            self.pass();
            if self.running.is_empty() && self.q.retry_at(self.now).is_none() {
                break;
            }
            self.answer();
            self.now += 1_000;
        }
        while !self.running.is_empty() {
            self.answer();
        }
        self.pass();
        for i in self.ws.outbox_items() {
            let held = self.encrypted.contains(&i.message.rid) && i.is_waiting();
            assert!(i.is_unsent() || held, "{i:?}: {:?}", self.log);
        }
        assert!(self.stored.is_disjoint(&self.deleted));
    }
}

/// Whatever happens in whatever order: a room's messages go one at a time and
/// oldest first, by themselves only while connected and when due, never into a
/// room that was encrypted since, one that may have arrived is looked up, and
/// in the end none hangs.
#[test]
fn a_random_walk_keeps_the_rule() {
    for seed in 1..=60 {
        let mut w = Walk::new(seed * 0x9E37_79B9);
        for _ in 0..150 {
            w.step();
        }
        w.settle();
        assert!(w.written > 0 && !w.stored.is_empty(), "seed {seed}");
    }
}
