//! Searching the messages of every room (`Account.open_message_search`,
//! `MessageSearch`) against the mock server of `support/mock_rc.rs`, with
//! the rooms of `support/search_all.rs`: the server-wide search, the
//! searches room by room and their pacing, the provider's lookup, rate
//! limits, failures, new queries, the bounds, the handle's life (close, a
//! second search, suspension, sign-out) and hostile answers.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::atomic::Ordering::SeqCst;
use std::time::{Duration, Instant};

use rustket_ffi::{FfiError, MessageSearchSnapshot, SearchPhase, SearchStop};
use serde_json::{Value, json};
use support::account::*;
use support::find::serve_rooms;
use support::mock_rc::{Gate, Reply, Request, UID};
use support::rooms::{T0, call, iso, message, setup_with, sub};
use support::search_all::*;

/// The least time between two starts of the provider's searches, less what
/// a busy machine may take from one request's start to the mock's read.
const PROVIDER_GAP: Duration = Duration::from_millis(800);

fn rate_limited(ms: u64) -> Reply {
    Reply::method_error(json!({
        "isClientSafe": true, "error": "too-many-requests",
        "reason": "Error, too many requests. Please slow down.",
        "details": {"timeToReset": ms}, "errorType": "Meteor.Error",
    }))
}

/// What the server answers a query its database cannot run.
fn rejected() -> Reply {
    Reply::method_error(json!({
        "isClientSafe": true, "error": 500, "reason": "Internal server error",
        "message": "Internal server error [500]", "errorType": "Meteor.Error",
    }))
}

fn server_error() -> Reply {
    Reply::json(500, json!({"success": false, "error": "broken"}))
}

/// The room list's request of a resync.
fn resynced(r: &Request) -> bool {
    r.is("GET", "/api/v1/rooms.get") && r.query_param("updatedSince").is_some()
}

fn ids(s: &MessageSearchSnapshot, rid: &str) -> Vec<String> {
    s.groups
        .iter()
        .find(|g| g.rid == rid)
        .map(|g| g.hits.iter().map(|h| h.message_id.clone()).collect())
        .unwrap_or_default()
}

/// The provider allows a server-wide search: one request (`rid` empty,
/// limit 100) for every room; the groups go by their newest hit, each with
/// its five newest; the answer reached its limit, so every group is `cut`.
/// `room_hits` gives a room's every hit, newest first. Seen red: with the
/// cut not marked (`mark_cut` a no-op) `cut` was false; with the rooms'
/// order taken from the map instead of `order`, the groups came unordered.
#[test]
fn a_server_wide_search_asks_once() {
    let (s, routes) = setup_search("sa-global", 0, |r| r.push_provider(provider(true)));
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    assert_eq!(search.snapshot().phase, SearchPhase::Idle);
    let mut docs = vec![doc(C, "c-new", T0 + 500_000, "found")];
    docs.extend(docs_of(A, 99, T0));
    routes.search.push("", found(docs));
    let serial = set_query(&search, "found").unwrap();
    let done = wait_over(&obs, serial);
    assert_eq!(done.phase, SearchPhase::Done);
    assert_eq!(group_rids(&done), [C, A]);
    let a = &done.groups[1];
    assert_eq!(a.count, 99);
    assert!(a.cut && done.groups[0].cut);
    assert_eq!(a.name, name(A));
    assert_eq!(
        ids(&done, A),
        [
            "r-alpha-h00098",
            "r-alpha-h00097",
            "r-alpha-h00096",
            "r-alpha-h00095",
            "r-alpha-h00094"
        ]
    );
    assert_eq!(
        (done.rooms_done, done.rooms_total, done.rooms_encrypted),
        (3, 3, 1)
    );
    assert_eq!(
        (done.rooms_skipped, done.hits_total, done.groups_more),
        (0, 100, 0)
    );
    let asked = searches(&s.mock);
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!((asked[0].rid.as_str(), asked[0].limit), ("", 100));
    assert_eq!(asked[0].text, "found");
    let all = search.room_hits(A.into(), serial);
    assert_eq!(all.len(), 99);
    assert!(all.windows(2).all(|w| w[0].ts_ms > w[1].ts_ms));
    assert!(search.room_hits(B.into(), serial).is_empty());
    search.detach();
}

/// Without a server-wide search the rooms are asked one by one, the most
/// recently active first, at most two at once, the provider's interval
/// apart (the mock's own read times); the counters follow. Every answer is
/// held until the state before it was seen (coalescing may skip a state a
/// later answer replaces at once). Seen red: with `MAX_IN_FLIGHT` raised
/// the third request came while two were held; with the pacing's
/// `last_start` not set the gaps were a few milliseconds.
#[test]
fn rooms_are_asked_one_by_one_two_at_a_time() {
    let (s, routes) = setup_search("sa-rooms", 0, |_| {});
    let (g1, g2, g3) = (Gate::new(), Gate::new(), Gate::new());
    routes.search.push(B, found(docs_of(B, 2, T0)).held(&g1));
    routes
        .search
        .push(A, found(docs_of(A, 1, T0 + 100_000)).held(&g2));
    routes.search.push(C, found(Vec::new()).held(&g3));
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let serial = set_query(&search, "found").unwrap();
    let asked = wait_searches(&s.mock, 2);
    assert_eq!((asked[0].rid.as_str(), asked[1].rid.as_str()), (B, A));
    assert_eq!(asked[0].limit, 25);
    assert!(asked[1].at - asked[0].at >= PROVIDER_GAP, "{asked:?}");
    // Two in flight: nothing more starts, however long they take.
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(searches(&s.mock).len(), 2);
    let mid = obs.wait_snapshot("two in flight", |x| x.serial == serial);
    assert_eq!(
        (mid.phase, mid.rooms_done, mid.rooms_total),
        (SearchPhase::Searching, 0, 3)
    );
    g1.open();
    let asked = wait_searches(&s.mock, 3);
    assert_eq!(asked[2].rid, C);
    obs.wait_snapshot("B done", |x| x.rooms_done == 1 && x.hits_total == 2);
    g2.open();
    g3.open();
    let done = wait_over(&obs, serial);
    assert_eq!(done.phase, SearchPhase::Done);
    assert_eq!(group_rids(&done), [A, B]);
    assert_eq!(
        (
            done.rooms_done,
            done.rooms_total,
            done.rooms_failed,
            done.hits_total
        ),
        (3, 3, 0, 3)
    );
    assert!(!done.groups[0].cut);
    assert_eq!(searches(&s.mock).len(), 3);
}

/// A room that becomes encrypted while it waits for its turn is not asked,
/// and counts with the rooms left out.
#[test]
fn a_waiting_room_that_becomes_encrypted_is_not_asked() {
    let (s, routes) = setup_search("sa-turns-encrypted", 0, |_| {});
    let (g1, g2) = (Gate::new(), Gate::new());
    routes.search.push(B, found(docs_of(B, 1, T0)).held(&g1));
    routes.search.push(A, found(Vec::new()).held(&g2));
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let serial = set_query(&search, "found").unwrap();
    wait_searches(&s.mock, 2);
    let mid = obs.wait_snapshot("two in flight", |x| x.serial == serial);
    assert_eq!((mid.rooms_total, mid.rooms_encrypted), (3, 1));
    let (_, all) = support::search_all::rooms(0);
    let mut c = all.into_iter().find(|r| r["_id"] == C).unwrap();
    c["encrypted"] = json!(true);
    let later = json!({ "$date": T0 + 9_000_000 });
    (c["ts"], c["lm"], c["_updatedAt"]) = (later.clone(), later.clone(), later);
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/rooms-changed"),
        json!(["updated", c]),
    );
    obs.wait_snapshot("the room left out", |x| {
        (x.rooms_total, x.rooms_encrypted) == (2, 2)
    });
    g1.open();
    g2.open();
    let done = wait_over(&obs, serial);
    assert_eq!(
        (done.phase, done.rooms_done, done.rooms_encrypted),
        (SearchPhase::Done, 2, 2)
    );
    assert!(searches(&s.mock).iter().all(|a| a.rid != C));
}

/// A room encrypted during an outage is not asked after it, however late the
/// room list's answer comes; the search goes on by itself then. Seen red: with
/// the requests waiting for the connection alone, the room got the words.
#[test]
fn a_room_encrypted_during_an_outage_is_not_asked() {
    let (s, routes) = setup_search("sa-outage-encrypted", 0, |_| {});
    let held = [B, A].map(|rid| {
        let gate = Gate::new();
        routes.search.push(rid, found(Vec::new()).held(&gate));
        gate
    });
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let serial = set_query(&search, "found").unwrap();
    wait_searches(&s.mock, 2);
    go_offline(&s);
    let (_, all) = rooms(0);
    let mut c = all.into_iter().find(|r| r["_id"] == C).unwrap();
    c["encrypted"] = json!(true);
    c["_updatedAt"] = json!(iso(T0 + 9_000_000));
    let gate = Gate::new();
    s.mock.route(
        "GET",
        "/api/v1/rooms.get",
        Reply::json(200, json!({"update": [c], "remove": [], "success": true})).held(&gate),
    );
    s.mock.refuse_websocket(false);
    s.mock.wait_request(resynced);
    // Both turns are free now, and the pacing's pause passes.
    held.iter().for_each(Gate::open);
    obs.wait_snapshot("both answers", |x| x.rooms_done == 2);
    std::thread::sleep(Duration::from_millis(2500));
    assert!(!s.account.room_list().caught_up);
    assert_eq!(searches(&s.mock).len(), 2);
    gate.open();
    let done = wait_over(&obs, serial);
    assert_eq!(
        (done.phase, done.rooms_done, done.rooms_encrypted),
        (SearchPhase::Done, 2, 2)
    );
    assert!(searches(&s.mock).iter().all(|a| a.rid != C));
}

/// A search that waited for the room list's answer goes on with it, when
/// nothing else happens. Seen red: with the requests waiting for the connection
/// alone, they came before the answer.
#[test]
fn a_search_goes_on_once_the_rooms_are_up_to_date() {
    let (s, routes) = setup_search("sa-outage-goes-on", 0, |_| {});
    routes.search.push(C, found(docs_of(C, 1, T0)));
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    wait_until("the lookup", || lookups(&s.mock) == 1);
    go_offline(&s);
    let gate = Gate::new();
    s.mock.route(
        "GET",
        "/api/v1/rooms.get",
        Reply::json(200, json!({"update": [], "remove": [], "success": true})).held(&gate),
    );
    s.mock.refuse_websocket(false);
    s.mock.wait_request(resynced);
    let serial = set_query(&search, "found").unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(searches(&s.mock).is_empty());
    gate.open();
    let done = wait_over(&obs, serial);
    assert_eq!((done.phase, done.hits_total), (SearchPhase::Done, 1));
}

/// A stream that stays down and brings no room does not hold the search back.
/// Seen red: with the requests waiting for `session::is_caught_up`, nothing
/// was asked.
#[test]
fn a_stream_that_stays_down_does_not_hold_the_search() {
    let (s, routes) = setup_search("sa-stream-down", 0, |_| {});
    routes.search.push(B, found(docs_of(B, 1, T0)));
    wait_until("caught up", || s.account.room_list().caught_up);
    let emoji = |f: &Value| f["msg"] == "sub" && f["params"][0] == "updateEmojiCustom";
    s.mock.forbid_subs(emoji);
    let frames = s.mock.ddp_frames();
    let (_, sub) = frames.iter().rfind(|(_, f)| emoji(f)).unwrap();
    s.mock.push(json!({"msg": "nosub", "id": sub["id"]}));
    wait_until("the stream down", || !s.account.room_list().caught_up);
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let serial = set_query(&search, "found").unwrap();
    let done = wait_over(&obs, serial);
    assert_eq!((done.phase, done.hits_total), (SearchPhase::Done, 1));
    assert!(!s.account.room_list().caught_up);
}

/// Another provider than the default one: `chat.search` room by room (25
/// a room), 6.5 s apart; an `in:` filter limits the rooms. Seen red: with
/// `fetch` asking the provider for every backend, `chat.search` was never
/// asked.
#[test]
fn another_provider_is_searched_with_chat_search() {
    let (s, routes) = setup_search("sa-chat", 0, |r| r.push_provider(other_provider()));
    routes.chat.push(
        A,
        chat_page(vec![message(A, "a-1", T0, ("u-bob", "bob"), "found it")]),
    );
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let serial = set_query(&search, "found in:alpha-room in:gamma-room").unwrap();
    let done = wait_over(&obs, serial);
    assert_eq!(done.phase, SearchPhase::Done);
    let asked = chat_searches(&s.mock);
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert_eq!((asked[0].rid.as_str(), asked[1].rid.as_str()), (A, C));
    assert_eq!(asked[0].limit, 25);
    assert!(asked[0].text.contains("found") && !asked[0].text.contains("in:"));
    assert!(
        asked[1].at - asked[0].at >= Duration::from_millis(6000),
        "{asked:?}"
    );
    assert!(searches(&s.mock).is_empty());
    assert_eq!(group_rids(&done), [A]);
    assert_eq!(done.rooms_total, 2);
}

/// The provider's lookup fails: `chat.search` meanwhile, and the lookup is
/// not asked again before its back-off (30 s on this area's clock). Seen
/// red: with `Provider::due` ignoring `retry_at`, the second lookup came
/// at the next batch.
#[test]
fn a_failed_provider_lookup_waits_for_its_back_off() {
    let (s, routes) = setup_search("sa-lookup", 0, |r| r.push_provider(server_error()));
    routes.chat.push(
        A,
        chat_page(vec![message(A, "a-1", T0, ("u-bob", "bob"), "found")]),
    );
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let serial = set_query(&search, "found in:alpha-room").unwrap();
    let done = wait_over(&obs, serial);
    assert_eq!(done.hits_total, 1);
    assert_eq!(chat_searches(&s.mock).len(), 1);
    assert_eq!(lookups(&s.mock), 1);
    s.account
        .advance_search_clock_for_tests(Duration::from_secs(29));
    // Answered after the batch that handled the clock: nothing was due.
    set_query(&search, "").unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(lookups(&s.mock), 1);
    s.account
        .advance_search_clock_for_tests(Duration::from_secs(2));
    wait_until("the lookup asked again", || lookups(&s.mock) == 2);
}

/// A rate limit pauses the search (`Waiting`) for the server's wait (a
/// minute on this area's clock), then the room is asked again and the
/// search goes on. Seen red: with the `Waiting` phase never set, no
/// snapshot showed it.
#[test]
fn a_rate_limit_pauses_the_search() {
    let (s, routes) = setup_search("sa-limit", 0, |_| {});
    routes.search.push(B, rate_limited(60_000));
    routes.search.push(B, found(docs_of(B, 1, T0)));
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let serial = set_query(&search, "found").unwrap();
    obs.wait_snapshot("waiting", |x| {
        x.serial == serial && x.phase == SearchPhase::Waiting
    });
    // Nothing is asked during the pause.
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(searches(&s.mock).len(), 1);
    s.account
        .advance_search_clock_for_tests(Duration::from_secs(61));
    let done = wait_over(&obs, serial);
    assert_eq!(
        (done.phase, done.hits_total, done.rooms_failed),
        (SearchPhase::Done, 1, 0)
    );
    let asked = searches(&s.mock);
    let rids: Vec<&str> = asked.iter().map(|a| a.rid.as_str()).collect();
    assert_eq!(rids, [B, B, A, C]);
}

/// A room that fails three times (after 5 s and 10 s of back-off on this
/// area's clock) is counted and the search goes on. Seen red: with
/// `run.failed` not counted, `rooms_failed` was 0.
#[test]
fn a_room_that_keeps_failing_is_counted() {
    let (s, _routes) = setup_search("sa-fail", 0, |r| {
        for _ in 0..3 {
            r.search.push(A, server_error());
        }
        r.search.push(B, found(docs_of(B, 1, T0)));
        r.search.push(C, found(docs_of(C, 1, T0)));
    });
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let serial = set_query(&search, "found").unwrap();
    // A failure may be taken after a move of the clock sent as soon as its
    // request was read (its back-off then counts from the moved clock):
    // the clock moves again until the next request comes.
    let retried = |n: usize, by: u64| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while searches(&s.mock).len() < n {
            assert!(Instant::now() < deadline, "request {n} never came");
            s.account
                .advance_search_clock_for_tests(Duration::from_secs(by));
            std::thread::sleep(Duration::from_millis(50));
        }
        searches(&s.mock)
    };
    wait_searches(&s.mock, 3);
    retried(4, 6);
    let asked = retried(5, 11);
    let rids: Vec<&str> = asked.iter().map(|a| a.rid.as_str()).collect();
    assert_eq!(rids, [B, A, C, A, A]);
    let done = wait_over(&obs, serial);
    assert_eq!(done.phase, SearchPhase::Done);
    assert_eq!(
        (
            done.rooms_done,
            done.rooms_total,
            done.rooms_failed,
            done.hits_total
        ),
        (3, 3, 1, 2)
    );
    assert_eq!(group_rids(&done), [B, C]);
}

/// Three rooms in a row reject the query: the search stops
/// (`Stopped { Rejected }`); the three asked are done and failed, the
/// fourth, never asked, is neither (`rooms_total - rooms_done`). Seen red:
/// with the core's stop mapped to `Done`, the phase was `Done`; with the
/// rooms never asked counted, (4, 4, 4).
#[test]
fn three_rejections_in_a_row_stop_the_search() {
    let (s, routes) = setup_search("sa-rejected", 1, |_| {});
    for rid in [B, A, C] {
        routes.search.push(rid, rejected());
    }
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let serial = set_query(&search, "found").unwrap();
    let done = wait_over(&obs, serial);
    assert_eq!(
        done.phase,
        SearchPhase::Stopped {
            why: SearchStop::Rejected
        }
    );
    assert_eq!(
        (done.rooms_done, done.rooms_total, done.rooms_failed),
        (3, 4, 3)
    );
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(searches(&s.mock).len(), 3);
}

/// A new query ends the one before it: its request in flight is dropped
/// (the mock sees the connection close), its answers ignored, and the
/// serial grows. Seen red: with `requests.abort_all` removed from `query`
/// the hung request stayed open.
#[test]
fn a_new_query_drops_the_old_one() {
    let (s, routes) = setup_search("sa-new", 0, |_| {});
    routes.search.push(B, Reply::hang());
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let first = set_query(&search, "found").unwrap();
    wait_searches(&s.mock, 1);
    let abandoned = s.mock.abandoned();
    let second = set_query(&search, "other").unwrap();
    assert_eq!(second, first + 1);
    assert_eq!(search.snapshot().serial, second);
    wait_until("the old request dropped", || s.mock.abandoned() > abandoned);
    let done = wait_over(&obs, second);
    assert_eq!((done.phase, done.hits_total), (SearchPhase::Done, 0));
    let asked = searches(&s.mock);
    assert_eq!(asked.iter().filter(|a| a.text == "other").count(), 3);
}

/// An empty query (white space) clears the results: `Idle`, no groups, no
/// room hits, published before `set_query` answers. Seen red: with the run
/// kept for an empty query, the old groups stayed.
#[test]
fn an_empty_query_clears_the_results() {
    let (s, routes) = setup_search("sa-empty", 0, |_| {});
    routes.search.push(B, found(docs_of(B, 3, T0)));
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let first = set_query(&search, "found").unwrap();
    assert_eq!(wait_over(&obs, first).hits_total, 3);
    assert_eq!(search.room_hits(B.into(), first).len(), 3);
    let second = set_query(&search, "   ").unwrap();
    let now = search.snapshot();
    assert_eq!((now.serial, now.phase), (second, SearchPhase::Idle));
    assert!(now.groups.is_empty() && now.hits_total == 0 && now.rooms_total == 0);
    assert!(search.room_hits(B.into(), second).is_empty());
}

/// `room_hits` answers for the query of the snapshot on screen: the hits of
/// that serial, none for another one. Seen red: with the serial not
/// checked, the first query's call gave the second query's two hits.
#[test]
fn room_hits_are_of_the_query_on_screen() {
    let (s, routes) = setup_search("sa-hits-serial", 0, |_| {});
    routes.search.push(B, found(docs_of(B, 3, T0)));
    routes.search.push(B, found(docs_of(B, 2, T0)));
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let first = set_query(&search, "found in:beta-room").unwrap();
    wait_over(&obs, first);
    assert_eq!(search.room_hits(B.into(), first).len(), 3);
    let second = set_query(&search, "again in:beta-room").unwrap();
    wait_over(&obs, second);
    assert_eq!(search.room_hits(B.into(), second).len(), 2);
    assert!(search.room_hits(B.into(), first).is_empty());
}

/// One by one, at most the 200 most recently active rooms are asked; the
/// rest are `rooms_skipped`. Seen red: with the cut removed,
/// `rooms_total` was 208.
#[test]
fn at_most_two_hundred_rooms_are_asked() {
    let (s, _routes) = setup_search("sa-200", 205, |_| {});
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let serial = set_query(&search, "found").unwrap();
    let now = search.snapshot();
    assert_eq!(now.serial, serial);
    assert_eq!((now.rooms_total, now.rooms_skipped), (200, 8));
    let asked = wait_searches(&s.mock, 1);
    assert_eq!(asked[0].rid, B);
    search.detach();
}

/// At the bound of hits (30 here; 1,000 by default) the search stops
/// (`Stopped { TooMany }`) with what it holds, and asks no further room.
/// Seen red: with the bound not checked in `accept`, it held 50 and asked
/// the third room.
#[test]
fn the_bound_of_hits_stops_the_search() {
    let (s, routes) = setup_search("sa-many", 0, |_| {});
    s.account.set_search_max_hits_for_tests(30);
    routes.search.push(B, found(docs_of(B, 25, T0)));
    routes.search.push(A, found(docs_of(A, 25, T0 + 100_000)));
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let serial = set_query(&search, "found").unwrap();
    let done = wait_over(&obs, serial);
    assert_eq!(
        done.phase,
        SearchPhase::Stopped {
            why: SearchStop::TooMany
        }
    );
    assert_eq!(done.hits_total, 30);
    assert_eq!(search.room_hits(A.into(), serial).len(), 5);
    assert_eq!(group_rids(&done), [A, B]);
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(searches(&s.mock).len(), 2);
}

/// A second search of the account ends the first (`on_closed(Replaced)`),
/// whose calls then answer `UnknownRoom`. Seen red: with the old search
/// dropped without `end_later`, no `on_closed` came.
#[test]
fn a_second_search_replaces_the_first() {
    let (s, _routes) = setup_search("sa-second", 0, |_| {});
    let (o1, o2) = (SearchRec::new(), SearchRec::new());
    let first = open_search(&s.account, &o1).unwrap();
    let second = open_search(&s.account, &o2).unwrap();
    o1.wait("on_closed", |x| x.closed.first().copied());
    assert_eq!(o1.closed(), [rustket_ffi::SearchClosedReason::Replaced]);
    assert_eq!(set_query(&first, "found"), Err(FfiError::UnknownRoom));
    assert!(set_query(&second, "found").is_ok());
    assert!(o2.closed().is_empty());
}

/// `detach` drops the request in flight, releases the observer while the
/// host still holds the search, and no callback follows it. Seen red: with
/// `SearchCmd::Close` ignored, the hung request stayed open; with the
/// observer not released by `detach`, it was never dropped.
#[test]
fn detach_drops_the_request_in_flight() {
    let (s, routes) = setup_search("sa-close", 0, |_| {});
    routes.search.push(B, Reply::hang());
    let (counted, obs, drops) = Counted::new();
    let search = open_counted(&s.account, &counted);
    drop(counted);
    let serial = set_query(&search, "found").unwrap();
    wait_searches(&s.mock, 1);
    obs.wait_snapshot("the query shown", |x| x.serial == serial);
    let abandoned = s.mock.abandoned();
    search.detach();
    let seen = obs.count();
    wait_until("the request dropped", || s.mock.abandoned() > abandoned);
    wait_until("the observer released", || drops.load(SeqCst) == 1);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(searches(&s.mock).len(), 1);
    assert_eq!(obs.count(), seen);
    assert!(obs.closed().is_empty());
    assert_eq!(set_query(&search, "found"), Err(FfiError::UnknownRoom));
    assert!(search.room_hits(B.into(), serial).is_empty());
}

/// Releasing the last reference of the search ends it as `detach` does:
/// its request in flight dropped, the observer released, nothing asked
/// after. Seen red: with `Drop` doing nothing, the request stayed open.
#[test]
fn dropping_the_search_ends_it() {
    let (s, routes) = setup_search("sa-drop", 0, |_| {});
    routes.search.push(B, Reply::hang());
    let (counted, obs, drops) = Counted::new();
    let search = open_counted(&s.account, &counted);
    drop(counted);
    let serial = set_query(&search, "found").unwrap();
    wait_searches(&s.mock, 1);
    obs.wait_snapshot("the query shown", |x| x.serial == serial);
    let abandoned = s.mock.abandoned();
    drop(search);
    wait_until("the request dropped", || s.mock.abandoned() > abandoned);
    wait_until("the observer released", || drops.load(SeqCst) == 1);
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(searches(&s.mock).len(), 1);
}

/// A suspension stops a search that is not over (`Stopped {
/// NotConnected }`, its request dropped) and refuses a new query; the
/// resume's new session looks the provider up again, and a new query runs.
/// Seen red: with the suspension not checked by the search's client, the
/// phase stayed `Searching`; with the new session not told to the search,
/// no second lookup came.
#[test]
fn a_suspension_stops_the_search() {
    let (s, routes) = setup_search("sa-suspend", 0, |_| {});
    routes.search.push(B, Reply::hang());
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let serial = set_query(&search, "found").unwrap();
    wait_searches(&s.mock, 1);
    let abandoned = s.mock.abandoned();
    let rk = s.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
    obs.wait_snapshot("stopped", |x| {
        x.serial == serial
            && x.phase
                == SearchPhase::Stopped {
                    why: SearchStop::NotConnected,
                }
    });
    wait_until("the request dropped", || s.mock.abandoned() > abandoned);
    assert_eq!(set_query(&search, "found"), Err(FfiError::NotConnected));
    let states = s.rec.seen.lock().unwrap().states.len();
    s.rk.resume();
    s.rec.wait("online again", |x| {
        x.states[states..].iter().find(|st| online(st)).cloned()
    });
    wait_until("the provider looked up again", || lookups(&s.mock) == 2);
    let again = set_query(&search, "found").unwrap();
    assert_eq!(wait_over(&obs, again).phase, SearchPhase::Done);
}

/// No request starts while the app is suspended: not a failed lookup's
/// retry falling due, not the lookup of a search opened meanwhile; the
/// resume asks. Seen red: with the lookup not waiting for a connected
/// session and the suspension not checked by the search's client, the
/// lookup came while suspended.
#[test]
fn nothing_is_asked_while_suspended() {
    let (s, routes) = setup_search("sa-suspended", 0, |r| r.push_provider(server_error()));
    routes.chat.push(A, chat_page(Vec::new()));
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    // Asked with `chat.search`: the lookup's failure was taken.
    let serial = set_query(&search, "found in:alpha-room").unwrap();
    wait_over(&obs, serial);
    assert_eq!((lookups(&s.mock), chat_searches(&s.mock).len()), (1, 1));
    suspend(&s);
    // The retry is due.
    s.account
        .advance_search_clock_for_tests(Duration::from_secs(31));
    let second = SearchRec::new();
    let _second = open_search(&s.account, &second).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(lookups(&s.mock), 1, "a lookup while suspended");
    resume(&s);
    wait_until("the lookup after the resume", || lookups(&s.mock) == 2);
}

/// A sign-out and a session the server ended close the search
/// (`on_closed(SignedOut)`); its calls then answer `UnknownRoom`. Seen red:
/// with `search::workspace_replaced` not called, no `on_closed` came.
#[test]
fn a_sign_out_closes_the_search() {
    let (s, _routes) = setup_search("sa-signout", 0, |_| {});
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let a = s.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    obs.wait("on_closed", |x| x.closed.first().copied());
    assert_eq!(obs.closed(), [rustket_ffi::SearchClosedReason::SignedOut]);
    assert_eq!(set_query(&search, "found"), Err(FfiError::UnknownRoom));
    let o = SearchRec::new();
    let a = s.account.clone();
    let refused = call("open_message_search", async move {
        a.open_message_search(o).await.map(|_| ())
    });
    assert_eq!(refused, Err(FfiError::NotSignedIn));

    sign_in(&s.account, &s.rec);
    let obs = SearchRec::new();
    let _search = open_search(&s.account, &obs).unwrap();
    s.mock.accept_token(false);
    s.mock.kill();
    obs.wait("on_closed", |x| x.closed.first().copied());
    assert_eq!(obs.closed(), [rustket_ffi::SearchClosedReason::SignedOut]);
}

/// A caller of `set_query` that stops waiting after the first poll stops
/// nothing: the command left in that poll, and the query runs. (That the
/// actor runs a query whose caller left before it was read is the lib test
/// `a_query_is_answered_after_its_publish_and_runs_without_its_caller`.)
/// Nothing holds the answer back here, so on a slow machine it can be there
/// at the first poll (seen once on the Windows arm64 runner): the query
/// runs all the same.
#[test]
fn the_caller_of_set_query_may_leave() {
    let (s, routes) = setup_search("sa-leave", 0, |_| {});
    routes.search.push(B, found(docs_of(B, 1, T0)));
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let q = search.clone();
    let _left = poll_once_and_drop_or_finish(async move { q.set_query("found".into()).await });
    let done = obs.wait_snapshot("the query over", |x| {
        x.serial == 1 && x.phase == SearchPhase::Done
    });
    assert_eq!(done.hits_total, 1);
    assert_eq!(wait_searches(&s.mock, 3).len(), 3);
}

/// A hostile server-wide answer: a megabyte of text in a hit (one line of
/// at most 1,000 characters), a hit of a room the user is not in, one
/// without an id, an encrypted one, then ten thousand hits: at most the
/// request's 100 are read. The records' `Debug` shows no text and no
/// name. Seen red: with the answer not truncated to the limit, B held
/// 9,996 hits; with the subscription not checked, a group of the stranger
/// room came.
#[test]
fn a_hostile_server_wide_answer_is_bounded() {
    let (s, routes) = setup_search("sa-hostile", 0, |r| r.push_provider(provider(true)));
    let mut docs = vec![
        doc(A, "a-big", T0 + 900_000, &"kumquat ".repeat(131_072)),
        doc("r-stranger", "s-1", T0 + 800_000, "kumquat"),
        json!({"rid": A, "msg": "no id", "ts": {"$date": T0}, "u": {"_id": "u-bob", "username": "bob"}}),
        {
            let mut e = doc(A, "a-e2e", T0 + 700_000, "ciphertext");
            e["t"] = json!("e2e");
            e
        },
    ];
    docs.extend(docs_of(B, 10_000, T0));
    routes.search.push("", found(docs));
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let serial = set_query(&search, "kumquat").unwrap();
    let done = wait_over(&obs, serial);
    assert_eq!(group_rids(&done), [B, A]);
    assert_eq!(done.hits_total, 97);
    let big = &done.groups[1].hits[0];
    assert_eq!(big.message_id, "a-big");
    assert!(big.text.chars().count() <= 1000, "{}", big.text.len());
    assert_eq!(search.room_hits(B.into(), serial).len(), 96);
    let debug = format!("{done:?} {:?}", search.room_hits(A.into(), serial));
    for secret in ["kumquat", "alpha-room", "beta-room", "Room Alpha", "Bob"] {
        assert!(!debug.contains(secret), "{secret} in {debug}");
    }
}

/// A hostile answer of one room: its hits of another room are left out
/// and at most 25 of ten thousand are read. Seen red: with the room not
/// checked, B's group came from A's answer.
#[test]
fn a_room_answer_keeps_only_its_own_hits() {
    let (s, routes) = setup_search("sa-hostile-room", 0, |_| {});
    let mut docs = vec![doc(A, "b-wrong", T0 + 900_000, "found")];
    docs.extend(docs_of(B, 10_000, T0));
    routes.search.push(B, found(docs));
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let serial = set_query(&search, "found").unwrap();
    let done = wait_over(&obs, serial);
    assert_eq!(group_rids(&done), [B]);
    assert_eq!(done.hits_total, 24);
    assert!(done.groups[0].cut);
    assert!(search.room_hits(A.into(), serial).is_empty());
}

/// `set_query`'s refusals before anything changes: a text over 256
/// characters.
#[test]
fn a_long_query_is_refused() {
    let (s, _routes) = setup_search("sa-long", 0, |_| {});
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let r = set_query(&search, &"x".repeat(257));
    assert!(matches!(r, Err(FfiError::InvalidArgument { .. })), "{r:?}");
    assert_eq!(search.snapshot().serial, 0);
}

/// The bound of hits reached exactly (25 here) with rooms left stops the
/// search (`Stopped { TooMany }`) and asks no further room. Seen red: with
/// a full run not stopped, the phase was `Done` after the other rooms.
#[test]
fn the_bound_reached_exactly_stops_the_search() {
    let (s, routes) = setup_search("sa-bound", 0, |_| {});
    s.account.set_search_max_hits_for_tests(25);
    routes.search.push(B, found(docs_of(B, 25, T0)));
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let serial = set_query(&search, "found").unwrap();
    let done = wait_over(&obs, serial);
    assert_eq!(
        done.phase,
        SearchPhase::Stopped {
            why: SearchStop::TooMany
        }
    );
    assert_eq!(done.hits_total, 25);
    // The next room would be asked a second later.
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(searches(&s.mock).len(), 1);
}

/// The bound reached by one room's answer drops the other room's request
/// still in flight. Seen red: with the requests not aborted at the stop,
/// the hung request stayed open.
#[test]
fn the_bound_drops_the_other_request() {
    let (s, routes) = setup_search("sa-bound-other", 0, |_| {});
    s.account.set_search_max_hits_for_tests(25);
    let gate = Gate::new();
    routes.search.push(B, found(docs_of(B, 25, T0)).held(&gate));
    routes.search.set_default(Reply::hang());
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let serial = set_query(&search, "found").unwrap();
    wait_searches(&s.mock, 1);
    s.account
        .advance_search_clock_for_tests(Duration::from_secs(2));
    wait_searches(&s.mock, 2);
    gate.open();
    let done = wait_over(&obs, serial);
    assert_eq!(
        done.phase,
        SearchPhase::Stopped {
            why: SearchStop::TooMany
        }
    );
    wait_until("the other request dropped", || s.mock.abandoned() == 1);
}

/// The pacing outlives a run: a new query right after a request waits the
/// provider's interval, and after a rate limit the server's pause (a
/// minute on this area's clock). Seen red: with the pacing started over at
/// each query, the second request came at once.
#[test]
fn the_pacing_outlives_a_run() {
    let (s, routes) = setup_search("sa-pacing", 0, |_| {});
    routes.search.push(B, Reply::hang());
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    set_query(&search, "one").unwrap();
    wait_searches(&s.mock, 1);
    set_query(&search, "two").unwrap();
    let asked = wait_searches(&s.mock, 2);
    assert!(asked[1].at - asked[0].at >= PROVIDER_GAP, "{asked:?}");

    let (s, routes) = setup_search("sa-pacing-limit", 0, |_| {});
    routes.search.push(B, rate_limited(60_000));
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let serial = set_query(&search, "one").unwrap();
    obs.wait_snapshot("waiting", |x| {
        x.serial == serial && x.phase == SearchPhase::Waiting
    });
    set_query(&search, "two").unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(searches(&s.mock).len(), 1);
    s.account
        .advance_search_clock_for_tests(Duration::from_secs(61));
    assert_eq!(wait_searches(&s.mock, 2)[1].text, "two");
}

/// A message an answer brings again with a newer update time is shown as
/// it is now: its record is built again. Seen red: with the record kept
/// whatever the update time, the old text stayed.
#[test]
fn a_message_brought_again_changed_is_rebuilt() {
    let (s, routes) = setup_search("sa-edited", 0, |_| {});
    let mut edited = doc(B, "dup", T0 + 5000, "edited words");
    edited["_updatedAt"] = json!({"$date": T0 + 60_000});
    routes.search.push(
        B,
        found(vec![doc(B, "dup", T0 + 5000, "first words"), edited]),
    );
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let serial = set_query(&search, "found in:beta-room").unwrap();
    let done = wait_over(&obs, serial);
    assert_eq!(done.hits_total, 1);
    assert_eq!(search.room_hits(B.into(), serial)[0].text, "edited words");
}

/// A room of the results renamed while the search is open: its group shows
/// the new name. Seen red: with the groups not built again when a room
/// changes, the old name stayed.
#[test]
fn a_renamed_room_renames_its_group() {
    let (s, routes) = setup_search("sa-renamed", 0, |_| {});
    routes.search.push(B, found(docs_of(B, 1, T0)));
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let serial = set_query(&search, "found in:beta-room").unwrap();
    let done = wait_over(&obs, serial);
    assert_eq!(done.groups[0].name, name(B));
    let mut renamed = sub(B, "c", 0, None);
    renamed["name"] = json!("renamed-room");
    renamed["fname"] = json!("Renamed Room");
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", renamed]),
    );
    obs.wait_snapshot("the group renamed", |x| {
        x.groups
            .iter()
            .any(|g| g.rid == B && g.name == "renamed-room")
    });
}

/// While the session is not connected (its socket refused, REST still
/// answering) a query is taken but asks nothing; it runs once the session
/// is back. Seen red: with the connection not checked, the rooms were
/// asked while offline.
#[test]
fn no_request_while_the_session_is_not_connected() {
    let (s, routes) = setup_search("sa-offline", 0, |_| {});
    routes.search.push(B, found(docs_of(B, 1, T0)));
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    wait_until("the lookup", || lookups(&s.mock) == 1);
    go_offline(&s);
    let serial = set_query(&search, "found").unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert!(searches(&s.mock).is_empty());
    s.mock.refuse_websocket(false);
    let done = wait_over(&obs, serial);
    assert_eq!((done.phase, done.hits_total), (SearchPhase::Done, 1));
}

/// A search opened and asked while the session is not connected looks the
/// provider up only once it is; with a server-wide search then, the query
/// makes its one server-wide request. Seen red: with the lookup not waiting
/// for the connection, it was asked while offline.
#[test]
fn no_lookup_without_a_connection() {
    let (s, routes) = setup_search("sa-offline-lookup", 0, |r| {
        r.push_provider(provider(true));
    });
    routes.search.push("", found(docs_of(A, 2, T0)));
    go_offline(&s);
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let serial = set_query(&search, "found").unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(lookups(&s.mock), 0);
    s.mock.refuse_websocket(false);
    let done = wait_over(&obs, serial);
    assert_eq!((done.phase, done.hits_total), (SearchPhase::Done, 2));
    let asked = searches(&s.mock);
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0].rid, "");
}

/// A query typed right after a sign-in, before the account's rooms are
/// loaded, waits for them: the plan is made once they are, and the search
/// finds the hits (not "0 of 0 rooms"). Seen red: with the plan made at
/// once, the search was `Done` over no room.
#[test]
fn a_query_before_the_rooms_are_loaded_waits_for_them() {
    let (s, routes) = setup_search("sa-unloaded", 0, |_| {});
    routes.search.push(B, found(docs_of(B, 1, T0)));
    let a = s.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    let gate = Gate::new();
    let (subs, _) = rooms(0);
    s.mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(200, json!({"update": subs, "remove": [], "success": true})).held(&gate),
    );
    assert_eq!(
        login(&s.account, "alice", "pw"),
        Ok(rustket_ffi::LoginOutcome::SignedIn)
    );
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let serial = set_query(&search, "found").unwrap();
    assert_eq!(search.snapshot().phase, SearchPhase::Searching);
    gate.open();
    let done = wait_over(&obs, serial);
    assert_eq!(done.phase, SearchPhase::Done);
    assert_eq!((done.rooms_total, done.hits_total), (3, 1));
}

/// A snapshot shows at most 100 groups: 103 rooms with a hit each give 100
/// groups and 3 more. Seen red: with no bound, 103 groups.
#[test]
fn at_most_a_hundred_groups_are_shown() {
    let (s, routes) = setup_search("sa-groups", 100, |_| {});
    let rids = [A, B, C]
        .into_iter()
        .map(str::to_owned)
        .chain((0..100).map(|i| format!("r-x{i:03}")));
    for rid in rids {
        routes.search.push(&rid, found(docs_of(&rid, 1, T0)));
    }
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let serial = set_query(&search, "found").unwrap();
    // The pacing's second between two requests, on this area's clock.
    let deadline = Instant::now() + Duration::from_secs(60);
    let done = loop {
        let now = search.snapshot();
        if now.serial == serial && now.phase == SearchPhase::Done {
            break now;
        }
        assert!(Instant::now() < deadline, "{:?}", now.rooms_done);
        s.account
            .advance_search_clock_for_tests(Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(5));
    };
    assert_eq!((done.rooms_done, done.hits_total), (103, 103));
    assert_eq!((done.groups.len(), done.groups_more), (100, 3));
}

/// A room whose name is a thousand characters long, with a line break: its
/// group's name is one line of at most 300 characters. Seen red: with the
/// name taken as it is, 1,001 characters and the line break.
#[test]
fn a_long_room_name_is_bounded_in_its_group() {
    let long = format!("{}\n{}", "n".repeat(500), "m".repeat(500));
    let mut routes = None;
    let s = setup_with("sa-long-name", |mock| {
        let (mut subs, mut all) = rooms(0);
        for v in subs.iter_mut().chain(all.iter_mut()) {
            if v["rid"] == B || v["_id"] == B {
                v["name"] = json!(long);
                v["fname"] = json!(long);
            }
        }
        serve_rooms(mock, subs, all);
        routes = Some(Routes::install(mock));
    });
    let routes = routes.unwrap();
    routes.search.push(B, found(docs_of(B, 1, T0)));
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let serial = set_query(&search, "found").unwrap();
    let done = wait_over(&obs, serial);
    let g = done.groups.iter().find(|g| g.rid == B).unwrap();
    assert!(g.name.chars().count() <= 300, "{}", g.name.chars().count());
    assert!(!g.name.contains('\n'));
}

/// An answer released at the moment the next query is set, five times
/// over: every snapshot shows only the hits of its own query (their ids
/// carry it), and the last query its three. The pacing is moved on first,
/// so that the new query asks the same room at once.
#[test]
fn only_the_hits_of_a_snapshots_query_are_shown() {
    let (s, routes) = setup_search("sa-race", 0, |_| {});
    let answer = |q: u64| {
        found(
            (0..3)
                .map(|i| doc(B, &format!("q{q}-{i}"), T0 + i * 1000, "found"))
                .collect(),
        )
    };
    let gates: Vec<Gate> = (0..5).map(|_| Gate::new()).collect();
    for (q, g) in (1..).zip(&gates) {
        routes.search.push(B, answer(q).held(g));
    }
    routes.search.push(B, answer(6));
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    for (n, g) in (1..).zip(&gates) {
        s.account
            .advance_search_clock_for_tests(Duration::from_secs(2));
        assert_eq!(set_query(&search, "found in:beta-room").unwrap(), n);
        wait_searches(&s.mock, usize::try_from(n).unwrap());
        s.account
            .advance_search_clock_for_tests(Duration::from_secs(2));
        g.open();
    }
    let last = set_query(&search, "found in:beta-room").unwrap();
    let done = wait_over(&obs, last);
    assert_eq!(done.hits_total, 3);
    let seen = obs.seen.lock().unwrap();
    for x in &seen.snapshots {
        for h in x.groups.iter().flat_map(|g| &g.hits) {
            assert!(
                h.message_id.starts_with(&format!("q{}-", x.serial)),
                "{} in the snapshot of query {}",
                h.message_id,
                x.serial
            );
        }
    }
}

/// A server-wide answer with a hit of the user's service room (a room
/// Rustket keeps its data in) makes no group of it. Seen red: with the
/// service room not left out, its group came first.
#[test]
fn a_service_room_hit_makes_no_group() {
    const SERVICE: &str = "r-service";
    let mut routes = None;
    let s = setup_with("sa-service", |mock| {
        let (mut subs, mut all) = rooms(0);
        let marker = json!({"rustketService": {"v": 1, "owner": UID}});
        let mut svc = sub(SERVICE, "p", 0, None);
        svc["name"] = json!("rustket-sync-b");
        svc["open"] = json!(false);
        svc["roles"] = json!(["owner"]);
        svc["customFields"] = marker.clone();
        subs.push(svc);
        all.push(support::rooms::room(
            SERVICE,
            "p",
            json!({"name": "rustket-sync-b", "usersCount": 1, "customFields": marker,
                   "u": {"_id": UID, "username": "alice"}}),
        ));
        serve_rooms(mock, subs, all);
        let r = Routes::install(mock);
        r.push_provider(provider(true));
        routes = Some(r);
    });
    let routes = routes.unwrap();
    routes.search.push(
        "",
        found(vec![
            doc(SERVICE, "svc-1", T0 + 900_000, "found"),
            doc(A, "a-1", T0, "found"),
        ]),
    );
    let obs = SearchRec::new();
    let search = open_search(&s.account, &obs).unwrap();
    let serial = set_query(&search, "found").unwrap();
    let done = wait_over(&obs, serial);
    assert_eq!(group_rids(&done), [A]);
    assert_eq!(done.hits_total, 1);
}
