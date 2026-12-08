//! Threads (`Account.open_thread` and thread handles, design F4 part 1
//! without the read rule): opening by a parent or a reply, the refusals,
//! the room kept open under a thread, pages, the parent fetch, replies, the
//! actions, the mark by call, and the end of a thread, against the mock
//! server of `support/mock_rc.rs` with the rooms of `support/rooms.rs`.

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
use support::proxied;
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    assert_eq!(offsets, ["0", "50", "100"]);
}

/// Catches: the server's text in `history_error`, no retry by `load_older`.
#[test]
fn page_failure_and_retry() {
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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

// --- live changes and writing -----------------------------------------------

/// Catches: a reply that misses the thread or the room row's summary, wrong
/// marks under either scheme.
#[test]
fn live_reply_reaches_thread_and_room_row() {
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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

// --- marks (D1: no read rule) -----------------------------------------------

/// Catches: `mark_read` on a thread handle that marks the room, sends two
/// requests at once, or answers before the server.
#[test]
fn mark_read_on_a_thread_marks_it_once() {
    if proxied() {
        return;
    }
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

/// Catches (D1): a thread handle's visibility or reports reaching the
/// room's reading: no `chat.readThread`, no room mark, the room's reading
/// state unchanged.
#[test]
fn thread_visibility_and_reports_mark_nothing() {
    if proxied() {
        return;
    }
    let (s, _t) = thread_setup("t-no-rule");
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
        th.message_shown(r.id.clone());
    }
    th.message_shown("p1".into());
    std::thread::sleep(QUIET);
    assert!(reads(&s).is_empty());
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
    if proxied() {
        return;
    }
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
    if proxied() {
        return;
    }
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
