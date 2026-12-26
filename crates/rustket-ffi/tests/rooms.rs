//! Open rooms (`Account.open_room` and the `Room` object): the first page and
//! the watch, live messages, paging, sending (and what a failed send may have
//! done), reading, the end of a room and
//! authenticated assets, against the mock server of `support/mock_rc.rs` with
//! the rooms of `support/rooms.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;
use std::sync::mpsc::channel;

use rustket_ffi::{
    AccountPhase, Connection, Delivery, ErrorInfo, ErrorKind, FfiError, MessageBody, Refusal, Room,
    RoomClosedReason, SendAvailability, SignedOutReason,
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

/// The groups follow a page above and the server's period, each published
/// with new revisions for the rows that changed and no other.
#[test]
fn groups_follow_pages_and_the_grouping_period() {
    if proxied() {
        return;
    }
    let s = setup("groups");
    // All of one author, a second apart; the last one a minute after the
    // one before it.
    s.rooms
        .history
        .lock()
        .unwrap()
        .get_mut(MAIN)
        .unwrap()
        .push((
            T0 + 179_000,
            message(MAIN, "m-late", T0 + 179_000, (BOB, "bob"), "late"),
        ));
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    let first = obs.wait_timeline("the first page", first_page);
    let oldest = first.rows[0].id.clone();
    assert!(!first.rows[0].follows_previous);
    assert!(first.rows[1..].iter().all(|r| r.follows_previous));

    assert_eq!(older(&room), Ok(true));
    let paged = room.snapshot();
    assert!(paged.rows.len() > first.rows.len());
    assert!(!paged.rows[0].follows_previous);
    assert!(paged.rows[1..].iter().all(|r| r.follows_previous));
    for r in &first.rows {
        let now = row(&paged, &r.id).unwrap();
        assert_eq!(now.revision != r.revision, r.id == oldest, "{}", r.id);
    }

    s.mock.stream(
        "stream-notify-all",
        "public-settings-changed",
        json!(["updated", {"_id": "Message_GroupingPeriod", "value": 60}]),
    );
    let short = obs.wait_timeline("the shorter period", |t| {
        row(t, "m-late").is_some_and(|r| !r.follows_previous)
    });
    for r in &paged.rows {
        let now = row(&short, &r.id).unwrap();
        assert_eq!(now.revision != r.revision, r.id == "m-late", "{}", r.id);
    }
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

/// A first page of hidden messages only: the next one follows by itself,
/// also when a message that came meanwhile is shown already.
#[test]
fn hidden_first_page_continues_under_a_live_message() {
    if proxied() {
        return;
    }
    let s = setup_with("joins-first", |m| {
        m.set_setting("Hide_System_Messages", json!(["uj"]));
    });
    {
        let mut h = s.rooms.history.lock().unwrap();
        let rows = h.get_mut(JOINS).unwrap();
        for j in 0..50 {
            let ts = T0 + 500_000 + j as i64;
            let mut m = message(JOINS, &format!("late-{j}"), ts, (BOB, "bob"), "bob");
            m["t"] = json!("uj");
            rows.push((ts, m));
        }
    }
    let gate = Gate::new();
    *s.rooms.history_gate.lock().unwrap() = Some(gate.clone());
    let obs = RoomRec::new();
    let _room = open(&s.account, JOINS, &obs).unwrap();
    push_message(
        &s.mock,
        message(JOINS, "live", T0 + 600_000, (BOB, "bob"), "live"),
    );
    obs.wait_timeline("the live message", |t| row(t, "live").is_some());
    gate.open();
    let t = obs.wait_timeline("a page that shows something", |t| t.rows.len() > 1);
    assert!(t.first_page_loaded);
    assert_eq!(s.mock.requests_to("GET", "/api/v1/rooms.history").len(), 2);
}

/// A room is loaded again and its page is refused: the old rows stay, a
/// live message under them, and the page is asked again until it arrives. A
/// lost connection ends that; the next one asks.
#[test]
fn a_refused_page_of_a_reload_is_asked_again() {
    use std::sync::atomic::Ordering;
    if proxied() {
        return;
    }
    let s = setup("reload-refused");
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let pages = || s.mock.requests_to("GET", "/api/v1/rooms.history").len();
    let import = || {
        s.mock.stream(
            "stream-notify-room",
            &format!("{MAIN}/messagesImported"),
            json!([]),
        );
    };
    s.mock
        .wait_ddp(|_, f| f["msg"] == "sub" && f["params"][0] == format!("{MAIN}/messagesImported"));
    s.rooms.history_fail.store(2, Ordering::SeqCst);
    import();
    obs.wait_timeline("the refusal", |t| t.saved_rows && t.history_error.is_some());
    let now = rocketchat::RcDate::now().timestamp_millis();
    push_message(&s.mock, message(MAIN, "live", now, (BOB, "bob"), "live"));
    let kept = obs.wait_timeline("the live message", |t| row(t, "live").is_some());
    assert!(
        kept.saved_rows && kept.rows.len() == 51,
        "{}",
        kept.rows.len()
    );
    wait_until("the second try", || pages() >= 3);
    wait_until("the page", || room.snapshot().first_page_loaded);
    let t = room.snapshot();
    assert!(!t.saved_rows && t.history_error.is_none());
    assert_eq!(pages(), 4);

    s.rooms.history_fail.store(1, Ordering::SeqCst);
    import();
    wait_until("the refusal", || {
        let t = room.snapshot();
        pages() == 5 && t.saved_rows && t.history_error.is_some()
    });
    // Whatever else is asked until the connection is known to be lost.
    s.rooms.history_fail.store(1_000, Ordering::SeqCst);
    let from = s.rec.seen.lock().unwrap().states.len();
    s.mock.refuse_websocket(true);
    s.mock.kill();
    s.rec.wait("the session down", |st| {
        st.states[from..]
            .iter()
            .find(|x| x.connection != Connection::Online)
            .cloned()
    });
    wait_until("no page on its way", || !room.snapshot().loading_before);
    let asked = pages();
    // Longer than the wait for the first try.
    std::thread::sleep(std::time::Duration::from_millis(2500));
    assert_eq!(pages(), asked, "asked without a connection");
    s.rooms.history_fail.store(0, Ordering::SeqCst);
    s.mock.refuse_websocket(false);
    s.account.reconnect();
    wait_until("the page", || {
        let t = room.snapshot();
        t.first_page_loaded && !t.saved_rows
    });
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
    assert!(matches!(
        room.snapshot().header.send,
        SendAvailability::EncryptionRequired { .. }
    ));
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

/// Past 1 MiB of UTF-8 a send is refused even where the server allows more
/// characters (the text would come back cut and could not be edited),
/// named as the client's limit of 349,525 units; exactly 1 MiB goes out.
#[test]
fn send_refused_past_one_mib_of_text() {
    if proxied() {
        return;
    }
    let s = setup_with("too-many-bytes", |m| {
        m.set_setting("Message_MaxAllowedSize", json!(2_000_000));
    });
    let obs = RoomRec::new();
    let room = open(&s.account, QUIET, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let mib = 1 << 20;
    assert_eq!(
        send(&room, &"x".repeat(mib + 1)),
        Err(FfiError::MessageTooLong { max: 349_525 })
    );
    assert!(
        room.snapshot()
            .rows
            .iter()
            .all(|r| r.delivery == Delivery::Sent)
    );
    assert!(
        s.mock
            .requests_to("POST", "/api/v1/chat.sendMessage")
            .is_empty()
    );
    let id = send(&room, &"x".repeat(mib)).unwrap();
    obs.wait_timeline("sent", |t| is_sent(t, &id));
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
    assert_eq!(
        send(&room, "hello"),
        Err(FfiError::Refused {
            refusal: rustket_ffi::Refusal::RoomNotWritable
        })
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
        matches!(t.header.send, SendAvailability::EncryptionRequired { .. })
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

/// The answers of `chat.sendMessage` in order; when none is left the server
/// answers as Rocket.Chat 8.9.1 does (`live_same_id_twice` of the protocol
/// crate): a new message is stored, an id that is stored already is a 400
/// without a code.
type Script = Arc<std::sync::Mutex<std::collections::VecDeque<End>>>;

/// How an attempt ends.
enum End {
    /// Stored, and the answer lost.
    Lost,
    /// This answer; nothing stored.
    Not(Reply),
}

const SEND: &str = "/api/v1/chat.sendMessage";
const LOOK: &str = "/api/v1/chat.getMessage";

/// A user's room with the first page there, a scripted `chat.sendMessage`,
/// and `chat.getMessage` over what is stored.
struct Sends {
    s: Setup,
    script: Script,
    obs: Arc<RoomRec>,
    room: Arc<Room>,
}

fn stored(rooms: &RoomsMock, id: &str) -> Option<serde_json::Value> {
    let history = rooms.history.lock().unwrap();
    history
        .values()
        .flatten()
        .find(|(_, m)| m["_id"] == id)
        .map(|(_, m)| m.clone())
}

fn sends(name: &str) -> Sends {
    sends_in(name, QUIET)
}

fn sends_in(name: &str, rid: &str) -> Sends {
    let s = setup(name);
    let script = Script::default();
    let (rooms, next) = (s.rooms.clone(), script.clone());
    s.mock.route_fn("POST", SEND, move |r| {
        let end = next.lock().unwrap().pop_front();
        if let Some(End::Not(reply)) = end {
            return reply;
        }
        let m = r.json()["message"].clone();
        let id = m["_id"].as_str().unwrap();
        let reply = if stored(&rooms, id).is_some() {
            already_stored()
        } else {
            rooms.send_reply(r)
        };
        match end {
            Some(End::Lost) => Reply::cut(),
            _ => reply,
        }
    });
    let rooms = s.rooms.clone();
    s.mock.route_fn("GET", LOOK, move |r| {
        match stored(&rooms, &r.query_param("msgId").unwrap()) {
            Some(m) => Reply::json(200, json!({"message": m, "success": true})),
            None => no_such_message(),
        }
    });
    let obs = RoomRec::new();
    let room = open(&s.account, rid, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    Sends {
        s,
        script,
        obs,
        room,
    }
}

fn already_stored() -> Reply {
    Reply::json(
        400,
        json!({
            "success": false,
            "error": "Cannot read properties of undefined (reading 'starred')",
        }),
    )
}

fn no_such_message() -> Reply {
    Reply::json(400, json!({"success": false}))
}

const LIMITED: ErrorKind = ErrorKind::RateLimited {
    retry_after_ms: None,
};
/// The server's answer to an id that is stored already.
const REFUSED: ErrorKind = ErrorKind::Refused {
    refusal: Refusal::Other,
};

/// The error's kind, a rate limit without its time.
fn kind(error: &ErrorInfo) -> ErrorKind {
    match &error.kind {
        ErrorKind::RateLimited { .. } => LIMITED,
        kind => kind.clone(),
    }
}

/// `(kind, maybe_sent)` of a failed row.
fn failure(t: &rustket_ffi::TimelineSnapshot, id: &str) -> Option<(ErrorKind, bool)> {
    let r = row(t, id)?;
    match &r.delivery {
        Delivery::Failed { error } => Some((kind(error), r.maybe_sent)),
        _ => {
            assert!(!r.maybe_sent, "maybe_sent beside {:?}", r.delivery);
            None
        }
    }
}

impl Sends {
    fn then(&self, end: End) {
        self.script.lock().unwrap().push_back(end);
    }

    /// The row has failed since the last call of `send` or `retry`.
    fn failed(&self, what: &str, id: &str) -> (ErrorKind, bool) {
        let deadline = std::time::Instant::now() + WAIT;
        loop {
            if let Some(f) = failure(&self.room.snapshot(), id) {
                return f;
            }
            assert!(std::time::Instant::now() < deadline, "{what}: not failed");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// A message the server stored and whose answer was lost.
    fn lost(&self, text: &str) -> String {
        self.then(End::Lost);
        let id = send(&self.room, text).unwrap();
        assert_eq!(self.failed(text, &id), (ErrorKind::Network, true));
        id
    }

    fn count(&self, method: &str, path: &str) -> usize {
        self.s.mock.requests_to(method, path).len()
    }

    fn attempts(&self, id: &str) -> usize {
        let all = self.s.mock.requests_to("POST", SEND);
        all.iter()
            .filter(|r| r.json()["message"]["_id"] == id)
            .count()
    }

    fn sent_once(&self, id: &str) {
        let t = self.obs.wait_timeline("sent", |t| is_sent(t, id));
        assert_eq!(t.rows.iter().filter(|r| r.id == id).count(), 1);
        assert!(!row(&t, id).unwrap().maybe_sent);
    }

    /// The message is gone for good: from the room, also opened again, and
    /// nothing is left to send.
    fn gone(&self, what: &str, id: &str) {
        wait_until(what, || row(&self.room.snapshot(), id).is_none());
        let sends = self.count("POST", SEND);
        let obs = RoomRec::new();
        let room = open(&self.s.account, QUIET, &obs).unwrap();
        self.room.detach();
        let t = obs.wait_timeline("opened again", first_page);
        assert!(row(&t, id).is_none(), "{what}: back");
        assert!(
            matches!(retry(&room, id), Err(FfiError::InvalidArgument { .. })),
            "{what}"
        );
        assert_eq!(self.count("POST", SEND), sends, "{what}");
    }

    /// The server deletes the message: no request finds it any more.
    fn forget(&self, id: &str) {
        let mut history = self.s.rooms.history.lock().unwrap();
        history
            .get_mut(QUIET)
            .unwrap()
            .retain(|(_, m)| m["_id"] != id);
    }
}

/// Which ends of a first attempt leave open whether the message arrived.
/// Nothing is asked of the server then. Seen red with `Error::may_have_arrived`
/// always false, and always true.
#[test]
fn a_failed_send_says_whether_it_may_have_arrived() {
    if proxied() {
        return;
    }
    let s = sends("maybe-ends");
    let api = |status, body| Reply::json(status, body);
    let elsewhere = Reply::raw(307, "text/plain", "").header("location", "http://127.0.0.2:9/");
    let cases = [
        ("no answer", Reply::cut(), true),
        ("HTTP 500", api(500, json!({"success": false})), true),
        ("a proxy's 502", Reply::raw(502, "text/html", "<p>"), true),
        ("a proxy's 403", Reply::raw(403, "text/html", "<p>"), true),
        ("a redirect", elsewhere, true),
        ("no JSON", Reply::raw(200, "text/html", "<p>"), true),
        ("no message", api(200, json!({"success": true})), true),
        (
            "refused",
            api(400, json!({"success": false, "error": "error-not-allowed"})),
            false,
        ),
        ("a bare 400", no_such_message(), false),
        ("a 401", api(401, json!({"error": "unauthorized"})), false),
        ("a rate limit", Reply::rate_limited(1_000), false),
    ];
    for (what, reply, maybe) in cases {
        s.then(End::Not(reply));
        let id = send(&s.room, what).unwrap();
        assert_eq!(s.failed(what, &id).1, maybe, "{what}");
    }
    s.s.mock.close();
    let id = send(&s.room, "no connection").unwrap();
    assert_eq!(s.failed("no connection", &id), (ErrorKind::Network, false));
    assert_eq!(s.count("GET", LOOK), 0);
}

/// The stream brings the message whose answer was lost: sent, one row.
#[test]
fn a_lost_answer_then_the_streams_copy() {
    if proxied() {
        return;
    }
    let s = sends("maybe-stream");
    let id = s.lost("read by others");
    push_message(&s.s.mock, stored(&s.s.rooms, &id).unwrap());
    s.sent_once(&id);
    assert_eq!((s.attempts(&id), s.count("GET", LOOK)), (1, 0));
}

/// The retry of a message that did arrive asks first and sends nothing. Seen
/// red without the question: a second send.
#[test]
fn a_retry_finds_the_message() {
    if proxied() {
        return;
    }
    let s = sends("maybe-found");
    let id = s.lost("stored the first time");
    assert_eq!(retry(&s.room, &id), Ok(()));
    s.sent_once(&id);
    assert_eq!((s.attempts(&id), s.count("GET", LOOK)), (1, 1));
    let of_id = |(_, m): &(i64, serde_json::Value)| m["_id"] == id.as_str();
    let history = s.s.rooms.history.lock().unwrap();
    assert_eq!(history[QUIET].iter().filter(|m| of_id(m)).count(), 1);
}

/// `loaded_from_ms` follows the pages of a room, not an own message that a
/// retry finds above them, and is gone at the start of the room. Seen red
/// with the time of the oldest row.
#[test]
fn loaded_from_follows_the_pages_of_a_room() {
    if proxied() {
        return;
    }
    let s = sends_in("loaded-from", MAIN);
    let from = || s.room.snapshot().loaded_from_ms;
    assert_eq!(from(), Some(T0 + 70_000));
    let id = s.lost("sent long ago");
    set_time(&s.s.rooms, MAIN, &id, T0 + 5_500);
    assert_eq!(retry(&s.room, &id), Ok(()));
    s.sent_once(&id);
    let t = s.room.snapshot();
    assert_eq!((&t.rows[0].id, t.rows[0].ts_ms), (&id, T0 + 5_500));
    assert_eq!(t.loaded_from_ms, Some(T0 + 70_000));
    // The next page repeats the oldest message of the one before.
    assert_eq!(older(&s.room), Ok(true));
    assert_eq!(from(), Some(T0 + 21_000));
    assert_eq!(older(&s.room), Ok(true));
    let t = s.room.snapshot();
    assert_eq!((t.rows.len(), t.has_more_before), (121, false));
    assert_eq!(t.loaded_from_ms, None);
}

/// The first attempt arrives between the question and the retry, which the
/// server refuses: a second question finds the message.
#[test]
fn a_refused_retry_finds_the_message() {
    if proxied() {
        return;
    }
    let s = sends("maybe-between");
    let id = s.lost("late at the server");
    let (rooms, late) = (s.s.rooms.clone(), Arc::new(std::sync::Mutex::new(true)));
    s.s.mock.route_fn("GET", LOOK, move |r| {
        if std::mem::take(&mut *late.lock().unwrap()) {
            return no_such_message();
        }
        let m = stored(&rooms, &r.query_param("msgId").unwrap()).unwrap();
        Reply::json(200, json!({"message": m, "success": true}))
    });
    assert_eq!(retry(&s.room, &id), Ok(()));
    s.sent_once(&id);
    assert_eq!((s.attempts(&id), s.count("GET", LOOK)), (2, 2));
}

/// The server refuses the retry and has no such message: not sent, for sure,
/// also after the next refusal, which asks nothing any more. Seen red with
/// the id kept as unsure.
#[test]
fn a_refused_retry_of_a_missing_message_is_certain() {
    if proxied() {
        return;
    }
    let s = sends("maybe-missing");
    let refused = || {
        End::Not(Reply::json(
            400,
            json!({"success": false, "error": "error-not-allowed"}),
        ))
    };
    s.then(End::Not(Reply::cut()));
    let id = send(&s.room, "never stored").unwrap();
    assert_eq!(s.failed("cut", &id), (ErrorKind::Network, true));
    for _ in 0..2 {
        s.then(refused());
        assert_eq!(retry(&s.room, &id), Ok(()));
        let not_allowed = ErrorKind::Refused {
            refusal: Refusal::NotAllowed,
        };
        assert_eq!(s.failed("refused", &id), (not_allowed, false));
        // Before the first retry and after its refusal.
        assert_eq!(s.count("GET", LOOK), 2);
    }
    // Unsure again once an attempt is.
    s.then(End::Not(Reply::cut()));
    assert_eq!(retry(&s.room, &id), Ok(()));
    assert_eq!(s.failed("cut again", &id), (ErrorKind::Network, true));
    assert_eq!(retry(&s.room, &id), Ok(()));
    s.sent_once(&id);
}

/// The message arrived and was deleted since, on a server that keeps deleted
/// messages hidden: it goes, as it does when the deletion is heard. Seen red
/// with the hidden copy taken as sent: `Sending` for ever.
#[test]
fn a_retry_of_a_message_deleted_since_lets_it_go() {
    if proxied() {
        return;
    }
    let s = sends("maybe-hidden");
    let id = s.lost("deleted by a moderator");
    let mut hidden = stored(&s.s.rooms, &id).unwrap();
    hidden["_hidden"] = json!(true);
    s.forget(&id);
    let found = Reply::json(200, json!({"message": hidden, "success": true}));
    s.s.mock.route("GET", LOOK, found);
    assert_eq!(retry(&s.room, &id), Ok(()));
    s.gone("hidden", &id);
    assert_eq!((s.attempts(&id), s.count("GET", LOOK)), (1, 1));
}

/// The server tells that the message was deleted, so it had arrived: it does
/// not come back as one that may be sent again. Seen red without each way.
#[test]
fn a_deletion_heard_settles_an_unsure_message() {
    if proxied() {
        return;
    }
    let event = |s: &Sends, name: &str, args: serde_json::Value| {
        let event = format!("{QUIET}/{name}");
        s.s.mock
            .wait_ddp(|_, f| f["msg"] == "sub" && f["params"][0] == event);
        s.s.mock.stream("stream-notify-room", &event, args);
    };
    let bulk = |ids: serde_json::Value, files: bool| {
        json!([{"rid": QUIET, "excludePinned": false, "ignoreDiscussion": false,
                "ts": {"$gt": {"$date": 0}, "$lt": {"$date": 1}}, "users": [], "ids": ids,
                "filesOnly": files}])
    };

    let s = sends("maybe-deleted");
    let id = s.lost("deleted");
    s.forget(&id);
    event(&s, "deleteMessage", json!([{"_id": id}]));
    s.gone("the event", &id);

    let s = sends("maybe-bulk");
    // Only its files went, or a range that names no message: nothing is
    // settled.
    s.then(End::Not(Reply::cut()));
    let id = send(&s.room, "pruned").unwrap();
    assert_eq!(s.failed("cut", &id), (ErrorKind::Network, true));
    event(&s, "deleteMessageBulk", bulk(json!([id]), true));
    event(&s, "deleteMessageBulk", bulk(json!(null), false));
    push_message(
        &s.s.mock,
        live_message(QUIET, "m-one", T0 + 300_000, "later"),
    );
    let t = s
        .obs
        .wait_timeline("a later message", |t| row(t, "m-one").is_some());
    assert_eq!(failure(&t, &id), Some((ErrorKind::Network, true)));
    event(&s, "deleteMessageBulk", bulk(json!([id]), false));
    s.gone("the list", &id);

    let s = sends("maybe-sync");
    let trash = Arc::new(std::sync::Mutex::new(Vec::new()));
    sync_route_with_trash(&s.s, trash.clone());
    let id = s.lost("deleted while away");
    s.forget(&id);
    trash
        .lock()
        .unwrap()
        .push((id.clone(), rocketchat::RcDate::now().timestamp_millis()));
    s.s.mock.kill();
    s.gone("the sync", &id);
}

/// The page of a filter in front of the server refuses the retry: the server
/// is asked all the same. A proxy's time-out is no refusal. Seen red with
/// only Rocket.Chat's own answers taken for one.
#[test]
fn a_retry_refused_by_a_page_is_looked_into() {
    if proxied() {
        return;
    }
    let s = sends("maybe-page");
    let page = |status| End::Not(Reply::raw(status, "text/html", "<p>"));
    s.then(page(403));
    let id = send(&s.room, "filtered").unwrap();
    assert!(s.failed("a first page", &id).1);
    s.then(page(408));
    assert_eq!(retry(&s.room, &id), Ok(()));
    assert!(s.failed("a time-out", &id).1);
    assert_eq!(s.count("GET", LOOK), 1);
    s.then(page(403));
    assert_eq!(retry(&s.room, &id), Ok(()));
    assert!(!s.failed("none there", &id).1);
    assert_eq!(s.count("GET", LOOK), 3);
}

/// Answers to the question that settle nothing: the message goes out again,
/// is refused, and may have been sent. While the server fails, nothing goes
/// out.
#[test]
fn an_unclear_answer_about_a_refused_retry_leaves_it_open() {
    if proxied() {
        return;
    }
    let s = sends("maybe-unclear");
    let id = s.lost("who knows");
    let mine = stored(&s.s.rooms, &id).unwrap();
    let with = |key: &str, value: serde_json::Value| {
        let mut m = mine.clone();
        m[key] = value;
        Reply::json(200, json!({"message": m, "success": true}))
    };
    let not_allowed = json!({"success": false, "error": "error-not-allowed"});
    let answers = [
        ("another room", with("rid", json!(MAIN)), REFUSED),
        ("another user", with("u", json!({"_id": "bob-id"})), REFUSED),
        ("another id", with("_id", json!("other")), REFUSED),
        ("not allowed", Reply::json(400, not_allowed), REFUSED),
        (
            "a gateway",
            Reply::json(400, json!({"message": "Bad"})),
            REFUSED,
        ),
        ("a rate limit", Reply::rate_limited(1_000), LIMITED),
        (
            "HTTP 500",
            Reply::json(500, json!({"success": false})),
            ErrorKind::Server,
        ),
        ("no answer", Reply::cut(), ErrorKind::Network),
    ];
    let mut looks = 0;
    for (what, answer, end) in answers {
        s.s.mock.route("GET", LOOK, answer);
        let sends = s.attempts(&id);
        assert_eq!(retry(&s.room, &id), Ok(()));
        assert_eq!(s.failed(what, &id), (end.clone(), true), "{what}");
        let again = usize::from(end == REFUSED);
        looks += 1 + again;
        assert_eq!(s.count("GET", LOOK), looks, "{what}");
        assert_eq!(s.attempts(&id), sends + again, "{what}");
    }
}

/// A question nobody answers ends after 10 s; the row is `Sending` until
/// then. Seen red without the bound.
#[test]
fn an_unanswered_question_of_a_retry_ends() {
    if proxied() {
        return;
    }
    let s = sends("maybe-held");
    let id = s.lost("held");
    s.s.mock.route("GET", LOOK, Reply::hang());
    // Before the question starts, however slow the machine is.
    let start = std::time::Instant::now();
    assert_eq!(retry(&s.room, &id), Ok(()));
    let asked = s.s.mock.wait_request(|r| r.is("GET", LOOK)).at;
    let end = asked + std::time::Duration::from_secs(40);
    loop {
        let row = row(&s.room.snapshot(), &id).unwrap().clone();
        let waited = start.elapsed();
        if let Delivery::Failed { error } = row.delivery {
            assert_eq!((kind(&error), row.maybe_sent), (ErrorKind::Timeout, true));
            assert!(waited >= std::time::Duration::from_secs(10), "{waited:?}");
            break;
        }
        assert_eq!(row.delivery, Delivery::Sending);
        assert!(std::time::Instant::now() < end, "still sending");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// A certain failure after an uncertain one settles nothing: no second
/// question after a rate limit, a failed server or a connection never made.
#[test]
fn a_certain_failure_after_a_lost_answer_stays_open() {
    if proxied() {
        return;
    }
    let s = sends("maybe-certain");
    s.then(End::Not(Reply::cut()));
    let id = send(&s.room, "twice").unwrap();
    assert_eq!(s.failed("cut", &id), (ErrorKind::Network, true));
    for (reply, kind) in [
        (Reply::rate_limited(1_000), LIMITED),
        (Reply::json(500, json!({})), ErrorKind::Server),
    ] {
        s.then(End::Not(reply));
        assert_eq!(retry(&s.room, &id), Ok(()));
        assert_eq!(s.failed("again", &id), (kind, true));
    }
    s.s.mock.close();
    assert_eq!(retry(&s.room, &id), Ok(()));
    assert_eq!(s.failed("no connection", &id), (ErrorKind::Network, true));
    assert_eq!(s.count("GET", LOOK), 2);
}

/// Other rows are published while the retry of an unsure message runs: what
/// is known of it stays. Seen red with the unsure ids pruned like the
/// failed ones.
#[test]
fn rows_published_during_a_retry_forget_nothing() {
    if proxied() {
        return;
    }
    let s = sends("maybe-prune");
    s.then(End::Not(Reply::cut()));
    let id = send(&s.room, "on its way again").unwrap();
    assert_eq!(s.failed("cut", &id), (ErrorKind::Network, true));
    let gate = Gate::new();
    s.then(End::Not(Reply::rate_limited(1_000).held(&gate)));
    assert_eq!(retry(&s.room, &id), Ok(()));
    for n in ["m-one", "m-two"] {
        push_message(&s.s.mock, live_message(QUIET, n, T0 + 300_000, "meanwhile"));
        s.obs.wait_timeline(n, |t| row(t, n).is_some());
    }
    assert_eq!(failure(&s.room.snapshot(), &id), None, "still on its way");
    gate.open();
    assert_eq!(s.failed("limited", &id), (LIMITED, true));
}

/// Discarded while it may have been sent, on its way, and while the server
/// is asked: the row goes at once; only the server's copy brings it back.
#[test]
fn discard_of_an_unsure_message() {
    if proxied() {
        return;
    }
    let s = sends("maybe-discard");
    let gone = |id: &str| {
        s.obs.wait("discarded", |seen| {
            let last = seen.timelines.last()?;
            row(last, id).is_none().then_some(())
        });
    };
    // A message of bob's published after whatever came before it.
    let settle = |n: &str| {
        push_message(&s.s.mock, live_message(QUIET, n, T0 + 300_000, "later"));
        s.obs.wait_timeline(n, |t| row(t, n).is_some())
    };

    let failed = s.lost("failed");
    s.room.discard(failed.clone());
    gone(&failed);
    assert!(matches!(
        retry(&s.room, &failed),
        Err(FfiError::InvalidArgument { .. })
    ));

    let gate = Gate::new();
    s.then(End::Not(Reply::cut().held(&gate)));
    let sending = send(&s.room, "sending").unwrap();
    s.s.mock
        .wait_request(|r| r.is("POST", SEND) && r.json()["message"]["_id"] == sending.as_str());
    s.room.discard(sending.clone());
    gone(&sending);
    gate.open();
    assert!(row(&settle("m-one"), &sending).is_none());

    // The question's answer: none there, then found.
    for found in [false, true] {
        let text = if found { "found" } else { "missing" };
        let id = s.lost(text);
        let mine = stored(&s.s.rooms, &id).unwrap();
        let gate = Gate::new();
        let answer = if found {
            Reply::json(200, json!({"message": mine, "success": true}))
        } else {
            no_such_message()
        };
        s.s.mock.route("GET", LOOK, answer.held(&gate));
        assert_eq!(retry(&s.room, &id), Ok(()));
        let asks = id.clone();
        s.s.mock.wait_request(move |r| {
            r.is("GET", LOOK) && r.query_param("msgId").as_deref() == Some(&asks)
        });
        s.room.discard(id.clone());
        gone(&id);
        gate.open();
        if found {
            s.sent_once(&id);
        } else {
            assert!(row(&settle("m-two"), &id).is_none());
            // A window in which it must not go out.
            std::thread::sleep(std::time::Duration::from_millis(300));
            assert_eq!(s.attempts(&id), 1, "sent after it was discarded");
        }
    }
    assert!(row(&s.room.snapshot(), &failed).is_none());
}

/// The session ends while the server is asked about an unsure message: the
/// answer changes nothing afterwards, and the new session knows of no
/// failed message.
#[test]
fn a_sign_out_while_a_refused_retry_is_looked_into() {
    if proxied() {
        return;
    }
    let s = sends("maybe-sign-out");
    let id = s.lost("before the end");
    let gate = Gate::new();
    s.s.mock.route("GET", LOOK, no_such_message().held(&gate));
    assert_eq!(retry(&s.room, &id), Ok(()));
    s.s.mock.wait_request(|r| r.is("GET", LOOK));
    s.s.mock.accept_token(false);
    s.s.mock.kill();
    s.s.rec
        .wait_state("signed out", signed_out(SignedOutReason::SessionExpired));
    s.obs.wait("on_closed", |s| s.closed.first().copied());
    s.s.mock.accept_token(true);
    sign_in(&s.s.account, &s.s.rec);
    gate.open();
    let obs = RoomRec::new();
    let room = open(&s.s.account, QUIET, &obs).unwrap();
    // The server holds it: a sent row like any other.
    obs.wait_timeline("from the history", |t| is_sent(t, &id));
    assert!(matches!(
        retry(&room, &id),
        Err(FfiError::InvalidArgument { .. })
    ));
}

/// A reply says the same in its thread and, shown in the room too, there.
#[test]
fn an_unsure_reply_says_so_in_its_thread_and_in_the_room() {
    if proxied() {
        return;
    }
    let (s, _threads) = thread_setup("maybe-thread");
    let (obs, tobs) = (RoomRec::new(), RoomRec::new());
    let _room = open(&s.account, MAIN, &obs).unwrap();
    let t = obs.wait_timeline("the first page", first_page);
    let parent = &t.rows.last().unwrap().id;
    let thread = open_thread(&s.account, MAIN, parent, &tobs).unwrap();
    s.mock.route("POST", SEND, Reply::cut());
    let id = reply(&thread, "both places", true).unwrap();
    let unsure =
        |t: &rustket_ffi::TimelineSnapshot| failure(t, &id) == Some((ErrorKind::Network, true));
    tobs.wait_timeline("in the thread", unsure);
    obs.wait_timeline("in the room", unsure);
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

/// `id`, a message from bob at `ts`, stored on the server: in the history
/// and in what `chat.syncMessages` answers, not streamed.
fn store(s: &Setup, rid: &str, id: &str, ts: i64) {
    s.rooms
        .history
        .lock()
        .unwrap()
        .entry(rid.to_owned())
        .or_default()
        .push((ts, message(rid, id, ts, (BOB, "bob"), "written meanwhile")));
}

/// The `lastUpdate` of every `chat.syncMessages` request of `rid`.
fn room_syncs(mock: &MockRc, rid: &str) -> Vec<String> {
    mock.requests_to("GET", "/api/v1/chat.syncMessages")
        .into_iter()
        .filter(|r| r.query_param("roomId").as_deref() == Some(rid))
        .filter_map(|r| r.query_param("lastUpdate"))
        .collect()
}

/// Waits until the catch-up after a lost session or a suspension is applied,
/// once one of its requests was seen: until then the list says that it has not
/// caught up. (The account's states do not tell: an observer gets the newest
/// one only, and a short `Loading` can pass between two calls.)
fn wait_caught_up(s: &Setup) {
    wait_until("the catch-up applied", || s.account.room_list().caught_up);
}

/// The message `id` bob wrote at `ts` while the session was down reaches
/// the timeline after the resync was applied (at most [`WAIT`]: also when
/// the room loads its timeline again instead).
fn assert_resynced(s: &Setup, room: &Room, id: &str, ts: i64) {
    let deadline = std::time::Instant::now() + WAIT;
    while row(&room.snapshot(), id).is_none() {
        assert!(
            std::time::Instant::now() < deadline,
            "{id}, written while the session was down, is missing after the resync; its room \
             sync asked for changes after {:?} ({id} at {})",
            room_syncs(&s.mock, MAIN),
            iso(ts)
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// The connection drops and bob writes g-gap meanwhile. After the reconnect
/// `__my_messages__` is renewed at once, but one of the room's streams is
/// confirmed late (the session's `Resync { Reconnected }` waits for every
/// renewed subscription, up to 15 s), and m-live streams in before it. The
/// resync's room sync must still bring g-gap (it asks from m-live less 30 s
/// instead: the core's `Timeline::last_updated_at` moved with m-live).
#[test]
fn resync_gap_live_message_before_the_resync_of_a_reconnect() {
    if proxied() {
        return;
    }
    let s = setup("resync-gap-live");
    s.rooms.answer_syncs(&s.mock);
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let deletes = format!("{MAIN}/deleteMessage");
    let (conn, _) = s
        .mock
        .wait_ddp(|_, f| f["msg"] == "sub" && f["params"][0] == deletes);
    let renewed = Gate::new();
    let held = deletes.clone();
    s.mock.hold_ready(move |f| f["params"][0] == held, &renewed);
    s.mock.kill();
    store(&s, MAIN, "g-gap", T0 + 200_000);
    s.mock
        .wait_ddp(|i, f| i > conn && f["msg"] == "sub" && f["params"][0] == "__my_messages__");
    s.mock
        .wait_ddp(|i, f| i > conn && f["msg"] == "sub" && f["params"][0] == deletes);
    store(&s, MAIN, "m-live", T0 + 300_000);
    push_message(
        &s.mock,
        live_message(MAIN, "m-live", T0 + 300_000, "written meanwhile"),
    );
    obs.wait_timeline("the live message", |t| row(t, "m-live").is_some());
    assert!(room_syncs(&s.mock, MAIN).is_empty(), "no resync yet");
    renewed.open();
    wait_until("the room sync", || !room_syncs(&s.mock, MAIN).is_empty());
    wait_caught_up(&s);
    assert_resynced(&s, &room, "g-gap", T0 + 200_000);
}

/// The connection drops and the WebSocket stays refused while REST works
/// (a proxy, or a session waiting in its reconnect backoff); bob writes
/// g-gap, then the user sends a message, which goes out over REST. Back
/// online, the resync's room sync must still bring g-gap (it asks from the
/// send's echo less 30 s instead).
#[test]
fn resync_gap_message_sent_while_the_session_is_down() {
    if proxied() {
        return;
    }
    let s = setup("resync-gap-send");
    s.rooms.answer_syncs(&s.mock);
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let from = s.rec.seen.lock().unwrap().states.len();
    s.mock.refuse_websocket(true);
    s.mock.kill();
    s.rec.wait("the session down", |st| {
        st.states[from..]
            .iter()
            .find(|x| x.connection != Connection::Online)
            .cloned()
    });
    store(&s, MAIN, "g-gap", T0 + 200_000);
    let id = send(&room, "sent while the session is down").unwrap();
    obs.wait_timeline("the sent message", |t| is_sent(t, &id));
    assert!(room_syncs(&s.mock, MAIN).is_empty(), "no resync yet");
    s.mock.refuse_websocket(false);
    s.account.reconnect();
    wait_until("the room sync", || !room_syncs(&s.mock, MAIN).is_empty());
    wait_caught_up(&s);
    assert_resynced(&s, &room, "g-gap", T0 + 200_000);
}

/// The app is suspended (the session closes, REST still works); bob writes
/// g-gap and a message the user sent settles meanwhile. After the resume the
/// resync's room sync must still bring g-gap.
#[test]
fn resync_gap_message_sent_while_suspended() {
    if proxied() {
        return;
    }
    let s = setup("resync-gap-suspended");
    s.rooms.answer_syncs(&s.mock);
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let rk = s.rk.clone();
    assert_eq!(call("suspend", async move { rk.suspend().await }), Ok(()));
    store(&s, MAIN, "g-gap", T0 + 200_000);
    let id = send(&room, "sent while suspended").unwrap();
    obs.wait_timeline("the sent message", |t| is_sent(t, &id));
    assert!(room_syncs(&s.mock, MAIN).is_empty(), "no resync yet");
    s.rk.resume();
    wait_until("the room sync", || !room_syncs(&s.mock, MAIN).is_empty());
    wait_caught_up(&s);
    assert_resynced(&s, &room, "g-gap", T0 + 200_000);
}

/// The normal case: messages came live while the streams were whole. A
/// reconnect with nothing new asks from the last of them (less 30 s), and
/// after it the time moves on with the next live message.
#[test]
fn quiet_reconnect_resyncs_from_the_last_live_message() {
    if proxied() {
        return;
    }
    let s = setup("resync-quiet");
    s.rooms.answer_syncs(&s.mock);
    let obs = RoomRec::new();
    let _room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    for (id, at) in [("m-live", T0 + 300_000), ("m-next", T0 + 400_000)] {
        store(&s, MAIN, id, at);
        push_message(&s.mock, live_message(MAIN, id, at, "live"));
        obs.wait_timeline("the live message", |t| row(t, id).is_some());
        let before = room_syncs(&s.mock, MAIN).len();
        s.mock.kill();
        wait_until("the room sync", || room_syncs(&s.mock, MAIN).len() > before);
        wait_caught_up(&s);
        assert_eq!(
            room_syncs(&s.mock, MAIN)[before..],
            [iso(at - 30_000)],
            "the room sync after {id}"
        );
    }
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
    assert!(asset.letter.is_none());
    // A letter avatar is known by its bytes, whatever its type says.
    s.mock.route(
        "GET",
        "/avatar/zoe",
        Reply::raw(
            200,
            "image/png",
            "<svg><rect fill=\"#7F1B9F\"/><text>Z</text></svg>",
        ),
    );
    let asset = fetch(&s.account, format!("{}/avatar/zoe", s.mock.url())).unwrap();
    assert!(!format!("{asset:?}").contains('Z'));
    let letter = asset.letter.unwrap();
    let colours = (letter.background, letter.foreground);
    assert_eq!(colours, (0xFF7F_1B9F, 0xFFFF_FFFF));
    assert_eq!(letter.text, "Z");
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
    let outputs = logs.flushed();
    assert!(!outputs.is_empty());
    for out in &outputs {
        for secret in [LIVE, SENT, FAILED, TOKEN] {
            assert!(!out.contains(secret), "{secret} in {out}");
        }
    }
}

/// `chat.syncMessages` answered like the server: messages whose
/// `_updatedAt` is after `lastUpdate` and trash entries deleted after it.
fn sync_route_with_trash(s: &Setup, trash: Arc<std::sync::Mutex<Vec<(String, i64)>>>) {
    let rooms = s.rooms.clone();
    s.mock
        .route_fn("GET", "/api/v1/chat.syncMessages", move |r| {
            let rid = r.query_param("roomId").unwrap_or_default();
            let since = r
                .query_param("lastUpdate")
                .and_then(|d| rocketchat::RcDate::parse_iso(&d))
                .map_or(i64::MIN, |d| d.timestamp_millis());
            let at = |v: &serde_json::Value| {
                v.as_str()
                    .and_then(rocketchat::RcDate::parse_iso)
                    .map_or(i64::MIN, |d| d.timestamp_millis())
            };
            let updated: Vec<serde_json::Value> = rooms
                .history
                .lock()
                .unwrap()
                .get(&rid)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(|(_, m)| m)
                .filter(|m| at(&m["_updatedAt"]) > since)
                .collect();
            let deleted: Vec<serde_json::Value> = trash
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, d)| *d > since)
                .map(|(id, d)| json!({"_id": id, "_deletedAt": iso(*d)}))
                .collect();
            Reply::json(
                200,
                json!({"result": {"updated": updated, "deleted": deleted}, "success": true}),
            )
        });
}

/// While the session is down bob edits one message and deletes another;
/// after the reconnect a live message streams in before the resync (one of
/// the room's renewed streams is confirmed late). The open room must show
/// the edit and lose the deleted message.
#[test]
fn edit_and_deletion_while_the_session_is_down() {
    if proxied() {
        return;
    }
    let s = setup("resync-edit-delete");
    let trash = Arc::new(std::sync::Mutex::new(Vec::new()));
    sync_route_with_trash(&s, trash.clone());
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let (edited, deleted) = (mid(MAIN, 118), mid(MAIN, 117));
    let t = room.snapshot();
    assert!(row(&t, &edited).is_some_and(|r| !r.edited) && row(&t, &deleted).is_some());
    let deletes = format!("{MAIN}/deleteMessage");
    let (conn, _) = s
        .mock
        .wait_ddp(|_, f| f["msg"] == "sub" && f["params"][0] == deletes);
    let renewed = Gate::new();
    let held = deletes.clone();
    s.mock.hold_ready(move |f| f["params"][0] == held, &renewed);
    s.mock.kill();
    {
        let mut h = s.rooms.history.lock().unwrap();
        let list = h.get_mut(MAIN).unwrap();
        for (_, m) in list.iter_mut() {
            if m["_id"] == edited.as_str() {
                m["msg"] = json!("edited meanwhile");
                m["_updatedAt"] = json!(iso(T0 + 200_000));
                m["editedAt"] = json!(iso(T0 + 200_000));
                m["editedBy"] = json!({"_id": BOB, "username": "bob"});
            }
        }
        list.retain(|(_, m)| m["_id"] != deleted.as_str());
    }
    trash.lock().unwrap().push((deleted.clone(), T0 + 210_000));
    s.mock
        .wait_ddp(|i, f| i > conn && f["msg"] == "sub" && f["params"][0] == "__my_messages__");
    s.mock
        .wait_ddp(|i, f| i > conn && f["msg"] == "sub" && f["params"][0] == deletes);
    store(&s, MAIN, "m-live", T0 + 300_000);
    push_message(
        &s.mock,
        live_message(MAIN, "m-live", T0 + 300_000, "written meanwhile"),
    );
    obs.wait_timeline("the live message", |t| row(t, "m-live").is_some());
    renewed.open();
    wait_until("the room sync", || !room_syncs(&s.mock, MAIN).is_empty());
    wait_caught_up(&s);
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        let t = room.snapshot();
        if row(&t, &deleted).is_none() && row(&t, &edited).is_some_and(|r| r.edited) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the edit or the deletion made while the session was down is missing; the room sync \
             asked for changes after {:?}",
            room_syncs(&s.mock, MAIN)
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// The cost of reconnects for rooms that were whole: three open rooms, a
/// reconnect after the first pages, after twenty live messages in MAIN, and
/// once more. Each asks one room sync per room; MAIN from its last live
/// message, and a reconnect with nothing new asks what the one before did.
#[test]
fn reconnects_of_whole_rooms_ask_once_each_from_where_they_are() {
    if proxied() {
        return;
    }
    let s = setup("resync-cost");
    s.rooms.answer_syncs(&s.mock);
    let obs: Vec<_> = (0..3).map(|_| RoomRec::new()).collect();
    let _rooms: Vec<_> = [MAIN, QUIET, OTHER]
        .iter()
        .zip(&obs)
        .map(|(rid, o)| open(&s.account, rid, o).unwrap())
        .collect();
    for o in &obs {
        o.wait_timeline("the first page", first_page);
    }
    let all = |mock: &MockRc| mock.requests_to("GET", "/api/v1/chat.syncMessages");
    let reconnect = || {
        let before = all(&s.mock).len();
        s.mock.kill();
        wait_until("the room syncs", || all(&s.mock).len() >= before + 3);
        wait_caught_up(&s);
        // A window in which no further room sync may come.
        std::thread::sleep(std::time::Duration::from_millis(300));
        let mut asked: Vec<(String, String)> = all(&s.mock)[before..]
            .iter()
            .map(|r| {
                (
                    r.query_param("roomId").unwrap_or_default(),
                    r.query_param("lastUpdate").unwrap_or_default(),
                )
            })
            .collect();
        asked.sort();
        asked
    };
    let first = reconnect();
    assert_eq!(first.len(), 3, "{first:?}");
    let last = T0 + 300_000 + 19 * 60_000;
    for i in 0..20 {
        let (id, at) = (format!("m-live{i}"), T0 + 300_000 + i * 60_000);
        store(&s, MAIN, &id, at);
        push_message(&s.mock, live_message(MAIN, &id, at, "live"));
        obs[0].wait_timeline("the live message", |t| row(t, &id).is_some());
    }
    let after_live = reconnect();
    assert_eq!(after_live.len(), 3, "{after_live:?}");
    assert!(after_live.contains(&(MAIN.to_owned(), iso(last - 30_000))));
    let others = |v: &[(String, String)]| -> Vec<(String, String)> {
        v.iter().filter(|(rid, _)| rid != MAIN).cloned().collect()
    };
    assert_eq!(others(&after_live), others(&first));
    assert_eq!(reconnect(), after_live);
}

// --- pages that show nothing ------------------------------------------------

/// The history requests of room `rid` so far.
fn history_requests(mock: &MockRc, rid: &str) -> usize {
    mock.requests_to("GET", "/api/v1/rooms.history")
        .iter()
        .filter(|r| r.query_param("roomId").as_deref() == Some(rid))
        .count()
}

/// THREADS' history answered as one that never ends and shows nothing:
/// any page is `count` fresh thread replies older than `previous`.
fn endless_hidden_history(mock: &MockRc) {
    let parent = mid(THREADS, 0);
    mock.route_fn("GET", "/api/v1/rooms.history", move |r| {
        let count: i64 = r
            .query_param("count")
            .and_then(|c| c.parse().ok())
            .unwrap_or(50);
        let before: i64 = r
            .query_param("previous")
            .and_then(|c| c.parse().ok())
            .unwrap_or(T0);
        let ms: Vec<serde_json::Value> = (1..=count)
            .map(|i| {
                let ts = before - i;
                let mut m = message(THREADS, &format!("x{ts}"), ts, (BOB, "bob"), "r");
                m["tmid"] = json!(parent);
                m
            })
            .collect();
        Reply::json(200, json!({"messages": ms, "success": true}))
    });
}

/// Pages asked by themselves in a row at most (the facade's
/// `PAGES_BY_THEMSELVES`).
const CHAIN: usize = 200;

/// A history made only of thread replies (the reviewer's probe P7b): a
/// `load_older` asks at most 200 pages by themselves after its own, then
/// answers `true` with "more before" as the server says; the next call
/// starts a new chain, and nothing is asked in between. Seen to catch: no
/// bound on the chain (before the fix about 200 requests a second, and the
/// call never answered).
#[test]
fn pages_that_show_nothing_are_asked_two_hundred_in_a_row() {
    if proxied() {
        return;
    }
    let s = setup("rooms-hidden-chain");
    let obs = RoomRec::new();
    let room = open(&s.account, THREADS, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let first = history_requests(&s.mock, THREADS);
    endless_hidden_history(&s.mock);
    let steps = |chains| {
        Steps::new(first + chains * (CHAIN + 1), || {
            history_requests(&s.mock, THREADS)
        })
    };
    assert_eq!(steps(1).older(&room), Ok(true));
    assert_eq!(history_requests(&s.mock, THREADS) - first, CHAIN + 1);
    let t = obs.wait_timeline("the chain's end", |t| !t.loading_before);
    assert!(t.has_more_before);
    // A bounded window in which no further page may start.
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(history_requests(&s.mock, THREADS) - first, CHAIN + 1);
    assert_eq!(steps(2).older(&room), Ok(true));
    assert_eq!(history_requests(&s.mock, THREADS) - first, 2 * (CHAIN + 1));
}

/// The first page of a room whose newest messages show nothing follows the
/// same rule: 200 more by themselves, then the room waits for the host.
#[test]
fn a_first_page_that_shows_nothing() {
    if proxied() {
        return;
    }
    let s = setup("rooms-hidden-first");
    endless_hidden_history(&s.mock);
    let obs = RoomRec::new();
    let room = open(&s.account, THREADS, &obs).unwrap();
    let steps = |chains| Steps::new(chains * (CHAIN + 1), || history_requests(&s.mock, THREADS));
    let t = steps(1).wait_timeline(&obs, "the chain's end", |t| {
        t.first_page_loaded && !t.loading_before
    });
    assert!(t.has_more_before && t.rows.is_empty());
    assert_eq!(history_requests(&s.mock, THREADS), CHAIN + 1);
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(history_requests(&s.mock, THREADS), CHAIN + 1);
    assert_eq!(steps(2).older(&room), Ok(true));
    assert_eq!(history_requests(&s.mock, THREADS), 2 * (CHAIN + 1));
}

/// `n` thread replies to THREADS' message 0, newer than everything in the
/// store: the room's newest `n / 50` pages show nothing.
fn hidden_on_top(s: &Setup, n: usize) {
    let parent = mid(THREADS, 0);
    let mut h = s.rooms.history.lock().unwrap();
    let rows = h.get_mut(THREADS).unwrap();
    for j in 0..n {
        let ts = T0 + 200_000 + j as i64;
        let mut m = message(THREADS, &format!("f7-h{j:05}"), ts, (BOB, "bob"), "r");
        m["tmid"] = json!(parent);
        rows.push((ts, m));
    }
}

/// A room whose newest 60 pages are thread replies (the re-checker's probe
/// PA) opens with rows by itself, with the 62 requests it made before the
/// chain had a bound (the store's newest messages are thread replies too).
/// Seen to catch: a bound that honest rooms meet (with 20 the room opened
/// empty).
#[test]
fn a_room_under_sixty_hidden_pages_opens_with_rows() {
    if proxied() {
        return;
    }
    let s = setup("rooms-hidden-sixty");
    hidden_on_top(&s, 3000);
    let obs = RoomRec::new();
    let _room = open(&s.account, THREADS, &obs).unwrap();
    let steps = Steps::new(62, || history_requests(&s.mock, THREADS));
    let t = steps.wait_timeline(&obs, "the first page", |t| {
        t.first_page_loaded && !t.loading_before
    });
    assert!(!t.rows.is_empty(), "the room opened empty");
    assert_eq!(history_requests(&s.mock, THREADS), 62);
}

/// Ten shown messages, then 60 pages of thread replies, then the rest of
/// the room (the re-checker's probe PA2): one `load_older` passes the run
/// and brings older rows, with the 61 requests it made before the chain
/// had a bound. Seen to catch: a bound that honest rooms meet
/// (with 20 the call answered `true` with the oldest row unchanged).
#[test]
fn one_load_older_passes_sixty_hidden_pages() {
    if proxied() {
        return;
    }
    let s = setup("rooms-hidden-run");
    hidden_on_top(&s, 3000);
    {
        let mut h = s.rooms.history.lock().unwrap();
        let rows = h.get_mut(THREADS).unwrap();
        for j in 0..10 {
            let ts = T0 + 200_000 + 3000 + 1000 + j as i64;
            rows.push((
                ts,
                message(THREADS, &format!("f7-top{j:02}"), ts, (BOB, "bob"), "top"),
            ));
        }
    }
    let obs = RoomRec::new();
    let room = open(&s.account, THREADS, &obs).unwrap();
    let t = obs.wait_timeline("the first page", first_page);
    assert_eq!(t.rows.len(), 10);
    let oldest = t.rows.first().map(|r| r.id.clone());
    let before = history_requests(&s.mock, THREADS);
    let steps = Steps::new(before + 61, || history_requests(&s.mock, THREADS));
    assert_eq!(steps.older(&room), Ok(true));
    let t = room.snapshot();
    assert!(t.rows.len() > 10);
    assert_ne!(t.rows.first().map(|r| r.id.clone()), oldest);
    assert_eq!(history_requests(&s.mock, THREADS) - before, 61);
}
