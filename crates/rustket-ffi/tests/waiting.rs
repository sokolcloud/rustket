//! Messages written while they cannot be sent (`Delivery::Waiting`): they go
//! out by themselves once the rooms are up to date, in order, once, and never
//! plain into an encrypted room. Those over the end of the process are in
//! `tests/unsent.rs`, the rule itself in the core (`send_queue`).

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustket_ffi::{
    Account, Delivery, QuickNote, QuickRead, Room, RoomKind, SendAvailability, SignedOutReason,
    TimelineSnapshot, Unsent, UnsentMark, WaitReason,
};
use serde_json::{Value, json};
use support::account::*;
use support::mock_rc::{Gate, MockRc, Reply, UID};
use support::rooms::*;

const SEND: &str = "/api/v1/chat.sendMessage";
const LOOK: &str = "/api/v1/chat.getMessage";
const ONE: &str = "/api/v1/subscriptions.getOne";
const HISTORY: &str = "/api/v1/rooms.history";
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

/// What others wrote in a room meanwhile was not seen by the person whose
/// waiting message goes out by itself, so the room stays unread from it on.
/// The server reads a room for whoever writes in it (`setAsReadByRoomIdAndUserId`
/// in its `notifyUsersOnMessage`).
#[test]
fn a_message_sent_by_itself_reads_nothing() {
    const UNREAD: &str = "/api/v1/subscriptions.unread";
    let s = setup_looking("wait-reads", |_| {});
    s.mock
        .route("POST", UNREAD, Reply::json(200, json!({"success": true})));
    let room = look_at(&s, QUIET);
    go_offline(&s);
    let id = send(&room, "on my way").unwrap();
    shows(&room, "it waits", |t| waits(t, &id));
    drop(room);

    // Bob writes in the room, which is unread for the person from then on.
    let now = rocketchat::RcDate::now().timestamp_millis();
    let news = message(QUIET, "m-news", now, (BOB, "bob"), "the door is locked");
    let mut history = s.rooms.history.lock().unwrap();
    history.get_mut(QUIET).unwrap().push((now, news.clone()));
    drop(history);
    let mut unread = sub(QUIET, "c", 0, Some(T0 + 10_000));
    unread["alert"] = json!(true);
    unread["_updatedAt"] = json!(iso(now));
    let list = json!({"update": subscriptions_with(unread), "remove": [], "success": true});
    s.mock
        .route("GET", "/api/v1/subscriptions.get", Reply::json(200, list));
    let with_news = json!({"lm": iso(now), "lastMessage": news, "_updatedAt": iso(now)});
    let mut all = rooms();
    let quiet = all.iter_mut().find(|r| r["_id"] == QUIET).unwrap();
    for (k, v) in with_news.as_object().unwrap() {
        quiet[k] = v.clone();
    }
    let list = json!({"update": all, "remove": [], "success": true});
    s.mock
        .route("GET", "/api/v1/rooms.get", Reply::json(200, list));

    let gate = Gate::new();
    *s.rooms.send_gate.lock().unwrap() = Some(gate.clone());
    come_back(&s.account, &s.mock);
    s.mock.wait_request(|r| r.is("POST", SEND));
    let read = |s: &Setup| {
        let list = s.account.room_list();
        let mut rows = list.sections.iter().flat_map(|s| &s.rooms);
        rows.find(|r| r.rid == QUIET).unwrap().read
    };
    wait_until("the room is unread", || !read(&s));

    // The server takes the message and reads the room for its author.
    let later = now + 5_000;
    let mut event = sub_event(QUIET);
    event["ls"] = json!({"$date": later});
    event["_updatedAt"] = json!({"$date": later});
    let user = format!("{UID}/subscriptions-changed");
    s.mock
        .stream("stream-notify-user", &user, json!(["updated", event]));
    gate.open();
    wait_until("it is sent", || mark(&s.account, QUIET).is_none());
    std::thread::sleep(WINDOW);
    let asked = s.mock.requests_to("POST", UNREAD).len();
    assert!(
        !read(&s) || asked > 0,
        "bob's message is read, and nobody saw it; subscriptions.unread asked: {asked}"
    );
}

const MARK_UNREAD: &str = "/api/v1/subscriptions.unread";
const MARK_READ: &str = "/api/v1/subscriptions.read";

/// `QUIET` as the room list shows it.
fn is_read(s: &Setup) -> bool {
    let list = s.account.room_list();
    let mut rows = list.sections.iter().flat_map(|s| &s.rooms);
    rows.find(|r| r.rid == QUIET).unwrap().read
}

/// The server's `QUIET`, seen until `ls`.
fn tell_quiet(s: &Setup, ls: i64, alert: bool) {
    let mut event = sub_event(QUIET);
    event["ls"] = json!({"$date": ls});
    event["alert"] = json!(alert);
    event["_updatedAt"] = json!({"$date": rocketchat::RcDate::now().timestamp_millis() + 60_000});
    let user = format!("{UID}/subscriptions-changed");
    s.mock
        .stream("stream-notify-user", &user, json!(["updated", event]));
}

/// `texts` wait in `QUIET`, Bob wrote there, and the connection is back: the
/// first is at the server, held by the gate. `unread` answers the request that
/// marks the room unread.
fn waiting_and_unread(name: &str, texts: &[&str], unread: Reply) -> (Setup, Arc<Room>, Gate) {
    let s = setup_looking(name, |_| {});
    s.mock.route("POST", MARK_UNREAD, unread);
    s.mock.route(
        "POST",
        MARK_READ,
        Reply::json(200, json!({"success": true})),
    );
    let room = look_at(&s, QUIET);
    go_offline(&s);
    for text in texts {
        let id = send(&room, text).unwrap();
        shows(&room, "it waits", |t| waits(t, &id));
    }
    let now = rocketchat::RcDate::now().timestamp_millis();
    for (id, at) in [("m-news", now), ("m-more", now + 1)] {
        let m = message(QUIET, id, at, (BOB, "bob"), "the door is locked");
        let mut history = s.rooms.history.lock().unwrap();
        history.get_mut(QUIET).unwrap().push((at, m));
    }
    let mut unread = sub(QUIET, "c", 0, Some(T0 + 10_000));
    unread["alert"] = json!(true);
    unread["_updatedAt"] = json!(iso(now));
    let list = json!({"update": subscriptions_with(unread), "remove": [], "success": true});
    s.mock
        .route("GET", "/api/v1/subscriptions.get", Reply::json(200, list));
    let gate = Gate::new();
    *s.rooms.send_gate.lock().unwrap() = Some(gate.clone());
    come_back(&s.account, &s.mock);
    s.mock.wait_request(|r| r.is("POST", SEND));
    wait_until("the room is unread", || !is_read(&s));
    (s, room, gate)
}

/// The server's reading, of a message or a read mark.
fn tell_read(s: &Setup) {
    tell_quiet(
        s,
        rocketchat::RcDate::now().timestamp_millis() + 5_000,
        false,
    );
}

/// Two messages go out by themselves: one request after the second, from the
/// first message nobody saw, and the list never shows the room as read.
#[test]
fn a_room_stays_unread_over_the_messages_sent_by_themselves() {
    let ok = Reply::json(200, json!({"success": true}));
    let (s, _room, gate) = waiting_and_unread("wait-unread", &["one", "two"], ok);
    let before = s.rec.seen.lock().unwrap().lists.len();
    tell_read(&s);
    gate.open();
    let asked = s.mock.wait_request(|r| r.is("POST", MARK_UNREAD));
    assert_eq!(asked.json()["firstUnreadMessage"]["_id"], "m-news");
    assert_eq!(sent_ids(&s.mock).len(), 2, "after the last");
    std::thread::sleep(WINDOW);
    assert_eq!(s.mock.requests_to("POST", MARK_UNREAD).len(), 1);
    assert!(!is_read(&s));
    let seen = s.rec.seen.lock().unwrap();
    let mut rows = (seen.lists[before..].iter())
        .flat_map(|l| &l.sections)
        .flat_map(|s| &s.rooms);
    assert!(!rows.any(|r| r.rid == QUIET && r.read), "shown as read");
}

/// The request fails: not repeated, and the room is shown as the server has it.
#[test]
fn a_failed_request_to_stay_unread_is_not_repeated() {
    let (s, _room, gate) = waiting_and_unread("wait-unread-fails", &["one"], not_allowed());
    tell_read(&s);
    gate.open();
    s.mock.wait_request(|r| r.is("POST", MARK_UNREAD));
    wait_until("the room is read", || is_read(&s));
    std::thread::sleep(WINDOW);
    assert_eq!(s.mock.requests_to("POST", MARK_UNREAD).len(), 1);
}

/// "Too many requests" is not the server's no: asked again when it says so.
#[test]
fn a_limited_request_to_stay_unread_waits_as_told() {
    let ok = Reply::json(200, json!({"success": true}));
    let (s, _room, gate) = waiting_and_unread("wait-unread-limited", &["one"], ok);
    let first = std::sync::atomic::AtomicBool::new(true);
    s.mock.route_fn("POST", MARK_UNREAD, move |_| {
        if first.swap(false, std::sync::atomic::Ordering::SeqCst) {
            Reply::rate_limited(2_000)
        } else {
            Reply::json(200, json!({"success": true}))
        }
    });
    tell_read(&s);
    gate.open();
    s.mock.wait_request(|r| r.is("POST", MARK_UNREAD));
    let asked = || s.mock.requests_to("POST", MARK_UNREAD).len();
    let end = std::time::Instant::now() + Duration::from_secs(15);
    while asked() < 2 && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!((asked(), is_read(&s)), (2, false), "asked, shown as read");
}

/// Twelve rooms had a waiting message and one of Bob's each, and the messages
/// went out.
struct ManyRooms {
    s: Setup,
    rids: Vec<String>,
    /// Those that the server has as unread.
    unread: Arc<Mutex<std::collections::HashSet<String>>>,
}

/// `limit`: what the server says to a `subscriptions.unread` that is too many.
fn many_rooms(name: &str, limit: impl Fn() -> Option<Reply> + Send + Sync + 'static) -> ManyRooms {
    let rids: Vec<String> = (0..12).map(|i| format!("r-n{i:02}")).collect();
    let list = |now: Option<i64>| {
        let (mut subs, mut all) = (subscriptions(), support::rooms::rooms());
        for rid in &rids {
            let mut one = sub(rid, "c", 0, Some(T0 + 10_000));
            if let Some(now) = now {
                one["alert"] = json!(true);
                one["_updatedAt"] = json!(iso(now));
            }
            subs.push(one);
            all.push(support::rooms::room(rid, "c", json!({})));
        }
        (subs, all)
    };
    let serve = |mock: &MockRc, (subs, all): (Vec<Value>, Vec<Value>)| {
        for (path, list) in [("/api/v1/subscriptions.get", subs), (ROOMS, all)] {
            let body = json!({"update": list, "remove": [], "success": true});
            mock.route("GET", path, Reply::json(200, body));
        }
    };
    let s = setup_looking(name, |mock| serve(mock, list(None)));
    let write = |rid: &str, id: String, at: i64| {
        let m = message(rid, &id, at, (BOB, "bob"), "the door is locked");
        let mut history = s.rooms.history.lock().unwrap();
        history.entry(rid.to_owned()).or_default().push((at, m));
    };
    for rid in &rids {
        write(rid, format!("old-{rid}"), T0);
    }
    // The server's word on each room: read by a message, unread once asked.
    let unread = Arc::new(Mutex::new(std::collections::HashSet::<String>::new()));
    let tell = {
        let (mock, unread) = (s.mock.clone(), unread.clone());
        move |rid: &str, on: bool, ls: i64| {
            let mut all = unread.lock().unwrap();
            let _ = if on {
                all.insert(rid.into())
            } else {
                all.remove(rid)
            };
            drop(all);
            let mut event = sub(rid, "c", 0, None);
            let at = rocketchat::RcDate::now().timestamp_millis() + 60_000;
            event["ts"] = json!({"$date": T0 - 1_000_000});
            event["ls"] = json!({"$date": ls});
            event["alert"] = json!(on);
            event["_updatedAt"] = json!({"$date": at});
            let user = format!("{UID}/subscriptions-changed");
            mock.stream("stream-notify-user", &user, json!(["updated", event]));
        }
    };
    let (rooms, read) = (s.rooms.clone(), tell.clone());
    s.mock.route_fn("POST", SEND, move |r| {
        let rid = r.json()["message"]["rid"].as_str().unwrap().to_owned();
        let reply = rooms.send_reply(r);
        read(&rid, false, rocketchat::RcDate::now().timestamp_millis());
        reply
    });
    s.mock.route_fn("POST", MARK_UNREAD, move |r| {
        if let Some(limited) = limit() {
            return limited;
        }
        let body = r.json();
        let id = body["firstUnreadMessage"]["_id"].as_str().unwrap();
        tell(id.strip_prefix("news-").unwrap(), true, T0 + 10_000);
        Reply::json(200, json!({"success": true}))
    });

    let opened: Vec<_> = rids.iter().map(|rid| look_at(&s, rid)).collect();
    go_offline(&s);
    for room in &opened {
        let id = send(room, "on my way").unwrap();
        shows(room, "it waits", |t| waits(t, &id));
    }
    drop(opened);
    let now = rocketchat::RcDate::now().timestamp_millis();
    for rid in &rids {
        write(rid, format!("news-{rid}"), now);
        unread.lock().unwrap().insert(rid.clone());
    }
    serve(&s.mock, list(Some(now)));
    come_back(&s.account, &s.mock);
    wait_until("all are sent", || {
        sent_ids(&s.mock).len() == 12 && rids.iter().all(|rid| mark(&s.account, rid).is_none())
    });
    ManyRooms { s, rids, unread }
}

/// On a server that takes ten `subscriptions.unread` at a time, as Rocket.Chat
/// does (its minute, `API_Enable_Rate_Limiter_Limit_Time_Default`, is three
/// seconds here), what nobody saw stays unread in all rooms.
#[test]
fn many_rooms_stay_unread_on_a_server_with_its_limits() {
    const PERIOD: Duration = Duration::from_secs(3);
    let calls = Mutex::new((0, std::time::Instant::now()));
    let ManyRooms { s, rids, unread } = many_rooms("wait-unread-many", move || {
        let mut calls = calls.lock().unwrap();
        if calls.0 == 0 || calls.1.elapsed() >= PERIOD {
            *calls = (0, std::time::Instant::now());
        }
        calls.0 += 1;
        let left = PERIOD.saturating_sub(calls.1.elapsed());
        (calls.0 > 10).then(|| Reply::rate_limited(left.as_millis() as i64 + 1))
    });
    // Several periods of the limit, and longer than a reading is held back.
    let end = std::time::Instant::now() + Duration::from_secs(20);
    while unread.lock().unwrap().len() < 12 && std::time::Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(WINDOW);
    let list = s.account.room_list();
    let rows = list.sections.iter().flat_map(|s| &s.rooms);
    let shown: Vec<_> = rows
        .filter(|r| rids.contains(&r.rid) && r.read)
        .map(|r| r.rid.clone())
        .collect();
    let mut lost = rids.clone();
    lost.retain(|rid| !unread.lock().unwrap().contains(rid));
    let asked = s.mock.requests_to("POST", MARK_UNREAD).len();
    assert!(
        shown.is_empty() && lost.is_empty(),
        "asked {asked} times; shown as read: {shown:?}; read at the server: {lost:?}"
    );
}

/// The server takes none for a while, then all: six are asked for, and the
/// others stay unread here until it is their turn.
#[test]
fn after_a_limit_a_few_rooms_are_asked_for_at_once() {
    // Longer where the messages take that long.
    let (many, _) = [3, 15, 50]
        .into_iter()
        .map(|secs| {
            let first = Arc::new(std::sync::OnceLock::new());
            let (asked, pause) = (first.clone(), Duration::from_secs(secs));
            let many = many_rooms("wait-unread-few", move || {
                let first: &std::time::Instant = asked.get_or_init(std::time::Instant::now);
                let left = pause.checked_sub(first.elapsed())?;
                Some(Reply::rate_limited(left.as_millis() as i64 + 1))
            });
            let sent_in_time = first.get().is_none_or(|f| f.elapsed() < pause);
            (many, sent_in_time)
        })
        .find(|(_, sent_in_time)| *sent_in_time)
        .expect("the messages go out within the limit");
    let ManyRooms { s, rids, unread } = many;
    let taken = || unread.lock().unwrap().len();
    wait_until("some are asked for again", || taken() >= 6);
    // Longer than a reading is held back.
    std::thread::sleep(rustket_core::unseen::HOLD + WINDOW);
    assert_eq!(taken(), 6);
    let list = s.account.room_list();
    let rows = list.sections.iter().flat_map(|s| &s.rooms);
    let shown = rows.filter(|r| rids.contains(&r.rid) && r.read).count();
    assert_eq!(shown, 0, "shown as read");
}

/// A server that has too many requests again after the time it named is left
/// alone for a minute, and the room stays unread here.
#[test]
fn a_server_that_is_limited_again_is_left_alone() {
    let limited = Reply::rate_limited(500);
    let (s, _room, gate) = waiting_and_unread("wait-unread-bound", &["one"], limited);
    s.mock
        .route_fn("POST", MARK_UNREAD, |_| Reply::rate_limited(500));
    tell_read(&s);
    gate.open();
    let asked = || s.mock.requests_to("POST", MARK_UNREAD).len();
    wait_until("the room is asked for again", || asked() >= 2);
    // Longer than a hold and than the wait where the server names none.
    std::thread::sleep(Duration::from_secs(12));
    assert_eq!(asked(), 2);
    assert!(!is_read(&s));
}

/// During the wait for the server's limit nothing is under way: the person's
/// reading goes out at once, and nothing marks the room unread after it, nor
/// after a suspension or on a new connection.
#[test]
fn what_ends_the_wait_for_the_limit_does_not_wait() {
    for case in ["read", "suspended", "connection"] {
        let ok = Reply::json(200, json!({"success": true}));
        let (s, room, gate) = waiting_and_unread("wait-unread-ends", &["one"], ok);
        let pause = Duration::from_secs(if case == "read" { 10 } else { 4 });
        s.mock.route_fn("POST", MARK_UNREAD, move |_| {
            Reply::rate_limited(pause.as_millis() as i64)
        });
        tell_read(&s);
        gate.open();
        s.mock.wait_request(|r| r.is("POST", MARK_UNREAD));
        let limited = std::time::Instant::now();
        std::thread::sleep(WINDOW);
        assert!(!is_read(&s), "{case}");
        match case {
            "read" => {
                assert_eq!(mark_read(&room, false), Ok(()));
                assert!(limited.elapsed() < pause, "it waited");
                assert_eq!(s.mock.requests_to("POST", MARK_READ).len(), 1);
            }
            "suspended" => {
                let rk = s.rk.clone();
                call("suspend", async move { rk.suspend().await }).unwrap();
                s.rk.resume();
            }
            _ => {
                go_offline(&s);
                come_back(&s.account, &s.mock);
            }
        }
        let over = pause + Duration::from_secs(1);
        std::thread::sleep(over.saturating_sub(limited.elapsed()));
        assert_eq!(s.mock.requests_to("POST", MARK_UNREAD).len(), 1, "{case}");
    }
}

/// The person reads the room while it is marked unread for them: theirs goes
/// after it, and stands.
#[test]
fn a_read_mark_goes_after_the_request_to_stay_unread() {
    let asked = Gate::new();
    let ok = Reply::json(200, json!({"success": true})).held(&asked);
    let (s, room, gate) = waiting_and_unread("wait-unread-read", &["one"], ok);
    gate.open();
    s.mock.wait_request(|r| r.is("POST", MARK_UNREAD));
    let r = room.clone();
    let reading = std::thread::spawn(move || mark_read(&r, false));
    std::thread::sleep(WINDOW);
    assert!(s.mock.requests_to("POST", MARK_READ).is_empty());
    asked.open();
    assert_eq!(join_within(reading), Ok(()));
    assert_eq!(s.mock.requests_to("POST", MARK_READ).len(), 1);
    tell_read(&s);
    wait_until("the room is read", || is_read(&s));
}

/// The person reads the room while the message is on its way: no request.
#[test]
fn a_room_read_meanwhile_is_not_marked_unread() {
    let ok = Reply::json(200, json!({"success": true}));
    let (s, room, gate) = waiting_and_unread("wait-unread-meanwhile", &["one"], ok);
    assert_eq!(mark_read(&room, false), Ok(()));
    tell_read(&s);
    wait_until("the room is read", || is_read(&s));
    gate.open();
    wait_until("it is sent", || mark(&s.account, QUIET).is_none());
    std::thread::sleep(WINDOW);
    assert!(s.mock.requests_to("POST", MARK_UNREAD).is_empty());
    assert!(is_read(&s));
}

/// The notification of Bob's last message.
fn news() -> QuickNote {
    QuickNote {
        user_id: UID.into(),
        room_id: QUIET.into(),
        thread_id: None,
        message_id: "m-more".into(),
        sender_username: Some("bob".into()),
        room_kind: Some(RoomKind::Channel),
        room_name: Some("quiet".into()),
    }
}

fn read_from_notification(s: &Setup) -> QuickRead {
    let a = s.account.clone();
    call(
        "quick_read",
        async move { a.quick_read(news(), 8_000).await },
    )
    .unwrap()
}

/// The server's `QUIET` as a "mark unread" from Bob's first message leaves it.
fn marked_from_news(s: &Setup) {
    let first = stored(&s.rooms, "m-news").unwrap()["ts"].clone();
    let first = rocketchat::RcDate::parse_iso(first.as_str().unwrap()).unwrap();
    let mut server = sub(QUIET, "c", 1, Some(first.timestamp_millis() - 1));
    server["alert"] = json!(true);
    let reply = Reply::json(200, json!({"subscription": server, "success": true}));
    s.mock.route("GET", ONE, reply);
}

/// "Mark as read" of a notification works in a room that only our own request
/// left unread; what the person marked unread stays so. Red without
/// `Workspace::left_unread_here`.
#[test]
fn a_notification_marks_read_what_the_request_left() {
    for by_hand in [false, true] {
        let ok = Reply::json(200, json!({"success": true}));
        let (s, room, gate) = waiting_and_unread("wait-unread-quick", &["one"], ok);
        marked_from_news(&s);
        gate.open();
        s.mock.wait_request(|r| r.is("POST", MARK_UNREAD));
        wait_until("the request ended", || {
            !s.mock.requests_to("GET", ONE).is_empty()
        });
        if by_hand {
            push_message(&s.mock, stored(&s.rooms, "m-news").unwrap());
            shows(&room, "Bob's message", |t| row(t, "m-news").is_some());
            let r = room.clone();
            let marked = call("mark_unread", async move {
                r.mark_unread("m-news".into()).await
            });
            assert_eq!(marked, Ok(()));
        }
        drop(room);
        let (told, marks) = if by_hand {
            (QuickRead::LeftUnread, 0)
        } else {
            (QuickRead::Read, 1)
        };
        assert_eq!(read_from_notification(&s), told);
        assert_eq!(s.mock.requests_to("POST", MARK_READ).len(), marks);
    }
}

/// The server's `QUIET` once it stored the message that went out by itself: read.
fn read_by_the_message(s: &Setup) {
    let ls = rocketchat::RcDate::now().timestamp_millis() + 5_000;
    let server = sub(QUIET, "c", 0, Some(ls));
    let reply = Reply::json(200, json!({"subscription": server, "success": true}));
    s.mock.route("GET", ONE, reply);
}

/// Bob's message of `at`, in the server's history of `QUIET`.
fn bob_writes(s: &Setup, id: &str, at: i64, t: Option<&str>) {
    let mut m = message(QUIET, id, at, (BOB, "bob"), "one more");
    if let Some(t) = t {
        m["t"] = json!(t);
    }
    let mut history = s.rooms.history.lock().unwrap();
    history.get_mut(QUIET).unwrap().push((at, m));
}

/// The time of Bob's last message ([`news`]).
fn last_news(s: &Setup) -> i64 {
    let last = stored(&s.rooms, "m-more").unwrap()["ts"].clone();
    let last = rocketchat::RcDate::parse_iso(last.as_str().unwrap());
    last.unwrap().timestamp_millis()
}

/// "Mark as read" while the message itself has no answer yet: the server has the
/// room as read, and no request comes after it that marks it unread again.
#[test]
fn a_notifications_mark_stands_over_a_message_on_its_way() {
    let ok = Reply::json(200, json!({"success": true}));
    let (s, room, gate) = waiting_and_unread("wait-unread-quick-before", &["one"], ok);
    drop(room);
    read_by_the_message(&s);
    assert_eq!(read_from_notification(&s), QuickRead::Read);
    assert_eq!(s.mock.requests_to("POST", MARK_READ).len(), 1);
    gate.open();
    wait_until("it is sent", || mark(&s.account, QUIET).is_none());
    std::thread::sleep(WINDOW);
    assert!(s.mock.requests_to("POST", MARK_UNREAD).is_empty());
}

/// Read by the message alone, the room is not marked for the person where
/// something came that the notification did not show, a discussion somebody
/// started too, or where the person had marked it unread before.
#[test]
fn a_notifications_mark_leaves_what_the_person_did_not_see() {
    for case in ["message", "discussion", "by hand"] {
        let ok = Reply::json(200, json!({"success": true}));
        let (s, room, gate) = waiting_and_unread("wait-unread-quick-newer", &["one"], ok);
        drop(room);
        read_by_the_message(&s);
        let later = last_news(&s) + 1;
        match case {
            "message" => bob_writes(&s, "m-later", later, None),
            "discussion" => bob_writes(&s, "m-later", later, Some("discussion-created")),
            // The server leaves the last reading 1 ms before the message.
            _ => bob_writes(&s, "m-first", T0 + 10_001, None),
        }
        assert_eq!(read_from_notification(&s), QuickRead::LeftUnread, "{case}");
        gate.open();
        let asked = s.mock.wait_request(|r| r.is("POST", MARK_UNREAD));
        let first = if case == "by hand" {
            "m-first"
        } else {
            "m-news"
        };
        assert_eq!(asked.json()["firstUnreadMessage"]["_id"], first, "{case}");
        assert!(s.mock.requests_to("POST", MARK_READ).is_empty(), "{case}");
    }
}

/// A message comes while "Mark as read" waits for the request at the server: the
/// room stays unread.
#[test]
fn a_notifications_mark_looks_again_after_its_wait() {
    let asked = Gate::new();
    let ok = Reply::json(200, json!({"success": true})).held(&asked);
    let (s, room, gate) = waiting_and_unread("wait-unread-quick-again", &["one"], ok);
    drop(room);
    read_by_the_message(&s);
    gate.open();
    s.mock.wait_request(|r| r.is("POST", MARK_UNREAD));
    let looks = s.mock.requests_to("GET", HISTORY).len();
    let a = s.account.clone();
    let reading = std::thread::spawn(move || {
        call(
            "quick_read",
            async move { a.quick_read(news(), 8_000).await },
        )
    });
    wait_until("it looked", || {
        s.mock.requests_to("GET", HISTORY).len() > looks
    });
    std::thread::sleep(WINDOW);
    bob_writes(&s, "m-later", last_news(&s) + 1, None);
    marked_from_news(&s);
    asked.open();
    assert_eq!(join_within(reading), Ok(QuickRead::LeftUnread));
    assert!(s.mock.requests_to("POST", MARK_READ).is_empty());
}

/// While "Mark as read" waits for the request at the server, a second message
/// is due again and something comes that the notification did not show: the room
/// is kept unread over the second message too. Red with the room let go at the
/// first look.
#[test]
fn a_message_that_leaves_during_a_notifications_wait_keeps_the_room_unread() {
    let asked = Gate::new();
    let ok = Reply::json(200, json!({"success": true})).held(&asked);
    let (s, room, gate) = waiting_and_unread("wait-unread-quick-second", &["one", "two"], ok);
    drop(room);
    read_by_the_message(&s);
    s.mock
        .route("POST", SEND, Reply::json(500, json!({"success": false})));
    gate.open();
    s.mock.wait_request(|r| r.is("POST", MARK_UNREAD));
    assert_eq!(sent_ids(&s.mock).len(), 2);
    let rooms = s.rooms.clone();
    s.mock.route_fn("POST", SEND, move |r| rooms.send_reply(r));
    let looks = s.mock.requests_to("GET", HISTORY).len();
    let a = s.account.clone();
    let reading = std::thread::spawn(move || {
        call(
            "quick_read",
            async move { a.quick_read(news(), 8_000).await },
        )
    });
    wait_until("it looked", || {
        s.mock.requests_to("GET", HISTORY).len() > looks
    });
    std::thread::sleep(WINDOW);
    s.account
        .advance_reading_clock_for_tests(Duration::from_secs(60));
    std::thread::sleep(WINDOW);
    assert_eq!(sent_ids(&s.mock).len(), 2, "it waits for the request");
    bob_writes(&s, "m-later", last_news(&s) + 1, None);
    marked_from_news(&s);
    asked.open();
    assert_eq!(join_within(reading), Ok(QuickRead::LeftUnread));
    wait_until("the room is marked unread again", || {
        s.mock.requests_to("POST", MARK_UNREAD).len() == 2
    });
    assert_eq!(sent_ids(&s.mock).len(), 3);
    assert!(s.mock.requests_to("POST", MARK_READ).is_empty());
}

/// A message goes out by itself while "Mark as read" looks at a room that was
/// not kept unread when it began: it looks once more.
#[test]
fn a_message_that_leaves_during_a_notifications_look_is_noticed() {
    let s = setup_looking("wait-unread-quick-leaves", |_| {});
    let ok = || Reply::json(200, json!({"success": true}));
    s.mock.route("POST", MARK_UNREAD, ok());
    s.mock.route("POST", MARK_READ, ok());
    let room = look_at(&s, QUIET);
    s.mock
        .route("POST", SEND, Reply::json(500, json!({"success": false})));
    let id = send(&room, "one").unwrap();
    shows(&room, "it waits", |t| waits(t, &id));
    wait_until("it was tried again", || sent_ids(&s.mock).len() == 2);
    shows(&room, "it waits for its time", |t| waits(t, &id));
    drop(room);
    let now = rocketchat::RcDate::now().timestamp_millis();
    bob_writes(&s, "m-news", now, None);
    bob_writes(&s, "m-more", now + 1, None);
    tell_quiet(&s, T0 + 10_000, true);
    wait_until("the room is unread", || !is_read(&s));
    read_by_the_message(&s);

    let history = Gate::new();
    *s.rooms.history_gate.lock().unwrap() = Some(history.clone());
    let looks = s.mock.requests_to("GET", HISTORY).len();
    let a = s.account.clone();
    let reading = std::thread::spawn(move || {
        call(
            "quick_read",
            async move { a.quick_read(news(), 8_000).await },
        )
    });
    wait_until("it looks", || {
        s.mock.requests_to("GET", HISTORY).len() > looks
    });
    let (rooms, gate) = (s.rooms.clone(), Gate::new());
    let held = gate.clone();
    s.mock
        .route_fn("POST", SEND, move |r| rooms.send_reply(r).held(&held));
    s.account
        .advance_reading_clock_for_tests(Duration::from_secs(60));
    wait_until("it left", || sent_ids(&s.mock).len() == 3);
    history.open();
    assert_eq!(join_within(reading), Ok(QuickRead::Read));
    assert_eq!(s.mock.requests_to("POST", MARK_READ).len(), 1);
    gate.open();
    wait_until("it is sent", || mark(&s.account, QUIET).is_none());
    std::thread::sleep(WINDOW);
    assert!(s.mock.requests_to("POST", MARK_UNREAD).is_empty());
}

/// "Mark as read" while the request still looks for the first message: that one
/// does not leave any more. Red without `Unseen::stop_asking`.
#[test]
fn a_notifications_mark_stops_the_request_to_stay_unread() {
    let ok = Reply::json(200, json!({"success": true}));
    let (s, room, gate) = waiting_and_unread("wait-unread-quick-stops", &["one"], ok);
    drop(room);
    read_by_the_message(&s);
    let looks = s.mock.requests_to("GET", HISTORY).len();
    let history = Gate::new();
    *s.rooms.history_gate.lock().unwrap() = Some(history.clone());
    gate.open();
    wait_until("it looks for the first message", || {
        s.mock.requests_to("GET", HISTORY).len() > looks
    });
    // The gate held that one alone.
    *s.rooms.history_gate.lock().unwrap() = None;
    assert_eq!(read_from_notification(&s), QuickRead::Read);
    assert_eq!(s.mock.requests_to("POST", MARK_READ).len(), 1);
    history.open();
    std::thread::sleep(WINDOW);
    assert!(s.mock.requests_to("POST", MARK_UNREAD).is_empty());
}

/// "Mark as read" while the request is at the server goes after it. Red without
/// `Workspace::stop_asking`.
#[test]
fn a_notifications_mark_goes_after_the_request_to_stay_unread() {
    let asked = Gate::new();
    let ok = Reply::json(200, json!({"success": true})).held(&asked);
    let (s, room, gate) = waiting_and_unread("wait-unread-quick-after", &["one"], ok);
    drop(room);
    read_by_the_message(&s);
    gate.open();
    s.mock.wait_request(|r| r.is("POST", MARK_UNREAD));
    let a = s.account.clone();
    let reading = std::thread::spawn(move || {
        call(
            "quick_read",
            async move { a.quick_read(news(), 8_000).await },
        )
    });
    s.mock.wait_request(|r| r.is("GET", ONE));
    std::thread::sleep(WINDOW);
    assert!(s.mock.requests_to("POST", MARK_READ).is_empty());
    marked_from_news(&s);
    asked.open();
    assert_eq!(join_within(reading), Ok(QuickRead::Read));
    assert_eq!(s.mock.requests_to("POST", MARK_READ).len(), 1);
}

/// The first answer takes longer than the hold, the stream brings the message,
/// and the second one goes: the request comes all the same.
#[test]
fn a_slow_answer_loses_nothing_of_the_room() {
    let ok = Reply::json(200, json!({"success": true}));
    let (s, _room, gate) = waiting_and_unread("wait-unread-slow", &["one", "two"], ok);
    tell_quiet(&s, rocketchat::RcDate::now().timestamp_millis(), false);
    wait_until("the hold is over", || is_read(&s));
    let first = stored(&s.rooms, &sent_ids(&s.mock)[0]).unwrap();
    push_message(&s.mock, first);
    wait_until("the second left", || sent_ids(&s.mock).len() == 2);
    gate.open();
    let asked = s.mock.wait_request(|r| r.is("POST", MARK_UNREAD));
    assert_eq!(asked.json()["firstUnreadMessage"]["_id"], "m-news");
}

/// A read mark that fails leaves the room unread, one of a notification too: a
/// message that goes out next does not read it either. Red without
/// `Workspace::reading_failed` at each.
#[test]
fn a_failed_read_mark_leaves_the_room_unread() {
    for quick in [false, true] {
        let ok = Reply::json(200, json!({"success": true}));
        let (s, room, gate) = waiting_and_unread("wait-unread-failed-mark", &["one", "two"], ok);
        s.mock.route("POST", MARK_READ, not_allowed());
        if quick {
            let mut server = sub(QUIET, "c", 0, Some(T0 + 10_000));
            server["alert"] = json!(true);
            let reply = Reply::json(200, json!({"subscription": server, "success": true}));
            s.mock.route("GET", ONE, reply);
            let told = read_from_notification(&s);
            assert!(matches!(told, QuickRead::Failed { .. }), "{told:?}");
        } else {
            assert!(mark_read(&room, false).is_err());
        }
        gate.open();
        let asked = s.mock.wait_request(|r| r.is("POST", MARK_UNREAD));
        assert_eq!(asked.json()["firstUnreadMessage"]["_id"], "m-news");
        assert_eq!(sent_ids(&s.mock).len(), 2);
    }
}

/// The server takes no `subscriptions.unread` for `pause` after the first,
/// whoever asks; `QUIET` waits for that.
fn limited_for(name: &str, pause: Duration) -> (Setup, Arc<Room>, std::time::Instant) {
    let ok = Reply::json(200, json!({"success": true}));
    let (s, room, gate) = waiting_and_unread(name, &["one"], ok);
    let first = std::sync::OnceLock::new();
    s.mock.route_fn("POST", MARK_UNREAD, move |_| {
        let first: &std::time::Instant = first.get_or_init(std::time::Instant::now);
        match pause.checked_sub(first.elapsed()) {
            Some(left) => Reply::rate_limited(left.as_millis() as i64 + 1),
            None => Reply::json(200, json!({"success": true})),
        }
    });
    tell_read(&s);
    gate.open();
    s.mock.wait_request(|r| r.is("POST", MARK_UNREAD));
    let limited = std::time::Instant::now();
    std::thread::sleep(WINDOW);
    assert!(!is_read(&s));
    (s, room, limited)
}

/// The messages the server was asked to mark `QUIET` unread from.
fn asked_from(s: &Setup) -> Vec<String> {
    let all = s.mock.requests_to("POST", MARK_UNREAD);
    let bodies = all.iter().map(|r| r.json());
    bodies
        .map(|v| {
            let id = v["firstUnreadMessage"]["_id"].as_str();
            id.unwrap().to_owned()
        })
        .collect()
}

/// The person's own "mark unread" during the wait is one too many as well: the
/// room is still asked for once the wait is over.
#[test]
fn a_refused_mark_unread_during_the_wait_loses_nothing() {
    let pause = Duration::from_secs(6);
    for id in ["m-more".to_owned(), mid(QUIET, 1)] {
        let (s, room, limited) = limited_for(&format!("wait-unread-refused-{id}"), pause);
        if id == "m-more" {
            push_message(&s.mock, stored(&s.rooms, "m-more").unwrap());
            shows(&room, "Bob's message", |t| row(t, "m-more").is_some());
        }
        let (r, from) = (room.clone(), id.clone());
        let marked = call("mark_unread", async move { r.mark_unread(from).await });
        assert!(limited.elapsed() < pause && marked.is_err(), "{marked:?}");
        wait_until("the room is asked for again", || {
            asked_from(&s).len() >= 3 || is_read(&s)
        });
        std::thread::sleep(WINDOW);
        assert_eq!(
            asked_from(&s),
            ["m-news", &id, "m-news"],
            "shown as read: {}",
            is_read(&s)
        );
    }
}

/// A favourite made during the wait, whose change the server's stream does not
/// bring in time, so that the account applies it itself.
#[test]
fn a_favourite_during_the_wait_loses_nothing() {
    let pause = Duration::from_secs(12);
    let (s, room, limited) = limited_for("wait-unread-favourite", pause);
    let ok = Reply::json(200, json!({"success": true}));
    s.mock.route("POST", "/api/v1/rooms.favorite", ok);
    let r = room.clone();
    let done = call("favourite", async move { r.set_favorite(true).await });
    assert_eq!(done, Ok(()));
    assert!(limited.elapsed() < pause, "during the wait");
    wait_until("the room is asked for again", || {
        asked_from(&s).len() >= 2 || is_read(&s)
    });
    std::thread::sleep(WINDOW);
    assert_eq!(
        asked_from(&s),
        ["m-news", "m-news"],
        "shown as read: {}",
        is_read(&s)
    );
}
