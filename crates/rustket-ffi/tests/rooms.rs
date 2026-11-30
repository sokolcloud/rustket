//! Open rooms (`Account.open_room` and the `Room` object): the first page and
//! the watch, live messages, paging, sending, reading, the end of a room and
//! authenticated assets, against the mock server of `support/mock_rc.rs` with
//! the rooms of `support/rooms.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;
use std::sync::mpsc::channel;

use rustket_ffi::{
    AccountPhase, Delivery, ErrorKind, FfiError, MessageBody, RoomClosedReason, SendAvailability,
    SignedOutReason,
};
use serde_json::json;
use support::account::*;
use support::mock_rc::{Gate, MockRc, Reply, TOKEN, UID, WAIT};
use support::proxied;
use support::rooms::*;

#[test]
fn open_room_loads_first_page_and_watches() {
    if proxied() {
        return;
    }
    let s = setup("open");
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    assert_eq!(room.rid(), MAIN);
    // Published before `open_room` returned.
    let first = room.snapshot();
    assert_eq!(first.rid, MAIN);
    assert_eq!(first.header.name, "main");
    assert_eq!(first.header.send, SendAvailability::Allowed);

    let t = obs.wait_timeline("the first page", first_page);
    assert_eq!(t.rows.len(), 50);
    assert_eq!(t.rows.last().unwrap().id, mid(MAIN, 119));
    assert_eq!(t.rows[0].id, mid(MAIN, 70));
    assert!(t.has_more_before);
    assert_eq!(t.history_error, None);
    assert_eq!(room.snapshot(), t);
    let page = s
        .mock
        .wait_request(|r| r.is("GET", "/api/v1/rooms.history"));
    assert_eq!(page.query_param("roomId").as_deref(), Some(MAIN));
    assert_eq!(page.query_param("count").as_deref(), Some("50"));
    assert_eq!(page.header("x-auth-token"), Some(TOKEN));
    // The room streams are subscribed.
    s.mock
        .wait_ddp(|_, f| f["msg"] == "sub" && f["params"][0] == format!("{MAIN}/deleteMessage"));
}

#[test]
fn open_room_refuses_unknown_room_and_signed_out() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    RoomsMock::install(&mock);
    let (_rk, account, _dirs) = account_on(&mock, "open-refused");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    rec.wait_state("signed out", |s| {
        matches!(s.phase, AccountPhase::SignedOut { .. })
    });
    let obs = RoomRec::new();
    assert_eq!(
        open(&account, MAIN, &obs).err(),
        Some(FfiError::NotSignedIn)
    );
    sign_in(&account, &rec);
    assert_eq!(
        open(&account, "r-nope", &obs).err(),
        Some(FfiError::UnknownRoom)
    );
    assert!(open(&account, MAIN, &obs).is_ok());
    assert!(
        mock.requests_to("GET", "/api/v1/rooms.history")
            .iter()
            .all(|r| r.query_param("roomId").as_deref() == Some(MAIN))
    );
}

#[test]
fn live_message_reaches_open_room() {
    if proxied() {
        return;
    }
    let s = setup("live");
    let obs = RoomRec::new();
    let _room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    push_message(
        &s.mock,
        live_message(MAIN, "m-live", T0 + 500_000, "live from bob"),
    );
    let t = obs.wait_timeline("the live message", |t| {
        t.rows.last().is_some_and(|r| r.id == "m-live")
    });
    let r = t.rows.last().unwrap();
    assert_eq!(r.author.user_id, BOB);
    assert!(!r.author.is_me);
    assert_eq!(r.delivery, Delivery::Sent);
    assert!(matches!(r.body, MessageBody::Rich { .. }));
    assert_eq!(t.rows.len(), 51);
}

#[test]
fn paging_until_start() {
    if proxied() {
        return;
    }
    let s = setup("paging");
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    // A held page shows as loading.
    let gate = Gate::new();
    *s.rooms.history_gate.lock().unwrap() = Some(gate.clone());
    let r = room.clone();
    let loading =
        std::thread::spawn(move || call("load_older", async move { r.load_older().await }));
    obs.wait_timeline("loading", |t| t.loading_before);
    // A second call while a page is loading answers at once.
    assert_eq!(older(&room), Ok(false));
    gate.open();
    assert_eq!(join_within(loading), Ok(true));
    // Answered after the page was published.
    // Each page repeats the oldest message of the one before (the server's
    // bound is inclusive): 49 new ones.
    let t = room.snapshot();
    assert_eq!(t.rows.len(), 99);
    assert!(t.has_more_before && !t.loading_before);
    assert_eq!(older(&room), Ok(true));
    let t = room.snapshot();
    assert_eq!(t.rows.len(), 120);
    assert_eq!(t.rows[0].id, mid(MAIN, 0));
    assert!(!t.has_more_before);
    assert_eq!(older(&room), Ok(false));
    assert_eq!(s.mock.requests_to("GET", "/api/v1/rooms.history").len(), 3);
    obs.wait_timeline("the start of the room", |t| {
        t.rows.len() == 120 && !t.has_more_before
    });
}

#[test]
fn hidden_thread_page_continues() {
    if proxied() {
        return;
    }
    let s = setup("threads");
    let obs = RoomRec::new();
    let room = open(&s.account, THREADS, &obs).unwrap();
    let t = obs.wait_timeline("the first page", first_page);
    assert_eq!(t.rows.len(), 50);
    // The next page holds thread replies only: the one after it follows
    // before `load_older` answers.
    assert_eq!(older(&room), Ok(true));
    let t = room.snapshot();
    assert_eq!(t.rows.len(), 60);
    assert_eq!(t.rows[0].id, mid(THREADS, 0));
    assert!(!t.has_more_before);
    assert_eq!(s.mock.requests_to("GET", "/api/v1/rooms.history").len(), 3);
}

#[test]
fn hidden_system_page_continues() {
    if proxied() {
        return;
    }
    let s = setup_with("joins", |m| {
        m.set_setting("Hide_System_Messages", json!(["uj"]));
    });
    let obs = RoomRec::new();
    let room = open(&s.account, JOINS, &obs).unwrap();
    let t = obs.wait_timeline("the first page", first_page);
    assert_eq!(t.rows.len(), 50);
    // The next page holds hidden joins only (and one repeated message): the
    // one after it follows before `load_older` answers.
    assert_eq!(older(&room), Ok(true));
    let t = room.snapshot();
    assert_eq!(t.rows.len(), 60);
    assert_eq!(t.rows[0].id, mid(JOINS, 0));
    assert!(!t.has_more_before);
    assert_eq!(s.mock.requests_to("GET", "/api/v1/rooms.history").len(), 3);
}

#[test]
fn history_failure_is_returned_and_shown_then_recovers() {
    if proxied() {
        return;
    }
    let s = setup("history-failure");
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    s.rooms
        .history_fail
        .store(1, std::sync::atomic::Ordering::SeqCst);
    let e = older(&room).unwrap_err();
    assert!(matches!(e, FfiError::Server { .. }), "{e:?}");
    let t = room.snapshot();
    let shown = t.history_error.clone().expect("the error is shown");
    assert_eq!(shown.kind, ErrorKind::Server);
    assert_eq!(t.rows.len(), 50);
    assert!(t.has_more_before);
    // Retried by calling again.
    assert_eq!(older(&room), Ok(true));
    let t = room.snapshot();
    assert_eq!(t.history_error, None);
    assert_eq!(t.rows.len(), 99);
}

#[test]
fn unread_divider_from_ls_at_open() {
    if proxied() {
        return;
    }
    let s = setup("divider");
    let obs = RoomRec::new();
    let _room = open(&s.account, MAIN, &obs).unwrap();
    // `ls` is message 118's time: 119 is the first unread.
    let t = obs.wait_timeline("the first page", first_page);
    assert_eq!(t.unread_divider_id, Some(mid(MAIN, 119)));
    // A read room has none.
    let quiet = RoomRec::new();
    let _q = open(&s.account, QUIET, &quiet).unwrap();
    let t = quiet.wait_timeline("the first page", first_page);
    assert_eq!(t.rows.len(), 3);
    assert_eq!(t.unread_divider_id, None);
}

#[test]
fn send_pending_then_sent_keeps_id() {
    if proxied() {
        return;
    }
    let s = setup("send");
    let obs = RoomRec::new();
    let room = open(&s.account, QUIET, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let gate = Gate::new();
    *s.rooms.send_gate.lock().unwrap() = Some(gate.clone());
    let id = send(&room, "  hello there \n").unwrap();
    // Published before the call answered.
    let t = room.snapshot();
    let r = row(&t, &id).expect("the pending row");
    assert_eq!(r.delivery, Delivery::Sending);
    assert!(r.author.is_me);
    let req = s
        .mock
        .wait_request(|r| r.is("POST", "/api/v1/chat.sendMessage"));
    assert_eq!(req.json()["message"]["_id"], id.as_str());
    assert_eq!(req.json()["message"]["msg"], "hello there");
    assert_eq!(req.json()["message"]["rid"], QUIET);
    gate.open();
    let t = obs.wait_timeline("sent", |t| is_sent(t, &id));
    assert_eq!(t.rows.iter().filter(|r| r.id == id).count(), 1);
    assert_eq!(t.rows.last().unwrap().id, id);
}

#[test]
fn send_failure_then_retry() {
    if proxied() {
        return;
    }
    let s = setup("send-retry");
    let obs = RoomRec::new();
    let room = open(&s.account, QUIET, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    s.rooms
        .send_fail
        .store(1, std::sync::atomic::Ordering::SeqCst);
    let id = send(&room, "try me").unwrap();
    let t = obs.wait_timeline("failed", |t| {
        row(t, &id).is_some_and(|r| matches!(r.delivery, Delivery::Failed { .. }))
    });
    let Delivery::Failed { error } = &row(&t, &id).unwrap().delivery else {
        unreachable!()
    };
    assert_eq!(error.kind, ErrorKind::Server);
    assert_eq!(retry(&room, &id), Ok(()));
    obs.wait_timeline("sent", |t| is_sent(t, &id));
    let sends = s.mock.requests_to("POST", "/api/v1/chat.sendMessage");
    assert_eq!(sends.len(), 2);
    assert!(
        sends
            .iter()
            .all(|r| r.json()["message"]["_id"] == id.as_str())
    );
    // A sent message is no longer waiting.
    assert!(matches!(
        retry(&room, &id),
        Err(FfiError::InvalidArgument { .. })
    ));
}

#[test]
fn discard_removes_a_failed_message() {
    if proxied() {
        return;
    }
    let s = setup("discard");
    let obs = RoomRec::new();
    let room = open(&s.account, QUIET, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    s.rooms
        .send_fail
        .store(1, std::sync::atomic::Ordering::SeqCst);
    let id = send(&room, "drop me").unwrap();
    obs.wait_timeline("failed", |t| {
        row(t, &id).is_some_and(|r| matches!(r.delivery, Delivery::Failed { .. }))
    });
    room.discard(id.clone());
    let t = obs.wait_timeline("discarded", |t| row(t, &id).is_none());
    assert_eq!(t.rows.len(), 3);
    assert!(matches!(
        retry(&room, &id),
        Err(FfiError::InvalidArgument { .. })
    ));
    // Unknown ids do nothing.
    room.discard("nope".into());
    assert!(matches!(
        retry(&room, "nope"),
        Err(FfiError::InvalidArgument { .. })
    ));
}

#[test]
fn send_refused_in_encrypted_room() {
    if proxied() {
        return;
    }
    let s = setup_with("encrypted", |m| m.set_setting("E2E_Enable", json!(true)));
    let obs = RoomRec::new();
    let room = open(&s.account, ENC, &obs).unwrap();
    assert_eq!(
        room.snapshot().header.send,
        SendAvailability::EncryptionRequired
    );
    assert_eq!(send(&room, "plain text"), Err(FfiError::EncryptionRequired));
    assert!(
        s.mock
            .requests_to("POST", "/api/v1/chat.sendMessage")
            .is_empty()
    );
}

#[test]
fn send_refused_when_too_long_or_empty() {
    if proxied() {
        return;
    }
    let s = setup_with("too-long", |m| {
        m.set_setting("Message_MaxAllowedSize", json!(10));
    });
    let obs = RoomRec::new();
    let room = open(&s.account, QUIET, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    assert!(matches!(
        send(&room, " \n\t "),
        Err(FfiError::InvalidArgument { .. })
    ));
    assert_eq!(
        send(&room, "eleven char"),
        Err(FfiError::MessageTooLong { max: 10 })
    );
    // UTF-16 units: six emoji are twelve.
    assert_eq!(
        send(&room, &"😀".repeat(6)),
        Err(FfiError::MessageTooLong { max: 10 })
    );
    let id = send(&room, &"😀".repeat(5)).unwrap();
    obs.wait_timeline("sent", |t| is_sent(t, &id));
    assert_eq!(
        s.mock.requests_to("POST", "/api/v1/chat.sendMessage").len(),
        1
    );
}

#[test]
fn send_refused_in_a_read_only_room() {
    if proxied() {
        return;
    }
    let s = setup("read-only");
    let obs = RoomRec::new();
    let room = open(&s.account, RO, &obs).unwrap();
    assert_eq!(room.snapshot().header.send, SendAvailability::ReadOnly);
    let e = send(&room, "hello").unwrap_err();
    assert!(
        matches!(&e, FfiError::InvalidArgument { reason } if reason.contains("read-only")),
        "{e:?}"
    );
    assert!(
        s.mock
            .requests_to("POST", "/api/v1/chat.sendMessage")
            .is_empty()
    );
}

#[test]
fn retry_refused_when_the_room_became_encrypted() {
    if proxied() {
        return;
    }
    let s = setup_with("retry-encrypted", |m| {
        m.set_setting("E2E_Enable", json!(true))
    });
    let obs = RoomRec::new();
    let room = open(&s.account, QUIET, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    s.rooms
        .send_fail
        .store(1, std::sync::atomic::Ordering::SeqCst);
    let id = send(&room, "plain once").unwrap();
    let failed = |t: &rustket_ffi::TimelineSnapshot| {
        row(t, &id).is_some_and(|r| matches!(r.delivery, Delivery::Failed { .. }))
    };
    obs.wait_timeline("failed", failed);
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/rooms-changed"),
        json!(["updated", room_event(QUIET, json!({"encrypted": true}))]),
    );
    obs.wait_timeline("encrypted", |t| {
        t.header.send == SendAvailability::EncryptionRequired
    });
    assert_eq!(retry(&room, &id), Err(FfiError::EncryptionRequired));
    assert!(failed(&room.snapshot()));
    assert_eq!(
        s.mock.requests_to("POST", "/api/v1/chat.sendMessage").len(),
        1
    );
}

#[test]
fn send_settles_after_the_room_is_closed() {
    if proxied() {
        return;
    }
    let s = setup("send-closed");
    // Sent while the room is closed.
    let obs = RoomRec::new();
    let room = open(&s.account, QUIET, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let gate = Gate::new();
    *s.rooms.send_gate.lock().unwrap() = Some(gate.clone());
    let sent_id = send(&room, "goes out").unwrap();
    s.mock
        .wait_request(|r| r.is("POST", "/api/v1/chat.sendMessage"));
    room.detach();
    drop(room);
    gate.open();
    // Failed while the room is closed.
    let obs = RoomRec::new();
    let room = open(&s.account, QUIET, &obs).unwrap();
    obs.wait_timeline("sent while closed", |t| is_sent(t, &sent_id));
    s.rooms
        .send_fail
        .store(1, std::sync::atomic::Ordering::SeqCst);
    let gate = Gate::new();
    *s.rooms.send_gate.lock().unwrap() = Some(gate.clone());
    let failed_id = send(&room, "fails").unwrap();
    s.mock.wait_request(|r| {
        r.is("POST", "/api/v1/chat.sendMessage") && r.json()["message"]["_id"] == failed_id.as_str()
    });
    drop(room);
    gate.open();
    let obs = RoomRec::new();
    let _room = open(&s.account, QUIET, &obs).unwrap();
    let t = obs.wait_timeline("failed while closed", |t| {
        row(t, &failed_id).is_some_and(|r| matches!(r.delivery, Delivery::Failed { .. }))
            && is_sent(t, &sent_id)
    });
    // The error of the request, not only the core's text.
    let Delivery::Failed { error } = &row(&t, &failed_id).unwrap().delivery else {
        unreachable!()
    };
    assert_eq!(error.kind, ErrorKind::Server);
    assert!(is_sent(&t, &sent_id));
}

#[test]
fn mark_read_one_in_flight_then_again() {
    if proxied() {
        return;
    }
    let s = setup("mark-read");
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let reads = || s.mock.requests_to("POST", "/api/v1/subscriptions.read");
    let gate = Gate::new();
    *s.rooms.read_gate.lock().unwrap() = Some(gate.clone());
    let r = room.clone();
    let first =
        std::thread::spawn(move || call("mark_read", async move { r.mark_read(false).await }));
    s.mock
        .wait_request(|r| r.is("POST", "/api/v1/subscriptions.read"));
    // Two more while the first is in flight; the third call only proves that
    // the actor has taken both (it answers after them).
    let r = room.clone();
    let (barrier_tx, barrier) = channel();
    let more = std::thread::spawn(move || {
        call("mark_read", async move {
            let barrier = async {
                let answer = r.retry_send("none".into()).await;
                barrier_tx.send(()).unwrap();
                answer
            };
            futures::join!(r.mark_read(true), r.mark_read(false), barrier)
        })
    });
    barrier.recv_timeout(WAIT).unwrap();
    assert_eq!(reads().len(), 1);
    assert_eq!(reads()[0].json(), json!({"rid": MAIN}));
    gate.open();
    assert_eq!(join_within(first), Ok(()));
    let (a, b, _) = join_within(more);
    assert_eq!((a, b), (Ok(()), Ok(())));
    // One more request for both, with the threads one of them asked for.
    let reads = reads();
    assert_eq!(reads.len(), 2);
    assert_eq!(reads[1].json(), json!({"rid": MAIN, "readThreads": true}));
}

#[test]
fn visible_room_is_marked_read_and_hidden_room_is_not() {
    if proxied() {
        return;
    }
    let s = setup("auto-read");
    let reads_of = |rid: &str| {
        s.mock
            .requests_to("POST", "/api/v1/subscriptions.read")
            .into_iter()
            .filter(|r| r.json()["rid"] == rid)
            .count()
    };
    let main_obs = RoomRec::new();
    let main = open(&s.account, MAIN, &main_obs).unwrap();
    let other_obs = RoomRec::new();
    let other = open(&s.account, OTHER, &other_obs).unwrap();
    other_obs.wait_timeline("the first page", first_page);
    // Shown: an unread room is marked read.
    main.set_visible(true);
    s.mock.wait_request(|r| {
        r.is("POST", "/api/v1/subscriptions.read") && r.json() == json!({"rid": MAIN})
    });
    // A live message in the hidden room marks nothing.
    push_message(&s.mock, live_message(OTHER, "m-other", T0 + 600_000, "hi"));
    other_obs.wait_timeline("the live message", |t| row(t, "m-other").is_some());
    // An explicit mark of the shown room goes after anything the live
    // message started.
    assert_eq!(mark_read(&main, false), Ok(()));
    assert_eq!(reads_of(OTHER), 0);
    // A live message in the shown room marks it again.
    let before = reads_of(MAIN);
    push_message(&s.mock, live_message(MAIN, "m-main", T0 + 600_000, "hi"));
    wait_until("the shown room marked again", || reads_of(MAIN) > before);
    // Shown at last, the hidden room is marked too.
    other.set_visible(true);
    wait_until("the other room marked", || reads_of(OTHER) == 1);
    // Hidden again: nothing more.
    other.set_visible(false);
    push_message(&s.mock, live_message(OTHER, "m-other2", T0 + 700_000, "hi"));
    other_obs.wait_timeline("the second live message", |t| row(t, "m-other2").is_some());
    assert_eq!(mark_read(&main, false), Ok(()));
    assert_eq!(reads_of(OTHER), 1);
}

#[test]
fn message_while_hidden_is_read_when_shown() {
    if proxied() {
        return;
    }
    let s = setup("read-on-show");
    let reads = || s.mock.requests_to("POST", "/api/v1/subscriptions.read");
    let obs = RoomRec::new();
    let room = open(&s.account, QUIET, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    // Shown while read, then hidden (the app went to the background).
    room.set_visible(true);
    room.set_visible(false);
    push_message(
        &s.mock,
        live_message(QUIET, "m-q", T0 + 500_000, "while away"),
    );
    let mut sub = sub_event(QUIET);
    sub["unread"] = json!(1);
    sub["alert"] = json!(true);
    sub["_updatedAt"] = json!({"$date": T0 + 500_001});
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", sub]),
    );
    obs.wait_timeline("the live message", |t| row(t, "m-q").is_some());
    s.rec.wait_list("the room unread", |l| {
        l.sections
            .iter()
            .flat_map(|s| &s.rooms)
            .any(|r| r.rid == QUIET && r.indicator.marked)
    });
    assert!(reads().is_empty());
    // Back on screen: the user sees the message, the room is marked once.
    room.set_visible(true);
    wait_until("the mark on show", || reads().len() == 1);
    assert_eq!(reads()[0].json(), json!({"rid": QUIET}));
    // An explicit mark goes after anything the automatic one started.
    assert_eq!(mark_read(&room, false), Ok(()));
    assert_eq!(reads().len(), 2);
}

/// A room marked unread elsewhere stays unread while it is on screen; a
/// second handle opened on it and shown marks it, as opening the room does.
#[test]
fn joining_handle_marks_what_its_opening_asked_for() {
    if proxied() {
        return;
    }
    let s = setup("read-joining");
    let reads = || s.mock.requests_to("POST", "/api/v1/subscriptions.read");
    let first = RoomRec::new();
    let one = open(&s.account, QUIET, &first).unwrap();
    first.wait_timeline("the first page", first_page);
    one.set_visible(true);
    // Marked unread on another device: no new message, only the counter.
    let mut sub = sub_event(QUIET);
    sub["unread"] = json!(1);
    sub["alert"] = json!(true);
    sub["_updatedAt"] = json!({"$date": T0 + 500_001});
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", sub]),
    );
    s.rec.wait_list("the room unread", |l| {
        l.sections
            .iter()
            .flat_map(|s| &s.rooms)
            .any(|r| r.rid == QUIET && r.indicator.marked)
    });
    assert!(reads().is_empty());
    let second = RoomRec::new();
    let two = open(&s.account, QUIET, &second).unwrap();
    second.wait_timeline("the first page", first_page);
    assert!(reads().is_empty());
    two.set_visible(true);
    wait_until("the mark of the second handle", || reads().len() == 1);
    // Showing either handle again asks for nothing more.
    one.set_visible(true);
    two.set_visible(false);
    two.set_visible(true);
    assert_eq!(mark_read(&one, false), Ok(()));
    assert_eq!(reads().len(), 2);
}

#[test]
fn failed_auto_read_is_retried_after_reconnect() {
    if proxied() {
        return;
    }
    let logs = logs();
    let s = setup("read-retry");
    let sid = s.account.server_id();
    let reads = || s.mock.requests_to("POST", "/api/v1/subscriptions.read");
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    s.rooms
        .read_fail
        .store(1, std::sync::atomic::Ordering::SeqCst);
    room.set_visible(true);
    wait_log(&logs, &sid, "subscriptions.read failed");
    assert_eq!(reads().len(), 1);
    // The network comes back: the mark is sent again.
    let conns = s.mock.ddp_connections();
    s.mock.kill();
    wait_until("a new connection", || s.mock.ddp_connections() > conns);
    wait_until("the mark again", || reads().len() >= 2);
    assert!(reads().iter().all(|r| r.json() == json!({"rid": MAIN})));
}

#[test]
fn read_result_of_a_closed_room_settles_nothing_after_reopening() {
    if proxied() {
        return;
    }
    let logs = logs();
    let s = setup("read-reopen");
    let sid = s.account.server_id();
    let reads = || s.mock.requests_to("POST", "/api/v1/subscriptions.read");
    // Mark A of the first handle: held, then failing.
    let first_gate = Gate::new();
    *s.rooms.read_gate.lock().unwrap() = Some(first_gate.clone());
    s.rooms
        .read_fail
        .store(1, std::sync::atomic::Ordering::SeqCst);
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    room.set_visible(true);
    wait_until("mark A", || reads().len() == 1);
    room.detach();
    drop(room);
    // Reopened: mark B of the new handle, held.
    let second_gate = Gate::new();
    *s.rooms.read_gate.lock().unwrap() = Some(second_gate.clone());
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    room.set_visible(true);
    wait_until("mark B", || reads().len() == 2);
    // An explicit mark waits behind B.
    let r = room.clone();
    let (barrier_tx, barrier) = channel();
    let explicit = std::thread::spawn(move || {
        call("mark_read", async move {
            let barrier = async {
                let answer = r.retry_send("none".into()).await;
                barrier_tx.send(()).unwrap();
                answer
            };
            futures::join!(r.mark_read(true), barrier).0
        })
    });
    barrier.recv_timeout(WAIT).unwrap();
    // A fails: B is still in flight, nothing more is sent.
    first_gate.open();
    wait_log(&logs, &sid, "subscriptions.read failed");
    assert_eq!(reads().len(), 2);
    assert!(!explicit.is_finished());
    second_gate.open();
    assert_eq!(join_within(explicit), Ok(()));
    let reads = reads();
    assert_eq!(reads.len(), 3);
    assert_eq!(reads[2].json(), json!({"rid": MAIN, "readThreads": true}));
}

#[test]
fn detach_after_the_room_ended_stops_a_queued_on_closed() {
    if proxied() {
        return;
    }
    let s = setup("detach-queued");
    let quiet_obs = RoomRec::new();
    let quiet = open(&s.account, QUIET, &quiet_obs).unwrap();
    quiet_obs.wait_timeline("the first page", first_page);
    // The callback thread blocks in the first timeline of another room.
    let main_obs = RoomRec::new();
    let (entered_tx, entered) = channel();
    let (release, release_rx) = channel();
    *main_obs.gate.lock().unwrap() = Some((entered_tx, release_rx));
    let _main = open(&s.account, MAIN, &main_obs).unwrap();
    entered.recv_timeout(WAIT).unwrap();
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["removed", sub_event(QUIET)]),
    );
    // The actor ended the handle: its `on_closed` waits behind the blocked
    // callback.
    wait_until("the room ended", || {
        older(&quiet) == Err(FfiError::UnknownRoom)
    });
    quiet.detach();
    release.send(()).unwrap();
    // A later callback on the same thread: the queued `on_closed` ran first.
    push_message(&s.mock, live_message(MAIN, "m-after", T0 + 500_000, "x"));
    main_obs.wait_timeline("a later timeline", |t| row(t, "m-after").is_some());
    assert!(quiet_obs.closed().is_empty());
}

#[test]
fn room_gone_notifies_observer() {
    if proxied() {
        return;
    }
    let s = setup("gone");
    let obs = RoomRec::new();
    let room = open(&s.account, QUIET, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["removed", sub_event(QUIET)]),
    );
    obs.wait("on_closed", |s| s.closed.first().copied());
    assert_eq!(obs.closed(), [RoomClosedReason::Gone]);
    assert_eq!(older(&room), Err(FfiError::UnknownRoom));
    assert_eq!(send(&room, "hello"), Err(FfiError::UnknownRoom));
    // The room is gone from the account too.
    assert_eq!(
        open(&s.account, QUIET, &RoomRec::new()).err(),
        Some(FfiError::UnknownRoom)
    );
    room.detach();
    assert_eq!(obs.closed(), [RoomClosedReason::Gone]);
}

#[test]
fn sign_out_closes_open_rooms() {
    if proxied() {
        return;
    }
    let s = setup("signed-out");
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    // The server ends the session: the resume is refused.
    s.mock.accept_token(false);
    s.mock.kill();
    s.rec
        .wait_state("signed out", signed_out(SignedOutReason::SessionExpired));
    obs.wait("on_closed", |s| s.closed.first().copied());
    assert_eq!(obs.closed(), [RoomClosedReason::SignedOut]);
    assert_eq!(older(&room), Err(FfiError::UnknownRoom));
    // Signing in again opens no old room and calls nothing more.
    s.mock.accept_token(true);
    sign_in(&s.account, &s.rec);
    assert_eq!(older(&room), Err(FfiError::UnknownRoom));
    let other = RoomRec::new();
    let _again = open(&s.account, MAIN, &other).unwrap();
    other.wait_timeline("the first page", first_page);
    drop(room);
    assert_eq!(obs.closed(), [RoomClosedReason::SignedOut]);
}

#[test]
fn closing_room_releases_watch() {
    if proxied() {
        return;
    }
    let s = setup("unwatch");
    for by_drop in [false, true] {
        let obs = RoomRec::new();
        let before = room_subs(&s.mock, QUIET).len();
        let room = open(&s.account, QUIET, &obs).unwrap();
        obs.wait_timeline("the first page", first_page);
        let streams = rocketchat::session::room_subscriptions(QUIET, false).len();
        wait_until("the room streams", || {
            room_subs(&s.mock, QUIET).len() >= before + streams
        });
        let subs: Vec<String> = room_subs(&s.mock, QUIET)[before..].to_vec();
        if by_drop {
            drop(room);
        } else {
            room.detach();
            room.detach();
        }
        wait_until("the room streams end", || {
            subs.iter().all(|id| unsubscribed(&s.mock, id))
        });
        assert!(obs.closed().is_empty());
    }
}

#[test]
fn two_handles_share_one_room() {
    if proxied() {
        return;
    }
    let s = setup("two-handles");
    let (a_obs, b_obs) = (RoomRec::new(), RoomRec::new());
    let a = open(&s.account, MAIN, &a_obs).unwrap();
    a_obs.wait_timeline("the first page", first_page);
    let b = open(&s.account, MAIN, &b_obs).unwrap();
    // The second handle gets the room as it is.
    assert_eq!(b.snapshot().rows.len(), 50);
    b_obs.wait_timeline("the first page", first_page);
    let deletes = |mock: &MockRc| {
        mock.ddp_frames()
            .into_iter()
            .filter(|(_, f)| f["msg"] == "sub" && f["params"][0] == format!("{MAIN}/deleteMessage"))
            .count()
    };
    s.mock
        .wait_ddp(|_, f| f["msg"] == "sub" && f["params"][0] == format!("{MAIN}/deleteMessage"));
    push_message(&s.mock, live_message(MAIN, "m-both", T0 + 500_000, "both"));
    a_obs.wait_timeline("live in a", |t| row(t, "m-both").is_some());
    b_obs.wait_timeline("live in b", |t| row(t, "m-both").is_some());
    assert_eq!(deletes(&s.mock), 1);
    assert_eq!(s.mock.requests_to("GET", "/api/v1/rooms.history").len(), 1);
    let subs = room_subs(&s.mock, MAIN);
    // One handle closes: the other keeps the room.
    a.detach();
    push_message(&s.mock, live_message(MAIN, "m-b", T0 + 600_000, "b"));
    b_obs.wait_timeline("live in b alone", |t| row(t, "m-b").is_some());
    assert!(subs.iter().all(|id| !unsubscribed(&s.mock, id)));
    assert!(a_obs.timelines() > 0);
    b.detach();
    wait_until("the room streams end", || {
        subs.iter().all(|id| unsubscribed(&s.mock, id))
    });
}

#[test]
fn reconnect_rewatches_and_reloads_open_rooms() {
    if proxied() {
        return;
    }
    let s = setup("rewatch");
    s.rooms
        .history_fail
        .store(1, std::sync::atomic::Ordering::SeqCst);
    let obs = RoomRec::new();
    let _room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the failed first page", |t| t.history_error.is_some());
    let (conn, _) = s
        .mock
        .wait_ddp(|_, f| f["msg"] == "sub" && f["params"][0] == format!("{MAIN}/deleteMessage"));
    s.mock.kill();
    // Back online: the room streams again on the new connection, and the
    // first page.
    s.mock.wait_ddp(|i, f| {
        i > conn && f["msg"] == "sub" && f["params"][0] == format!("{MAIN}/deleteMessage")
    });
    let t = obs.wait_timeline("the first page", |t| {
        t.history_error.is_none() && t.rows.len() == 50
    });
    assert!(t.has_more_before);
}

#[test]
fn hidden_system_types_filtered() {
    if proxied() {
        return;
    }
    let s = setup_with("system", |m| {
        m.set_setting("Hide_System_Messages", json!(["uj"]));
    });
    let obs = RoomRec::new();
    let _room = open(&s.account, SYS, &obs).unwrap();
    let t = obs.wait_timeline("the first page", first_page);
    // `uj` is hidden by the server, `au` by the room, `command` always.
    let ids: Vec<&str> = t.rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, [mid(SYS, 0), mid(SYS, 3)]);
    assert!(matches!(t.rows[1].body, MessageBody::System { .. }));
}

#[test]
fn slow_observer_gets_latest_timeline_only() {
    if proxied() {
        return;
    }
    let s = setup("slow-room");
    let obs = RoomRec::new();
    let (entered_tx, entered) = channel();
    let (release, release_rx) = channel();
    *obs.gate.lock().unwrap() = Some((entered_tx, release_rx));
    let room = open(&s.account, MAIN, &obs).unwrap();
    // The observer is inside its first callback now.
    entered.recv_timeout(WAIT).unwrap();
    for i in 0..20 {
        push_message(
            &s.mock,
            live_message(MAIN, &format!("m-slow-{i}"), T0 + 500_000 + i, "slow"),
        );
    }
    wait_until("every live message", || {
        let t = room.snapshot();
        !t.loading_before && row(&t, "m-slow-19").is_some()
    });
    release.send(()).unwrap();
    let latest = room.snapshot();
    obs.wait_timeline("the latest", |t| *t == latest);
    assert_eq!(obs.timelines(), 2);
}

#[test]
fn failing_observer_does_not_stop_the_room() {
    if proxied() {
        return;
    }
    let s = setup("failing-room");
    let obs = RoomRec::failing();
    let room = open(&s.account, QUIET, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    push_message(&s.mock, live_message(QUIET, "m-f", T0 + 500_000, "f"));
    obs.wait_timeline("the live message", |t| row(t, "m-f").is_some());
    let id = send(&room, "still works").unwrap();
    obs.wait_timeline("sent", |t| is_sent(t, &id));
}

// --- assets -------------------------------------------------------------------

fn fetch(account: &Arc<rustket_ffi::Account>, url: String) -> Result<rustket_ffi::Asset, FfiError> {
    let a = account.clone();
    call("fetch_asset", async move { a.fetch_asset(url).await })
}

#[test]
fn fetch_asset_downloads_with_credentials() {
    if proxied() {
        return;
    }
    let s = setup("asset");
    s.mock.route(
        "GET",
        "/avatar/bob",
        Reply::raw(200, "image/png", "PNG-BYTES"),
    );
    let asset = fetch(&s.account, format!("{}/avatar/bob?etag=1", s.mock.url())).unwrap();
    assert_eq!(asset.bytes, b"PNG-BYTES");
    assert_eq!(asset.content_type.as_deref(), Some("image/png"));
    let req = s.mock.wait_request(|r| r.is("GET", "/avatar/bob"));
    assert_eq!(req.header("x-user-id"), Some(UID));
    assert_eq!(req.header("x-auth-token"), Some(TOKEN));
    assert_eq!(req.query, "etag=1");
    assert!(!format!("{asset:?}").contains("PNG"));
    // A missing file.
    let e = fetch(&s.account, format!("{}/avatar/nobody", s.mock.url())).unwrap_err();
    assert!(matches!(e, FfiError::Server { .. }), "{e:?}");
}

#[test]
fn fetch_asset_refuses_other_urls() {
    if proxied() {
        return;
    }
    let s = setup("asset-refused");
    let secret = "rc_token=secret-in-url";
    let me = s.mock.requests_to("GET", "/api/v1/me").len();
    for url in [
        format!("{}/api/v1/me?{secret}", s.mock.url()),
        format!("http://example.com/avatar/bob?{secret}"),
        format!("/avatar/bob?{secret}"),
        format!("http://user:pw@127.0.0.1:{}/avatar/bob", s.mock.port()),
        "not a url".to_owned(),
    ] {
        let e = fetch(&s.account, url.clone()).unwrap_err();
        assert!(
            matches!(e, FfiError::InvalidArgument { .. }),
            "{url}: {e:?}"
        );
        let text = format!("{e} {e:?}");
        assert!(
            !text.contains("secret") && !text.contains("127.0.0.1"),
            "{text}"
        );
    }
    assert_eq!(s.mock.requests_to("GET", "/api/v1/me").len(), me);
    // Signed out.
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "asset-signed-out");
    let url = format!("{}/avatar/bob", mock.url());
    assert_eq!(fetch(&account, url), Err(FfiError::NotSignedIn));
}

#[test]
fn fetch_asset_strips_credential_parameters() {
    if proxied() {
        return;
    }
    let s = setup("asset-strip");
    s.mock.route(
        "GET",
        "/file-upload/f1/a.png",
        Reply::raw(200, "image/png", "A"),
    );
    let url = format!(
        "{}/file-upload/f1/a.png?rc_uid=evil&w=1&rc_token=evil-token&rc_rid=r&rc_room_type=c",
        s.mock.url()
    );
    assert_eq!(fetch(&s.account, url).unwrap().bytes, b"A");
    let req = s
        .mock
        .wait_request(|r| r.is("GET", "/file-upload/f1/a.png"));
    assert_eq!(req.query, "w=1");
    assert_eq!(req.header("x-user-id"), Some(UID));
    assert_eq!(req.header("x-auth-token"), Some(TOKEN));
    let cookie = req.header("cookie").unwrap_or_default();
    assert!(!cookie.contains("evil"), "{cookie}");
}

#[test]
fn fetch_asset_refuses_oversized_bodies() {
    if proxied() {
        return;
    }
    let s = setup("asset-large");
    let limit = 8 * 1024 * 1024;
    s.mock.route(
        "GET",
        "/file-upload/big.bin",
        Reply::raw(200, "application/octet-stream", "a".repeat(limit + 1)),
    );
    s.mock.route(
        "GET",
        "/file-upload/fits.bin",
        Reply::raw(200, "application/octet-stream", "a".repeat(limit)),
    );
    // Without `content-length`: the body ends when the connection closes.
    s.mock.route(
        "GET",
        "/file-upload/big-unsized.bin",
        Reply::raw(200, "application/octet-stream", "a".repeat(limit + 1)).without_length(),
    );
    s.mock.route(
        "GET",
        "/file-upload/fits-unsized.bin",
        Reply::raw(200, "application/octet-stream", "a".repeat(limit)).without_length(),
    );
    for (big, fits) in [
        ("big.bin", "fits.bin"),
        ("big-unsized.bin", "fits-unsized.bin"),
    ] {
        let e = fetch(&s.account, format!("{}/file-upload/{big}", s.mock.url())).unwrap_err();
        assert!(matches!(e, FfiError::Unsupported { .. }), "{big}: {e:?}");
        let asset = fetch(&s.account, format!("{}/file-upload/{fits}", s.mock.url())).unwrap();
        assert_eq!(asset.bytes.len(), limit, "{fits}");
    }
}

// --- logs -----------------------------------------------------------------------

#[test]
fn no_message_body_or_token_in_logs() {
    if proxied() {
        return;
    }
    let logs = logs();
    let s = setup("room-logs");
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    const LIVE: &str = "live-body-5c1e";
    const SENT: &str = "sent-body-77ad";
    const FAILED: &str = "failed-body-91b0";
    push_message(&s.mock, live_message(MAIN, "m-log", T0 + 500_000, LIVE));
    obs.wait_timeline("the live message", |t| row(t, "m-log").is_some());
    let id = send(&room, SENT).unwrap();
    obs.wait_timeline("sent", |t| is_sent(t, &id));
    s.rooms
        .send_fail
        .store(1, std::sync::atomic::Ordering::SeqCst);
    let failed = send(&room, FAILED).unwrap();
    let t = obs.wait_timeline("failed", |t| {
        row(t, &failed).is_some_and(|r| matches!(r.delivery, Delivery::Failed { .. }))
    });
    s.rooms
        .history_fail
        .store(1, std::sync::atomic::Ordering::SeqCst);
    let _ = older(&room);
    wait_log(&logs, &s.account.server_id(), "sending a message failed");
    assert!(row(&t, &failed).is_some());
    let outputs = logs.0.lock().unwrap().clone();
    assert!(!outputs.is_empty());
    for out in &outputs {
        for secret in [LIVE, SENT, FAILED, TOKEN] {
            assert!(!out.contains(secret), "{secret} in {out}");
        }
    }
}
