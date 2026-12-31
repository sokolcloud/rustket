//! Threads (`Account.open_thread` and thread handles, design F4 part 1):
//! opening by a parent or a reply, the refusals, the room kept open under a
//! thread, pages, the parent fetch, replies, the actions, the mark by call,
//! the read rule, and the end of a thread, against the mock server of
//! `support/mock_rc.rs` with the rooms of `support/rooms.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use rustket_ffi::{
    Delivery, ErrorKind, FfiError, FollowState, MessageAction, MessageBody, Refusal,
    RoomClosedReason, SignedOutReason, TextValue, TimelineSnapshot,
};
use serde_json::{Value, json};
use support::account::*;
use support::mock_rc::{Gate, Reply, UID, WAIT};
use support::rooms::*;

/// A window in which something must not happen (never decides a wait).
const QUIET: Duration = Duration::from_millis(300);

fn refused(refusal: Refusal) -> FfiError {
    FfiError::Refused { refusal }
}

/// Stores `m` in the history (before the room or thread is loaded).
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
/// a second after it; returns the replies' ids, oldest first.
fn add_thread(s: &Setup, id: &str, n: usize, ts: i64) -> Vec<String> {
    let mut p = message(THREADS, id, ts, (BOB, "bob"), &format!("parent {id}"));
    p["tcount"] = json!(n);
    p["tlm"] = json!(iso(ts + n as i64 * 1000));
    p["replies"] = json!([BOB]);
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

fn ids(t: &TimelineSnapshot) -> Vec<&str> {
    t.rows.iter().map(|r| r.id.as_str()).collect()
}

fn thread_pages(s: &Setup) -> usize {
    s.mock
        .requests_to("GET", "/api/v1/chat.getThreadMessages")
        .len()
}

fn fetches(s: &Setup, id: &str) -> usize {
    s.mock
        .requests_to("GET", "/api/v1/chat.getMessage")
        .iter()
        .filter(|r| r.query_param("msgId").as_deref() == Some(id))
        .count()
}

fn reads(s: &Setup) -> Vec<String> {
    s.mock
        .requests_to("POST", "/api/v1/chat.readThread")
        .iter()
        .map(|r| r.json()["tmid"].as_str().unwrap_or_default().to_owned())
        .collect()
}

fn loaded(t: &TimelineSnapshot) -> bool {
    t.first_page_loaded && !t.loading_before
}

fn mark(room: &Arc<rustket_ffi::Room>) -> Result<(), FfiError> {
    mark_read(room, false)
}

// --- opening ----------------------------------------------------------------

/// Catches: an answer before the thread snapshot, a fetch of a held parent,
/// pages in the wrong order or size.
#[test]
fn open_by_parent_publishes_before_the_answer() {
    let (s, _t) = thread_setup("t-open");
    let replies = add_thread(&s, "p1", 3, T0 + 200_000);
    let room_obs = RoomRec::new();
    let _room = open(&s.account, THREADS, &room_obs).unwrap();
    room_obs.wait_timeline("the room's first page", |t| row(t, "p1").is_some());
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    assert_eq!(th.tmid().as_deref(), Some("p1"));
    assert_eq!(th.rid(), THREADS);
    let first = th.snapshot();
    let info = first
        .thread
        .as_ref()
        .expect("a thread snapshot at the answer");
    assert_eq!(info.tmid, "p1");
    assert_eq!(info.parent.as_ref().unwrap().id, "p1");
    assert_eq!(
        info.title.args[0].value,
        TextValue::Text {
            value: "parent p1".into()
        }
    );
    let t = obs.wait_timeline("the first page", loaded);
    assert_eq!(ids(&t), replies);
    assert!(!t.has_more_before);
    assert_eq!(t.thread.as_ref().unwrap().replies, 3);
    assert_eq!(t.unread_divider_id, None);
    let pages = s.mock.requests_to("GET", "/api/v1/chat.getThreadMessages");
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].query_param("count").as_deref(), Some("50"));
    assert_eq!(pages[0].query_param("offset").as_deref(), Some("0"));
    assert_eq!(fetches(&s, "p1"), 0);
    // The room handle is not a thread handle.
    assert_eq!(_room.tmid(), None);
}

/// Catches: a reply id opened as a thread of its own, the parent fetched
/// before the answer, `following` / `also_send_default` guessed early.
#[test]
fn open_by_reply_opens_its_parent() {
    let (s, t) = thread_setup("t-reply");
    let replies = add_thread(&s, "p1", 2, T0 + 200_000);
    let parent_gate = Gate::new();
    t.message_gate
        .lock()
        .unwrap()
        .insert("p1".into(), parent_gate.clone());
    let page_gate = Gate::new();
    *t.page_gate.lock().unwrap() = Some(page_gate.clone());
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, &replies[1], &obs).unwrap();
    assert_eq!(th.tmid().as_deref(), Some("p1"));
    assert_eq!(fetches(&s, &replies[1]), 1);
    let info = th.snapshot().thread.unwrap();
    assert_eq!(info.tmid, "p1");
    assert_eq!(info.parent, None);
    assert_eq!(info.following, None);
    // Neither the parent's count nor a page is in: no default yet.
    assert_eq!(info.also_send_default, None);
    s.mock.wait_request(|r| {
        r.is("GET", "/api/v1/chat.getMessage") && r.query_param("msgId").as_deref() == Some("p1")
    });
    page_gate.open();
    parent_gate.open();
    let t = obs.wait_timeline("the parent", |t| {
        t.thread.as_ref().is_some_and(|i| i.parent.is_some())
    });
    let info = t.thread.unwrap();
    assert_eq!(info.following, Some(FollowState::NotFollowing));
    assert_eq!(info.also_send_default, Some(false));
    assert_eq!(fetches(&s, "p1"), 1);
    obs.wait_timeline("the replies", |t| {
        loaded(t) && row(t, &replies[0]).is_some()
    });
    // A second open by a reply now held needs no request.
    let obs2 = RoomRec::new();
    let th2 = open_thread(&s.account, THREADS, &replies[0], &obs2).unwrap();
    assert_eq!(th2.tmid().as_deref(), Some("p1"));
    assert_eq!(fetches(&s, &replies[0]), 0);
}

/// Catches: an answer before the fetched parent is in the snapshot.
#[test]
fn open_unknown_parent_fetches_it_first() {
    let (s, _t) = thread_setup("t-unknown");
    add_thread(&s, "p1", 0, T0 + 200_000);
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    let info = th.snapshot().thread.unwrap();
    assert_eq!(info.parent.unwrap().id, "p1");
    assert_eq!(info.following, Some(FollowState::NotFollowing));
    // No reply yet, preference `default`.
    assert_eq!(info.also_send_default, Some(true));
    assert_eq!(fetches(&s, "p1"), 1);
}

/// Catches: refusals out of order, a request for an id that cannot be one,
/// and anything opened after a refusal.
#[test]
fn open_refusals() {
    let (s, t) = thread_setup("t-refused");
    add_thread(&s, "p1", 1, T0 + 200_000);
    let obs = RoomRec::new();
    let try_open = |rid: &str, id: &str| open_thread(&s.account, rid, id, &obs).err();
    let long = "x".repeat(300);
    assert_eq!(
        try_open(THREADS, &long),
        Some(refused(Refusal::MessageGone))
    );
    assert_eq!(
        try_open(THREADS, "nope"),
        Some(refused(Refusal::MessageGone))
    );
    // A message of another room.
    assert_eq!(
        try_open(THREADS, &mid(MAIN, 3)),
        Some(refused(Refusal::MessageGone))
    );
    assert_eq!(try_open("r-nope", "p1"), Some(FfiError::UnknownRoom));
    // A reply whose `tmid` is 300 bytes: the core refuses the record the
    // server sends for it.
    let mut r = message(THREADS, "long-tmid", T0 + 300_000, (BOB, "bob"), "x");
    r["tmid"] = json!(long);
    put(&s, r);
    assert_eq!(
        try_open(THREADS, "long-tmid"),
        Some(FfiError::Server {
            reason: "the server sent a record that is too large to load".into()
        })
    );
    let replies = |reply: Reply| {
        t.message_reply.lock().unwrap().insert("p1".into(), reply);
        try_open(THREADS, "p1")
    };
    assert_eq!(
        replies(Reply::json(
            400,
            json!({"success": false, "error": "not allowed [error-not-allowed]", "errorType": "error-not-allowed"})
        )),
        Some(refused(Refusal::NotAllowed))
    );
    assert_eq!(
        replies(Reply::raw(403, "text/html", "<html>proxy</html>")),
        Some(refused(Refusal::Other))
    );
    assert!(matches!(
        replies(Reply::rate_limited(30_000)),
        Some(FfiError::RateLimited { .. })
    ));
    // A failed own message is not on the server.
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    room_obs.wait_timeline("the first page", first_page);
    s.rooms.send_fail.store(1, Ordering::SeqCst);
    let failed = send(&room, "will fail").unwrap();
    room_obs.wait_timeline("failed", |t| {
        row(t, &failed).is_some_and(|r| matches!(r.delivery, Delivery::Failed { .. }))
    });
    assert_eq!(try_open(THREADS, &failed), Some(refused(Refusal::NotSent)));
    // Nothing was opened after any refusal.
    assert_eq!(thread_pages(&s), 0);
    assert_eq!(fetches(&s, &long), 0);
    assert_eq!(fetches(&s, "long-tmid"), 1);
    assert!(obs.timelines() == 0);
}

/// Catches: an open past threads turned off on the server.
#[test]
fn open_refused_when_threads_are_off() {
    let mock = support::mock_rc::MockRc::start();
    let rooms = RoomsMock::install(&mock);
    mock.set_setting("Threads_enabled", json!(false));
    let (_rk, account, _dirs) = account_on(&mock, "t-off");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    let _t = ThreadRoutes::install(&mock, &rooms);
    let obs = RoomRec::new();
    assert_eq!(
        open_thread(&account, THREADS, &mid(THREADS, 0), &obs).err(),
        Some(refused(Refusal::ThreadsOff))
    );
    assert!(
        mock.requests_to("GET", "/api/v1/chat.getMessage")
            .is_empty()
    );
}

/// Catches: an open that resolves into a room that went, an account that
/// signed out or threads turned off meanwhile; a reply left unanswered.
#[test]
fn open_rechecks_after_the_fetch() {
    let (s, t) = thread_setup("t-recheck");
    add_thread(&s, "p1", 1, T0 + 200_000);
    let spawn_open = |id: &str| {
        let (a, id) = (s.account.clone(), id.to_owned());
        std::thread::spawn(move || {
            let obs = RoomRec::new();
            call("open_thread", async move {
                a.open_thread(THREADS.into(), id, obs).await.err()
            })
        })
    };
    let held = |id: &str| {
        let g = Gate::new();
        t.message_gate.lock().unwrap().insert(id.into(), g.clone());
        g
    };
    // Threads turned off while the fetch is held, then released.
    let g = held("p1");
    let pending = spawn_open("p1");
    s.mock
        .wait_request(|r| r.is("GET", "/api/v1/chat.getMessage"));
    s.mock.stream(
        "stream-notify-all",
        "public-settings-changed",
        json!(["updated", {"_id": "Threads_enabled", "value": false}]),
    );
    wait_until("threads off in the header", || {
        let o = RoomRec::new();
        let r = open(&s.account, THREADS, &o).unwrap();
        !r.snapshot().header.threads
    });
    g.open();
    assert_eq!(pending.join().unwrap(), Some(refused(Refusal::ThreadsOff)));
    s.mock.stream(
        "stream-notify-all",
        "public-settings-changed",
        json!(["updated", {"_id": "Threads_enabled", "value": true}]),
    );
    wait_until("threads on again", || {
        let o = RoomRec::new();
        let r = open(&s.account, THREADS, &o).unwrap();
        r.snapshot().header.threads
    });
    // The room removed while held: answered without the release.
    let g2 = held("p1-r000");
    let pending = spawn_open("p1-r000");
    wait_until("the held fetch", || fetches(&s, "p1-r000") == 1);
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["removed", sub_event(THREADS)]),
    );
    assert_eq!(pending.join().unwrap(), Some(FfiError::UnknownRoom));
    g2.open();
    assert_eq!(thread_pages(&s), 0);
}

/// Catches: an `Opening` that outlives a sign-out (its reply dropped) or
/// opens after it.
#[test]
fn open_answered_by_a_sign_out() {
    let (s, t) = thread_setup("t-recheck-out");
    add_thread(&s, "p1", 1, T0 + 200_000);
    let g = Gate::new();
    t.message_gate
        .lock()
        .unwrap()
        .insert("p1".into(), g.clone());
    let a = s.account.clone();
    let open = std::thread::spawn(move || {
        let obs = RoomRec::new();
        call("open_thread", async move {
            a.open_thread(THREADS.into(), "p1".into(), obs).await.err()
        })
    });
    s.mock
        .wait_request(|r| r.is("GET", "/api/v1/chat.getMessage"));
    s.mock.accept_token(false);
    s.mock.kill();
    s.rec
        .wait_state("signed out", signed_out(SignedOutReason::SessionExpired));
    assert_eq!(open.join().unwrap(), Some(FfiError::NotSignedIn));
    g.open();
    assert_eq!(thread_pages(&s), 0);
}

/// Catches: a thread without its room's watch, or a room left open after
/// its last thread.
#[test]
fn open_without_the_room_keeps_it_open() {
    let (s, _t) = thread_setup("t-kept");
    add_thread(&s, "p1", 1, T0 + 200_000);
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    let streams = rocketchat::session::room_subscriptions(THREADS, false).len();
    wait_until("the room's streams", || {
        room_subs(&s.mock, THREADS).len() >= streams
    });
    s.mock.wait_request(|r| {
        r.is("GET", "/api/v1/rooms.history") && r.query_param("roomId").as_deref() == Some(THREADS)
    });
    let subs = room_subs(&s.mock, THREADS);
    th.detach();
    wait_until("the room's streams end", || {
        subs.iter().all(|id| unsubscribed(&s.mock, id))
    });
}

/// Catches: the room closed (watch dropped) under an open thread when its
/// last room handle goes.
#[test]
fn room_handle_closing_keeps_the_threads_room() {
    let (s, _t) = thread_setup("t-kept-room");
    add_thread(&s, "p1", 1, T0 + 200_000);
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    room_obs.wait_timeline("the first page", first_page);
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    obs.wait_timeline("the thread's page", loaded);
    let subs = room_subs(&s.mock, THREADS);
    room.detach();
    std::thread::sleep(QUIET);
    assert!(subs.iter().all(|id| !unsubscribed(&s.mock, id)));
    let mut live = live_message(THREADS, "p1-live", T0 + 400_000, "live reply");
    live["tmid"] = json!("p1");
    push_message(&s.mock, live);
    obs.wait_timeline("the live reply", |t| row(t, "p1-live").is_some());
    // A room handle on the kept room gets its snapshot again.
    let again_obs = RoomRec::new();
    let again = open(&s.account, THREADS, &again_obs).unwrap();
    assert!(!again.snapshot().rows.is_empty() || again.snapshot().loading_before);
    again.detach();
    th.detach();
    wait_until("the room's streams end", || {
        subs.iter().all(|id| unsubscribed(&s.mock, id))
    });
}

/// Catches: a kept room's watch not renewed after a suspension, or an open
/// thread that loads neither its first page nor its parent again when the
/// room's history is reset (`threads::on_reconnect`, `threads::room_reset`).
#[test]
fn reconnect_reloads_the_thread() {
    let (s, _t) = thread_setup("t-reconnect");
    add_thread(&s, "p1", 1, T0 + 200_000);
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    obs.wait_timeline("the thread's page", loaded);
    let streams = rocketchat::session::room_subscriptions(THREADS, false).len();
    wait_until("the room's streams", || {
        room_subs(&s.mock, THREADS).len() >= streams
    });
    let before = room_subs(&s.mock, THREADS).len();
    let first_pages = || {
        s.mock
            .requests_to("GET", "/api/v1/chat.getThreadMessages")
            .iter()
            .filter(|r| r.query_param("offset").as_deref() == Some("0"))
            .count()
    };
    assert_eq!(first_pages(), 1);
    // A suspension: the kept room's streams come back, live replies reach
    // the thread.
    let rk = s.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
    s.rk.resume();
    wait_until("the room's streams again", || {
        room_subs(&s.mock, THREADS).len() >= before + streams
    });
    let mut live = live_message(THREADS, "p1-live", T0 + 400_000, "live reply");
    live["tmid"] = json!("p1");
    push_message(&s.mock, live);
    obs.wait_timeline("the live reply", |t| {
        loaded(t) && row(t, "p1-live").is_some()
    });
    // A dropped connection whose room sync fails: the history is reset and
    // the thread loads its first page and its parent again.
    let pages = first_pages();
    s.mock.route(
        "GET",
        "/api/v1/chat.syncMessages",
        Reply::json(500, json!({"success": false})),
    );
    s.mock.kill();
    wait_until("the thread's first page again", || first_pages() > pages);
    obs.wait_timeline("the thread reloaded", |t| {
        loaded(t)
            && row(t, "p1-r000").is_some()
            && t.thread.as_ref().is_some_and(|i| i.parent.is_some())
    });
    th.detach();
}

/// Catches: a thread's typing line taken from the room (or the room's from
/// the thread).
#[test]
fn typing_in_a_thread() {
    let (s, _t) = thread_setup("t-typing");
    add_thread(&s, "p1", 1, T0 + 200_000);
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    room_obs.wait_timeline("the first page", first_page);
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    obs.wait_timeline("the thread's page", loaded);
    s.mock.stream(
        "stream-notify-room",
        &format!("{THREADS}/user-activity"),
        json!(["bob", ["user-typing"], {"tmid": "p1"}]),
    );
    obs.wait_timeline("typing in the thread", |t| t.typing.is_some());
    assert_eq!(room.snapshot().typing, None);
    th.detach();
    room.detach();
}

/// Catches: a cancelled open (Kotlin) that still opens a thread or keeps a
/// room.
#[test]
fn cancelled_open_leaves_nothing() {
    let (s, t) = thread_setup("t-cancel");
    add_thread(&s, "p1", 1, T0 + 200_000);
    let g = Gate::new();
    t.message_gate
        .lock()
        .unwrap()
        .insert("p1".into(), g.clone());
    let (cancel, cancelled) = tokio::sync::oneshot::channel::<()>();
    let a = s.account.clone();
    let open = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async move {
            let obs = RoomRec::new();
            tokio::select! {
                r = a.open_thread(THREADS.into(), "p1".into(), obs) => Some(r.is_ok()),
                _ = cancelled => None,
            }
        })
    });
    s.mock
        .wait_request(|r| r.is("GET", "/api/v1/chat.getMessage"));
    cancel.send(()).unwrap();
    assert_eq!(open.join().unwrap(), None);
    g.open();
    std::thread::sleep(QUIET);
    assert_eq!(thread_pages(&s), 0);
    assert!(room_subs(&s.mock, THREADS).is_empty());
}

// --- pages and the parent ---------------------------------------------------

/// Catches: wrong offsets, pages that never end, `load_older` answers
/// before the publish.
#[test]
fn thread_paging() {
    let (s, _t) = thread_setup("t-paging");
    let replies = add_thread(&s, "p1", 120, T0 + 200_000);
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    let t = obs.wait_timeline("the first page", loaded);
    assert_eq!(ids(&t), replies[70..]);
    assert!(t.has_more_before);
    assert_eq!(older(&th), Ok(true));
    assert_eq!(th.snapshot().rows.len(), 100);
    assert_eq!(older(&th), Ok(true));
    let t = th.snapshot();
    assert_eq!(ids(&t), replies);
    assert!(!t.has_more_before);
    assert_eq!(older(&th), Ok(false));
    let offsets: Vec<String> = s
        .mock
        .requests_to("GET", "/api/v1/chat.getThreadMessages")
        .iter()
        .map(|r| r.query_param("offset").unwrap())
        .collect();
    // Each older page repeats three loaded replies.
    assert_eq!(offsets, ["0", "47", "97"]);
}

/// `loaded_from_ms` follows the pages of a thread, not an own reply that a
/// retry finds above them, and is gone at the thread's start. Seen red with
/// the time of the oldest row.
#[test]
fn loaded_from_follows_the_pages_of_a_thread() {
    let (s, _t) = thread_setup("t-loaded-from");
    let p = T0 + 200_000;
    add_thread(&s, "p1", 120, p);
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    let t = obs.wait_timeline("the first page", loaded);
    assert_eq!(t.loaded_from_ms, Some(p + 71_000));
    // Stored, and a proxy's page for an answer.
    let rooms = s.rooms.clone();
    s.mock
        .route_fn("POST", "/api/v1/chat.sendMessage", move |r| {
            rooms.send_reply(r);
            Reply::raw(403, "text/html", "<p>")
        });
    let id = reply(&th, "sent long ago", false).unwrap();
    obs.wait_timeline("unsure", |t| row(t, &id).is_some_and(|r| r.maybe_sent));
    set_time(&s.rooms, THREADS, &id, p + 5_500);
    assert_eq!(retry(&th, &id), Ok(()));
    let t = obs.wait_timeline("found", |t| is_sent(t, &id));
    assert_eq!((&t.rows[0].id, t.rows[0].ts_ms), (&id, p + 5_500));
    assert_eq!(t.loaded_from_ms, Some(p + 71_000));
    assert_eq!(older(&th), Ok(true));
    let t = th.snapshot();
    assert_eq!(t.rows.len(), 101);
    assert_eq!(t.loaded_from_ms, Some(t.rows[1].ts_ms));
    assert_eq!(older(&th), Ok(true));
    let t = th.snapshot();
    assert_eq!((t.rows.len(), t.has_more_before), (121, false));
    assert_eq!(t.loaded_from_ms, None);
}

/// A thread that is loaded again (an import) keeps its rows, not trusted,
/// until its page, and asks for that page only. Seen red (a further page)
/// when the page is compared with the rows it replaced.
#[test]
fn a_thread_loaded_again_keeps_its_rows_and_asks_one_page() {
    let (s, _t) = thread_setup("t-again");
    let replies = add_thread(&s, "p1", 120, T0 + 200_000);
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    let t = obs.wait_timeline("the first page", loaded);
    s.mock.stream(
        "stream-notify-room",
        &format!("{THREADS}/messagesImported"),
        json!([]),
    );
    wait_until("the page asked again", || {
        let now = th.snapshot();
        now.epoch != t.epoch && now.first_page_loaded && !now.saved_rows
    });
    assert_eq!(ids(&th.snapshot()), replies[70..]);
    std::thread::sleep(std::time::Duration::from_millis(300));
    let pages = s
        .mock
        .requests_to("GET", "/api/v1/chat.getThreadMessages")
        .len();
    assert_eq!(pages, 2);
    let seen = obs.seen.lock().unwrap();
    let rows: Vec<usize> = seen.timelines.iter().map(|t| t.rows.len()).collect();
    let first = rows.iter().position(|n| *n > 0).unwrap();
    assert!(rows[first..].iter().all(|n| *n == 50), "{rows:?}");
}

/// The page of a thread that is loaded again is refused: it is asked again.
#[test]
fn a_refused_page_of_a_thread_loaded_again_is_asked_again() {
    let (s, t) = thread_setup("t-again-refused");
    add_thread(&s, "p1", 5, T0 + 200_000);
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    obs.wait_timeline("the first page", loaded);
    t.page_fail.store(1, Ordering::SeqCst);
    let event = format!("{THREADS}/messagesImported");
    s.mock.stream("stream-notify-room", &event, json!([]));
    obs.wait_timeline("the refusal", |t| t.saved_rows && t.history_error.is_some());
    wait_until("the page", || th.snapshot().first_page_loaded);
    let t = th.snapshot();
    assert!(!t.saved_rows && t.history_error.is_none());
    assert_eq!(t.rows.len(), 5);
}

/// A reply that is shown is deleted while the page of a thread that is
/// loaded again is on its way: the page takes the place of the old rows all
/// the same, without the deleted reply.
#[test]
fn a_thread_loaded_again_outlives_a_deletion() {
    let (s, t) = thread_setup("t-again-deleted");
    let replies = add_thread(&s, "p1", 20, T0 + 200_000);
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    obs.wait_timeline("the first page", loaded);
    let pages = || {
        let asked = s.mock.requests_to("GET", "/api/v1/chat.getThreadMessages");
        asked.len()
    };
    let g = Gate::new();
    *t.page_gate.lock().unwrap() = Some(g.clone());
    let event = |name: &str, args| {
        let event = format!("{THREADS}/{name}");
        s.mock.stream("stream-notify-room", &event, args);
    };
    event("messagesImported", json!([]));
    wait_until("the page asked again", || pages() == 2);
    let gone = &replies[10];
    {
        let mut h = s.rooms.history.lock().unwrap();
        let rows = h.get_mut(THREADS).unwrap();
        rows.retain(|(_, m)| m["_id"] != gone.as_str());
    }
    event("deleteMessage", json!([{"_id": gone}]));
    obs.wait_timeline("the deletion", |t| t.saved_rows && row(t, gone).is_none());
    g.open();
    wait_until("the page", || th.snapshot().first_page_loaded);
    let t = th.snapshot();
    assert!(!t.saved_rows && t.rows.len() == 19);
    assert_eq!(pages(), 2);
}

/// Catches: the server's text in `history_error`, no retry by `load_older`.
#[test]
fn page_failure_and_retry() {
    let (s, t) = thread_setup("t-page-fail");
    add_thread(&s, "p1", 2, T0 + 200_000);
    t.page_fail.store(1, Ordering::SeqCst);
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    let failed = obs.wait_timeline("the failed page", |t| t.history_error.is_some());
    let e = failed.history_error.unwrap();
    assert_eq!(e.kind, ErrorKind::Server);
    assert!(!format!("{e:?}").contains("threads unavailable"));
    assert_eq!(older(&th), Ok(true));
    let t = th.snapshot();
    assert_eq!(t.rows.len(), 2);
    assert_eq!(t.history_error, None);
}

/// Catches: a thread ended by a proxy's page, a rate limit or a 401; a
/// retry before the rate limit's wait; a thread kept after Rocket.Chat's
/// own "no such message" or a parent of another room.
#[test]
fn parent_fetch_errors_do_not_end_the_thread() {
    let (s, t) = thread_setup("t-parent");
    add_thread(&s, "p1", 1, T0 + 200_000);
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    obs.wait_timeline("the first page", loaded);
    let set = |reply: Reply| t.message_reply.lock().unwrap().insert("p1".into(), reply);
    // The parent is deleted (no replies on the server's side): one fetch.
    set(Reply::raw(403, "text/html", "<html>proxy</html>"));
    s.mock.stream(
        "stream-notify-room",
        &format!("{THREADS}/deleteMessage"),
        json!([{"_id": "p1"}]),
    );
    let tl = obs.wait_timeline("the parent error", |t| {
        t.thread.as_ref().is_some_and(|i| i.parent_error.is_some())
    });
    assert_eq!(tl.thread.unwrap().parent, None);
    assert_eq!(
        reply(&th, "orphan", false),
        Err(refused(Refusal::MessageGone))
    );
    // A 401 from the fetch (retried by `load_older`).
    set(Reply::json(
        401,
        json!({"status": "error", "message": "You must be logged in to do this."}),
    ));
    // One fetch resolved the open, one followed the deletion.
    assert_eq!(fetches(&s, "p1"), 2);
    let _ = older(&th);
    wait_until("the third fetch", || fetches(&s, "p1") == 3);
    // A rate limit: no fetch before its wait, by `load_older` or a show.
    set(Reply::rate_limited(60_000));
    let _ = older(&th);
    obs.wait_timeline("the rate limit", |t| {
        t.thread
            .as_ref()
            .and_then(|i| i.parent_error.as_ref())
            .is_some_and(|e| matches!(e.kind, ErrorKind::RateLimited { .. }))
    });
    assert_eq!(fetches(&s, "p1"), 4);
    assert!(matches!(older(&th), Err(FfiError::RateLimited { .. })));
    th.set_visible(true);
    std::thread::sleep(QUIET);
    assert_eq!(fetches(&s, "p1"), 4);
    assert!(obs.closed().is_empty());
    // After the wait, Rocket.Chat's own answer ends the thread.
    s.account
        .advance_reading_clock_for_tests(Duration::from_secs(61));
    set(Reply::json(400, json!({"success": false})));
    let _ = older(&th);
    obs.wait("on_closed", |s| s.closed.first().copied());
    assert_eq!(obs.closed(), [RoomClosedReason::ThreadGone]);
    assert_eq!(older(&th), Err(FfiError::UnknownRoom));

    // A parent of another room ends a thread too.
    add_thread(&s, "p2", 1, T0 + 300_000);
    let mut other = message(MAIN, "p2", T0, (BOB, "bob"), "other room");
    other["tcount"] = json!(1);
    t.message_reply.lock().unwrap().insert(
        "p2".into(),
        Reply::json(200, json!({"message": other, "success": true})),
    );
    let obs2 = RoomRec::new();
    let p2r = "p2-r000";
    let th2 = open_thread(&s.account, THREADS, p2r, &obs2).unwrap();
    assert_eq!(th2.tmid().as_deref(), Some("p2"));
    obs2.wait("on_closed", |s| s.closed.first().copied());
    assert_eq!(obs2.closed(), [RoomClosedReason::ThreadGone]);
}

/// Catches: `load_older` that does not retry a failed parent, or answers
/// before the parent is published.
#[test]
fn parent_retry_by_load_older() {
    let (s, t) = thread_setup("t-parent-retry");
    let replies = add_thread(&s, "p1", 1, T0 + 200_000);
    t.message_reply
        .lock()
        .unwrap()
        .insert("p1".into(), Reply::json(500, json!({"success": false})));
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, &replies[0], &obs).unwrap();
    obs.wait_timeline("the parent error and the page", |t| {
        loaded(t) && t.thread.as_ref().is_some_and(|i| i.parent_error.is_some())
    });
    assert_eq!(older(&th), Ok(true));
    let t = th.snapshot();
    let info = t.thread.unwrap();
    assert_eq!(info.parent.unwrap().id, "p1");
    assert_eq!(info.parent_error, None);
    assert!(!t.has_more_before);
}

fn info(t: &TimelineSnapshot) -> &rustket_ffi::ThreadInfo {
    t.thread.as_ref().expect("a thread's snapshot")
}

/// Catches: a parent that is asked for shown as one the room hides (first
/// opening, a retry by `load_older`, one after a reconnect), or one that
/// failed or came still "loading".
#[test]
fn parent_loading_while_it_is_asked_for() {
    let (s, t) = thread_setup("t-parent-loading");
    let replies = add_thread(&s, "p1", 1, T0 + 200_000);
    let failure = || Reply::json(500, json!({"success": false}));
    let set = |reply: Reply| t.message_reply.lock().unwrap().insert("p1".into(), reply);
    let hold = || {
        let gate = Gate::default();
        t.message_gate
            .lock()
            .unwrap()
            .insert("p1".into(), gate.clone());
        gate
    };
    let failed = |t: &TimelineSnapshot| info(t).parent_error.is_some();
    let waits = |t: &TimelineSnapshot| {
        let i = info(t);
        i.parent.is_none() && i.parent_error.is_none() && i.parent_loading
    };
    let gate = hold();
    set(failure());
    let obs = RoomRec::new();
    // By a reply: the parent is asked for after the answer.
    let th = open_thread(&s.account, THREADS, &replies[0], &obs).unwrap();
    assert!(waits(&th.snapshot()));
    // The page in, the parent still not.
    let page = obs.wait_timeline("the first page", loaded);
    assert!(waits(&page));
    gate.open();
    let e = obs.wait_timeline("the failure", failed);
    assert!(!info(&e).parent_loading && info(&e).parent.is_none());

    // "Retry".
    let gate = hold();
    set(failure());
    let r = th.clone();
    let retry = std::thread::spawn(move || older(&r));
    obs.wait_timeline("the retry", |t| loaded(t) && waits(t));
    gate.open();
    assert!(retry.join().unwrap().is_err());
    assert!(failed(&th.snapshot()) && !info(&th.snapshot()).parent_loading);

    // By itself after a reconnect, which brings it.
    let gate = hold();
    s.mock.kill();
    obs.wait_timeline("the retry by itself", |t| waits(t));
    gate.open();
    let t = obs.wait_timeline("the parent", |t| info(t).parent.is_some());
    assert!(!info(&t).parent_loading && info(&t).parent_error.is_none());
}

/// Catches: a parent that is there but hidden in this room shown as loading
/// for ever; one the server keeps as removed likewise.
#[test]
fn parent_hidden_or_removed_is_not_loading() {
    let s = setup_with("t-parent-hidden", |m| {
        m.set_setting("Hide_System_Messages", json!(["uj"]));
    });
    let t = ThreadRoutes::install(&s.mock, &s.rooms);
    for (id, kind, ts) in [("hid", "uj", 200_000), ("gone", "rm", 300_000)] {
        let replies = add_thread(&s, id, 1, T0 + ts);
        let mut history = s.rooms.history.lock().unwrap();
        let rows = history.get_mut(THREADS).unwrap();
        let (_, parent) = rows.iter_mut().find(|(_, m)| m["_id"] == id).unwrap();
        parent["t"] = json!(kind);
        parent["msg"] = json!("");
        drop(history);
        let gate = Gate::default();
        t.message_gate
            .lock()
            .unwrap()
            .insert(id.into(), gate.clone());
        let obs = RoomRec::new();
        let th = open_thread(&s.account, THREADS, &replies[0], &obs).unwrap();
        obs.wait_timeline("the first page", loaded);
        assert!(info(&th.snapshot()).parent_loading, "{id}");
        gate.open();
        let t = obs.wait_timeline("the parent", |t| !info(t).parent_loading);
        assert_eq!(info(&t).parent_error, None, "{id}");
        assert_eq!(info(&t).parent.is_some(), kind == "rm", "{id}");
    }
}

// --- live changes and writing -----------------------------------------------

/// Catches: a reply that misses the thread or the room row's summary, wrong
/// marks under either scheme.
#[test]
fn live_reply_reaches_thread_and_room_row() {
    let (s, _t) = thread_setup("t-live");
    add_thread(&s, "p1", 1, T0 + 200_000);
    let room_obs = RoomRec::new();
    let _room = open(&s.account, THREADS, &room_obs).unwrap();
    let r = room_obs.wait_timeline("the first page", |t| row(t, "p1").is_some());
    let sum = row(&r, "p1").unwrap().thread.clone().unwrap();
    assert_eq!(sum.replies, 1);
    assert_eq!(sum.participants.len(), 1);
    assert!(
        sum.participants[0]
            .avatar_url
            .contains(&format!("/avatar/uid/{BOB}"))
    );
    let obs = RoomRec::new();
    let _th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    obs.wait_timeline("the first page", loaded);
    let mut live = live_message(THREADS, "p1-live", T0 + 400_000, "live reply");
    live["tmid"] = json!("p1");
    push_message(&s.mock, live);
    let mut parent = live_message(THREADS, "p1", T0 + 200_000, "parent p1");
    parent["tcount"] = json!(2);
    parent["tlm"] = json!({"$date": T0 + 400_000});
    parent["replies"] = json!([BOB, UID]);
    parent["_updatedAt"] = json!({"$date": T0 + 400_001});
    push_message(&s.mock, parent);
    let mut sub = sub_event(THREADS);
    sub["tunread"] = json!(["p1"]);
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", sub]),
    );
    obs.wait_timeline("the live reply", |t| row(t, "p1-live").is_some());
    let r = room_obs.wait_timeline("the room row's summary", |t| {
        row(t, "p1")
            .and_then(|r| r.thread.as_ref())
            .is_some_and(|s| s.replies == 2 && s.unread.is_some())
            && t.header.unread_threads == ["p1"]
    });
    let sum = row(&r, "p1").unwrap().thread.clone().unwrap();
    assert_eq!(sum.last_reply_ms, Some(T0 + 400_000));
    assert_eq!(sum.following, FollowState::Following);
    assert!(r.header.threads_unread.is_some());
    let th = obs.wait_timeline("the thread header", |t| t.header.unread_threads == ["p1"]);
    assert_eq!(th.thread.unwrap().following, Some(FollowState::Following));
}

/// Catches: a reply posted without `tmid`, `tshow` sent without
/// `also_to_room`, the also-send default not following a send.
#[test]
fn reply_send_and_also_to_room() {
    let (s, _t) = thread_setup("t-send");
    add_thread(&s, "p1", 0, T0 + 200_000);
    let room_obs = RoomRec::new();
    let _room = open(&s.account, THREADS, &room_obs).unwrap();
    room_obs.wait_timeline("the first page", |t| row(t, "p1").is_some());
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    let t = obs.wait_timeline("the first page", loaded);
    assert_eq!(t.thread.unwrap().also_send_default, Some(true));
    let plain = reply(&th, "just the thread", false).unwrap();
    // Pending in the thread at the answer, not in the room.
    assert!(row(&th.snapshot(), &plain).is_some());
    obs.wait_timeline("sent", |t| is_sent(t, &plain));
    let t = obs.wait_timeline("the default after a send", |t| {
        t.thread.as_ref().unwrap().also_send_default == Some(false)
    });
    assert!(row(&t, &plain).is_some());
    let shown = reply(&th, "also in the room", true).unwrap();
    let r = room_obs.wait_timeline("the tshow row", |t| row(t, &shown).is_some());
    let rr = row(&r, &shown).unwrap();
    assert_eq!(rr.tmid.as_deref(), Some("p1"));
    assert_eq!(rr.in_thread.as_deref(), Some("parent p1"));
    assert!(row(&r, &plain).is_none());
    wait_until("both sends", || {
        s.mock.requests_to("POST", "/api/v1/chat.sendMessage").len() == 2
    });
    let sends = s.mock.requests_to("POST", "/api/v1/chat.sendMessage");
    let bodies: Vec<Value> = sends.iter().map(|r| r.json()["message"].clone()).collect();
    assert_eq!(bodies[0]["tmid"], "p1");
    assert!(bodies[0]["tshow"].is_null());
    assert_eq!(bodies[1]["tmid"], "p1");
    assert_eq!(bodies[1]["tshow"], true);
    // A quote of the parent from the thread handle.
    let q = send_quoting(&th, "quoting", &["p1"]);
    assert!(q.is_ok(), "{q:?}");
    // Pending replies are not counted until sent.
    obs.wait_timeline("three replies", |t| t.thread.as_ref().unwrap().replies == 3);
}

/// Catches: a failed reply that loses its thread on a retry, or carries
/// its text into the error.
#[test]
fn reply_failure_retry_discard() {
    let (s, _t) = thread_setup("t-retry");
    add_thread(&s, "p1", 0, T0 + 200_000);
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    room_obs.wait_timeline("the first page", first_page);
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    obs.wait_timeline("the first page", loaded);
    const TEXT: &str = "reply-body-7f1c";
    s.rooms.send_fail.store(2, Ordering::SeqCst);
    let a = reply(&th, TEXT, false).unwrap();
    let t = obs.wait_timeline("failed", |t| {
        row(t, &a).is_some_and(|r| matches!(r.delivery, Delivery::Failed { .. }))
    });
    assert!(!format!("{:?}", row(&t, &a).unwrap().delivery).contains(TEXT));
    // Retried from the room handle: still a reply.
    assert_eq!(retry(&room, &a), Ok(()));
    // The observer may still hold the first failure: the published
    // snapshot shows the retry on its way until the second send fails.
    wait_until("failed again", || {
        row(&th.snapshot(), &a).is_some_and(|r| matches!(r.delivery, Delivery::Failed { .. }))
    });
    assert_eq!(retry(&th, &a), Ok(()));
    obs.wait_timeline("sent", |t| is_sent(t, &a));
    let sends = s.mock.requests_to("POST", "/api/v1/chat.sendMessage");
    assert_eq!(sends.len(), 3);
    assert!(sends.iter().all(|r| r.json()["message"]["tmid"] == "p1"));
    s.rooms.send_fail.store(1, Ordering::SeqCst);
    let b = reply(&th, "to discard", false).unwrap();
    obs.wait_timeline("failed", |t| {
        row(t, &b).is_some_and(|r| matches!(r.delivery, Delivery::Failed { .. }))
    });
    room.discard(b.clone());
    obs.wait_timeline("discarded", |t| row(t, &b).is_none());
}

/// Catches: a deleted reply kept in the thread; a removed parent that ends
/// the thread or offers the bell.
#[test]
fn reply_deleted_and_removed_parent() {
    let (s, _t) = thread_setup("t-deleted");
    let replies = add_thread(&s, "p1", 2, T0 + 200_000);
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    obs.wait_timeline("the first page", loaded);
    s.mock.stream(
        "stream-notify-room",
        &format!("{THREADS}/deleteMessage"),
        json!([{"_id": replies[0]}]),
    );
    obs.wait_timeline("the reply gone", |t| row(t, &replies[0]).is_none());
    let mut rm = live_message(THREADS, "p1", T0 + 200_000, "");
    rm["t"] = json!("rm");
    rm["tcount"] = json!(1);
    rm["_updatedAt"] = json!({"$date": T0 + 500_000});
    push_message(&s.mock, rm);
    let t = obs.wait_timeline("the removed parent", |t| {
        t.thread
            .as_ref()
            .and_then(|i| i.parent.as_ref())
            .is_some_and(|p| p.body == MessageBody::Removed)
    });
    let info = t.thread.unwrap();
    assert_eq!(info.following, None);
    assert_eq!(info.title.key, "sidebar.thread_removed");
    assert!(obs.closed().is_empty());
    assert!(reply(&th, "still writable", false).is_ok());
}

/// Catches (L13b): a parent with replies erased locally when the delete's
/// read-back fails.
#[test]
fn own_parent_delete_keeps_the_row_when_the_read_back_fails() {
    let s = setup_with("t-own-delete", |mock| {
        mock.route(
            "GET",
            "/api/v1/permissions.listAll",
            Reply::json(
                200,
                json!({"update": [
                    {"_id": "delete-own-message", "roles": ["user"], "_updatedAt": iso(T0)},
                ], "remove": [], "success": true}),
            ),
        );
        mock.set_setting("Message_AllowDeleting", json!(true));
        mock.route(
            "POST",
            "/api/v1/chat.delete",
            Reply::json(200, json!({"success": true})),
        );
    });
    let t = ThreadRoutes::install(&s.mock, &s.rooms);
    let mut p = message(THREADS, "mine", T0 + 200_000, (UID, "alice"), "my parent");
    p["tcount"] = json!(2);
    p["replies"] = json!([UID]);
    put(&s, p);
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    room_obs.wait_timeline("the first page", |t| row(t, "mine").is_some());
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "mine", &obs).unwrap();
    obs.wait_timeline("the page", loaded);
    t.message_reply
        .lock()
        .unwrap()
        .insert("mine".into(), Reply::json(500, json!({"success": false})));
    let del = |room: &Arc<rustket_ffi::Room>| {
        let r = room.clone();
        call(
            "delete",
            async move { r.delete_message("mine".into()).await },
        )
    };
    wait_until("permissions", || {
        let r = th.clone();
        call(
            "actions",
            async move { r.message_actions("mine".into()).await },
        )
        .is_ok_and(|a| a.contains(&MessageAction::Delete))
    });
    assert_eq!(del(&th), Ok(()));
    assert!(row(&room.snapshot(), "mine").is_some());
    assert!(th.snapshot().thread.unwrap().parent.is_some());
    // The parent in its own thread offers no "reply in thread".
    let r = th.clone();
    let acts = call(
        "actions",
        async move { r.message_actions("mine".into()).await },
    )
    .unwrap();
    assert!(!acts.contains(&MessageAction::ReplyInThread));
}

// --- the end of a thread ----------------------------------------------------

/// Catches: thread handles left open after their room went or the account
/// signed out, waiters dropped.
#[test]
fn room_gone_and_sign_out_end_threads() {
    let (s, _t) = thread_setup("t-ends");
    add_thread(&s, "p1", 1, T0 + 200_000);
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    obs.wait_timeline("the first page", loaded);
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["removed", sub_event(THREADS)]),
    );
    obs.wait("on_closed", |s| s.closed.first().copied());
    assert_eq!(obs.closed(), [RoomClosedReason::Gone]);
    assert_eq!(older(&th), Err(FfiError::UnknownRoom));

    let (s, _t) = thread_setup("t-ends-out");
    add_thread(&s, "p1", 1, T0 + 200_000);
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    obs.wait_timeline("the first page", loaded);
    s.mock.accept_token(false);
    s.mock.kill();
    s.rec
        .wait_state("signed out", signed_out(SignedOutReason::SessionExpired));
    obs.wait("on_closed", |s| s.closed.first().copied());
    assert_eq!(obs.closed(), [RoomClosedReason::SignedOut]);
    assert_eq!(older(&th), Err(FfiError::UnknownRoom));
}

/// Catches: two handles that load twice or end each other.
#[test]
fn two_handles_one_thread() {
    let (s, _t) = thread_setup("t-two");
    add_thread(&s, "p1", 1, T0 + 200_000);
    let (a_obs, b_obs) = (RoomRec::new(), RoomRec::new());
    let a = open_thread(&s.account, THREADS, "p1", &a_obs).unwrap();
    a_obs.wait_timeline("a's page", loaded);
    let _b = open_thread(&s.account, THREADS, "p1", &b_obs).unwrap();
    b_obs.wait_timeline("b's page", loaded);
    assert_eq!(thread_pages(&s), 1);
    a.detach();
    let mut live = live_message(THREADS, "p1-live", T0 + 400_000, "live");
    live["tmid"] = json!("p1");
    push_message(&s.mock, live);
    b_obs.wait_timeline("the live reply in b", |t| row(t, "p1-live").is_some());
    assert!(b_obs.closed().is_empty());
}

// --- marks by call -----------------------------------------------------------

/// Catches: `mark_read` on a thread handle that marks the room, sends two
/// requests at once, or answers before the server.
#[test]
fn mark_read_on_a_thread_marks_it_once() {
    let (s, t) = thread_setup("t-mark");
    add_thread(&s, "p1", 1, T0 + 200_000);
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    obs.wait_timeline("the first page", loaded);
    let g = Gate::new();
    *t.read_gate.lock().unwrap() = Some(g.clone());
    let (a, b) = (th.clone(), th.clone());
    let first = std::thread::spawn(move || mark(&a));
    wait_until("the first readThread", || reads(&s).len() == 1);
    let second = std::thread::spawn(move || mark(&b));
    std::thread::sleep(QUIET);
    assert_eq!(reads(&s), ["p1"]);
    g.open();
    assert_eq!(first.join().unwrap(), Ok(()));
    assert_eq!(second.join().unwrap(), Ok(()));
    assert_eq!(reads(&s), ["p1", "p1"]);
    assert!(
        s.mock
            .requests_to("POST", "/api/v1/subscriptions.read")
            .is_empty()
    );
    t.read_fail.store(1, Ordering::SeqCst);
    assert!(matches!(mark(&th), Err(FfiError::Server { .. })));
}

/// Catches: a visible thread that marks its room, or reaches the room's
/// reading: the thread is marked (`chat.readThread`), the room is not
/// (`subscriptions.read`), and the room's reading state stays as it was.
#[test]
fn thread_read_does_not_mark_the_room() {
    let (s, _t) = thread_setup("t-no-room-mark");
    add_thread(&s, "p1", 2, T0 + 200_000);
    // The room is unread.
    let mut sub = subscription(THREADS);
    sub["unread"] = json!(3);
    sub["alert"] = json!(true);
    sub["tunread"] = json!(["p1"]);
    sub["ls"] = json!(iso(T0));
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", {
            "_id": sub["_id"], "rid": THREADS, "t": "c", "name": "threads", "open": true,
            "unread": 3, "alert": true, "tunread": ["p1"], "ls": {"$date": T0},
            "_updatedAt": {"$date": T0 + 1}, "u": sub["u"],
        }]),
    );
    let room_obs = RoomRec::new();
    let room = open(&s.account, THREADS, &room_obs).unwrap();
    let before = room_obs.wait_timeline("the first page", |t| {
        first_page(t) && t.header.unread_threads == ["p1"]
    });
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    let t = obs.wait_timeline("the thread's page", loaded);
    th.set_visible(true);
    for r in &t.rows {
        shown(&th, r.id.clone());
    }
    shown(&th, "p1");
    wait_until("the thread mark", || reads(&s) == ["p1"]);
    std::thread::sleep(QUIET);
    assert_eq!(reads(&s), ["p1"]);
    // Listed when it was opened: its first page, asked after the listing,
    // accounts for it without a question.
    assert_eq!(thread_pages(&s), 1);
    assert!(
        s.mock
            .requests_to("POST", "/api/v1/subscriptions.read")
            .is_empty()
    );
    let after = room.snapshot();
    assert_eq!(after.reading, before.reading);
    assert_eq!(after.first_unread_id, before.first_unread_id);
    let _ = WAIT;
}

// --- privacy ----------------------------------------------------------------

/// Catches: reply text, titles or names in a log line or an error.
#[test]
fn no_thread_text_in_logs_or_errors() {
    let logs = logs();
    let (s, t) = thread_setup("t-logs");
    const PARENT: &str = "parent-secret-31aa";
    const REPLY: &str = "reply-secret-90bd";
    let mut p = message(
        THREADS,
        "p1",
        T0 + 200_000,
        (BOB, "bob-secret-name"),
        PARENT,
    );
    p["tcount"] = json!(1);
    put(&s, p);
    let mut r = message(
        THREADS,
        "p1-r",
        T0 + 201_000,
        (BOB, "bob-secret-name"),
        REPLY,
    );
    r["tmid"] = json!("p1");
    put(&s, r);
    t.page_fail.store(1, Ordering::SeqCst);
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    let failed = obs.wait_timeline("the failed page", |t| t.history_error.is_some());
    let _ = older(&th);
    s.rooms.send_fail.store(1, Ordering::SeqCst);
    let id = reply(&th, REPLY, true).unwrap();
    obs.wait_timeline("failed", |t| {
        row(t, &id).is_some_and(|r| matches!(r.delivery, Delivery::Failed { .. }))
    });
    wait_log(&logs, &s.account.server_id(), "sending a message failed");
    // The read rule's lines: a question (grace zero) and an automatic mark.
    obs.wait_timeline("the replies", |t| loaded(t) && row(t, "p1-r").is_some());
    th.set_visible(true);
    let mut sub = sub_event(THREADS);
    sub["tunread"] = json!(["p1"]);
    sub["_updatedAt"] = json!({ "$date": T0 + 600_000 });
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", sub]),
    );
    obs.wait_timeline("listed", |t| t.header.unread_threads == ["p1"]);
    shown(&th, "p1-r");
    wait_log(&logs, &s.account.server_id(), "thread question");
    wait_log(&logs, &s.account.server_id(), "automatic thread mark");
    let errors = format!("{:?}", failed.history_error);
    for out in logs.flushed().iter().chain([&errors]) {
        for secret in [PARENT, REPLY, "bob-secret-name"] {
            assert!(!out.contains(secret), "{secret} in {out}");
        }
    }
}

/// Catches: a thread page or a parent the real server's payload shape (dev
/// server, `fixtures/f4/`) does not parse into.
#[test]
fn real_payloads_open_a_thread() {
    let (s, t) = thread_setup("t-fixtures");
    let read = |name: &str| -> Value {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/f4")
            .join(name);
        let mut v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        // Moved into the mock's room.
        let text = v.to_string().replace("6b122c13d843e8459dc27505", THREADS);
        v = serde_json::from_str(&text).unwrap();
        v
    };
    let page = read("thread_messages.json");
    let parent = read("thread_parent.json");
    let pid = parent["message"]["_id"].as_str().unwrap().to_owned();
    let rid = page["messages"][0]["_id"].as_str().unwrap().to_owned();
    t.message_reply
        .lock()
        .unwrap()
        .insert(pid.clone(), Reply::json(200, parent));
    *t.page_reply.lock().unwrap() = Some(Reply::json(200, page));
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, &pid, &obs).unwrap();
    let info = th.snapshot().thread.unwrap();
    assert_eq!(info.parent.unwrap().id, pid);
    assert_eq!(info.replies, 1);
    assert_eq!(info.following, Some(FollowState::Following));
    let tl = obs.wait_timeline("the page", loaded);
    assert_eq!(ids(&tl), [rid.as_str()]);
    assert!(!tl.has_more_before);
}

// --- the read rule ------------------------------------------------------------
//
// Design F4 section 3 with the fix round's D1 and D2: rows (a) to (e), the
// state (armed on the listing, re-armed on an `lr` move, `held`,
// `page_before`), accounted for only by a read sent after it (a question or
// a first page), the gap (the parent's `tlm`), the wait before a question
// (at once when explained, the grace period otherwise, spaced from the
// previous answer), the fill-ins, the guard and the failure policy.
// Times go through the rooms' clock (`advance`); the grace period is
// `GRACE` (its real timer never fires while a test runs) unless a test asks
// at once (zero).

/// The read rule's grace period in the tests that move the clock.
const GRACE: Duration = Duration::from_secs(600);

/// A thread setup whose `chat.syncMessages` answers from the history, with
/// the grace period [`GRACE`].
fn rule_setup(name: &str) -> (Setup, Arc<ThreadRoutes>) {
    let (s, t) = thread_setup(name);
    s.rooms.answer_syncs(&s.mock);
    s.account.set_unexplained_grace_for_tests(GRACE);
    (s, t)
}

/// THREADS's subscription lists `tunread` with `lr` and `_updatedAt` (ms):
/// streamed, and what `subscriptions.get` answers from now on (a resync).
fn sub_change(s: &Setup, tunread: &[&str], lr: i64, updated: i64) {
    let mut ev = sub_event(THREADS);
    ev["tunread"] = json!(tunread);
    ev["lr"] = json!({ "$date": lr });
    ev["_updatedAt"] = json!({ "$date": updated });
    let mut rest = subscription(THREADS);
    rest["tunread"] = json!(tunread);
    rest["lr"] = json!(iso(lr));
    rest["_updatedAt"] = json!(iso(updated));
    s.mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(
            200,
            json!({"update": subscriptions_with(rest), "remove": [], "success": true}),
        ),
    );
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", ev]),
    );
}

/// A reply `id` from bob to thread `tmid` at `ts`, stored (pages and
/// questions see it) but not streamed: held back by the preview parser.
fn stored_reply(s: &Setup, tmid: &str, id: &str, ts: i64) {
    let mut r = message(THREADS, id, ts, (BOB, "bob"), "reply");
    r["tmid"] = json!(tmid);
    put(s, r);
}

/// A reply `id` from bob to thread `tmid` at `ts`, stored and streamed.
fn bob_reply(s: &Setup, tmid: &str, id: &str, ts: i64) {
    stored_reply(s, tmid, id, ts);
    let mut live = live_message(THREADS, id, ts, "reply");
    live["tmid"] = json!(tmid);
    push_message(&s.mock, live);
}

/// The parent `tmid` streamed again with `tcount` and `tlm` (ms).
fn parent_update(s: &Setup, tmid: &str, ts: i64, tcount: u64, tlm: i64) {
    let mut p = live_message(THREADS, tmid, ts, &format!("parent {tmid}"));
    p["tcount"] = json!(tcount);
    p["tlm"] = json!({ "$date": tlm });
    p["replies"] = json!([BOB, UID]);
    p["_updatedAt"] = json!({ "$date": tlm + 1 });
    push_message(&s.mock, p);
}

/// The first pages and questions of thread `tmid` (offset 0).
fn first_pages(s: &Setup, tmid: &str) -> usize {
    s.mock
        .requests_to("GET", "/api/v1/chat.getThreadMessages")
        .iter()
        .filter(|r| {
            r.query_param("tmid").as_deref() == Some(tmid)
                && r.query_param("offset").as_deref() == Some("0")
        })
        .count()
}

fn reads_of(s: &Setup, tmid: &str) -> usize {
    reads(s).iter().filter(|t| *t == tmid).count()
}

/// The actor took every command sent through `th` before (its answer comes
/// after them and after the batch's read rule).
fn barrier(th: &Arc<rustket_ffi::Room>) {
    let r = th.clone();
    let b = call(
        "retry_send",
        async move { r.retry_send("none".into()).await },
    );
    assert!(matches!(b, Err(FfiError::InvalidArgument { .. })));
}

/// Nothing more is marked: after a barrier, no `chat.readThread` beyond
/// `n` within [`QUIET`].
fn no_more_marks(s: &Setup, th: &Arc<rustket_ffi::Room>, n: usize) {
    barrier(th);
    std::thread::sleep(QUIET);
    assert_eq!(reads(s).len(), n, "an unexpected thread mark");
}

/// Moves the rooms' clock ahead by `by`; the barrier shows the actor took it.
fn advance(s: &Setup, th: &Arc<rustket_ffi::Room>, by: Duration) {
    s.account.advance_reading_clock_for_tests(by);
    barrier(th);
}

/// Opens thread `id` of THREADS, waits for its first page, shows it.
fn shown_thread(s: &Setup, id: &str) -> (Arc<rustket_ffi::Room>, Arc<RoomRec>) {
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, id, &obs).unwrap();
    obs.wait_timeline("the thread's first page", loaded);
    th.set_visible(true);
    (th, obs)
}

fn listed(t: &TimelineSnapshot, tmid: &str) -> bool {
    t.header.unread_threads.iter().any(|u| u == tmid)
}

/// Rows (a) to (d). Catches: a question or a mark before the first page is
/// loaded (b); a mark while the room catches up after a reconnect (a); a
/// mark of a hidden thread (the report made while it was visible); a mark
/// before the newest reply is reported (c); a second request while one is
/// in flight, and no second mark for a reply that came meanwhile (d).
#[test]
fn thread_read_rule_a_to_d() {
    let (s, t) = rule_setup("t-rule-ad");
    s.account.set_unexplained_grace_for_tests(Duration::ZERO);
    add_thread(&s, "p1", 2, T0 + 200_000);
    // (b): the first page held, the thread listed, shown, its parent
    // reported: no question, no mark.
    let page = Gate::new();
    *t.page_gate.lock().unwrap() = Some(page.clone());
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    th.set_visible(true);
    sub_change(&s, &["p1"], T0 + 202_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    shown(&th, "p1");
    no_more_marks(&s, &th, 0);
    assert_eq!(first_pages(&s, "p1"), 1);
    // The page (asked before the listing) holds nothing newer: the state
    // waits for a newer reply or the question, which (grace zero) follows
    // the page at once.
    page.open();
    obs.wait_timeline("the first page", loaded);
    wait_until("the question", || first_pages(&s, "p1") == 2);
    // (c): the newest reply is not reported.
    no_more_marks(&s, &th, 0);
    // (a): a reconnect whose sync is held: the report counts no mark.
    let sync = Gate::new();
    *s.rooms.sync_gate.lock().unwrap() = Some(sync.clone());
    s.mock.kill();
    s.mock
        .wait_request(|r| r.is("GET", "/api/v1/chat.syncMessages"));
    shown(&th, "p1-r001");
    no_more_marks(&s, &th, 0);
    // Hidden: the report made while shown marks nothing once the room has
    // caught up.
    th.set_visible(false);
    sync.open();
    no_more_marks(&s, &th, 0);
    // (d): shown again (a new viewing) and reported: one mark, held in
    // flight while a newer reply is announced and arrives.
    let read = Gate::new();
    *t.read_gate.lock().unwrap() = Some(read.clone());
    th.set_visible(true);
    shown(&th, "p1-r001");
    wait_until("the mark", || reads(&s).len() == 1);
    sub_change(&s, &["p1", "zz-1"], T0 + 300_000, T0 + 600_001);
    obs.wait_timeline("listed again", |t| listed(t, "zz-1"));
    bob_reply(&s, "p1", "p1-new", T0 + 300_000);
    obs.wait_timeline("the new reply", |t| row(t, "p1-new").is_some());
    shown(&th, "p1-new");
    no_more_marks(&s, &th, 1);
    read.open();
    wait_until("the second mark", || reads(&s).len() == 2);
    no_more_marks(&s, &th, 2);
    assert!(
        s.mock
            .requests_to("POST", "/api/v1/subscriptions.read")
            .is_empty()
    );
}

/// Catches: no guard (a second `chat.readThread` when the answer came
/// before the subscription change that unlists the thread).
#[test]
fn no_second_mark_before_the_subscription_change() {
    let (s, _t) = rule_setup("t-rule-guard");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    bob_reply(&s, "p1", "p1-new", T0 + 300_000);
    obs.wait_timeline("the new reply", |t| row(t, "p1-new").is_some());
    shown(&th, "p1-new");
    wait_until("the mark", || reads(&s).len() == 1);
    // The answer is in; the subscription still lists the thread.
    shown(&th, "p1-new");
    th.set_draft("draft".into());
    no_more_marks(&s, &th, 1);
    // The mark's subscription change: unlisted, nothing more either.
    sub_change(&s, &[], T0 + 300_000, T0 + 600_001);
    obs.wait_timeline("unlisted", |t| !listed(t, "p1"));
    no_more_marks(&s, &th, 1);
}

/// An ordinary reply in a visible unread thread costs one question and one
/// mark. Catches: a mark at the listing (no state); a question before the
/// reply while the grace period runs; the reply taken as accounting for its
/// listing (a mark at its report without a question: a later reply can
/// overtake an earlier one); a question that waits the grace period once
/// the reply is there; a second question or mark.
#[test]
fn ordinary_reply_costs_one_question_and_one_mark() {
    let (s, _t) = rule_setup("t-rule-ordinary");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    shown(&th, "p1-r001");
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    advance(&s, &th, GRACE - Duration::from_secs(1));
    no_more_marks(&s, &th, 0);
    assert_eq!(first_pages(&s, "p1"), 1, "a question before the reply");
    bob_reply(&s, "p1", "p1-new", T0 + 300_000);
    obs.wait_timeline("the reply", |t| row(t, "p1-new").is_some());
    wait_until("the question at the reply", || first_pages(&s, "p1") == 2);
    no_more_marks(&s, &th, 0);
    shown(&th, "p1-new");
    wait_until("the mark", || reads(&s).len() == 1);
    advance(&s, &th, GRACE * 2);
    no_more_marks(&s, &th, 1);
    assert_eq!(first_pages(&s, "p1"), 2, "a second question");
}

/// Catches: no question (a listing whose reply never comes on the stream
/// stays unread), a mark before the reply the question brought is
/// reported, more than one mark; and with nothing newer, no mark after the
/// answer although N was reported.
#[test]
fn unexplained_listing_asks_the_server() {
    let (s, _t) = rule_setup("t-rule-asks");
    add_thread(&s, "p1", 2, T0 + 200_000);
    add_thread(&s, "p2", 2, T0 + 250_000);
    // The question brings a newer reply.
    let (th, obs) = shown_thread(&s, "p1");
    shown(&th, "p1-r001");
    stored_reply(&s, "p1", "p1-new", T0 + 300_000);
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    no_more_marks(&s, &th, 0);
    assert_eq!(first_pages(&s, "p1"), 1);
    advance(&s, &th, GRACE + Duration::from_secs(1));
    wait_until("the question", || first_pages(&s, "p1") == 2);
    let q = s
        .mock
        .requests_to("GET", "/api/v1/chat.getThreadMessages")
        .pop()
        .unwrap();
    assert_eq!(q.query_param("count").as_deref(), Some("50"));
    assert_eq!(q.query_param("sort").as_deref(), Some(r#"{"ts":-1}"#));
    obs.wait_timeline("the reply the question brought", |t| {
        row(t, "p1-new").is_some()
    });
    no_more_marks(&s, &th, 0);
    shown(&th, "p1-new");
    wait_until("the mark", || reads_of(&s, "p1") == 1);
    no_more_marks(&s, &th, 1);
    assert_eq!(first_pages(&s, "p1"), 2);
    th.set_visible(false);
    // Nothing newer: marked once the answer is in, N being reported.
    let (th2, obs2) = shown_thread(&s, "p2");
    shown(&th2, "p2-r001");
    sub_change(&s, &["p2"], T0 + 400_000, T0 + 600_001);
    obs2.wait_timeline("listed", |t| listed(t, "p2"));
    no_more_marks(&s, &th2, 1);
    advance(&s, &th2, GRACE + Duration::from_secs(1));
    wait_until("the second thread's mark", || reads_of(&s, "p2") == 1);
    assert_eq!(first_pages(&s, "p2"), 2);
    no_more_marks(&s, &th2, 2);
}

/// Catches: a mark on the grace period alone (the reply held back by the
/// preview parser is announced by `lr`, the listing and the parent's
/// `tlm`, and comes only through the question).
#[test]
fn delayed_reply_is_never_marked_unseen() {
    let (s, t) = rule_setup("t-rule-delayed");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    shown(&th, "p1-r001");
    stored_reply(&s, "p1", "p1-link", T0 + 300_000);
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    parent_update(&s, "p1", T0 + 200_000, 3, T0 + 300_000);
    obs.wait_timeline("listed, the parent's count", |t| {
        listed(t, "p1") && t.thread.as_ref().is_some_and(|i| i.replies == 3)
    });
    advance(&s, &th, GRACE / 2);
    no_more_marks(&s, &th, 0);
    // The grace period ends; the question's answer is held.
    let page = Gate::new();
    *t.page_gate.lock().unwrap() = Some(page.clone());
    advance(&s, &th, GRACE);
    wait_until("the question", || first_pages(&s, "p1") == 2);
    advance(&s, &th, GRACE * 2);
    no_more_marks(&s, &th, 0);
    page.open();
    obs.wait_timeline("the reply", |t| row(t, "p1-link").is_some());
    no_more_marks(&s, &th, 0);
    shown(&th, "p1-link");
    wait_until("the mark", || reads(&s).len() == 1);
}

/// Catches: an `lr` move that does not re-arm a listed thread (a reply
/// announced again would be marked before it arrives); a second reply that
/// does not wait for the questions' spacing (a question sooner than a grace
/// period after the previous answer).
#[test]
fn lr_change_rearms_a_listed_thread() {
    let (s, _t) = rule_setup("t-rule-lr");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    bob_reply(&s, "p1", "p1-a", T0 + 300_000);
    obs.wait_timeline("the reply", |t| row(t, "p1-a").is_some());
    wait_until("the question at the reply", || first_pages(&s, "p1") == 2);
    // Asked, the reply not reported; then `lr` moves again.
    sub_change(&s, &["p1", "zz-1"], T0 + 400_000, T0 + 600_001);
    obs.wait_timeline("lr moved", |t| listed(t, "zz-1"));
    shown(&th, "p1-a");
    no_more_marks(&s, &th, 0);
    // The second reply: its question waits a grace period from the answer.
    bob_reply(&s, "p1", "p1-b", T0 + 400_000);
    obs.wait_timeline("the newer reply", |t| row(t, "p1-b").is_some());
    shown(&th, "p1-b");
    no_more_marks(&s, &th, 0);
    assert_eq!(first_pages(&s, "p1"), 2, "a question within the spacing");
    wait_until("the second question", || {
        s.account
            .advance_reading_clock_for_tests(GRACE + Duration::from_secs(1));
        first_pages(&s, "p1") == 3
    });
    wait_until("the mark", || reads(&s).len() == 1);
    no_more_marks(&s, &th, 1);
    assert_eq!(first_pages(&s, "p1"), 3);
}

/// Catches: an answered read forgotten after a mark (the subscription
/// change that lifts the guard and still lists the thread must find it
/// accounted for); no gap (a parent's `tlm` naming a reply the facade lacks,
/// with no `lr` move, marked without asking); and a gap the question
/// answered asked about again (one question per `tlm`). The mock's
/// `chat.readThread` sends no subscription change: the test sends it.
#[test]
fn stuck_tlm_is_answered_once() {
    let (s, _t) = rule_setup("t-rule-tlm");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    bob_reply(&s, "p1", "p1-a", T0 + 300_000);
    obs.wait_timeline("the reply", |t| row(t, "p1-a").is_some());
    wait_until("the question", || first_pages(&s, "p1") == 2);
    shown(&th, "p1-a");
    wait_until("the mark", || reads(&s).len() == 1);
    // The mark's subscription change, still listing it (no `lr` move): the
    // guard goes, the thread is still accounted for and marked again.
    sub_change(&s, &["p1", "zz-1"], T0 + 300_000, T0 + 600_001);
    obs.wait_timeline("the change", |t| listed(t, "zz-1"));
    wait_until("marked again (still listed)", || reads(&s).len() == 2);
    // The parent counts a later reply that was deleted meanwhile.
    parent_update(&s, "p1", T0 + 200_000, 4, T0 + 500_000);
    obs.wait_timeline("the parent", |t| {
        t.thread.as_ref().is_some_and(|i| i.replies == 4)
    });
    sub_change(&s, &["p1", "zz-2"], T0 + 300_000, T0 + 600_002);
    obs.wait_timeline("the next change", |t| listed(t, "zz-2"));
    no_more_marks(&s, &th, 2);
    assert_eq!(first_pages(&s, "p1"), 2);
    wait_until("the question for the tlm", || {
        s.account
            .advance_reading_clock_for_tests(GRACE + Duration::from_secs(1));
        first_pages(&s, "p1") == 3
    });
    wait_until("the mark after it", || reads(&s).len() == 3);
    advance(&s, &th, GRACE * 2);
    no_more_marks(&s, &th, 3);
    assert_eq!(first_pages(&s, "p1"), 3, "a second question for the tlm");
}

/// Catches: a first page asked before the listing taken as accounting for
/// it (`page_before`): the reply that listed the thread may be saved after
/// that page's query.
#[test]
fn listing_before_a_first_page_asked_earlier() {
    let (s, t) = rule_setup("t-rule-page-before");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let page = Gate::new();
    *t.page_gate.lock().unwrap() = Some(page.clone());
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    th.set_visible(true);
    s.mock
        .wait_request(|r| r.is("GET", "/api/v1/chat.getThreadMessages"));
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    page.open();
    obs.wait_timeline("the first page", loaded);
    shown(&th, "p1-r001");
    no_more_marks(&s, &th, 0);
    bob_reply(&s, "p1", "p1-new", T0 + 300_000);
    obs.wait_timeline("the reply", |t| row(t, "p1-new").is_some());
    shown(&th, "p1-new");
    wait_until("the mark", || reads(&s).len() == 1);
}

/// Catches: a reply that came with (or before) its listing taken as
/// accounting for it; also after a resume, whose resync brings the listing
/// and the reply in one batch. Marked after the grace period and one
/// question.
#[test]
fn listing_and_reply_in_one_batch() {
    let (s, _t) = rule_setup("t-rule-batch");
    add_thread(&s, "p1", 2, T0 + 200_000);
    add_thread(&s, "p2", 2, T0 + 250_000);
    let (th, obs) = shown_thread(&s, "p1");
    bob_reply(&s, "p1", "p1-new", T0 + 300_000);
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("the reply, listed", |t| {
        row(t, "p1-new").is_some() && listed(t, "p1")
    });
    shown(&th, "p1-new");
    no_more_marks(&s, &th, 0);
    advance(&s, &th, GRACE + Duration::from_secs(1));
    wait_until("the mark after the question", || reads_of(&s, "p1") == 1);
    assert_eq!(first_pages(&s, "p1"), 2);
    th.set_visible(false);
    // A resume: the resync's subscription lists the thread and its room
    // sync brings the reply.
    let (th2, obs2) = shown_thread(&s, "p2");
    let rk = s.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
    let now = rocketchat::RcDate::now().timestamp_millis();
    stored_reply(&s, "p2", "p2-new", now);
    let mut rest = subscription(THREADS);
    rest["tunread"] = json!(["p2"]);
    rest["lr"] = json!(iso(now));
    rest["_updatedAt"] = json!(iso(now));
    s.mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(
            200,
            json!({"update": subscriptions_with(rest), "remove": [], "success": true}),
        ),
    );
    s.rk.resume();
    obs2.wait_timeline("the reply and the listing", |t| {
        row(t, "p2-new").is_some() && listed(t, "p2")
    });
    shown(&th2, "p2-new");
    no_more_marks(&s, &th2, 1);
    wait_until("the question and the mark", || {
        s.account
            .advance_reading_clock_for_tests(GRACE + Duration::from_secs(1));
        reads_of(&s, "p2") == 1
    });
    assert_eq!(first_pages(&s, "p2"), 2);
}

/// A mark on its way when a newer reply comes, and failed after it: it failed
/// at the N it was sent with, so the newer reply, once it was on screen, is
/// marked. Seen to catch: the failure noted at the N of its answer (the thread
/// stays unread).
#[test]
fn a_reply_that_overtakes_a_failing_mark_is_marked() {
    let (s, t) = rule_setup("t-rule-markfail-late");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    bob_reply(&s, "p1", "p1-a", T0 + 300_000);
    obs.wait_timeline("the reply", |t| row(t, "p1-a").is_some());
    let gate = Gate::new();
    *t.read_gate.lock().unwrap() = Some(gate.clone());
    t.read_fail.store(1, Ordering::SeqCst);
    shown(&th, "p1-a");
    wait_until("the mark", || reads(&s).len() == 1);
    bob_reply(&s, "p1", "p1-b", T0 + 310_000);
    obs.wait_timeline("the newer reply", |t| row(t, "p1-b").is_some());
    shown(&th, "p1-b");
    no_more_marks(&s, &th, 1);
    gate.open();
    wait_until("the mark of the newer reply", || reads(&s).len() == 2);
    no_more_marks(&s, &th, 2);
}

/// Catches: a failed mark retried at once (or on typing, a draft, another
/// room's change), or never: it is retried at a new reply, when the thread
/// is shown again and at a reconnect.
#[test]
fn failed_thread_mark_retry_policy() {
    let (s, t) = rule_setup("t-rule-retry");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    bob_reply(&s, "p1", "p1-a", T0 + 300_000);
    obs.wait_timeline("the reply", |t| row(t, "p1-a").is_some());
    t.read_fail.store(1, Ordering::SeqCst);
    shown(&th, "p1-a");
    wait_until("the failed mark", || reads(&s).len() == 1);
    // Typing, a draft, another room's change: no retry.
    s.mock.stream(
        "stream-notify-room",
        &format!("{THREADS}/user-activity"),
        json!(["bob", ["user-typing"], {"tmid": "p1"}]),
    );
    obs.wait_timeline("typing", |t| t.typing.is_some());
    th.set_draft("a draft".into());
    let mut other = sub_event(MAIN);
    other["_updatedAt"] = json!({ "$date": T0 + 600_500 });
    other["unread"] = json!(5);
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", other]),
    );
    no_more_marks(&s, &th, 1);
    // A new reply: retried.
    bob_reply(&s, "p1", "p1-b", T0 + 310_000);
    obs.wait_timeline("the newer reply", |t| row(t, "p1-b").is_some());
    shown(&th, "p1-b");
    wait_until("the retry at a new reply", || reads(&s).len() == 2);
    // Listed again (the guard lifted), failing: retried when shown again.
    t.read_fail.store(1, Ordering::SeqCst);
    sub_change(&s, &["p1", "zz-1"], T0 + 300_000, T0 + 600_001);
    wait_until("the failed mark", || reads(&s).len() == 3);
    no_more_marks(&s, &th, 3);
    th.set_visible(false);
    th.set_visible(true);
    shown(&th, "p1-b");
    wait_until("the retry when shown", || reads(&s).len() == 4);
    // Listed again, failing: retried after a reconnect.
    t.read_fail.store(1, Ordering::SeqCst);
    sub_change(&s, &["p1", "zz-2"], T0 + 300_000, T0 + 600_002);
    wait_until("the failed mark", || reads(&s).len() == 5);
    no_more_marks(&s, &th, 5);
    let syncs = s.mock.requests_to("GET", "/api/v1/chat.syncMessages").len();
    s.mock.kill();
    wait_until("the resync", || {
        s.mock.requests_to("GET", "/api/v1/chat.syncMessages").len() > syncs
    });
    shown(&th, "p1-b");
    wait_until("the retry after the reconnect", || reads(&s).len() == 6);
}

/// Catches: a viewing that survives a reconnect (a report made before it
/// counted after the question answered).
#[test]
fn reconnect_restarts_the_viewing() {
    let (s, _t) = rule_setup("t-rule-reconnect");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    shown(&th, "p1-r001");
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    let syncs = s.mock.requests_to("GET", "/api/v1/chat.syncMessages").len();
    s.mock.kill();
    wait_until("the resync", || {
        s.mock.requests_to("GET", "/api/v1/chat.syncMessages").len() > syncs
    });
    wait_until("the question", || {
        s.account
            .advance_reading_clock_for_tests(GRACE + Duration::from_secs(1));
        first_pages(&s, "p1") == 2
    });
    no_more_marks(&s, &th, 0);
    shown(&th, "p1-r001");
    wait_until("the mark", || reads(&s).len() == 1);
}

/// A visible thread reconnects, and its host does what the snapshots tell
/// it. With nothing missed the resync still brings one with another
/// `viewing`: a report of the layout before it counts nothing, the same row
/// under the new number marks the thread. With a reply missed, only that
/// reply's report does, on screen at once or scrolled to later. Catches:
/// `message_shown` of a thread without the check of `viewing`, a number
/// that does not grow with the reconnect, or grows without a snapshot.
#[test]
fn a_reconnected_thread_is_marked_by_the_new_viewing_only() {
    for missed in [false, true] {
        let (s, _t) = rule_setup(&format!("t-rule-viewing-{missed}"));
        add_thread(&s, "p1", 2, T0 + 200_000);
        let (th, obs) = shown_thread(&s, "p1");
        let old = current(&th).viewing;
        th.message_shown("p1-r001".into(), old);
        if missed {
            stored_reply(&s, "p1", "p1-missed", T0 + 250_000);
        }
        sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
        obs.wait_timeline("listed", |t| listed(t, "p1"));
        s.mock.kill();
        let t = obs.wait_timeline("a new viewing with every reply", |t| {
            t.viewing > old && (!missed || row(t, "p1-missed").is_some())
        });
        let asked = || first_pages(&s, "p1") == 2;
        wait_until("the question", || {
            s.account
                .advance_reading_clock_for_tests(GRACE + Duration::from_secs(1));
            missed || asked()
        });
        for id in ["p1-r001", "p1-missed"] {
            th.message_shown(id.into(), old);
        }
        no_more_marks(&s, &th, 0);
        let now = current(&th).viewing;
        assert!(now >= t.viewing);
        th.message_shown("p1-r001".into(), now);
        if missed {
            no_more_marks(&s, &th, 0);
            th.message_shown("p1-missed".into(), now);
        }
        wait_until("the mark", || reads(&s).len() == 1);
    }
}

/// Catches: a viewing that survives a suspension (a report made before it
/// counted after the resume).
#[test]
fn suspension_restarts_the_viewing() {
    let (s, _t) = rule_setup("t-rule-suspend");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    shown(&th, "p1-r001");
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    let rk = s.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
    let syncs = s.mock.requests_to("GET", "/api/v1/chat.syncMessages").len();
    s.rk.resume();
    wait_until("the resync", || {
        s.mock.requests_to("GET", "/api/v1/chat.syncMessages").len() > syncs
    });
    wait_until("the question", || {
        s.account
            .advance_reading_clock_for_tests(GRACE + Duration::from_secs(1));
        first_pages(&s, "p1") == 2
    });
    no_more_marks(&s, &th, 0);
    shown(&th, "p1-r001");
    wait_until("the mark", || reads(&s).len() == 1);
}

/// Catches: a report of a hidden handle counted while another handle of
/// the thread is visible (design G5).
#[test]
fn only_visible_handles_reports_count() {
    let (s, _t) = rule_setup("t-rule-handles");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    let hidden_obs = RoomRec::new();
    let hidden = open_thread(&s.account, THREADS, "p1", &hidden_obs).unwrap();
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    bob_reply(&s, "p1", "p1-new", T0 + 300_000);
    obs.wait_timeline("the reply", |t| row(t, "p1-new").is_some());
    shown(&hidden, "p1-new");
    no_more_marks(&s, &th, 0);
    shown(&th, "p1-new");
    wait_until("the mark", || reads(&s).len() == 1);
}

/// Catches: a viewing that survives hiding the thread (a report made before
/// it was hidden counted once it is shown again).
#[test]
fn shown_again_waits_for_a_new_report() {
    let (s, _t) = rule_setup("t-rule-shown-again");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    shown(&th, "p1-r001");
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    th.set_visible(false);
    th.set_visible(true);
    // The new viewing's wait starts when the read rule runs after the show:
    // the clock moves only then (a show and an advance taken in one batch
    // would start the wait at the advanced time, and nothing would be asked).
    barrier(&th);
    advance(&s, &th, GRACE + Duration::from_secs(1));
    wait_until("the question", || first_pages(&s, "p1") == 2);
    no_more_marks(&s, &th, 0);
    shown(&th, "p1-r001");
    wait_until("the mark", || reads(&s).len() == 1);
}

/// An unread thread opened and read to its newest reply: its first page,
/// asked after the listing, is the read that accounts for it. Catches: a
/// question beyond the first page, a mark before the report, more than one
/// mark.
#[test]
fn opened_unread_thread_costs_only_its_first_page() {
    let (s, _t) = rule_setup("t-rule-open-unread");
    add_thread(&s, "p1", 2, T0 + 200_000);
    // The listing is in before the thread is opened (seen through a room
    // handle, which marks nothing while hidden).
    let room_obs = RoomRec::new();
    let _room = open(&s.account, THREADS, &room_obs).unwrap();
    room_obs.wait_timeline("the room", first_page);
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    room_obs.wait_timeline("listed", |t| listed(t, "p1"));
    let (th, _obs) = shown_thread(&s, "p1");
    shown(&th, "p1-r000");
    no_more_marks(&s, &th, 0);
    shown(&th, "p1-r001");
    wait_until("the mark", || reads(&s).len() == 1);
    advance(&s, &th, GRACE * 2);
    no_more_marks(&s, &th, 1);
    assert_eq!(first_pages(&s, "p1"), 1, "a question beyond the first page");
}

/// The X1 sequence up to its fill-in: `p1-link` (bob, with a link, held back
/// by the preview parser) is announced (`lr`, the listing, the parent's
/// `tlm`); the plain `p1-fast` overtakes it (its `lr`, the parent, the
/// reply), is reported while the question it caused is held; the question's
/// answer then brings `p1-link` below the report. Returns the thread and
/// its recorder with `p1-link` shown in the timeline and nothing marked.
fn overtaken_and_filled_in(s: &Setup, t: &ThreadRoutes) -> (Arc<rustket_ffi::Room>, Arc<RoomRec>) {
    add_thread(s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(s, "p1");
    shown(&th, "p1-r001");
    stored_reply(s, "p1", "p1-link", T0 + 300_000);
    sub_change(s, &["p1"], T0 + 300_000, T0 + 600_000);
    parent_update(s, "p1", T0 + 200_000, 3, T0 + 300_000);
    obs.wait_timeline("listed, the parent's count", |t| {
        listed(t, "p1") && t.thread.as_ref().is_some_and(|i| i.replies == 3)
    });
    no_more_marks(s, &th, 0);
    assert_eq!(
        first_pages(s, "p1"),
        1,
        "a question before the grace period"
    );
    let page = Gate::new();
    *t.page_gate.lock().unwrap() = Some(page.clone());
    // The fast reply in the server's order, each step seen before the next.
    sub_change(s, &["p1", "zz-1"], T0 + 301_000, T0 + 600_001);
    obs.wait_timeline("lr moved", |t| listed(t, "zz-1"));
    parent_update(s, "p1", T0 + 200_000, 4, T0 + 301_000);
    obs.wait_timeline("tlm moved", |t| {
        t.thread.as_ref().is_some_and(|i| i.replies == 4)
    });
    bob_reply(s, "p1", "p1-fast", T0 + 301_000);
    obs.wait_timeline("the fast reply", |t| row(t, "p1-fast").is_some());
    wait_until("the question at the reply", || first_pages(s, "p1") == 2);
    shown(&th, "p1-fast");
    no_more_marks(s, &th, 0);
    page.open();
    let tl = obs.wait_timeline("the reply the question brought", |t| {
        row(t, "p1-link").is_some()
    });
    let ids = ids(&tl);
    assert_eq!(&ids[ids.len() - 2..], ["p1-link", "p1-fast"]);
    no_more_marks(s, &th, 0);
    (th, obs)
}

/// X1 and D2: a reply held back by the preview parser and overtaken by a
/// later one. Catches: the later reply taken as accounting for the earlier
/// one's announcement (a mark at its report, review X1 sequence 1); the
/// question's fill-in below the report not waiting for its own report; no
/// mark once it is reported, or more than one; another question.
#[test]
fn overtaken_delayed_reply_is_not_marked_unseen() {
    let (s, t) = rule_setup("t-rule-overtaken");
    let (th, _obs) = overtaken_and_filled_in(&s, &t);
    shown(&th, "p1-link");
    wait_until("the mark", || reads(&s).len() == 1);
    advance(&s, &th, GRACE * 2);
    no_more_marks(&s, &th, 1);
    assert_eq!(first_pages(&s, "p1"), 2);
}

/// The same with no `lr` move after the listing (second reader's V/X1: the
/// fast reply alone used to account for the listing), the held-back reply
/// arriving live below the report while the question is out. Catches: a
/// mark at the fast reply's report before the question's answer; no mark,
/// or more than one, once both are reported and the answer is in.
#[test]
fn overtaken_reply_arriving_live_is_marked_once() {
    let (s, t) = rule_setup("t-rule-overtaken-live");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    shown(&th, "p1-r001");
    stored_reply(&s, "p1", "p1-link", T0 + 300_000);
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    parent_update(&s, "p1", T0 + 200_000, 3, T0 + 300_000);
    obs.wait_timeline("listed, the parent's count", |t| {
        listed(t, "p1") && t.thread.as_ref().is_some_and(|i| i.replies == 3)
    });
    no_more_marks(&s, &th, 0);
    let page = Gate::new();
    *t.page_gate.lock().unwrap() = Some(page.clone());
    parent_update(&s, "p1", T0 + 200_000, 4, T0 + 301_000);
    bob_reply(&s, "p1", "p1-fast", T0 + 301_000);
    obs.wait_timeline("the fast reply", |t| {
        row(t, "p1-fast").is_some() && t.thread.as_ref().is_some_and(|i| i.replies == 4)
    });
    wait_until("the question at the reply", || first_pages(&s, "p1") == 2);
    shown(&th, "p1-fast");
    no_more_marks(&s, &th, 0);
    let mut late = live_message(THREADS, "p1-link", T0 + 300_000, "reply");
    late["tmid"] = json!("p1");
    push_message(&s.mock, late);
    let tl = obs.wait_timeline("the late reply", |t| row(t, "p1-link").is_some());
    let ids = ids(&tl);
    assert_eq!(&ids[ids.len() - 2..], ["p1-link", "p1-fast"]);
    shown(&th, "p1-link");
    no_more_marks(&s, &th, 0);
    page.open();
    wait_until("the mark after the answer", || reads(&s).len() == 1);
    advance(&s, &th, GRACE * 2);
    no_more_marks(&s, &th, 1);
    assert_eq!(first_pages(&s, "p1"), 2);
}

/// D2: a fill-in deleted before it is reported holds the mark no more.
#[test]
fn deleted_fill_in_no_longer_holds_the_mark() {
    let (s, t) = rule_setup("t-rule-fill-deleted");
    let (th, obs) = overtaken_and_filled_in(&s, &t);
    s.mock.stream(
        "stream-notify-room",
        &format!("{THREADS}/deleteMessage"),
        json!([{"_id": "p1-link"}]),
    );
    obs.wait_timeline("the fill-in gone", |t| row(t, "p1-link").is_none());
    wait_until("the mark", || reads(&s).len() == 1);
    no_more_marks(&s, &th, 1);
}

/// D2: a new viewing drops the fill-ins with the reports: shown again, the
/// thread is marked once its newest reply is reported again.
#[test]
fn new_viewing_drops_the_fill_ins() {
    let (s, t) = rule_setup("t-rule-fill-viewing");
    let (th, _obs) = overtaken_and_filled_in(&s, &t);
    th.set_visible(false);
    th.set_visible(true);
    no_more_marks(&s, &th, 0);
    shown(&th, "p1-fast");
    wait_until("the mark", || reads(&s).len() == 1);
    no_more_marks(&s, &th, 1);
}

/// X1 sequence 2 and X6: the user's own reply (from another device)
/// overtakes a held-back one. Catches: an own reply that explains (a
/// question at once) or accounts (a mark at its report); the question's
/// fill-in, older than the reported own reply, marked unreported; no mark
/// once it is reported.
#[test]
fn reply_filled_in_below_the_report_waits_for_its_report() {
    let (s, _t) = rule_setup("t-rule-filled");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    shown(&th, "p1-r001");
    stored_reply(&s, "p1", "p1-link", T0 + 300_000);
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    parent_update(&s, "p1", T0 + 200_000, 3, T0 + 300_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    // The user's own reply, sent elsewhere: it arrives on the stream.
    let mut own = live_message(THREADS, "p1-own", T0 + 302_000, "own");
    own["u"] = json!({"_id": UID, "username": "alice", "name": "Alice"});
    own["tmid"] = json!("p1");
    let mut stored = message(THREADS, "p1-own", T0 + 302_000, (UID, "alice"), "own");
    stored["tmid"] = json!("p1");
    put(&s, stored);
    sub_change(&s, &["p1"], T0 + 302_000, T0 + 600_001);
    parent_update(&s, "p1", T0 + 200_000, 4, T0 + 302_000);
    push_message(&s.mock, own);
    obs.wait_timeline("the own reply", |t| row(t, "p1-own").is_some());
    shown(&th, "p1-own");
    no_more_marks(&s, &th, 0);
    assert_eq!(
        first_pages(&s, "p1"),
        1,
        "an own reply explained the listing"
    );
    advance(&s, &th, GRACE + Duration::from_secs(1));
    obs.wait_timeline("the reply the question brought", |t| {
        row(t, "p1-link").is_some()
    });
    no_more_marks(&s, &th, 0);
    shown(&th, "p1-link");
    wait_until("the mark", || reads(&s).len() == 1);
    no_more_marks(&s, &th, 1);
}

/// X6: an answer from before the latest re-arm does not count as asked.
#[test]
fn answer_before_a_rearm_does_not_count() {
    let (s, _t) = rule_setup("t-rule-old-answer");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    stored_reply(&s, "p1", "p1-q", T0 + 300_000);
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    advance(&s, &th, GRACE + Duration::from_secs(1));
    wait_until("the question", || first_pages(&s, "p1") == 2);
    obs.wait_timeline("the answer", |t| row(t, "p1-q").is_some());
    barrier(&th);
    sub_change(&s, &["p1", "zz-1"], T0 + 310_000, T0 + 600_001);
    obs.wait_timeline("re-armed", |t| listed(t, "zz-1"));
    shown(&th, "p1-q");
    no_more_marks(&s, &th, 0);
    advance(&s, &th, GRACE + Duration::from_secs(1));
    wait_until("the mark after a new question", || reads(&s).len() == 1);
    assert_eq!(first_pages(&s, "p1"), 3);
}

/// X7: a pending own reply reported on screen is not N's report.
#[test]
fn pending_reply_report_does_not_count() {
    let (s, _t) = rule_setup("t-rule-pending");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    bob_reply(&s, "p1", "p1-new", T0 + 300_000);
    obs.wait_timeline("the reply", |t| row(t, "p1-new").is_some());
    wait_until("the question", || first_pages(&s, "p1") == 2);
    let g = Gate::new();
    *s.rooms.send_gate.lock().unwrap() = Some(g.clone());
    let id = reply(&th, "mine", false).unwrap();
    obs.wait_timeline("the pending row", |t| row(t, &id).is_some());
    shown(&th, id.clone());
    no_more_marks(&s, &th, 0);
    shown(&th, "p1-new");
    wait_until("the mark", || reads(&s).len() == 1);
    g.open();
}

/// X5: a question answered with messages of another thread and of another
/// room: none reaches a timeline; the thread is asked and marked.
#[test]
fn question_answer_keeps_to_its_thread() {
    let (s, t) = rule_setup("t-rule-answer");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let other_obs = RoomRec::new();
    let other = open(&s.account, OTHER, &other_obs).unwrap();
    other_obs.wait_timeline("the other room", |t| t.first_page_loaded);
    let (th, obs) = shown_thread(&s, "p1");
    shown(&th, "p1-r001");
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    let mut a = message(THREADS, "x-p2", T0 + 400_000, (BOB, "bob"), "other thread");
    a["tmid"] = json!("p2");
    let mut b = message(OTHER, "x-other", T0 + 400_000, (BOB, "bob"), "other room");
    b["tmid"] = json!("p1");
    let c = message(
        OTHER,
        "x-other-top",
        T0 + 400_000,
        (BOB, "bob"),
        "other top",
    );
    *t.page_reply.lock().unwrap() = Some(Reply::json(
        200,
        json!({"messages": [a, b, c], "count": 3, "offset": 0, "total": 3, "success": true}),
    ));
    advance(&s, &th, GRACE + Duration::from_secs(1));
    wait_until("the question", || first_pages(&s, "p1") == 2);
    wait_until("the mark", || reads(&s).len() == 1);
    barrier(&th);
    std::thread::sleep(QUIET);
    assert!(row(&th.snapshot(), "x-other").is_none());
    assert!(row(&th.snapshot(), "x-p2").is_none());
    let o = other.snapshot();
    assert!(
        row(&o, "x-other-top").is_none(),
        "another room's message applied"
    );
    assert!(row(&o, "x-other").is_none());
}

/// X2: the grace period ends by its own timer when nothing else happens (a
/// real short grace period; no input after the listing but the report).
#[test]
fn grace_ends_by_its_timer() {
    let (s, _t) = rule_setup("t-rule-timer");
    s.account
        .set_unexplained_grace_for_tests(Duration::from_millis(400));
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    shown(&th, "p1-r001");
    stored_reply(&s, "p1", "p1-new", T0 + 300_000);
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    wait_until("the question", || first_pages(&s, "p1") == 2);
    obs.wait_timeline("the reply", |t| row(t, "p1-new").is_some());
    shown(&th, "p1-new");
    wait_until("the mark", || reads(&s).len() == 1);
}

/// R1, X3 and X4: one question at a time; the grace period runs from the
/// first unaccounted moment (a re-arm does not restart it); the next
/// question no sooner than a grace period after an answer; a failed
/// question is not asked again in a loop, but at a reconnect.
#[test]
fn question_spacing_and_failure() {
    let (s, t) = rule_setup("t-rule-questions");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    shown(&th, "p1-r001");
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    // A re-arm half-way does not restart the grace period.
    advance(&s, &th, GRACE / 2);
    sub_change(&s, &["p1", "zz-1"], T0 + 310_000, T0 + 600_001);
    obs.wait_timeline("re-armed", |t| listed(t, "zz-1"));
    let page = Gate::new();
    *t.page_gate.lock().unwrap() = Some(page.clone());
    advance(&s, &th, GRACE / 2 + Duration::from_secs(1));
    wait_until("the first question", || first_pages(&s, "p1") == 2);
    // Held: no second question beside it.
    advance(&s, &th, GRACE * 3);
    advance(&s, &th, GRACE * 3);
    std::thread::sleep(QUIET);
    assert_eq!(
        first_pages(&s, "p1"),
        2,
        "a second question while one is out"
    );
    // Re-armed while it was out: its answer does not count; the next one only
    // after a new grace period.
    sub_change(&s, &["p1", "zz-2"], T0 + 320_000, T0 + 600_002);
    obs.wait_timeline("re-armed again", |t| listed(t, "zz-2"));
    page.open();
    barrier(&th);
    std::thread::sleep(QUIET);
    assert_eq!(
        first_pages(&s, "p1"),
        2,
        "a question at once after an answer"
    );
    // That next question fails: not asked again in a loop.
    t.page_fail.store(1, Ordering::SeqCst);
    advance(&s, &th, GRACE + Duration::from_secs(1));
    wait_until("the failing question", || first_pages(&s, "p1") == 3);
    for _ in 0..3 {
        advance(&s, &th, GRACE * 2);
    }
    std::thread::sleep(QUIET);
    assert_eq!(
        first_pages(&s, "p1"),
        3,
        "a failed question asked again in a loop"
    );
    // A reconnect is an occasion: asked again after a grace period.
    let syncs = s.mock.requests_to("GET", "/api/v1/chat.syncMessages").len();
    s.mock.kill();
    wait_until("the resync", || {
        s.mock.requests_to("GET", "/api/v1/chat.syncMessages").len() > syncs
    });
    wait_until("the question after the reconnect", || {
        s.account
            .advance_reading_clock_for_tests(GRACE + Duration::from_secs(1));
        first_pages(&s, "p1") >= 4
    });
}

/// R1 and X4: a failed question is asked again only at an occasion (shown
/// again) or a newer N, never after a grace period alone.
#[test]
fn failed_question_waits_for_an_occasion() {
    let (s, t) = rule_setup("t-rule-qfail");
    add_thread(&s, "p1", 2, T0 + 200_000);
    add_thread(&s, "p2", 2, T0 + 250_000);
    let (th, obs) = shown_thread(&s, "p1");
    shown(&th, "p1-r001");
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    t.page_fail.store(1, Ordering::SeqCst);
    advance(&s, &th, GRACE + Duration::from_secs(1));
    wait_until("the failed question", || first_pages(&s, "p1") == 2);
    for _ in 0..5 {
        advance(&s, &th, GRACE + Duration::from_secs(1));
    }
    no_more_marks(&s, &th, 0);
    assert_eq!(
        first_pages(&s, "p1"),
        2,
        "a failed question asked again in a loop"
    );
    th.set_visible(false);
    th.set_visible(true);
    wait_until("the question after the show", || {
        s.account
            .advance_reading_clock_for_tests(GRACE + Duration::from_secs(1));
        first_pages(&s, "p1") == 3
    });
    th.set_visible(false);
    // A newer N (the user's own reply, which explains nothing) clears it.
    let (th2, obs2) = shown_thread(&s, "p2");
    shown(&th2, "p2-r001");
    sub_change(&s, &["p1", "p2"], T0 + 400_000, T0 + 600_001);
    obs2.wait_timeline("listed", |t| listed(t, "p2"));
    t.page_fail.store(1, Ordering::SeqCst);
    advance(&s, &th2, GRACE + Duration::from_secs(1));
    wait_until("the failed question", || first_pages(&s, "p2") == 2);
    for _ in 0..3 {
        advance(&s, &th2, GRACE + Duration::from_secs(1));
    }
    assert_eq!(
        first_pages(&s, "p2"),
        2,
        "a failed question asked again in a loop"
    );
    let mut own = live_message(THREADS, "p2-own", T0 + 260_000, "mine");
    own["u"] = json!({"_id": UID, "username": "alice", "name": "alice"});
    own["tmid"] = json!("p2");
    push_message(&s.mock, own);
    obs2.wait_timeline("the own reply", |t| row(t, "p2-own").is_some());
    wait_until("the question after a newer N", || {
        s.account
            .advance_reading_clock_for_tests(GRACE + Duration::from_secs(1));
        first_pages(&s, "p2") == 3
    });
}

/// A question on its way when a newer reply comes, and failed after it: it
/// failed at the N it asked with, so the newer N asks once more, a grace
/// period after the failure, and when that one fails too, nothing asks again.
/// Seen to catch: the failure noted at the N of its answer.
#[test]
fn a_reply_that_overtakes_a_failing_question_asks_once_more() {
    let (s, t) = rule_setup("t-rule-qfail-late");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    shown(&th, "p1-r001");
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    let gate = Gate::new();
    *t.page_gate.lock().unwrap() = Some(gate.clone());
    t.page_fail.store(2, Ordering::SeqCst);
    advance(&s, &th, GRACE + Duration::from_secs(1));
    wait_until("the question", || first_pages(&s, "p1") == 2);
    // The user's own reply, which explains nothing.
    let mut own = live_message(THREADS, "p1-own", T0 + 260_000, "mine");
    own["u"] = json!({"_id": UID, "username": "alice", "name": "alice"});
    own["tmid"] = json!("p1");
    push_message(&s.mock, own);
    obs.wait_timeline("the own reply", |t| row(t, "p1-own").is_some());
    gate.open();
    wait_until("the question for the newer N", || {
        s.account
            .advance_reading_clock_for_tests(GRACE + Duration::from_secs(1));
        first_pages(&s, "p1") == 3
    });
    for _ in 0..5 {
        advance(&s, &th, GRACE + Duration::from_secs(1));
    }
    no_more_marks(&s, &th, 0);
    assert_eq!(
        first_pages(&s, "p1"),
        3,
        "a failed question asked again in a loop"
    );
}

/// R1 and X3: no question while no handle of the thread is visible; shown
/// again, it waits a whole grace period (a hidden thread drops its wait).
#[test]
fn no_question_while_hidden() {
    let (s, _t) = rule_setup("t-rule-hidden");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    shown(&th, "p1-r001");
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    advance(&s, &th, GRACE / 2);
    th.set_visible(false);
    for _ in 0..3 {
        advance(&s, &th, GRACE + Duration::from_secs(1));
    }
    std::thread::sleep(QUIET);
    assert_eq!(first_pages(&s, "p1"), 1, "a question while hidden");
    th.set_visible(true);
    barrier(&th);
    std::thread::sleep(QUIET);
    assert_eq!(first_pages(&s, "p1"), 1, "asked at once when shown again");
    advance(&s, &th, GRACE + Duration::from_secs(1));
    wait_until("the question once shown", || first_pages(&s, "p1") == 2);
}

/// R1: no question while the room catches up.
#[test]
fn no_question_while_catching_up() {
    let (s, _t) = rule_setup("t-rule-catchup");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    shown(&th, "p1-r001");
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    let sync = Gate::new();
    *s.rooms.sync_gate.lock().unwrap() = Some(sync.clone());
    s.mock.kill();
    s.mock
        .wait_request(|r| r.is("GET", "/api/v1/chat.syncMessages"));
    for _ in 0..3 {
        advance(&s, &th, GRACE + Duration::from_secs(1));
    }
    std::thread::sleep(QUIET);
    assert_eq!(first_pages(&s, "p1"), 1, "a question while catching up");
    sync.open();
    wait_until("the question after the catch-up", || {
        s.account
            .advance_reading_clock_for_tests(GRACE + Duration::from_secs(1));
        first_pages(&s, "p1") == 2
    });
}

// --- the read rule: what the re-check of the fix round added ----------------

/// A `load_older` page while the thread is not accounted for is not a read
/// of its newest replies (it would mark with the announced reply never
/// held).
#[test]
fn older_page_is_not_a_read() {
    let (s, _t) = rule_setup("t-g-older");
    add_thread(&s, "p1", 60, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    shown(&th, "p1-r059");
    stored_reply(&s, "p1", "p1-link", T0 + 300_000);
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    assert_eq!(older(&th), Ok(true));
    no_more_marks(&s, &th, 0);
    assert_eq!(first_pages(&s, "p1"), 1);
    advance(&s, &th, GRACE + Duration::from_secs(1));
    obs.wait_timeline("the reply the question brought", |t| {
        row(t, "p1-link").is_some()
    });
    no_more_marks(&s, &th, 0);
    shown(&th, "p1-link");
    wait_until("the mark", || reads(&s).len() == 1);
}

/// A failed question spaces the next one as an answer does (a newer reply
/// from someone else after a failure does not ask at once: a rate limit
/// would otherwise cost one request per reply). The newer reply comes after
/// the actor took the failure (its log line), not only after the request
/// was made: taken after the reply, the failure would hold the question
/// back for that reply too.
#[test]
fn failed_question_spaces_the_next() {
    let logs = logs();
    let (s, t) = rule_setup("t-g-fail-spacing");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    shown(&th, "p1-r001");
    stored_reply(&s, "p1", "p1-link", T0 + 300_000);
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    t.page_fail.store(1, Ordering::SeqCst);
    advance(&s, &th, GRACE + Duration::from_secs(1));
    wait_until("the failed question", || first_pages(&s, "p1") == 2);
    wait_log(&logs, &s.account.server_id(), "thread question failed");
    barrier(&th);
    bob_reply(&s, "p1", "p1-new", T0 + 301_000);
    obs.wait_timeline("the newer reply", |t| row(t, "p1-new").is_some());
    barrier(&th);
    std::thread::sleep(QUIET);
    assert_eq!(
        first_pages(&s, "p1"),
        2,
        "a question at once after a failed one"
    );
    advance(&s, &th, GRACE + Duration::from_secs(1));
    wait_until("the next question", || first_pages(&s, "p1") == 3);
}

/// A fill-in reported through a hidden handle is not settled.
#[test]
fn hidden_report_does_not_settle_a_fill_in() {
    let (s, t) = rule_setup("t-g-fill-hidden");
    let (th, _obs) = overtaken_and_filled_in(&s, &t);
    let hobs = RoomRec::new();
    let hidden = open_thread(&s.account, THREADS, "p1", &hobs).unwrap();
    shown(&hidden, "p1-link");
    no_more_marks(&s, &th, 0);
    shown(&th, "p1-link");
    wait_until("the mark", || reads(&s).len() == 1);
}

/// Two replies held back and overtaken, both filled in below the report:
/// each holds the mark until reported.
#[test]
fn two_fill_ins_each_hold_the_mark() {
    let (s, t) = rule_setup("t-g-two-fills");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    shown(&th, "p1-r001");
    stored_reply(&s, "p1", "p1-link1", T0 + 300_000);
    stored_reply(&s, "p1", "p1-link2", T0 + 300_500);
    sub_change(&s, &["p1"], T0 + 300_500, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    let page = Gate::new();
    *t.page_gate.lock().unwrap() = Some(page.clone());
    bob_reply(&s, "p1", "p1-fast", T0 + 301_000);
    obs.wait_timeline("the fast reply", |t| row(t, "p1-fast").is_some());
    wait_until("the question at the reply", || first_pages(&s, "p1") == 2);
    shown(&th, "p1-fast");
    page.open();
    obs.wait_timeline("both filled in", |t| {
        row(t, "p1-link1").is_some() && row(t, "p1-link2").is_some()
    });
    no_more_marks(&s, &th, 0);
    shown(&th, "p1-link2");
    no_more_marks(&s, &th, 0);
    shown(&th, "p1-link1");
    wait_until("the mark", || reads(&s).len() == 1);
}

/// No question while a mark of the thread from here is in flight.
#[test]
fn no_question_while_a_mark_is_in_flight() {
    let (s, t) = rule_setup("t-g-mark-flight");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    bob_reply(&s, "p1", "p1-a", T0 + 300_000);
    obs.wait_timeline("the reply", |t| row(t, "p1-a").is_some());
    wait_until("the question", || first_pages(&s, "p1") == 2);
    let read = Gate::new();
    *t.read_gate.lock().unwrap() = Some(read.clone());
    shown(&th, "p1-a");
    wait_until("the mark", || reads(&s).len() == 1);
    // While it is out: an `lr` move and a newer reply, the spacing over.
    sub_change(&s, &["p1", "zz-1"], T0 + 310_000, T0 + 600_001);
    obs.wait_timeline("re-armed", |t| listed(t, "zz-1"));
    bob_reply(&s, "p1", "p1-b", T0 + 310_000);
    obs.wait_timeline("the newer reply", |t| row(t, "p1-b").is_some());
    advance(&s, &th, GRACE * 2);
    advance(&s, &th, GRACE * 2);
    std::thread::sleep(QUIET);
    assert_eq!(first_pages(&s, "p1"), 2, "a question with a mark in flight");
    read.open();
    wait_until("the question after the mark", || {
        s.account
            .advance_reading_clock_for_tests(GRACE + Duration::from_secs(1));
        first_pages(&s, "p1") == 3
    });
}

/// The user's own reply (sent elsewhere, held back by its preview and
/// overtaken) brought in below the report holds nothing.
#[test]
fn own_fill_in_holds_nothing() {
    let (s, t) = rule_setup("t-g-own-fill");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    shown(&th, "p1-r001");
    let mut own = message(THREADS, "p1-ownlink", T0 + 300_000, (UID, "alice"), "own");
    own["tmid"] = json!("p1");
    put(&s, own);
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    let page = Gate::new();
    *t.page_gate.lock().unwrap() = Some(page.clone());
    sub_change(&s, &["p1", "zz-1"], T0 + 301_000, T0 + 600_001);
    obs.wait_timeline("lr moved", |t| listed(t, "zz-1"));
    bob_reply(&s, "p1", "p1-fast", T0 + 301_000);
    obs.wait_timeline("the fast reply", |t| row(t, "p1-fast").is_some());
    wait_until("the question at the reply", || first_pages(&s, "p1") == 2);
    shown(&th, "p1-fast");
    no_more_marks(&s, &th, 0);
    page.open();
    obs.wait_timeline("the own reply brought in", |t| {
        row(t, "p1-ownlink").is_some()
    });
    wait_until("the mark", || reads(&s).len() == 1);
}

/// A reply the question brings above the newest report (not N) is no
/// fill-in: N's report marks.
#[test]
fn reply_brought_above_the_report_is_no_fill_in() {
    let (s, _t) = rule_setup("t-g-above");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    shown(&th, "p1-r001");
    stored_reply(&s, "p1", "p1-a", T0 + 300_000);
    stored_reply(&s, "p1", "p1-b", T0 + 301_000);
    sub_change(&s, &["p1"], T0 + 301_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    advance(&s, &th, GRACE + Duration::from_secs(1));
    obs.wait_timeline("both brought", |t| {
        row(t, "p1-a").is_some() && row(t, "p1-b").is_some()
    });
    shown(&th, "p1-b");
    wait_until("the mark", || reads(&s).len() == 1);
}

/// With nothing reported in the viewing, what the question brings is no
/// fill-in: N's report marks.
#[test]
fn nothing_reported_no_fill_in() {
    let (s, _t) = rule_setup("t-g-unreported");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    stored_reply(&s, "p1", "p1-a", T0 + 300_000);
    stored_reply(&s, "p1", "p1-b", T0 + 301_000);
    sub_change(&s, &["p1"], T0 + 301_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    advance(&s, &th, GRACE + Duration::from_secs(1));
    obs.wait_timeline("both brought", |t| {
        row(t, "p1-a").is_some() && row(t, "p1-b").is_some()
    });
    shown(&th, "p1-b");
    wait_until("the mark", || reads(&s).len() == 1);
}

/// A fill-in goes when the thread is read elsewhere (unlisted); a later
/// reply needs only its own report.
#[test]
fn unlisting_drops_the_fill_ins() {
    let (s, t) = rule_setup("t-g-fill-unlisted");
    let (th, obs) = overtaken_and_filled_in(&s, &t);
    sub_change(&s, &[], T0 + 301_000, T0 + 600_002);
    obs.wait_timeline("unlisted", |t| !listed(t, "p1"));
    barrier(&th);
    sub_change(&s, &["p1"], T0 + 310_000, T0 + 600_003);
    obs.wait_timeline("listed again", |t| listed(t, "p1"));
    bob_reply(&s, "p1", "p1-c", T0 + 310_000);
    obs.wait_timeline("the new reply", |t| row(t, "p1-c").is_some());
    shown(&th, "p1-c");
    wait_until("the mark", || {
        s.account
            .advance_reading_clock_for_tests(GRACE + Duration::from_secs(1));
        reads(&s).len() == 1
    });
}

/// An unread thread opened whose parent's `tlm` is ahead of the newest reply
/// the user can see (a reply deleted or hidden) costs no question: the
/// first page was sent while the parent carried that `tlm`.
#[test]
fn opened_thread_with_tlm_ahead_costs_only_its_first_page() {
    let (s, _t) = rule_setup("t-g-open-tlm");
    let mut p = message(THREADS, "p1", T0 + 200_000, (BOB, "bob"), "parent p1");
    p["tcount"] = json!(3);
    p["tlm"] = json!(iso(T0 + 250_000));
    p["replies"] = json!([BOB]);
    put(&s, p);
    for (i, ts) in [(0, 201_000), (1, 202_000)] {
        let mut r = message(
            THREADS,
            &format!("p1-r{i:03}"),
            T0 + ts,
            (BOB, "bob"),
            "reply",
        );
        r["tmid"] = json!("p1");
        put(&s, r);
    }
    let room_obs = RoomRec::new();
    let _room = open(&s.account, THREADS, &room_obs).unwrap();
    room_obs.wait_timeline("the room", first_page);
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    room_obs.wait_timeline("listed", |t| listed(t, "p1"));
    let (th, _obs) = shown_thread(&s, "p1");
    shown(&th, "p1-r001");
    wait_until("the mark", || reads(&s).len() == 1);
    advance(&s, &th, GRACE * 2);
    no_more_marks(&s, &th, 1);
    assert_eq!(first_pages(&s, "p1"), 1, "a question beyond the first page");
}

/// The next question waits a whole grace period after the previous answer.
#[test]
fn spacing_is_a_whole_grace_period() {
    let (s, _t) = rule_setup("t-g-spacing");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    bob_reply(&s, "p1", "p1-a", T0 + 300_000);
    obs.wait_timeline("the reply", |t| row(t, "p1-a").is_some());
    wait_until("the question at the reply", || first_pages(&s, "p1") == 2);
    barrier(&th);
    sub_change(&s, &["p1", "zz-1"], T0 + 310_000, T0 + 600_001);
    obs.wait_timeline("re-armed", |t| listed(t, "zz-1"));
    bob_reply(&s, "p1", "p1-b", T0 + 310_000);
    obs.wait_timeline("the newer reply", |t| row(t, "p1-b").is_some());
    advance(&s, &th, GRACE - Duration::from_secs(5));
    std::thread::sleep(QUIET);
    assert_eq!(first_pages(&s, "p1"), 2, "a question within the spacing");
    advance(&s, &th, Duration::from_secs(10));
    wait_until("the question after the spacing", || {
        first_pages(&s, "p1") == 3
    });
}

/// A question its grace period's own timer sent, re-armed while it is out
/// (a newer reply): the next one goes no sooner than a grace period after
/// its answer (real timers, compared by the mock's request times: valid at
/// any speed; a slow machine can only miss a defect).
#[test]
fn spacing_after_a_question_its_timer_sent() {
    let (s, t) = rule_setup("t-g-timer-spacing");
    let grace = Duration::from_millis(800);
    s.account.set_unexplained_grace_for_tests(grace);
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    shown(&th, "p1-r001");
    stored_reply(&s, "p1", "p1-q", T0 + 300_000);
    let page = Gate::new();
    *t.page_gate.lock().unwrap() = Some(page.clone());
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    obs.wait_timeline("listed", |t| listed(t, "p1"));
    wait_until("the question its timer sent", || first_pages(&s, "p1") == 2);
    sub_change(&s, &["p1", "zz-1"], T0 + 310_000, T0 + 600_001);
    bob_reply(&s, "p1", "p1-b", T0 + 310_000);
    obs.wait_timeline("the newer reply", |t| {
        row(t, "p1-b").is_some() && listed(t, "zz-1")
    });
    page.open();
    wait_until("the next question", || first_pages(&s, "p1") == 3);
    let q: Vec<_> = s
        .mock
        .requests_to("GET", "/api/v1/chat.getThreadMessages")
        .into_iter()
        .filter(|r| {
            r.query_param("tmid").as_deref() == Some("p1")
                && r.query_param("offset").as_deref() == Some("0")
        })
        .collect();
    assert!(q[2].at >= q[1].at + grace, "a question within the spacing");
}

/// A suspension drops the fill-ins with the reports; after the resume N's
/// report marks.
#[test]
fn suspension_drops_the_fill_ins() {
    let (s, t) = rule_setup("t-g-fill-suspend");
    let (th, _obs) = overtaken_and_filled_in(&s, &t);
    let rk = s.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
    let syncs = s.mock.requests_to("GET", "/api/v1/chat.syncMessages").len();
    s.rk.resume();
    wait_until("the resync", || {
        s.mock.requests_to("GET", "/api/v1/chat.syncMessages").len() > syncs
    });
    wait_until("the mark", || {
        shown(&th, "p1-fast");
        s.account
            .advance_reading_clock_for_tests(GRACE + Duration::from_secs(1));
        reads(&s).len() == 1
    });
}

/// A thread on screen reconnects; twenty replies were missed. While the
/// resync runs a live reply arrives and is reported, then the resync fills the
/// twenty in below it: the thread gets another `viewing` and is marked once
/// each of them was on screen, not by the newest reply reported again. Seen to
/// catch: the replies of a room sync not taken for fill-ins (a mark at once,
/// the number unchanged).
#[test]
fn replies_a_resync_fills_in_below_the_report_hold_the_mark() {
    let (s, _t) = rule_setup("t-rule-sync-gap");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let (th, obs) = shown_thread(&s, "p1");
    shown(&th, "p1-r001");
    let missed: Vec<String> = (0..20).map(|i| format!("p1-m{i:02}")).collect();
    for (i, id) in (0i64..).zip(&missed) {
        stored_reply(&s, "p1", id, T0 + 250_000 + i * 1_000);
    }
    let sync = Gate::new();
    *s.rooms.sync_gate.lock().unwrap() = Some(sync.clone());
    let syncs = s.mock.requests_to("GET", "/api/v1/chat.syncMessages").len();
    s.mock.kill();
    wait_until("the resync", || {
        s.mock.requests_to("GET", "/api/v1/chat.syncMessages").len() > syncs
    });
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    bob_reply(&s, "p1", "p1-live", T0 + 300_000);
    obs.wait_timeline("the live reply", |t| {
        row(t, "p1-live").is_some() && listed(t, "p1")
    });
    let old = current(&th).viewing;
    shown(&th, "p1-live");
    no_more_marks(&s, &th, 0);
    sync.open();
    let t = obs.wait_timeline("the missed replies", |t| {
        missed.iter().all(|id| row(t, id).is_some())
    });
    advance(&s, &th, GRACE * 2);
    no_more_marks(&s, &th, 0);
    assert!(t.viewing > old, "the replies came under the old number");
    shown(&th, "p1-live");
    for id in missed.iter().rev().take(19) {
        shown(&th, id);
    }
    no_more_marks(&s, &th, 0);
    shown(&th, &missed[0]);
    wait_until("the mark", || reads(&s).len() == 1);
}

/// A first page that lands below a live reply already reported fills in
/// nothing: it starts the thread's rows, which are laid out as the thread
/// loads, so the report of N marks (as when the page lands first).
#[test]
fn first_page_below_a_live_report_is_not_waited_for() {
    let (s, t) = rule_setup("t-g-page-below");
    add_thread(&s, "p1", 2, T0 + 200_000);
    let room_obs = RoomRec::new();
    let _room = open(&s.account, THREADS, &room_obs).unwrap();
    room_obs.wait_timeline("the room", first_page);
    sub_change(&s, &["p1"], T0 + 300_000, T0 + 600_000);
    room_obs.wait_timeline("listed", |t| listed(t, "p1"));
    // The first page is slow; a new reply streams in meanwhile and the host
    // shows and reports it (and the parent).
    let page = Gate::new();
    *t.page_gate.lock().unwrap() = Some(page.clone());
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, "p1", &obs).unwrap();
    th.set_visible(true);
    s.mock
        .wait_request(|r| r.is("GET", "/api/v1/chat.getThreadMessages"));
    bob_reply(&s, "p1", "p1-new", T0 + 300_000);
    obs.wait_timeline("the live reply", |t| row(t, "p1-new").is_some());
    shown(&th, "p1");
    shown(&th, "p1-new");
    no_more_marks(&s, &th, 0);
    page.open();
    obs.wait_timeline("the first page", |t| {
        loaded(t) && row(t, "p1-r000").is_some()
    });
    wait_until("the mark", || reads(&s).len() == 1);
    no_more_marks(&s, &th, 1);
}

// --- pages that show nothing ------------------------------------------------

/// The thread of THREADS' message 0 answered by a server that ignores
/// `offset`: every page the same 50 replies, with a total that says there
/// is more.
fn repeating_thread(s: &Setup) -> String {
    let parent = mid(THREADS, 0);
    let p = parent.clone();
    s.mock
        .route_fn("GET", "/api/v1/chat.getThreadMessages", move |r| {
            let offset: u64 = r
                .query_param("offset")
                .and_then(|c| c.parse().ok())
                .unwrap_or(0);
            let ms: Vec<Value> = (10..60)
                .rev()
                .map(|i| {
                    let ts = T0 + i as i64 * 1000;
                    let mut m = message(THREADS, &mid(THREADS, i), ts, (BOB, "bob"), "t");
                    m["tmid"] = json!(p);
                    m
                })
                .collect();
            Reply::json(
                200,
                json!({"messages": ms, "count": 50, "offset": offset, "total": 1000,
                       "success": true}),
            )
        });
    parent
}

/// A thread whose server repeats one page (the reviewer's probe P7d'): a
/// page that added no reply the thread did not hold asks nothing by
/// itself. `load_older` answers `true` after its one request, "more
/// before" stays as the server's total says, and each further call asks
/// one page again, never a loop. Seen to catch: a page that added nothing
/// asking the next by itself (before the fix about 250 identical requests
/// a second, and the call never answered).
#[test]
fn a_thread_page_that_adds_nothing_ends_the_chain() {
    let (s, _t) = thread_setup("threads-repeating");
    let parent = repeating_thread(&s);
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, &parent, &obs).unwrap();
    obs.wait_timeline("the first page", loaded);
    assert_eq!(thread_pages(&s), 1);
    assert_eq!(older(&th), Ok(true));
    assert_eq!(thread_pages(&s), 2);
    assert!(th.snapshot().has_more_before);
    std::thread::sleep(QUIET);
    assert_eq!(thread_pages(&s), 2);
    assert_eq!(older(&th), Ok(true));
    assert_eq!(thread_pages(&s), 3);
}

/// Pages asked by themselves in a row at most (the facade's
/// `PAGES_BY_THEMSELVES`).
const CHAIN: usize = 200;

/// Replies the thread does not show (`command` messages) that move the
/// offset: a `load_older` asks at most 200 pages by themselves after its
/// own, then answers `true`; the next call starts a new chain. The pages
/// are generated: the first holds 50 shown replies, each further `offset`
/// 50 `command` replies of its own, with a total that says there is more.
/// Seen to catch: no bound on a thread's chain.
#[test]
fn thread_pages_that_show_nothing_are_asked_two_hundred_in_a_row() {
    let (s, _t) = thread_setup("threads-hidden-chain");
    let parent = mid(THREADS, 0);
    let p = parent.clone();
    s.mock
        .route_fn("GET", "/api/v1/chat.getThreadMessages", move |r| {
            let offset: i64 = r
                .query_param("offset")
                .and_then(|c| c.parse().ok())
                .unwrap_or(0);
            let ms: Vec<Value> = (0..50)
                .map(|i| {
                    let n = offset + i;
                    let ts = T0 + 10_000_000 - n;
                    let mut m = message(THREADS, &format!("f7-c{n:07}"), ts, (BOB, "bob"), "c");
                    m["tmid"] = json!(p);
                    if offset > 0 {
                        m["t"] = json!("command");
                    }
                    m
                })
                .collect();
            Reply::json(
                200,
                json!({"messages": ms, "count": 50, "offset": offset, "total": 1_000_000,
                       "success": true}),
            )
        });
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, &parent, &obs).unwrap();
    obs.wait_timeline("the first page", loaded);
    let first = thread_pages(&s);
    let steps = |chains| Steps::new(first + chains * (CHAIN + 1), || thread_pages(&s));
    assert_eq!(steps(1).older(&th), Ok(true));
    assert_eq!(thread_pages(&s) - first, CHAIN + 1);
    assert!(th.snapshot().has_more_before);
    std::thread::sleep(QUIET);
    assert_eq!(thread_pages(&s) - first, CHAIN + 1);
    assert_eq!(steps(2).older(&th), Ok(true));
    assert_eq!(thread_pages(&s) - first, 2 * (CHAIN + 1));
}

/// The loaded replies an older page was to repeat are deleted while it is
/// out: nothing shows that it adjoins, so the core drops it and the facade
/// asks again by itself, as the desktop does; `load_older` answers once that
/// page is in. Seen to catch: a dropped page taken for one that added nothing
/// (2 requests, the oldest row unchanged).
#[test]
fn a_dropped_thread_page_is_asked_again() {
    let (s, t) = thread_setup("threads-dropped-page");
    // 50 more replies, older than the store's: the thread holds 100.
    let parent = mid(THREADS, 0);
    {
        let mut h = s.rooms.history.lock().unwrap();
        let rows = h.get_mut(THREADS).unwrap();
        for j in 0..50 {
            let ts = T0 + 100 + j as i64;
            let mut m = message(THREADS, &format!("f7-r{j:05}"), ts, (BOB, "bob"), "r");
            m["tmid"] = json!(parent);
            rows.push((ts, m));
        }
    }
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, &parent, &obs).unwrap();
    let first = obs.wait_timeline("the first page", loaded);
    let oldest = first.rows.first().map(|r| r.id.clone());
    let held = first.rows.len();
    assert_eq!((held, thread_pages(&s)), (50, 1));
    let g = Gate::new();
    *t.page_gate.lock().unwrap() = Some(g.clone());
    let call = {
        let th = th.clone();
        std::thread::spawn(move || older(&th))
    };
    wait_until("the second page", || thread_pages(&s) == 2);
    let gone: Vec<String> = first
        .rows
        .iter()
        .map(|r| r.id.clone())
        .filter(|id| *id != parent)
        .take(3)
        .collect();
    for id in &gone {
        let mut h = s.rooms.history.lock().unwrap();
        h.get_mut(THREADS)
            .unwrap()
            .retain(|(_, m)| m["_id"] != **id);
        drop(h);
        s.mock.stream(
            "stream-notify-room",
            &format!("{THREADS}/deleteMessage"),
            json!([{"_id": id}]),
        );
    }
    obs.wait_timeline("the deletions", |t| t.rows.len() == held - 3);
    g.open();
    assert_eq!(call.join().unwrap(), Ok(true));
    assert_eq!(thread_pages(&s), 3);
    let t = th.snapshot();
    assert_ne!(t.rows.first().map(|r| r.id.clone()), oldest);
    // The thread had 100 replies.
    assert_eq!(t.rows.len(), 100 - 3);
    assert!(t.history_error.is_none());
}

/// More ephemeral messages in a thread than a page repeats replies: the page
/// asked too far down is asked again within the same `load_older`, without
/// an error, and no reply is missing.
#[test]
fn ephemeral_messages_in_a_thread_hide_no_reply() {
    let (s, _t) = thread_setup("threads-ephemeral");
    let parent = mid(THREADS, 0);
    {
        let mut h = s.rooms.history.lock().unwrap();
        let rows = h.get_mut(THREADS).unwrap();
        for j in 0..50 {
            let ts = T0 + 100 + j as i64;
            let mut m = message(THREADS, &format!("f7-r{j:05}"), ts, (BOB, "bob"), "r");
            m["tmid"] = json!(parent);
            rows.push((ts, m));
        }
    }
    let obs = RoomRec::new();
    let th = open_thread(&s.account, THREADS, &parent, &obs).unwrap();
    let held = obs.wait_timeline("the first page", loaded).rows.len();
    for i in 0..6 {
        let id = format!("f7-eph{i}");
        let mut m = live_message(THREADS, &id, T0 + 500_000 + i, "only for you");
        m["tmid"] = json!(parent);
        s.mock.stream(
            "stream-notify-user",
            &format!("{}/message", UID),
            json!([m]),
        );
    }
    obs.wait_timeline("the ephemeral messages", |t| t.rows.len() == held + 6);
    assert_eq!(older(&th), Ok(true));
    assert_eq!(thread_pages(&s), 3);
    let t = th.snapshot();
    assert!(t.history_error.is_none() && !t.loading_before);
    for j in 0..50 {
        assert!(row(&t, &format!("f7-r{j:05}")).is_some(), "reply {j}");
    }
}

/// A live reply came in and was deleted while the thread's first page was out
/// (the re-checker's probe PE): the page holds the newest replies all the
/// same and is taken, without the deleted one.
#[test]
fn a_first_thread_page_outlives_a_deletion() {
    let (s, t) = thread_setup("threads-dropped-first");
    let parent = mid(THREADS, 0);
    let g = Gate::new();
    *t.page_gate.lock().unwrap() = Some(g.clone());
    let obs = RoomRec::new();
    let _th = open_thread(&s.account, THREADS, &parent, &obs).unwrap();
    wait_until("the first page asked", || thread_pages(&s) == 1);
    let live = "f7-live1";
    let mut m = live_message(THREADS, live, T0 + 500_000, "live");
    m["tmid"] = json!(parent);
    push_message(&s.mock, m);
    obs.wait_timeline("the live reply", |t| row(t, live).is_some());
    s.mock.stream(
        "stream-notify-room",
        &format!("{THREADS}/deleteMessage"),
        json!([{"_id": live}]),
    );
    obs.wait_timeline("the deletion", |t| row(t, live).is_none());
    g.open();
    let t = obs.wait_timeline("the first page", loaded);
    assert!(!t.rows.is_empty() && row(&t, live).is_none());
    assert_eq!(thread_pages(&s), 1);
}
