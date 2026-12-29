//! Reports and blocks (`Room.report_message`, `Room.report_author`,
//! `Account.report_user`, `MemberAction::Block`/`Unblock`, `UserCard.block`,
//! `UserCard.can_report`, `report_max_chars`) and the mark on the rows of
//! ignored and blocked authors (`MessageRow.collapsed`), against the mock
//! server with the rooms of `support/rooms.rs` and a direct room with bob.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use rustket_ffi::{
    BlockAction, Collapsed, FfiError, MessageAction, Refusal, Room, SendAvailability,
    TimelineSnapshot, report_max_chars,
};
use serde_json::{Value, json};
use support::account::*;
use support::details::*;
use support::find::{Scripted, serve_rooms};
use support::mock_rc::{Gate, MockRc, Reply, UID, method_path, outcomes};
use support::rooms::*;

/// Bounds a window in which something must not happen.
const QUIET_WINDOW: Duration = Duration::from_millis(300);

/// Alice's direct room with bob.
const DM: &str = "r-dm-bob";

const REPORT_MESSAGE: &str = "/api/v1/chat.reportMessage";
const REPORT_USER: &str = "/api/v1/moderation.reportUser";
const BLOCK: &str = "/api/v1/im.blockUser";

/// A description that must never reach a log line, an error or a snapshot.
const SECRET: &str = "Mallory-Secret-7731 harassed me";

struct Routes {
    report_message: Arc<Scripted>,
    report_user: Arc<Scripted>,
    block: Arc<Scripted>,
    details: DetailsRoutes,
}

fn ok() -> Reply {
    Reply::json(200, json!({"success": true}))
}

fn dm_sub() -> Value {
    let mut s = sub(DM, "d", 0, None);
    s["name"] = json!("bob");
    s["fname"] = json!("Bob");
    s
}

fn dm_room() -> Value {
    room(
        DM,
        "d",
        json!({"usernames": ["alice", "bob"], "uids": [UID, BOB], "usersCount": 2}),
    )
}

/// Signs in on a server of version `version` (the mock's 8.9 when `None`),
/// with the rooms of `support::rooms` and [`DM`] (two messages of bob, one
/// of alice).
fn world(name: &str, version: Option<&'static str>) -> (Setup, Routes) {
    world_with(name, version, Vec::new(), Vec::new())
}

/// [`world`] with more subscriptions `subs` and room records `records` (a
/// subscription without its record is served so).
fn world_with(
    name: &str,
    version: Option<&'static str>,
    subs: Vec<Value>,
    records: Vec<Value>,
) -> (Setup, Routes) {
    let s = setup_with(name, move |mock| {
        let subs = [subscriptions(), vec![dm_sub()], subs].concat();
        let all = [rooms(), vec![dm_room()], records].concat();
        serve_rooms(mock, subs, all);
        if let Some(v) = version {
            mock.route(
                "GET",
                "/api/info",
                Reply::json(200, json!({"version": v, "success": true})),
            );
        }
        mock.route(
            "POST",
            &method_path("blockUser"),
            Reply::method_result(json!(true)),
        );
        mock.route(
            "POST",
            &method_path("unblockUser"),
            Reply::method_result(json!(true)),
        );
    });
    {
        let mut h = s.rooms.history.lock().unwrap();
        let dm = h.entry(DM.to_owned()).or_default();
        for (i, who) in [(BOB, "bob"), (UID, "alice"), (BOB, "bob")]
            .into_iter()
            .enumerate()
        {
            let ts = T0 + i as i64 * 1000;
            dm.push((ts, message(DM, &mid(DM, i), ts, who, "hi")));
        }
    }
    let routes = Routes {
        report_message: Scripted::install(&s.mock, "POST", REPORT_MESSAGE, ok()),
        report_user: Scripted::install(&s.mock, "POST", REPORT_USER, ok()),
        block: Scripted::install(&s.mock, "POST", BLOCK, ok()),
        details: DetailsRoutes::install(&s.mock),
    };
    (s, routes)
}

fn opened(s: &Setup, rid: &str, last: &str) -> (Arc<Room>, Arc<RoomRec>) {
    let obs = RoomRec::new();
    let room = open(&s.account, rid, &obs).unwrap();
    let last = last.to_owned();
    obs.wait_timeline("the room's messages", |t| row(t, &last).is_some());
    (room, obs)
}

fn report_message(room: &Arc<Room>, id: &str, text: &str) -> Result<(), FfiError> {
    let (r, id, text) = (room.clone(), id.to_owned(), text.to_owned());
    call(
        "report_message",
        async move { r.report_message(id, text).await },
    )
}

fn report_author(room: &Arc<Room>, id: &str, text: &str) -> Result<(), FfiError> {
    let (r, id, text) = (room.clone(), id.to_owned(), text.to_owned());
    call(
        "report_author",
        async move { r.report_author(id, text).await },
    )
}

fn report_user(s: &Setup, uid: &str, text: &str) -> Result<(), FfiError> {
    let (a, uid, text) = (s.account.clone(), uid.to_owned(), text.to_owned());
    call("report_user", async move { a.report_user(uid, text).await })
}

fn actions(room: &Arc<Room>, id: &str) -> Vec<MessageAction> {
    let (r, id) = (room.clone(), id.to_owned());
    call(
        "message_actions",
        async move { r.message_actions(id).await },
    )
    .unwrap()
}

fn member(room: &Arc<Room>, action: rustket_ffi::MemberAction) -> Result<(), FfiError> {
    let r = room.clone();
    call("member_action", async move {
        r.member_action(BOB.into(), "bob".into(), action).await
    })
}

fn member_in_thread(
    room: &Arc<Room>,
    action: rustket_ffi::MemberAction,
) -> std::thread::JoinHandle<Result<(), FfiError>> {
    let r = room.clone();
    std::thread::spawn(move || member(&r, action))
}

fn bob_card(s: &Setup, routes: &Routes, rid: Option<&str>) -> rustket_ffi::UserCard {
    routes.details.users_info.push(Reply::json(
        200,
        json!({"user": {"_id": BOB, "username": "bob", "name": "Bob"}, "success": true}),
    ));
    user_card_by_id(&s.account, BOB, rid).unwrap()
}

fn bodies(mock: &MockRc, path: &str) -> Vec<Value> {
    mock.requests_to("POST", path)
        .iter()
        .map(support::mock_rc::Request::json)
        .collect()
}

fn invalid(r: Result<(), FfiError>) -> bool {
    matches!(r, Err(FfiError::InvalidArgument { .. }))
}

fn refused(refusal: Refusal) -> Result<(), FfiError> {
    Err(FfiError::Refused { refusal })
}

static STAMP: AtomicI64 = AtomicI64::new(1);

/// The session's stream brings alice's subscription to `rid`, changed by
/// `change`, newer than any before.
fn sub_now(s: &Setup, rid: &str, change: impl FnOnce(&mut Value)) {
    let mut doc = if rid == DM {
        let mut d = dm_sub();
        for key in ["ts", "_updatedAt"] {
            d[key] = json!({"$date": T0 - 1_000_000});
        }
        d
    } else {
        sub_event(rid)
    };
    change(&mut doc);
    doc["_updatedAt"] = json!({"$date": T0 + STAMP.fetch_add(1, Ordering::SeqCst)});
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", doc]),
    );
}

fn collapsed(t: &TimelineSnapshot, id: &str) -> Option<Collapsed> {
    row(t, id).unwrap().collapsed
}

fn revision(t: &TimelineSnapshot, id: &str) -> u64 {
    row(t, id).unwrap().revision
}

/// The menu offers the reports on someone else's sent message, after
/// Follow (and before Delete), never on the user's own message or on a
/// system message; the bound is 2,000.
#[test]
fn the_menu_offers_the_reports() {
    use MessageAction::*;
    let (s, _routes) = world("moderation-menu", None);
    let (main, _obs) = opened(&s, MAIN, &mid(MAIN, 119));
    assert_eq!(
        actions(&main, &mid(MAIN, 119)),
        [
            React,
            ReplyInThread,
            Quote,
            CopyLink,
            Forward,
            Star,
            MarkUnread,
            Follow,
            Report,
            ReportUser
        ]
    );
    let (sys, _o) = opened(&s, SYS, &mid(SYS, 1));
    assert_eq!(actions(&sys, &mid(SYS, 1)), []);
    let (dm, _d) = opened(&s, DM, &mid(DM, 2));
    assert!(actions(&dm, &mid(DM, 0)).contains(&ReportUser));
    let own = actions(&dm, &mid(DM, 1));
    assert!(!own.contains(&Report) && !own.contains(&ReportUser));
    assert_eq!(report_max_chars(), 2000);
}

/// A report of a message, of its author and of a user from the card each
/// send exactly one request with the id and the trimmed description.
#[test]
fn reports_send_the_id_and_the_trimmed_description() {
    let (s, _routes) = world("moderation-send", None);
    let (main, _obs) = opened(&s, MAIN, &mid(MAIN, 119));
    let id = mid(MAIN, 119);
    assert_eq!(report_message(&main, &id, "  spam, again\n"), Ok(()));
    assert_eq!(
        bodies(&s.mock, REPORT_MESSAGE),
        [json!({"messageId": id, "description": "spam, again"})]
    );
    assert_eq!(report_author(&main, &id, "\tabuse "), Ok(()));
    assert_eq!(report_user(&s, BOB, " from the card "), Ok(()));
    assert_eq!(
        bodies(&s.mock, REPORT_USER),
        [
            json!({"userId": BOB, "description": "abuse"}),
            json!({"userId": BOB, "description": "from the card"}),
        ]
    );
    // The bound is inclusive, counted in characters.
    let at = "é".repeat(2000);
    assert_eq!(report_user(&s, BOB, &at), Ok(()));
    assert_eq!(bodies(&s.mock, REPORT_USER).len(), 3);
}

/// Refused before anything goes out: an empty description, one over the
/// bound, the user's own message or id, a message the menu does not offer
/// it for, an id that is no row.
#[test]
fn refusals_send_nothing() {
    let (s, _routes) = world("moderation-refused", None);
    let (main, _obs) = opened(&s, MAIN, &mid(MAIN, 119));
    let id = mid(MAIN, 119);
    let over = "x".repeat(2001);
    assert!(invalid(report_message(&main, &id, " \n\t ")));
    assert!(invalid(report_message(&main, &id, &over)));
    assert!(invalid(report_author(&main, &id, "")));
    assert!(invalid(report_user(&s, BOB, &over)));
    assert!(invalid(report_user(&s, "", "spam")));
    assert!(invalid(report_user(&s, &"u".repeat(256), "spam")));
    assert_eq!(report_user(&s, UID, "me"), refused(Refusal::NotAllowed));
    assert_eq!(
        report_message(&main, "no-such-id", "spam"),
        refused(Refusal::MessageGone)
    );
    // A message of another room on this room's handle.
    assert_eq!(
        report_message(&main, &mid(DM, 0), "spam"),
        refused(Refusal::MessageGone)
    );
    assert_eq!(
        report_author(&main, &mid(DM, 0), "spam"),
        refused(Refusal::MessageGone)
    );
    let (dm, _d) = opened(&s, DM, &mid(DM, 2));
    assert_eq!(
        report_message(&dm, &mid(DM, 1), "mine"),
        refused(Refusal::NotAllowed)
    );
    assert_eq!(
        report_author(&dm, &mid(DM, 1), "mine"),
        refused(Refusal::NotAllowed)
    );
    let (sys, _o) = opened(&s, SYS, &mid(SYS, 1));
    assert_eq!(
        report_message(&sys, &mid(SYS, 1), "join"),
        refused(Refusal::NotAllowed)
    );
    std::thread::sleep(QUIET_WINDOW);
    assert!(s.mock.requests_to("POST", REPORT_MESSAGE).is_empty());
    assert!(s.mock.requests_to("POST", REPORT_USER).is_empty());
}

/// A second report of the same target while one runs is refused with
/// nothing sent (a user reported from a message and from the card is one
/// target); another target goes out.
#[test]
fn a_second_report_in_flight_sends_nothing() {
    let (s, routes) = world("moderation-in-flight", None);
    let (main, _obs) = opened(&s, MAIN, &mid(MAIN, 119));
    let id = mid(MAIN, 119);
    let gate = Gate::new();
    routes.report_message.push(ok().held(&gate));
    routes.report_user.push(ok().held(&gate));
    let r = main.clone();
    let (first_id, first_user) = (id.clone(), id.clone());
    let first = begun(async move { r.report_message(first_id, "one".into()).await });
    let r = main.clone();
    let author = begun(async move { r.report_author(first_user, "one".into()).await });
    s.mock.wait_request(|r| r.is("POST", REPORT_MESSAGE));
    s.mock.wait_request(|r| r.is("POST", REPORT_USER));
    assert!(invalid(report_message(&main, &id, "two")));
    assert!(invalid(report_user(&s, BOB, "two")));
    assert!(invalid(report_author(&main, &id, "two")));
    assert_eq!(report_message(&main, &mid(MAIN, 118), "other"), Ok(()));
    gate.open();
    assert_eq!(join_within(first), Ok(()));
    assert_eq!(join_within(author), Ok(()));
    assert_eq!(s.mock.requests_to("POST", REPORT_MESSAGE).len(), 2);
    assert_eq!(s.mock.requests_to("POST", REPORT_USER).len(), 1);
    // Free again once answered.
    assert_eq!(report_user(&s, BOB, "three"), Ok(()));
}

/// A sign-out while a report is out leaves its caller waiting for the
/// server's answer; signed in again, the same target can be reported
/// meanwhile (one more request), and the old request's end changes nothing.
/// Seen red with `NotSignedIn` at the sign-out.
#[test]
fn a_sign_out_leaves_a_report_its_answer() {
    let (s, routes) = world("moderation-sign-out", None);
    let (main, _obs) = opened(&s, MAIN, &mid(MAIN, 119));
    let id = mid(MAIN, 119);
    let gate = Gate::new();
    routes.report_message.push(ok().held(&gate));
    let (r, i) = (main.clone(), id.clone());
    let first = begun(async move { r.report_message(i, "one".into()).await });
    s.mock.wait_request(|r| r.is("POST", REPORT_MESSAGE));
    let a = s.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    sign_in(&s.account, &s.rec);
    let (main, _obs) = opened(&s, MAIN, &mid(MAIN, 119));
    assert_eq!(report_message(&main, &id, "two"), Ok(()));
    assert_eq!(s.mock.requests_to("POST", REPORT_MESSAGE).len(), 2);
    assert!(!first.is_finished(), "answered before the server");
    gate.open();
    assert_eq!(join_within(first), Ok(()));
    assert_eq!(s.mock.requests_to("POST", REPORT_MESSAGE).len(), 2);
    assert_eq!(report_message(&main, &id, "three"), Ok(()));

    // An answer that is lost after the sign-out leaves it open.
    let gate = Gate::new();
    routes.report_user.push(Reply::cut().held(&gate));
    let a = s.account.clone();
    let lost = begun(async move { a.report_user(BOB.into(), "one".into()).await });
    s.mock.wait_request(|r| r.is("POST", REPORT_USER));
    let a = s.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    gate.open();
    let e = join_within(lost).unwrap_err();
    assert!(e.may_have_happened(), "{e:?}");
}

/// Each report's failure says whether it may have been filed: not after a
/// refusal, a rate limit or a request that never left; perhaps after a
/// failure of the server, an answer lost or cut, a closed room's report whose
/// answer is lost, and the account's end.
#[test]
fn a_failed_report_says_whether_it_may_have_been_filed() {
    let (s, routes) = world("moderation-outcome", None);
    let (main, _obs) = opened(&s, MAIN, &mid(MAIN, 119));
    let id = mid(MAIN, 119);
    type Report<'a> = Box<dyn Fn() -> Result<(), FfiError> + 'a>;
    let reports: [(&Arc<Scripted>, Report); 3] = [
        (
            &routes.report_message,
            Box::new(|| report_message(&main, &id, "x")),
        ),
        (
            &routes.report_user,
            Box::new(|| report_author(&main, &id, "x")),
        ),
        (&routes.report_user, Box::new(|| report_user(&s, BOB, "x"))),
    ];
    for (n, (route, report)) in reports.iter().enumerate() {
        for (reply, open) in outcomes() {
            route.push(reply);
            let e = report().unwrap_err();
            assert_eq!(e.may_have_happened(), open, "{n}: {e:?}");
        }
    }
    let gate = Gate::new();
    routes.report_message.push(Reply::cut().held(&gate));
    let (r, i) = (main.clone(), id.clone());
    let closed = begun(async move { r.report_message(i, "x".into()).await });
    wait_until("the report", || {
        s.mock.requests_to("POST", REPORT_MESSAGE).len() == outcomes().len() + 1
    });
    main.detach();
    gate.open();
    let e = join_within(closed).unwrap_err();
    assert!(e.may_have_happened(), "{e:?}");

    let gate = Gate::new();
    routes.report_user.push(ok().held(&gate));
    let sent = s.mock.requests_to("POST", REPORT_USER).len();
    let a = s.account.clone();
    let stopped = begun(async move { a.report_user(BOB.into(), "x".into()).await });
    wait_until("the report", || {
        s.mock.requests_to("POST", REPORT_USER).len() == sent + 1
    });
    let (rk, sid) = (s.rk.clone(), s.account.server_id());
    call("remove_server", async move { rk.remove_server(sid).await }).unwrap();
    assert_eq!(join_within(stopped), Err(FfiError::AccountStopped));
    assert!(FfiError::AccountStopped.may_have_happened());
    gate.open();

    let (s, _routes) = world("moderation-closed-port", None);
    let (main, _obs) = opened(&s, MAIN, &id);
    s.mock.close();
    for r in [
        report_message(&main, &id, "x"),
        report_author(&main, &id, "x"),
        report_user(&s, BOB, "x"),
    ] {
        assert_eq!(r, Err(FfiError::NotConnected));
    }
}

/// While the app is suspended a report is `NotConnected` and nothing goes
/// out.
#[test]
fn a_suspended_app_sends_no_report() {
    let (s, _routes) = world("moderation-suspended", None);
    let (main, _obs) = opened(&s, MAIN, &mid(MAIN, 119));
    let rk = s.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
    assert_eq!(report_user(&s, BOB, "spam"), Err(FfiError::NotConnected));
    assert_eq!(
        report_message(&main, &mid(MAIN, 119), "spam"),
        Err(FfiError::NotConnected)
    );
    std::thread::sleep(QUIET_WINDOW);
    assert!(s.mock.requests_to("POST", REPORT_USER).is_empty());
    assert!(s.mock.requests_to("POST", REPORT_MESSAGE).is_empty());
}

/// A thread's handle reports only the messages it holds: a message of the
/// room outside the thread is `MessageGone`, nothing sent.
#[test]
fn a_thread_handle_reports_only_its_rows() {
    let (s, _t) = thread_setup("moderation-thread-report");
    let reports = Scripted::install(&s.mock, "POST", REPORT_MESSAGE, ok());
    let tobs = RoomRec::new();
    let thread = open_thread(&s.account, THREADS, &mid(THREADS, 0), &tobs).unwrap();
    tobs.wait_timeline("the replies", |t| row(t, &mid(THREADS, 59)).is_some());
    assert_eq!(
        report_message(&thread, &mid(MAIN, 119), "spam"),
        refused(Refusal::MessageGone)
    );
    std::thread::sleep(QUIET_WINDOW);
    assert!(s.mock.requests_to("POST", REPORT_MESSAGE).is_empty());
    drop(reports);
}

/// A caller that stops waiting (Kotlin) does not stop its report: the
/// request goes out and runs to its end, and the target is free again.
#[test]
fn a_cancelled_caller_still_reports() {
    let (s, routes) = world("moderation-cancelled", None);
    let (main, _obs) = opened(&s, MAIN, &mid(MAIN, 119));
    let id = mid(MAIN, 119);
    let gate = Gate::new();
    routes.report_message.push(ok().held(&gate));
    let (r, i) = (main.clone(), id.clone());
    let _left =
        poll_once_and_drop_or_finish(async move { r.report_message(i, "left".into()).await });
    let sent = s.mock.wait_request(|r| r.is("POST", REPORT_MESSAGE));
    assert_eq!(sent.json(), json!({"messageId": id, "description": "left"}));
    gate.open();
    wait_until("the report's end", || {
        report_message(&main, &id, "again").is_ok()
    });
    assert_eq!(s.mock.requests_to("POST", REPORT_MESSAGE).len(), 2);
}

/// The server's refusal and a lost answer are told apart: the refusal by
/// its code, an answer that never came as an outcome not known.
#[test]
fn a_refusal_and_a_lost_answer_differ() {
    let (s, routes) = world("moderation-failures", None);
    let (main, _obs) = opened(&s, MAIN, &mid(MAIN, 119));
    let id = mid(MAIN, 119);
    routes.report_message.push(Reply::json(
        400,
        json!({"success": false, "error": "error-invalid-message_id"}),
    ));
    assert_eq!(
        report_message(&main, &id, "gone"),
        refused(Refusal::MessageGone)
    );
    routes.report_user.push(Reply::json(
        400,
        json!({"success": false, "error": "Invalid user id provided."}),
    ));
    assert_eq!(
        report_author(&main, &id, "nobody"),
        refused(Refusal::UnknownUser)
    );
    routes.report_message.push(Reply::cut());
    let lost = report_message(&main, &id, "lost");
    assert!(
        matches!(lost, Err(FfiError::Network { .. } | FfiError::Timeout)),
        "{lost:?}"
    );
    routes
        .report_user
        .push(Reply::json(502, json!({"success": false})));
    assert!(matches!(
        report_user(&s, BOB, "failed"),
        Err(FfiError::Server { .. })
    ));
}

/// The description reaches no log line (the sink flushed first), no error
/// text and no `Debug` output, whatever the call came to.
#[test]
fn the_description_is_never_logged() {
    let logs = logs();
    let (s, routes) = world("moderation-secret", None);
    let (main, _obs) = opened(&s, MAIN, &mid(MAIN, 119));
    let id = mid(MAIN, 119);
    let mut results = vec![report_message(&main, &id, SECRET)];
    routes.report_message.push(Reply::json(
        400,
        json!({"success": false, "error": SECRET, "errorType": SECRET}),
    ));
    results.push(report_message(&main, &id, SECRET));
    routes.report_user.push(Reply::cut());
    results.push(report_author(&main, &id, SECRET));
    results.push(report_user(
        &s,
        BOB,
        &format!("{SECRET}{}", "x".repeat(2000)),
    ));
    results.push(report_user(&s, UID, SECRET));
    for r in &results {
        assert!(!format!("{r:?}").contains("Mallory"), "{r:?}");
        if let Err(e) = r {
            assert!(!e.to_string().contains("Mallory"));
        }
    }
    assert_eq!(results[0], Ok(()));
    assert!(results[1].is_err() && results[2].is_err());
    let snapshot = format!("{:?}", main.snapshot());
    assert!(!snapshot.contains("Mallory"));
    logs.with_flushed(|lines| {
        assert!(
            lines.iter().all(|l| !l.contains("Mallory")),
            "a log line holds the description"
        );
    });
}

/// The card offers Block in the user's direct room with the person (and
/// Unblock once blocked), nowhere else and never on the user's own card;
/// "Report user" on anyone's card but the user's own.
#[test]
fn the_card_offers_block_and_report() {
    let (s, routes) = world("moderation-card", None);
    let card = bob_card(&s, &routes, Some(DM));
    assert_eq!(card.block, BlockAction::Block);
    assert!(card.can_report);
    assert_eq!(
        bob_card(&s, &routes, Some(MAIN)).block,
        BlockAction::NotOffered
    );
    assert_eq!(bob_card(&s, &routes, None).block, BlockAction::NotOffered);
    sub_now(&s, DM, |d| d["blocker"] = json!(true));
    wait_until("the block's mark", || {
        bob_card(&s, &routes, Some(DM)).block == BlockAction::Unblock
    });
    routes
        .details
        .users_info
        .push(captured("users_info_alice.json", ""));
    let own = user_card(&s.account, "alice", Some(DM)).unwrap();
    assert_eq!(own.block, BlockAction::NotOffered);
    assert!(!own.can_report);
}

/// Block and unblock on a server from 8.6 go out as `im.blockUser`, each
/// answered only once the subscription shows it (the composer's
/// `YouBlocked`, the card's offer turned).
#[test]
fn block_and_unblock_answer_once_the_room_shows_them() {
    use rustket_ffi::MemberAction::{Block, Unblock};
    let (s, routes) = world("moderation-block", None);
    s.account
        .set_room_action_wait_for_tests(Duration::from_secs(60));
    let (dm, _obs) = opened(&s, DM, &mid(DM, 2));
    assert_eq!(dm.snapshot().header.send, SendAvailability::Allowed);
    let blocking = member_in_thread(&dm, Block);
    s.mock.wait_request(|r| r.is("POST", BLOCK));
    // The same call while it runs joins it.
    let again = member_in_thread(&dm, Block);
    std::thread::sleep(QUIET_WINDOW);
    assert!(!blocking.is_finished(), "answered before the room shows it");
    sub_now(&s, DM, |d| d["blocker"] = json!(true));
    assert_eq!(join_within(blocking), Ok(()));
    assert_eq!(join_within(again), Ok(()));
    assert_eq!(s.mock.requests_to("POST", BLOCK).len(), 1);
    assert_eq!(dm.snapshot().header.send, SendAvailability::YouBlocked);
    assert_eq!(bob_card(&s, &routes, Some(DM)).block, BlockAction::Unblock);

    let unblocking = member_in_thread(&dm, Unblock);
    wait_until("the unblock", || {
        s.mock.requests_to("POST", BLOCK).len() == 2
    });
    std::thread::sleep(QUIET_WINDOW);
    assert!(!unblocking.is_finished());
    sub_now(&s, DM, |_| {});
    assert_eq!(join_within(unblocking), Ok(()));
    assert_eq!(dm.snapshot().header.send, SendAvailability::Allowed);
    assert_eq!(bob_card(&s, &routes, Some(DM)).block, BlockAction::Block);
    assert_eq!(
        bodies(&s.mock, BLOCK),
        [
            json!({"roomId": DM, "block": true}),
            json!({"roomId": DM, "block": false}),
        ]
    );
    assert!(
        s.mock
            .requests_to("POST", &method_path("blockUser"))
            .is_empty()
    );
    // Not offered outside the direct room.
    let (main, _o) = opened(&s, MAIN, &mid(MAIN, 119));
    assert_eq!(member(&main, Block), refused(Refusal::NotAllowed));
    assert_eq!(s.mock.requests_to("POST", BLOCK).len(), 2);
}

/// Before 8.6 the methods `blockUser` and `unblockUser` carry it; at the
/// bound (no stream's copy) the account applies the mark itself.
#[test]
fn before_8_6_the_methods_block() {
    use rustket_ffi::MemberAction::{Block, Unblock};
    let (s, routes) = world("moderation-block-old", Some("8.5.0"));
    s.account
        .set_room_action_wait_for_tests(Duration::from_millis(200));
    let (dm, _obs) = opened(&s, DM, &mid(DM, 2));
    assert_eq!(member(&dm, Block), Ok(()));
    assert_eq!(dm.snapshot().header.send, SendAvailability::YouBlocked);
    assert_eq!(bob_card(&s, &routes, Some(DM)).block, BlockAction::Unblock);
    assert_eq!(member(&dm, Unblock), Ok(()));
    assert_eq!(dm.snapshot().header.send, SendAvailability::Allowed);
    let frames = |name: &str| -> Vec<Value> {
        s.mock
            .requests_to("POST", &method_path(name))
            .iter()
            .map(|r| r.method_frame()["params"].clone())
            .collect()
    };
    assert_eq!(frames("blockUser"), [json!([{"rid": DM, "blocked": BOB}])]);
    assert_eq!(
        frames("unblockUser"),
        [json!([{"rid": DM, "blocked": BOB}])]
    );
    assert!(s.mock.requests_to("POST", BLOCK).is_empty());
}

/// A refused block leaves the composer and the card as they were.
#[test]
fn a_failed_block_changes_nothing() {
    let (s, routes) = world("moderation-block-failed", None);
    let (dm, _obs) = opened(&s, DM, &mid(DM, 2));
    routes.block.push(Reply::json(
        400,
        json!({"success": false, "error": "error-not-allowed"}),
    ));
    assert_eq!(
        member(&dm, rustket_ffi::MemberAction::Block),
        refused(Refusal::NotAllowed)
    );
    // A room that takes no block: a refusal, not an unknown room.
    routes.block.push(Reply::json(
        400,
        json!({"success": false, "error": "error-invalid-room"}),
    ));
    assert_eq!(
        member(&dm, rustket_ffi::MemberAction::Block),
        refused(Refusal::NotAllowed)
    );
    // The code in `error` with a text in `errorType`, as some answers have it.
    routes.block.push(Reply::json(
        400,
        json!({"success": false, "error": "error-invalid-room", "errorType": "Invalid room"}),
    ));
    assert_eq!(
        member(&dm, rustket_ffi::MemberAction::Block),
        refused(Refusal::NotAllowed)
    );
    // A server failure that carries the code is no refusal.
    routes.block.push(Reply::json(
        500,
        json!({"success": false, "error": "error-invalid-room"}),
    ));
    assert!(matches!(
        member(&dm, rustket_ffi::MemberAction::Block),
        Err(FfiError::Server { .. })
    ));
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(dm.snapshot().header.send, SendAvailability::Allowed);
    assert_eq!(bob_card(&s, &routes, Some(DM)).block, BlockAction::Block);
    assert_eq!(collapsed(&dm.snapshot(), &mid(DM, 0)), None);
}

/// Rows of an ignored author and of the blocked partner carry the mark,
/// which comes and goes with the subscription's `ignored` and `blocker` as
/// the stream brings them, the row's revision with it; the user's own and
/// system messages never.
#[test]
fn rows_of_ignored_and_blocked_authors_are_marked() {
    let (s, _routes) = world("moderation-marks", None);
    let (main, obs) = opened(&s, MAIN, &mid(MAIN, 119));
    let bob_row = mid(MAIN, 119);
    let before = obs.wait_timeline("unmarked", |t| collapsed(t, &bob_row).is_none());
    sub_now(&s, MAIN, |d| d["ignored"] = json!([BOB]));
    let ignored = obs.wait_timeline("ignored", |t| {
        collapsed(t, &bob_row) == Some(Collapsed::IgnoredAuthor)
    });
    assert_ne!(revision(&ignored, &bob_row), revision(&before, &bob_row));
    assert!(
        ignored
            .rows
            .iter()
            .all(|r| r.collapsed == Some(Collapsed::IgnoredAuthor))
    );
    sub_now(&s, MAIN, |d| d["ignored"] = json!([]));
    let back = obs.wait_timeline("not ignored", |t| collapsed(t, &bob_row).is_none());
    assert_eq!(revision(&back, &bob_row), revision(&before, &bob_row));
    drop(main);

    // System messages stay.
    let (_sys, sys_obs) = opened(&s, SYS, &mid(SYS, 1));
    sub_now(&s, SYS, |d| d["ignored"] = json!([BOB]));
    let t = sys_obs.wait_timeline("ignored in SYS", |t| {
        collapsed(t, &mid(SYS, 0)) == Some(Collapsed::IgnoredAuthor)
    });
    assert_eq!(collapsed(&t, &mid(SYS, 1)), None, "a join");

    // The blocked partner; alice's own message stays.
    let (_dm, dm_obs) = opened(&s, DM, &mid(DM, 2));
    let unblocked = dm_obs.wait_timeline("unmarked", |t| collapsed(t, &mid(DM, 0)).is_none());
    sub_now(&s, DM, |d| d["blocker"] = json!(true));
    let t = dm_obs.wait_timeline("blocked", |t| {
        collapsed(t, &mid(DM, 0)) == Some(Collapsed::BlockedAuthor)
    });
    assert_ne!(revision(&t, &mid(DM, 0)), revision(&unblocked, &mid(DM, 0)));
    assert_eq!(collapsed(&t, &mid(DM, 2)), Some(Collapsed::BlockedAuthor));
    assert_eq!(collapsed(&t, &mid(DM, 1)), None);
    // Blocked by the partner: nothing collapsed.
    sub_now(&s, DM, |d| d["blocked"] = json!(true));
    dm_obs.wait_timeline("blocked by bob", |t| {
        collapsed(t, &mid(DM, 0)).is_none() && t.header.send == SendAvailability::BlockedByPartner
    });
}

/// The rows of a thread carry the mark too.
#[test]
fn thread_rows_are_marked() {
    let (s, _routes) = thread_setup("moderation-thread");
    let tobs = RoomRec::new();
    let thread = open_thread(&s.account, THREADS, &mid(THREADS, 0), &tobs).unwrap();
    let reply = mid(THREADS, 59);
    tobs.wait_timeline("the replies", |t| row(t, &reply).is_some());
    sub_now(&s, THREADS, |d| d["ignored"] = json!([BOB]));
    tobs.wait_timeline("ignored in the thread", |t| {
        collapsed(t, &reply) == Some(Collapsed::IgnoredAuthor)
    });
    drop(thread);
}

/// The method's `error-invalid-room` (before 8.6) is a refusal too.
#[test]
fn a_method_block_refused_by_the_room() {
    let (s, routes) = world("moderation-block-old-refused", Some("8.5.0"));
    s.mock.route(
        "POST",
        &method_path("blockUser"),
        Reply::method_error(json!({
            "isClientSafe": true,
            "error": "error-invalid-room",
            "reason": "Invalid room",
            "errorType": "Meteor.Error"
        })),
    );
    let (dm, _obs) = opened(&s, DM, &mid(DM, 2));
    assert_eq!(
        member(&dm, rustket_ffi::MemberAction::Block),
        refused(Refusal::NotAllowed)
    );
    assert_eq!(dm.snapshot().header.send, SendAvailability::Allowed);
    assert_eq!(bob_card(&s, &routes, Some(DM)).block, BlockAction::Block);
}

/// Block is offered only where the room's record names its members: not in
/// a direct room whose record has not come (of two or of three people: the
/// subscription's name cannot tell them apart), and not for an id the
/// record's `uids` does not list; `member_action` then refuses with nothing
/// sent. The direct room with its record offers it.
#[test]
fn block_needs_the_rooms_members() {
    let bare = |rid: &str, name: &str| {
        let mut s = sub(rid, "d", 0, None);
        s["name"] = json!(name);
        s["fname"] = json!(name);
        s
    };
    // Records that list `usernames` and no `uids`.
    let named = |rid: &str, names: Value| room(rid, "d", json!({ "usernames": names }));
    let (s, routes) = world_with(
        "moderation-block-members",
        None,
        vec![
            bare("r-dm-three", "bob, carol"),
            bare("r-dm-bare", "bob"),
            bare("r-dm-two-names", "bob"),
            bare("r-dm-three-names", "bob, carol"),
            bare("r-dm-no-names", "bob"),
        ],
        vec![
            named("r-dm-two-names", json!(["alice", "bob"])),
            named("r-dm-three-names", json!(["alice", "bob", "carol"])),
            named("r-dm-no-names", json!([])),
        ],
    );
    assert_eq!(
        bob_card(&s, &routes, Some("r-dm-two-names")).block,
        BlockAction::Block
    );
    for rid in ["r-dm-three-names", "r-dm-no-names"] {
        assert_eq!(
            bob_card(&s, &routes, Some(rid)).block,
            BlockAction::NotOffered,
            "{rid}"
        );
    }
    assert_eq!(bob_card(&s, &routes, Some(DM)).block, BlockAction::Block);
    assert_eq!(
        bob_card(&s, &routes, Some("r-dm-three")).block,
        BlockAction::NotOffered
    );
    assert_eq!(
        bob_card(&s, &routes, Some("r-dm-bare")).block,
        BlockAction::NotOffered
    );
    // The partner's name with another id.
    routes.details.users_info.push(Reply::json(
        200,
        json!({"user": {"_id": "u-other", "username": "bob"}, "success": true}),
    ));
    let card = user_card_by_id(&s.account, "u-other", Some(DM)).unwrap();
    assert_eq!(card.block, BlockAction::NotOffered);
    let (dm, _obs) = opened(&s, DM, &mid(DM, 2));
    let r = dm.clone();
    let other = call("member_action", async move {
        r.member_action(
            "u-other".into(),
            "bob".into(),
            rustket_ffi::MemberAction::Block,
        )
        .await
    });
    assert_eq!(other, refused(Refusal::NotAllowed));
    std::thread::sleep(QUIET_WINDOW);
    assert!(s.mock.requests_to("POST", BLOCK).is_empty());
}
