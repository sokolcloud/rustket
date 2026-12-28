use rocketchat::models::{Room, RoomType, Setting};

use super::*;
use crate::e2e::memory::Why;
use crate::e2e::outgoing::Blocked;
use crate::e2e::{AccountE2eState, E2eConfig, E2eManager, E2eSettings};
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

/// One on its way holds the older ones of its room as well, whoever sends it.
/// The user's word is kept meanwhile and needs no retry's time then.
#[test]
fn one_on_its_way_holds_the_older_ones() {
    for word in [false, true] {
        let mut ws = live_ws();
        let mut q = SendQueue::<()>::default();
        waits(&mut ws, "a1", "a", 1);
        ws.add_pending(msg("a2", "a", 2, "me"));
        q.follow(&mut ws);
        if word {
            q.retry.insert("a1".into(), NOW + 1);
            ws.note_send_now("a1", false);
            q.follow(&mut ws);
        }
        let composer = q.take_turns(&mut ws, at(NOW, true), |id| id == "a2");
        assert!(composer.is_empty(), "beside a newer one");
        assert_eq!(waiting(&ws, "a1"), Some(WaitFor::InFlight));
        // Whatever becomes of the other.
        if word {
            ws.mark_pending_failed("a", None, "a2", "refused");
        } else {
            ws.apply_message(msg("a2", "a", 2, "me"));
        }
        assert_eq!(pass(&mut q, &mut ws, at(NOW, true)), ["a1"]);
    }
}

/// The user's word held behind another is good only while connected: the room
/// may be encrypted once the other one ends. The message waits then, for the
/// rooms' state, like one written without a connection.
#[test]
fn a_held_word_ends_with_the_connection() {
    for seen_offline in [true, false] {
        let mut ws = live_ws();
        let mut q = SendQueue::<()>::default();
        ws.add_pending(msg("a1", "a", 1, "me"));
        ws.mark_pending_failed("a", None, "a1", "refused");
        ws.add_pending(msg("a2", "a", 2, "me"));
        ws.note_send_now("a1", false);
        ws.mark_pending_waiting("a", None, "a1", WaitFor::Connection);
        q.follow(&mut ws);
        let up = q.take_turns(&mut ws, at(NOW, true), |id| id == "a2");
        assert!(up.is_empty());
        assert_eq!(waiting(&ws, "a1"), Some(WaitFor::InFlight));
        if seen_offline {
            let down = q.take_turns(&mut ws, at(NOW, false), |id| id == "a2");
            assert!(down.is_empty());
            assert_eq!(waiting(&ws, "a1"), Some(WaitFor::Connection));
        }
        ws.mark_pending_failed("a", None, "a2", "refused");
        assert!(pass(&mut q, &mut ws, at(NOW, false)).is_empty());
        assert_eq!(waiting(&ws, "a1"), Some(WaitFor::Connection));
        // Said again without a connection, with nothing on its way: at once.
        if seen_offline {
            ws.note_send_now("a1", false);
            assert_eq!(pass(&mut q, &mut ws, at(NOW, false)), ["a1"]);
        } else {
            assert_eq!(pass(&mut q, &mut ws, at(NOW, true)), ["a1"]);
        }
    }
}

/// A clock that was a day ahead when a send failed or the server asked for a
/// pause: put right, it holds nothing longer than the longest wait.
#[test]
fn a_clock_put_right_leaves_no_long_wait() {
    let longest = i64::try_from(MAX_RETRY_AFTER.as_millis()).unwrap();
    for e in [blip(), limited(60)] {
        let mut ws = live_ws();
        let mut q = SendQueue::default();
        waits(&mut ws, "a1", "a", 1);
        let ahead = NOW + 86_400_000;
        assert_eq!(pass(&mut q, &mut ws, at(ahead, true)), ["a1"]);
        q.sending.clear();
        assert!(q.failed(&mut ws, "a", None, "a1", &e, true, ahead));
        assert!(pass(&mut q, &mut ws, at(NOW, true)).is_empty());
        assert_eq!(q.retry_at(NOW), Some(NOW + longest), "{e}");
        assert_eq!(pass(&mut q, &mut ws, at(NOW + longest, true)), ["a1"]);
    }
}

/// [`live_ws`], its room `a` encrypted without a key here, and the person
/// agreed to write readable.
fn without_a_key() -> Workspace {
    let mut ws = live_ws();
    ws.apply_room(Change::Updated, room("a", true));
    setting(&mut ws, "E2E_Allow_Unencrypted_Messages", true);
    let tls = rocketchat::TlsConfig::new().build().unwrap();
    let url = rocketchat::ServerUrl::parse("http://127.0.0.1:9").unwrap();
    let mgr = E2eManager::new(
        RestClient::new(url, &tls).unwrap(),
        std::sync::Arc::new(crate::secrets::MemoryStore::new()),
        &crate::ServerId("s".into()),
        "me",
        E2eSettings::default(),
        E2eConfig::default(),
    );
    // Without the person's keys the room's is missing for good.
    mgr.set_account_state(AccountE2eState::EnterPassword { failed: false });
    ws.set_e2e(Some(mgr));
    assert!(ws.agree_to_readable("a", Why::NoKey));
    assert!(matches!(outgoing::mode(&ws, "a"), Mode::Unencrypted));
    ws
}

/// Where the composer sends unencrypted into an encrypted room, one message at
/// a time too: the next one keeps the word it was written with. What waits
/// for the user's word there holds nothing.
#[tokio::test]
async fn one_at_a_time_also_where_the_room_has_no_key() {
    let mut ws = without_a_key();
    let mut q = SendQueue::<()>::default();
    waits(&mut ws, "a1", "a", 1);
    ws.add_pending(msg("a2", "a", 2, "me"));
    let m = msg("a3", "a", 3, "me");
    assert_eq!(ahead_of(&ws, &m, |_| false), None);
    assert_eq!(ahead_of(&ws, &m, |id| id == "a2").as_deref(), Some("a2"));
    waits(&mut ws, "a3", "a", 3);
    ws.note_behind("a3", "a2");
    q.follow(&mut ws);
    assert!(
        q.take_turns(&mut ws, at(NOW, true), |id| id == "a2")
            .is_empty()
    );
    assert_eq!(waiting(&ws, "a3"), Some(WaitFor::InFlight));
    ws.apply_message(msg("a2", "a", 2, "me"));
    assert_eq!(pass(&mut q, &mut ws, at(NOW, true)), ["a3"]);
    assert_eq!(waiting(&ws, "a1"), Some(WaitFor::RoomKey));
}

/// A connection lost meanwhile takes that word from none: the message goes
/// out by itself after the sync, or right behind the other as in a plain room.
/// After a suspension it waits for the sync.
#[tokio::test]
async fn a_word_for_a_room_without_a_key_outlives_the_connection() {
    for (suspended, sent_offline) in [(false, false), (false, true), (true, false), (true, true)] {
        let what = format!("{suspended} {sent_offline}");
        let mut ws = without_a_key();
        let mut q = SendQueue::<()>::default();
        ws.add_pending(msg("a1", "a", 1, "me"));
        waits(&mut ws, "a2", "a", 2);
        ws.note_behind("a2", "a1");
        q.follow(&mut ws);
        let up = q.take_turns(&mut ws, at(NOW, true), |id| id == "a1");
        assert!(up.is_empty(), "{what}");
        if suspended {
            q.suspended(&mut ws);
        }
        let down = q.take_turns(&mut ws, at(NOW, false), |id| id == "a1");
        assert!(down.is_empty(), "{what}");
        assert_eq!(waiting(&ws, "a2"), Some(WaitFor::InFlight), "{what}");
        ws.apply_message(msg("a1", "a", 1, "me"));
        let mut went = Vec::new();
        if sent_offline {
            went = pass(&mut q, &mut ws, at(NOW, false));
            assert_eq!(went.is_empty(), suspended, "{what}");
        }
        if went.is_empty() {
            went = pass(&mut q, &mut ws, at(NOW, true));
        }
        assert_eq!(went, ["a2"], "{what}");
    }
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
/// also without a connection; after a failure, and once the app was suspended,
/// it waits like the others.
#[test]
fn one_written_behind_another_follows_it() {
    for (sent, suspended) in [(true, false), (false, false), (true, true)] {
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
        if suspended {
            q.suspended(&mut ws);
        }
        if sent {
            ws.apply_message(msg("m1", "a", 1, "me"));
        } else {
            failed_in_passing(&mut ws, "a", None, "m1", &blip(), NOW);
        }
        let went = pass(&mut q, &mut ws, at(NOW, false));
        assert_eq!(went.len(), usize::from(sent && !suspended));
        if !sent {
            assert_eq!(waiting(&ws, "m1"), Some(WaitFor::Connection));
        }
        if !sent || suspended {
            assert_eq!(waiting(&ws, "m2"), Some(WaitFor::Connection));
        }
    }
}

/// What was written or said before a suspension goes out only once the rooms
/// are up to date again, also when it was said in the same batch: by itself
/// where the room is still plain, not where it was encrypted meanwhile. The
/// user's word after the suspension counts at once.
#[test]
fn nothing_from_before_a_suspension_goes_out_during_it() {
    for (word, noted, encrypted) in [
        (false, true, false),
        (false, false, true),
        (true, true, false),
        (true, false, true),
    ] {
        let what = format!("{word} {noted} {encrypted}");
        let mut ws = live_ws();
        let mut q = SendQueue::<()>::default();
        ws.add_pending(msg("m1", "a", 1, "me"));
        waits(&mut ws, "m2", "a", 2);
        if word {
            ws.note_send_now("m2", false);
        } else {
            ws.note_behind("m2", "m1");
        }
        if noted {
            q.follow(&mut ws);
            assert!(
                q.take_turns(&mut ws, at(NOW, true), |id| id == "m1")
                    .is_empty()
            );
        }
        q.suspended(&mut ws);
        ws.apply_message(msg("m1", "a", 1, "me"));
        for _ in 0..2 {
            assert!(pass(&mut q, &mut ws, at(NOW, false)).is_empty(), "{what}");
            assert_eq!(waiting(&ws, "m2"), Some(WaitFor::Connection), "{what}");
        }
        if encrypted {
            ws.apply_room(Change::Updated, room("a", true));
            assert!(pass(&mut q, &mut ws, at(NOW, true)).is_empty(), "{what}");
            let no_key = WaitFor::Room(Blocked::NoKey);
            assert_eq!(waiting(&ws, "m2"), Some(no_key), "{what}");
        } else if noted && word {
            ws.note_send_now("m2", false);
            assert_eq!(pass(&mut q, &mut ws, at(NOW, false)), ["m2"], "{what}");
        } else {
            assert_eq!(pass(&mut q, &mut ws, at(NOW, true)), ["m2"], "{what}");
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

/// A clock that was set back while messages wait puts none before them, in
/// the room, its threads and among the scheduled ones; other rooms, and the
/// room once they are sent, go by the clock.
#[test]
fn a_clock_set_back_keeps_the_order() {
    let ms = |m: &Message| m.ts.unwrap().timestamp_millis();
    let now = RcDate::now().timestamp_millis();
    let ahead = now + 3_600_000;
    let mut ws = live_ws();
    ws.open_room("a");
    waits(&mut ws, "old", "a", ahead);
    let next = ws.new_local_message("a", "next", None, false);
    assert_eq!(ms(&next), ahead + 1);
    ws.add_pending(next.clone());
    ws.mark_pending_waiting("a", None, &next.id, WaitFor::Earlier);
    let reply = ws.new_local_message("a", "reply", Some("t"), true);
    assert_eq!(ms(&reply), ahead + 2);
    assert!(ms(&ws.new_local_message("b", "elsewhere", None, false)) < ahead);

    let mut late = Vec::new();
    for text in ["one", "two"] {
        let m = ws.new_local_message("a", text, None, false);
        ws.schedule_message(m, now + late.len() as i64);
        late.push(text);
    }
    let due = ws.take_due_scheduled(now + 10, true).send;
    let times: Vec<_> = due.iter().map(|s| ms(&s.message)).collect();
    assert_eq!(times, [ahead + 2, ahead + 3]);

    let mut q = SendQueue::default();
    for (id, at_ms) in [("old", now), (next.id.as_str(), now + 5)] {
        assert_eq!(pass(&mut q, &mut ws, at(NOW, true)), [id]);
        q.sending.clear();
        ws.apply_message(msg(id, "a", at_ms, "me"));
        q.sent(id, NOW);
    }
    // Nothing is left of the wrong time.
    let shown = ws.timeline("a").unwrap().messages();
    assert_eq!(shown.map(ms).collect::<Vec<_>>(), [now, now + 5]);
    assert!(ms(&ws.new_local_message("a", "later", None, false)) < ahead);
    // One left to the user holds the order too, but hands on no time from
    // which a deletion would be looked for too late.
    let days = now + 2 * DELETED_LOOKBACK_MS;
    for (id, at_ms, counts) in [("near", ahead, true), ("far", days, false)] {
        ws.add_pending(msg(id, "b", at_ms, "me"));
        assert!(ms(&ws.new_local_message("b", "behind", None, false)) > at_ms);
        ws.mark_pending_failed("b", None, id, "refused");
        let next = ms(&ws.new_local_message("b", "next", None, false));
        assert_eq!(next > at_ms, counts, "{id}");
        assert!(next - DELETED_LOOKBACK_MS <= RcDate::now().timestamp_millis());
    }
    // So does one that may wait for days and holds no other; one that goes by
    // itself is kept behind.
    for (why, counts) in [
        (WaitFor::Consent, false),
        (WaitFor::Encryption, false),
        (WaitFor::RoomKey, false),
        (WaitFor::Connection, true),
    ] {
        let mut ws = live_ws();
        waits(&mut ws, "far", "a", days);
        ws.mark_pending_waiting("a", None, "far", why);
        let next = ms(&ws.new_local_message("a", "next", None, false));
        assert_eq!(next > days, counts, "{why:?}");
    }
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
    /// What the device's clock shows beside `now`: it is set by the dice.
    wrong: i64,
    /// The message the user said "send now" of in this step.
    word: Option<String>,
    /// Not sent when the app was last suspended, until the rooms are up to
    /// date again.
    old: HashSet<String>,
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
            wrong: 0,
            word: None,
            old: HashSet::new(),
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

    /// The device's clock.
    fn clock(&self) -> i64 {
        self.now + self.wrong
    }

    fn start(&mut self, id: &str, rid: &str, queue: bool, check_first: bool) {
        assert_eq!(
            check_first,
            self.unsure.contains(id),
            "{id}: {:?}",
            self.log
        );
        assert!(!self.encrypted.contains(rid), "{id}: {:?}", self.log);
        let beside = self.running.values().any(|r| r.rid == rid);
        assert!(!beside, "{id} beside another: {:?}", self.log);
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
        let clock = RcDate::from_millis(self.clock()).unwrap();
        let ts = self.ws.local_time(rid, clock).timestamp_millis();
        let m = msg(&id, rid, ts, "me");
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
        let clock = self.clock();
        if run.check_first && self.deleted.contains(&id) {
            self.log.push(format!("{id} was deleted"));
            self.q.forget(&id);
            self.ws.discard_pending(r, None, &id);
            return;
        }
        // Without the realtime connection, too, an answer may still come.
        let e = match self.rng.below(6) {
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
                    self.q.sent(&id, clock);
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
                .failed(&mut self.ws, r, None, &id, &e, self.connected, clock)
        } else {
            if e.may_have_arrived() {
                self.ws.note_unanswered(&id);
            }
            if e.is_passing() {
                failed_in_passing(&mut self.ws, r, None, &id, &e, clock);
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
        self.old.clear();
        self.connection += 1;
        self.q.after_reconnect(self.connection, self.clock());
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

    fn suspend(&mut self) {
        self.log.push("suspended".into());
        self.connected = false;
        self.q.suspended(&mut self.ws);
        self.old = (self.ws.outbox_items())
            .map(|i| i.message.id.clone())
            .collect();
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
            13 => {
                self.now += 20_000;
                self.wrong = [0, 0, 82_800_000, -3_600_000][self.rng.below(4)];
            }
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
                    self.old.remove(&id);
                    self.word = Some(id);
                }
            }
            18 => self.suspend(),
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
        let clock = self.clock();
        let word = self.word.take();
        let moment = at(clock, self.connected);
        let turns = self
            .q
            .take_turns(&mut self.ws, moment, |id| running.contains_key(id));
        for t in turns {
            let (id, rid) = (t.message.id.clone(), t.message.rid.clone());
            self.log.push(format!("turn {id} by_user {}", t.by_user));
            let log = &self.log;
            assert!(matches!(t.mode, Mode::Plain), "{id}: {log:?}");
            assert!(!self.old.contains(&id), "{id} suspended: {log:?}");
            // The word is not kept without a connection.
            let kept = t.by_user && word.as_ref() != Some(&id);
            assert!(self.connected || !kept, "{id} on an old word: {log:?}");
            // Ids grow as they are written, whatever the clock says.
            if !t.by_user {
                let earlier = before
                    .iter()
                    .any(|i| i.message.rid == rid && i.is_waiting() && i.message.id < id);
                assert!(!earlier, "{id} before an earlier one: {log:?}");
                if !after.contains_key(&id) {
                    assert!(self.connected, "{id}: {log:?}");
                    assert!(due[&id] <= Some(clock), "{id}: {log:?}");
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
        for _ in 0..20_000 {
            self.pass();
            if self.running.is_empty() && self.q.retry_at(self.clock()).is_none() {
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

/// Whatever happens in whatever order, the clock set wrong and right again: a
/// room's messages go one at a time and oldest first, by themselves only while
/// connected and when due, never into a room that was encrypted since nor on
/// a word from before the connection was lost, nothing written before a
/// suspension until the rooms are up to date, one that may have arrived is
/// looked up, and in the end none hangs.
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
