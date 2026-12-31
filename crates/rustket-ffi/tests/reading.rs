//! The rule that marks a room read only once its first unread message was
//! on screen (`Rustket.mark_read_on_open() == false`, the shared config's
//! default, rule B): reported by the host with `Room.message_shown`, or
//! between the oldest and the newest row reported in the current viewing. The
//! tests of the other rule (rule A, a visible room counts as seen) are in
//! `rooms.rs` and `lifecycle.rs`, whose setup selects it.
//!
//! "Nothing is marked" is checked after a barrier (a call the actor answers
//! after the commands sent before it) and a short window in which no read
//! request may arrive.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use rustket_ffi::room::Room;
use rustket_ffi::{FfiError, RoomReading, Rustket, TimelineSnapshot};
use serde_json::{Value, json};
use support::account::*;
use support::mock_rc::{Gate, MockRc, Reply, UID};
use support::rooms::*;

/// How long a read request that must not come is waited for.
const WINDOW: Duration = Duration::from_millis(300);

/// The rooms of `support::rooms` under rule B, `chat.syncMessages`
/// answered from the history.
fn setup_b(name: &str) -> Setup {
    let s = setup(name);
    s.rk.set_mark_read_on_open(false);
    assert!(!s.rk.mark_read_on_open());
    s.rooms.answer_syncs(&s.mock);
    s
}

/// Message `id` of `rid` deleted: gone from the history (and from what
/// `chat.syncMessages` answers), and streamed.
fn delete_message(s: &Setup, rid: &str, id: &str) {
    if let Some(h) = s.rooms.history.lock().unwrap().get_mut(rid) {
        h.retain(|(_, m)| m["_id"] != id);
    }
    s.mock.stream(
        "stream-notify-room",
        &format!("{rid}/deleteMessage"),
        json!([{ "_id": id }]),
    );
}

/// The `chat.syncMessages` requests of `rid` the mock has seen.
fn syncs_of(mock: &MockRc, rid: &str) -> usize {
    mock.requests_to("GET", "/api/v1/chat.syncMessages")
        .into_iter()
        .filter(|r| r.query_param("roomId").as_deref() == Some(rid))
        .count()
}

fn reads_of(mock: &MockRc, rid: &str) -> usize {
    mock.requests_to("POST", "/api/v1/subscriptions.read")
        .into_iter()
        .filter(|r| r.json()["rid"] == rid)
        .count()
}

/// The actor took every command sent through `room` before (its answer
/// comes after them), then no read request of `rid` beyond `expected`
/// arrives within [`WINDOW`].
fn no_more_reads(mock: &MockRc, room: &Arc<Room>, rid: &str, expected: usize) {
    let r = room.clone();
    let barrier = call(
        "retry_send",
        async move { r.retry_send("none".into()).await },
    );
    assert!(matches!(barrier, Err(FfiError::InvalidArgument { .. })));
    std::thread::sleep(WINDOW);
    assert_eq!(reads_of(mock, rid), expected, "an unexpected read mark");
}

fn wait_reads(mock: &MockRc, rid: &str, n: usize) {
    wait_until("the read mark", || reads_of(mock, rid) == n);
}

/// What the server streams after a read mark of `rid`: read up to `ls`.
fn read_upto(mock: &MockRc, rid: &str, ls: i64, updated: i64) {
    let mut sub = sub_event(rid);
    sub["unread"] = json!(0);
    sub["alert"] = json!(false);
    sub["ls"] = json!({"$date": ls});
    sub["_updatedAt"] = json!({"$date": updated});
    stream_sub(mock, sub);
}

/// The change of the mark this device sent for [`MAIN`], waited for until it
/// is applied. `wait_list` takes any list received so far, and one without
/// the room or before the change says nothing, so the change makes the room a
/// favourite too.
fn own_mark_comes(s: &Setup, ls: i64, updated: i64) {
    let mut sub = sub_event(MAIN);
    sub["unread"] = json!(0);
    sub["alert"] = json!(false);
    sub["ls"] = json!({"$date": ls});
    sub["f"] = json!(true);
    sub["_updatedAt"] = json!({"$date": updated});
    stream_sub(&s.mock, sub);
    s.rec.wait_list("the own mark's change", main_is_favorite);
}

/// A new message from bob in `rid` as Rocket.Chat sends it: stored, counted
/// in the subscription, then streamed.
fn new_message(s: &Setup, rid: &str, id: &str, ts: i64, ls: i64) {
    let stored = message(rid, id, ts, (BOB, "bob"), "new");
    store(s, rid, ts, stored);
    count_one_more(&s.mock, rid, ts, ls);
    push_message(&s.mock, live_message(rid, id, ts, "new"));
}

/// The subscription change of `rid` that counts one more message than the
/// generated subscription does, sent before the message itself.
fn count_one_more(mock: &MockRc, rid: &str, ts: i64, ls: i64) {
    let mut sub = sub_event(rid);
    sub["unread"] = json!(sub["unread"].as_u64().unwrap() + 1);
    sub["alert"] = json!(true);
    sub["ls"] = json!({"$date": ls});
    sub["_updatedAt"] = json!({"$date": ts + 1});
    stream_sub(mock, sub);
}

fn stream_sub(mock: &MockRc, sub: Value) {
    mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", sub]),
    );
}

fn opened(s: &Setup, rid: &str) -> (Arc<Room>, Arc<RoomRec>) {
    let obs = RoomRec::new();
    let room = open(&s.account, rid, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    (room, obs)
}

/// Reports messages `ids` of `MAIN`'s generated history, in that order.
fn report(room: &Arc<Room>, ids: impl IntoIterator<Item = usize>) {
    for i in ids {
        shown(room, mid(MAIN, i));
    }
}

/// `MAIN` with forty unread messages, m080 to m119 (`ls` just before
/// m080), also in what a resync fetches, under rule B. The first page
/// (m070 to m119) holds them all; a screen is about twelve rows.
fn setup_forty(name: &str) -> Setup {
    let s = setup_with(name, |m| {
        let mut sub = subscription(MAIN);
        sub["unread"] = json!(40);
        sub["alert"] = json!(true);
        sub["ls"] = json!(iso(T0 + 79_500));
        m.route(
            "GET",
            "/api/v1/subscriptions.get",
            Reply::json(
                200,
                json!({"update": subscriptions_with(sub), "remove": [], "success": true}),
            ),
        );
    });
    s.rk.set_mark_read_on_open(false);
    s.rooms.answer_syncs(&s.mock);
    s
}

/// `MAIN` of [`setup_forty`] opened and shown, its divider above m080.
fn opened_forty(s: &Setup) -> (Arc<Room>, Arc<RoomRec>) {
    let (room, obs) = opened(s, MAIN);
    obs.wait_timeline("the divider above m080", |t| {
        t.unread_divider_id.as_deref() == Some(mid(MAIN, 80).as_str())
    });
    room.set_visible(true);
    (room, obs)
}

/// A visible unread room stays unread until its first unread message is
/// reported while a handle is visible: not on show, not for a report made
/// while hidden, not for an older message nor for the one at the last seen
/// time. Seen to catch: `readable` without the wait
/// (marked when shown), and `message_shown` counting a hidden handle's
/// report or an older message.
#[test]
fn visible_room_waits_for_its_first_unread() {
    let s = setup_b("read-b-first");
    let (room, obs) = opened(&s, MAIN);
    let t = obs.wait_timeline("the divider", |t| t.unread_divider_id.is_some());
    assert_eq!(
        t.unread_divider_id.as_deref(),
        Some(mid(MAIN, 119).as_str())
    );
    // Reported while hidden: not counted.
    shown(&room, mid(MAIN, 119));
    room.set_visible(true);
    no_more_reads(&s.mock, &room, MAIN, 0);
    for older in [117, 118] {
        shown(&room, mid(MAIN, older));
        no_more_reads(&s.mock, &room, MAIN, 0);
    }
    // Unknown ids change nothing.
    shown(&room, "not-a-message");
    shown(&room, mid(QUIET, 2));
    no_more_reads(&s.mock, &room, MAIN, 0);
    shown(&room, mid(MAIN, 119));
    wait_reads(&s.mock, MAIN, 1);
    // Reported again: nothing more.
    shown(&room, mid(MAIN, 119));
    no_more_reads(&s.mock, &room, MAIN, 1);
    let reads = s.mock.requests_to("POST", "/api/v1/subscriptions.read");
    assert_eq!(reads[0].json(), json!({"rid": MAIN}));
    // The divider keeps its place while the room is on screen.
    assert_eq!(
        room.snapshot().unread_divider_id.as_deref(),
        Some(mid(MAIN, 119).as_str())
    );
}

/// `mark_read` stays explicit under rule B: it marks without any report.
/// Seen to catch: the explicit path gated like the automatic one.
#[test]
fn explicit_mark_needs_no_report() {
    let s = setup_b("read-b-explicit");
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    no_more_reads(&s.mock, &room, MAIN, 0);
    assert_eq!(mark_read(&room, false), Ok(()));
    assert_eq!(reads_of(&s.mock, MAIN), 1);
}

/// Once caught up, a new message is marked when it is reported, not when
/// it arrives (the desktop marks it once its row is on screen while the
/// view is at the bottom). Seen to catch: the room counted as caught up
/// for good after the first report (the new message marked on arrival).
#[test]
fn new_messages_are_marked_once_reported() {
    let s = setup_b("read-b-new");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    shown(&room, mid(MAIN, 119));
    wait_reads(&s.mock, MAIN, 1);
    read_upto(&s.mock, MAIN, T0 + 119_000, T0 + 500_000);
    s.rec.wait_list("MAIN read", |l| {
        l.sections
            .iter()
            .flat_map(|s| &s.rooms)
            .any(|r| r.rid == MAIN && !r.indicator.marked)
    });
    new_message(&s, MAIN, "m-new", T0 + 600_000, T0 + 119_000);
    obs.wait_timeline("the new message", |t| row(t, "m-new").is_some());
    s.rec.wait_list("MAIN unread again", |l| {
        l.sections
            .iter()
            .flat_map(|s| &s.rooms)
            .any(|r| r.rid == MAIN && r.indicator.marked)
    });
    no_more_reads(&s.mock, &room, MAIN, 1);
    shown(&room, "m-new");
    wait_reads(&s.mock, MAIN, 2);
}

/// Hidden, then shown with a message that came meanwhile: shown is not
/// seen; its report marks it. Seen to catch: `set_visible`'s mark on show
/// not gated.
#[test]
fn shown_again_waits_for_what_came_while_hidden() {
    let s = setup_b("read-b-hide");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    shown(&room, mid(MAIN, 119));
    wait_reads(&s.mock, MAIN, 1);
    read_upto(&s.mock, MAIN, T0 + 119_000, T0 + 500_000);
    room.set_visible(false);
    new_message(&s, MAIN, "m-away", T0 + 600_000, T0 + 119_000);
    obs.wait_timeline("the message", |t| row(t, "m-away").is_some());
    s.rec.wait_list("MAIN unread", |l| {
        l.sections
            .iter()
            .flat_map(|s| &s.rooms)
            .any(|r| r.rid == MAIN && r.indicator.marked)
    });
    room.set_visible(true);
    obs.wait_timeline("the divider above it", |t| {
        t.unread_divider_id.as_deref() == Some("m-away")
    });
    no_more_reads(&s.mock, &room, MAIN, 1);
    shown(&room, "m-away");
    wait_reads(&s.mock, MAIN, 2);
}

/// A host that begins a new viewing for a user who did not leave: the divider
/// stays where the reading began, the number grows and what was reported
/// before counts no more. A room hidden and shown gets the divider anew. Seen
/// to catch: `renew_viewing` moving the divider, and keeping the number.
#[test]
fn a_renewed_viewing_keeps_the_divider() {
    let s = setup_b("read-b-renew");
    let (room, obs) = opened(&s, MAIN);
    // Not on a hidden handle.
    room.renew_viewing();
    let first = mid(MAIN, 119);
    let at = |t: &TimelineSnapshot| t.unread_divider_id.clone();
    room.set_visible(true);
    shown(&room, mid(MAIN, 119));
    wait_reads(&s.mock, MAIN, 1);
    read_upto(&s.mock, MAIN, T0 + 119_000, T0 + 500_000);
    new_message(&s, MAIN, "m-new", T0 + 600_000, T0 + 119_000);
    let t = obs.wait_timeline("the new message", |t| {
        t.first_unread_id.as_deref() == Some("m-new")
    });
    assert_eq!(at(&t).as_deref(), Some(first.as_str()));

    room.renew_viewing();
    let renewed = obs.wait_timeline("a new viewing", |n| n.viewing > t.viewing);
    assert_eq!(at(&renewed).as_deref(), Some(first.as_str()));
    room.message_shown("m-new".into(), t.viewing);
    no_more_reads(&s.mock, &room, MAIN, 1);

    room.set_visible(false);
    room.set_visible(true);
    obs.wait_timeline("the divider above the new message", |t| {
        at(t).as_deref() == Some("m-new")
    });
}

/// A message that came while the app was suspended: after the resume the
/// visible room is brought up to date but not marked until the message is
/// reported. Seen to catch: `on_reconnect`'s mark not gated.
#[test]
fn resume_waits_for_the_report() {
    let s = setup_b("read-b-resume");
    let (room, obs) = opened(&s, QUIET);
    room.set_visible(true);
    let r = s.rk.clone();
    call("suspend", async move { r.suspend().await }).unwrap();
    let now = rocketchat::RcDate::now().timestamp_millis();
    let m = message(QUIET, "m-away", now, (BOB, "bob"), "while away");
    let mut sub = subscription(QUIET);
    sub["unread"] = json!(1);
    sub["alert"] = json!(true);
    sub["_updatedAt"] = json!(iso(now));
    s.mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(
            200,
            json!({"update": subscriptions_with(sub), "remove": [], "success": true}),
        ),
    );
    s.mock.route(
        "GET",
        "/api/v1/chat.syncMessages",
        Reply::json(
            200,
            json!({"result": {"updated": [m], "deleted": []}, "success": true}),
        ),
    );
    s.rk.resume();
    obs.wait_timeline("the message from the background", |t| {
        row(t, "m-away").is_some()
    });
    s.rec.wait_list("QUIET unread", |l| {
        l.sections
            .iter()
            .flat_map(|s| &s.rooms)
            .any(|r| r.rid == QUIET && r.indicator.marked)
    });
    no_more_reads(&s.mock, &room, QUIET, 0);
    shown(&room, "m-away");
    wait_reads(&s.mock, QUIET, 1);
}

/// The rule flipped while a room is open: to rule A, the visible room that
/// waited is marked at once; back to rule B, a new message waits for its
/// report again. Seen to catch: `rooms::prefs_changed` doing nothing (no
/// mark on the switch to rule A), and the rule read once (still rule A
/// after the switch back).
#[test]
fn rule_flipped_while_a_room_is_open() {
    let s = setup_b("read-b-flip");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    no_more_reads(&s.mock, &room, MAIN, 0);
    s.rk.set_mark_read_on_open(true);
    assert!(s.rk.mark_read_on_open());
    wait_reads(&s.mock, MAIN, 1);
    read_upto(&s.mock, MAIN, T0 + 119_000, T0 + 500_000);
    s.rk.set_mark_read_on_open(false);
    new_message(&s, MAIN, "m-flip", T0 + 600_000, T0 + 119_000);
    obs.wait_timeline("the new message", |t| row(t, "m-flip").is_some());
    s.rec.wait_list("MAIN unread", |l| {
        l.sections
            .iter()
            .flat_map(|s| &s.rooms)
            .any(|r| r.rid == MAIN && r.indicator.marked)
    });
    no_more_reads(&s.mock, &room, MAIN, 1);
    shown(&room, "m-flip");
    wait_reads(&s.mock, MAIN, 2);
}

/// Unread messages older than the loaded page: the room waits, as the
/// desktop does, whatever is reported, until the host has paged back to
/// the first unread message (`load_older`) and it was seen; the divider
/// then names it. The last report, older than the first unread, completes
/// the range with the rows reported before the page came: the first
/// unread loaded keeps the range. Seen to catch: the wait counting a
/// reported row while unread messages are not loaded (the old rule), and
/// the range started over when the first unread changes at all.
#[test]
fn unread_older_than_the_page_waits_until_loaded_and_seen() {
    let s = setup_b("read-b-unloaded");
    let mut sub = sub_event(MAIN);
    sub["unread"] = json!(109);
    sub["ls"] = json!({"$date": T0 + 10_500});
    sub["_updatedAt"] = json!({"$date": T0 + 400_000});
    stream_sub(&s.mock, sub);
    let (room, obs) = opened(&s, MAIN);
    // The divider follows `ls` while the room is hidden: above the page's
    // first row, every loaded message being unread.
    let t = obs.wait_timeline("the divider at the page's start", |t| {
        t.unread_divider_id.is_some() && t.unread_divider_id == t.rows.first().map(|r| r.id.clone())
    });
    assert!(t.has_more_before);
    room.set_visible(true);
    report(&room, (70..120).rev());
    no_more_reads(&s.mock, &room, MAIN, 0);
    assert_eq!(older(&room), Ok(true));
    report(&room, (20..70).rev());
    no_more_reads(&s.mock, &room, MAIN, 0);
    assert_eq!(older(&room), Ok(true));
    let t = room.snapshot();
    assert!(!t.has_more_before);
    assert_eq!(t.unread_divider_id.as_deref(), Some(mid(MAIN, 11).as_str()));
    no_more_reads(&s.mock, &room, MAIN, 0);
    report(&room, [9]);
    wait_reads(&s.mock, MAIN, 1);
}

/// Forty unread messages in a list that opens at the bottom: the newest
/// rows reported first leave the room unread; scrolling up to the first
/// unread one marks it. Seen to catch: a reported row after the first
/// unread counting (S11's rule).
#[test]
fn forty_unread_wait_for_their_first_one() {
    let s = setup_forty("read-b-forty");
    let (room, _obs) = opened_forty(&s);
    report(&room, (108..120).rev());
    no_more_reads(&s.mock, &room, MAIN, 0);
    report(&room, (81..108).rev());
    no_more_reads(&s.mock, &room, MAIN, 0);
    report(&room, [80]);
    wait_reads(&s.mock, MAIN, 1);
}

/// A fast scroll that skips the first unread row but reports rows on both
/// sides of it counts. Seen to catch: only the first unread's own row
/// counting (the range's ends compared for equality).
#[test]
fn rows_on_both_sides_of_the_first_unread_count() {
    let s = setup_forty("read-b-both-sides");
    let (room, _obs) = opened_forty(&s);
    report(&room, [119, 90]);
    no_more_reads(&s.mock, &room, MAIN, 0);
    report(&room, [70]);
    wait_reads(&s.mock, MAIN, 1);
}

/// A row reported before the room was hidden does not count with rows
/// reported after it was shown again. Seen to catch: the range kept when
/// the room becomes visible again.
#[test]
fn range_from_before_hiding_does_not_count() {
    let s = setup_forty("read-b-range-hidden");
    let (room, _obs) = opened_forty(&s);
    report(&room, [70]);
    no_more_reads(&s.mock, &room, MAIN, 0);
    room.set_visible(false);
    room.set_visible(true);
    report(&room, [119]);
    no_more_reads(&s.mock, &room, MAIN, 0);
    report(&room, [80]);
    wait_reads(&s.mock, MAIN, 1);
}

/// Caught up, then scrolled up (an older row reported), then two messages
/// arrive and only the newer one is reported (a jump to the bottom): the
/// range from before they came does not reach the first of them. Seen to
/// catch: the range not started over when the first unread moves past it.
#[test]
fn range_from_before_the_first_unread_changed_does_not_count() {
    let s = setup_b("read-b-range-changed");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, [119]);
    wait_reads(&s.mock, MAIN, 1);
    read_upto(&s.mock, MAIN, T0 + 119_000, T0 + 500_000);
    s.rec.wait_list("MAIN read", |l| {
        l.sections
            .iter()
            .flat_map(|s| &s.rooms)
            .any(|r| r.rid == MAIN && !r.indicator.marked)
    });
    report(&room, [100]);
    new_message(&s, MAIN, "m-first", T0 + 600_000, T0 + 119_000);
    new_message(&s, MAIN, "m-second", T0 + 601_000, T0 + 119_000);
    obs.wait_timeline("the new messages", |t| row(t, "m-second").is_some());
    s.rec.wait_list("MAIN unread again", |l| {
        l.sections
            .iter()
            .flat_map(|s| &s.rooms)
            .any(|r| r.rid == MAIN && r.indicator.marked)
    });
    shown(&room, "m-second");
    no_more_reads(&s.mock, &room, MAIN, 1);
    shown(&room, "m-first");
    wait_reads(&s.mock, MAIN, 2);
}

/// The first unread is a row the timeline does not show (a hidden join):
/// the first unread is the first shown one after it, the divider's row.
/// Its report counts once the history reaches back to the last seen time
/// (`load_older` skips the page of hidden rows), without a new report.
/// Seen to catch: the first unread taken without the shown filter (the
/// hidden join, which no report can reach, would keep the room unread).
#[test]
fn hidden_first_unread_row_does_not_keep_the_room_unread() {
    let s = setup_with("read-b-hidden-first", |m| {
        m.set_setting("Hide_System_Messages", json!(["uj"]));
    });
    s.rk.set_mark_read_on_open(false);
    s.rooms.answer_syncs(&s.mock);
    let mut sub = sub_event(JOINS);
    sub["unread"] = json!(51);
    sub["alert"] = json!(true);
    sub["ls"] = json!({"$date": T0 + 9_500});
    sub["_updatedAt"] = json!({"$date": T0 + 400_000});
    stream_sub(&s.mock, sub);
    s.rec.wait_list("JOINS unread", |l| {
        l.sections
            .iter()
            .flat_map(|s| &s.rooms)
            .any(|r| r.rid == JOINS && r.indicator.marked)
    });
    let (room, _obs) = opened(&s, JOINS);
    room.set_visible(true);
    for i in (60..110).rev() {
        shown(&room, mid(JOINS, i));
    }
    no_more_reads(&s.mock, &room, JOINS, 0);
    assert_eq!(older(&room), Ok(true));
    let t = room.snapshot();
    assert!(!t.has_more_before);
    assert_eq!(
        t.unread_divider_id.as_deref(),
        Some(mid(JOINS, 60).as_str())
    );
    wait_reads(&s.mock, JOINS, 1);
}

/// The first unread is deleted after the rows below it were reported: the
/// next one, within what was seen, is the first unread now and the room is
/// marked. Seen to catch: the range tied to the first unread it was
/// collected for.
#[test]
fn deleted_first_unread_below_the_seen_rows_marks_the_room() {
    let s = setup_forty("read-b-deleted-seen");
    let (room, obs) = opened_forty(&s);
    report(&room, (81..120).rev());
    no_more_reads(&s.mock, &room, MAIN, 0);
    delete_message(&s, MAIN, &mid(MAIN, 80));
    obs.wait_timeline("the message deleted", |t| row(t, &mid(MAIN, 80)).is_none());
    wait_reads(&s.mock, MAIN, 1);
}

/// A row reported before a suspension does not count with one reported
/// while suspended (read marks still go out then), nor after the resume.
/// Seen to catch: the range kept across the suspension.
#[test]
fn range_does_not_survive_a_suspension() {
    let s = setup_forty("read-b-range-suspend");
    let (room, _obs) = opened_forty(&s);
    report(&room, [70]);
    no_more_reads(&s.mock, &room, MAIN, 0);
    let r = s.rk.clone();
    call("suspend", async move { r.suspend().await }).unwrap();
    report(&room, [119]);
    no_more_reads(&s.mock, &room, MAIN, 0);
    s.rk.resume();
    report(&room, [80]);
    wait_reads(&s.mock, MAIN, 1);
}

/// A row reported before a reconnect does not count with one reported
/// after it. Seen to catch: the range kept by `on_reconnect`.
#[test]
fn range_does_not_survive_a_reconnect() {
    let s = setup_forty("read-b-range-reconnect");
    let (room, _obs) = opened_forty(&s);
    report(&room, [70]);
    no_more_reads(&s.mock, &room, MAIN, 0);
    let deltas = || {
        s.mock
            .requests_to("GET", "/api/v1/subscriptions.get")
            .iter()
            .filter(|r| r.query_param("updatedSince").is_some())
            .count()
    };
    let before = deltas();
    // Without a suspension: every live session reconnects.
    s.rk.resume();
    wait_until("the resync after the reconnect", || deltas() > before);
    report(&room, [119]);
    no_more_reads(&s.mock, &room, MAIN, 0);
    report(&room, [80]);
    wait_reads(&s.mock, MAIN, 1);
}

/// The first unread message is deleted while the room waits for it: no
/// shown unread message is left, so the room is marked as under rule A
/// (it never stays unread for a row that cannot be reported). Seen to
/// catch: a wait that does not follow the timeline.
#[test]
fn deleted_first_unread_does_not_keep_the_room_unread() {
    let s = setup_b("read-b-deleted");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    no_more_reads(&s.mock, &room, MAIN, 0);
    delete_message(&s, MAIN, &mid(MAIN, 119));
    obs.wait_timeline("the message deleted", |t| row(t, &mid(MAIN, 119)).is_none());
    wait_reads(&s.mock, MAIN, 1);
}

/// The setting is the shared config's `ui.mark_read_on_open`: saved there,
/// and its default is rule B.
#[test]
fn the_rule_is_the_shared_setting() {
    let dirs = support::dirs("read-b-config");
    let rk = start(&dirs);
    assert!(!rk.mark_read_on_open());
    rk.set_mark_read_on_open(true);
    // `suspend` returns once the config is on disk (dropping `rk` may not
    // drop the last reference to the writer at once).
    let r = rk.clone();
    call("suspend", async move { r.suspend().await }).unwrap();
    drop(rk);
    let saved = rustket_core::AppConfig::load(std::path::Path::new(&dirs.config_dir)).unwrap();
    assert!(saved.ui.mark_read_on_open);
    let rk: Arc<Rustket> = start(&dirs);
    assert!(rk.mark_read_on_open());
}

/// A message from someone else arrives while the mark of the first unread
/// is in flight, and the server's new `ls` has not come when the mark is
/// answered: the message waits for its own report (the first unread is
/// measured from what the mark covered). Seen to catch: the wait measured
/// from `ls` alone (a second read went out without a report).
#[test]
fn message_during_the_mark_waits_for_its_report() {
    let s = setup_b("read-b-in-flight");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    let gate = Gate::new();
    *s.rooms.read_gate.lock().unwrap() = Some(gate.clone());
    shown(&room, mid(MAIN, 119));
    wait_reads(&s.mock, MAIN, 1);
    new_message(&s, MAIN, "m-race", T0 + 600_000, T0 + 118_000);
    obs.wait_timeline("the new message", |t| row(t, "m-race").is_some());
    gate.open();
    no_more_reads(&s.mock, &room, MAIN, 1);
    shown(&room, "m-race");
    wait_reads(&s.mock, MAIN, 2);
}

/// Shown before the first page arrived: nothing loaded, unread may be
/// older than the (empty) history, so nothing is marked; after the page,
/// still nothing until the report. Seen to catch: no wait while nothing
/// unread is loaded.
#[test]
fn visible_before_the_first_page_waits() {
    let s = setup_b("read-b-before-page");
    let gate = Gate::new();
    *s.rooms.history_gate.lock().unwrap() = Some(gate.clone());
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    room.set_visible(true);
    no_more_reads(&s.mock, &room, MAIN, 0);
    gate.open();
    obs.wait_timeline("the first page", first_page);
    no_more_reads(&s.mock, &room, MAIN, 0);
    shown(&room, mid(MAIN, 119));
    wait_reads(&s.mock, MAIN, 1);
}

/// An explicit mark that fails is not waited for again while nothing came
/// since (as the desktop's `Dismissed`): the next occasion (a reconnect)
/// marks the room without a report. Seen to catch: the dismissal not
/// recorded by `mark_read`, and not asked by the wait.
#[test]
fn failed_explicit_mark_is_tried_again() {
    let s = setup_b("read-b-explicit-fail");
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    no_more_reads(&s.mock, &room, MAIN, 0);
    s.rooms.read_fail.store(1, Ordering::SeqCst);
    assert!(mark_read(&room, false).is_err());
    assert_eq!(reads_of(&s.mock, MAIN), 1);
    // Without a suspension: every live session reconnects.
    s.rk.resume();
    wait_reads(&s.mock, MAIN, 2);
}

/// A failed explicit mark covers what was there when the user asked: of
/// twelve messages that come afterwards the screen shows the last five, and
/// the room waits for the first of them. m119, which the user asked to
/// mark, is not waited for. Seen to catch: the dismissal without its
/// newest message (two marks, twelve messages read without being seen),
/// and the first unread counted from `ls` (no mark at the end).
#[test]
fn failed_explicit_mark_does_not_reach_later_messages() {
    let s = setup_b("read-b-explicit-later");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    no_more_reads(&s.mock, &room, MAIN, 0);
    s.rooms.read_fail.store(1, Ordering::SeqCst);
    assert!(mark_read(&room, false).is_err());
    for i in 0..12 {
        let id = format!("n{i:03}");
        new_message(&s, MAIN, &id, T0 + 600_000 + i * 1000, T0 + 118_000);
        obs.wait_timeline("the new message", |t| row(t, &id).is_some());
    }
    for i in 7..12 {
        shown(&room, format!("n{i:03}"));
    }
    no_more_reads(&s.mock, &room, MAIN, 1);
    shown(&room, "n000");
    wait_reads(&s.mock, MAIN, 2);
}

/// A pending row (an own message on its way, at the device's time) is not
/// a report. Seen to catch: a pending row counted.
#[test]
fn pending_row_is_not_a_report() {
    let s = setup_b("read-b-pending");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    let gate = Gate::new();
    *s.rooms.send_gate.lock().unwrap() = Some(gate.clone());
    let id = send(&room, "on its way").unwrap();
    obs.wait_timeline("the pending row", |t| row(t, &id).is_some());
    shown(&room, id.clone());
    no_more_reads(&s.mock, &room, MAIN, 0);
    gate.open();
}

/// A report of an older row (the user scrolled up) does not take back the
/// report of the first unread: after a failed mark, the room waits for the
/// next message alone. Seen to catch: an older report lowering what was seen.
#[test]
fn older_report_keeps_the_first_unread_seen() {
    let logs = logs();
    let s = setup_b("read-b-older");
    let sid = s.account.server_id();
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    s.rooms.read_fail.store(1, Ordering::SeqCst);
    shown(&room, mid(MAIN, 119));
    wait_reads(&s.mock, MAIN, 1);
    // The failed mark is settled (its undo applied) before what follows.
    wait_log(&logs, &sid, "subscriptions.read failed");
    shown(&room, mid(MAIN, 117));
    no_more_reads(&s.mock, &room, MAIN, 1);
    new_message(&s, MAIN, "m-next", T0 + 600_000, T0 + 118_000);
    obs.wait_timeline("the new message", |t| row(t, "m-next").is_some());
    no_more_reads(&s.mock, &room, MAIN, 1);
    shown(&room, "m-next");
    wait_reads(&s.mock, MAIN, 2);
}

/// The first unread was seen but its mark failed (offline): it stays seen
/// across a new viewing while it is the first unread (the desktop's
/// `seen_first_unread`), so the reconnect tries the mark again, as under
/// rule A. Seen to catch: a restart that forgets the first unread seen.
#[test]
fn failed_mark_is_retried_after_a_reconnect() {
    let logs = logs();
    let s = setup_b("read-b-retry-reconnect");
    let sid = s.account.server_id();
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    s.rooms.read_fail.store(1, Ordering::SeqCst);
    shown(&room, mid(MAIN, 119));
    wait_reads(&s.mock, MAIN, 1);
    wait_log(&logs, &sid, "subscriptions.read failed");
    no_more_reads(&s.mock, &room, MAIN, 1);
    // Without a suspension: every live session reconnects.
    s.rk.resume();
    wait_reads(&s.mock, MAIN, 2);
}

/// The same after the room was hidden and shown again: the mark that
/// failed is tried again on show. Seen to catch: see the test above.
#[test]
fn failed_mark_is_retried_when_shown_again() {
    let logs = logs();
    let s = setup_b("read-b-retry-show");
    let sid = s.account.server_id();
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    s.rooms.read_fail.store(1, Ordering::SeqCst);
    shown(&room, mid(MAIN, 119));
    wait_reads(&s.mock, MAIN, 1);
    wait_log(&logs, &sid, "subscriptions.read failed");
    room.set_visible(false);
    room.set_visible(true);
    wait_reads(&s.mock, MAIN, 2);
}

/// The delta `subscriptions.get` requests (a resync) the mock has seen.
fn deltas(mock: &MockRc) -> usize {
    mock.requests_to("GET", "/api/v1/subscriptions.get")
        .iter()
        .filter(|r| r.query_param("updatedSince").is_some())
        .count()
}

/// The mark of the first unread is in flight when the session reconnects
/// (a new viewing) and fails after it. The first unread was seen, so the
/// room waits only for what came since. Seen to catch: what counts as seen
/// recorded only when a viewing restarts (while the mark is in flight, it is
/// measured from what the mark covers).
#[test]
fn mark_in_flight_across_a_reconnect_is_retried() {
    let logs = logs();
    let s = setup_b("read-b-inflight-reconnect");
    let sid = s.account.server_id();
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    let gate = Gate::new();
    *s.rooms.read_gate.lock().unwrap() = Some(gate.clone());
    s.rooms.read_fail.store(1, Ordering::SeqCst);
    shown(&room, mid(MAIN, 119));
    wait_reads(&s.mock, MAIN, 1);
    let resync = resync_held(&s, T0 + 118_000, Vec::new());
    reconnect(&s);
    gate.open();
    wait_log(&logs, &sid, "subscriptions.read failed");
    new_message(&s, MAIN, "m-next", T0 + 600_000, T0 + 118_000);
    obs.wait_timeline("the new message", |t| row(t, "m-next").is_some());
    resync.open();
    obs.wait_timeline("the wait for it", |t| {
        t.reading == RoomReading::FirstUnread && t.first_unread_id.as_deref() == Some("m-next")
    });
    no_more_reads(&s.mock, &room, MAIN, 1);
    shown(&room, "m-next");
    wait_reads(&s.mock, MAIN, 2);
}

/// The same across a suspension: the mark fails while the app is
/// suspended; the resume tries it again. Seen to catch: see the test
/// above.
#[test]
fn mark_in_flight_across_a_suspension_is_retried_at_resume() {
    let logs = logs();
    let s = setup_b("read-b-inflight-suspend");
    let sid = s.account.server_id();
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    let gate = Gate::new();
    *s.rooms.read_gate.lock().unwrap() = Some(gate.clone());
    s.rooms.read_fail.store(1, Ordering::SeqCst);
    shown(&room, mid(MAIN, 119));
    wait_reads(&s.mock, MAIN, 1);
    let r = s.rk.clone();
    call("suspend", async move { r.suspend().await }).unwrap();
    gate.open();
    wait_log(&logs, &sid, "subscriptions.read failed");
    s.rk.resume();
    wait_reads(&s.mock, MAIN, 2);
}

/// The mark is sent by a change, not a report: the rows m119 to m081 were
/// reported, then the first unread m080 is deleted and m081, inside the
/// range, becomes the first unread. That mark is in flight across a
/// suspension and fails; the resume tries it again. Seen to catch: the
/// first unread noted as seen only at a report (not when a mark goes out).
#[test]
fn mark_by_a_change_in_flight_across_a_suspension_is_retried() {
    let logs = logs();
    let s = setup_forty("read-b-inflight-change");
    let sid = s.account.server_id();
    let (room, obs) = opened_forty(&s);
    report(&room, (81..120).rev());
    no_more_reads(&s.mock, &room, MAIN, 0);
    let gate = Gate::new();
    *s.rooms.read_gate.lock().unwrap() = Some(gate.clone());
    s.rooms.read_fail.store(1, Ordering::SeqCst);
    delete_message(&s, MAIN, &mid(MAIN, 80));
    obs.wait_timeline("the message deleted", |t| row(t, &mid(MAIN, 80)).is_none());
    wait_reads(&s.mock, MAIN, 1);
    let r = s.rk.clone();
    call("suspend", async move { r.suspend().await }).unwrap();
    gate.open();
    wait_log(&logs, &sid, "subscriptions.read failed");
    s.rk.resume();
    wait_reads(&s.mock, MAIN, 2);
}

/// Reports every row of the newest timeline, once for each viewing, as a host
/// whose screen holds them all, until the server has `n` read marks of `rid`.
fn read_along(s: &Setup, room: &Arc<Room>, rid: &str, n: usize) {
    let told = Cell::new(None);
    wait_until("the read mark", || {
        let t = current(room);
        if told.replace(Some(t.viewing)) != Some(t.viewing) {
            report_as(room, t.viewing, t.rows.iter().map(|r| r.id.clone()));
        }
        reads_of(&s.mock, rid) >= n
    });
}

/// The first page holds a message that the subscription does not count yet:
/// the room was read when it was saved, or the message came that moment (a
/// room opened from its notification). Counted, it is marked under either
/// rule. Seen to catch: the page counted as marked for good.
#[test]
fn a_page_that_comes_before_its_message_is_counted_is_marked() {
    for rule_a in [false, true] {
        let s = setup_b(&format!("read-b-page-first-{rule_a}"));
        s.rk.set_mark_read_on_open(rule_a);
        let (ls, ts) = (T0 + 10_000, T0 + 200_000);
        store(
            &s,
            QUIET,
            ts,
            message(QUIET, "early", ts, (BOB, "bob"), "new"),
        );
        let (room, obs) = opened(&s, QUIET);
        room.set_visible(true);
        obs.wait_timeline("the message", |t| row(t, "early").is_some());
        no_more_reads(&s.mock, &room, QUIET, 0);
        count_one_more(&s.mock, QUIET, ts, ls);
        read_along(&s, &room, QUIET, 1);
        no_more_reads(&s.mock, &room, QUIET, 1);
    }
}

/// The room is read, and its page holds a message that never made it unread: a
/// join, or a reply in a thread that went to the room too, whose alert comes after
/// it. Marked as unread elsewhere, as a whole (`ls` a millisecond before its last
/// message, which is ahead of the one before) or from an older message, it stays
/// so; so does a room that was read elsewhere, kept its alert for a thread, and is
/// marked from a reply there. Seen to catch: the history taken back for any alert,
/// or for any `ls` that did not go back; the reading elsewhere not followed.
#[test]
fn marked_unread_elsewhere_after_a_page_that_counted_as_read_stays() {
    let ts = T0 + 200_000;
    let cases = [
        ("join", false, None, ts - 1),
        ("reply", false, None, ts - 1),
        ("reply", true, None, ts - 1),
        ("reply", true, None, T0 + 1_999),
        ("plain", true, Some(ts + 1), T0 + 99_999),
    ];
    for (i, (kind, alert, read, ls)) in cases.into_iter().enumerate() {
        for rule_a in [false, true] {
            println!("{kind}, alert {alert}, {ls}, rule A {rule_a}");
            let s = setup_b(&format!("read-b-unread-kept-{i}-{rule_a}"));
            s.rk.set_mark_read_on_open(rule_a);
            let mut last = message(QUIET, "last", ts, (BOB, "bob"), "last");
            match kind {
                "join" => last["t"] = json!("uj"),
                "plain" => {}
                _ => {
                    last["tmid"] = json!(mid(QUIET, 0));
                    last["tshow"] = json!(true);
                }
            }
            store(&s, QUIET, ts, last);
            let (room, obs) = opened(&s, QUIET);
            room.set_visible(true);
            obs.wait_timeline("the message", |t| row(t, "last").is_some());
            let mut sub = sub_event(QUIET);
            if alert {
                sub["alert"] = json!(true);
                sub["tunread"] = json!([mid(QUIET, 0)]);
                sub["_updatedAt"] = json!({"$date": ts + 1});
                stream_sub(&s.mock, sub.clone());
                no_more_reads(&s.mock, &room, QUIET, 0);
            }
            if let Some(read) = read {
                sub["ls"] = json!({"$date": read});
                sub["_updatedAt"] = json!({"$date": ts + 2});
                stream_sub(&s.mock, sub.clone());
                no_more_reads(&s.mock, &room, QUIET, 0);
            }
            sub["unread"] = json!(1);
            sub["alert"] = json!(true);
            sub["ls"] = json!({"$date": ls});
            sub["f"] = json!(true);
            sub["_updatedAt"] = json!({"$date": ts + 3});
            stream_sub(&s.mock, sub);
            s.rec.wait_list("the unread mark", |l| {
                l.sections
                    .iter()
                    .flat_map(|s| &s.rooms)
                    .any(|r| r.rid == QUIET && r.favorite && r.indicator.marked)
            });
            for _ in 0..3 {
                let t = current(&room);
                report_as(&room, t.viewing, t.rows.iter().map(|r| r.id.clone()));
                std::thread::sleep(WINDOW / 3);
            }
            no_more_reads(&s.mock, &room, QUIET, 0);
        }
    }
}

/// The page comes while the mark of the opening is on its way (rule A), and
/// holds a message that came after the server had taken the mark: that one is
/// marked too. Seen to catch: as above.
#[test]
fn a_page_beside_a_mark_on_its_way_is_not_covered_by_it() {
    let s = setup_b("read-a-page-beside-mark");
    s.rk.set_mark_read_on_open(true);
    // The mock answers with what it holds when it is asked.
    let (ls, ts) = (T0 + 150_000, T0 + 200_000);
    store(
        &s,
        MAIN,
        ts,
        message(MAIN, "later", ts, (BOB, "bob"), "new"),
    );
    let (page, mark) = (Gate::new(), Gate::new());
    *s.rooms.history_gate.lock().unwrap() = Some(page.clone());
    *s.rooms.read_gate.lock().unwrap() = Some(mark.clone());
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    room.set_visible(true);
    wait_reads(&s.mock, MAIN, 1);
    page.open();
    obs.wait_timeline("the message", |t| row(t, "later").is_some());
    read_upto(&s.mock, MAIN, ls, ts - 1);
    let mut sub = sub_event(MAIN);
    sub["unread"] = json!(1);
    sub["alert"] = json!(true);
    sub["ls"] = json!({"$date": ls});
    sub["_updatedAt"] = json!({"$date": ts});
    stream_sub(&s.mock, sub);
    mark.open();
    wait_reads(&s.mock, MAIN, 2);
    no_more_reads(&s.mock, &room, MAIN, 2);
}

/// Read and hidden; meanwhile the room is marked unread elsewhere from
/// m090 (`ls` just before it) and a new message comes. Shown again, the
/// divider is above m090 and that row is the first unread: reporting the
/// bottom rows, the new one included, does not mark the room; scrolling up
/// to m090 does. Seen to catch: the first unread measured from what a mark
/// sent from here covered after the server's `ls` had come (and moved back).
#[test]
fn marked_unread_elsewhere_waits_for_the_divider_row() {
    let s = setup_b("read-b-unread-elsewhere");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, [119]);
    wait_reads(&s.mock, MAIN, 1);
    read_upto(&s.mock, MAIN, T0 + 119_000, T0 + 500_000);
    s.rec.wait_list("MAIN read", |l| {
        l.sections
            .iter()
            .flat_map(|s| &s.rooms)
            .any(|r| r.rid == MAIN && !r.indicator.marked)
    });
    room.set_visible(false);
    let mut sub = sub_event(MAIN);
    sub["unread"] = json!(1);
    sub["alert"] = json!(true);
    sub["ls"] = json!({"$date": T0 + 89_999});
    sub["_updatedAt"] = json!({"$date": T0 + 550_000});
    stream_sub(&s.mock, sub);
    s.rec.wait_list("MAIN unread", |l| {
        l.sections
            .iter()
            .flat_map(|s| &s.rooms)
            .any(|r| r.rid == MAIN && r.indicator.marked)
    });
    new_message(&s, MAIN, "m-new", T0 + 600_000, T0 + 89_999);
    obs.wait_timeline("the new message", |t| row(t, "m-new").is_some());
    room.set_visible(true);
    obs.wait_timeline("the divider above m090", |t| {
        t.unread_divider_id.as_deref() == Some(mid(MAIN, 90).as_str())
    });
    no_more_reads(&s.mock, &room, MAIN, 1);
    report(&room, 108..120);
    shown(&room, "m-new");
    no_more_reads(&s.mock, &room, MAIN, 1);
    report(&room, (90..108).rev());
    wait_reads(&s.mock, MAIN, 2);
}

/// The room is read and on screen, and the list went from its end to m070
/// without m090 on screen: no wait, so nothing asked a host about it. Marked
/// unread elsewhere from m090 (what `subscriptions.unread` leaves: `ls` a
/// millisecond before it, one unread), the room waits for what is on screen
/// from then on, also when a message comes. Seen to catch: `follow_first`
/// without the last seen time going back (a mark at the new message).
#[test]
fn marked_unread_elsewhere_over_a_range_waits_for_the_row() {
    let s = setup_b("read-b-unread-range");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, [119]);
    wait_reads(&s.mock, MAIN, 1);
    own_mark_comes(&s, T0 + 119_500, T0 + 500_000);
    report(&room, (110..119).rev());
    report(&room, 70..75);
    no_more_reads(&s.mock, &room, MAIN, 1);
    let old = current(&room).viewing;
    let mut sub = sub_event(MAIN);
    sub["unread"] = json!(1);
    sub["alert"] = json!(true);
    sub["ls"] = json!({"$date": T0 + 89_999});
    sub["_updatedAt"] = json!({"$date": T0 + 550_000});
    stream_sub(&s.mock, sub);
    wait_until("m090 the first unread, or a mark", || {
        let first = current(&room).first_unread_id;
        first.as_deref() == Some(mid(MAIN, 90).as_str()) || reads_of(&s.mock, MAIN) > 1
    });
    // Of the layout before the change, and of the one after it.
    report_as(&room, old, (70..75).map(|i| mid(MAIN, i)));
    report(&room, 110..120);
    no_more_reads(&s.mock, &room, MAIN, 1);
    new_message(&s, MAIN, "m-new", T0 + 600_000, T0 + 89_999);
    obs.wait_timeline("the new message", |t| row(t, "m-new").is_some());
    shown(&room, "m-new");
    no_more_reads(&s.mock, &room, MAIN, 1);
    assert_eq!(current(&room).reading, RoomReading::FirstUnread);
    report(&room, [90]);
    wait_reads(&s.mock, MAIN, 2);
}

/// The own mark's change never comes (nor a later one that would show it):
/// the next one is the "mark unread" made elsewhere, below what the mark
/// covered. The room waits for that row, also when a message comes. Seen to
/// catch: `follow_first` keeping `ReadState.ls_due` (no first unread, a mark
/// with the new message).
#[test]
fn marked_unread_elsewhere_waits_for_the_row_without_the_own_marks_change() {
    let s = setup_b("read-b-unread-lost-change");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 110..120);
    wait_reads(&s.mock, MAIN, 1);
    let old = current(&room).viewing;
    let mut sub = sub_event(MAIN);
    sub["unread"] = json!(1);
    sub["alert"] = json!(true);
    sub["ls"] = json!({"$date": T0 + 114_999});
    sub["_updatedAt"] = json!({"$date": T0 + 550_000});
    stream_sub(&s.mock, sub);
    let t = obs.wait_timeline("a new viewing", |t| t.viewing > old);
    assert_eq!(t.first_unread_id.as_deref(), Some(mid(MAIN, 115).as_str()));
    // The mark's answer may come after that.
    obs.wait_timeline("the wait", |t| t.reading == RoomReading::FirstUnread);
    report_as(&room, t.viewing, (116..120).map(|i| mid(MAIN, i)));
    new_message(&s, MAIN, "m-new", T0 + 600_000, T0 + 114_999);
    obs.wait_timeline("the new message", |t| row(t, "m-new").is_some());
    shown(&room, "m-new");
    no_more_reads(&s.mock, &room, MAIN, 1);
    assert_eq!(current(&room).reading, RoomReading::FirstUnread);
    report(&room, [115]);
    wait_reads(&s.mock, MAIN, 2);
}

/// Marked unread elsewhere from a row that is on screen here: its report
/// under the new number ends the wait, and the room is marked with the next
/// message, not before (the mark made elsewhere is not undone at once).
#[test]
fn marked_unread_elsewhere_from_a_row_on_screen() {
    let s = setup_b("read-b-unread-on-screen");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 110..120);
    wait_reads(&s.mock, MAIN, 1);
    own_mark_comes(&s, T0 + 119_500, T0 + 500_000);
    let old = current(&room).viewing;
    let mut sub = sub_event(MAIN);
    sub["unread"] = json!(1);
    sub["alert"] = json!(true);
    sub["ls"] = json!({"$date": T0 + 114_999});
    sub["_updatedAt"] = json!({"$date": T0 + 550_000});
    stream_sub(&s.mock, sub);
    // The mark's answer may come after the change.
    let t = obs.wait_timeline("a new viewing that waits", |t| {
        t.viewing > old && t.reading == RoomReading::FirstUnread
    });
    report_as(&room, t.viewing, (110..120).map(|i| mid(MAIN, i)));
    obs.wait_timeline("no wait", |t| t.reading == RoomReading::NotWaiting);
    no_more_reads(&s.mock, &room, MAIN, 1);
    new_message(&s, MAIN, "m-new", T0 + 600_000, T0 + 114_999);
    obs.wait_timeline("the new message", |t| row(t, "m-new").is_some());
    no_more_reads(&s.mock, &room, MAIN, 1);
    shown(&room, "m-new");
    wait_reads(&s.mock, MAIN, 2);
}

/// A second handle shown while the first is visible continues the viewing:
/// m119 and m090 before, m070 after, all through the first, bracket m080.
/// What the two show does not: m080 was on neither screen. Seen to catch: a
/// new viewing whenever any handle is shown, and one range for all handles.
#[test]
fn second_handle_shown_keeps_the_range() {
    let s = setup_forty("read-b-two-handles");
    let (first, _obs) = opened_forty(&s);
    report(&first, [119, 90]);
    no_more_reads(&s.mock, &first, MAIN, 0);
    let (second, _obs2) = opened(&s, MAIN);
    second.set_visible(true);
    no_more_reads(&s.mock, &second, MAIN, 0);
    report(&second, [70]);
    no_more_reads(&s.mock, &second, MAIN, 0);
    report(&first, [70]);
    wait_reads(&s.mock, MAIN, 1);
}

/// A jump on one of two visible handles (hidden and shown, as the guide
/// says): the rows it passed over were not on screen, though the room was
/// visible all along. Seen to catch: `Seen::forget` left out where a handle is
/// shown beside another.
#[test]
fn a_jump_beside_a_second_handle_counts_nothing_it_passed() {
    let s = setup_forty("read-b-two-jump");
    let (first, _obs) = opened_forty(&s);
    let (second, _obs2) = opened(&s, MAIN);
    second.set_visible(true);
    report(&first, 70..75);
    no_more_reads(&s.mock, &first, MAIN, 0);
    first.set_visible(false);
    first.set_visible(true);
    report(&first, 110..120);
    no_more_reads(&s.mock, &first, MAIN, 0);
    report(&first, [80]);
    wait_reads(&s.mock, MAIN, 1);
}

/// A message that came while the mark was in flight, which the server's
/// `ls` (updated before the answer) leaves unread, waits for its report
/// after the mark too. Seen to catch: see the report.
#[test]
fn message_left_unread_by_the_mark_waits_for_its_report() {
    let s = setup_b("read-b-again");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    let gate = Gate::new();
    *s.rooms.read_gate.lock().unwrap() = Some(gate.clone());
    shown(&room, mid(MAIN, 119));
    wait_reads(&s.mock, MAIN, 1);
    new_message(&s, MAIN, "m-again", T0 + 600_000, T0 + 118_000);
    obs.wait_timeline("the new message", |t| row(t, "m-again").is_some());
    let mut sub = sub_event(MAIN);
    sub["unread"] = json!(1);
    sub["alert"] = json!(true);
    sub["ls"] = json!({"$date": T0 + 119_000});
    sub["_updatedAt"] = json!({"$date": T0 + 700_000});
    stream_sub(&s.mock, sub);
    s.rec.wait_list("MAIN unread", |l| {
        l.sections
            .iter()
            .flat_map(|s| &s.rooms)
            .any(|r| r.rid == MAIN && r.indicator.marked)
    });
    gate.open();
    no_more_reads(&s.mock, &room, MAIN, 1);
    shown(&room, "m-again");
    wait_reads(&s.mock, MAIN, 2);
}

/// The rule never set (the config's default, rule B) when the room is
/// opened; switched to rule A, the waiting room is marked. Seen to catch:
/// the rule not recorded at the first open (the switch then did nothing).
#[test]
fn default_rule_switched_to_a_marks_the_open_room() {
    let mock = MockRc::start();
    let _rooms = RoomsMock::install(&mock);
    let (rk, account, _dirs) = account_on(&mock, "read-b-default");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    assert!(!rk.mark_read_on_open());
    let obs = RoomRec::new();
    let room = open(&account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    room.set_visible(true);
    no_more_reads(&mock, &room, MAIN, 0);
    rk.set_mark_read_on_open(true);
    wait_reads(&mock, MAIN, 1);
}

/// A room unread only by its alert (the server counts mentions only)
/// waits for its first unread like any other. Seen to catch: no wait for
/// an alert-only room.
#[test]
fn alert_only_room_waits_for_its_first_unread() {
    let s = setup_b("read-b-alert");
    let mut sub = sub_event(MAIN);
    sub["unread"] = json!(0);
    sub["alert"] = json!(true);
    sub["_updatedAt"] = json!({"$date": T0 + 400_000});
    stream_sub(&s.mock, sub);
    s.rec.wait_list("MAIN alert only", |l| {
        l.sections
            .iter()
            .flat_map(|s| &s.rooms)
            .any(|r| r.rid == MAIN && r.indicator.marked)
    });
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    no_more_reads(&s.mock, &room, MAIN, 0);
    shown(&room, mid(MAIN, 119));
    wait_reads(&s.mock, MAIN, 1);
}

/// The only unread message is one the timeline never shows (a command):
/// nothing can be reported, so the room is marked as under rule A instead
/// of staying unread for good. Seen to catch: the wait without the
/// timeline's shown filter.
#[test]
fn hidden_only_unread_does_not_keep_the_room_unread() {
    let s = setup_b("read-b-hidden");
    let mut sub = sub_event(SYS);
    sub["unread"] = json!(1);
    sub["alert"] = json!(true);
    sub["ls"] = json!({"$date": T0 + 3_000});
    sub["_updatedAt"] = json!({"$date": T0 + 400_000});
    stream_sub(&s.mock, sub);
    s.rec.wait_list("SYS unread", |l| {
        l.sections
            .iter()
            .flat_map(|s| &s.rooms)
            .any(|r| r.rid == SYS && r.indicator.marked)
    });
    let (room, _obs) = opened(&s, SYS);
    room.set_visible(true);
    wait_reads(&s.mock, SYS, 1);
}

/// The only unread message has an id longer than 255 bytes: the timeline
/// does not show it, so nothing can report it, and the room is marked as
/// for a hidden system message (above). With an id of 255 bytes it is a row
/// and the room waits for its report; a report with the long id is an
/// unknown row.
#[test]
fn unread_message_with_an_overlong_id_does_not_keep_the_room_unread() {
    for len in [256, 255] {
        let s = setup_b(&format!("read-b-long-id-{len}"));
        let id = "i".repeat(len);
        for (_, m) in s
            .rooms
            .history
            .lock()
            .unwrap()
            .get_mut(OTHER)
            .unwrap()
            .iter_mut()
        {
            m["_id"] = json!(id);
        }
        let obs = RoomRec::new();
        let room = open(&s.account, OTHER, &obs).unwrap();
        obs.wait_timeline("the first page", |t| {
            t.first_page_loaded && !t.loading_before
        });
        let rows: Vec<String> = room.snapshot().rows.into_iter().map(|r| r.id).collect();
        room.set_visible(true);
        if len > 255 {
            assert!(rows.is_empty(), "{}", rows.len());
            wait_reads(&s.mock, OTHER, 1);
        } else {
            assert_eq!(rows, std::slice::from_ref(&id));
            shown(&room, "i".repeat(4 << 20));
            no_more_reads(&s.mock, &room, OTHER, 0);
            shown(&room, id);
            wait_reads(&s.mock, OTHER, 1);
        }
    }
}

/// Two handles of one room, one visible: a report through the hidden one
/// is not counted, one through the visible one is. Seen to catch: the
/// report counted when any handle of the room is visible.
#[test]
fn only_a_visible_handles_report_counts() {
    let s = setup_b("read-b-two-handles");
    let (other, _obs) = opened(&s, MAIN);
    let (hidden, _obs2) = opened(&s, MAIN);
    other.set_visible(true);
    shown(&hidden, mid(MAIN, 119));
    no_more_reads(&s.mock, &other, MAIN, 0);
    shown(&other, mid(MAIN, 119));
    wait_reads(&s.mock, MAIN, 1);
}

/// `MAIN` unread and without a last seen time, under rule B.
fn setup_no_ls(name: &str) -> Setup {
    let s = setup_b(name);
    let mut sub = sub_event(MAIN);
    sub.as_object_mut().unwrap().remove("ls");
    sub["unread"] = json!(2);
    sub["alert"] = json!(true);
    sub["_updatedAt"] = json!({"$date": T0 + 400_000});
    stream_sub(&s.mock, sub);
    s.rec.wait_list("MAIN unread", |l| {
        l.sections
            .iter()
            .flat_map(|s| &s.rooms)
            .any(|r| r.rid == MAIN && r.indicator.marked)
    });
    s
}

/// `MAIN` of [`setup_no_ls`] opened while its first page fails, then shown.
fn shown_without_a_page(s: &Setup) -> (Arc<Room>, Arc<RoomRec>) {
    s.rooms.history_fail.store(1, Ordering::SeqCst);
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    let t = obs.wait_timeline("the failed first page", |t| {
        t.history_error.is_some() && !t.loading_before
    });
    assert!(!t.first_page_loaded);
    room.set_visible(true);
    no_more_reads(&s.mock, &room, MAIN, 0);
    assert_eq!(room.snapshot().reading, RoomReading::OlderMessages);
    (room, obs)
}

/// A room without a last seen time (nobody of this account read it yet,
/// such as a group someone else just made) is marked on show, as on the
/// desktop. Seen to catch: a wait without `ls`.
#[test]
fn room_without_last_seen_time_is_marked_on_show() {
    let s = setup_no_ls("read-b-no-ls");
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    wait_reads(&s.mock, MAIN, 1);
}

/// A room without a last seen time whose first page failed while the account
/// is connected is not marked: no message of it was on screen. Another
/// change of the subscription and a live message do not mark it either; the
/// page asked for again does, once. Seen red: marked when shown.
#[test]
fn a_room_never_read_waits_for_its_failed_first_page() {
    let s = setup_no_ls("read-b-no-ls-failed");
    let (room, obs) = shown_without_a_page(&s);
    push_message(&s.mock, live_message(MAIN, "m-new", T0 + 600_000, "new"));
    let mut sub = sub_event(MAIN);
    sub.as_object_mut().unwrap().remove("ls");
    sub["unread"] = json!(3);
    sub["alert"] = json!(true);
    sub["_updatedAt"] = json!({"$date": T0 + 600_001});
    stream_sub(&s.mock, sub);
    obs.wait_timeline("the live message", |t| row(t, "m-new").is_some());
    no_more_reads(&s.mock, &room, MAIN, 0);
    assert_eq!(older(&room), Ok(true));
    wait_reads(&s.mock, MAIN, 1);
    assert!(room.snapshot().first_page_loaded);
    no_more_reads(&s.mock, &room, MAIN, 1);
}

/// The same, with the page brought by a reconnect and no action of the host.
/// Seen red: marked when shown.
#[test]
fn a_room_never_read_is_marked_after_a_reconnect_brought_its_page() {
    let s = setup_no_ls("read-b-no-ls-reconnect");
    let (room, obs) = shown_without_a_page(&s);
    s.account.reconnect();
    obs.wait_timeline("the first page", |t| t.first_page_loaded);
    wait_reads(&s.mock, MAIN, 1);
    no_more_reads(&s.mock, &room, MAIN, 1);
}

/// The same with a page that is only slow: nothing until it is in, then the
/// mark, also when the page is empty (no message of it asks for the mark).
/// Seen red: marked when shown; and, waiting for the page, never marked
/// without `first_page_in`.
#[test]
fn a_room_never_read_waits_for_its_slow_first_page() {
    let s = setup_no_ls("read-b-no-ls-slow");
    s.rooms
        .history
        .lock()
        .unwrap()
        .get_mut(MAIN)
        .unwrap()
        .clear();
    let gate = Gate::new();
    *s.rooms.history_gate.lock().unwrap() = Some(gate.clone());
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    room.set_visible(true);
    no_more_reads(&s.mock, &room, MAIN, 0);
    gate.open();
    obs.wait_timeline("the first page", |t| t.first_page_loaded);
    wait_reads(&s.mock, MAIN, 1);
    no_more_reads(&s.mock, &room, MAIN, 1);
}

/// Under rule A a report only records what was seen: after a failed
/// automatic mark it sends nothing (rule A retries at the next change or
/// reconnect). Seen to catch: `message_shown` marking under rule A.
#[test]
fn report_under_rule_a_marks_nothing() {
    let logs = logs();
    let s = setup("read-a-report");
    let sid = s.account.server_id();
    assert!(s.rk.mark_read_on_open());
    let (room, _obs) = opened(&s, MAIN);
    s.rooms.read_fail.store(1, Ordering::SeqCst);
    room.set_visible(true);
    wait_reads(&s.mock, MAIN, 1);
    // The failed mark is settled before the report.
    wait_log(&logs, &sid, "subscriptions.read failed");
    shown(&room, mid(MAIN, 119));
    no_more_reads(&s.mock, &room, MAIN, 1);
}

/// Under rule B a change of the room list's settings (the same
/// `PrefsChanged` path as the reading rule) marks nothing. Seen to catch:
/// `prefs_changed` marking whatever the rule.
#[test]
fn room_list_prefs_change_marks_nothing_under_rule_b() {
    let s = setup_b("read-b-list-prefs");
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    no_more_reads(&s.mock, &room, MAIN, 0);
    let mut prefs = s.rk.room_list_prefs();
    prefs.unread_on_top = !prefs.unread_on_top;
    s.rk.set_room_list_prefs(prefs);
    no_more_reads(&s.mock, &room, MAIN, 0);
}

/// While the mark of the first unread is in flight, a new message is
/// reported (the mark is to run again), another one arrives that is not,
/// and the server's `ls` moves past the reported one (read elsewhere):
/// when the first mark answers, the second does not go out until the
/// newest message is reported too. Seen to catch: the mark's `again` path
/// not asking the wait (`marked_read`).
#[test]
fn mark_again_waits_for_a_message_not_reported() {
    let s = setup_b("read-b-again-unreported");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    let gate = Gate::new();
    *s.rooms.read_gate.lock().unwrap() = Some(gate.clone());
    shown(&room, mid(MAIN, 119));
    wait_reads(&s.mock, MAIN, 1);
    new_message(&s, MAIN, "m-seen", T0 + 600_000, T0 + 118_000);
    obs.wait_timeline("the seen message", |t| row(t, "m-seen").is_some());
    shown(&room, "m-seen");
    new_message(&s, MAIN, "m-unseen", T0 + 610_000, T0 + 118_000);
    obs.wait_timeline("the unseen message", |t| row(t, "m-unseen").is_some());
    let mut sub = sub_event(MAIN);
    sub["unread"] = json!(7);
    sub["alert"] = json!(true);
    sub["ls"] = json!({"$date": T0 + 605_000});
    sub["_updatedAt"] = json!({"$date": T0 + 700_000});
    stream_sub(&s.mock, sub);
    s.rec.wait_list("MAIN read up to the seen message", |l| {
        l.sections
            .iter()
            .flat_map(|s| &s.rooms)
            .any(|r| r.rid == MAIN && r.indicator.count == 7)
    });
    gate.open();
    no_more_reads(&s.mock, &room, MAIN, 1);
    shown(&room, "m-unseen");
    wait_reads(&s.mock, MAIN, 2);
}

/// Whether `MAIN`'s row in the room list is a favourite: the tests below
/// set the flag in a subscription change to see that it was applied.
fn main_is_favorite(l: &rustket_ffi::RoomListSnapshot) -> bool {
    l.sections
        .iter()
        .flat_map(|s| &s.rooms)
        .any(|r| r.rid == MAIN && r.favorite)
}

/// The first unread m080 was seen and the room marked read; hidden, it is
/// marked unread elsewhere from m080 again and a new message comes. Shown
/// again, the bottom rows do not mark it; scrolling up to m080 does. Seen
/// to catch: the first unread noted as seen kept after the server's `ls`
/// reached it (the room was marked on show).
#[test]
fn marked_unread_again_from_the_seen_first_unread_waits() {
    let s = setup_forty("read-b-unread-again");
    let (room, obs) = opened_forty(&s);
    report(&room, (80..120).rev());
    wait_reads(&s.mock, MAIN, 1);
    read_upto(&s.mock, MAIN, T0 + 119_500, T0 + 500_000);
    s.rec.wait_list("MAIN read", |l| {
        l.sections
            .iter()
            .flat_map(|s| &s.rooms)
            .any(|r| r.rid == MAIN && !r.indicator.marked)
    });
    room.set_visible(false);
    let mut sub = sub_event(MAIN);
    sub["unread"] = json!(40);
    sub["alert"] = json!(true);
    sub["ls"] = json!({"$date": T0 + 79_999});
    sub["_updatedAt"] = json!({"$date": T0 + 550_000});
    stream_sub(&s.mock, sub);
    s.rec.wait_list("MAIN unread", |l| {
        l.sections
            .iter()
            .flat_map(|s| &s.rooms)
            .any(|r| r.rid == MAIN && r.indicator.marked)
    });
    new_message(&s, MAIN, "m-new", T0 + 600_000, T0 + 79_999);
    obs.wait_timeline("the new message", |t| row(t, "m-new").is_some());
    room.set_visible(true);
    no_more_reads(&s.mock, &room, MAIN, 1);
    report(&room, 108..120);
    shown(&room, "m-new");
    no_more_reads(&s.mock, &room, MAIN, 1);
    report(&room, (80..108).rev());
    wait_reads(&s.mock, MAIN, 2);
}

/// The end of a resync keeps the range: m090, reported after a reconnect
/// while its resync runs, and m070, reported after the resync, bracket the
/// first unread m080. Seen to catch: the range started over at the end of
/// every sync (`on_reconnect` restarting from `Resynced`).
#[test]
fn resync_end_keeps_the_range() {
    let s = setup_forty("read-b-resync-end");
    let (room, _obs) = opened_forty(&s);
    report(&room, [119]);
    no_more_reads(&s.mock, &room, MAIN, 0);
    let gate = Gate::new();
    let mut sub = subscription(MAIN);
    sub["unread"] = json!(40);
    sub["alert"] = json!(true);
    sub["ls"] = json!(iso(T0 + 79_500));
    sub["f"] = json!(true);
    sub["_updatedAt"] = json!(iso(T0 + 900_000));
    s.mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(
            200,
            json!({"update": subscriptions_with(sub), "remove": [], "success": true}),
        )
        .held(&gate),
    );
    let before = deltas(&s.mock);
    // Without a suspension: every live session reconnects.
    s.rk.resume();
    wait_until("the resync after the reconnect", || {
        deltas(&s.mock) > before
    });
    report(&room, [90]);
    no_more_reads(&s.mock, &room, MAIN, 0);
    gate.open();
    s.rec.wait_list("the resync applied", main_is_favorite);
    report(&room, [70]);
    wait_reads(&s.mock, MAIN, 1);
}

/// The first mark (m119) answers while m-race, reported meanwhile, makes a
/// second one go out; the server's `ls` reaches what the first covered but
/// not m-race, and the second fails. Then the room is marked unread
/// elsewhere from m110: the first unread is m110 (measured from `ls`), so
/// the room waits for its row. Seen to catch: the failed mark restoring
/// what the first one covered although `ls` had reached it (the first
/// unread then measured from m119 is m-race, within the range: marked at
/// once).
#[test]
fn failed_mark_after_ls_moved_waits_for_the_divider_row() {
    let logs = logs();
    let s = setup_b("read-b-restore-due");
    let sid = s.account.server_id();
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    let first = Gate::new();
    *s.rooms.read_gate.lock().unwrap() = Some(first.clone());
    shown(&room, mid(MAIN, 119));
    wait_reads(&s.mock, MAIN, 1);
    new_message(&s, MAIN, "m-race", T0 + 600_000, T0 + 118_000);
    obs.wait_timeline("the new message", |t| row(t, "m-race").is_some());
    shown(&room, "m-race");
    no_more_reads(&s.mock, &room, MAIN, 1);
    let second = Gate::new();
    *s.rooms.read_gate.lock().unwrap() = Some(second.clone());
    s.rooms.read_fail.store(1, Ordering::SeqCst);
    first.open();
    wait_reads(&s.mock, MAIN, 2);
    let mut sub = sub_event(MAIN);
    sub["unread"] = json!(1);
    sub["alert"] = json!(true);
    sub["ls"] = json!({"$date": T0 + 119_500});
    sub["f"] = json!(true);
    sub["_updatedAt"] = json!({"$date": T0 + 650_000});
    stream_sub(&s.mock, sub);
    s.rec.wait_list("the server's ls", main_is_favorite);
    second.open();
    wait_log(&logs, &sid, "subscriptions.read failed");
    let mut sub = sub_event(MAIN);
    sub["unread"] = json!(10);
    sub["alert"] = json!(true);
    sub["ls"] = json!({"$date": T0 + 109_999});
    sub["f"] = json!(true);
    sub["_updatedAt"] = json!({"$date": T0 + 700_000});
    stream_sub(&s.mock, sub);
    s.rec.wait_list("MAIN marked unread", |l| {
        l.sections
            .iter()
            .flat_map(|s| &s.rooms)
            .any(|r| r.rid == MAIN && r.indicator.count == 10)
    });
    no_more_reads(&s.mock, &room, MAIN, 2);
    report(&room, 110..119);
    wait_reads(&s.mock, MAIN, 3);
}

/// While the mark of m119 is in flight, m-race arrives and is reported: the
/// report notes it as seen (the mark only runs again after the answer). The
/// app is suspended (a new viewing) before the mark answers; the room is
/// marked again without a new report. Seen to catch: the first unread
/// noted as seen only when a mark goes out, not at the report.
#[test]
fn report_during_a_mark_stays_seen_across_a_suspension() {
    let s = setup_b("read-b-report-in-flight");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    let gate = Gate::new();
    *s.rooms.read_gate.lock().unwrap() = Some(gate.clone());
    shown(&room, mid(MAIN, 119));
    wait_reads(&s.mock, MAIN, 1);
    new_message(&s, MAIN, "m-race", T0 + 600_000, T0 + 118_000);
    obs.wait_timeline("the new message", |t| row(t, "m-race").is_some());
    shown(&room, "m-race");
    no_more_reads(&s.mock, &room, MAIN, 1);
    let r = s.rk.clone();
    call("suspend", async move { r.suspend().await }).unwrap();
    gate.open();
    s.rk.resume();
    wait_reads(&s.mock, MAIN, 2);
}

/// `MAIN` read up to m119 (`ls` just after it) under rule B, also in what a
/// resync fetches unless a test routes it again.
fn setup_read(name: &str) -> Setup {
    let s = setup_with(name, |m| {
        let mut sub = subscription(MAIN);
        sub["unread"] = json!(0);
        sub["alert"] = json!(false);
        sub["ls"] = json!(iso(T0 + 119_500));
        m.route(
            "GET",
            "/api/v1/subscriptions.get",
            Reply::json(
                200,
                json!({"update": subscriptions_with(sub), "remove": [], "success": true}),
            ),
        );
    });
    s.rk.set_mark_read_on_open(false);
    s.rooms.answer_syncs(&s.mock);
    s
}

/// The delta of the resync after a reconnect, held at the returned gate:
/// `MAIN` became alert while the session was down (a plain channel
/// message under the default `Unread_Count`; once the subscription is
/// alert, the server streams no subscription change for the next one).
fn alert_delta_held(mock: &MockRc) -> Gate {
    let gate = Gate::new();
    let mut sub = subscription(MAIN);
    sub["unread"] = json!(0);
    sub["alert"] = json!(true);
    sub["ls"] = json!(iso(T0 + 119_500));
    sub["_updatedAt"] = json!(iso(T0 + 900_000));
    mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(
            200,
            json!({"update": subscriptions_with(sub), "remove": [], "success": true}),
        )
        .held(&gate),
    );
    gate
}

/// Forty messages from bob that came while the session was down, after
/// m119 and before m-live.
fn gap() -> Vec<Value> {
    (0..40)
        .map(|i| {
            message(
                MAIN,
                &format!("g{i:03}"),
                T0 + 200_000 + i * 1000,
                (BOB, "bob"),
                "gap",
            )
        })
        .collect()
}

fn main_marked(l: &rustket_ffi::RoomListSnapshot) -> bool {
    l.sections
        .iter()
        .flat_map(|s| &s.rooms)
        .any(|r| r.rid == MAIN && r.indicator.marked)
}

/// A channel read up to m119 reconnects; forty messages (g000 to g039) came
/// while it was down, and the room is not unread here until the resync
/// says so. While the resync runs, m-live streams in and the host reports
/// m110 to m119 and m-live; the resync then fills g000 to g039 in between.
/// The first unread g000 was never on screen: nothing is marked until the
/// gap's rows are reported. Seen to catch: the range kept across a resync
/// that filled in messages within it (no `rooms::sync_filled`, or
/// `Seen::filled` doing nothing: two reads after the resync).
#[test]
fn resync_that_fills_a_gap_inside_the_range_restarts_it() {
    let s = setup_read("read-b-resync-gap");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    let gate = alert_delta_held(&s.mock);
    s.mock.route(
        "GET",
        "/api/v1/chat.syncMessages",
        Reply::json(
            200,
            json!({"result": {"updated": gap(), "deleted": []}, "success": true}),
        ),
    );
    let before = deltas(&s.mock);
    // Without a suspension: every live session reconnects.
    s.rk.resume();
    wait_until("the resync after the reconnect", || {
        deltas(&s.mock) > before
    });
    push_message(&s.mock, live_message(MAIN, "m-live", T0 + 300_000, "live"));
    obs.wait_timeline("the live message", |t| row(t, "m-live").is_some());
    report(&room, 110..120);
    shown(&room, "m-live");
    no_more_reads(&s.mock, &room, MAIN, 0);
    gate.open();
    obs.wait_timeline("the gap filled", |t| row(t, "g000").is_some());
    s.rec.wait_list("MAIN alert", main_marked);
    no_more_reads(&s.mock, &room, MAIN, 0);
    for i in (0..40).rev() {
        shown(&room, format!("g{i:03}"));
    }
    wait_reads(&s.mock, MAIN, 1);
}

/// [`setup_read`]'s room reconnected with a resync that fills [`gap`] below
/// m-live, which came before it: the viewing of the layout before the
/// resync (it shows `last` rows of the history and m-live), and the
/// snapshot with the gap. `reported`: that layout's rows were reported
/// before the resync too.
fn layout_before_a_gap(
    s: &Setup,
    room: &Arc<Room>,
    obs: &RoomRec,
    live: Value,
    reported: bool,
) -> (u64, TimelineSnapshot) {
    let gate = alert_delta_held(&s.mock);
    s.mock.route(
        "GET",
        "/api/v1/chat.syncMessages",
        Reply::json(
            200,
            json!({"result": {"updated": gap(), "deleted": []}, "success": true}),
        ),
    );
    let before = deltas(&s.mock);
    // Without a suspension: every live session reconnects.
    s.rk.resume();
    wait_until("the resync after the reconnect", || {
        deltas(&s.mock) > before
    });
    push_message(&s.mock, live);
    obs.wait_timeline("the live message", |t| row(t, "m-live").is_some());
    let old = current(room).viewing;
    if reported {
        report_as(room, old, last_rows());
    }
    no_more_reads(&s.mock, room, MAIN, 0);
    gate.open();
    let t = obs.wait_timeline("the gap filled, a new viewing", |t| {
        row(t, "g000").is_some() && t.viewing > old
    });
    s.rec.wait_list("MAIN alert", main_marked);
    (old, t)
}

/// The rows on screen before the gap: m115 to m119 and m-live.
fn last_rows() -> impl Iterator<Item = String> {
    (115..120).map(|i| mid(MAIN, i)).chain(["m-live".into()])
}

/// Reports rows as a host does that laid them out from a snapshot with
/// `viewing`, whatever came since.
fn report_as(room: &Room, viewing: u64, ids: impl IntoIterator<Item = String>) {
    for id in ids {
        room.message_shown(id, viewing);
    }
}

/// The host still shows the layout of before the resync (m115 to m119 and
/// m-live side by side) when it learns that the account caught up, and
/// reports it: forty messages lie between those rows by now, none was on
/// screen. Nothing is marked, whether that layout was reported before too
/// or not; the reports of the new viewing count. Seen to catch:
/// `message_shown` without the check of `viewing` (one mark in both cases),
/// and the number not growing for rows filled in where nothing was reported
/// (no new viewing in the second).
#[test]
fn a_layout_from_before_the_resync_marks_nothing() {
    for (name, reported) in [("read-b-old-a", true), ("read-b-old-b", false)] {
        let s = setup_read(name);
        let (room, obs) = opened(&s, MAIN);
        room.set_visible(true);
        let live = live_message(MAIN, "m-live", T0 + 300_000, "live");
        let (old, t) = layout_before_a_gap(&s, &room, &obs, live, reported);
        report_as(&room, old, last_rows());
        no_more_reads(&s.mock, &room, MAIN, 0);
        // The new layout: at the end, then scrolled up over the gap.
        report_as(&room, t.viewing, (35..40).map(|i| format!("g{i:03}")));
        report_as(&room, t.viewing, ["m-live".into()]);
        no_more_reads(&s.mock, &room, MAIN, 0);
        report_as(&room, t.viewing, (0..35).rev().map(|i| format!("g{i:03}")));
        wait_reads(&s.mock, MAIN, 1);
    }
}

/// The same where m-live is the user's own message (sent from another
/// device) in a room that was read: nothing is unread before the gap, so
/// nothing but the number tells the old layout's reports from the new
/// ones. Seen to catch: see above.
#[test]
fn a_layout_with_an_own_message_from_before_the_resync_marks_nothing() {
    for (name, reported) in [("read-b-own-a", true), ("read-b-own-b", false)] {
        let s = setup_read(name);
        let (room, obs) = opened(&s, MAIN);
        room.set_visible(true);
        let mut live = live_message(MAIN, "m-live", T0 + 300_000, "own");
        live["u"] = json!({"_id": UID, "username": "alice"});
        let (old, t) = layout_before_a_gap(&s, &room, &obs, live, reported);
        report_as(&room, old, last_rows());
        no_more_reads(&s.mock, &room, MAIN, 0);
        report_as(&room, t.viewing, ["g000".into()]);
        wait_reads(&s.mock, MAIN, 1);
    }
}

/// A list at its end in a room that was read, forty messages missed and
/// nothing live before the resync. The rows on screen of the new viewing
/// (m110 to m119) are reported after the resync was applied, then the list
/// follows its end to g030 to g039. g000 was never on screen: nothing is
/// marked, after a reconnect as after a resume. Seen to catch: the number not
/// growing with the first unread (`rooms::follow_first` without
/// `next_viewing`: one mark in both cases).
#[test]
fn the_first_reports_of_a_viewing_may_come_after_its_resync() {
    for (name, suspended) in [("read-b-late-a", false), ("read-b-late-b", true)] {
        let s = setup_read(name);
        let (room, obs) = opened(&s, MAIN);
        room.set_visible(true);
        report(&room, 110..120);
        no_more_reads(&s.mock, &room, MAIN, 0);
        let gate = alert_delta_held(&s.mock);
        s.mock.route(
            "GET",
            "/api/v1/chat.syncMessages",
            Reply::json(
                200,
                json!({"result": {"updated": gap(), "deleted": []}, "success": true}),
            ),
        );
        let old = current(&room).viewing;
        let before = deltas(&s.mock);
        if suspended {
            room.set_visible(false);
            let rk = s.rk.clone();
            call("suspend", async move { rk.suspend().await }).unwrap();
        }
        // Without a suspension: every live session reconnects.
        s.rk.resume();
        room.set_visible(true);
        wait_until("the resync", || deltas(&s.mock) > before);
        let laid = current(&room);
        assert!(laid.viewing > old);
        assert!(row(&laid, "g000").is_none());
        gate.open();
        let t = obs.wait_timeline("the gap filled", |t| row(t, "g039").is_some());
        assert!(
            t.viewing > laid.viewing,
            "the gap came under the old number"
        );
        s.rec.wait_list("MAIN alert", main_marked);
        report_as(&room, laid.viewing, (110..120).map(|i| mid(MAIN, i)));
        let end = || (30..40).map(|i| format!("g{i:03}"));
        report_as(&room, current(&room).viewing, end());
        no_more_reads(&s.mock, &room, MAIN, 0);
        report_as(&room, current(&room).viewing, ["g000".into()]);
        wait_reads(&s.mock, MAIN, 1);
    }
}

/// The same without a resync: fifteen messages come live between a layout
/// and its reports, whether some of its rows were reported before or none.
/// Seen to catch: see above.
#[test]
fn a_live_burst_before_the_reports_of_a_layout_marks_nothing() {
    for (name, reported) in [("read-b-burst-a", false), ("read-b-burst-b", true)] {
        let s = setup_read(name);
        let (room, obs) = opened(&s, MAIN);
        room.set_visible(true);
        let laid = current(&room);
        if reported {
            report_as(&room, laid.viewing, (115..120).map(|i| mid(MAIN, i)));
        }
        for i in 0..15 {
            let at = T0 + 200_000 + i * 1000;
            push_message(
                &s.mock,
                live_message(MAIN, &format!("b{i:03}"), at, "burst"),
            );
        }
        stream_sub(&s.mock, alert_sub(T0 + 900_000));
        obs.wait_timeline("the burst", |t| row(t, "b014").is_some());
        s.rec.wait_list("MAIN alert", main_marked);
        report_as(&room, laid.viewing, (110..120).map(|i| mid(MAIN, i)));
        let t = current(&room);
        report_as(&room, t.viewing, (5..15).map(|i| format!("b{i:03}")));
        no_more_reads(&s.mock, &room, MAIN, 0);
        report_as(&room, current(&room).viewing, ["b000".into()]);
        wait_reads(&s.mock, MAIN, 1);
    }
}

/// A message the server sent late takes its place above one that is on screen
/// already (the server holds one with a link back until it has the preview).
/// The rows on both sides of it were reported without it, or are reported
/// from a layout without it: it waits for its own report. The later message
/// is the user's own, so nothing marked the room meanwhile. Seen to catch: the
/// range kept (`Seen::filled` left out of `rooms::follow_first`) in the first
/// case, the number not growing in the second.
#[test]
fn a_message_sent_late_waits_for_its_own_report() {
    for (name, reported) in [("read-b-sent-late-a", true), ("read-b-sent-late-b", false)] {
        let s = setup_read(name);
        let (room, obs) = opened(&s, MAIN);
        room.set_visible(true);
        let mut own = live_message(MAIN, "m-own", T0 + 300_000, "own");
        own["u"] = json!({"_id": UID, "username": "alice"});
        push_message(&s.mock, own);
        let laid = obs.wait_timeline("the own message", |t| row(t, "m-own").is_some());
        let rows = || [mid(MAIN, 118), mid(MAIN, 119), "m-own".into()];
        if reported {
            report_as(&room, laid.viewing, rows());
        }
        push_message(&s.mock, live_message(MAIN, "late", T0 + 200_000, "late"));
        stream_sub(&s.mock, alert_sub(T0 + 900_000));
        obs.wait_timeline("the late message", |t| row(t, "late").is_some());
        s.rec.wait_list("MAIN alert", main_marked);
        report_as(&room, laid.viewing, rows());
        no_more_reads(&s.mock, &room, MAIN, 0);
        report_as(&room, current(&room).viewing, ["late".into()]);
        wait_reads(&s.mock, MAIN, 1);
    }
}

/// An older page that brings the first unread keeps the number: its reports
/// on their way still count, together with those made before the page. Seen to
/// catch: a new number for every other first unread.
#[test]
fn a_page_with_the_first_unread_keeps_the_viewing() {
    let s = setup_with("read-b-page-number", |m| {
        let mut sub = subscription(MAIN);
        sub["unread"] = json!(70);
        sub["alert"] = json!(true);
        sub["ls"] = json!(iso(T0 + 49_500));
        m.route(
            "GET",
            "/api/v1/subscriptions.get",
            Reply::json(
                200,
                json!({"update": subscriptions_with(sub), "remove": [], "success": true}),
            ),
        );
    });
    s.rk.set_mark_read_on_open(false);
    s.rooms.answer_syncs(&s.mock);
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    let laid = current(&room);
    let r = room.clone();
    call("load_older", async move { r.load_older().await }).unwrap();
    let t = obs.wait_timeline("the older page", |t| row(t, &mid(MAIN, 50)).is_some());
    assert_eq!(t.viewing, laid.viewing);
    report_as(&room, laid.viewing, [mid(MAIN, 75)]);
    no_more_reads(&s.mock, &room, MAIN, 0);
    report_as(&room, t.viewing, [mid(MAIN, 49)]);
    wait_reads(&s.mock, MAIN, 1);
}

/// A viewing the facade never gave counts nothing: the placeholder's 0, a
/// number ahead of the room's, another room's. Seen to catch: only older
/// numbers refused.
#[test]
fn an_unknown_viewing_counts_nothing() {
    let s = setup_b("read-b-unknown-viewing");
    let (room, _obs) = opened(&s, MAIN);
    let (other, _obs2) = opened(&s, QUIET);
    room.set_visible(true);
    other.set_visible(true);
    let now = current(&room).viewing;
    let elsewhere = current(&other).viewing;
    assert_ne!(now, elsewhere, "two rooms share a number");
    for viewing in [0, now - 1, now + 1, elsewhere, u64::MAX] {
        report_as(&room, viewing, [mid(MAIN, 119)]);
    }
    no_more_reads(&s.mock, &room, MAIN, 0);
    report_as(&room, now, [mid(MAIN, 119)]);
    wait_reads(&s.mock, MAIN, 1);
}

/// A visible room, unread, some of its unread rows reported, reconnects.
/// The host does what the snapshots tell it and nothing else: the resync
/// that missed nothing still brings one with another `viewing`, and the
/// rows on screen reported again mark the room; the ones reported before
/// count no more. Seen to catch: the number not grown by a reconnect, and
/// grown without a snapshot (`Key.viewing` left out: no snapshot comes).
#[test]
fn a_reconnect_that_missed_nothing_asks_for_the_rows_again() {
    let s = setup_forty("read-b-reconnect-same");
    let (room, obs) = opened_forty(&s);
    let old = current(&room).viewing;
    report(&room, [119]);
    no_more_reads(&s.mock, &room, MAIN, 0);
    // Without a suspension: every live session reconnects.
    s.rk.resume();
    let t = obs.wait_timeline("the new viewing", |t| t.viewing > old);
    // The number alone brackets nothing with m119's report of before.
    report_as(&room, t.viewing, [mid(MAIN, 70)]);
    no_more_reads(&s.mock, &room, MAIN, 0);
    report_as(&room, current(&room).viewing, [mid(MAIN, 80)]);
    wait_reads(&s.mock, MAIN, 1);
}

/// One message was missed: on screen with the rows around it, the new
/// viewing's reports mark the room; off the screen nothing does before its
/// own report. Seen to catch: see above.
#[test]
fn a_reconnect_that_missed_one_message_waits_for_it() {
    for (name, on_screen) in [("read-b-missed-a", true), ("read-b-missed-b", false)] {
        let s = setup_read(name);
        let (room, obs) = opened(&s, MAIN);
        room.set_visible(true);
        report(&room, 110..120);
        no_more_reads(&s.mock, &room, MAIN, 0);
        alert_delta_held(&s.mock).open();
        let missed = message(MAIN, "missed", T0 + 200_000, (BOB, "bob"), "missed");
        s.mock.route(
            "GET",
            "/api/v1/chat.syncMessages",
            Reply::json(
                200,
                json!({"result": {"updated": [missed], "deleted": []}, "success": true}),
            ),
        );
        let old = current(&room).viewing;
        // Without a suspension: every live session reconnects.
        s.rk.resume();
        let t = obs.wait_timeline("the missed message", |t| {
            row(t, "missed").is_some() && t.viewing > old
        });
        s.rec.wait_list("MAIN alert", main_marked);
        report_as(&room, t.viewing, (110..120).map(|i| mid(MAIN, i)));
        no_more_reads(&s.mock, &room, MAIN, 0);
        if !on_screen {
            // Hidden and shown: another viewing again.
            room.set_visible(false);
            room.set_visible(true);
            let t = obs.wait_timeline("the next viewing", |n| n.viewing > t.viewing);
            report_as(&room, t.viewing, [mid(MAIN, 119)]);
            no_more_reads(&s.mock, &room, MAIN, 0);
        }
        report_as(&room, current(&room).viewing, ["missed".into()]);
        wait_reads(&s.mock, MAIN, 1);
    }
}

/// `MAIN` of [`setup_forty`] (m080 is the first unread, never reported)
/// reconnects; [`gap`] was missed. What the reconnect's resync brings is held
/// at the gate.
fn gap_above_an_older_first_unread(s: &Setup) -> Gate {
    let gate = Gate::new();
    let mut sub = subscription(MAIN);
    sub["unread"] = json!(80);
    sub["alert"] = json!(true);
    sub["ls"] = json!(iso(T0 + 79_500));
    sub["_updatedAt"] = json!(iso(T0 + 900_000));
    s.mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(
            200,
            json!({"update": subscriptions_with(sub), "remove": [], "success": true}),
        )
        .held(&gate),
    );
    s.mock.route(
        "GET",
        "/api/v1/chat.syncMessages",
        Reply::json(
            200,
            json!({"result": {"updated": gap(), "deleted": []}, "success": true}),
        ),
    );
    let before = deltas(&s.mock);
    // Without a suspension: every live session reconnects.
    s.rk.resume();
    wait_until("the resync after the reconnect", || {
        deltas(&s.mock) > before
    });
    gate
}

/// `MAIN` is read up to just before g010 elsewhere: that is the first unread.
/// Nothing marks the room for that.
fn first_unread_moves_to_g010(s: &Setup, room: &Arc<Room>) {
    let mut sub = sub_event(MAIN);
    sub["unread"] = json!(30);
    sub["alert"] = json!(true);
    sub["ls"] = json!({"$date": T0 + 209_500});
    sub["_updatedAt"] = json!({"$date": T0 + 950_000});
    stream_sub(&s.mock, sub);
    wait_until("g010 the first unread, or a mark", || {
        current(room).first_unread_id.as_deref() == Some("g010") || reads_of(&s.mock, MAIN) > 0
    });
    no_more_reads(&s.mock, room, MAIN, 0);
}

/// A resync fills forty messages in between m119 and m-live while the first
/// unread stays an older one (m080). The reports of the layout without them
/// (none handled before the resync, all but m-live's, or all) say nothing of
/// them: when one of them becomes the first unread, the room waits for its
/// row. Seen to catch: `room_filled` giving a new number only when it dropped
/// a range (one mark in the first two cases).
#[test]
fn reports_from_before_a_gap_was_filled_do_not_cover_it() {
    for (name, handled) in [
        ("read-b-older-a", 0),
        ("read-b-older-b", 5),
        ("read-b-older-c", 6),
    ] {
        let s = setup_forty(name);
        let (room, obs) = opened_forty(&s);
        let gate = gap_above_an_older_first_unread(&s);
        push_message(&s.mock, live_message(MAIN, "m-live", T0 + 300_000, "live"));
        obs.wait_timeline("the live message", |t| row(t, "m-live").is_some());
        let old = current(&room).viewing;
        report_as(&room, old, last_rows().take(handled));
        no_more_reads(&s.mock, &room, MAIN, 0);
        gate.open();
        obs.wait_timeline("the gap filled", |t| row(t, "g039").is_some());
        report_as(&room, old, last_rows().skip(handled));
        no_more_reads(&s.mock, &room, MAIN, 0);
        first_unread_moves_to_g010(&s, &room);
        report_as(&room, current(&room).viewing, ["g010".into()]);
        wait_reads(&s.mock, MAIN, 1);
    }
}

/// The same without a message after the gap: the list at its end follows it
/// from m115 to m119 to g035 to g039, and what lies between was on no screen.
/// Seen to catch: the range kept where a resync added rows after its newest
/// report only.
#[test]
fn a_list_that_follows_a_filled_gap_does_not_cover_it() {
    for (name, before) in [("read-b-tail-a", true), ("read-b-tail-b", false)] {
        let s = setup_forty(name);
        let (room, obs) = opened_forty(&s);
        let gate = gap_above_an_older_first_unread(&s);
        let old = current(&room).viewing;
        let rows = || last_rows().take(5);
        if before {
            report_as(&room, old, rows());
            no_more_reads(&s.mock, &room, MAIN, 0);
        }
        gate.open();
        let t = obs.wait_timeline("the gap filled", |t| row(t, "g039").is_some());
        if !before {
            report_as(&room, old, rows());
        }
        report_as(&room, t.viewing, (35..40).map(|i| format!("g{i:03}")));
        no_more_reads(&s.mock, &room, MAIN, 0);
        first_unread_moves_to_g010(&s, &room);
        report_as(&room, current(&room).viewing, ["g010".into()]);
        wait_reads(&s.mock, MAIN, 1);
    }
}

/// The first unread m080 is deleted while the room catches up: m081, on
/// screen before, is the first unread then, and what the resync fills in below
/// it does not make it unseen: the room waits for the first message of the gap
/// alone. Seen to catch: what counts as seen dropped with the viewing.
#[test]
fn a_first_unread_seen_before_a_gap_was_filled_stays_seen() {
    let s = setup_forty("read-b-seen-gap");
    let (room, obs) = opened_forty(&s);
    let gate = gap_above_an_older_first_unread(&s);
    report(&room, (81..120).rev());
    no_more_reads(&s.mock, &room, MAIN, 0);
    delete_message(&s, MAIN, &mid(MAIN, 80));
    obs.wait_timeline("m080 gone", |t| row(t, &mid(MAIN, 80)).is_none());
    no_more_reads(&s.mock, &room, MAIN, 0);
    gate.open();
    obs.wait_timeline("the gap filled", |t| row(t, "g039").is_some());
    waits_for_what_came_later(&s, &room, &obs, "g000");
}

/// `MAIN` is unread from the resync that comes at the returned gate on
/// (`ls` as [`setup_forty`] or [`setup_read`] has it), which brings `missed`.
fn resync_held(s: &Setup, ls: i64, missed: Vec<Value>) -> Gate {
    let gate = Gate::new();
    let mut sub = subscription(MAIN);
    sub["unread"] = json!(0);
    sub["alert"] = json!(true);
    sub["ls"] = json!(iso(ls));
    sub["_updatedAt"] = json!(iso(T0 + 900_000));
    s.mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(
            200,
            json!({"update": subscriptions_with(sub), "remove": [], "success": true}),
        )
        .held(&gate),
    );
    s.mock.route(
        "GET",
        "/api/v1/chat.syncMessages",
        Reply::json(
            200,
            json!({"result": {"updated": missed, "deleted": []}, "success": true}),
        ),
    );
    gate
}

/// The live session reconnects (without a suspension); its resync has begun.
fn reconnect(s: &Setup) {
    let before = deltas(&s.mock);
    s.rk.resume();
    wait_until("the resync after the reconnect", || {
        deltas(&s.mock) > before
    });
}

/// The app is suspended and comes back with `room` shown; the resync has
/// begun.
fn back_from_the_background(s: &Setup, room: &Arc<Room>) {
    room.set_visible(false);
    let r = s.rk.clone();
    call("suspend", async move { r.suspend().await }).unwrap();
    let before = deltas(&s.mock);
    s.rk.resume();
    room.set_visible(true);
    wait_until("the resync of the new session", || deltas(&s.mock) > before);
}

/// Live messages `m-l00`, `m-l01`, … of bob, `n` of them, each in the timeline.
fn live_burst(s: &Setup, obs: &RoomRec, n: i64) {
    for i in 0..n {
        let id = format!("m-l{i:02}");
        push_message(&s.mock, live_message(MAIN, &id, T0 + 300_000 + i, "live"));
        obs.wait_timeline("the live message", |t| row(t, &id).is_some());
    }
}

/// Nothing is marked and the room waits for `first`, the first message that
/// came after what was read, the divider of the room shown again too; once it
/// was on screen, the room is marked.
fn waits_for_what_came_later(s: &Setup, room: &Arc<Room>, obs: &RoomRec, first: &str) {
    wait_until("the later message the first unread, or a mark", || {
        let t = current(room);
        reads_of(&s.mock, MAIN) > 0
            || t.reading == RoomReading::FirstUnread && t.first_unread_id.as_deref() == Some(first)
    });
    no_more_reads(&s.mock, room, MAIN, 0);
    // Shown again: the divider stands above it, not above what was read.
    room.set_visible(false);
    room.set_visible(true);
    obs.wait_timeline("the divider", |t| {
        t.unread_divider_id.as_deref() == Some(first)
    });
    shown(room, first);
    wait_reads(&s.mock, MAIN, 1);
    obs.wait_timeline("no wait", |t| t.reading == RoomReading::NotWaiting);
}

/// All unread messages were read while the resync of a reconnect is on its
/// way, and it brings forty more: they wait for their own first one. Seen to
/// catch: a first unread seen that stands for what came after it.
#[test]
fn messages_missed_after_the_unread_ones_were_read_wait() {
    let s = setup_forty("read-b-held-cut");
    let (room, obs) = opened_forty(&s);
    let gate = resync_held(&s, T0 + 79_500, gap());
    reconnect(&s);
    report(&room, 80..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    gate.open();
    waits_for_what_came_later(&s, &room, &obs, "g000");
}

/// A live message is read while a resync is on its way, then a second cut
/// misses forty. Seen to catch: see above.
#[test]
fn messages_missed_in_a_second_cut_wait() {
    let s = setup_read("read-b-held-twice");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    let _first = resync_held(&s, T0 + 119_500, Vec::new());
    reconnect(&s);
    push_message(&s.mock, live_message(MAIN, "m-live", T0 + 150_000, "live"));
    obs.wait_timeline("the live message", |t| row(t, "m-live").is_some());
    report(&room, 115..120);
    shown(&room, "m-live");
    no_more_reads(&s.mock, &room, MAIN, 0);
    let gate = resync_held(&s, T0 + 119_500, gap());
    reconnect(&s);
    no_more_reads(&s.mock, &room, MAIN, 0);
    gate.open();
    waits_for_what_came_later(&s, &room, &obs, "g000");
}

/// Nothing is missed: a live message is read while the resync of a resume is
/// on its way, and more come below the screen. Seen to catch: see above, and
/// a range that goes on covering the first unread once more came.
#[test]
fn live_messages_below_the_screen_wait_after_a_held_mark() {
    let s = setup_read("read-b-held-live");
    let (room, obs) = opened(&s, MAIN);
    let gate = resync_held(&s, T0 + 119_500, Vec::new());
    back_from_the_background(&s, &room);
    push_message(&s.mock, live_message(MAIN, "m-live", T0 + 150_000, "live"));
    obs.wait_timeline("the live message", |t| row(t, "m-live").is_some());
    report(&room, 115..120);
    shown(&room, "m-live");
    report(&room, (100..115).rev());
    live_burst(&s, &obs, 20);
    no_more_reads(&s.mock, &room, MAIN, 0);
    gate.open();
    waits_for_what_came_later(&s, &room, &obs, "m-l00");
}

/// A jump to the first unread message while the resync of a resume is on its
/// way; what comes live meanwhile and what the resync brings wait. Seen to
/// catch: see above.
#[test]
fn a_jump_to_the_first_unread_does_not_cover_what_comes_after_it() {
    for (name, missed, live, first) in [
        ("read-b-held-jump-a", gap(), 0, "g000"),
        ("read-b-held-jump-b", Vec::new(), 20, "m-l00"),
    ] {
        let s = setup_forty(name);
        let (room, obs) = opened_forty(&s);
        let gate = resync_held(&s, T0 + 79_500, missed);
        back_from_the_background(&s, &room);
        report(&room, 78..84);
        live_burst(&s, &obs, live);
        no_more_reads(&s.mock, &room, MAIN, 0);
        gate.open();
        waits_for_what_came_later(&s, &room, &obs, first);
    }
}

/// A live message was read, and the resync fills in older ones before it:
/// they wait, although the newer one was read. Once their first one was on
/// screen, the room is marked.
#[test]
fn messages_filled_in_below_a_read_one_wait() {
    let s = setup_read("read-b-held-below");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    let gate = resync_held(&s, T0 + 119_500, gap());
    reconnect(&s);
    live_burst(&s, &obs, 1);
    report(&room, 115..120);
    shown(&room, "m-l00");
    no_more_reads(&s.mock, &room, MAIN, 0);
    gate.open();
    waits_for_what_came_later(&s, &room, &obs, "g000");
}

/// A message whose time lies before one that was read, though it came after
/// it, waits for its own row. Seen to catch: a read mark's reach kept as a
/// time only.
#[test]
fn a_late_message_below_a_read_one_waits() {
    let s = setup_read("read-b-held-late");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    let gate = resync_held(&s, T0 + 119_500, Vec::new());
    reconnect(&s);
    live_burst(&s, &obs, 1);
    report(&room, 115..120);
    shown(&room, "m-l00");
    push_message(&s.mock, live_message(MAIN, "late", T0 + 250_000, "late"));
    obs.wait_timeline("the late message", |t| row(t, "late").is_some());
    no_more_reads(&s.mock, &room, MAIN, 0);
    gate.open();
    waits_for_what_came_later(&s, &room, &obs, "late");
}

/// Everything was read while the connection was down and nothing more came:
/// the held mark goes out by itself, and no snapshot says that the room waits,
/// neither for a message nor, once all was read, for the resync. The rows
/// filled in are the ones that were there already. Seen to catch: `CatchingUp`
/// published until the resync ends.
#[test]
fn a_held_mark_goes_out_when_nothing_came_meanwhile() {
    for (name, all) in [("read-b-held-all", true), ("read-b-held-first", false)] {
        let s = setup_forty(name);
        let (room, obs) = opened_forty(&s);
        let gate = resync_held(&s, T0 + 79_500, Vec::new());
        reconnect(&s);
        let t = obs.wait_timeline("the catch-up", |t| t.reading == RoomReading::CatchingUp);
        assert_eq!(t.first_unread_id, Some(mid(MAIN, 80)));
        report(&room, 80..if all { 120 } else { 82 });
        // The mark waits for the resync, the user for nothing.
        wait_until("no wait once all was read", || {
            current(&room).reading == RoomReading::NotWaiting
        });
        no_more_reads(&s.mock, &room, MAIN, 0);
        let before = obs.seen.lock().unwrap().timelines.len();
        gate.open();
        wait_reads(&s.mock, MAIN, 1);
        obs.wait_timeline("no wait", |t| t.reading == RoomReading::NotWaiting);
        let seen = obs.seen.lock().unwrap();
        assert!(
            seen.timelines[before..]
                .iter()
                .all(|t| t.reading != RoomReading::FirstUnread),
            "a wait was shown"
        );
    }
}

/// A mark that failed is tried again only for what was read when it went
/// out: a message that came since waits for its report, whether the room
/// stays on screen, is shown again or reconnects. Seen to catch: a failed
/// mark tried again over a message that came since.
#[test]
fn a_failed_mark_does_not_reach_what_came_since() {
    for (name, then) in [
        ("read-b-failed-stay", 0),
        ("read-b-failed-show", 1),
        ("read-b-failed-cut", 2),
    ] {
        let logs = logs();
        let s = setup_b(name);
        let sid = s.account.server_id();
        let (room, obs) = opened(&s, MAIN);
        room.set_visible(true);
        s.rooms.read_fail.store(1, Ordering::SeqCst);
        shown(&room, mid(MAIN, 119));
        wait_reads(&s.mock, MAIN, 1);
        wait_log(&logs, &sid, "subscriptions.read failed");
        new_message(&s, MAIN, "m-next", T0 + 600_000, T0 + 118_000);
        obs.wait_timeline("the new message", |t| row(t, "m-next").is_some());
        match then {
            1 => {
                room.set_visible(false);
                room.set_visible(true);
            }
            2 => reconnect(&s),
            _ => {}
        }
        no_more_reads(&s.mock, &room, MAIN, 1);
        obs.wait_timeline("the wait for it", |t| {
            t.reading == RoomReading::FirstUnread && t.first_unread_id.as_deref() == Some("m-next")
        });
        shown(&room, "m-next");
        wait_reads(&s.mock, MAIN, 2);
    }
}

/// A room whose server counts its messages, all of them seen, the mark failed,
/// the user scrolled up: the count of the next message comes before the
/// message. Nothing is marked until its row was on screen, whether it comes by
/// itself or with the answer to the room's question; one deleted before it
/// came holds the room up only until that answer. Seen to catch: a failed mark
/// tried again once all that is loaded counts as seen, whatever number the
/// subscription has.
#[test]
fn a_message_counted_before_it_comes_waits_after_a_failed_mark() {
    for how in ["live", "asked", "deleted"] {
        let logs = logs();
        let s = setup_b(&format!("read-b-counted-{how}"));
        let sid = s.account.server_id();
        let (room, obs) = opened(&s, MAIN);
        room.set_visible(true);
        s.rooms.read_fail.store(1, Ordering::SeqCst);
        shown(&room, mid(MAIN, 119));
        wait_reads(&s.mock, MAIN, 1);
        wait_log(&logs, &sid, "subscriptions.read failed");
        report(&room, (100..112).rev());
        no_more_reads(&s.mock, &room, MAIN, 1);
        let at = T0 + 600_000;
        if how != "deleted" {
            let stored = message(MAIN, "m-next", at, (BOB, "bob"), "new");
            store(&s, MAIN, at, stored);
        }
        let answer = Gate::new();
        *s.rooms.sync_gate.lock().unwrap() = Some(answer.clone());
        count_one_more(&s.mock, MAIN, at, T0 + 118_000);
        obs.wait_timeline("the wait for it", |t| {
            t.reading == RoomReading::AskingServer && t.first_unread_id.is_none()
        });
        no_more_reads(&s.mock, &room, MAIN, 1);
        if how == "live" {
            push_message(&s.mock, live_message(MAIN, "m-next", at, "new"));
        } else {
            answer.open();
        }
        if how == "deleted" {
            wait_reads(&s.mock, MAIN, 2);
            continue;
        }
        obs.wait_timeline("the message", |t| {
            t.reading == RoomReading::FirstUnread && t.first_unread_id.as_deref() == Some("m-next")
        });
        answer.open();
        no_more_reads(&s.mock, &room, MAIN, 1);
        shown(&room, "m-next");
        wait_reads(&s.mock, MAIN, 2);
    }
}

/// Two messages of one millisecond stand in the order of their ids: `t-b`
/// on screen says nothing about `t-a` above it. Seen to catch: positions
/// compared by their time alone.
#[test]
fn messages_of_one_millisecond_are_told_apart() {
    let s = setup_read("read-b-same-ms");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    for id in ["t-a", "t-b"] {
        new_message(&s, MAIN, id, T0 + 600_000, T0 + 119_500);
    }
    let t = obs.wait_timeline("both", |t| {
        row(t, "t-a").is_some() && row(t, "t-b").is_some()
    });
    let at = |id: &str| t.rows.iter().position(|r| r.id == id).unwrap();
    assert!(at("t-a") < at("t-b"));
    shown(&room, "t-b");
    no_more_reads(&s.mock, &room, MAIN, 0);
    shown(&room, "t-a");
    wait_reads(&s.mock, MAIN, 1);
}

/// The same with a resync that replaces the timeline (an entry it cannot
/// parse): the page loaded again brings g000 to g039 between the rows
/// reported before. Nothing is marked until they are reported. Seen to
/// catch: the range kept when a sync replaced the timeline (no epoch
/// check in `rooms::sync_filled`; the resync's own messages fill nothing).
#[test]
fn resync_that_replaces_the_timeline_restarts_the_range() {
    let s = setup_read("read-b-resync-reset");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    let gate = alert_delta_held(&s.mock);
    {
        let mut h = s.rooms.history.lock().unwrap();
        let h = h.get_mut(MAIN).unwrap();
        for (i, m) in gap().into_iter().enumerate() {
            h.push((T0 + 200_000 + i as i64 * 1000, m));
        }
        h.push((
            T0 + 300_000,
            message(MAIN, "m-live", T0 + 300_000, (BOB, "bob"), "live"),
        ));
    }
    s.mock.route(
        "GET",
        "/api/v1/chat.syncMessages",
        Reply::json(
            200,
            json!({"result": {"updated": ["not a message"], "deleted": []}, "success": true}),
        ),
    );
    let before = deltas(&s.mock);
    // Without a suspension: every live session reconnects.
    s.rk.resume();
    wait_until("the resync after the reconnect", || {
        deltas(&s.mock) > before
    });
    push_message(&s.mock, live_message(MAIN, "m-live", T0 + 300_000, "live"));
    obs.wait_timeline("the live message", |t| row(t, "m-live").is_some());
    report(&room, 110..120);
    shown(&room, "m-live");
    no_more_reads(&s.mock, &room, MAIN, 0);
    gate.open();
    obs.wait_timeline("the page loaded again", |t| {
        row(t, "g000").is_some() && row(t, "m-live").is_some()
    });
    s.rec.wait_list("MAIN alert", main_marked);
    no_more_reads(&s.mock, &room, MAIN, 0);
    report(&room, 115..120);
    for i in (0..40).rev() {
        shown(&room, format!("g{i:03}"));
    }
    wait_reads(&s.mock, MAIN, 1);
}

/// The documented resume order (hidden before `suspend`; after `resume`,
/// `set_visible(true)` and the rows on screen reported again): m090 is
/// reported right after the resume, m070 once the new session is ready and
/// its resync runs; they bracket m080. Seen to catch: the ready event of
/// the session the resume started restarting the range a second time
/// (`on_reconnect(actor, true)` at `RunnerEvent::Ready`).
#[test]
fn reports_right_after_a_resume_count() {
    let s = setup_forty("read-b-resume-reports");
    let (room, _obs) = opened_forty(&s);
    room.set_visible(false);
    let r = s.rk.clone();
    call("suspend", async move { r.suspend().await }).unwrap();
    let before = deltas(&s.mock);
    s.rk.resume();
    room.set_visible(true);
    report(&room, [90]);
    no_more_reads(&s.mock, &room, MAIN, 0);
    wait_until("the resync of the new session", || deltas(&s.mock) > before);
    no_more_reads(&s.mock, &room, MAIN, 0);
    report(&room, [70]);
    wait_reads(&s.mock, MAIN, 1);
}

/// The mark of the first unread fails; hidden, the room gets a
/// subscription change that leaves `ls` before that message (a favourite);
/// shown again, the mark is tried again. Seen to catch: the first unread
/// noted as seen forgotten at every subscription change
/// (`Seen::read_upto` dropping it unconditionally).
#[test]
fn failed_mark_survives_an_unrelated_subscription_change() {
    let logs = logs();
    let s = setup_b("read-b-retry-favourite");
    let sid = s.account.server_id();
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    s.rooms.read_fail.store(1, Ordering::SeqCst);
    shown(&room, mid(MAIN, 119));
    wait_reads(&s.mock, MAIN, 1);
    wait_log(&logs, &sid, "subscriptions.read failed");
    room.set_visible(false);
    let mut sub = sub_event(MAIN);
    sub["f"] = json!(true);
    sub["_updatedAt"] = json!({"$date": T0 + 500_000});
    stream_sub(&s.mock, sub);
    s.rec.wait_list("the favourite", main_is_favorite);
    no_more_reads(&s.mock, &room, MAIN, 1);
    room.set_visible(true);
    wait_reads(&s.mock, MAIN, 2);
}

/// Mark 1 (m119) succeeds; mark 2 (m-race, reported meanwhile) fails
/// before the server's `ls` of mark 1 came. Shown again, the first unread
/// is m-race (measured from what mark 1 covered), noted as seen: the mark
/// is tried again. Seen to catch: a failed mark dropping what the earlier
/// mark covered (`ls_due` restored as `None`: m-race then is no longer the
/// first unread noted as seen).
#[test]
fn failed_second_mark_is_retried_before_the_first_ls() {
    let logs = logs();
    let s = setup_b("read-b-retry-second");
    let sid = s.account.server_id();
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    let first = Gate::new();
    *s.rooms.read_gate.lock().unwrap() = Some(first.clone());
    shown(&room, mid(MAIN, 119));
    wait_reads(&s.mock, MAIN, 1);
    new_message(&s, MAIN, "m-race", T0 + 600_000, T0 + 118_000);
    obs.wait_timeline("the new message", |t| row(t, "m-race").is_some());
    shown(&room, "m-race");
    no_more_reads(&s.mock, &room, MAIN, 1);
    let second = Gate::new();
    *s.rooms.read_gate.lock().unwrap() = Some(second.clone());
    s.rooms.read_fail.store(1, Ordering::SeqCst);
    first.open();
    wait_reads(&s.mock, MAIN, 2);
    second.open();
    wait_log(&logs, &sid, "subscriptions.read failed");
    room.set_visible(false);
    room.set_visible(true);
    wait_reads(&s.mock, MAIN, 3);
}

/// The subscription change of `MAIN` that a message from bob newer than
/// m119 brings (alert only, a plain channel message), `_updatedAt` at `at`.
fn alert_sub(at: i64) -> Value {
    let mut sub = sub_event(MAIN);
    sub["unread"] = json!(0);
    sub["alert"] = json!(true);
    sub["ls"] = json!({"$date": T0 + 119_500});
    sub["_updatedAt"] = json!({"$date": at});
    sub
}

/// `m` (a message from bob) stored on the server: in the history and in
/// what `chat.syncMessages` answers.
fn store(s: &Setup, rid: &str, ts: i64, m: Value) {
    s.rooms
        .history
        .lock()
        .unwrap()
        .entry(rid.to_owned())
        .or_default()
        .push((ts, m));
}

/// A channel read up to m119, visible, its bottom rows reported. A plain
/// message as Rocket.Chat 8.9 sends it: stored, then the subscription
/// change (alert only), the message afterwards (`afterSaveMessage`
/// broadcasts it after the subscription callbacks and the URL preview
/// parser). No loaded row explains the alert: the room asks the server
/// (row (e)), whose answer brings the message, and nothing is marked until
/// it is reported. Seen to catch: the room marked while no loaded row
/// explains the alert without asking the server (round 3's exception), and
/// the question's answer counted as "nothing to load" although it brought
/// the message (the room was marked before the message was reported).
#[test]
fn subscription_change_before_its_message_waits_for_the_report() {
    let s = setup_read("read-b-sub-first");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    store(
        &s,
        MAIN,
        T0 + 600_000,
        message(MAIN, "m-new", T0 + 600_000, (BOB, "bob"), "new"),
    );
    stream_sub(&s.mock, alert_sub(T0 + 600_001));
    s.rec.wait_list("MAIN alert", main_marked);
    obs.wait_timeline("the message the question brought", |t| {
        row(t, "m-new").is_some()
    });
    assert_eq!(syncs_of(&s.mock, MAIN), 1);
    no_more_reads(&s.mock, &room, MAIN, 0);
    push_message(&s.mock, live_message(MAIN, "m-new", T0 + 600_000, "new"));
    no_more_reads(&s.mock, &room, MAIN, 0);
    shown(&room, "m-new");
    wait_reads(&s.mock, MAIN, 1);
}

/// The guard of the test above in the other order: the message first, its
/// subscription change after it. It waits for the report and is marked
/// then (the room does not get stuck once the message is loaded).
#[test]
fn message_before_its_subscription_change_waits_for_the_report() {
    let s = setup_read("read-b-message-first");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    push_message(&s.mock, live_message(MAIN, "m-new", T0 + 600_000, "new"));
    obs.wait_timeline("the new message", |t| row(t, "m-new").is_some());
    let mut sub = sub_event(MAIN);
    sub["unread"] = json!(0);
    sub["alert"] = json!(true);
    sub["ls"] = json!({"$date": T0 + 119_500});
    sub["_updatedAt"] = json!({"$date": T0 + 600_001});
    stream_sub(&s.mock, sub);
    s.rec.wait_list("MAIN alert", main_marked);
    no_more_reads(&s.mock, &room, MAIN, 0);
    shown(&room, "m-new");
    wait_reads(&s.mock, MAIN, 1);
}

/// The resync after a reconnect, with forty messages (g000 to g039) that
/// came while the session was down, is held. The first live message after
/// the reconnect comes with its subscription change (a DM, a mention, or
/// `Unread_Count` "all messages"); the host reports the bottom rows and
/// that message. Nothing is marked: the gap is not loaded, g000 was never
/// on screen. Seen to catch: rule B judging while the room catches up (no
/// `catching_up`: the live message was taken as the first unread and its
/// report marked the whole gap).
#[test]
fn live_message_during_the_catch_up_of_a_reconnect_waits() {
    let s = setup_read("read-b-catch-up");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    let gate = alert_delta_held(&s.mock);
    s.mock.route(
        "GET",
        "/api/v1/chat.syncMessages",
        Reply::json(
            200,
            json!({"result": {"updated": gap(), "deleted": []}, "success": true}),
        ),
    );
    let before = deltas(&s.mock);
    // Without a suspension: every live session reconnects.
    s.rk.resume();
    wait_until("the resync after the reconnect", || {
        deltas(&s.mock) > before
    });
    new_message(&s, MAIN, "m-live", T0 + 300_000, T0 + 119_500);
    obs.wait_timeline("the live message", |t| row(t, "m-live").is_some());
    report(&room, 110..120);
    shown(&room, "m-live");
    no_more_reads(&s.mock, &room, MAIN, 0);
    gate.open();
    obs.wait_timeline("the gap filled", |t| row(t, "g000").is_some());
    no_more_reads(&s.mock, &room, MAIN, 0);
    for i in (0..40).rev() {
        shown(&room, format!("g{i:03}"));
    }
    wait_reads(&s.mock, MAIN, 1);
}

/// The same after a suspension, in the window from the new session's ready
/// event until its resync ends. Seen to catch: no catch-up at a ready
/// session (and none at all).
#[test]
fn live_message_during_the_catch_up_of_a_resume_waits() {
    let s = setup_read("read-b-catch-up-resume");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    room.set_visible(false);
    let r = s.rk.clone();
    call("suspend", async move { r.suspend().await }).unwrap();
    let gate = alert_delta_held(&s.mock);
    s.mock.route(
        "GET",
        "/api/v1/chat.syncMessages",
        Reply::json(
            200,
            json!({"result": {"updated": gap(), "deleted": []}, "success": true}),
        ),
    );
    let before = deltas(&s.mock);
    s.rk.resume();
    room.set_visible(true);
    report(&room, 110..120);
    wait_until("the resync of the new session", || deltas(&s.mock) > before);
    new_message(&s, MAIN, "m-live", T0 + 300_000, T0 + 119_500);
    obs.wait_timeline("the live message", |t| row(t, "m-live").is_some());
    shown(&room, "m-live");
    no_more_reads(&s.mock, &room, MAIN, 0);
    gate.open();
    obs.wait_timeline("the gap filled", |t| row(t, "g000").is_some());
    no_more_reads(&s.mock, &room, MAIN, 0);
    report(&room, [119]);
    for i in (0..40).rev() {
        shown(&room, format!("g{i:03}"));
    }
    wait_reads(&s.mock, MAIN, 1);
}

/// A reconnect whose delta says the channel is alert (forty messages came
/// while the session was down) but whose `chat.syncMessages` fails: the
/// gap is not loaded, nothing is marked, and the open room loads its
/// timeline again, which brings the gap; it is marked once g000 is
/// reported. Seen to catch: no reload after the failed sync (the gap never
/// loaded: the rows to report never come), and the reloaded page not
/// ending the room's catch-up (the room never marked).
#[test]
fn failed_room_sync_reloads_and_waits() {
    let s = setup_read("read-b-sync-failed");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    let gate = alert_delta_held(&s.mock);
    s.mock.route(
        "GET",
        "/api/v1/chat.syncMessages",
        Reply::json(500, json!({"success": false, "error": "broken"})),
    );
    {
        let mut h = s.rooms.history.lock().unwrap();
        let h = h.get_mut(MAIN).unwrap();
        for (i, m) in gap().into_iter().enumerate() {
            h.push((T0 + 200_000 + i as i64 * 1000, m));
        }
    }
    let before = deltas(&s.mock);
    // Without a suspension: every live session reconnects.
    s.rk.resume();
    wait_until("the resync after the reconnect", || {
        deltas(&s.mock) > before
    });
    gate.open();
    s.rec.wait_list("MAIN alert", main_marked);
    obs.wait_timeline("the timeline loaded again", |t| row(t, "g039").is_some());
    no_more_reads(&s.mock, &room, MAIN, 0);
    report(&room, 110..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    for i in (0..40).rev() {
        shown(&room, format!("g{i:03}"));
    }
    wait_reads(&s.mock, MAIN, 1);
}

/// A reconnect of the session a resume started, before the account caught
/// up, restarts the range: m070 before it and m119 after it do not bracket
/// m080; m080 itself does. Seen to catch: the resume's exception applied to
/// a real reconnect too (`Resync { reconnected: true }` restarting only when
/// no resume is being caught up).
#[test]
fn reconnect_during_the_catch_up_of_a_resume_restarts_the_range() {
    let s = setup_forty("read-b-resume-reconnect");
    let (room, _obs) = opened_forty(&s);
    room.set_visible(false);
    let r = s.rk.clone();
    call("suspend", async move { r.suspend().await }).unwrap();
    let gate = Gate::new();
    let mut sub = subscription(MAIN);
    sub["unread"] = json!(40);
    sub["alert"] = json!(true);
    sub["ls"] = json!(iso(T0 + 79_500));
    s.mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(
            200,
            json!({"update": subscriptions_with(sub), "remove": [], "success": true}),
        )
        .held(&gate),
    );
    let before = deltas(&s.mock);
    s.rk.resume();
    room.set_visible(true);
    wait_until("the resync of the new session", || deltas(&s.mock) > before);
    report(&room, [70]);
    no_more_reads(&s.mock, &room, MAIN, 0);
    let before = deltas(&s.mock);
    // Not suspended: the live session reconnects, before it caught up.
    s.rk.resume();
    wait_until("the resync after the reconnect", || {
        deltas(&s.mock) > before
    });
    gate.open();
    report(&room, [119]);
    no_more_reads(&s.mock, &room, MAIN, 0);
    report(&room, [80]);
    wait_reads(&s.mock, MAIN, 1);
}

/// The resync fills g000 to g039 below the newest report (m-live) and h000
/// above it (a message the stream missed after m-live): the range starts
/// over. Seen to catch: the newest filled row compared with the newest
/// report instead of the oldest.
#[test]
fn fill_on_both_sides_of_the_newest_report_restarts_the_range() {
    let s = setup_read("read-b-fill-both-sides");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    let gate = alert_delta_held(&s.mock);
    let mut updated = gap();
    updated.push(message(MAIN, "h000", T0 + 400_000, (BOB, "bob"), "after"));
    s.mock.route(
        "GET",
        "/api/v1/chat.syncMessages",
        Reply::json(
            200,
            json!({"result": {"updated": updated, "deleted": []}, "success": true}),
        ),
    );
    let before = deltas(&s.mock);
    // Without a suspension: every live session reconnects.
    s.rk.resume();
    wait_until("the resync after the reconnect", || {
        deltas(&s.mock) > before
    });
    push_message(&s.mock, live_message(MAIN, "m-live", T0 + 300_000, "live"));
    obs.wait_timeline("the live message", |t| row(t, "m-live").is_some());
    report(&room, 110..120);
    shown(&room, "m-live");
    no_more_reads(&s.mock, &room, MAIN, 0);
    gate.open();
    obs.wait_timeline("the gap filled", |t| {
        row(t, "g000").is_some() && row(t, "h000").is_some()
    });
    s.rec.wait_list("MAIN alert", main_marked);
    no_more_reads(&s.mock, &room, MAIN, 0);
    shown(&room, "h000");
    no_more_reads(&s.mock, &room, MAIN, 0);
    for i in (0..40).rev() {
        shown(&room, format!("g{i:03}"));
    }
    wait_reads(&s.mock, MAIN, 1);
}

/// The same failed `chat.syncMessages`, where the reloaded page does not
/// bring the messages behind the alert either (they were deleted while the
/// session was down), and the question to the server (row (e)) fails too:
/// the room waits, although every loaded row was reported, and asks
/// nothing more until the next occasion. The next sync (a reconnect) asks
/// again, the server answers with nothing, and the room is marked without a
/// report. Seen to catch: the room marked while no loaded row explains the
/// alert without an answer (a read before the second reconnect), a failed
/// question asked again at every batch (more requests in the window), and
/// a failed question never asked again (no read at the end).
#[test]
fn failed_question_waits_and_the_next_sync_asks_again() {
    let s = setup_read("read-b-question-failed");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    let gate = alert_delta_held(&s.mock);
    s.mock.route(
        "GET",
        "/api/v1/chat.syncMessages",
        Reply::json(500, json!({"success": false, "error": "broken"})),
    );
    let before = deltas(&s.mock);
    let epoch = obs.wait_timeline("the first page", first_page).epoch;
    // Without a suspension: every live session reconnects.
    s.rk.resume();
    wait_until("the resync after the reconnect", || {
        deltas(&s.mock) > before
    });
    let synced = syncs_of(&s.mock, MAIN);
    gate.open();
    s.rec.wait_list("MAIN alert", main_marked);
    obs.wait_timeline("the timeline loaded again", |t| {
        t.epoch != epoch && first_page(t)
    });
    wait_until("the question", || syncs_of(&s.mock, MAIN) > synced);
    report(&room, 70..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    let asked = syncs_of(&s.mock, MAIN);
    no_more_reads(&s.mock, &room, MAIN, 0);
    assert_eq!(syncs_of(&s.mock, MAIN), asked, "the question asked again");
    s.rooms.answer_syncs(&s.mock);
    let before = deltas(&s.mock);
    s.rk.resume();
    wait_until("the next resync", || deltas(&s.mock) > before);
    wait_reads(&s.mock, MAIN, 1);
}

/// `MAIN` read up to m119 whose subscription is unread (`alert`, and
/// `unread` when `count`) although no message newer than `ls` exists any
/// more: one was sent and deleted while the room was closed (Rocket.Chat
/// keeps `alert` and `unread` when a message is deleted).
fn setup_stale(name: &str, count: u64) -> Setup {
    let s = setup_with(name, |m| {
        let mut sub = subscription(MAIN);
        sub["unread"] = json!(count);
        sub["alert"] = json!(true);
        sub["ls"] = json!(iso(T0 + 119_500));
        m.route(
            "GET",
            "/api/v1/subscriptions.get",
            Reply::json(
                200,
                json!({"update": subscriptions_with(sub), "remove": [], "success": true}),
            ),
        );
    });
    s.rk.set_mark_read_on_open(false);
    s.rooms.answer_syncs(&s.mock);
    s
}

/// A channel alert whose message was deleted before this client loaded it:
/// no loaded row explains it, the room asks the server (row (e)), which
/// has nothing since the read position, and the room is marked without a
/// report, as the desktop marks it. Seen to catch: no question (the room
/// waits for ever, round 4), and an answer with nothing that does not count
/// as explaining the state.
#[test]
fn alert_of_a_message_deleted_before_the_room_opened_is_marked() {
    let s = setup_stale("read-b-stale-alert", 0);
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    wait_reads(&s.mock, MAIN, 1);
    assert_eq!(syncs_of(&s.mock, MAIN), 1);
}

/// The same with an unread count (a direct message, a mention). Seen to
/// catch: see the test above.
#[test]
fn unread_count_with_nothing_behind_it_is_marked() {
    let s = setup_stale("read-b-stale-unread", 1);
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    wait_reads(&s.mock, MAIN, 1);
    assert_eq!(syncs_of(&s.mock, MAIN), 1);
}

/// The user renames the room elsewhere: Rocket.Chat stores the `r` message
/// (from the user), then sets `alert` on every subscription, the user's
/// own too. The question's answer brings only the user's own message:
/// nothing is unread, and the room is marked without a report. Seen to
/// catch: see the tests above (the room stays unread after the rename).
#[test]
fn own_rename_does_not_keep_the_room_unread() {
    let s = setup_read("read-b-own-rename");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    let rename = json!({
        "_id": "m-rename", "rid": MAIN, "msg": "renamed", "t": "r",
        "ts": iso(T0 + 600_000), "_updatedAt": iso(T0 + 600_000),
        "u": {"_id": UID, "username": "alice", "name": "Alice"},
    });
    store(&s, MAIN, T0 + 600_000, rename);
    stream_sub(&s.mock, alert_sub(T0 + 600_001));
    obs.wait_timeline("the rename message", |t| row(t, "m-rename").is_some());
    // A second mark may follow: the mock streams no subscription change
    // for the first, so the room is still alert when its row came.
    wait_until("the read mark", || reads_of(&s.mock, MAIN) >= 1);
}

/// While the question about one unread state is in flight, the
/// subscription changes again (a second state): no second question goes
/// out meanwhile, the first answer (nothing) does not settle the second
/// state, a question for it follows, and its answer marks the room. Seen to
/// catch: a second question while one is in flight, and an answer counted
/// for the state the subscription is in when it arrives (or for any state).
#[test]
fn second_unread_state_during_a_question_asks_again() {
    let s = setup_read("read-b-question-twice");
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    let first = Gate::new();
    *s.rooms.sync_gate.lock().unwrap() = Some(first.clone());
    stream_sub(&s.mock, alert_sub(T0 + 600_001));
    wait_until("the first question", || syncs_of(&s.mock, MAIN) == 1);
    let mut sub = alert_sub(T0 + 600_002);
    sub["unread"] = json!(1);
    stream_sub(&s.mock, sub);
    s.rec.wait_list("MAIN counted", |l| {
        l.sections
            .iter()
            .flat_map(|s| &s.rooms)
            .any(|r| r.rid == MAIN && r.indicator.count == 1)
    });
    no_more_reads(&s.mock, &room, MAIN, 0);
    assert_eq!(syncs_of(&s.mock, MAIN), 1, "a second question in flight");
    let second = Gate::new();
    *s.rooms.sync_gate.lock().unwrap() = Some(second.clone());
    first.open();
    wait_until("the second question", || syncs_of(&s.mock, MAIN) == 2);
    no_more_reads(&s.mock, &room, MAIN, 0);
    second.open();
    wait_reads(&s.mock, MAIN, 1);
}

/// The room is hidden while its question is in flight: the answer marks
/// nothing while it is hidden, and counts for its state when the room is
/// shown again, which marks it without a second question. Seen to catch: a
/// hidden room marked by the answer, and an answer dropped because the room
/// was hidden (a second question on show).
#[test]
fn room_hidden_during_its_question_is_marked_when_shown() {
    let logs = logs();
    let s = setup_read("read-b-question-hidden");
    let sid = s.account.server_id();
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    let gate = Gate::new();
    *s.rooms.sync_gate.lock().unwrap() = Some(gate.clone());
    stream_sub(&s.mock, alert_sub(T0 + 600_001));
    wait_until("the question", || syncs_of(&s.mock, MAIN) == 1);
    room.set_visible(false);
    gate.open();
    // The answer was taken while the room was hidden.
    wait_log(&logs, &sid, "the unread state was checked");
    no_more_reads(&s.mock, &room, MAIN, 0);
    room.set_visible(true);
    wait_reads(&s.mock, MAIN, 1);
    assert_eq!(syncs_of(&s.mock, MAIN), 1);
}

/// A mark sent from here asks the server nothing: until the subscription
/// change it brings arrives, the unread state is the one the mark clears.
/// Seen to catch: a question while a mark sent from here is outstanding
/// (one `chat.syncMessages` per mark).
#[test]
fn mark_sent_from_here_asks_nothing() {
    let s = setup_b("read-b-mark-asks-nothing");
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    let gate = Gate::new();
    *s.rooms.read_gate.lock().unwrap() = Some(gate.clone());
    shown(&room, mid(MAIN, 119));
    wait_reads(&s.mock, MAIN, 1);
    no_more_reads(&s.mock, &room, MAIN, 1);
    gate.open();
    no_more_reads(&s.mock, &room, MAIN, 1);
    assert_eq!(syncs_of(&s.mock, MAIN), 0);
}

/// An import arrives while the open room loads its timeline again after a
/// failed room sync: the reload's page is dropped, the import's page brings
/// the gap. The room's catch-up ended with the sync (its reset timeline
/// waits through row (b) until a page came), so reporting every row marks
/// it. Seen to catch: a failed room's catch-up kept until the reload's own
/// page arrived (it never does: the room stays unread until the next sync).
#[test]
fn import_during_the_reload_does_not_keep_the_room_waiting() {
    let s = setup_read("read-b-reload-import");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    let gate = alert_delta_held(&s.mock);
    s.mock.route(
        "GET",
        "/api/v1/chat.syncMessages",
        Reply::json(500, json!({"success": false, "error": "broken"})),
    );
    for (i, m) in gap().into_iter().enumerate() {
        store(&s, MAIN, T0 + 200_000 + i as i64 * 1000, m);
    }
    let subs = room_subs(&s.mock, MAIN).len();
    let before = deltas(&s.mock);
    s.rk.resume();
    wait_until("the resync after the reconnect", || {
        deltas(&s.mock) > before
    });
    wait_until("the room watched again", || {
        room_subs(&s.mock, MAIN).len() > subs
    });
    let pages = history_requests(&s.mock);
    let page = Gate::new();
    *s.rooms.history_gate.lock().unwrap() = Some(page.clone());
    gate.open();
    wait_until("the reload's page requested", || {
        history_requests(&s.mock) > pages
    });
    s.mock.stream(
        "stream-notify-room",
        &format!("{MAIN}/messagesImported"),
        json!([]),
    );
    wait_until("the import's page requested", || {
        history_requests(&s.mock) > pages + 1
    });
    obs.wait_timeline("the timeline loaded again", |t| row(t, "g039").is_some());
    page.open();
    report(&room, 110..120);
    for i in (0..40).rev() {
        shown(&room, format!("g{i:03}"));
    }
    wait_reads(&s.mock, MAIN, 1);
}

fn history_requests(mock: &MockRc) -> usize {
    mock.requests_to("GET", "/api/v1/rooms.history").len()
}

/// A room opened while a catch-up is outstanding (here while the resync of
/// a reconnect runs) catches up too: a live message it reports is not
/// marked until the sync was applied. Seen to catch: a room opened during
/// a catch-up without its flag (marked at the report).
#[test]
fn room_opened_during_a_catch_up_waits_for_the_sync() {
    let s = setup_read("read-b-open-during-catch-up");
    let gate = alert_delta_held(&s.mock);
    let before = deltas(&s.mock);
    // Without a suspension: every live session reconnects.
    s.rk.resume();
    wait_until("the resync after the reconnect", || {
        deltas(&s.mock) > before
    });
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    new_message(&s, MAIN, "m-live", T0 + 300_000, T0 + 119_500);
    obs.wait_timeline("the live message", |t| row(t, "m-live").is_some());
    report(&room, 110..120);
    shown(&room, "m-live");
    no_more_reads(&s.mock, &room, MAIN, 0);
    gate.open();
    wait_reads(&s.mock, MAIN, 1);
}

/// The first page of an open room is in flight when the session reconnects,
/// and forty messages (g000 to g039) came meanwhile, which that page (made
/// before) lacks. The resync does not cover the room (nothing loaded, no
/// watermark), so its timeline is loaded again once the sync is applied:
/// the gap is in it, and a live message reported afterwards does not mark
/// the room. Seen to catch: a first page requested before the catch-up
/// taken as complete (the gap never loads, the live message is taken for
/// the first unread).
#[test]
fn first_page_in_flight_across_a_catch_up_is_loaded_again() {
    let s = setup_read("read-b-page-across-catch-up");
    let old = Gate::new();
    *s.rooms.history_gate.lock().unwrap() = Some(old.clone());
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    room.set_visible(true);
    wait_until("the first page requested", || {
        history_requests(&s.mock) == 1
    });
    for (i, m) in gap().into_iter().enumerate() {
        store(&s, MAIN, T0 + 200_000 + i as i64 * 1000, m);
    }
    let mut sub = subscription(MAIN);
    sub["unread"] = json!(0);
    sub["alert"] = json!(true);
    sub["ls"] = json!(iso(T0 + 119_500));
    sub["_updatedAt"] = json!(iso(T0 + 900_000));
    s.mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(
            200,
            json!({"update": subscriptions_with(sub), "remove": [], "success": true}),
        ),
    );
    let before = deltas(&s.mock);
    s.rk.resume();
    wait_until("the resync after the reconnect", || {
        deltas(&s.mock) > before
    });
    obs.wait_timeline("the timeline loaded again", |t| row(t, "g039").is_some());
    old.open();
    new_message(&s, MAIN, "m-live", T0 + 300_000, T0 + 119_500);
    obs.wait_timeline("the live message", |t| row(t, "m-live").is_some());
    shown(&room, "m-live");
    for i in (30..40).rev() {
        shown(&room, format!("g{i:03}"));
    }
    no_more_reads(&s.mock, &room, MAIN, 0);
    for i in (0..30).rev() {
        shown(&room, format!("g{i:03}"));
    }
    wait_reads(&s.mock, MAIN, 1);
}

/// An open room whose loaded history is empty is in the room syncs of a
/// resync (the core gives it a watermark), so a message posted while the
/// session was down is fetched. Seen to catch (by reading the core, not by
/// a mutation here): the room left out of the resync's room syncs.
#[test]
fn empty_open_room_is_synced_after_a_reconnect() {
    let s = setup_read("read-b-empty-room");
    s.rooms
        .history
        .lock()
        .unwrap()
        .get_mut(MAIN)
        .unwrap()
        .clear();
    let obs = RoomRec::new();
    let _room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the empty first page", |t| {
        !t.loading_before && !t.has_more_before
    });
    let before = deltas(&s.mock);
    s.rk.resume();
    wait_until("the resync after the reconnect", || {
        deltas(&s.mock) > before
    });
    wait_until("the room's sync", || syncs_of(&s.mock, MAIN) == 1);
}

/// An own system message newer than `ls` that does not move it (a member
/// added) is loaded when bob's subscription change comes before his
/// message: the question brings bob's message, and nothing is marked until
/// it is reported. Seen to catch: the user's own messages explaining the
/// unread state (marked at once, as row (d)).
#[test]
fn own_message_does_not_explain_an_alert() {
    let s = setup_read("read-b-own-explains");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    push_message(
        &s.mock,
        json!({
            "_id": "m-added", "rid": MAIN, "msg": "carol", "t": "au",
            "ts": {"$date": T0 + 500_000}, "_updatedAt": {"$date": T0 + 500_000},
            "u": {"_id": UID, "username": "alice", "name": "Alice"},
        }),
    );
    obs.wait_timeline("the own message", |t| row(t, "m-added").is_some());
    store(
        &s,
        MAIN,
        T0 + 600_000,
        message(MAIN, "m-new", T0 + 600_000, (BOB, "bob"), "new"),
    );
    stream_sub(&s.mock, alert_sub(T0 + 600_001));
    s.rec.wait_list("MAIN alert", main_marked);
    obs.wait_timeline("the new message", |t| row(t, "m-new").is_some());
    no_more_reads(&s.mock, &room, MAIN, 0);
    shown(&room, "m-new");
    wait_reads(&s.mock, MAIN, 1);
}

/// The first unread is deleted while the room is open but hidden; shown
/// again, nothing is left to wait for: the room asks the server, which
/// has nothing, and is marked. Seen to catch: see
/// `alert_of_a_message_deleted_before_the_room_opened_is_marked`.
#[test]
fn deleted_while_hidden_does_not_keep_the_room_unread() {
    let s = setup_b("read-b-deleted-hidden");
    let (room, obs) = opened(&s, MAIN);
    no_more_reads(&s.mock, &room, MAIN, 0);
    delete_message(&s, MAIN, &mid(MAIN, 119));
    obs.wait_timeline("the message deleted", |t| row(t, &mid(MAIN, 119)).is_none());
    room.set_visible(true);
    wait_reads(&s.mock, MAIN, 1);
}

/// Under rule A a visible unread room is marked on show while a resync is
/// held (the catch-up is rule B's wait only). Seen to catch: the catch-up
/// wait applied under rule A.
#[test]
fn rule_a_marks_while_catching_up() {
    let s = setup("read-a-catch-up");
    assert!(s.rk.mark_read_on_open());
    let (room, _obs) = opened(&s, MAIN);
    let gate = Gate::new();
    s.mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(
            200,
            json!({"update": subscriptions_with(subscription(MAIN)), "remove": [], "success": true}),
        )
        .held(&gate),
    );
    let before = deltas(&s.mock);
    s.rk.resume();
    wait_until("the resync after the reconnect", || {
        deltas(&s.mock) > before
    });
    room.set_visible(true);
    wait_reads(&s.mock, MAIN, 1);
    gate.open();
}

/// A reconnect while a resync runs that is not given up for it (three in a
/// row were before) starts a catch-up that only the follow-up resync ends,
/// not the running one. Seen to catch: every
/// catch-up ended by any sync (the start counter ignored).
#[test]
fn catch_up_started_during_a_sync_outlives_it() {
    let logs = logs();
    let s = setup_read("read-b-catch-up-counter");
    let sid = s.account.server_id();
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    let first = Gate::new();
    s.mock.route(
        "GET",
        "/api/v1/chat.syncMessages",
        Reply::json(
            200,
            json!({"result": {"updated": [], "deleted": []}, "success": true}),
        )
        .held(&first),
    );
    let syncs = || s.mock.requests_to("GET", "/api/v1/chat.syncMessages").len();
    for _ in 0..4 {
        let n = syncs();
        s.rk.resume();
        wait_until("the resync's room sync", || syncs() > n);
    }
    let reconnects = || log_count(&logs, &sid, "reconnected=true");
    let seen = reconnects();
    s.rk.resume();
    wait_until("the last reconnect's resync event", || reconnects() > seen);
    let second = alert_delta_held(&s.mock);
    s.mock.route(
        "GET",
        "/api/v1/chat.syncMessages",
        Reply::json(
            200,
            json!({"result": {"updated": gap(), "deleted": []}, "success": true}),
        ),
    );
    let before = deltas(&s.mock);
    first.open();
    wait_until("the follow-up resync", || deltas(&s.mock) > before);
    new_message(&s, MAIN, "m-live", T0 + 300_000, T0 + 119_500);
    obs.wait_timeline("the live message", |t| row(t, "m-live").is_some());
    report(&room, 110..120);
    shown(&room, "m-live");
    no_more_reads(&s.mock, &room, MAIN, 0);
    second.open();
    obs.wait_timeline("the gap filled", |t| row(t, "g000").is_some());
    for i in (0..40).rev() {
        shown(&room, format!("g{i:03}"));
    }
    wait_reads(&s.mock, MAIN, 1);
}

/// A `load_older` page during the catch-up of a reconnect does not end it.
/// Seen to catch: any successful page ending the catch-up.
#[test]
fn load_older_during_a_catch_up_does_not_end_it() {
    let s = setup_read("read-b-older-catch-up");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    let gate = alert_delta_held(&s.mock);
    s.mock.route(
        "GET",
        "/api/v1/chat.syncMessages",
        Reply::json(
            200,
            json!({"result": {"updated": gap(), "deleted": []}, "success": true}),
        ),
    );
    let before = deltas(&s.mock);
    s.rk.resume();
    wait_until("the resync after the reconnect", || {
        deltas(&s.mock) > before
    });
    new_message(&s, MAIN, "m-live", T0 + 300_000, T0 + 119_500);
    obs.wait_timeline("the live message", |t| row(t, "m-live").is_some());
    assert!(older(&room).unwrap());
    report(&room, 110..120);
    shown(&room, "m-live");
    no_more_reads(&s.mock, &room, MAIN, 0);
    gate.open();
    obs.wait_timeline("the gap filled", |t| row(t, "g000").is_some());
    for i in (0..40).rev() {
        shown(&room, format!("g{i:03}"));
    }
    wait_reads(&s.mock, MAIN, 1);
}

// --- row (e) after round 6: the answered state, the grace period ------------

/// The subscription change of `MAIN` that a direct message or a mention
/// from bob newer than m119 brings: `unread` 1 and the alert, `_updatedAt`
/// at `at`.
fn count_sub(at: i64) -> Value {
    let mut sub = alert_sub(at);
    sub["unread"] = json!(1);
    sub
}

/// A direct message as Rocket.Chat sends it (stored, its subscription
/// change first): the question brings it, the user has not reached its row
/// yet, and bob deletes it. Nothing is left to see: the room is marked, as
/// it is for an alert. Seen to catch: an answered unread count marked only
/// when the answer arrives (`wants_auto_read` without the answered state:
/// the room stays unread for good).
#[test]
fn counted_message_deleted_after_its_question_is_marked() {
    let s = setup_read("read-b-count-deleted-after-question");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    store(
        &s,
        MAIN,
        T0 + 600_000,
        message(MAIN, "m-del", T0 + 600_000, (BOB, "bob"), "oops"),
    );
    stream_sub(&s.mock, count_sub(T0 + 600_001));
    obs.wait_timeline("the message the question brought", |t| {
        row(t, "m-del").is_some()
    });
    no_more_reads(&s.mock, &room, MAIN, 0);
    delete_message(&s, MAIN, "m-del");
    obs.wait_timeline("the message deleted", |t| row(t, "m-del").is_none());
    wait_reads(&s.mock, MAIN, 1);
    assert_eq!(syncs_of(&s.mock, MAIN), 1);
}

/// An unread count answered with nothing while the room is hidden: shown
/// again, it is marked without a second question. Seen to catch: see the
/// test above (nothing marks it on show).
#[test]
fn counted_state_answered_while_hidden_is_marked_when_shown() {
    let logs = logs();
    let s = setup_read("read-b-count-answered-hidden");
    let sid = s.account.server_id();
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    let gate = Gate::new();
    *s.rooms.sync_gate.lock().unwrap() = Some(gate.clone());
    stream_sub(&s.mock, count_sub(T0 + 600_001));
    wait_until("the question", || syncs_of(&s.mock, MAIN) == 1);
    room.set_visible(false);
    gate.open();
    wait_log(&logs, &sid, "the unread state was checked");
    no_more_reads(&s.mock, &room, MAIN, 0);
    room.set_visible(true);
    wait_reads(&s.mock, MAIN, 1);
    assert_eq!(syncs_of(&s.mock, MAIN), 1);
}

/// An unread count answered with nothing while a reconnect's resync runs
/// (row (a) when the answer arrives); the resync brings the same
/// subscription state. Once it is applied, the room is marked. Seen to
/// catch: see the tests above (`on_reconnect` marks nothing).
#[test]
fn counted_state_answered_during_a_catch_up_is_marked_after_it() {
    let s = setup_read("read-b-count-answered-catch-up");
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    let question = Gate::new();
    *s.rooms.sync_gate.lock().unwrap() = Some(question.clone());
    stream_sub(&s.mock, count_sub(T0 + 600_001));
    wait_until("the question", || syncs_of(&s.mock, MAIN) == 1);
    let delta = Gate::new();
    let mut sub = subscription(MAIN);
    sub["unread"] = json!(1);
    sub["alert"] = json!(true);
    sub["ls"] = json!(iso(T0 + 119_500));
    sub["_updatedAt"] = json!(iso(T0 + 600_001));
    s.mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(
            200,
            json!({"update": subscriptions_with(sub), "remove": [], "success": true}),
        )
        .held(&delta),
    );
    let before = deltas(&s.mock);
    // Without a suspension: every live session reconnects.
    s.rk.resume();
    wait_until("the resync after the reconnect", || {
        deltas(&s.mock) > before
    });
    question.open();
    no_more_reads(&s.mock, &room, MAIN, 0);
    delta.open();
    wait_reads(&s.mock, MAIN, 1);
}

/// `MAIN` read up to m119 on a server where a deletion only hides the
/// message (`Message_KeepHistory` on, `Message_ShowDeletedStatus` off):
/// every `chat.syncMessages` answer replaces the open timeline.
fn setup_keep_history(name: &str) -> Setup {
    let s = setup_with(name, |m| {
        m.set_setting("Message_KeepHistory", json!(true));
        m.set_setting("Message_ShowDeletedStatus", json!(false));
        let mut sub = subscription(MAIN);
        sub["unread"] = json!(0);
        sub["alert"] = json!(false);
        sub["ls"] = json!(iso(T0 + 119_500));
        m.route(
            "GET",
            "/api/v1/subscriptions.get",
            Reply::json(
                200,
                json!({"update": subscriptions_with(sub), "remove": [], "success": true}),
            ),
        );
    });
    s.rk.set_mark_read_on_open(false);
    s.rooms.answer_syncs(&s.mock);
    s
}

/// On such a server the answer (nothing) replaces the timeline, so the
/// room waits under row (b) when it arrives; once its first page is back,
/// an unread count is marked. Seen to catch: see the tests above.
#[test]
fn counted_state_answered_with_a_reset_is_marked_after_the_page() {
    let s = setup_keep_history("read-b-count-answer-reset");
    let (room, obs) = opened(&s, MAIN);
    let epoch = obs.wait_timeline("the first page", first_page).epoch;
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    stream_sub(&s.mock, count_sub(T0 + 600_001));
    wait_until("the question", || syncs_of(&s.mock, MAIN) == 1);
    obs.wait_timeline("the timeline loaded again", |t| {
        t.epoch != epoch && first_page(t)
    });
    report(&room, 108..120);
    wait_reads(&s.mock, MAIN, 1);
}

/// The same with an alert only: marked once the page is back. Seen to
/// catch: no reload after an answer that replaced the timeline (the room
/// waits under row (b) for ever).
#[test]
fn alert_answered_with_a_reset_is_marked_after_the_page() {
    let s = setup_keep_history("read-b-alert-answer-reset");
    let (room, obs) = opened(&s, MAIN);
    let epoch = obs.wait_timeline("the first page", first_page).epoch;
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    stream_sub(&s.mock, alert_sub(T0 + 600_001));
    wait_until("the question", || syncs_of(&s.mock, MAIN) == 1);
    obs.wait_timeline("the timeline loaded again", |t| {
        t.epoch != epoch && first_page(t)
    });
    wait_reads(&s.mock, MAIN, 1);
}

/// A question failed; the room is hidden and shown again (a new viewing, no
/// sync): it asks again, and the empty answer marks it. Seen to catch: a
/// failed answer counted as nothing to load (the room marked at the show
/// without a second question), and `failed` kept at a new viewing (no
/// second question).
#[test]
fn failed_question_is_asked_again_when_shown() {
    let s = setup_read("read-b-question-failed-shown");
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    s.rooms.sync_fail.store(1, Ordering::SeqCst);
    stream_sub(&s.mock, alert_sub(T0 + 600_001));
    wait_until("the first question", || syncs_of(&s.mock, MAIN) == 1);
    no_more_reads(&s.mock, &room, MAIN, 0);
    room.set_visible(false);
    room.set_visible(true);
    wait_until("the second question", || syncs_of(&s.mock, MAIN) == 2);
    wait_reads(&s.mock, MAIN, 1);
}

/// A host that begins a new viewing while the room asks the server: the
/// question goes on and its answer marks the room; one that failed is asked
/// again. Seen to catch: the question dropped when a handle hides, and `failed`
/// kept at a renewed viewing.
#[test]
fn a_renewed_viewing_keeps_the_question() {
    for fails in [false, true] {
        let s = setup_read(&format!("read-b-question-renewed-{fails}"));
        let (room, obs) = opened(&s, MAIN);
        room.set_visible(true);
        report(&room, 108..120);
        no_more_reads(&s.mock, &room, MAIN, 0);
        let answer = Gate::new();
        if fails {
            s.rooms.sync_fail.store(1, Ordering::SeqCst);
        } else {
            *s.rooms.sync_gate.lock().unwrap() = Some(answer.clone());
        }
        stream_sub(&s.mock, alert_sub(T0 + 600_001));
        wait_until("the question", || syncs_of(&s.mock, MAIN) == 1);
        no_more_reads(&s.mock, &room, MAIN, 0);
        let asks = |t: &TimelineSnapshot| t.reading == RoomReading::AskingServer;
        let viewing = obs.wait_timeline("the wait", asks).viewing;
        room.renew_viewing();
        obs.wait_timeline("a new viewing", |t| t.viewing > viewing);
        if fails {
            wait_until("asked again", || syncs_of(&s.mock, MAIN) == 2);
        } else {
            no_more_reads(&s.mock, &room, MAIN, 0);
            assert_eq!(syncs_of(&s.mock, MAIN), 1, "one question");
            answer.open();
        }
        wait_reads(&s.mock, MAIN, 1);
        assert_eq!(syncs_of(&s.mock, MAIN), if fails { 2 } else { 1 });
    }
}

/// A question failed for one state; a different state that comes later is
/// asked about at once (not only at the next occasion), and its empty
/// answer marks. Seen to catch: a failed state blocking every later one.
#[test]
fn new_state_after_a_failed_question_is_asked_about() {
    let s = setup_read("read-b-question-failed-new-state");
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    s.rooms.sync_fail.store(1, Ordering::SeqCst);
    stream_sub(&s.mock, alert_sub(T0 + 600_001));
    wait_until("the first question", || syncs_of(&s.mock, MAIN) == 1);
    no_more_reads(&s.mock, &room, MAIN, 0);
    stream_sub(&s.mock, count_sub(T0 + 600_002));
    wait_until("the second question", || syncs_of(&s.mock, MAIN) == 2);
    wait_reads(&s.mock, MAIN, 1);
}

/// A hidden room asks nothing; shown again, it asks and is marked. Seen to
/// catch: a question while no handle is visible.
#[test]
fn hidden_room_asks_nothing() {
    let s = setup_read("read-b-hidden-asks-nothing");
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    room.set_visible(false);
    stream_sub(&s.mock, alert_sub(T0 + 600_001));
    s.rec.wait_list("MAIN alert", main_marked);
    no_more_reads(&s.mock, &room, MAIN, 0);
    assert_eq!(syncs_of(&s.mock, MAIN), 0, "asked while hidden");
    room.set_visible(true);
    wait_reads(&s.mock, MAIN, 1);
    assert_eq!(syncs_of(&s.mock, MAIN), 1);
}

/// The user's own message (stamped after bob's) is reported first; bob's
/// subscription change comes before his message, and the question brings
/// it below the newest report: the range starts over, and nothing is marked
/// until bob's row is reported. Seen to catch: the answer applied without
/// `room_filled` (the room marked without bob's row).
#[test]
fn answer_filling_below_the_newest_report_restarts_the_range() {
    let s = setup_read("read-b-answer-fills");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    let own = json!({
        "_id": "m-own", "rid": MAIN, "msg": "mine",
        "ts": {"$date": T0 + 600_500}, "_updatedAt": {"$date": T0 + 600_500},
        "u": {"_id": UID, "username": "alice", "name": "Alice"},
    });
    push_message(&s.mock, own);
    obs.wait_timeline("the own message", |t| row(t, "m-own").is_some());
    shown(&room, "m-own");
    store(
        &s,
        MAIN,
        T0 + 600_000,
        message(MAIN, "m-bob", T0 + 600_000, (BOB, "bob"), "link"),
    );
    stream_sub(&s.mock, alert_sub(T0 + 600_600));
    obs.wait_timeline("bob's message", |t| row(t, "m-bob").is_some());
    no_more_reads(&s.mock, &room, MAIN, 0);
    shown(&room, "m-bob");
    wait_reads(&s.mock, MAIN, 1);
}

/// A room detached while its question is in flight and opened again: the
/// new room asks again; the old answer, made before bob's message was
/// stored, is dropped (it would mark the reopened room without that
/// message). Seen to catch: an answer taken without its question's number
/// being checked.
#[test]
fn old_answer_after_a_reopen_is_dropped() {
    let s = setup_read("read-b-question-reopen");
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    let first = Gate::new();
    *s.rooms.sync_gate.lock().unwrap() = Some(first.clone());
    stream_sub(&s.mock, alert_sub(T0 + 600_001));
    wait_until("the first question", || syncs_of(&s.mock, MAIN) == 1);
    room.detach();
    let pages = history_requests(&s.mock);
    let page = Gate::new();
    *s.rooms.history_gate.lock().unwrap() = Some(page.clone());
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    room.set_visible(true);
    wait_until("the reopened room's page", || {
        history_requests(&s.mock) > pages
    });
    // Bob's message comes after that page was made, with its own state.
    store(
        &s,
        MAIN,
        T0 + 600_100,
        message(MAIN, "m-bob", T0 + 600_100, (BOB, "bob"), "new"),
    );
    stream_sub(&s.mock, alert_sub(T0 + 600_101));
    no_more_reads(&s.mock, &room, MAIN, 0);
    let second = Gate::new();
    *s.rooms.sync_gate.lock().unwrap() = Some(second.clone());
    page.open();
    obs.wait_timeline("the first page", first_page);
    wait_until("the second question", || syncs_of(&s.mock, MAIN) == 2);
    first.open();
    no_more_reads(&s.mock, &room, MAIN, 0);
    second.open();
    obs.wait_timeline("bob's message", |t| row(t, "m-bob").is_some());
    no_more_reads(&s.mock, &room, MAIN, 0);
    shown(&room, "m-bob");
    wait_reads(&s.mock, MAIN, 1);
}

/// A favourite toggled (a subscription change that leaves the read
/// position, the count and the alert as they were) while the room waits
/// after a failed question asks nothing new; the next occasion (shown
/// again) does. Seen to catch: the subscription's `_updatedAt` in the
/// unread state (a second question at the toggle).
#[test]
fn favourite_toggled_while_the_room_waits_asks_nothing_new() {
    let s = setup_read("read-b-question-favourite");
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    s.rooms.sync_fail.store(1, Ordering::SeqCst);
    stream_sub(&s.mock, alert_sub(T0 + 600_001));
    wait_until("the question", || syncs_of(&s.mock, MAIN) == 1);
    no_more_reads(&s.mock, &room, MAIN, 0);
    let mut sub = alert_sub(T0 + 600_002);
    sub["f"] = json!(true);
    stream_sub(&s.mock, sub);
    s.rec.wait_list("the favourite", main_is_favorite);
    no_more_reads(&s.mock, &room, MAIN, 0);
    assert_eq!(syncs_of(&s.mock, MAIN), 1, "a question for the favourite");
    room.set_visible(false);
    room.set_visible(true);
    wait_until("the question after the show", || {
        syncs_of(&s.mock, MAIN) == 2
    });
    wait_reads(&s.mock, MAIN, 1);
}

/// The grace period of the tests below: long enough that its real timer
/// never fires while a test runs; the tests move the clock instead.
const GRACE: Duration = Duration::from_secs(600);

/// `setup_read` with the grace period [`GRACE`].
fn setup_grace(name: &str) -> Setup {
    let s = setup_read(name);
    s.account.set_unexplained_grace_for_tests(GRACE);
    s
}

/// The grace periods `sid` started (one per unexplained state).
fn periods(logs: &Logs, sid: &str) -> usize {
    log_count(logs, sid, "the unread state waits for its message")
}

/// Moves the rooms' clock of `s` ahead by `by`; `room`'s barrier then
/// shows that the actor took it.
fn advance(s: &Setup, room: &Arc<Room>, by: Duration) {
    s.account.advance_reading_clock_for_tests(by);
    let r = room.clone();
    let barrier = call(
        "retry_send",
        async move { r.retry_send("none".into()).await },
    );
    assert!(matches!(barrier, Err(FfiError::InvalidArgument { .. })));
}

/// A message as Rocket.Chat sends it (stored, its subscription change, the
/// message): the message arrives within the grace period, explains the
/// state, and no question is asked, also once the period would have
/// ended. Seen to catch: no grace period (a question at the subscription
/// change).
#[test]
fn message_within_the_grace_period_asks_nothing() {
    let logs = logs();
    let s = setup_grace("read-b-grace-message");
    let sid = s.account.server_id();
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    store(
        &s,
        MAIN,
        T0 + 600_000,
        message(MAIN, "m-new", T0 + 600_000, (BOB, "bob"), "new"),
    );
    stream_sub(&s.mock, alert_sub(T0 + 600_001));
    wait_until("the grace period", || periods(&logs, &sid) == 1);
    no_more_reads(&s.mock, &room, MAIN, 0);
    assert_eq!(syncs_of(&s.mock, MAIN), 0, "asked within the period");
    push_message(&s.mock, live_message(MAIN, "m-new", T0 + 600_000, "new"));
    obs.wait_timeline("the message", |t| row(t, "m-new").is_some());
    advance(&s, &room, 2 * GRACE);
    no_more_reads(&s.mock, &room, MAIN, 0);
    assert_eq!(syncs_of(&s.mock, MAIN), 0, "asked after the message came");
    shown(&room, "m-new");
    wait_reads(&s.mock, MAIN, 1);
    assert_eq!(syncs_of(&s.mock, MAIN), 0);
}

/// The row was on screen before the server counted it (the page of a room
/// opened from a notification can come first). A message that names the person
/// is the one counted then: the room is marked at once, also for whoever leaves
/// it a second later. After a plain one the number tells of another message, and
/// the room waits for that. Seen to catch: the subscription's number alone taken
/// for what was seen (it waits in both).
#[test]
fn a_row_seen_before_it_is_counted_is_not_waited_for() {
    let logs = logs();
    for named in [true, false] {
        let s = setup_b(&format!("read-b-seen-first-{named}"));
        s.account.set_unexplained_grace_for_tests(GRACE);
        let sid = s.account.server_id();
        let ts = T0 + 200_000;
        let mut early = message(QUIET, "early", ts, (BOB, "bob"), "new");
        if named {
            early["mentions"] = json!([{"_id": UID, "username": "alice"}]);
        }
        store(&s, QUIET, ts, early);
        let (room, obs) = opened(&s, QUIET);
        room.set_visible(true);
        obs.wait_timeline("the message", |t| row(t, "early").is_some());
        shown(&room, "early");
        no_more_reads(&s.mock, &room, QUIET, 0);
        // Another change of the room that comes first says nothing of it.
        let mut sub = sub_event(QUIET);
        sub["f"] = json!(true);
        sub["_updatedAt"] = json!({"$date": ts + 1});
        stream_sub(&s.mock, sub);
        s.rec.wait_list("the favourite", |l| {
            l.sections
                .iter()
                .flat_map(|s| &s.rooms)
                .any(|r| r.rid == QUIET && r.favorite)
        });
        count_one_more(&s.mock, QUIET, ts + 1, T0 + 10_000);
        if named {
            read_along(&s, &room, QUIET, 1);
            assert_eq!(periods(&logs, &sid), 0);
        } else {
            wait_until("the grace period", || periods(&logs, &sid) == 1);
            no_more_reads(&s.mock, &room, QUIET, 0);
        }
    }
}

/// An alert whose message was deleted at once: nothing comes within the
/// grace period, which then ends and asks once; the empty answer marks the
/// room, and no more questions follow. Seen to catch: a question before
/// the period ended, a period that never ends (no question), and more than
/// one question or a new period for the state its question asks about.
#[test]
fn grace_period_ending_asks_once() {
    let logs = logs();
    let s = setup_grace("read-b-grace-ends");
    let sid = s.account.server_id();
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    stream_sub(&s.mock, alert_sub(T0 + 600_001));
    wait_until("the grace period", || periods(&logs, &sid) == 1);
    advance(&s, &room, GRACE / 2);
    no_more_reads(&s.mock, &room, MAIN, 0);
    assert_eq!(syncs_of(&s.mock, MAIN), 0, "asked before the period ended");
    advance(&s, &room, GRACE - GRACE / 2);
    wait_until("the question", || syncs_of(&s.mock, MAIN) == 1);
    wait_reads(&s.mock, MAIN, 1);
    advance(&s, &room, 2 * GRACE);
    no_more_reads(&s.mock, &room, MAIN, 1);
    assert_eq!(syncs_of(&s.mock, MAIN), 1, "asked again");
    assert_eq!(periods(&logs, &sid), 1, "a period while its question ran");
}

/// A second unread state within the grace period (an alert, then an unread
/// count) restarts it: the question goes out a full period after the
/// second state, not after the first. Seen to catch: a period kept across
/// a new state (asked too early).
#[test]
fn second_state_within_the_grace_period_restarts_it() {
    let logs = logs();
    let s = setup_grace("read-b-grace-restart");
    let sid = s.account.server_id();
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    stream_sub(&s.mock, alert_sub(T0 + 600_001));
    wait_until("the grace period", || periods(&logs, &sid) == 1);
    advance(&s, &room, GRACE * 2 / 3);
    stream_sub(&s.mock, count_sub(T0 + 600_002));
    wait_until("the second grace period", || periods(&logs, &sid) == 2);
    advance(&s, &room, GRACE / 2);
    no_more_reads(&s.mock, &room, MAIN, 0);
    assert_eq!(
        syncs_of(&s.mock, MAIN),
        0,
        "asked before the new period ended"
    );
    advance(&s, &room, GRACE / 2);
    wait_until("the question", || syncs_of(&s.mock, MAIN) == 1);
    wait_reads(&s.mock, MAIN, 1);
    assert_eq!(syncs_of(&s.mock, MAIN), 1);
}

/// Hiding the room drops its grace period: nothing is asked while it is
/// hidden, and shown again it starts a new period (nothing asked at the
/// show), whose end asks. Seen to catch: a period kept while the room is
/// hidden (a question at once when it is shown again).
#[test]
fn hiding_the_room_drops_its_grace_period() {
    let logs = logs();
    let s = setup_grace("read-b-grace-hidden");
    let sid = s.account.server_id();
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    stream_sub(&s.mock, alert_sub(T0 + 600_001));
    wait_until("the grace period", || periods(&logs, &sid) == 1);
    room.set_visible(false);
    advance(&s, &room, 2 * GRACE);
    no_more_reads(&s.mock, &room, MAIN, 0);
    assert_eq!(syncs_of(&s.mock, MAIN), 0, "asked while hidden");
    room.set_visible(true);
    wait_until("a new grace period", || periods(&logs, &sid) == 2);
    no_more_reads(&s.mock, &room, MAIN, 0);
    assert_eq!(syncs_of(&s.mock, MAIN), 0, "asked when shown again");
    advance(&s, &room, GRACE);
    wait_until("the question", || syncs_of(&s.mock, MAIN) == 1);
    wait_reads(&s.mock, MAIN, 1);
}

/// A favourite toggled within the grace period leaves the unread state as
/// it was: the period goes on and ends a full period after the alert, and
/// no other starts. Seen to catch: the subscription's `_updatedAt` in the
/// unread state (the period restarted at the toggle), and a new period
/// for the state whose question is in flight.
#[test]
fn favourite_toggled_within_the_grace_period_keeps_it() {
    let logs = logs();
    let s = setup_grace("read-b-grace-favourite");
    let sid = s.account.server_id();
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    stream_sub(&s.mock, alert_sub(T0 + 600_001));
    wait_until("the grace period", || periods(&logs, &sid) == 1);
    advance(&s, &room, GRACE * 2 / 3);
    let mut sub = alert_sub(T0 + 600_002);
    sub["f"] = json!(true);
    stream_sub(&s.mock, sub);
    s.rec.wait_list("the favourite", main_is_favorite);
    advance(&s, &room, GRACE / 2);
    wait_until("the question", || syncs_of(&s.mock, MAIN) == 1);
    assert_eq!(periods(&logs, &sid), 1, "a period for the favourite");
    wait_reads(&s.mock, MAIN, 1);
}

/// A busy channel the user reads along: ten messages, each as Rocket.Chat
/// sends it (stored, its subscription change, the message a moment later),
/// each reported and marked. No question goes out, only the ten marks.
/// Seen to catch: no grace period (one `chat.syncMessages` per message).
#[test]
fn busy_visible_room_asks_nothing() {
    let s = setup_grace("read-b-grace-busy");
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    let mut ls = T0 + 119_500;
    for k in 0..10i64 {
        let ts = T0 + 600_000 + k * 10_000;
        let id = format!("m-busy{k}");
        store(&s, MAIN, ts, message(MAIN, &id, ts, (BOB, "bob"), "busy"));
        let mut sub = alert_sub(ts + 1);
        sub["ls"] = json!({"$date": ls});
        stream_sub(&s.mock, sub);
        wait_until("MAIN alert", || main_marked(&s.account.room_list()));
        advance(&s, &room, Duration::from_millis(500));
        push_message(&s.mock, live_message(MAIN, &id, ts, "busy"));
        obs.wait_timeline("the message", |t| row(t, &id).is_some());
        let n = reads_of(&s.mock, MAIN);
        shown(&room, id.clone());
        wait_until("the read mark", || reads_of(&s.mock, MAIN) > n);
        ls = ts + 5;
        read_upto(&s.mock, MAIN, ls, ts + 6);
        wait_until("MAIN read", || !main_marked(&s.account.room_list()));
        advance(&s, &room, Duration::from_secs(9));
    }
    advance(&s, &room, 2 * GRACE);
    no_more_reads(&s.mock, &room, MAIN, reads_of(&s.mock, MAIN));
    assert!(reads_of(&s.mock, MAIN) >= 10);
    assert_eq!(syncs_of(&s.mock, MAIN), 0, "questions");
}

/// The real timer alone ends the grace period (no clock moved, no other
/// event): the question goes out and the empty answer marks. Without it a
/// quiet room would wait with no end, and every test that moves the clock
/// itself would still pass.
#[test]
fn real_timer_ends_the_grace_period() {
    let s = setup_read("real-timer");
    s.account
        .set_unexplained_grace_for_tests(Duration::from_millis(200));
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    report(&room, 108..120);
    no_more_reads(&s.mock, &room, MAIN, 0);
    stream_sub(&s.mock, alert_sub(T0 + 600_001));
    wait_until("the question after the real timer", || {
        syncs_of(&s.mock, MAIN) == 1
    });
    wait_reads(&s.mock, MAIN, 1);
}
