//! Blocking a person from a card opened in any room (`UserCard.blocking`,
//! `Account.block_person`) against the mock server: the direct room of the
//! two found by their ids or made, the person ignored in the card's room,
//! and every way the call ends halfway.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use rustket_ffi::{
    BlockAction, BlockIgnore, BlockOutcome, Blocking, ErrorKind, FfiError, IgnoreAction, Refusal,
    UserCard,
};
use serde_json::{Value, json};
use support::account::*;
use support::details::*;
use support::find::{
    DM_BOB, Scripted, fixture_reply, permission_changed, permissions, serve_rooms,
};
use support::mock_rc::{Gate, Reply, UID, method_path, outcomes};
use support::rooms::*;

/// Bounds a window in which something must not happen.
const QUIET_WINDOW: Duration = Duration::from_millis(300);

/// Alice's direct room with bob, where the account knows one.
const DM: &str = "r-dm-bob";

const BLOCK: &str = "/api/v1/im.blockUser";
const IGNORE: &str = "/api/v1/chat.ignoreUser";
const CREATE: &str = "/api/v1/im.create";
const INFO: &str = "/api/v1/users.info";
const HIDE: &str = "/api/v1/rooms.hide";

struct Routes {
    block: Arc<Scripted>,
    ignore: Arc<Scripted>,
    create: Arc<Scripted>,
    room: Arc<Scripted>,
    hide: Arc<Scripted>,
    details: DetailsRoutes,
}

fn ok() -> Reply {
    Reply::json(200, json!({"success": true}))
}

fn failed(code: &str) -> Reply {
    Reply::json(
        400,
        json!({"success": false, "error": "a sentence", "errorType": code}),
    )
}

fn dm_sub(rid: &str, name: &str) -> Value {
    let mut s = sub(rid, "d", 0, None);
    s["name"] = json!(name);
    s["fname"] = json!(name);
    s
}

/// A direct room without a message.
fn dm_room(rid: &str, uids: Value) -> Value {
    room(
        rid,
        "d",
        json!({"usernames": ["alice", "bob"], "uids": uids, "msgs": 0}),
    )
}

fn known() -> Vec<(Value, Value)> {
    vec![(dm_sub(DM, "bob"), dm_room(DM, json!([UID, BOB])))]
}

/// `rooms.info` of the room `im.create` answers, its members `uids`.
fn made(uids: Value) -> Reply {
    Reply::json(200, json!({"room": dm_room(DM_BOB, uids), "success": true}))
}

fn user(id: &str, username: &str) -> Reply {
    Reply::json(
        200,
        json!({"user": {"_id": id, "username": username, "name": "Bob"}, "success": true}),
    )
}

/// Signs in on a server of version `version` (the mock's 8.9 when `None`)
/// that lets alice create direct rooms, with the rooms of `support::rooms`
/// and the direct rooms `direct`.
fn world(
    name: &str,
    version: Option<&'static str>,
    direct: Vec<(Value, Value)>,
) -> (Setup, Routes) {
    let s = setup_with(name, move |mock| {
        let (subs, all): (Vec<_>, Vec<_>) = direct.into_iter().unzip();
        serve_rooms(
            mock,
            [subscriptions(), subs].concat(),
            [rooms(), all].concat(),
        );
        permissions(mock, &[]);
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
    });
    let details = DetailsRoutes::install(&s.mock);
    details.users_info.set_default(user(BOB, "bob"));
    s.mock.route(
        "GET",
        "/api/v1/subscriptions.getOne",
        Reply::json(
            200,
            json!({"subscription": dm_sub(DM_BOB, "bob"), "success": true}),
        ),
    );
    let routes = Routes {
        block: Scripted::install(&s.mock, "POST", BLOCK, ok()),
        ignore: Scripted::install(&s.mock, "GET", IGNORE, ok()),
        create: Scripted::install(&s.mock, "POST", CREATE, fixture_reply("im_create_bob.json")),
        room: Scripted::install(
            &s.mock,
            "GET",
            "/api/v1/rooms.info",
            made(json!([UID, BOB])),
        ),
        hide: Scripted::install(&s.mock, "POST", HIDE, ok()),
        details,
    };
    // Without a stream's copy a step is applied by the account at once.
    s.account
        .set_room_action_wait_for_tests(Duration::from_millis(50));
    (s, routes)
}

fn block_person(
    s: &Setup,
    uid: &str,
    username: &str,
    rid: Option<&str>,
    on: bool,
) -> Result<BlockOutcome, FfiError> {
    join_within(blocking(s, uid, username, rid, on))
}

fn blocking(
    s: &Setup,
    uid: &str,
    username: &str,
    rid: Option<&str>,
    on: bool,
) -> std::thread::JoinHandle<Result<BlockOutcome, FfiError>> {
    let (a, uid, username, rid) = (
        s.account.clone(),
        uid.to_owned(),
        username.to_owned(),
        rid.map(str::to_owned),
    );
    begun(async move { a.block_person(uid, username, rid, on).await })
}

fn block_bob(s: &Setup) -> Result<BlockOutcome, FfiError> {
    block_person(s, BOB, "bob", Some(MAIN), true)
}

fn done(ignore: BlockIgnore) -> Result<BlockOutcome, FfiError> {
    Ok(BlockOutcome {
        ignore,
        failed: None,
    })
}

fn refused(refusal: Refusal) -> Result<BlockOutcome, FfiError> {
    Err(FfiError::Refused { refusal })
}

fn card(s: &Setup, rid: Option<&str>) -> UserCard {
    user_card_by_id(&s.account, BOB, rid).unwrap()
}

fn offer(action: BlockAction, ignores: bool) -> Blocking {
    Blocking { action, ignores }
}

fn ignore_offer(c: &UserCard) -> IgnoreAction {
    c.member.map_or(IgnoreAction::NotOffered, |m| m.ignore)
}

fn count(s: &Setup, method: &str, path: &str) -> usize {
    s.mock.requests_to(method, path).len()
}

fn bodies(s: &Setup, path: &str) -> Vec<Value> {
    s.mock
        .requests_to("POST", path)
        .iter()
        .map(support::mock_rc::Request::json)
        .collect()
}

/// Nothing that changes something on the server went out.
fn nothing_sent(s: &Setup) {
    std::thread::sleep(QUIET_WINDOW);
    for (method, path) in [("GET", IGNORE), ("POST", CREATE), ("POST", BLOCK)] {
        assert_eq!(count(s, method, path), 0, "{path}");
    }
}

/// Whether room `rid` is in the account's room list.
fn listed(s: &Setup, rid: &str) -> bool {
    let list = s.account.room_list();
    list.sections
        .iter()
        .flat_map(|x| &x.rooms)
        .any(|r| r.rid == rid)
}

static STAMP: AtomicI64 = AtomicI64::new(1);

/// The stream brings alice's subscription `doc`, newer than any before.
fn sub_now(s: &Setup, mut doc: Value) {
    for key in ["ts", "_updatedAt"] {
        doc[key] = json!({"$date": T0 + STAMP.fetch_add(1, Ordering::SeqCst)});
    }
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", doc]),
    );
}

/// What a card offers: the state of the direct room of the two wherever it
/// is opened; a room that has to be made only with the permission; never the
/// user's own card, never a room of several people as "the" direct room.
#[test]
fn the_card_offers_block_in_any_room() {
    let three = "r-dm-three";
    let mut group = dm_room(three, json!([UID, BOB, "u-carol"]));
    group["usernames"] = json!(["alice", "bob", "carol"]);
    let (s, r) = world(
        "block-person-card",
        None,
        [known(), vec![(dm_sub(three, "bob, carol"), group.clone())]].concat(),
    );
    let c = card(&s, Some(MAIN));
    assert_eq!(c.blocking, offer(BlockAction::Block, true));
    assert_eq!(c.block, BlockAction::NotOffered, "the direct room's own");
    assert_eq!(card(&s, None).blocking, offer(BlockAction::Block, false));
    assert_eq!(
        card(&s, Some(DM)).blocking,
        offer(BlockAction::Block, false)
    );
    let mut blocked = dm_sub(DM, "bob");
    blocked["blocker"] = json!(true);
    sub_now(&s, blocked);
    wait_until("the block's mark", || {
        card(&s, Some(MAIN)).blocking == offer(BlockAction::Unblock, false)
    });
    // From the room of three it is still the room of the two.
    assert_eq!(
        card(&s, Some(three)).blocking,
        offer(BlockAction::Unblock, false)
    );
    r.details.users_info.push(user(UID, "alice"));
    let own = user_card_by_id(&s.account, UID, Some(MAIN)).unwrap();
    assert_eq!(own.blocking, offer(BlockAction::NotOffered, false));

    // Only the room of three is known: a room of the two would be made.
    let (s, _r) = world(
        "block-person-card-create",
        None,
        vec![(dm_sub(three, "bob, carol"), group)],
    );
    let c = card(&s, Some(MAIN));
    assert_eq!(c.blocking, offer(BlockAction::Block, true));
    permission_changed(&s.mock, "create-d", &["admin"]);
    wait_until("the permission gone", || {
        card(&s, Some(MAIN)).blocking == offer(BlockAction::NotOffered, false)
    });
    assert!(card(&s, Some(MAIN)).can_report);
    assert_eq!(
        ignore_offer(&card(&s, Some(MAIN))),
        IgnoreAction::Ignore,
        "the rest stays"
    );
    assert_eq!(block_bob(&s), refused(Refusal::NotAllowed));
    nothing_sent(&s);
}

/// With a known direct room: ignored in the card's room, then blocked in the
/// direct one, answered only once the state shows it; a second tap joins; an
/// unblock leaves the ignoring; what is done already is not sent again.
#[test]
fn a_block_from_a_room_ignores_and_blocks() {
    let (s, _r) = world("block-person-known", None, known());
    s.account
        .set_room_action_wait_for_tests(Duration::from_secs(60));
    let first = blocking(&s, BOB, "bob", Some(MAIN), true);
    s.mock.wait_request(|r| r.is("GET", IGNORE));
    let second = blocking(&s, BOB, "bob", Some(MAIN), true);
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(
        count(&s, "POST", BLOCK),
        0,
        "blocked before the ignoring showed"
    );
    let mut ignored = sub_event(MAIN);
    ignored["ignored"] = json!([BOB]);
    sub_now(&s, ignored);
    s.mock.wait_request(|r| r.is("POST", BLOCK));
    std::thread::sleep(QUIET_WINDOW);
    assert!(!first.is_finished(), "answered before the room shows it");
    let mut blocked = dm_sub(DM, "bob");
    blocked["blocker"] = json!(true);
    sub_now(&s, blocked);
    assert_eq!(join_within(first), done(BlockIgnore::Ignored));
    let c = card(&s, Some(MAIN));
    assert_eq!(c.blocking, offer(BlockAction::Unblock, false));
    assert_eq!(ignore_offer(&c), IgnoreAction::Unignore);
    assert_eq!(join_within(second), done(BlockIgnore::Ignored));
    // Again: the state shows both.
    assert_eq!(block_bob(&s), done(BlockIgnore::NotAsked));
    assert_eq!(count(&s, "GET", IGNORE), 1);
    let asked = s.mock.requests_to("GET", IGNORE);
    assert_eq!(asked[0].query_param("userId").as_deref(), Some(BOB));
    assert_eq!(asked[0].query_param("rid").as_deref(), Some(MAIN));
    assert_eq!(bodies(&s, BLOCK), [json!({"roomId": DM, "block": true})]);
    assert_eq!(count(&s, "POST", CREATE), 0);

    s.account
        .set_room_action_wait_for_tests(Duration::from_millis(50));
    assert_eq!(
        block_person(&s, BOB, "bob", Some(MAIN), false),
        done(BlockIgnore::NotAsked)
    );
    let c = card(&s, Some(MAIN));
    assert_eq!(c.blocking.action, BlockAction::Block);
    assert_eq!(ignore_offer(&c), IgnoreAction::Unignore, "still ignored");
    assert_eq!(count(&s, "GET", IGNORE), 1);
}

/// Without a direct room it is made with the name the server gives the id
/// now (the card's may be an old one), its members checked, and stays.
#[test]
fn a_block_makes_the_direct_room() {
    let (s, r) = world("block-person-made", None, Vec::new());
    r.details.users_info.push(user(BOB, "robert"));
    assert_eq!(
        block_person(&s, BOB, "bob", Some(MAIN), true),
        done(BlockIgnore::Ignored)
    );
    let asked = s.mock.requests_to("GET", INFO);
    assert_eq!(asked[0].query_param("userId").as_deref(), Some(BOB));
    assert_eq!(bodies(&s, CREATE), [json!({"username": "robert"})]);
    assert_eq!(
        bodies(&s, BLOCK),
        [json!({"roomId": DM_BOB, "block": true})]
    );
    let c = card(&s, Some(MAIN));
    assert_eq!(c.blocking, offer(BlockAction::Unblock, false));
    assert_eq!(c.direct_rid.as_deref(), Some(DM_BOB));
    // Nobody asked for the empty room: it is not in the list, and an unblock
    // finds it and leaves it so.
    assert_eq!(bodies(&s, HIDE), [json!({"roomId": DM_BOB})]);
    assert!(!listed(&s, DM_BOB));
    assert_eq!(
        block_person(&s, BOB, "bob", Some(MAIN), false),
        done(BlockIgnore::NotAsked)
    );
    assert_eq!(card(&s, Some(MAIN)).blocking.action, BlockAction::Block);
    assert!(!listed(&s, DM_BOB));
    assert_eq!(block_bob(&s), done(BlockIgnore::NotAsked));
    assert_eq!(count(&s, "POST", CREATE), 1);
    assert_eq!(count(&s, "POST", HIDE), 1);
}

/// Hiding the room that was made is no part of the outcome; a room with a
/// message in it stays in the list, and so does one that was there before.
#[test]
fn only_an_empty_room_made_for_the_block_is_hidden() {
    let (s, r) = world("block-person-not-hidden", None, Vec::new());
    r.hide.push(failed("error-not-allowed"));
    assert_eq!(block_bob(&s), done(BlockIgnore::Ignored));
    assert_eq!(count(&s, "POST", HIDE), 1);
    assert!(listed(&s, DM_BOB));
    assert_eq!(
        card(&s, Some(MAIN)).blocking,
        offer(BlockAction::Unblock, false)
    );

    let (s, r) = world("block-person-written", None, Vec::new());
    let mut written = dm_room(DM_BOB, json!([UID, BOB]));
    written["msgs"] = json!(1);
    r.room
        .push(Reply::json(200, json!({"room": written, "success": true})));
    assert_eq!(block_bob(&s), done(BlockIgnore::Ignored));
    assert!(listed(&s, DM_BOB));
    assert_eq!(count(&s, "POST", HIDE), 0);

    let (s, _r) = world("block-person-there-before", None, known());
    assert_eq!(block_bob(&s), done(BlockIgnore::Ignored));
    assert!(listed(&s, DM));
    assert_eq!(count(&s, "POST", HIDE), 0);
}

/// The server refuses the direct room: the outcome says that the person is
/// ignored and why they are not blocked, the card shows both, and the next
/// call does only what is left.
#[test]
fn a_refused_direct_room_leaves_the_ignoring() {
    let (s, r) = world("block-person-refused", None, Vec::new());
    r.create.push(failed("error-not-allowed"));
    let half = block_bob(&s).unwrap();
    assert_eq!(half.ignore, BlockIgnore::Ignored);
    assert_eq!(
        half.failed.unwrap().kind,
        ErrorKind::Refused {
            refusal: Refusal::NotAllowed
        }
    );
    let c = card(&s, Some(MAIN));
    assert_eq!(c.blocking, offer(BlockAction::Block, false));
    assert_eq!(ignore_offer(&c), IgnoreAction::Unignore);
    // Nothing was carried out by this call: the error is the call's.
    r.create.push(failed("error-not-allowed"));
    assert_eq!(block_bob(&s), refused(Refusal::NotAllowed));
    assert_eq!(block_bob(&s), done(BlockIgnore::NotAsked));
    assert_eq!(count(&s, "GET", IGNORE), 1);
    assert_eq!(count(&s, "POST", BLOCK), 1);
}

/// An answer lost between the steps ends the call, never repeated by itself;
/// the next call does what the state does not show.
#[test]
fn a_lost_answer_is_finished_by_the_next_call() {
    let (s, r) = world("block-person-lost", None, Vec::new());
    let unknown = |k: &ErrorKind| matches!(k, ErrorKind::Network | ErrorKind::Timeout);
    r.ignore.push(Reply::cut());
    let e = block_bob(&s).unwrap_err();
    assert!(
        matches!(e, FfiError::Network { .. } | FfiError::Timeout),
        "{e:?}"
    );
    assert_eq!(count(&s, "POST", CREATE), 0, "stopped at the first step");
    r.create.push(Reply::cut());
    let half = block_bob(&s).unwrap();
    assert_eq!(half.ignore, BlockIgnore::Ignored);
    assert!(unknown(&half.failed.unwrap().kind));
    r.block.push(Reply::cut());
    let e = block_bob(&s).unwrap_err();
    assert!(
        matches!(e, FfiError::Network { .. } | FfiError::Timeout),
        "{e:?}"
    );
    // The room was made and is known now.
    let c = card(&s, Some(MAIN));
    assert_eq!(c.direct_rid.as_deref(), Some(DM_BOB));
    assert_eq!(c.blocking.action, BlockAction::Block);
    assert!(listed(&s, DM_BOB));
    assert_eq!(block_bob(&s), done(BlockIgnore::NotAsked));
    assert_eq!(count(&s, "POST", CREATE), 2);
    assert_eq!(count(&s, "POST", BLOCK), 2);
    // The room of the calls before is hidden by the one that finishes.
    assert!(!listed(&s, DM_BOB));
    assert_eq!(count(&s, "POST", HIDE), 1);
}

/// The answer of the block is lost, but the stream has brought the change:
/// the person is blocked, and the call says so.
#[test]
fn a_lost_answer_the_state_disproves_is_no_failure() {
    let (s, r) = world("block-person-lost-shown", None, known());
    for on in [true, false] {
        let gate = Gate::new();
        r.block.push(ok().held(&gate));
        let running = blocking(&s, BOB, "bob", None, on);
        wait_until("the block's request", || {
            count(&s, "POST", BLOCK) == usize::from(!on) + 1
        });
        let mut changed = dm_sub(DM, "bob");
        changed["blocker"] = json!(on);
        sub_now(&s, changed);
        let shown = if on {
            BlockAction::Unblock
        } else {
            BlockAction::Block
        };
        wait_until("the change", || card(&s, None).blocking.action == shown);
        gate.cut();
        assert_eq!(join_within(running), done(BlockIgnore::NotAsked));
    }
}

/// A room or a user the server answers that is not the one of the two is
/// never blocked in.
#[test]
fn only_the_room_of_the_two_is_blocked_in() {
    let (s, r) = world("block-person-wrong", None, Vec::new());
    let block = || block_person(&s, BOB, "bob", None, true);
    for uids in [
        json!([UID, BOB, "u-carol"]),
        json!([UID, "u-carol"]),
        json!([UID]),
        Value::Null,
    ] {
        r.room.push(made(uids));
        assert_eq!(block(), refused(Refusal::NotAllowed));
    }
    let created = count(&s, "POST", CREATE);
    // The id is not a user's (a name that equals it is somebody else).
    r.details.users_info.push(user("u-other", BOB));
    assert_eq!(block(), refused(Refusal::UnknownUser));
    r.details
        .users_info
        .push(fixture_reply_status("user_not_found.json"));
    assert_eq!(block(), refused(Refusal::UnknownUser));
    assert_eq!(count(&s, "POST", CREATE), created);
    assert_eq!(count(&s, "POST", BLOCK), 0);
    assert_eq!(card(&s, None).direct_rid, None);
}

/// A captured refusal (400).
fn fixture_reply_status(name: &str) -> Reply {
    Reply::raw(400, "application/json", support::find::fixture(name))
}

/// Oneself, by the id or by the name a message carries, an empty id or name:
/// nothing is sent. An unblock needs the room.
#[test]
fn refusals_send_nothing() {
    let (s, _r) = world("block-person-self", None, Vec::new());
    let main = Some(MAIN);
    for (uid, name) in [
        (UID, "alice"),
        (UID, "mallory"),
        (BOB, "alice"),
        (BOB, "ALICE"),
    ] {
        assert_eq!(
            block_person(&s, uid, name, main, true),
            refused(Refusal::NotAllowed)
        );
    }
    let long = "u".repeat(256);
    for (uid, name, rid) in [
        ("", "bob", main),
        (BOB, "", main),
        (BOB, "bob", Some("")),
        (&long, "bob", main),
    ] {
        let r = block_person(&s, uid, name, rid, true);
        assert!(matches!(r, Err(FfiError::InvalidArgument { .. })), "{r:?}");
    }
    assert_eq!(
        block_person(&s, BOB, "bob", main, false),
        refused(Refusal::NotAllowed)
    );
    let rk = s.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
    assert_eq!(block_bob(&s), Err(FfiError::NotConnected));
    nothing_sent(&s);
}

/// The person left the card's room (the server refuses the ignoring): they
/// are blocked all the same, and the outcome says that nothing is collapsed.
#[test]
fn somebody_who_left_the_room_is_blocked() {
    let (s, r) = world("block-person-left", None, known());
    r.ignore.push(failed("error-invalid-subscription"));
    assert_eq!(block_bob(&s), done(BlockIgnore::Refused));
    assert_eq!(
        card(&s, Some(MAIN)).blocking,
        offer(BlockAction::Unblock, false)
    );
}

/// Before 8.6 the method blocks, in a room that was made too; the server's
/// refusal of the block is one.
#[test]
fn before_8_6_the_method_blocks() {
    let (s, _r) = world("block-person-old", Some("8.5.0"), Vec::new());
    assert_eq!(block_bob(&s), done(BlockIgnore::Ignored));
    let frames: Vec<Value> = s
        .mock
        .requests_to("POST", &method_path("blockUser"))
        .iter()
        .map(|r| r.method_frame()["params"].clone())
        .collect();
    assert_eq!(frames, [json!([{"rid": DM_BOB, "blocked": BOB}])]);
    assert_eq!(count(&s, "POST", BLOCK), 0);

    let (s, r) = world("block-person-block-refused", None, known());
    r.block.push(failed("error-invalid-room"));
    let half = block_bob(&s).unwrap();
    assert_eq!(
        half.failed.unwrap().kind,
        ErrorKind::Refused {
            refusal: Refusal::NotAllowed
        }
    );
}

/// A caller that stops waiting does not stop the steps; a call about the
/// same person waits for them and has the last word.
#[test]
fn the_steps_go_on_without_their_caller() {
    let (s, r) = world("block-person-cancelled", None, known());
    let gate = Gate::new();
    r.ignore.push(ok().held(&gate));
    let a = s.account.clone();
    let _left = poll_once_and_drop_or_finish(async move {
        a.block_person(BOB.into(), "bob".into(), Some(MAIN.into()), true)
            .await
    });
    s.mock.wait_request(|r| r.is("GET", IGNORE));
    let unblock = blocking(&s, BOB, "bob", Some(MAIN), false);
    std::thread::sleep(QUIET_WINDOW);
    assert!(!unblock.is_finished());
    gate.open();
    assert_eq!(join_within(unblock), done(BlockIgnore::NotAsked));
    assert_eq!(
        bodies(&s, BLOCK),
        [
            json!({"roomId": DM, "block": true}),
            json!({"roomId": DM, "block": false}),
        ]
    );
}

/// A sign-out between the steps: the caller answers `NotSignedIn` once the
/// step that runs has ended (the blocking never began), and no later step
/// goes out, also under the next sign-in.
#[test]
fn a_sign_out_stops_the_steps() {
    let (s, r) = world("block-person-sign-out", None, Vec::new());
    let gate = Gate::new();
    r.create
        .push(fixture_reply("im_create_bob.json").held(&gate));
    let running = blocking(&s, BOB, "bob", Some(MAIN), true);
    s.mock.wait_request(|r| r.is("POST", CREATE));
    let a = s.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    sign_in(&s.account, &s.rec);
    gate.open();
    let half = join_within(running).unwrap();
    assert_eq!(half.ignore, BlockIgnore::Ignored);
    let failed = half.failed.unwrap();
    assert_eq!(failed.kind, ErrorKind::NotSignedIn);
    assert!(!failed.may_have_happened());
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(count(&s, "POST", BLOCK), 0);
}

fn log_out(s: &Setup) {
    let a = s.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
}

/// A sign-out or a suspension while the person's name is read: no direct
/// room is made after it, by the old session or a new one.
#[test]
fn no_room_is_made_after_the_name_was_read_too_late() {
    for signs_out in [true, false] {
        let (s, r) = world(&format!("block-person-late-{signs_out}"), None, Vec::new());
        let gate = Gate::new();
        r.details.users_info.push(user(BOB, "bob").held(&gate));
        let running = blocking(&s, BOB, "bob", None, true);
        s.mock.wait_request(|r| r.is("GET", INFO));
        let ended = if signs_out {
            log_out(&s);
            sign_in(&s.account, &s.rec);
            FfiError::NotSignedIn
        } else {
            let rk = s.rk.clone();
            call("suspend", async move { rk.suspend().await }).unwrap();
            FfiError::NotConnected
        };
        gate.open();
        assert_eq!(join_within(running), Err(ended));
        nothing_sent(&s);
    }
}

/// The app is suspended while the direct room is made: the person is not
/// blocked, and the room stays in the list.
#[test]
fn a_room_made_before_a_suspension_stays() {
    let (s, r) = world("block-person-suspended", None, Vec::new());
    let gate = Gate::new();
    r.create
        .push(fixture_reply("im_create_bob.json").held(&gate));
    let running = blocking(&s, BOB, "bob", None, true);
    s.mock.wait_request(|r| r.is("POST", CREATE));
    let rk = s.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
    gate.open();
    let e = join_within(running).unwrap_err();
    assert_eq!(e, FfiError::NotConnected);
    assert!(!e.may_have_happened());
    assert_eq!(count(&s, "POST", BLOCK), 0);
    assert!(listed(&s, DM_BOB));
}

/// The id of a direct room can hold its members' ids: no line about the
/// block or the hiding after it names the room.
#[test]
fn the_direct_room_is_in_no_line_about_a_block() {
    let logs = logs();
    let (s, r) = world("block-person-logs", None, Vec::new());
    r.block.push(failed("error-not-allowed"));
    block_bob(&s).unwrap();
    r.hide.push(failed("error-not-allowed"));
    assert_eq!(block_bob(&s), done(BlockIgnore::NotAsked));
    let sid = s.account.server_id();
    for line in ["change did not arrive in time", "a room action failed"] {
        assert!(log_count(&logs, &sid, line) >= 2, "{line}");
    }
    for l in logs.flushed_since_start() {
        let about = l.contains("a room action") || l.contains("block");
        assert!(!(about && l.contains(DM_BOB)), "{l}");
    }
}

/// A sign-out while the ignoring or the block is out: the caller gets how
/// that request ended, the call behind it `NotSignedIn`. Seen red with
/// `NotSignedIn` for all at the sign-out.
#[test]
fn a_sign_out_leaves_the_running_step_its_answer() {
    // (the block's answer, blocked, whether it may be)
    for (n, (reply, open)) in [
        (ok(), None),
        (Reply::cut(), Some(true)),
        (failed("error-invalid-room"), Some(false)),
    ]
    .into_iter()
    .enumerate()
    {
        let (s, r) = world(&format!("block-person-out-{n}"), None, known());
        let gate = Gate::new();
        r.block.push(reply.held(&gate));
        let running = blocking(&s, BOB, "bob", Some(MAIN), true);
        s.mock.wait_request(|r| r.is("POST", BLOCK));
        let behind = blocking(&s, BOB, "bob", Some(MAIN), false);
        std::thread::sleep(QUIET_WINDOW);
        log_out(&s);
        assert_eq!(join_within(behind), Err(FfiError::NotSignedIn));
        assert!(!running.is_finished(), "answered before the server");
        gate.open();
        let out = join_within(running).unwrap();
        assert_eq!(out.ignore, BlockIgnore::Ignored);
        assert_eq!(out.failed.map(|e| e.may_have_happened()), open, "{n}");
    }

    let (s, r) = world("block-person-ignore-out", None, known());
    let gate = Gate::new();
    r.ignore.push(Reply::cut().held(&gate));
    let running = blocking(&s, BOB, "bob", Some(MAIN), true);
    s.mock.wait_request(|r| r.is("GET", IGNORE));
    log_out(&s);
    gate.open();
    let e = join_within(running).unwrap_err();
    assert!(e.may_have_happened(), "{e:?}");
    assert_eq!(count(&s, "POST", BLOCK), 0);
}

/// A sign-out once the server has blocked, before the room shows it or while
/// the made room is hidden: the person is blocked.
#[test]
fn a_sign_out_after_the_block_is_no_failure() {
    let (s, _r) = world("block-person-confirmed", None, known());
    s.account
        .set_room_action_wait_for_tests(Duration::from_secs(60));
    let running = blocking(&s, BOB, "bob", None, true);
    s.mock.wait_request(|r| r.is("POST", BLOCK));
    std::thread::sleep(QUIET_WINDOW);
    log_out(&s);
    assert_eq!(join_within(running), done(BlockIgnore::NotAsked));

    let (s, r) = world("block-person-hiding", None, Vec::new());
    let gate = Gate::new();
    r.hide.push(ok().held(&gate));
    let running = blocking(&s, BOB, "bob", None, true);
    s.mock.wait_request(|r| r.is("POST", HIDE));
    log_out(&s);
    assert_eq!(join_within(running), done(BlockIgnore::NotAsked));
    gate.open();
}

/// How the block failed says whether the person may be blocked: beside the
/// ignoring that was done in `failed`, without one in the call's error.
#[test]
fn a_failed_block_says_whether_it_may_have_happened() {
    for (n, (reply, open)) in outcomes().into_iter().enumerate() {
        let (s, r) = world(&format!("block-person-outcome-{n}"), None, known());
        r.block.push(reply);
        let failed = block_bob(&s).unwrap().failed.unwrap();
        assert_eq!(failed.may_have_happened(), open, "{failed:?}");
    }
    for (n, (reply, open)) in outcomes().into_iter().enumerate() {
        let (s, r) = world(&format!("block-person-call-{n}"), None, known());
        r.block.push(reply);
        let e = block_person(&s, BOB, "bob", None, true).unwrap_err();
        assert_eq!(e.may_have_happened(), open, "{e:?}");
    }
    // The direct room is made first: a step of the same call.
    for (n, (reply, open)) in outcomes().into_iter().enumerate() {
        let (s, r) = world(&format!("block-person-create-{n}"), None, Vec::new());
        r.create.push(reply);
        let failed = block_bob(&s).unwrap().failed.unwrap();
        assert_eq!(failed.may_have_happened(), open, "{failed:?}");
        assert_eq!(count(&s, "POST", BLOCK), 0);
    }
    let (s, _r) = world("block-person-closed-port", None, known());
    s.mock.close();
    assert_eq!(block_bob(&s), Err(FfiError::NotConnected));
}
