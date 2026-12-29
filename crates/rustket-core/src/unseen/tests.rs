use std::collections::{HashSet, VecDeque};

use rocketchat::models::{Message, RoomType};

use super::*;
use crate::Workspace;
use crate::send_queue::{Moment, SendQueue, Turn};
use crate::sync::InitialData;
use crate::test_util::{me, msg, room, sub, ts};
use crate::timeline::{DeliveryState, WaitFor};
use crate::workspace::Change;

fn record(ls: i64, alert: bool, unread: u64, updated: i64) -> Subscription {
    Subscription {
        ls: Some(ts(ls)),
        alert,
        unread,
        updated_at: Some(ts(updated)),
        ..sub("a", "a", RoomType::Channel)
    }
}

/// One account, up to date, room `a` read up to 100.
struct Phone {
    ws: Workspace,
    q: SendQueue<()>,
    updated: i64,
}

impl Phone {
    fn new() -> Self {
        let mut ws = Workspace::new();
        ws.apply_initial(InitialData {
            me: me("me", "me"),
            subscriptions: vec![record(100, false, 0, 1)],
            rooms: vec![room("a", "a", RoomType::Channel)],
            next_since: Some(ts(1)),
            ..Default::default()
        });
        let q = SendQueue::default();
        Self { ws, q, updated: 1 }
    }

    /// The server's subscription event.
    fn told(&mut self, ls: i64, alert: bool, unread: u64) {
        self.updated += 1;
        let sub = record(ls, alert, unread, self.updated);
        self.ws.apply_subscription(Change::Updated, sub);
    }

    fn write(&mut self, id: &str) {
        self.ws.add_pending(msg(id, "a", 1, "me"));
        self.ws
            .mark_pending_waiting("a", None, id, WaitFor::Connection);
    }

    fn pass_as(&mut self, seen: bool) -> (Vec<Turn>, Vec<Ask>) {
        self.q.follow(&mut self.ws);
        let at = Moment {
            now: 1,
            connected: true,
            client: true,
        };
        let q = &mut self.q;
        let turns = q.take_turns(&mut self.ws, at, |_| false);
        let asks = q.keep_unseen(&mut self.ws, &turns, |_| seen);
        for t in &turns {
            q.sending.insert(t.message.id.clone(), ());
        }
        (turns, asks)
    }

    /// The ids whose turn it is, and what is asked: from which last seen time.
    fn pass(&mut self) -> (Vec<String>, Vec<Ask>) {
        let (turns, asks) = self.pass_as(false);
        (turns.into_iter().map(|t| t.message.id).collect(), asks)
    }

    fn sent(&mut self, id: &str, at: i64) {
        self.ws.unseen_sent("a", id, Some(at));
        self.q.sending.remove(id);
        self.q.sent(id, 1);
        self.ws.apply_message(msg(id, "a", at, "me"));
    }

    /// The server did what `ask` wants, from the message of 150, and says so.
    fn marked(&mut self, ask: Ask) {
        assert!(ask.word.leaves(149));
        self.told(149, true, 1);
        let sub = record(149, true, 1, self.updated);
        (self.ws).unseen_answered(answer(ask, Marked::Yes(Some(Box::new(sub)))));
    }

    fn sub(&self) -> &Subscription {
        self.ws.subscription("a").unwrap()
    }

    fn shown(&self) -> (i64, bool, u64) {
        let s = self.sub();
        (seen_at(s).unwrap(), s.alert, s.unread)
    }
}

fn from(asks: &[Ask]) -> Vec<i64> {
    asks.iter().map(|a| a.ls.timestamp_millis()).collect()
}

fn answer(ask: Ask, marked: Marked) -> Answer {
    Answer {
        rid: ask.rid.clone(),
        number: ask.number,
        marked,
        _told: ask.told,
    }
}

fn yes(ls: i64) -> Marked {
    Marked::Yes(Some(Box::new(record(ls, true, 1, 1_000_000))))
}

#[test]
fn a_room_is_marked_once_after_the_last_message_and_shows_no_reading() {
    let mut p = Phone::new();
    p.told(100, true, 3);
    p.write("m1");
    p.write("m2");
    assert_eq!(p.pass().0, ["m1"]);
    p.told(501, false, 0);
    assert_eq!(p.shown(), (100, true, 3));
    // Someone writes: the number does not fall.
    p.told(501, true, 1);
    assert_eq!(p.shown(), (100, true, 3));
    p.sent("m1", 500);
    let (turns, asks) = p.pass();
    assert_eq!((turns, asks.len()), (vec!["m2".to_owned()], 0));
    p.told(601, false, 0);
    p.sent("m2", 600);
    let (_, mut asks) = p.pass();
    assert_eq!(from(&asks), [100]);
    assert!(p.pass().1.is_empty(), "once");
    // One that goes by itself waits for the request.
    p.write("m3");
    assert!(p.pass().0.is_empty());
    assert_eq!(p.shown(), (100, true, 3));
    p.ws.unseen_answered(answer(asks.remove(0), yes(149)));
    assert_eq!(p.shown(), (149, true, 1));
    assert_eq!(p.pass().0, ["m3"]);
}

#[test]
fn a_failed_request_is_not_repeated_and_shows_the_server() {
    let mut p = Phone::new();
    p.told(100, true, 0);
    p.write("m1");
    p.pass();
    p.told(501, false, 0);
    p.sent("m1", 500);
    let ask = p.pass().1.remove(0);
    p.ws.unseen_answered(answer(ask, Marked::No));
    assert_eq!(p.shown(), (501, false, 0));
    assert!(p.pass().1.is_empty());
}

#[test]
fn a_message_that_failed_asks_nothing() {
    let mut p = Phone::new();
    p.told(100, true, 0);
    p.write("m1");
    p.pass();
    p.told(501, false, 0);
    p.ws.unseen_sent("a", "m1", None);
    p.ws.mark_pending_failed("a", None, "m1", "refused");
    assert!(p.pass().1.is_empty());
    assert_eq!(p.shown(), (501, false, 0));
}

/// Nothing was unread, the first unread was seen, the person's word, a reply.
#[test]
fn what_needs_no_request() {
    for case in ["read", "seen", "word", "reply", "composer"] {
        let mut p = Phone::new();
        p.told(100, case != "read", 0);
        if case == "reply" {
            let mut m = msg("m1", "a", 1, "me");
            (m.tmid, m.tshow) = (Some("t".into()), Some(true));
            p.ws.add_pending(m);
            (p.ws).mark_pending_waiting("a", Some("t"), "m1", WaitFor::Connection);
        } else {
            p.write("m1");
        }
        if case == "word" {
            p.ws.note_send_now("m1", false);
        }
        assert_eq!(p.pass_as(case == "seen").0.len(), 1, "{case}");
        if case == "composer" {
            // Written in the room meanwhile.
            p.ws.add_pending(msg("m2", "a", 2, "me"));
            assert_eq!(
                p.ws.outbox_item("m2").unwrap().state,
                DeliveryState::Sending
            );
            p.pass();
        }
        p.sent("m1", 500);
        p.told(501, false, 0);
        assert!(p.pass().1.is_empty(), "{case}");
        assert_eq!(p.shown(), (501, false, 0), "{case}");
    }
}

#[test]
fn a_reading_here_ends_it_and_goes_after_the_request() {
    let mut p = Phone::new();
    p.told(100, true, 2);
    // A mark on its way counts as read.
    assert!(p.ws.reading_here("a").is_none());
    p.write("m1");
    p.pass();
    p.sent("m1", 500);
    assert!(p.pass().1.is_empty());

    p.told(501, false, 0);
    p.told(550, true, 2);
    p.write("m2");
    p.pass();
    p.told(601, false, 0);
    p.sent("m2", 600);
    let ask = p.pass().1.remove(0);
    assert!(ask.word.leaves(549));
    let end = p.ws.reading_here("a").unwrap();
    assert_eq!(p.shown(), (601, false, 0));
    assert!(end.has_changed().is_ok());
    drop(ask);
    assert!(end.has_changed().is_err());
}

/// Before the message, and twice after it: the send explains one reading.
#[test]
fn a_reading_elsewhere_is_not_undone() {
    let sent = |reads: &[i64]| {
        let mut p = Phone::new();
        p.told(100, true, 2);
        p.write("m1");
        p.pass();
        for r in reads {
            p.told(*r, false, 0);
        }
        p.sent("m1", 500);
        let asks = from(&p.pass().1);
        (asks, p.shown())
    };
    assert_eq!(sent(&[501]), (vec![100], (100, true, 2)));
    // What came after it is looked for.
    assert_eq!(sent(&[300, 501]), (vec![300], (501, false, 0)));
    assert_eq!(sent(&[501, 502]), (vec![], (502, false, 0)));
}

#[test]
fn a_mark_unread_here_stands_over_a_message_on_its_way() {
    // From an earlier message, and from a later one than the first unread.
    for (first, kept) in [(80, 79), (180, 100)] {
        let mut p = Phone::new();
        p.told(100, true, 2);
        p.write("m1");
        p.pass();
        assert!(p.ws.marking_unread_here("a", Some(first)).is_none());
        p.told(first - 1, true, 1);
        assert_eq!(p.shown().0, kept);
        p.told(501, false, 0);
        p.sent("m1", 500);
        assert_eq!(from(&p.pass().1), [kept]);
    }
}

/// The mark is on its way when the message leaves, and arrives before it.
#[test]
fn a_mark_unread_on_its_way_stands_over_a_later_message() {
    let mut p = Phone::new();
    p.told(300, false, 0);
    p.ws.marking_unread_here("a", Some(180));
    p.write("m1");
    p.pass();
    p.told(501, false, 0);
    p.sent("m1", 500);
    assert_eq!(from(&p.pass().1), [179]);

    // After a read mark that the server tells of only now.
    let mut p = Phone::new();
    p.told(100, true, 2);
    p.ws.reading_here("a");
    p.ws.marking_unread_here("a", Some(180));
    p.write("m1");
    p.pass();
    p.told(400, false, 0);
    p.told(501, false, 0);
    p.sent("m1", 500);
    assert_eq!(from(&p.pass().1), [179]);

    // The room was read when the message left.
    let mut p = Phone::new();
    p.told(300, false, 0);
    p.write("m1");
    p.pass();
    p.ws.marking_unread_here("a", Some(180));
    p.told(501, false, 0);
    p.sent("m1", 500);
    assert_eq!(from(&p.pass().1), [179]);

    // One the server told of is over: a later reading stands.
    let mut p = Phone::new();
    p.told(300, false, 0);
    p.ws.marking_unread_here("a", Some(180));
    p.told(179, true, 1);
    p.told(400, false, 0);
    p.write("m1");
    p.pass();
    p.sent("m1", 500);
    assert!(p.pass().1.is_empty());
}

#[test]
fn a_room_never_opened_is_unread_since_it_was_joined() {
    let mut p = Phone::new();
    let joined = Subscription {
        ls: None,
        ts: Some(ts(90)),
        ..record(0, true, 0, 5)
    };
    p.ws.apply_subscription(Change::Updated, joined);
    p.write("m1");
    p.pass();
    p.told(501, false, 0);
    p.sent("m1", 500);
    assert_eq!(from(&p.pass().1), [90]);
}

/// The stream brings the first message before its answer, and the second goes.
#[test]
fn two_messages_on_their_way_read_the_room_twice() {
    let mut p = Phone::new();
    p.told(100, true, 2);
    p.write("m1");
    p.write("m2");
    p.pass();
    p.told(501, false, 0);
    p.ws.apply_message(msg("m1", "a", 500, "me"));
    p.q.sending.remove("m1");
    assert_eq!(p.pass().0, ["m2"]);
    p.sent("m1", 500);
    p.told(601, false, 0);
    assert!(p.pass().1.is_empty(), "after the last");
    p.sent("m2", 600);
    assert_eq!(from(&p.pass().1), [100]);
}

#[test]
fn a_hold_ends() {
    let mut p = Phone::new();
    p.told(100, true, 2);
    p.write("m1");
    p.pass();
    assert!(p.ws.holds_until().is_none());
    p.told(501, false, 0);
    let until = p.ws.holds_until().unwrap();
    p.ws.end_holds(until - Duration::from_millis(1));
    assert_eq!(p.shown(), (100, true, 2));
    p.ws.end_holds(until);
    assert_eq!(p.shown(), (501, false, 0));
    assert!(p.ws.holds_until().is_none());
    p.sent("m1", 500);
    assert_eq!(from(&p.pass().1), [100], "asked all the same");
}

#[test]
fn a_suspension_and_a_new_connection_end_it() {
    for suspended in [true, false] {
        let mut p = Phone::new();
        p.told(100, true, 2);
        p.write("m1");
        p.pass();
        p.told(501, false, 0);
        if suspended {
            p.q.suspended(&mut p.ws);
        } else {
            let before = p.ws.connection_number();
            p.ws.session_ready();
            assert_ne!(p.ws.connection_number(), before);
        }
        p.sent("m1", 500);
        assert!(p.pass().1.is_empty());
        assert_eq!(p.shown(), (501, false, 0));
    }
}

#[test]
fn the_first_unseen_message_is_someone_elses() {
    let page = |first: Option<Message>, all: Vec<Message>| History {
        first_unread: first.map(Box::new),
        messages: all,
        ..Default::default()
    };
    let all = || {
        vec![
            msg("mine", "a", 500, "me"),
            msg("late", "a", 300, "bob"),
            msg("early", "a", 200, "bob"),
            msg("old", "a", 100, "bob"),
        ]
    };
    let first = |p: &History| first_unseen(p, ts(100), "me").map(|(id, _)| id.to_owned());
    assert_eq!(first(&page(None, all())).as_deref(), Some("early"));
    let before = msg("before", "a", 150, "bob");
    assert_eq!(first(&page(Some(before), all())).as_deref(), Some("before"));
    let own = msg("own", "a", 150, "me");
    assert_eq!(first(&page(Some(own), all())).as_deref(), Some("early"));
    assert_eq!(first(&page(None, vec![])), None);

    // A join marks no room unread, a call does.
    let note = |id: &str, at, t: &str| Message {
        t: Some(t.to_owned()),
        ..msg(id, "a", at, "carol")
    };
    let joined = || note("joined", 150, "uj");
    assert_eq!(first(&page(None, vec![joined()])), None);
    assert_eq!(first(&page(Some(joined()), vec![])), None);
    let mut with = all();
    with.insert(3, joined());
    assert_eq!(first(&page(None, with)).as_deref(), Some("early"));
    let call = note("call", 160, "videoconf");
    assert_eq!(first(&page(None, vec![call])).as_deref(), Some("call"));
    // What stands between it and the page is not known.
    let mut late = all();
    late.pop();
    assert_eq!(
        first(&page(Some(joined()), late)).as_deref(),
        Some("joined")
    );
}

/// What marks the room unread on the server: a person's message and five types
/// of system messages.
#[test]
fn some_system_messages_mark_a_room_unread() {
    let note = |t: &str| Message {
        t: Some(t.to_owned()),
        ..msg("n", "a", 150, "bob")
    };
    let first = |m: Message| {
        let page = History {
            messages: vec![m],
            ..Default::default()
        };
        first_unseen(&page, ts(100), "me").is_some()
    };
    for t in [
        "e2e",
        "videoconf",
        "discussion-created",
        "livechat-started",
        "livechat_transfer_history",
        "livechat-close",
    ] {
        assert!(first(note(t)), "{t}");
        let own = Message {
            u: msg("n", "a", 150, "me").u,
            ..note(t)
        };
        assert!(!first(own), "{t}");
    }
    for t in [
        "uj",
        "au",
        "ujt",
        "ul",
        "rm",
        "command",
        "message_pinned",
        "room_changed_topic",
        "subscription-role-added",
        "user-added-room-to-team",
        "livechat_transfer_history_fallback",
        "omnichannel_placed_chat_on_hold",
    ] {
        assert!(!first(note(t)), "{t}");
    }
}

/// The hold ends while the first message has no answer yet; the stream brings
/// it, and the next one goes.
#[test]
fn a_hold_that_ended_keeps_what_the_next_message_reads() {
    let mut p = Phone::new();
    p.told(100, true, 2);
    p.write("m1");
    p.write("m2");
    p.pass();
    p.told(501, false, 0);
    let until = p.ws.holds_until().unwrap();
    p.ws.end_holds(until);
    p.ws.apply_message(msg("m1", "a", 500, "me"));
    p.q.sending.remove("m1");
    assert_eq!(p.pass().0, ["m2"]);
    p.sent("m1", 500);
    p.told(601, false, 0);
    p.sent("m2", 600);
    assert_eq!(from(&p.pass().1), [100]);
}

/// The same with a request whose answer takes longer than the hold: the next
/// message has its own, and the late one does not leave any more.
#[test]
fn a_request_that_takes_too_long_makes_way() {
    let mut p = Phone::new();
    p.told(100, true, 2);
    p.write("m1");
    p.pass();
    p.told(501, false, 0);
    p.sent("m1", 500);
    let late = p.pass().1.remove(0);
    let until = p.ws.holds_until().unwrap();
    p.ws.end_holds(until);
    p.write("m2");
    assert_eq!(p.pass().0, ["m2"]);
    assert!(!late.word.leaves(100));
    p.told(601, false, 0);
    p.sent("m2", 600);
    assert_eq!(from(&p.pass().1), [100]);
}

/// The next message goes while an earlier one's request is under way: what the
/// server tells of the earlier ones only now is no reading of the person's.
#[test]
fn late_news_of_earlier_messages_is_no_reading() {
    let over = |p: &mut Phone, id: &str, at: i64| {
        p.write(id);
        assert_eq!(p.pass().0, [id]);
        p.sent(id, at);
        let ask = p.pass().1.remove(0);
        if let Some(until) = p.ws.holds_until() {
            p.ws.end_holds(until);
        }
        ask
    };
    // Told of neither before the third goes.
    let mut p = Phone::new();
    p.told(100, true, 2);
    let _asks = [over(&mut p, "m1", 500), over(&mut p, "m2", 600)];
    p.write("m3");
    p.pass();
    for ls in [501, 601, 701] {
        p.told(ls, false, 0);
    }
    p.sent("m3", 700);
    assert_eq!(from(&p.pass().1), [100]);

    // Told before, and again with somebody's message.
    let mut p = Phone::new();
    p.told(100, true, 2);
    p.write("m1");
    p.pass();
    p.told(501, false, 0);
    p.sent("m1", 500);
    let _ask = p.pass().1;
    let until = p.ws.holds_until().unwrap();
    p.ws.end_holds(until);
    p.write("m2");
    p.pass();
    p.told(501, true, 1);
    p.told(601, false, 0);
    p.sent("m2", 600);
    assert_eq!(from(&p.pass().1), [100]);
}

/// Read elsewhere while the request was under way.
#[test]
fn a_reading_during_a_long_request_stands() {
    let mut p = Phone::new();
    p.told(100, true, 2);
    p.write("m1");
    p.pass();
    p.told(501, false, 0);
    p.sent("m1", 500);
    let ask = p.pass().1.remove(0);
    assert!(ask.word.leaves(100));
    p.told(100, true, 1);
    p.told(590, false, 0);
    p.told(590, true, 1);
    let until = p.ws.holds_until().unwrap();
    p.ws.end_holds(until);
    p.write("m2");
    p.pass();
    p.told(601, false, 0);
    p.sent("m2", 600);
    assert_eq!(from(&p.pass().1), [590]);
}

/// The person reads the room, or writes in it, before the request leaves.
#[test]
fn a_request_that_has_not_left_is_stopped() {
    for case in ["read", "word", "suspended"] {
        let mut p = Phone::new();
        p.told(100, true, 2);
        p.write("m1");
        p.pass();
        p.told(501, false, 0);
        p.sent("m1", 500);
        let ask = p.pass().1.remove(0);
        match case {
            "read" => assert!(p.ws.reading_here("a").is_none()),
            "word" => {
                p.ws.add_pending(msg("m2", "a", 2, "me"));
                p.pass();
            }
            _ => p.q.suspended(&mut p.ws),
        }
        assert!(!ask.word.leaves(100), "{case}");
        assert_eq!(p.shown(), (501, false, 0), "{case}");
    }
}

/// A "mark unread" of the person's does not stop it: it may be from a later
/// message.
#[test]
fn a_mark_unread_here_goes_after_the_request() {
    let mut p = Phone::new();
    p.told(100, true, 2);
    p.write("m1");
    p.pass();
    p.told(501, false, 0);
    p.sent("m1", 500);
    let ask = p.pass().1.remove(0);
    let end = p.ws.marking_unread_here("a", Some(180)).unwrap();
    assert!(end.has_changed().is_ok());
    assert!(ask.word.leaves(149));
}

/// What a request left is told from a "mark unread" of the person's.
#[test]
fn what_a_request_left_is_known() {
    let send = |p: &mut Phone, id: &str, at: i64| {
        p.write(id);
        p.pass();
        p.told(at + 1, false, 0);
        p.sent(id, at);
        let ask = p.pass().1.remove(0);
        p.marked(ask);
    };
    let mut p = Phone::new();
    p.told(100, true, 2);
    assert_eq!(p.ws.left_unread_here("a"), None);
    send(&mut p, "m1", 500);
    assert_eq!(p.ws.left_unread_here("a"), Some(149));
    // The next one leaves the same.
    send(&mut p, "m2", 600);
    assert_eq!(p.ws.left_unread_here("a"), Some(149));
    // A new connection changes nothing about it.
    p.ws.session_ready();
    p.pass();
    assert_eq!(p.ws.left_unread_here("a"), Some(149));
    // The person's own, also after another message.
    p.ws.marking_unread_here("a", Some(150));
    assert_eq!(p.ws.left_unread_here("a"), None);
    p.told(149, true, 1);
    send(&mut p, "m3", 700);
    assert_eq!(p.ws.left_unread_here("a"), None);
}

/// A request for `a` that left 149 once message `m1` had gone out.
fn left_unread() -> Phone {
    let mut p = Phone::new();
    p.told(100, true, 2);
    p.write("m1");
    p.pass();
    p.told(501, false, 0);
    p.sent("m1", 500);
    let ask = p.pass().1.remove(0);
    p.marked(ask);
    assert_eq!(p.ws.left_unread_here("a"), Some(149));
    p
}

/// The second request is stopped by a third message, which has its own.
#[test]
fn what_a_request_left_is_known_over_a_stopped_one() {
    let mut p = left_unread();
    p.write("m2");
    p.pass();
    p.told(601, false, 0);
    p.sent("m2", 600);
    let late = p.pass().1.remove(0);
    let until = p.ws.holds_until().unwrap();
    p.ws.end_holds(until);
    p.write("m3");
    assert_eq!(p.pass().0, ["m3"]);
    assert!(!late.word.leaves(149));
    p.told(701, false, 0);
    p.sent("m3", 700);
    let ask = p.pass().1.remove(0);
    assert_eq!(ask.ls.timestamp_millis(), 149);
    p.marked(ask);
    assert_eq!(p.ws.left_unread_here("a"), Some(149));
}

/// The room is read, here or elsewhere, and marked unread from the same message
/// on another device: that is the person's own, also while a message goes out.
#[test]
fn a_mark_unread_elsewhere_after_a_reading_is_the_persons() {
    for case in ["elsewhere", "here", "while a message goes", "at its end"] {
        let mut p = left_unread();
        match case {
            "here" => {
                p.ws.reading_here("a");
            }
            "while a message goes" | "at its end" => {
                p.write("m2");
                p.pass();
                p.told(601, false, 0);
            }
            _ => {}
        }
        p.told(610, false, 0);
        if case == "at its end" {
            p.sent("m2", 600);
            assert!(p.pass().1.is_empty());
        }
        p.told(149, true, 1);
        assert_eq!(p.ws.left_unread_here("a"), None, "{case}");
        if case == "while a message goes" {
            p.sent("m2", 600);
            assert!(p.pass().1.is_empty());
            assert_eq!(p.shown(), (149, true, 1));
        }
    }
}

/// The room is let go while the request is at the server: what it leaves is
/// still known, also when the reading of its message is told only then.
#[test]
fn what_a_request_left_is_known_after_the_reading_of_its_message() {
    for late in [false, true] {
        let mut p = Phone::new();
        p.told(100, true, 2);
        p.write("m1");
        p.pass();
        if !late {
            p.told(501, false, 0);
        }
        p.sent("m1", 500);
        let ask = p.pass().1.remove(0);
        assert!(ask.word.leaves(149));
        assert!(p.ws.reading_here("a").is_some());
        if late {
            p.told(501, false, 0);
        }
        assert_eq!(p.shown(), (501, false, 0));
        p.told(149, true, 1);
        assert_eq!(p.ws.left_unread_here("a"), Some(149), "late {late}");
    }
}

#[test]
fn a_failed_read_mark_does_not_count_as_read() {
    let mut p = Phone::new();
    p.told(100, true, 2);
    p.ws.reading_here("a");
    p.ws.reading_failed("a");
    p.write("m1");
    p.pass();
    p.told(501, false, 0);
    p.sent("m1", 500);
    assert_eq!(from(&p.pass().1), [100]);
}

// --- a random walk ------------------------------------------------------------

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % n as u64).unwrap()
    }
}

/// A request on its way to the server; one behind another waits for it.
enum Request {
    Send(String),
    Mark(Ask),
    /// With when the person read.
    Read(i64, Option<watch::Receiver<()>>),
    /// With whether a reading or another mark crossed it.
    Unread(i64, Option<watch::Receiver<()>>, bool),
}

/// Marked unread: the last seen time is that of a message less one.
fn is_mark(sub: &Subscription) -> bool {
    seen_at(sub).unwrap() % 10 == 9
}

/// The room on the server, what the person has seen, and one phone.
struct Walk {
    rng: Rng,
    p: Phone,
    clock: i64,
    /// Others' messages, by time.
    others: Vec<i64>,
    ls: i64,
    unread: u64,
    alert: bool,
    /// What the person has seen: everything up to here.
    seen: i64,
    /// What came up to here may be read or not: a message went out while the
    /// room was read, as far as this phone knew.
    either: i64,
    /// From here on it may be unread again: a reading elsewhere came too late
    /// to be noticed.
    again: i64,
    /// The lowest last seen time of the marks since everything was settled.
    lowest_mark: i64,
    requests: Vec<Request>,
    /// Subscription events not delivered yet, with whether each is a reading of
    /// the person's.
    events: VecDeque<(Subscription, bool)>,
    /// Counts the server's changes of the subscription.
    updated: i64,
    /// Answers of sends not delivered yet.
    answers: VecDeque<(String, i64)>,
    marks: VecDeque<Answer>,
    /// The person read elsewhere and this phone could not know when it asked.
    unnoticed: bool,
    own: usize,
    /// Holds that ended before their request.
    holds: usize,
    log: Vec<String>,
}

impl Walk {
    fn new(seed: u64) -> Self {
        Self {
            rng: Rng(seed),
            p: Phone::new(),
            clock: 1_000,
            others: vec![],
            ls: 100,
            unread: 0,
            alert: false,
            seen: 100,
            either: 100,
            again: i64::MAX,
            lowest_mark: i64::MAX,
            requests: vec![],
            events: VecDeque::new(),
            updated: 1,
            answers: VecDeque::new(),
            marks: VecDeque::new(),
            unnoticed: false,
            own: 0,
            holds: 0,
            log: vec![],
        }
    }

    fn tick(&mut self) -> i64 {
        self.clock += 10;
        self.clock
    }

    fn event(&mut self, person: bool) {
        self.updated += 1;
        self.events.push_back((self.record(), person));
    }

    fn record(&self) -> Subscription {
        record(self.ls, self.alert, self.unread, self.updated)
    }

    fn read(&mut self, person: bool) {
        self.ls = self.tick();
        (self.alert, self.unread) = (false, 0);
        self.event(person);
    }

    fn mark(&mut self, first: i64) {
        if first < self.ls {
            (self.ls, self.alert, self.unread) = (first - 1, true, 1);
            self.event(false);
        }
    }

    fn first_after(&self, at: i64) -> Option<i64> {
        self.others.iter().copied().find(|t| *t > at)
    }

    fn step(&mut self) {
        match self.rng.below(16) {
            0 | 1 => {
                let at = self.tick();
                self.log.push(format!("other {at}"));
                self.others.push(at);
                (self.alert, self.unread) = (true, self.unread + 1);
                self.event(false);
            }
            2 | 3 => {
                self.own += 1;
                let id = format!("m{:04}", self.own);
                self.log.push(format!("write {id}"));
                self.p.write(&id);
            }
            4..=7 => self.serve(),
            8..=11 => self.deliver(),
            12 if self.rng.below(3) == 0 => {
                // Opened and seen to its end, as far as this phone has it.
                if self.p.sub().alert && self.events.is_empty() {
                    self.log.push("read here".into());
                    let before = self.p.ws.reading_here("a");
                    self.requests.push(Request::Read(self.clock, before));
                }
            }
            13 if self.rng.below(3) == 0 => {
                self.log.push("read elsewhere".into());
                // The two crossed if a "mark unread" is under way: either may
                // stand.
                let mut crossed = self.events.iter().any(|(s, _)| is_mark(s));
                for r in &mut self.requests {
                    if let Request::Unread(_, _, late) = r {
                        (*late, crossed) = (true, true);
                    }
                }
                self.read(true);
                if crossed {
                    self.either = self.clock;
                } else {
                    self.seen = self.clock;
                    self.again = self.lowest_mark;
                }
                let asked = |r: &Request| matches!(r, Request::Mark(_));
                self.unnoticed |= self.requests.iter().any(asked);
            }
            14 if self.rng.below(3) == 0 && !self.others.is_empty() => {
                let n = self.rng.below(self.others.len());
                let at = self.others[n];
                self.log.push(format!("mark unread {at}"));
                self.lowest_mark = self.lowest_mark.min(at - 1);
                let pending = |r: &Request| matches!(r, Request::Unread(..));
                let late = self.requests.iter().any(pending)
                    || self
                        .events
                        .iter()
                        .any(|(s, reading)| *reading || is_mark(s));
                let before = self.p.ws.marking_unread_here("a", Some(at));
                self.requests.push(Request::Unread(at, before, late));
            }
            15 if self.rng.below(3) == 0 && self.p.ws.holds_until().is_some() => {
                self.log.push("hold ends".into());
                let long = Instant::now() + HOLD + HOLD;
                self.p.ws.end_holds(long);
                self.holds += 1;
            }
            _ => {}
        }
        self.pass();
    }

    /// The server handles one of the requests, in any order.
    fn serve(&mut self) {
        let free = |end: &Option<watch::Receiver<()>>| {
            end.as_ref().is_none_or(|e| e.has_changed().is_err())
        };
        let ready: Vec<usize> = (self.requests.iter().enumerate())
            .filter(|(i, r)| match r {
                Request::Send(_) | Request::Mark(_) => true,
                // The room's own marks go one after another.
                Request::Read(_, end) | Request::Unread(_, end, _) => {
                    let own = |r: &Request| matches!(r, Request::Read(..) | Request::Unread(..));
                    free(end) && !self.requests[..*i].iter().any(own)
                }
            })
            .map(|(i, _)| i)
            .collect();
        if ready.is_empty() {
            return;
        }
        let i = ready[self.rng.below(ready.len())];
        match self.requests.remove(i) {
            Request::Send(id) => {
                let at = self.tick();
                self.log.push(format!("sent {id} {at}"));
                let kept = self.p.ws.unseen.rooms().any(|(_, g)| g.contains(&id));
                self.read(false);
                if !kept {
                    self.either = self.clock;
                }
                if self.rng.below(3) == 0 {
                    // The stream is faster than the answer.
                    self.p.ws.apply_message(msg(&id, "a", at, "me"));
                    self.p.q.sending.remove(&id);
                }
                self.answers.push_back((id, at));
            }
            Request::Mark(ask) => {
                let from = ask.ls.timestamp_millis();
                let first = self.others.iter().copied().find(|t| *t > from);
                let leaves = first.is_some_and(|first| ask.word.leaves(first - 1));
                self.log.push(format!("asked {from} {first:?} {leaves}"));
                let Some(first) = first.filter(|_| leaves) else {
                    self.marks.push_back(answer(ask, Marked::No));
                    return;
                };
                self.mark(first);
                if self.unnoticed {
                    self.again = self.again.min(first - 1);
                }
                let sub = self.record();
                self.marks
                    .push_back(answer(ask, Marked::Yes(Some(Box::new(sub)))));
            }
            Request::Read(at, _) if self.rng.below(4) == 0 => {
                self.log.push("read failed".into());
                // Seen all the same.
                self.either = self.either.max(at);
                self.p.ws.reading_failed("a");
            }
            Request::Read(..) => {
                self.log.push("read handled".into());
                self.read(true);
                self.seen = self.clock;
                // A mark from before may be told only after it.
                self.again = self.lowest_mark;
            }
            Request::Unread(at, _, late) => {
                let crossed = late || self.events.iter().any(|(s, _)| is_mark(s));
                self.log.push(format!("mark unread handled {at}"));
                self.mark(at);
                self.seen = self.seen.min(at - 1);
                self.either = self.either.min(at - 1);
                let reading = |(_, reading): &(Subscription, bool)| *reading;
                if crossed || self.events.iter().any(reading) {
                    // It crossed a reading or another mark: which came
                    // last is not known here before both are told.
                    self.either = self.clock;
                }
            }
        }
    }

    fn deliver(&mut self) {
        match self.rng.below(3) {
            0 | 1 => {
                if let Some((sub, _)) = self.events.pop_front() {
                    let ls = seen_at(&sub).unwrap();
                    self.log.push(format!("event {ls} {}", sub.alert));
                    self.p.ws.apply_subscription(Change::Updated, sub);
                }
            }
            _ => {
                if let Some((id, at)) = self.answers.pop_front() {
                    self.log.push(format!("answer {id}"));
                    self.p.sent(&id, at);
                } else if let Some(a) = self.marks.pop_front() {
                    self.log.push("marked".into());
                    self.p.ws.unseen_answered(a);
                }
            }
        }
    }

    fn pass(&mut self) {
        let unread = self.p.sub().alert;
        let marked = self.p.ws.unseen.marked.get("a") >= seen_at(self.p.sub()).as_ref();
        let (turns, asks) = self.p.pass();
        for id in turns {
            self.log.push(format!("turn {id}"));
            let kept = self.p.ws.unseen.rooms().any(|(_, g)| g.contains(&id));
            assert!(kept || !unread || marked, "{:?}", self.log);
            self.requests.push(Request::Send(id));
        }
        for ask in asks {
            self.log.push("ask".into());
            self.unnoticed |= self.events.iter().any(|(_, reading)| *reading);
            self.requests.push(Request::Mark(ask));
        }
    }

    /// Everything under way ends.
    fn settle(&mut self) {
        let mut quiet = false;
        for _ in 0..10_000 {
            quiet = self.requests.is_empty()
                && self.events.is_empty()
                && self.answers.is_empty()
                && self.marks.is_empty()
                && self.p.ws.outbox_items().next().is_none();
            if quiet {
                break;
            }
            self.serve();
            self.deliver();
            self.pass();
        }
        assert!(quiet, "{:?}", self.log);
        self.unnoticed = false;
        // Time passes.
        self.lowest_mark = i64::MAX;
        self.p.ws.unseen.unread.clear();
        self.p.ws.unseen.sent.clear();
        assert!(self.p.ws.unseen.rooms.is_empty(), "{:?}", self.log);
    }
}

/// Others write, own messages wait and go out, the person reads and marks here
/// and reads elsewhere, every answer and event at any time: in the end the
/// server and this device agree, and the room is unread exactly from the first
/// message that the person has not seen.
#[test]
fn a_random_walk_keeps_what_nobody_saw_unread() {
    let mut asked = 0;
    let mut starts = HashSet::new();
    let mut strict = 0;
    let mut holds = 0;
    for seed in 1..=400_u64 {
        let mut w = Walk::new(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        for _ in 0..12 {
            for _ in 0..30 {
                w.step();
            }
            w.settle();
            let log = &w.log;
            assert_eq!(w.p.shown(), (w.ls, w.alert, w.unread), "{seed}: {log:?}");
            if let Some(first) = w.first_after(w.seen.max(w.either)) {
                assert!(w.alert && w.ls < first, "{seed}: {first} lost: {log:?}");
            }
            if let Some(shown) = w.first_after(w.ls).filter(|_| w.alert) {
                assert!(
                    shown > w.seen.min(w.again),
                    "{seed}: {shown} unread again: {log:?}"
                );
            }
            starts.insert(w.alert);
            strict += usize::from(w.either <= w.seen && w.again > w.seen);
            asked += w.log.iter().filter(|l| *l == "ask").count();
            w.log.clear();
        }
        holds += w.holds;
    }
    assert!(holds > 400, "{holds}");
    assert!(asked > 1_000, "{asked}");
    assert!(strict > 1_000, "{strict} of 4800 leave no doubt");
    assert_eq!(starts.len(), 2);
}
