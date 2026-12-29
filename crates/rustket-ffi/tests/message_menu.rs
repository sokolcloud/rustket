//! Pin, star, "mark unread" and forward (`Room.pin_message`, `star_message`,
//! `mark_unread`, `forward_message`, `Account.forward_targets`,
//! `open_target_for`, `SendOptions.forwarding`) against the mock server.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use rustket_ffi::{
    Account, FfiError, FindResults, ForwardedMessage, MessageAction, Refusal, Room,
    RoomListSnapshot, RoomTarget, SendOptions, TargetRooms,
};
use serde_json::{Value, json};
use support::account::*;
use support::find::{
    ARCHIVED, DM_BOB, DM_JONAS, FindRoutes, HIDDEN, WriteRoutes, extra_rooms, fixture_reply,
    install, install_writes, serve_rooms,
};
use support::mock_rc::{Gate, MockRc, Reply, UID};
use support::rooms::*;

/// How long a request that must not come is waited for.
const WINDOW: Duration = Duration::from_millis(300);

const PIN: &str = "/api/v1/chat.pinMessage";
const UNPIN: &str = "/api/v1/chat.unPinMessage";
const STAR: &str = "/api/v1/chat.starMessage";
const UNSTAR: &str = "/api/v1/chat.unStarMessage";
const UNREAD: &str = "/api/v1/subscriptions.unread";
const READ: &str = "/api/v1/subscriptions.read";

fn ok() -> Reply {
    Reply::json(200, json!({"success": true}))
}

fn failure(error_type: &str) -> Reply {
    Reply::json(
        400,
        json!({"success": false, "error": "refused [x]", "errorType": error_type}),
    )
}

fn count(mock: &MockRc, path: &str) -> usize {
    mock.requests_to("POST", path).len()
}

fn permission(id: &str) -> Value {
    json!({"_id": id, "roles": ["user"], "_updatedAt": iso(T0)})
}

/// A server that allows pins and stars.
fn allow_marks(mock: &MockRc) {
    let list: Vec<Value> = ["pin-message", "create-d", "view-d-room", "view-c-room"]
        .into_iter()
        .map(permission)
        .collect();
    mock.route(
        "GET",
        "/api/v1/permissions.listAll",
        Reply::json(200, json!({"update": list, "remove": [], "success": true})),
    );
    mock.set_setting("Message_AllowPinning", json!(true));
    mock.set_setting("Message_AllowStarring", json!(true));
}

fn actions(room: &Arc<Room>, id: &str) -> Vec<MessageAction> {
    let (r, id) = (room.clone(), id.to_owned());
    call(
        "message_actions",
        async move { r.message_actions(id).await },
    )
    .unwrap()
}

/// The pin and star entries of message `id`.
fn marks(room: &Arc<Room>, id: &str) -> Vec<MessageAction> {
    use MessageAction::*;
    let mut a = actions(room, id);
    a.retain(|a| matches!(a, Pin | Unpin | Star | Unstar));
    a
}

fn pin(room: &Arc<Room>, id: &str, on: bool) -> Result<(), FfiError> {
    let (r, id) = (room.clone(), id.to_owned());
    call("pin_message", async move { r.pin_message(id, on).await })
}

fn star(room: &Arc<Room>, id: &str, on: bool) -> Result<(), FfiError> {
    let (r, id) = (room.clone(), id.to_owned());
    call("star_message", async move { r.star_message(id, on).await })
}

fn mark_unread(room: &Arc<Room>, id: &str) -> Result<(), FfiError> {
    let (r, id) = (room.clone(), id.to_owned());
    call("mark_unread", async move { r.mark_unread(id).await })
}

fn choose(room: &Arc<Room>, id: &str) -> Result<(), FfiError> {
    let (r, id) = (room.clone(), id.to_owned());
    call(
        "forward_message",
        async move { r.forward_message(id).await },
    )
}

fn refused(r: Result<impl Sized, FfiError>) -> Refusal {
    match r {
        Err(FfiError::Refused { refusal }) => refusal,
        Err(e) => panic!("another error: {e:?}"),
        Ok(_) => panic!("not refused"),
    }
}

fn opened(s: &Setup, rid: &str) -> (Arc<Room>, Arc<RoomRec>) {
    let obs = RoomRec::new();
    let room = open(&s.account, rid, &obs).unwrap();
    obs.wait_timeline("the first page", |t| {
        t.first_page_loaded && !t.rows.is_empty()
    });
    (room, obs)
}

/// The message as the server has it with `extra`, changed at `at`.
fn record(i: usize, at: i64, extra: Value) -> Value {
    let mut m = message(
        MAIN,
        &mid(MAIN, i),
        T0 + i as i64 * 1000,
        (BOB, "bob"),
        &format!("main {i}"),
    );
    m["_updatedAt"] = json!(iso(at));
    for (k, v) in extra.as_object().unwrap() {
        m[k] = v.clone();
    }
    m
}

fn read_back(mock: &MockRc, m: Value) {
    mock.route(
        "GET",
        "/api/v1/chat.getMessage",
        Reply::json(200, json!({"message": m, "success": true})),
    );
}

// --- pin and star -------------------------------------------------------------

/// A pin and a star answer after the message has them, from the server's
/// record or, when that cannot be read, from what was asked. Seen to catch:
/// `ActDone::Flagged` applying neither.
#[test]
fn a_pin_and_a_star_show_when_the_call_answers() {
    use MessageAction::*;
    let s = setup_with("menu-marks", allow_marks);
    let (room, _obs) = opened(&s, MAIN);
    let id = mid(MAIN, 119);
    for path in [PIN, UNPIN, STAR, UNSTAR] {
        s.mock.route("POST", path, ok());
    }
    s.mock.route(
        "POST",
        PIN,
        Reply::json(
            200,
            json!({"message": message(MAIN, "sys-1", T0 + 300_000, (UID, "alice"), ""), "success": true}),
        ),
    );
    assert_eq!(marks(&room, &id), [Pin, Star]);
    // The server's record.
    read_back(
        &s.mock,
        record(
            119,
            T0 + 300_000,
            json!({"pinned": true, "pinnedBy": {"_id": UID, "username": "alice"}}),
        ),
    );
    pin(&room, &id, true).unwrap();
    assert_eq!(marks(&room, &id), [Unpin, Star]);
    let sent = s.mock.requests_to("POST", PIN);
    assert_eq!(sent[0].json(), json!({"messageId": id}));
    // No record: what was asked.
    s.mock
        .route("GET", "/api/v1/chat.getMessage", failure("error-x"));
    star(&room, &id, true).unwrap();
    assert_eq!(marks(&room, &id), [Unpin, Unstar]);
    pin(&room, &id, false).unwrap();
    star(&room, &id, false).unwrap();
    assert_eq!(marks(&room, &id), [Pin, Star]);
    assert_eq!(
        s.mock.requests_to("POST", UNSTAR)[0].json(),
        json!({"messageId": id})
    );
}

/// A refusal and a lost connection leave the message as it was. Seen to
/// catch: `ActDone::Flagged` changing the copy whatever the answer.
#[test]
fn a_refused_mark_changes_nothing() {
    use MessageAction::*;
    let s = setup_with("menu-refused", allow_marks);
    let (room, _obs) = opened(&s, MAIN);
    let id = mid(MAIN, 119);
    s.mock.route("POST", PIN, failure("error-not-allowed"));
    s.mock.route("POST", STAR, failure("error-not-allowed"));
    assert_eq!(refused(pin(&room, &id, true)), Refusal::NotAllowed);
    assert_eq!(refused(star(&room, &id, true)), Refusal::NotAllowed);
    assert_eq!(marks(&room, &id), [Pin, Star]);
    s.mock.route("POST", PIN, Reply::cut());
    s.mock.route("POST", STAR, Reply::cut());
    for r in [pin(&room, &id, true), star(&room, &id, true)] {
        assert!(matches!(r, Err(FfiError::Network { .. })), "{r:?}");
    }
    assert_eq!(marks(&room, &id), [Pin, Star]);
}

/// The connection of a pin and a star never made: `NotConnected`, and an
/// answer that was lost leaves the outcome open. Seen red with `of_action`
/// in place of `of_write` (the first). The menu offers the pin again, and a
/// second one ends well.
#[test]
fn a_mark_without_an_answer_says_whether_it_may_have_happened() {
    use MessageAction::*;
    let s = setup_with("menu-outcome", allow_marks);
    let (room, _obs) = opened(&s, MAIN);
    let id = mid(MAIN, 119);
    for path in [PIN, STAR] {
        s.mock.route("POST", path, Reply::cut());
    }
    for r in [pin(&room, &id, true), star(&room, &id, true)] {
        let e = r.unwrap_err();
        assert!(e.may_have_happened(), "{e:?}");
    }
    assert_eq!(marks(&room, &id), [Pin, Star]);
    // The server has the pin already: it answers with the message.
    let pinned = json!({"pinned": true, "pinnedBy": {"_id": UID, "username": "alice"}});
    let pinned = record(119, T0 + 300_000, pinned);
    s.mock.route(
        "POST",
        PIN,
        Reply::json(200, json!({"message": pinned, "success": true})),
    );
    read_back(&s.mock, pinned);
    pin(&room, &id, true).unwrap();
    assert_eq!(marks(&room, &id), [Unpin, Star]);
    s.mock.close();
    for r in [pin(&room, &id, false), star(&room, &id, true)] {
        assert_eq!(r, Err(FfiError::NotConnected));
    }
    assert_eq!((count(&s.mock, PIN), count(&s.mock, STAR)), (2, 1));
    assert_eq!(marks(&room, &id), [Unpin, Star]);
}

/// The server's own change comes before the answer: the newer record stays.
/// A mark that is there already (another device's) asks the server nothing.
/// Seen to catch: `set_flag` without the check of the state.
#[test]
fn the_servers_change_may_come_first() {
    use MessageAction::*;
    let s = setup_with("menu-first", allow_marks);
    let (room, obs) = opened(&s, MAIN);
    let id = mid(MAIN, 119);
    let gate = Gate::new();
    s.mock.route("POST", STAR, ok().held(&gate));
    // The late record is older than what the stream brought.
    read_back(
        &s.mock,
        record(119, T0 + 300_000, json!({"starred": [{"_id": UID}]})),
    );
    let (r, i) = (room.clone(), id.clone());
    let t = std::thread::spawn(move || star(&r, &i, true));
    wait_until("the star request", || count(&s.mock, STAR) == 1);
    push_message(
        &s.mock,
        record(
            119,
            T0 + 400_000,
            json!({"starred": [{"_id": UID}], "pinned": true, "msg": "edited since"}),
        ),
    );
    obs.wait_timeline("the change", |t| {
        row(t, &id).is_some_and(|r| format!("{:?}", r.body).contains("edited since"))
    });
    assert_eq!(marks(&room, &id), [Unpin, Unstar]);
    gate.open();
    t.join().unwrap().unwrap();
    assert_eq!(marks(&room, &id), [Unpin, Unstar]);
    // Already so.
    pin(&room, &id, true).unwrap();
    star(&room, &id, true).unwrap();
    assert_eq!((count(&s.mock, PIN), count(&s.mock, STAR)), (0, 1));
}

/// Where the list offers no pin or star, the calls refuse them before any
/// request.
#[test]
fn marks_the_list_does_not_offer_are_refused() {
    let s = setup_with("menu-off", |m| {
        m.set_setting("Message_AllowPinning", json!(false));
        m.set_setting("Message_AllowStarring", json!(false));
    });
    let (room, _obs) = opened(&s, MAIN);
    let id = mid(MAIN, 119);
    assert_eq!(marks(&room, &id), []);
    assert_eq!(refused(pin(&room, &id, true)), Refusal::NotAllowed);
    assert_eq!(refused(star(&room, &id, false)), Refusal::NotAllowed);
    assert_eq!(refused(pin(&room, "none", true)), Refusal::MessageGone);
    assert_eq!(count(&s.mock, PIN) + count(&s.mock, UNSTAR), 0);
}

// --- mark unread ----------------------------------------------------------------

fn main_marked(l: &RoomListSnapshot) -> bool {
    l.sections
        .iter()
        .flat_map(|s| &s.rooms)
        .any(|r| r.rid == MAIN && r.indicator.marked)
}

/// `MAIN`'s subscription, read up to m119, or unread from m110 on as
/// `subscriptions.unread` leaves it.
fn main_sub(unread: bool, at: i64) -> Value {
    let mut sub = subscription(MAIN);
    sub["unread"] = json!(u8::from(unread));
    sub["alert"] = json!(unread);
    sub["ls"] = json!(iso(if unread { T0 + 109_999 } else { T0 + 119_500 }));
    sub["_updatedAt"] = json!(iso(at));
    sub
}

fn serve_main(mock: &MockRc, sub: Value) {
    mock.route(
        "GET",
        "/api/v1/subscriptions.getOne",
        Reply::json(200, json!({"subscription": sub, "success": true})),
    );
    mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(
            200,
            json!({"update": subscriptions_with(sub), "remove": [], "success": true}),
        ),
    );
}

/// `MAIN` read, its marks counted; `subscriptions.unread` leaves m110 the
/// first unread.
fn setup_read(name: &str, rule_a: bool) -> Setup {
    let s = setup_with(name, |m| {
        serve_main(m, main_sub(false, T0 + 500_000));
        m.route("POST", UNREAD, ok());
    });
    s.rk.set_mark_read_on_open(rule_a);
    s.rooms.answer_syncs(&s.mock);
    s
}

/// The actor took what was asked through `room`, and no read mark beyond
/// `expected` comes.
fn no_more_reads(s: &Setup, room: &Arc<Room>, expected: usize) {
    let _ = current(room);
    std::thread::sleep(WINDOW);
    assert_eq!(count(&s.mock, READ), expected, "a read mark went out");
}

fn resyncs(mock: &MockRc) -> usize {
    mock.requests_to("GET", "/api/v1/subscriptions.get")
        .iter()
        .filter(|r| r.query_param("updatedSince").is_some())
        .count()
}

/// Everything that marks an open room read under rule A or B, on a page
/// whose room was marked unread.
fn a_room_marked_unread_stays_so(name: &str, rule_a: bool) {
    let s = setup_read(name, rule_a);
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    no_more_reads(&s, &room, 0);
    serve_main(&s.mock, main_sub(true, T0 + 600_000));
    mark_unread(&room, &mid(MAIN, 110)).unwrap();
    assert!(main_marked(&s.account.room_list()));
    assert_eq!(
        s.mock.requests_to("POST", UNREAD)[0].json(),
        json!({"firstUnreadMessage": {"_id": mid(MAIN, 110)}})
    );
    // The menu closes, the rows are laid out again, the host renews.
    room.set_visible(false);
    room.set_visible(true);
    room.renew_viewing();
    for i in 105..120 {
        shown(&room, mid(MAIN, i));
    }
    no_more_reads(&s, &room, 0);
    // A new message, counted.
    let ts = T0 + 700_000;
    s.rooms
        .history
        .lock()
        .unwrap()
        .get_mut(MAIN)
        .unwrap()
        .push((ts, message(MAIN, "m-new", ts, (BOB, "bob"), "new")));
    push_message(&s.mock, live_message(MAIN, "m-new", ts, "new"));
    obs.wait_timeline("the new message", |t| row(t, "m-new").is_some());
    shown(&room, "m-new");
    no_more_reads(&s, &room, 0);
    // A reconnect.
    let before = resyncs(&s.mock);
    s.rk.resume();
    wait_until("the resync", || resyncs(&s.mock) > before);
    no_more_reads(&s, &room, 0);
    // The app goes to the background and comes back.
    room.set_visible(false);
    let r = s.rk.clone();
    call("suspend", async move { r.suspend().await }).unwrap();
    let before = resyncs(&s.mock);
    s.rk.resume();
    room.set_visible(true);
    wait_until("the resync after the resume", || resyncs(&s.mock) > before);
    for i in 105..120 {
        shown(&room, mid(MAIN, i));
    }
    shown(&room, "m-new");
    no_more_reads(&s, &room, 0);
    assert!(main_marked(&s.account.room_list()));
    // Opened again: a new viewing.
    room.detach();
    let (again, obs) = opened(&s, MAIN);
    again.set_visible(true);
    obs.wait_timeline("the divider above m110", |t| {
        t.unread_divider_id.as_deref() == Some(mid(MAIN, 110).as_str())
    });
    if !rule_a {
        no_more_reads(&s, &again, 0);
    }
    wait_until("the read mark of the new viewing", || {
        for i in 109..120 {
            shown(&again, mid(MAIN, i));
        }
        shown(&again, "m-new");
        count(&s.mock, READ) >= 1
    });
}

/// Seen to catch, under each rule: `Handle::views` without `left` (the page
/// that stands there marks the room at the next `set_visible` or report).
#[test]
fn a_room_marked_unread_stays_so_when_its_first_unread_was_seen() {
    a_room_marked_unread_stays_so("menu-unread-b", false);
}

#[test]
fn a_room_marked_unread_stays_so_while_it_is_on_screen() {
    a_room_marked_unread_stays_so("menu-unread-a", true);
}

/// The room list shows the room unread before the server answers; a refusal
/// and a lost connection put it back, and the page reads again. Seen to
/// catch: `unread::start` without the change of the own subscription, and
/// `unread::refused` doing nothing.
#[test]
fn a_refused_mark_unread_is_put_back() {
    let s = setup_read("menu-unread-refused", true);
    let (room, obs) = opened(&s, MAIN);
    room.set_visible(true);
    for (i, reply) in [failure("error-action-not-allowed"), Reply::cut()]
        .into_iter()
        .enumerate()
    {
        let gate = Gate::new();
        s.mock.route("POST", UNREAD, reply.held(&gate));
        let r = room.clone();
        let t = std::thread::spawn(move || mark_unread(&r, &mid(MAIN, 110)));
        wait_until("the request", || count(&s.mock, UNREAD) == i + 1);
        wait_until("the room unread", || main_marked(&s.account.room_list()));
        gate.open();
        let e = t.join().unwrap().unwrap_err();
        assert!(
            matches!(
                e,
                FfiError::Refused {
                    refusal: Refusal::NotAllowed
                } | FfiError::Network { .. }
            ),
            "{e:?}"
        );
        assert!(!main_marked(&s.account.room_list()));
    }
    no_more_reads(&s, &room, 0);
    // The page counts again: what comes is read on screen (rule A).
    let ts = T0 + 700_000;
    let mut sub = sub_event(MAIN);
    sub["unread"] = json!(1);
    sub["alert"] = json!(true);
    sub["ls"] = json!({"$date": T0 + 119_500});
    sub["_updatedAt"] = json!({"$date": ts});
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", sub]),
    );
    push_message(&s.mock, live_message(MAIN, "m-new", ts, "new"));
    obs.wait_timeline("the new message", |t| row(t, "m-new").is_some());
    wait_until("the mark", || count(&s.mock, READ) == 1);
}

/// A "mark unread" whose answer was lost may have happened, one whose
/// connection was never made is `NotConnected`; the room is put back after
/// both. Seen red with `of_action` in place of `of_write` (the second).
#[test]
fn a_mark_unread_without_an_answer_says_whether_it_may_have_happened() {
    let s = setup_read("menu-unread-outcome", false);
    let (room, _obs) = opened(&s, MAIN);
    s.mock.route("POST", UNREAD, Reply::cut());
    let e = mark_unread(&room, &mid(MAIN, 110)).unwrap_err();
    assert!(e.may_have_happened(), "{e:?}");
    assert!(!main_marked(&s.account.room_list()));
    s.mock.close();
    assert_eq!(
        mark_unread(&room, &mid(MAIN, 110)),
        Err(FfiError::NotConnected)
    );
    assert!(!main_marked(&s.account.room_list()));
    assert_eq!(count(&s.mock, UNREAD), 1);
}

/// A read mark on its way when the person marks the room unread is answered
/// first; a viewing opened while the request runs marks after it. Seen to
/// catch: `Place::come` not waiting.
#[test]
fn read_marks_and_mark_unread_go_one_after_another() {
    let s = setup_with("menu-unread-order", |m| {
        m.route("POST", UNREAD, ok());
    });
    s.rooms.answer_syncs(&s.mock);
    serve_main(&s.mock, main_sub(true, T0 + 600_000));
    let reading = Gate::new();
    *s.rooms.read_gate.lock().unwrap() = Some(reading.clone());
    let (room, _obs) = opened(&s, MAIN);
    room.set_visible(true);
    wait_until("the read mark", || count(&s.mock, READ) == 1);
    let marking = Gate::new();
    s.mock.route("POST", UNREAD, ok().held(&marking));
    let r = room.clone();
    let t = std::thread::spawn(move || mark_unread(&r, &mid(MAIN, 110)));
    let _ = current(&room);
    std::thread::sleep(WINDOW);
    assert_eq!(count(&s.mock, UNREAD), 0, "sent beside the read mark");
    reading.open();
    wait_until("the request", || count(&s.mock, UNREAD) == 1);
    room.detach();
    let (again, _obs) = opened(&s, MAIN);
    again.set_visible(true);
    no_more_reads(&s, &again, 1);
    marking.open();
    t.join().unwrap().unwrap();
    wait_until("the mark of the new viewing", || count(&s.mock, READ) == 2);
}

/// Not offered and refused before any request: an own message, one of a
/// thread's page; `mark_read` on the page that was left reads the room.
#[test]
fn mark_unread_refusals_and_an_explicit_read() {
    let s = setup_read("menu-unread-refusals", false);
    ThreadRoutes::install(&s.mock, &s.rooms);
    let ts = T0 + 119_100;
    s.rooms
        .history
        .lock()
        .unwrap()
        .get_mut(MAIN)
        .unwrap()
        .push((ts, message(MAIN, "mine", ts, (UID, "alice"), "mine")));
    let (room, obs_main) = opened(&s, MAIN);
    assert_eq!(refused(mark_unread(&room, "mine")), Refusal::NotAllowed);
    assert_eq!(refused(mark_unread(&room, "none")), Refusal::MessageGone);
    let obs = RoomRec::new();
    let thread = open_thread(&s.account, THREADS, &mid(THREADS, 0), &obs).unwrap();
    obs.wait_timeline("a reply", |t| row(t, &mid(THREADS, 59)).is_some());
    assert!(!actions(&thread, &mid(THREADS, 59)).contains(&MessageAction::MarkUnread));
    assert_eq!(
        refused(mark_unread(&thread, &mid(THREADS, 59))),
        Refusal::NotAllowed
    );
    assert_eq!(count(&s.mock, UNREAD), 0);
    room.set_visible(true);
    serve_main(&s.mock, main_sub(true, T0 + 600_000));
    mark_unread(&room, &mid(MAIN, 110)).unwrap();
    mark_read(&room, false).unwrap();
    assert_eq!(count(&s.mock, READ), 1);
    // The page counts again.
    let ts = T0 + 700_000;
    let mut sub = main_sub(true, ts);
    sub["ls"] = json!(iso(T0 + 119_500));
    for key in ["ts", "_updatedAt", "ls"] {
        let ms = rocketchat::RcDate::parse_iso(sub[key].as_str().unwrap()).unwrap();
        sub[key] = json!({"$date": ms.timestamp_millis()});
    }
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", sub]),
    );
    push_message(&s.mock, live_message(MAIN, "m-new", ts, "new"));
    obs_main.wait_timeline("the new message", |t| {
        t.first_unread_id.as_deref() == Some("m-new")
    });
    // Reported again in each viewing, as a host does.
    wait_until("the mark", || {
        shown(&room, "m-new");
        count(&s.mock, READ) > 1
    });
}

// --- forward --------------------------------------------------------------------

struct Forward {
    s: Setup,
    find: FindRoutes,
    writes: Arc<WriteRoutes>,
}

fn setup_forward(name: &str) -> Forward {
    setup_forward_with(name, |_, _| {})
}

/// [`setup_forward`] with more subscriptions and rooms.
fn setup_forward_with(name: &str, more: fn(&mut Vec<Value>, &mut Vec<Value>)) -> Forward {
    let s = setup_with(name, |m| {
        allow_marks(m);
        m.set_setting("E2E_Enable", json!(true));
        let (mut subs, mut all) = extra_rooms();
        more(&mut subs, &mut all);
        serve_rooms(m, subs, all);
    });
    let find = install(&s.mock);
    let writes = install_writes(&s.mock);
    s.rec.wait_list("the first load", |l| l.loaded);
    Forward { s, find, writes }
}

fn targets(a: &Arc<Account>, text: &str, rooms: TargetRooms) -> FindResults {
    let (a, text) = (a.clone(), text.to_owned());
    call("forward_targets", async move {
        a.forward_targets(text, rooms).await
    })
    .unwrap()
}

fn rids(r: &FindResults) -> Vec<&str> {
    r.rooms.iter().map(|r| r.rid.as_str()).collect()
}

fn open_for(
    a: &Arc<Account>,
    target: RoomTarget,
    rooms: TargetRooms,
) -> Result<Arc<Room>, FfiError> {
    let a = a.clone();
    call("open_target_for", async move {
        a.open_target_for(target, rooms, RoomRec::new()).await
    })
}

fn by_rid(rid: &str) -> RoomTarget {
    RoomTarget::Room { rid: rid.into() }
}

fn person(name: &str) -> RoomTarget {
    RoomTarget::User {
        username: name.into(),
    }
}

fn forward(room: &Arc<Room>, text: &str, from: &[(&str, &str)]) -> Result<String, FfiError> {
    let (r, text) = (room.clone(), text.to_owned());
    let options = SendOptions {
        forwarding: from
            .iter()
            .map(|(rid, id)| ForwardedMessage {
                rid: (*rid).to_owned(),
                id: (*id).to_owned(),
            })
            .collect(),
        ..Default::default()
    };
    call("send", async move { r.send(text, options).await })
}

fn sent_texts(mock: &MockRc) -> Vec<String> {
    mock.requests_to("POST", "/api/v1/chat.sendMessage")
        .iter()
        .map(|r| r.json()["message"]["msg"].as_str().unwrap().to_owned())
        .collect()
}

fn row_text(row: &rustket_ffi::MessageRow) -> String {
    let rustket_ffi::MessageBody::Rich { text, .. } = &row.body else {
        panic!("{:?}", row.body);
    };
    let spans = text.blocks.iter().flat_map(|b| &b.spans);
    spans.map(|s| s.text.as_str()).collect()
}

/// The desktop's targets: no read-only, archived, encrypted or service
/// room; people from the server's search, none of its rooms. Offline the
/// user's rooms are found all the same. A text to share may go into more
/// rooms than a forwarded message. Seen to catch: `results` without the
/// rule.
#[test]
fn forward_targets_are_the_desktops() {
    let f = setup_forward("menu-targets");
    let a = &f.s.account;
    let all = targets(a, "", TargetRooms::Forward);
    let mut ids = rids(&all);
    assert_eq!(&ids[..2], [MAIN, OTHER], "unread first");
    ids.sort_unstable();
    let mut want = [MAIN, OTHER, QUIET, THREADS, SYS, JOINS, HIDDEN, DM_JONAS];
    want.sort_unstable();
    assert_eq!(ids, want);
    f.find
        .spotlight
        .push(fixture_reply("spotlight_people.json"));
    let r = targets(a, "zz", TargetRooms::Forward);
    assert!(r.complete && r.rooms.is_empty());
    assert!(r.people.iter().any(|p| p.user.username == "bob"));
    f.find.spotlight.push(fixture_reply("spotlight_rooms.json"));
    let r = targets(a, "zz", TargetRooms::Forward);
    assert!(r.rooms.is_empty(), "{:?}", rids(&r));
    f.s.mock.refuse(true);
    let r = targets(a, "quiet", TargetRooms::Forward);
    assert!(!r.complete);
    assert_eq!(rids(&r), [QUIET]);
    let write = targets(a, "", TargetRooms::Write);
    let ids = rids(&write);
    assert!(!ids.contains(&RO) && !ids.contains(&ARCHIVED), "{ids:?}");
    // No key here: nothing can be written into it yet.
    assert!(!ids.contains(&ENC), "{ids:?}");
}

/// The rule again when the target opens: a room that changed since it was
/// listed, and a new direct message the server encrypts. No handle opens.
/// Seen to catch: `open_checked` without the check.
#[test]
fn a_target_is_checked_again_when_it_opens() {
    let f = setup_forward("menu-target-check");
    let a = &f.s.account;
    let ok = open_for(a, by_rid(QUIET), TargetRooms::Forward).unwrap();
    assert_eq!(ok.rid(), QUIET);
    for rid in [ENC, RO] {
        assert_eq!(
            refused(open_for(a, by_rid(rid), TargetRooms::Forward)),
            Refusal::ForwardRefused,
            "{rid}"
        );
    }
    assert_eq!(
        refused(open_for(a, by_rid(RO), TargetRooms::Write)),
        Refusal::RoomNotWritable
    );
    assert!(matches!(
        open_for(a, by_rid(ENC), TargetRooms::Write),
        Err(FfiError::EncryptionRequired)
    ));
    for r in f.writes.rooms.lock().unwrap().iter_mut() {
        if r["_id"] == DM_BOB {
            r["encrypted"] = json!(true);
        }
    }
    assert_eq!(
        refused(open_for(a, person("bob"), TargetRooms::Forward)),
        Refusal::ForwardRefused
    );
    // A direct message that takes it opens, a hidden one shown again.
    let jonas = open_for(a, person("jonas"), TargetRooms::Forward).unwrap();
    assert_eq!(jonas.rid(), DM_JONAS);
}

/// A chosen message goes into another room as its link before the text, also
/// alone and after its room was closed. Seen to catch: `send` without
/// `actions::forwarded`.
#[test]
fn a_forwarded_message_is_sent_as_its_link() {
    let f = setup_forward("menu-forward");
    let (from, _obs) = opened(&f.s, MAIN);
    let id = mid(MAIN, 119);
    assert!(actions(&from, &id).contains(&MessageAction::Forward));
    choose(&from, &id).unwrap();
    from.detach();
    let to = open_for(&f.s.account, by_rid(QUIET), TargetRooms::Forward).unwrap();
    let address = format!(
        "{}/channel/main?msg={id}",
        f.s.mock.url().trim_end_matches('/')
    );
    // A page loaded later would bring the server's copy.
    wait_until("the first page", || to.snapshot().first_page_loaded);
    // The row on its way shows the words, or without any the address.
    for (words, shown) in [("look", "look"), (" ", address.as_str())] {
        let gate = Gate::new();
        *f.s.rooms.send_gate.lock().unwrap() = Some(gate.clone());
        let sent = forward(&to, words, &[(MAIN, &id), (MAIN, &id)]).unwrap();
        assert_eq!(row_text(row(&current(&to), &sent).unwrap()), shown);
        // Its own request takes the gate.
        wait_until("the request", || {
            f.s.rooms.send_gate.lock().unwrap().is_none()
        });
        gate.open();
    }
    let link = format!("[ ]({address})");
    wait_until("both messages", || sent_texts(&f.s.mock).len() == 2);
    let mut texts = sent_texts(&f.s.mock);
    texts.sort_unstable_by_key(|t| std::cmp::Reverse(t.len()));
    assert_eq!(texts[0], format!("{link}\nlook"));
    assert_eq!(texts[1].trim_end(), link);
    // Nothing but the forwarded message makes an empty text one to send.
    assert!(matches!(
        forward(&to, " ", &[]),
        Err(FfiError::InvalidArgument { .. })
    ));
    assert!(matches!(
        forward(&to, "/leave", &[(MAIN, &id)]),
        Err(FfiError::Refused {
            refusal: Refusal::CommandNotSent
        })
    ));
}

/// What was not chosen is not sent, nor what the room refuses by the time of
/// the send, nor a message removed or encrypted since. Seen to catch:
/// `forwarded` without the look at the copy held, and without `is_e2e` there.
#[test]
fn a_forward_is_checked_at_the_send() {
    let f = setup_forward("menu-forward-check");
    let (from, obs) = opened(&f.s, MAIN);
    let (to, to_obs) = opened(&f.s, QUIET);
    let (id, gone, sealed) = (mid(MAIN, 119), mid(MAIN, 118), mid(MAIN, 117));
    assert!(matches!(
        forward(&to, "x", &[(MAIN, &id)]),
        Err(FfiError::InvalidArgument { .. })
    ));
    choose(&from, &id).unwrap();
    choose(&from, &gone).unwrap();
    choose(&from, &sealed).unwrap();
    assert!(matches!(
        forward(&to, "x", &[(QUIET, &id)]),
        Err(FfiError::InvalidArgument { .. })
    ));
    push_message(
        &f.s.mock,
        record(118, T0 + 500_000, json!({"t": "rm", "msg": ""})),
    );
    obs.wait_timeline("the removed row", |t| {
        row(t, &gone).is_some_and(|r| matches!(r.body, rustket_ffi::MessageBody::Removed))
    });
    assert_eq!(
        refused(forward(&to, "x", &[(MAIN, &gone)])),
        Refusal::MessageGone
    );
    push_message(
        &f.s.mock,
        record(
            117,
            T0 + 600_000,
            json!({"t": "e2e", "msg": "", "content": {"algorithm": "rc.v2.aes-sha2", "ciphertext": "x"}}),
        ),
    );
    obs.wait_timeline("the encrypted row", |t| {
        row(t, &sealed)
            .is_some_and(|r| matches!(r.body, rustket_ffi::MessageBody::Encrypted { .. }))
    });
    assert_eq!(
        refused(forward(&to, "x", &[(MAIN, &sealed)])),
        Refusal::Encrypted
    );
    // The room became encrypted while the composer held the message.
    f.s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/rooms-changed"),
        json!(["updated", room_event(QUIET, json!({"encrypted": true}))]),
    );
    to_obs.wait_timeline("the encrypted room", |t| {
        t.header.send != rustket_ffi::SendAvailability::Allowed
    });
    // What any text is refused for comes before the rule for forwarding.
    assert!(matches!(
        forward(&to, "x", &[(MAIN, &id)]),
        Err(FfiError::EncryptionRequired)
    ));
    std::thread::sleep(WINDOW);
    assert!(sent_texts(&f.s.mock).is_empty());
}

/// A room that takes the user's texts but no forwarded message, an omnichannel
/// one, refuses it at the send with that reason, and takes the same text
/// without it. Seen to catch: `forwarded` without the room's rule.
#[test]
fn a_room_that_takes_no_forward_refuses_it_at_the_send() {
    const VISITOR: &str = "liv";
    let f = setup_forward_with("menu-forward-room", |subs, all| {
        subs.push(sub(VISITOR, "l", 0, None));
        all.push(room(
            VISITOR,
            "l",
            json!({"open": true, "servedBy": {"_id": UID, "username": "alice"},
                   "v": {"_id": "v1", "username": "guest-1"}}),
        ));
    });
    let (from, _obs) = opened(&f.s, MAIN);
    let to = open(&f.s.account, VISITOR, &RoomRec::new()).unwrap();
    let id = mid(MAIN, 119);
    choose(&from, &id).unwrap();
    assert_eq!(
        refused(forward(&to, "x", &[(MAIN, &id)])),
        Refusal::ForwardRefused
    );
    std::thread::sleep(WINDOW);
    assert!(sent_texts(&f.s.mock).is_empty());
    forward(&to, "x", &[]).unwrap();
    wait_until("the text alone", || sent_texts(&f.s.mock) == ["x"]);
}

/// An encrypted message is not offered, not chosen, and one that a menu
/// showed before is not sent. Seen to catch: `forwarded` taking a message
/// that was never chosen.
#[test]
fn an_encrypted_message_never_goes_into_another_room() {
    let f = setup_forward("menu-forward-e2e");
    let ts = T0 + 1000;
    let mut e2e = message(ENC, "secret", ts, (BOB, "bob"), "");
    e2e["t"] = json!("e2e");
    e2e["content"] = json!({"algorithm": "rc.v2.aes-sha2", "ciphertext": "x"});
    f.s.rooms
        .history
        .lock()
        .unwrap()
        .entry(ENC.to_owned())
        .or_default()
        .push((ts, e2e));
    let (enc, _obs) = opened(&f.s, ENC);
    assert!(!actions(&enc, "secret").contains(&MessageAction::Forward));
    assert_eq!(refused(choose(&enc, "secret")), Refusal::Encrypted);
    let (to, _obs) = opened(&f.s, QUIET);
    assert!(matches!(
        forward(&to, "x", &[(ENC, "secret")]),
        Err(FfiError::InvalidArgument { .. })
    ));
    std::thread::sleep(WINDOW);
    assert!(sent_texts(&f.s.mock).is_empty());
}

/// Neither the search text, the message nor its link reaches a log line or an
/// error of these calls.
#[test]
fn no_forwarded_text_in_errors_or_logs() {
    let logs = logs();
    let f = setup_forward("menu-forward-logs");
    const TYPED: &str = "forward-typed-51c2";
    let _ = targets(&f.s.account, TYPED, TargetRooms::Forward);
    let (from, _obs) = opened(&f.s, MAIN);
    let (to, _obs) = opened(&f.s, QUIET);
    let id = mid(MAIN, 119);
    choose(&from, &id).unwrap();
    let errors = [
        forward(&to, &format!("/{TYPED}"), &[(MAIN, &id)]).unwrap_err(),
        forward(&to, &TYPED.repeat(1000), &[(MAIN, &id)]).unwrap_err(),
        forward(&to, TYPED, &[(TYPED, TYPED)]).unwrap_err(),
    ];
    f.s.rooms.send_fail.store(1, Ordering::SeqCst);
    let _ = forward(&to, TYPED, &[(MAIN, &id)]);
    wait_log(&logs, &f.s.account.server_id(), "sending a message failed");
    let secrets = [TYPED, "main 119", "?msg="];
    let shown = errors
        .iter()
        .flat_map(|e| [format!("{e}"), format!("{e:?}")]);
    for line in shown.chain(logs.flushed()) {
        for secret in secrets {
            assert!(!line.contains(secret), "{secret} in {line}");
        }
    }
}
