//! Messages written while they cannot be sent (`Delivery::Waiting`): they go
//! out by themselves once the rooms are up to date, in order, once, and never
//! plain into an encrypted room. Those over the end of the process are in
//! `tests/unsent.rs`, the rule itself in the core (`send_queue`).

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustket_ffi::{
    Account, Delivery, Room, SendAvailability, SignedOutReason, TimelineSnapshot, Unsent,
    UnsentMark, WaitReason,
};
use serde_json::{Value, json};
use support::account::*;
use support::mock_rc::{Gate, MockRc, Reply, UID};
use support::rooms::*;

const SEND: &str = "/api/v1/chat.sendMessage";
const LOOK: &str = "/api/v1/chat.getMessage";
const ROOMS: &str = "/api/v1/rooms.get";
/// A window in which nothing must happen.
const WINDOW: Duration = Duration::from_millis(400);

fn setup_looking(name: &str, prepare: impl FnOnce(&MockRc)) -> Setup {
    let s = setup_with(name, prepare);
    let rooms = s.rooms.clone();
    s.mock.route_fn("GET", LOOK, move |r| {
        match stored(&rooms, &r.query_param("msgId").unwrap()) {
            Some(m) => Reply::json(200, json!({"message": m, "success": true})),
            None => Reply::json(400, json!({"success": false})),
        }
    });
    s
}

fn stored(rooms: &RoomsMock, id: &str) -> Option<Value> {
    let history = rooms.history.lock().unwrap();
    let mut all = history.values().flatten();
    all.find(|(_, m)| m["_id"] == id).map(|(_, m)| m.clone())
}

fn look_at(s: &Setup, rid: &str) -> Arc<Room> {
    let obs = RoomRec::new();
    let room = open(&s.account, rid, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    room
}

fn shows(room: &Arc<Room>, what: &str, cond: impl Fn(&TimelineSnapshot) -> bool) {
    wait_until(what, || cond(&room.snapshot()));
}

fn delivery(room: &Arc<Room>, id: &str) -> Option<Delivery> {
    row(&room.snapshot(), id).map(|r| r.delivery.clone())
}

fn waits_for(room: &Arc<Room>, id: &str, reason: WaitReason) -> bool {
    delivery(room, id) == Some(Delivery::Waiting { reason })
}

/// The ids of the messages sent, in the order of their requests.
fn sent_ids(mock: &MockRc) -> Vec<String> {
    let all = mock.requests_to("POST", SEND);
    all.iter()
        .map(|r| r.json()["message"]["_id"].as_str().unwrap().to_owned())
        .collect()
}

fn go_offline(s: &Setup) {
    s.mock.shut();
    s.rec.wait("offline", |seen| {
        seen.states.last().filter(|s| !online(s)).map(|_| ())
    });
}

fn come_back(account: &Arc<Account>, mock: &MockRc) {
    mock.reopen();
    account.reconnect();
}

fn mark(account: &Arc<Account>, rid: &str) -> Option<UnsentMark> {
    let list = account.room_list();
    let mut rows = list.sections.iter().flat_map(|s| &s.rooms);
    rows.find(|r| r.rid == rid).and_then(|r| r.unsent)
}

fn not_allowed() -> Reply {
    Reply::json(400, json!({"success": false, "error": "error-not-allowed"}))
}

/// Written offline in two rooms and a thread: they wait, the list marks their
/// rooms, and back online each goes out once, in the order it was written in
/// its room, without anybody's word. Red without the pass, without its look
/// at the rooms' state, and with the marks left out.
#[test]
fn what_was_written_offline_goes_out_once_in_order() {
    let s = setup_looking("wait-offline", |_| {});
    let _threads = ThreadRoutes::install(&s.mock, &s.rooms);
    let (quiet, other) = (look_at(&s, QUIET), look_at(&s, OTHER));
    let thread = open_thread(&s.account, THREADS, &mid(THREADS, 0), &RoomRec::new()).unwrap();
    go_offline(&s);
    let q: Vec<String> = (0..4)
        .map(|n| send(&quiet, &format!("quiet {n}")).unwrap())
        .collect();
    let o: Vec<String> = (0..3)
        .map(|n| send(&other, &format!("other {n}")).unwrap())
        .collect();
    let t = reply(&thread, "in the thread", false).unwrap();
    shows(&quiet, "all wait", |t| q.iter().all(|id| waits(t, id)));
    shows(&other, "all wait", |t| o.iter().all(|id| waits(t, id)));
    shows(&thread, "the reply waits", |snap| waits(snap, &t));
    assert!(waits_for(&quiet, &q[0], WaitReason::Connection));
    for rid in [QUIET, OTHER, THREADS] {
        wait_until("the mark", || {
            mark(&s.account, rid) == Some(UnsentMark::Waiting)
        });
    }
    std::thread::sleep(WINDOW);
    assert!(waits(&quiet.snapshot(), &q[0]));

    come_back(&s.account, &s.mock);
    shows(&quiet, "all sent", |t| q.iter().all(|id| is_sent(t, id)));
    shows(&other, "all sent", |t| o.iter().all(|id| is_sent(t, id)));
    shows(&thread, "the reply sent", |snap| is_sent(snap, &t));
    let sent = sent_ids(&s.mock);
    let of = |ids: &[String]| -> Vec<String> {
        sent.iter().filter(|id| ids.contains(id)).cloned().collect()
    };
    assert_eq!((of(&q), of(&o)), (q.clone(), o.clone()));
    assert_eq!(sent.len(), 8, "each once");
    let all = s.mock.requests_to("POST", SEND);
    let of_thread = all
        .iter()
        .find(|r| r.json()["message"]["_id"] == t.as_str());
    assert_eq!(
        of_thread.unwrap().json()["message"]["tmid"],
        mid(THREADS, 0)
    );
    for rid in [QUIET, OTHER, THREADS] {
        wait_until("no mark", || mark(&s.account, rid).is_none());
    }
}

/// One message of a room is on its way at a time: the second starts once the
/// first has its answer, a message of another room does not wait for it. Red
/// with every message sent at once.
#[test]
fn a_room_sends_one_after_the_other() {
    let s = setup_looking("wait-one", |_| {});
    let (quiet, other) = (look_at(&s, QUIET), look_at(&s, OTHER));
    let gate = Gate::new();
    *s.rooms.send_gate.lock().unwrap() = Some(gate.clone());
    let first = send(&quiet, "first").unwrap();
    let is_first = first.clone();
    s.mock
        .wait_request(move |r| r.is("POST", SEND) && r.json()["message"]["_id"] == *is_first);
    let second = send(&quiet, "second").unwrap();
    assert_eq!(delivery(&quiet, &second), Some(Delivery::Sending));
    assert_eq!(mark(&s.account, QUIET), None, "as good as on its way");
    let there = send(&other, "elsewhere").unwrap();
    shows(&other, "sent elsewhere", |t| is_sent(t, &there));
    std::thread::sleep(WINDOW);
    assert_eq!(sent_ids(&s.mock), [first.clone(), there.clone()]);
    gate.open();
    shows(&quiet, "both sent", |t| {
        is_sent(t, &first) && is_sent(t, &second)
    });
    assert_eq!(sent_ids(&s.mock), [first, there, second]);
}

/// "Retry" of a failed message while a newer one of its room is on its way at
/// its first send: it goes once that has its answer, never beside it. Red
/// with a queue that looks at the older ones only.
#[test]
fn a_retry_does_not_go_beside_a_newer_one() {
    let s = setup_looking("wait-older", |_| {});
    let room = look_at(&s, QUIET);
    let (rooms, refuses) = (s.rooms.clone(), Mutex::new(true));
    s.mock.route_fn("POST", SEND, move |r| {
        if std::mem::take(&mut *refuses.lock().unwrap()) {
            not_allowed()
        } else {
            rooms.send_reply(r)
        }
    });
    let old = send(&room, "older").unwrap();
    shows(&room, "refused", |t| {
        matches!(row(t, &old).unwrap().delivery, Delivery::Failed { .. })
    });
    let gate = Gate::new();
    *s.rooms.send_gate.lock().unwrap() = Some(gate.clone());
    let new = send(&room, "newer").unwrap();
    let is_new = new.clone();
    s.mock
        .wait_request(move |r| r.is("POST", SEND) && r.json()["message"]["_id"] == *is_new);
    assert_eq!(retry(&room, &old), Ok(()));
    std::thread::sleep(WINDOW);
    assert_eq!(sent_ids(&s.mock), [old.clone(), new.clone()]);
    gate.open();
    shows(&room, "both sent", |t| is_sent(t, &old) && is_sent(t, &new));
    assert_eq!(sent_ids(&s.mock), [old.clone(), new, old]);
}

/// "Retry" of an older message is held behind a newer one, the app is
/// suspended, someone encrypts the room and the newer one's send ends: nothing
/// readable leaves, neither while suspended nor after the resume before the
/// rooms are up to date. Red with a queue that keeps the word all the same.
fn a_held_retry_ends_at_a_suspension(name: &str, resumed: bool) {
    let s = setup_looking(name, |m| m.set_setting("E2E_Enable", json!(true)));
    let room = look_at(&s, QUIET);
    let gate = Gate::new();
    let (rooms, count, held) = (s.rooms.clone(), Mutex::new(0), gate.clone());
    s.mock.route_fn("POST", SEND, move |r| {
        let mut n = count.lock().unwrap();
        *n += 1;
        match *n {
            1 => not_allowed(),
            2 => not_allowed().held(&held),
            _ => rooms.send_reply(r),
        }
    });
    let old = send(&room, "readable-marker").unwrap();
    let failed = |t: &TimelineSnapshot, id: &str| {
        matches!(row(t, id).unwrap().delivery, Delivery::Failed { .. })
    };
    shows(&room, "refused", |t| failed(t, &old));
    let new = send(&room, "newer").unwrap();
    let is_new = new.clone();
    s.mock
        .wait_request(move |r| r.is("POST", SEND) && r.json()["message"]["_id"] == *is_new);
    assert_eq!(retry(&room, &old), Ok(()));
    shows(&room, "held", |_| {
        delivery(&room, &old) == Some(Delivery::Sending)
    });
    let rk = s.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
    shows(&room, "it waits", |t| waits(t, &old));

    let encrypted = room_event(QUIET, json!({"encrypted": true}));
    let slow = Gate::new();
    let held = slow.clone();
    s.mock.route_fn("GET", "/api/v1/rooms.get", move |_| {
        Reply::json(
            200,
            json!({"update": [encrypted], "remove": [], "success": true}),
        )
        .held(&held)
    });
    let asked = || s.mock.requests_to("GET", "/api/v1/rooms.get").len();
    let before = asked();
    if resumed {
        s.rk.resume();
        wait_until("the rooms are asked for", || asked() > before);
    }
    gate.open();
    shows(&room, "the newer one refused", |t| failed(t, &new));
    std::thread::sleep(WINDOW);
    assert_eq!(sent_ids(&s.mock), [old.clone(), new.clone()]);
    slow.open();
    if !resumed {
        s.rk.resume();
    }
    shows(&room, "it waits for the keys", |_| {
        waits_for(&room, &old, WaitReason::Encryption)
    });
    std::thread::sleep(WINDOW);
    assert_eq!(sent_ids(&s.mock), [old, new]);
}

#[test]
fn a_held_retry_does_not_go_out_while_suspended() {
    a_held_retry_ends_at_a_suspension("wait-word-suspended", false);
}

#[test]
fn a_held_retry_does_not_go_out_before_the_sync() {
    a_held_retry_ends_at_a_suspension("wait-word-resumed", true);
}

/// Written behind a message on its way, then the app is suspended and the first
/// one is answered: the second does not follow it, but goes by itself after the
/// resume's sync, unless the room was encrypted elsewhere meanwhile. Red with a
/// queue that hears nothing of the suspension.
#[test]
fn one_behind_another_waits_out_a_suspension() {
    for encrypted in [true, false] {
        let name = format!("wait-behind-{encrypted}");
        let s = setup_looking(&name, |m| m.set_setting("E2E_Enable", json!(true)));
        let room = look_at(&s, QUIET);
        let gate = Gate::new();
        *s.rooms.send_gate.lock().unwrap() = Some(gate.clone());
        let first = send(&room, "first").unwrap();
        let is_first = first.clone();
        s.mock
            .wait_request(move |r| r.is("POST", SEND) && r.json()["message"]["_id"] == *is_first);
        let second = send(&room, "second").unwrap();
        assert_eq!(delivery(&room, &second), Some(Delivery::Sending));
        let rk = s.rk.clone();
        call("suspend", async move { rk.suspend().await }).unwrap();
        if encrypted {
            let changed = room_event(QUIET, json!({"encrypted": true}));
            s.mock.route_fn("GET", "/api/v1/rooms.get", move |_| {
                let body = json!({"update": [changed], "remove": [], "success": true});
                Reply::json(200, body)
            });
        }
        gate.open();
        shows(&room, "the first one sent", |t| is_sent(t, &first));
        std::thread::sleep(WINDOW);
        assert_eq!(sent_ids(&s.mock), [first.as_str()], "while suspended");
        assert!(waits_for(&room, &second, WaitReason::Connection));
        s.rk.resume();
        if encrypted {
            shows(&room, "it waits for the keys", |_| {
                waits_for(&room, &second, WaitReason::Encryption)
            });
            std::thread::sleep(WINDOW);
            assert_eq!(sent_ids(&s.mock), [first]);
        } else {
            shows(&room, "sent by itself", |t| is_sent(t, &second));
            assert_eq!(sent_ids(&s.mock), [first, second]);
        }
    }
}

/// The server took the message, the answer was lost and the connection went:
/// it is looked for and is there once. Red without the question.
#[test]
fn a_message_whose_answer_was_lost_is_there_once() {
    let s = setup_looking("wait-lost", |_| {});
    let room = look_at(&s, QUIET);
    let (rooms, first) = (s.rooms.clone(), Mutex::new(true));
    s.mock.route_fn("POST", SEND, move |r| {
        let reply = rooms.send_reply(r);
        if std::mem::take(&mut *first.lock().unwrap()) {
            Reply::cut()
        } else {
            reply
        }
    });
    // The question that comes at once gets no answer either.
    let (rooms, lost) = (s.rooms.clone(), Mutex::new(true));
    s.mock.route_fn("GET", LOOK, move |r| {
        if std::mem::take(&mut *lost.lock().unwrap()) {
            return Reply::cut();
        }
        let m = stored(&rooms, &r.query_param("msgId").unwrap()).unwrap();
        Reply::json(200, json!({"message": m, "success": true}))
    });
    let id = send(&room, "taken").unwrap();
    shows(&room, "it waits", |t| {
        waits(t, &id) && row(t, &id).unwrap().maybe_sent
    });
    let later = send(&room, "after it").unwrap();
    assert!(waits(&room.snapshot(), &later));
    // The next try comes with the clock, not with the test's patience.
    s.account
        .advance_reading_clock_for_tests(Duration::from_secs(60));
    shows(&room, "both sent", |t| {
        is_sent(t, &id) && is_sent(t, &later)
    });
    assert_eq!(sent_ids(&s.mock), [id, later]);
    assert_eq!(s.mock.requests_to("GET", LOOK).len(), 2);
}

/// What the server refuses is the person's: failed, marked so, not repeated,
/// and the next one of the room goes out. Red with every failure queued.
#[test]
fn a_refused_message_is_not_repeated() {
    let s = setup_looking("wait-refused", |_| {});
    let room = look_at(&s, QUIET);
    go_offline(&s);
    let bad = send(&room, "not allowed").unwrap();
    let good = send(&room, "allowed").unwrap();
    let (rooms, no) = (s.rooms.clone(), bad.clone());
    s.mock.route_fn("POST", SEND, move |r| {
        if r.json()["message"]["_id"] == no.as_str() {
            not_allowed()
        } else {
            rooms.send_reply(r)
        }
    });
    come_back(&s.account, &s.mock);
    shows(&room, "the other sent", |t| is_sent(t, &good));
    assert!(matches!(
        delivery(&room, &bad),
        Some(Delivery::Failed { .. })
    ));
    wait_until("the mark", || {
        mark(&s.account, QUIET) == Some(UnsentMark::Failed)
    });
    s.account
        .advance_reading_clock_for_tests(Duration::from_secs(3_600));
    s.mock.kill();
    std::thread::sleep(WINDOW);
    assert_eq!(sent_ids(&s.mock), [bad, good]);
}

/// While the app is suspended nothing starts, also when the server is there
/// again; the resume sends. Red with a pass that does not look at the
/// connection and the rooms' state.
#[test]
fn nothing_goes_out_while_suspended() {
    let s = setup_looking("wait-suspended", |_| {});
    let room = look_at(&s, QUIET);
    go_offline(&s);
    let id = send(&room, "before the suspension").unwrap();
    shows(&room, "it waits", |t| waits(t, &id));
    let rk = s.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
    s.mock.reopen();
    s.account
        .advance_reading_clock_for_tests(Duration::from_secs(3_600));
    std::thread::sleep(WINDOW);
    assert!(sent_ids(&s.mock).is_empty(), "sent while suspended");
    assert!(waits(&room.snapshot(), &id));
    s.rk.resume();
    shows(&room, "sent", |t| is_sent(t, &id));
    assert_eq!(sent_ids(&s.mock), [id]);
}

/// The room was encrypted while the message waited: nothing readable leaves,
/// also not with "send now". Red with the way of sending kept from when it
/// was written.
#[test]
fn a_room_encrypted_meanwhile_gets_nothing_readable() {
    let s = setup_looking("wait-encrypted", |m| {
        m.set_setting("E2E_Enable", json!(true))
    });
    let room = look_at(&s, QUIET);
    go_offline(&s);
    let id = send(&room, "readable-marker").unwrap();
    shows(&room, "it waits", |t| waits(t, &id));
    let encrypted = room_event(QUIET, json!({"encrypted": true}));
    s.mock.route_fn("GET", "/api/v1/rooms.get", move |_| {
        Reply::json(
            200,
            json!({"update": [encrypted], "remove": [], "success": true}),
        )
    });
    come_back(&s.account, &s.mock);
    shows(&room, "the room is encrypted", |t| {
        matches!(t.header.send, SendAvailability::EncryptionRequired { .. })
    });
    wait_until("up to date", || s.account.room_list().caught_up);
    shows(&room, "it waits for the keys", |_| {
        waits_for(&room, &id, WaitReason::Encryption)
    });
    assert!(retry(&room, &id).is_err());
    s.account
        .advance_reading_clock_for_tests(Duration::from_secs(3_600));
    std::thread::sleep(WINDOW);
    let leaked = |r: &support::mock_rc::Request| format!("{r:?}").contains("readable-marker");
    assert!(!s.mock.requests().iter().any(leaked));
    assert!(sent_ids(&s.mock).is_empty());
    assert!(waits_for(&room, &id, WaitReason::Encryption));
}

/// A rate limit holds what goes out by itself in every room until its time is
/// over. Red without the pause.
#[test]
fn a_rate_limit_holds_every_room() {
    let s = setup_looking("wait-limited", |_| {});
    let (quiet, other) = (look_at(&s, QUIET), look_at(&s, OTHER));
    go_offline(&s);
    let a = send(&quiet, "limited").unwrap();
    shows(&quiet, "it waits", |t| waits(t, &a));
    let rooms = s.rooms.clone();
    let answers = Mutex::new(vec![
        Reply::json(500, json!({"success": false})),
        Reply::rate_limited(120_000),
    ]);
    s.mock.route_fn("POST", SEND, move |r| {
        let next = answers.lock().unwrap().pop();
        next.unwrap_or_else(|| rooms.send_reply(r))
    });
    come_back(&s.account, &s.mock);
    shows(&quiet, "limited", |_| {
        waits_for(&quiet, &a, WaitReason::NextTry)
    });
    assert_eq!(sent_ids(&s.mock), std::slice::from_ref(&a));
    // What a person sends goes; its second try is held like the rest.
    let b = send(&other, "written meanwhile").unwrap();
    shows(&other, "held", |_| {
        waits_for(&other, &b, WaitReason::NextTry)
    });
    s.account
        .advance_reading_clock_for_tests(Duration::from_secs(60));
    std::thread::sleep(WINDOW);
    assert_eq!(sent_ids(&s.mock), [a.clone(), b.clone()]);
    s.account
        .advance_reading_clock_for_tests(Duration::from_secs(70));
    shows(&quiet, "sent", |t| is_sent(t, &a));
    shows(&other, "sent", |t| is_sent(t, &b));
    assert_eq!(sent_ids(&s.mock).len(), 4);
}

/// Discarded while it waits, and while the server is asked for it: it does
/// not go out, and the next one of the room does.
#[test]
fn a_discarded_message_does_not_go_out() {
    let s = setup_looking("wait-discard", |_| {});
    let room = look_at(&s, QUIET);
    go_offline(&s);
    let waiting = send(&room, "discarded").unwrap();
    let next = send(&room, "the next").unwrap();
    shows(&room, "both wait", |t| {
        waits(t, &waiting) && waits(t, &next)
    });
    room.discard(waiting.clone());
    shows(&room, "gone", |t| row(t, &waiting).is_none());
    come_back(&s.account, &s.mock);
    shows(&room, "the next sent", |t| is_sent(t, &next));
    assert_eq!(sent_ids(&s.mock), std::slice::from_ref(&next));

    // One that may have arrived, looked up before its next try.
    s.mock.route("POST", SEND, Reply::cut());
    let asked = send(&room, "asked for").unwrap();
    shows(&room, "it waits", |t| waits(t, &asked));
    let gate = Gate::new();
    let none = Reply::json(400, json!({"success": false}));
    let looks = || s.mock.requests_to("GET", LOOK).len();
    let before = looks();
    s.mock.route("GET", LOOK, none.held(&gate));
    s.account
        .advance_reading_clock_for_tests(Duration::from_secs(60));
    wait_until("asked again", || looks() > before);
    // One try or two: the second may have come before the question was held.
    let sent = sent_ids(&s.mock);
    assert!(sent.contains(&asked));
    room.discard(asked.clone());
    shows(&room, "gone", |t| row(t, &asked).is_none());
    gate.open();
    std::thread::sleep(WINDOW);
    assert_eq!(sent_ids(&s.mock), sent, "sent after the discard");
    assert_eq!(mark(&s.account, QUIET), None);
}

/// A message whose first send was cut is looked for (held by `gate`, `arrived`:
/// the server has it) and the app is suspended meanwhile. The rooms the next
/// syncs ask for wait for `slow`; `encrypted`: somebody encrypted the room.
struct LookedFor {
    s: Setup,
    room: Arc<Room>,
    id: String,
    gate: Gate,
    slow: Gate,
}

impl LookedFor {
    fn new(name: &str, arrived: bool, encrypted: bool) -> Self {
        let s = setup_looking(name, |m| m.set_setting("E2E_Enable", json!(true)));
        s.rooms.answer_syncs(&s.mock);
        let room = look_at(&s, QUIET);
        let (rooms, first) = (s.rooms.clone(), Mutex::new(true));
        s.mock.route_fn("POST", SEND, move |r| {
            if !std::mem::take(&mut *first.lock().unwrap()) {
                return rooms.send_reply(r);
            }
            if arrived {
                rooms.send_reply(r);
            }
            Reply::cut()
        });
        let (gate, slow) = (Gate::new(), Gate::new());
        let (rooms, held) = (s.rooms.clone(), gate.clone());
        s.mock.route_fn("GET", LOOK, move |r| {
            let there = stored(&rooms, &r.query_param("msgId").unwrap());
            let (status, body) = match there {
                Some(m) => (200, json!({"message": m, "success": true})),
                None => (400, json!({"success": false})),
            };
            Reply::json(status, body).held(&held)
        });
        let id = send(&room, "readable-marker").unwrap();
        s.mock.wait_request(|r| r.is("GET", LOOK));
        let update = match encrypted {
            true => vec![room_event(QUIET, json!({"encrypted": true}))],
            false => vec![],
        };
        let held = slow.clone();
        s.mock.route_fn("GET", ROOMS, move |_| {
            let body = json!({"update": update, "remove": [], "success": true});
            Reply::json(200, body).held(&held)
        });
        let w = Self {
            s,
            room,
            id,
            gate,
            slow,
        };
        w.suspend();
        w
    }

    fn suspend(&self) {
        let rk = self.s.rk.clone();
        call("suspend", async move { rk.suspend().await }).unwrap();
    }

    /// Resumed, and the sync asks for the rooms.
    fn resume(&self) {
        let asked = || self.s.mock.requests_to("GET", ROOMS).len();
        let before = asked();
        self.s.rk.resume();
        wait_until("the rooms are asked for", || asked() > before);
    }

    /// The look-up is answered "not there", and nothing leaves on that.
    fn not_there(&self) {
        let deletions = |r: &support::mock_rc::Request| {
            r.is("GET", "/api/v1/chat.syncMessages")
                && r.query_param("roomId").as_deref() == Some(QUIET)
        };
        let asked = || (self.s.mock.requests().iter().filter(|r| deletions(r))).count();
        let before = asked();
        self.gate.open();
        wait_until("deletions are asked for", || asked() > before);
        std::thread::sleep(WINDOW);
        let once = std::slice::from_ref(&self.id);
        assert_eq!(sent_ids(&self.s.mock), once, "sent on an old answer");
    }
}

/// The app is suspended while a message that may have arrived is looked for,
/// and the answer is "not there", before the resume or after it but before its
/// sync: nothing goes out on it. After the sync the message goes once, by
/// itself, or waits for the keys in a room encrypted meanwhile. Red with a
/// look-up that still sends.
fn a_look_up_across_a_suspension_sends_nothing(resumed: bool) {
    for encrypted in [true, false] {
        let name = format!("wait-look-{resumed}-{encrypted}");
        let w = LookedFor::new(&name, false, encrypted);
        if resumed {
            w.resume();
        }
        w.not_there();
        w.slow.open();
        if !resumed {
            w.resume();
        }
        if encrypted {
            shows(&w.room, "it waits for the keys", |_| {
                waits_for(&w.room, &w.id, WaitReason::Encryption)
            });
            std::thread::sleep(WINDOW);
            assert_eq!(sent_ids(&w.s.mock), [w.id]);
        } else {
            shows(&w.room, "sent by itself", |t| is_sent(t, &w.id));
            std::thread::sleep(WINDOW);
            assert_eq!(sent_ids(&w.s.mock), [w.id.clone(), w.id], "once more");
        }
    }
}

#[test]
fn a_look_up_answered_while_suspended_sends_nothing() {
    a_look_up_across_a_suspension_sends_nothing(false);
}

#[test]
fn a_look_up_answered_before_the_sync_sends_nothing() {
    a_look_up_across_a_suspension_sends_nothing(true);
}

/// The same look-up finds the message: its row is sent, while the app is still
/// suspended. Red with the look-up ended at the suspension.
#[test]
fn a_look_up_across_a_suspension_still_finds() {
    let w = LookedFor::new("wait-look-found", true, false);
    w.gate.open();
    shows(&w.room, "found", |t| is_sent(t, &w.id));
    assert_eq!(sent_ids(&w.s.mock), [w.id]);
}

/// A look-up that ended without a result holds nothing up: suspended twice,
/// then retried or discarded before the sync, the message behind it goes out
/// after it, each once.
#[test]
fn a_look_up_that_ended_holds_nothing_up() {
    for discarded in [false, true] {
        let w = LookedFor::new(&format!("wait-look-behind-{discarded}"), false, false);
        w.not_there();
        w.resume();
        w.suspend();
        w.resume();
        let next = send(&w.room, "the next").unwrap();
        if discarded {
            w.room.discard(w.id.clone());
            shows(&w.room, "gone", |t| row(t, &w.id).is_none());
        } else {
            assert_eq!(retry(&w.room, &w.id), Ok(()));
        }
        w.slow.open();
        shows(&w.room, "the next sent", |t| is_sent(t, &next));
        std::thread::sleep(WINDOW);
        let sent = sent_ids(&w.s.mock);
        if discarded {
            assert_eq!(sent, [w.id, next]);
        } else {
            assert_eq!(sent, [w.id.clone(), w.id, next]);
        }
    }
}

/// Resumed where only REST passes: a message whose look-up ran at the
/// suspension waits, and goes on the person's word, as one written then. Red
/// with a look-up that ends without a word.
#[test]
fn a_look_up_that_ended_does_not_block_its_room() {
    let w = LookedFor::new("wait-look-rest-only", false, false);
    w.not_there();
    shows(&w.room, "it waits", |_| {
        waits_for(&w.room, &w.id, WaitReason::Connection)
    });
    w.s.mock.refuse_websocket(true);
    w.s.rk.resume();
    assert_eq!(retry(&w.room, &w.id), Ok(()));
    shows(&w.room, "sent", |t| is_sent(t, &w.id));
    let next = send(&w.room, "the next").unwrap();
    shows(&w.room, "the next sent", |t| is_sent(t, &next));
    assert_eq!(sent_ids(&w.s.mock), [w.id.clone(), w.id, next]);
}

/// A sign-out ends what waits: it is counted before, and the next session
/// sends nothing of it.
#[test]
fn a_sign_out_ends_what_waits() {
    let s = setup_looking("wait-sign-out", |_| {});
    let room = look_at(&s, QUIET);
    s.mock.route("POST", SEND, Reply::cut());
    let id = send(&room, "never sent").unwrap();
    shows(&room, "it waits", |t| waits(t, &id));
    let a = s.account.clone();
    let unsent = call("unsent", async move { a.unsent().await }).unwrap();
    assert_eq!(
        unsent,
        Unsent {
            messages: 1,
            ..Unsent::default()
        }
    );
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/force_logout"),
        json!([{}]),
    );
    let out = s
        .rec
        .wait_state("signed out", signed_out(SignedOutReason::ForceLogout));
    assert_eq!(out.login.unwrap().lost.unwrap().messages, 1);
    s.rec.wait_state("the sign-in options", |s| {
        s.login.as_ref().is_some_and(|l| l.options.is_some())
    });
    let sent = sent_ids(&s.mock);
    assert!(sent.contains(&id));
    sign_in(&s.account, &s.rec);
    let room = look_at(&s, QUIET);
    s.account
        .advance_reading_clock_for_tests(Duration::from_secs(3_600));
    std::thread::sleep(WINDOW);
    assert!(row(&room.snapshot(), &id).is_none());
    assert_eq!(sent_ids(&s.mock), sent, "sent after the sign-out");
}

/// "Send now" does not wait for the next try's time.
#[test]
fn a_waiting_message_can_be_sent_now() {
    let s = setup_looking("wait-now", |_| {});
    let room = look_at(&s, QUIET);
    let (rooms, fails) = (s.rooms.clone(), Mutex::new(2));
    s.mock.route_fn("POST", SEND, move |r| {
        let mut left = fails.lock().unwrap();
        if *left > 0 {
            *left -= 1;
            Reply::json(500, json!({"success": false}))
        } else {
            rooms.send_reply(r)
        }
    });
    let id = send(&room, "now").unwrap();
    shows(&room, "it waits", |t| waits(t, &id));
    assert_eq!(retry(&room, &id), Ok(()));
    shows(&room, "sent", |t| is_sent(t, &id));
    assert_eq!(sent_ids(&s.mock), [id.clone(), id.clone(), id]);
}
