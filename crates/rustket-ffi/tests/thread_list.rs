//! Threads, part two (design F4 part 2): following a thread
//! (`Room.follow_thread`, `ThreadList.follow_thread`, the Follow and
//! Unfollow actions) and a room's thread list (`Room.thread_list`): its
//! filters and pages, its live rows, the open of a listed thread and its
//! end, against the mock server of `support/mock_rc.rs` with the rooms of
//! `support/rooms.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use rustket_ffi::{
    Delivery, FfiError, FollowState, MessageAction, MessageBody, Refusal, RoomClosedReason,
    SignedOutReason, TextValue, ThreadFilter, ThreadListSnapshot, TimelineSnapshot, UnsentMark,
};
use serde_json::{Value, json};
use support::account::*;
use support::mock_rc::{Gate, Reply, UID};
use support::rooms::*;

/// A window in which something must not happen (never decides a wait).
const QUIET: Duration = Duration::from_millis(300);

fn refused(refusal: Refusal) -> FfiError {
    FfiError::Refused { refusal }
}

/// Stores `m` in the history.
fn put(s: &Setup, m: Value) {
    let rid = m["rid"].as_str().unwrap().to_owned();
    let ts = rocketchat::RcDate::parse_iso(m["ts"].as_str().unwrap())
        .unwrap()
        .timestamp_millis();
    s.rooms
        .history
        .lock()
        .unwrap()
        .entry(rid)
        .or_default()
        .push((ts, m));
}

/// A parent `id` of THREADS from bob at `ts` with `n` replies from bob, one
/// a second after it, and `followers`; returns the replies' ids.
fn add_thread(s: &Setup, id: &str, n: usize, ts: i64, followers: &[&str]) -> Vec<String> {
    let mut p = message(THREADS, id, ts, (BOB, "bob"), &format!("parent {id}"));
    p["tcount"] = json!(n);
    p["tlm"] = json!(iso(ts + n as i64 * 1000));
    p["replies"] = json!(followers);
    put(s, p);
    (0..n)
        .map(|i| {
            let rid = format!("{id}-r{i:03}");
            let mut r = message(
                THREADS,
                &rid,
                ts + (i as i64 + 1) * 1000,
                (BOB, "bob"),
                "reply",
            );
            r["tmid"] = json!(id);
            put(s, r);
            rid
        })
        .collect()
}

/// The parent `id` as the server re-broadcasts it after a change.
fn parent_frame(id: &str, ts: i64, tcount: u64, followers: &[&str], updated: i64) -> Value {
    let mut p = live_message(THREADS, id, ts, &format!("parent {id}"));
    p["tcount"] = json!(tcount);
    p["tlm"] = json!({"$date": ts + tcount as i64 * 1000});
    p["replies"] = json!(followers);
    p["_updatedAt"] = json!({"$date": updated});
    p
}

/// The `mid`s of the follow and unfollow requests, in order, with `+` for a
/// follow and `-` for an unfollow.
fn follows(s: &Setup) -> Vec<String> {
    s.mock
        .requests()
        .iter()
        .filter_map(|r| {
            let sign = if r.is("POST", "/api/v1/chat.followMessage") {
                "+"
            } else if r.is("POST", "/api/v1/chat.unfollowMessage") {
                "-"
            } else {
                return None;
            };
            Some(format!(
                "{sign}{}",
                r.json()["mid"].as_str().unwrap_or_default()
            ))
        })
        .collect()
}

fn list_pages(s: &Setup) -> Vec<support::mock_rc::Request> {
    s.mock.requests_to("GET", "/api/v1/chat.getThreadsList")
}

fn fetches(s: &Setup, id: &str) -> usize {
    s.mock
        .requests_to("GET", "/api/v1/chat.getMessage")
        .iter()
        .filter(|r| r.query_param("msgId").as_deref() == Some(id))
        .count()
}

fn loaded_thread(t: &TimelineSnapshot) -> bool {
    t.first_page_loaded && !t.loading_before
}

fn loaded(l: &ThreadListSnapshot) -> bool {
    !l.loading
}

/// The plain text of a row's preview.
fn preview_text(r: &rustket_ffi::ThreadListRow) -> String {
    assert_eq!(r.preview.text.key, "mobile.text");
    match &r.preview.text.args[0].value {
        TextValue::Text { value } => value.clone(),
        _ => panic!("not a plain text"),
    }
}

fn summary_following(t: &TimelineSnapshot, id: &str) -> Option<FollowState> {
    row(t, id)
        .and_then(|r| r.thread.as_ref())
        .map(|s| s.following)
}

fn list_row<'a>(l: &'a ThreadListSnapshot, id: &str) -> &'a rustket_ffi::ThreadListRow {
    l.rows.iter().find(|r| r.id == id).unwrap()
}

fn actions(room: &Arc<rustket_ffi::Room>, id: &str) -> Vec<MessageAction> {
    let (r, id) = (room.clone(), id.to_owned());
    call("actions", async move { r.message_actions(id).await }).unwrap()
}

fn has_follow(a: &[MessageAction]) -> (bool, bool) {
    (
        a.contains(&MessageAction::Follow),
        a.contains(&MessageAction::Unfollow),
    )
}

// --- unsent -----------------------------------------------------------------

/// A thread that holds an unsent reply says so on its parent's row in the
/// room and on its row of the list, also when the reply would be its first,
/// and no longer once the reply went or was discarded; no other row does. One
/// also sent to the room has its own row there: only the list says it.
#[test]
fn an_unsent_reply_marks_its_thread() {
    let (s, _t) = thread_setup("tl-unsent");
    add_thread(&s, "p1", 2, T0 + 200_000, &[BOB]);
    add_thread(&s, "p2", 0, T0 + 300_000, &[]);
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    room_obs.wait_timeline("the room's page", |t| row(t, "p2").is_some());
    let list_obs = ListRec::new();
    let _list = thread_list(&room, ThreadFilter::All, "", &list_obs).unwrap();
    list_obs.wait_list("the list", |l| l.rows.iter().any(|r| r.id == "p1"));
    let marks = |t: &TimelineSnapshot| -> Vec<(String, UnsentMark)> {
        let of = |r: &rustket_ffi::MessageRow| r.thread_unsent.map(|m| (r.id.clone(), m));
        t.rows.iter().filter_map(of).collect()
    };
    for (parent, listed) in [("p1", true), ("p2", false)] {
        let obs = RoomRec::new();
        let th = open_thread(&s.account, THREADS, parent, &obs).unwrap();
        obs.wait_timeline("the thread's page", loaded_thread);
        for retried in [true, false] {
            s.rooms.send_fail.store(1, Ordering::SeqCst);
            let id = reply(&th, "a reply", false).unwrap();
            let failed = [(parent.to_owned(), UnsentMark::Failed)];
            room_obs.wait_timeline("the parent's mark", |t| marks(t) == failed);
            let mark = |l: &ThreadListSnapshot| list_row(l, "p1").unsent;
            if listed {
                list_obs.wait_list("the list's mark", |l| mark(l) == Some(UnsentMark::Failed));
            }
            // Its thread shows the reply itself.
            assert_eq!(marks(&th.snapshot()), []);
            assert_eq!(
                th.snapshot().thread.unwrap().parent.unwrap().thread_unsent,
                None
            );
            if retried {
                assert_eq!(retry(&th, &id), Ok(()));
                obs.wait_timeline("sent", |t| is_sent(t, &id));
            } else {
                th.discard(id);
            }
            room_obs.wait_timeline("no mark", |t| marks(t).is_empty());
            list_obs.wait_list("no mark", |l| mark(l).is_none());
        }
    }
    let list_mark = |l: &ThreadListSnapshot| list_row(l, "p1").unsent;
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    obs.wait_timeline("the thread's page", loaded_thread);
    s.rooms.send_fail.store(1, Ordering::SeqCst);
    let shown = reply(&th, "in the room too", true).unwrap();
    let failed = room_obs.wait_timeline("its own row", |t| {
        row(t, &shown).is_some_and(|r| matches!(r.delivery, Delivery::Failed { .. }))
    });
    assert_eq!(marks(&failed), []);
    list_obs.wait_list("the list's mark", |l| {
        list_mark(l) == Some(UnsentMark::Failed)
    });
    th.discard(shown);
    list_obs.wait_list("no mark", |l| list_mark(l).is_none());

    s.mock.shut();
    s.rec.wait("offline", |seen| {
        seen.states.last().filter(|s| !online(s)).map(|_| ())
    });
    let id = reply(&th, "later", false).unwrap();
    let waiting = [("p1".to_owned(), UnsentMark::Waiting)];
    room_obs.wait_timeline("the parent waits", |t| marks(t) == waiting);
    list_obs.wait_list("the list waits", |l| {
        list_mark(l) == Some(UnsentMark::Waiting)
    });
    s.mock.reopen();
    s.account.reconnect();
    obs.wait_timeline("sent", |t| is_sent(t, &id));
    room_obs.wait_timeline("no mark", |t| marks(t).is_empty());
    list_obs.wait_list("no mark", |l| list_mark(l).is_none());
}

// --- follow -----------------------------------------------------------------

/// Catches: a follow read back with `chat.getMessage`, an answer before the
/// new state is in the room row, the thread and the list; a re-broadcast
/// before the answer that doubles the user; a reply that follows itself; a
/// removed parent (on a room or thread handle) or threads off that still
/// send.
#[test]
fn follow_and_unfollow() {
    let (s, t) = thread_setup("tl-follow");
    let replies = add_thread(&s, "p1", 2, T0 + 200_000, &[BOB]);
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    room_obs.wait_timeline("the room's page", |t| {
        summary_following(t, "p1") == Some(FollowState::NotFollowing)
    });
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    obs.wait_timeline("the thread's page", loaded_thread);
    let list_obs = ListRec::new();
    let list = thread_list(&room, ThreadFilter::All, "", &list_obs).unwrap();
    list_obs.wait_list("the list", |l| l.rows.iter().any(|r| r.id == "p1"));

    assert_eq!(follow(&room, "p1", true), Ok(()));
    // Shown everywhere when the call returns.
    assert_eq!(
        summary_following(&room.snapshot(), "p1"),
        Some(FollowState::Following)
    );
    assert_eq!(
        th.snapshot().thread.unwrap().following,
        Some(FollowState::Following)
    );
    let l = list.snapshot().unwrap();
    let r = list_row(&l, "p1");
    assert_eq!(r.following, FollowState::Following);
    assert_eq!(r.follower_count, 2);
    assert_eq!(follows(&s), ["+p1"]);
    // No read-back, and the parent was held: no fetch at all.
    assert_eq!(fetches(&s, "p1"), 0);

    // A reply's id unfollows its parent's thread, from the thread handle.
    assert_eq!(follow(&th, &replies[0], false), Ok(()));
    assert_eq!(follows(&s), ["+p1", "-p1"]);
    assert_eq!(
        summary_following(&room.snapshot(), "p1"),
        Some(FollowState::NotFollowing)
    );
    assert_eq!(list_row(&list.snapshot().unwrap(), "p1").follower_count, 1);

    // The server's re-broadcast before the answer: the user once.
    let g = Gate::new();
    *t.follow_gate.lock().unwrap() = Some(g.clone());
    let pending = {
        let room = room.clone();
        std::thread::spawn(move || follow(&room, "p1", true))
    };
    wait_until("the third follow", || follows(&s).len() == 3);
    push_message(
        &s.mock,
        parent_frame("p1", T0 + 200_000, 2, &[BOB, UID], T0 + 500_000),
    );
    room_obs.wait_timeline("the re-broadcast", |t| {
        summary_following(t, "p1") == Some(FollowState::Following)
    });
    g.open();
    assert_eq!(pending.join().unwrap(), Ok(()));
    let r = room.snapshot();
    let sum = row(&r, "p1").unwrap().thread.clone().unwrap();
    assert_eq!(sum.participants.len(), 2);
    let l = list_obs.wait_list("the list after the re-broadcast", |l| {
        list_row(l, "p1").following == FollowState::Following
    });
    assert_eq!(list_row(&l, "p1").follower_count, 2);

    // The server's refusals.
    *t.follow_reply.lock().unwrap() = Some(Reply::rate_limited(5_000));
    assert!(matches!(
        follow(&room, "p1", false),
        Err(FfiError::RateLimited { .. })
    ));
    *t.follow_reply.lock().unwrap() = Some(Reply::json(
        400,
        json!({"success": false, "error": "not allowed [error-not-allowed]", "errorType": "error-not-allowed"}),
    ));
    assert_eq!(
        follow(&room, "p1", false),
        Err(refused(Refusal::NotAllowed))
    );
    // A failure changes nothing.
    assert_eq!(
        summary_following(&room.snapshot(), "p1"),
        Some(FollowState::Following)
    );
    let sent = follows(&s).len();

    // Refused here, with nothing sent.
    assert_eq!(
        follow(&room, &"x".repeat(300), true),
        Err(refused(Refusal::MessageGone))
    );
    assert_eq!(
        follow(&room, "nope", true),
        Err(refused(Refusal::MessageGone))
    );
    let mut rm = parent_frame("p1", T0 + 200_000, 2, &[BOB, UID], T0 + 600_000);
    rm["t"] = json!("rm");
    rm["msg"] = json!("");
    push_message(&s.mock, rm);
    obs.wait_timeline("the removed parent", |t| {
        t.thread
            .as_ref()
            .and_then(|i| i.parent.as_ref())
            .is_some_and(|p| p.body == MessageBody::Removed)
    });
    assert_eq!(follow(&th, "p1", true), Err(refused(Refusal::MessageGone)));
    assert_eq!(
        follow(&th, &replies[1], true),
        Err(refused(Refusal::MessageGone))
    );
    // A list row has no removed check (L3): sent.
    assert_eq!(follow_listed(&list, "p1", true), Ok(()));
    let sent = sent + 1;
    assert_eq!(follows(&s).len(), sent);
    s.mock.stream(
        "stream-notify-all",
        "public-settings-changed",
        json!(["updated", {"_id": "Threads_enabled", "value": false}]),
    );
    room_obs.wait_timeline("threads off", |t| !t.header.threads);
    assert_eq!(
        follow(&room, &mid(THREADS, 60), true),
        Err(refused(Refusal::ThreadsOff))
    );
    assert_eq!(follows(&s).len(), sent);
}

/// Catches: a cut follower list (`FollowState::Unknown`) that offers one
/// action only or refuses to send; a follow that leaves `Unknown`, an
/// unfollow that claims `NotFollowing`.
#[test]
fn follow_with_followers_cut() {
    let (s, _t) = thread_setup("tl-cut");
    // The user first, then more than the core keeps: the user is cut.
    let mut many: Vec<String> = vec![UID.to_owned()];
    many.extend((0..20_000).map(|i| format!("u{i:05}")));
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    add_thread(&s, "p1", 1, T0 + 200_000, &many);
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    room_obs.wait_timeline("the room's page", |t| {
        summary_following(t, "p1") == Some(FollowState::Unknown)
    });
    assert_eq!(has_follow(&actions(&room, "p1")), (true, true));
    let list_obs = ListRec::new();
    let list = thread_list(&room, ThreadFilter::All, "", &list_obs).unwrap();
    let l = list_obs.wait_list("the list", |l| !l.rows.is_empty());
    assert_eq!(list_row(&l, "p1").following, FollowState::Unknown);
    assert_eq!(list_row(&l, "p1").follower_count, 20_001);
    assert_eq!(follow(&room, "p1", true), Ok(()));
    assert_eq!(
        summary_following(&room.snapshot(), "p1"),
        Some(FollowState::Following)
    );
    assert_eq!(has_follow(&actions(&room, "p1")), (false, true));
    assert_eq!(follow_listed(&list, "p1", false), Ok(()));
    assert_eq!(
        summary_following(&room.snapshot(), "p1"),
        Some(FollowState::Unknown)
    );
    let r = list_row(&list.snapshot().unwrap(), "p1").clone();
    assert_eq!(r.following, FollowState::Unknown);
    assert_eq!(follows(&s), ["+p1", "-p1"]);
}

/// Catches: Follow or Unfollow offered against the state, missing on a
/// reply or on the parent in its thread, or `ReplyInThread` where no thread
/// can start.
#[test]
fn thread_actions_listed() {
    let (s, _t) = thread_setup("tl-actions");
    let replies = add_thread(&s, "p1", 1, T0 + 200_000, &[BOB]);
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    room_obs.wait_timeline("the room's page", |t| row(t, "p1").is_some());
    let a = actions(&room, "p1");
    assert!(a.contains(&MessageAction::ReplyInThread));
    assert_eq!(has_follow(&a), (true, false));
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    obs.wait_timeline("the thread's page", |t| row(t, &replies[0]).is_some());
    let on_reply = actions(&th, &replies[0]);
    assert!(!on_reply.contains(&MessageAction::ReplyInThread));
    assert_eq!(has_follow(&on_reply), (true, false));
    let on_parent = actions(&th, "p1");
    assert!(!on_parent.contains(&MessageAction::ReplyInThread));
    assert_eq!(has_follow(&on_parent), (true, false));
    assert_eq!(follow(&th, "p1", true), Ok(()));
    assert_eq!(has_follow(&actions(&room, "p1")), (false, true));
    assert_eq!(has_follow(&actions(&th, &replies[0])), (false, true));
}

// --- the thread list --------------------------------------------------------

/// Catches: `type=all` or `count=0` sent, pages at the wrong offset, rows of
/// another room or rows the room hides, a preview with "you:" or the author,
/// a list that pages past its end or keeps a failed page.
#[test]
fn thread_list_filters_and_paging() {
    let (s, t) = thread_setup("tl-paging");
    for i in 0..30 {
        add_thread(
            &s,
            &format!("p{i:02}"),
            1,
            T0 + 200_000 + i * 10_000,
            &[BOB],
        );
    }
    // The newest thread is the user's own and long.
    let mut own = message(
        THREADS,
        "own",
        T0 + 900_000,
        (UID, "alice"),
        &format!("{}\n{}", "a".repeat(300), "b".repeat(300)),
    );
    own["tcount"] = json!(1);
    own["tlm"] = json!(iso(T0 + 901_000));
    own["replies"] = json!([UID]);
    put(&s, own);
    let mut other = message(MAIN, "other-room", T0, (BOB, "bob"), "x");
    other["tcount"] = json!(1);
    let mut command = message(THREADS, "command", T0, (BOB, "bob"), "x");
    command["t"] = json!("command");
    command["tcount"] = json!(1);
    let mut long_id = message(THREADS, &"i".repeat(300), T0, (BOB, "bob"), "x");
    long_id["tcount"] = json!(1);
    *t.list_extra.lock().unwrap() = vec![other, command, long_id];
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    t.list_fail.store(1, Ordering::SeqCst);
    // The first page is held while the answer's list is read: a fast failure
    // would end the loading first.
    let g = Gate::new();
    *t.list_gate.lock().unwrap() = Some(g.clone());
    let obs = ListRec::new();
    let list = thread_list(&room, ThreadFilter::All, "", &obs).unwrap();
    // The answer's list: loading, no rows.
    let first = list.snapshot().unwrap();
    assert!(first.loading && first.rows.is_empty());
    assert_eq!(first.rid, THREADS);
    assert_eq!(first.filter, ThreadFilter::All);
    g.open();
    let failed = obs.wait_list("the failed page", |l| l.error.is_some());
    assert!(!failed.loading && failed.rows.is_empty());
    assert_eq!(more(&list), Ok(true));
    let l = list.snapshot().unwrap();
    assert_eq!(l.error, None);
    // 3 refused or ignored, then 22 threads, newest reply first.
    assert_eq!(l.rows.len(), 22);
    assert_eq!(l.rows[0].id, "own");
    assert_eq!(l.rows[1].id, "p29");
    assert_eq!(l.total, 34);
    assert!(l.has_more);
    let own = &l.rows[0];
    assert!(own.author.is_me);
    // No "you:" (`preview.you`), one line, 400 characters.
    let text = preview_text(own);
    assert_eq!(text, format!("{} {}…", "a".repeat(300), "b".repeat(98)));
    assert_eq!(own.following, FollowState::Following);
    let pages = list_pages(&s);
    assert_eq!(pages.len(), 2);
    for p in &pages {
        assert_eq!(p.query_param("type"), None);
        assert_eq!(p.query_param("text"), None);
        assert_eq!(p.query_param("count").as_deref(), Some("25"));
        assert_eq!(p.query_param("offset").as_deref(), Some("0"));
        assert_eq!(p.query_param("rid").as_deref(), Some(THREADS));
    }
    assert_eq!(more(&list), Ok(true));
    let l = list.snapshot().unwrap();
    assert_eq!(l.rows.len(), 31);
    assert_eq!(l.rows[30].id, "p00");
    assert!(!l.has_more);
    assert_eq!(
        list_pages(&s)[2].query_param("offset").as_deref(),
        Some("25")
    );
    // At the end: nothing asked.
    assert_eq!(more(&list), Ok(false));
    assert_eq!(list_pages(&s).len(), 3);

    // The filters and the search.
    let following = ListRec::new();
    let _f = thread_list(&room, ThreadFilter::Following, "  ", &following).unwrap();
    let l = following.wait_list("following", loaded);
    assert_eq!(list_ids(&l), ["own"]);
    *t.list_unread.lock().unwrap() = vec!["p07".into()];
    let unread = ListRec::new();
    let _u = thread_list(&room, ThreadFilter::Unread, "", &unread).unwrap();
    assert_eq!(list_ids(&unread.wait_list("unread", loaded)), ["p07"]);
    let found = ListRec::new();
    let _s = thread_list(&room, ThreadFilter::All, "  PARENT p1 ", &found).unwrap();
    let l = found.wait_list("the search", loaded);
    assert_eq!(
        list_ids(&l)[..],
        [
            "p19", "p18", "p17", "p16", "p15", "p14", "p13", "p12", "p11", "p10"
        ]
    );
    let pages = list_pages(&s);
    let n = pages.len();
    assert_eq!(
        pages[n - 3].query_param("type").as_deref(),
        Some("following")
    );
    assert_eq!(pages[n - 3].query_param("text"), None);
    assert_eq!(pages[n - 2].query_param("type").as_deref(), Some("unread"));
    assert_eq!(pages[n - 1].query_param("type"), None);
    assert_eq!(
        pages[n - 1].query_param("text").as_deref(),
        Some("PARENT p1")
    );
}

/// Catches: a list that grows past 500 rows or offers more there.
#[test]
fn thread_list_holds_at_most_500() {
    let (s, _t) = thread_setup("tl-cap");
    for i in 0..530 {
        add_thread(&s, &format!("p{i:03}"), 0, T0 + 200_000 + i * 1000, &[BOB]);
    }
    // `add_thread` with no reply leaves `tcount` 0: a thread needs one.
    for (_, m) in s.rooms.history.lock().unwrap().get_mut(THREADS).unwrap() {
        if m["tcount"] == 0 {
            m["tcount"] = json!(1);
        }
    }
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    let obs = ListRec::new();
    let list = thread_list(&room, ThreadFilter::All, "", &obs).unwrap();
    obs.wait_list("the first page", |l| l.rows.len() == 25);
    let mut pages = 1;
    while more(&list) == Ok(true) {
        pages += 1;
        assert!(pages <= 20, "asked past 500 rows");
    }
    let l = list.snapshot().unwrap();
    assert_eq!(l.rows.len(), 500);
    assert_eq!(l.total, 530);
    assert!(!l.has_more);
    assert_eq!(list_pages(&s).len(), 20);
}

/// Catches: rows that miss a parent's new copy, take an older one, move, or
/// lose their unread mark; a new thread inserted.
#[test]
fn thread_list_is_live() {
    let (s, _t) = thread_setup("tl-live");
    add_thread(&s, "p1", 1, T0 + 200_000, &[BOB]);
    add_thread(&s, "p2", 1, T0 + 300_000, &[BOB]);
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    let obs = ListRec::new();
    let list = thread_list(&room, ThreadFilter::All, "", &obs).unwrap();
    let l = obs.wait_list("the page", |l| l.rows.len() == 2);
    assert_eq!(list_ids(&l), ["p2", "p1"]);
    let v = l.version;
    push_message(
        &s.mock,
        parent_frame("p1", T0 + 200_000, 3, &[BOB, UID], T0 + 700_000),
    );
    let l = obs.wait_list("the new copy", |l| list_row(l, "p1").replies == 3);
    let r = list_row(&l, "p1");
    assert_eq!(r.following, FollowState::Following);
    assert_eq!(r.last_reply_ms, Some(T0 + 203_000));
    assert_eq!(r.followers.len(), 2);
    assert_eq!(list_ids(&l), ["p2", "p1"]);
    assert!(l.version > v);
    // An older copy (a late frame) changes nothing.
    push_message(
        &s.mock,
        parent_frame("p1", T0 + 200_000, 1, &[BOB], T0 + 600_000),
    );
    // A new thread is not inserted.
    push_message(
        &s.mock,
        parent_frame("p9", T0 + 800_000, 1, &[BOB], T0 + 800_000),
    );
    room_obs.wait_timeline("both frames", |t| {
        row(t, "p9").is_some() && summary_following(t, "p1") == Some(FollowState::Following)
    });
    std::thread::sleep(QUIET);
    let l = list.snapshot().unwrap();
    assert_eq!(list_row(&l, "p1").replies, 3);
    assert_eq!(list_ids(&l), ["p2", "p1"]);
    // The subscription lists p1.
    let mut sub = sub_event(THREADS);
    sub["tunread"] = json!(["p1"]);
    sub["_updatedAt"] = json!({"$date": T0 + 900_000});
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", sub]),
    );
    let l = obs.wait_list("the mark", |l| list_row(l, "p1").unread.is_some());
    assert_eq!(list_row(&l, "p2").unread, None);
}

/// Catches: a list follow that leaves a row unchanged, accepts an id the
/// list does not show, or sends for it.
#[test]
fn thread_list_follow() {
    let (s, _t) = thread_setup("tl-list-follow");
    // p1 is older than the room's first page: only the list holds it.
    add_thread(&s, "p1", 1, T0 - 1_000_000, &[BOB]);
    add_thread(&s, "p2", 1, T0 + 200_000, &[BOB]);
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    room_obs.wait_timeline("the room's page", |t| row(t, "p2").is_some());
    let obs = ListRec::new();
    let list = thread_list(&room, ThreadFilter::All, "", &obs).unwrap();
    obs.wait_list("the page", |l| l.rows.len() == 2);
    room.detach();
    for id in ["p1", "p2"] {
        assert_eq!(follow_listed(&list, id, true), Ok(()));
        let r = list_row(&list.snapshot().unwrap(), id).clone();
        assert_eq!(r.following, FollowState::Following, "{id}");
        assert_eq!(r.follower_count, 2, "{id}");
        let faces: Vec<&str> = r.followers.iter().map(|p| p.user_id.as_str()).collect();
        assert_eq!(faces, [BOB, UID], "{id}");
        assert_eq!(follow_listed(&list, id, false), Ok(()));
        let r = list_row(&list.snapshot().unwrap(), id).clone();
        assert_eq!(r.following, FollowState::NotFollowing, "{id}");
        assert_eq!(r.follower_count, 1, "{id}");
    }
    assert_eq!(follows(&s), ["+p1", "-p1", "+p2", "-p2"]);
    assert_eq!(
        follow_listed(&list, "nope", true),
        Err(refused(Refusal::MessageGone))
    );
    assert_eq!(
        follow_listed(&list, &"p".repeat(300), true),
        Err(refused(Refusal::MessageGone))
    );
    // A row of the room that the list does not show.
    assert_eq!(
        follow_listed(&list, &mid(THREADS, 60), true),
        Err(refused(Refusal::MessageGone))
    );
    assert_eq!(follows(&s).len(), 4);
    assert_eq!(fetches(&s, "p1"), 0);
}

/// A follow from a room, a thread and a list: an answer that was lost leaves
/// the outcome open, a connection never made is `NotConnected`; no bell
/// changes. Seen red with `of_action` in place of `of_write` (the second).
#[test]
fn a_follow_without_an_answer_says_whether_it_may_have_happened() {
    let (s, _t) = thread_setup("tl-follow-outcome");
    add_thread(&s, "p1", 1, T0 + 200_000, &[BOB]);
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    room_obs.wait_timeline("the room's page", |t| row(t, "p1").is_some());
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    obs.wait_timeline("the thread's page", loaded_thread);
    let list_obs = ListRec::new();
    let list = thread_list(&room, ThreadFilter::All, "", &list_obs).unwrap();
    list_obs.wait_list("the list", |l| l.rows.iter().any(|r| r.id == "p1"));
    let follow_all = || {
        [
            follow(&room, "p1", true),
            follow(&th, "p1", true),
            follow_listed(&list, "p1", true),
        ]
    };
    s.mock
        .route("POST", "/api/v1/chat.followMessage", Reply::cut());
    for r in follow_all() {
        let e = r.unwrap_err();
        assert!(e.may_have_happened(), "{e:?}");
    }
    s.mock.close();
    for r in follow_all() {
        assert_eq!(r, Err(FfiError::NotConnected));
    }
    assert_eq!(follows(&s).len(), 3);
    assert_eq!(
        summary_following(&room.snapshot(), "p1"),
        Some(FollowState::NotFollowing)
    );
    assert_eq!(
        list_row(&list.snapshot().unwrap(), "p1").following,
        FollowState::NotFollowing
    );
}

/// Catches (O14): a listed thread whose parent the room does not hold that
/// waits for a `chat.getMessage` before the open answers.
#[test]
fn open_from_the_thread_list_fetches_nothing_first() {
    let (s, t) = thread_setup("tl-open");
    add_thread(&s, "p1", 2, T0 - 1_000_000, &[BOB]);
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    room_obs.wait_timeline("the room's page", first_page);
    assert!(row(&room.snapshot(), "p1").is_none());
    let obs = ListRec::new();
    let _list = thread_list(&room, ThreadFilter::All, "", &obs).unwrap();
    obs.wait_list("the page", |l| l.rows.len() == 1);
    let g = Gate::new();
    t.message_gate
        .lock()
        .unwrap()
        .insert("p1".into(), g.clone());
    let th_obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &th_obs).unwrap();
    assert_eq!(th.tmid().as_deref(), Some("p1"));
    assert_eq!(th.snapshot().thread.unwrap().parent, None);
    // The parent is asked for after the answer.
    s.mock.wait_request(|r| {
        r.is("GET", "/api/v1/chat.getMessage") && r.query_param("msgId").as_deref() == Some("p1")
    });
    g.open();
    th_obs.wait_timeline("the parent", |t| {
        t.thread.as_ref().is_some_and(|i| i.parent.is_some()) && loaded_thread(t)
    });
    assert_eq!(fetches(&s, "p1"), 1);
}

/// Catches: the search text in a log line or an error, or an over-long one
/// sent.
#[test]
fn thread_list_search_text_stays_private() {
    let logs = logs();
    let (s, t) = thread_setup("tl-private");
    // A listed parent whose text and author's name must stay out too.
    const PARENT: &str = "parent-secret-55e1";
    const NAME: &str = "bob-secret-name-9a";
    let mut p = message(THREADS, "p1", T0 + 200_000, (BOB, NAME), PARENT);
    p["tcount"] = json!(1);
    p["replies"] = json!([BOB]);
    put(&s, p);
    const SECRET: &str = "Search-Secret-7c1d";
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    t.list_fail.store(1, Ordering::SeqCst);
    let obs = ListRec::new();
    let list = thread_list(&room, ThreadFilter::Following, SECRET, &obs).unwrap();
    let l = obs.wait_list("the failed page", |l| l.error.is_some());
    wait_log(&logs, &s.account.server_id(), "thread list page failed");
    assert_eq!(
        list_pages(&s)[0].query_param("text").as_deref(),
        Some(SECRET)
    );
    let long = format!("{SECRET}{}", "y".repeat(1000));
    let too_long = thread_list(&room, ThreadFilter::All, &long, &ListRec::new()).err();
    assert!(matches!(too_long, Some(FfiError::InvalidArgument { .. })));
    // 1,000 characters after the trim are taken.
    let most = format!(" {} ", "z".repeat(1000));
    assert!(thread_list(&room, ThreadFilter::All, &most, &ListRec::new()).is_ok());
    assert_eq!(more(&list), Ok(true));
    // A list that shows the parent, and a follow from it.
    let shown = ListRec::new();
    let all = thread_list(&room, ThreadFilter::All, "", &shown).unwrap();
    shown.wait_list("the row", |l| l.rows.len() == 1);
    assert_eq!(follow_listed(&all, "p1", true), Ok(()));
    wait_log(&logs, &s.account.server_id(), "thread list opened");
    let errors = format!("{:?} {:?}", l.error, too_long);
    for out in logs.flushed().iter().chain([&errors]) {
        for secret in [SECRET, PARENT, NAME] {
            assert!(!out.contains(secret), "{secret} in {out}");
        }
    }
}

/// Catches: a list left open after its room went or the account signed
/// out, a `load_more` caller left waiting, the room kept open after the
/// list's detach.
#[test]
fn thread_list_ends() {
    // Detached: the room closes with it; a waiting caller is answered.
    let (s, t) = thread_setup("tl-detach");
    add_thread(&s, "p1", 1, T0 + 200_000, &[BOB]);
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    room_obs.wait_timeline("the room's page", first_page);
    let obs = ListRec::new();
    let list = thread_list(&room, ThreadFilter::All, "", &obs).unwrap();
    obs.wait_list("the page", |l| l.rows.len() == 1 && !l.has_more);
    // A second list whose `load_more` waits for a held page.
    t.list_fail.store(1, Ordering::SeqCst);
    let second = ListRec::new();
    let held = thread_list(&room, ThreadFilter::All, "", &second).unwrap();
    second.wait_list("the failed page", |l| l.error.is_some());
    let subs = room_subs(&s.mock, THREADS);
    room.detach();
    std::thread::sleep(QUIET);
    assert!(subs.iter().all(|id| !unsubscribed(&s.mock, id)));
    let g = Gate::new();
    *t.list_gate.lock().unwrap() = Some(g.clone());
    let pages = list_pages(&s).len();
    let waiting = {
        let held = held.clone();
        std::thread::spawn(move || more(&held))
    };
    wait_until("the held page", || list_pages(&s).len() == pages + 1);
    held.detach();
    assert_eq!(waiting.join().unwrap(), Err(FfiError::UnknownRoom));
    g.open();
    list.detach();
    assert_eq!(more(&list), Err(FfiError::UnknownRoom));
    wait_until("the room's streams end", || {
        subs.iter().all(|id| unsubscribed(&s.mock, id))
    });
    assert!(obs.closed().is_empty());

    // The room goes.
    let (s, _t) = thread_setup("tl-gone");
    add_thread(&s, "p1", 1, T0 + 200_000, &[BOB]);
    let room = open(&s.account, THREADS, &RoomRec::new()).unwrap();
    let obs = ListRec::new();
    let list = thread_list(&room, ThreadFilter::All, "", &obs).unwrap();
    obs.wait_list("the page", |l| l.rows.len() == 1);
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["removed", sub_event(THREADS)]),
    );
    obs.wait("on_closed", |s| s.closed.first().copied());
    assert_eq!(obs.closed(), [RoomClosedReason::Gone]);
    assert_eq!(more(&list), Err(FfiError::UnknownRoom));

    // The account signs out.
    let (s, _t) = thread_setup("tl-out");
    add_thread(&s, "p1", 1, T0 + 200_000, &[BOB]);
    let room = open(&s.account, THREADS, &RoomRec::new()).unwrap();
    let obs = ListRec::new();
    let list = thread_list(&room, ThreadFilter::All, "", &obs).unwrap();
    obs.wait_list("the page", |l| l.rows.len() == 1);
    s.mock.accept_token(false);
    s.mock.kill();
    s.rec
        .wait_state("signed out", signed_out(SignedOutReason::SessionExpired));
    obs.wait("on_closed", |s| s.closed.first().copied());
    assert_eq!(obs.closed(), [RoomClosedReason::SignedOut]);
    assert_eq!(more(&list), Err(FfiError::UnknownRoom));
    let lists = obs.lists();
    std::thread::sleep(QUIET);
    assert_eq!(obs.lists(), lists);
}

/// Catches: a thread list page, a subscription change or a parent after a
/// follow in the real server's shape (dev server, `fixtures/f4b/`) that does
/// not parse into rows, marks and the bell.
#[test]
fn real_payloads_make_list_rows() {
    let (s, t) = thread_setup("tl-fixtures");
    // Moved into the mock's room, alice as the mock's user.
    let read = |name: &str| -> Value {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/f4b")
            .join(name);
        let text = std::fs::read_to_string(path)
            .unwrap()
            .replace("6b1943469e868253c32bdd85", THREADS)
            .replace("Er3h8XYKahaopbSA7", UID);
        serde_json::from_str(&text).unwrap()
    };
    let page = read("threads_list.json");
    let own = page["threads"][0]["_id"].as_str().unwrap().to_owned();
    let bobs = page["threads"][1]["_id"].as_str().unwrap().to_owned();
    *t.list_reply.lock().unwrap() = Some(Reply::json(200, page));
    let room = open(&s.account, THREADS, &RoomRec::new()).unwrap();
    let obs = ListRec::new();
    let list = thread_list(&room, ThreadFilter::All, "", &obs).unwrap();
    let l = obs.wait_list("the page", |l| l.rows.len() == 2);
    assert_eq!(list_ids(&l), [own.as_str(), bobs.as_str()]);
    assert_eq!(l.total, 2);
    assert!(!l.has_more);
    let r = list_row(&l, &own);
    assert!(r.author.is_me);
    assert_eq!(r.following, FollowState::Following);
    assert_eq!(r.follower_count, 2);
    assert_eq!(preview_text(r), "alice's own parent");
    let r = list_row(&l, &bobs);
    assert_eq!(r.following, FollowState::NotFollowing);
    assert_eq!(r.replies, 1);
    assert_eq!(preview_text(r), "fixture parent with bold text");
    // The subscription lists alice's thread.
    let mut sub = read("subscription_listing.json")["subscription"].clone();
    sub["_id"] = sub_event(THREADS)["_id"].clone();
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", sub]),
    );
    let l = obs.wait_list("the mark", |l| list_row(l, &own).unread.is_some());
    assert_eq!(list_row(&l, &bobs).unread, None);
    // The parent as the server has it after alice's follow.
    push_message(&s.mock, read("parent_after_follow.json")["message"].clone());
    let l = obs.wait_list("the follow", |l| {
        list_row(l, &bobs).following == FollowState::Following
    });
    assert_eq!(list_row(&l, &bobs).follower_count, 2);
    drop(list);
}

// --- fix round (review L2 to L6, X8 to X10) ----------------------------------

/// Catches (L2): list rows that keep the author's name, or that of a user
/// mentioned in the preview, of the real-names preference they were built
/// under.
#[test]
fn list_rows_follow_real_names() {
    let (s, _t) = thread_setup("tl-real-names");
    let mut p = message(THREADS, "p1", T0 + 200_000, (BOB, "bob"), "parent p1");
    p["u"]["name"] = json!("Bob Builder");
    p["md"] = json!([{"type": "PARAGRAPH", "value": [
        {"type": "MENTION_USER", "value": {"type": "PLAIN_TEXT", "value": "nadia"}},
        {"type": "PLAIN_TEXT", "value": " parent p1"}]}]);
    p["mentions"] = json!([{"_id": "u-nadia", "username": "nadia", "name": "Nadia Ali"}]);
    p["tcount"] = json!(1);
    p["tlm"] = json!(iso(T0 + 201_000));
    p["replies"] = json!([BOB]);
    put(&s, p);
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    room_obs.wait_timeline("the room's page", |t| row(t, "p1").is_some());
    let list_obs = ListRec::new();
    let list = thread_list(&room, ThreadFilter::All, "", &list_obs).unwrap();
    let l = list_obs.wait_list("the list", |l| l.rows.iter().any(|r| r.id == "p1"));
    let before = row(&room.snapshot(), "p1").unwrap().author.name.clone();
    assert_eq!(list_row(&l, "p1").author.name, before);
    for _ in 0..2 {
        let shown = list_row(&list.snapshot().unwrap(), "p1")
            .author
            .name
            .clone();
        let mut prefs = s.rk.room_list_prefs();
        prefs.real_names = Some(shown == "bob");
        s.rk.set_room_list_prefs(prefs);
        let rt = room_obs.wait_timeline("the room row with the other name", |t| {
            row(t, "p1").is_some_and(|r| r.author.name != shown)
        });
        let now = row(&rt, "p1").unwrap().author.name.clone();
        assert!(["bob", "Bob Builder"].contains(&now.as_str()), "{now}");
        let l = list_obs.wait_list("the list row with the other name", |l| {
            list_row(l, "p1").author.name == now
        });
        let preview = if now == "bob" {
            "@nadia parent p1"
        } else {
            "@Nadia Ali parent p1"
        };
        assert_eq!(preview_text(list_row(&l, "p1")), preview);
    }
}

/// Catches (L3): a list row of a removed parent refused, or refused only
/// while the room's timeline holds its removed copy; more than one request.
#[test]
fn removed_parent_follows_from_the_list() {
    let (s, _t) = thread_setup("tl-removed");
    // p1 is older than the room's first page, p2 in it: both removed with
    // their replies kept.
    add_thread(&s, "p1", 1, T0 - 1_000_000, &[BOB]);
    add_thread(&s, "p2", 1, T0 + 200_000, &[BOB]);
    for (_, m) in s.rooms.history.lock().unwrap().get_mut(THREADS).unwrap() {
        if m["_id"] == "p1" || m["_id"] == "p2" {
            m["t"] = json!("rm");
            m["msg"] = json!("");
        }
    }
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    let rt = room_obs.wait_timeline("the room's page", |t| row(t, "p2").is_some());
    assert_eq!(row(&rt, "p2").unwrap().body, MessageBody::Removed);
    assert!(row(&rt, "p1").is_none());
    let obs = ListRec::new();
    let list = thread_list(&room, ThreadFilter::All, "", &obs).unwrap();
    obs.wait_list("the page", |l| l.rows.len() == 2);
    // The room handle keeps its refusal.
    assert_eq!(
        follow(&room, "p2", true),
        Err(refused(Refusal::MessageGone))
    );
    assert!(follows(&s).is_empty());
    for id in ["p1", "p2"] {
        assert_eq!(follow_listed(&list, id, true), Ok(()), "{id}");
        assert_eq!(
            list_row(&list.snapshot().unwrap(), id).following,
            FollowState::Following,
            "{id}"
        );
    }
    assert_eq!(follows(&s), ["+p1", "+p2"]);
}

/// Catches (L5): a `load_more` sent while the server has threads off.
#[test]
fn load_more_refuses_threads_off() {
    let (s, _t) = thread_setup("tl-more-off");
    for i in 0..30 {
        add_thread(
            &s,
            &format!("p{i:03}"),
            1,
            T0 + 200_000 + i * 10_000,
            &[BOB],
        );
    }
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    let obs = ListRec::new();
    let list = thread_list(&room, ThreadFilter::All, "", &obs).unwrap();
    obs.wait_list("the first page", |l| l.rows.len() == 25 && l.has_more);
    s.mock.stream(
        "stream-notify-all",
        "public-settings-changed",
        json!(["updated", {"_id": "Threads_enabled", "value": false}]),
    );
    room_obs.wait_timeline("threads off", |t| !t.header.threads);
    let pages = list_pages(&s).len();
    assert_eq!(more(&list), Err(refused(Refusal::ThreadsOff)));
    assert_eq!(list_pages(&s).len(), pages);
}

/// Catches (L4): a page that adds no row answered `false` or ending the
/// list.
#[test]
fn load_more_page_without_rows() {
    let (s, t) = thread_setup("tl-empty-page");
    for i in 0..30 {
        add_thread(
            &s,
            &format!("p{i:03}"),
            1,
            T0 + 200_000 + i * 10_000,
            &[BOB],
        );
    }
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    let obs = ListRec::new();
    let list = thread_list(&room, ThreadFilter::All, "", &obs).unwrap();
    obs.wait_list("the first page", |l| l.rows.len() == 25 && !l.loading);
    // 25 threads of another room: every one left out.
    let others: Vec<Value> = (0..25)
        .map(|i| {
            let mut x = message(OTHER, &format!("x{i:03}"), T0 + 100_000, (BOB, "bob"), "x");
            x["tcount"] = json!(1);
            x
        })
        .collect();
    *t.list_reply.lock().unwrap() = Some(Reply::json(
        200,
        json!({"threads": others, "count": 25, "offset": 25, "total": 80, "success": true}),
    ));
    assert_eq!(more(&list), Ok(true));
    let l = list.snapshot().unwrap();
    assert_eq!(l.rows.len(), 25);
    assert!(l.has_more);
    assert_eq!(list_pages(&s).len(), 2);
}

/// Catches (X9): a thread bumped between two pages that the second page
/// repeats becomes a second row.
#[test]
fn bumped_thread_repeats_no_row() {
    let (s, _t) = thread_setup("tl-dedup");
    for i in 0..30 {
        add_thread(
            &s,
            &format!("p{i:03}"),
            1,
            T0 + 200_000 + i * 10_000,
            &[BOB],
        );
    }
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    let obs = ListRec::new();
    let list = thread_list(&room, ThreadFilter::All, "", &obs).unwrap();
    let l = obs.wait_list("the first page", |l| l.rows.len() == 25);
    assert_eq!(l.rows.last().unwrap().id, "p005");
    for (_, m) in s.rooms.history.lock().unwrap().get_mut(THREADS).unwrap() {
        if m["_id"] == "p000" {
            m["tlm"] = json!(iso(T0 + 900_000));
        }
    }
    assert_eq!(more(&list), Ok(true));
    let l = list.snapshot().unwrap();
    let mut ids = list_ids(&l);
    let n = ids.len();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), n, "a row twice");
    assert_eq!(n, 29);
}

/// Catches (X8): a page that crosses 500 rows (a left-out row shifted the
/// pages) kept whole.
#[test]
fn page_crossing_500_is_cut() {
    let (s, t) = thread_setup("tl-cap-cross");
    for i in 0..530 {
        add_thread(&s, &format!("p{i:03}"), 0, T0 + 200_000 + i * 1000, &[BOB]);
    }
    for (_, m) in s.rooms.history.lock().unwrap().get_mut(THREADS).unwrap() {
        if m["tcount"] == 0 {
            m["tcount"] = json!(1);
        }
    }
    let mut x = message(OTHER, "x-other", T0 + 900_000, (BOB, "bob"), "other");
    x["tcount"] = json!(1);
    t.list_extra.lock().unwrap().push(x);
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    let obs = ListRec::new();
    let list = thread_list(&room, ThreadFilter::All, "", &obs).unwrap();
    obs.wait_list("the first page", |l| l.rows.len() == 24);
    let mut pages = 1;
    while more(&list) == Ok(true) {
        pages += 1;
        assert!(pages <= 21, "asked past 500 rows");
    }
    let l = list.snapshot().unwrap();
    assert_eq!(pages, 21);
    assert_eq!(l.rows.len(), 500);
    assert!(!l.has_more);
}

/// Catches (X10): a follow that patches the room's copy only, so that an
/// open thread whose parent the room does not hold shows the old bell when
/// the call returns.
#[test]
fn follow_patches_a_parent_outside_the_room_page() {
    let (s, _t) = thread_setup("tl-follow-outside");
    let tmid = mid(THREADS, 0);
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, &tmid, &obs).unwrap();
    obs.wait_timeline("the thread", |t| {
        loaded_thread(t) && t.thread.as_ref().is_some_and(|i| i.following.is_some())
    });
    assert_eq!(
        th.snapshot().thread.unwrap().following,
        Some(FollowState::NotFollowing)
    );
    assert_eq!(follow(&th, &tmid, true), Ok(()));
    assert_eq!(
        th.snapshot().thread.unwrap().following,
        Some(FollowState::Following)
    );
}
