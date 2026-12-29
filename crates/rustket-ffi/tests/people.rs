//! A room's people (`UserCard.member`, `RoomActions.invite` and
//! `invite_link`, `Room.member_action`, `Room.invite`, `Room.invite_link`)
//! against the mock server of `support/mock_rc.rs`, with the rooms of
//! `support/rooms.rs`, the card's routes of `support/details.rs` and the
//! dev server's refusals captured in `tests/fixtures/f11/`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use rustket_ffi::{
    ErrorKind, FfiError, IgnoreAction, InviteLink, InviteOutcome, MemberAction, MemberActions,
    MuteAction, Refusal, RoleAction, Room,
};
use serde_json::{Value, json};
use support::account::*;
use support::details::*;
use support::find::{DM_JONAS, Scripted, extra_rooms, serve_rooms};
use support::mock_rc::{Gate, MockRc, Reply, UID, outcomes};
use support::rooms::*;

/// Bounds a window in which something must not happen.
const QUIET_WINDOW: Duration = Duration::from_millis(300);

/// A private group of which alice is an owner.
const GROUP: &str = "r-group";
/// A team's main room (team `t-1`) of which alice is an owner.
const TEAM: &str = "r-team";
/// A channel of which alice is an owner, where bob is muted and ignored.
const MUTED: &str = "r-muted";

const TEAM_ID: &str = "t-1";

/// Every write of this slice, each `{"success": true}` unless queued.
const WRITES: [&str; 17] = [
    "channels.addOwner",
    "channels.removeOwner",
    "channels.addModerator",
    "channels.removeModerator",
    "channels.addLeader",
    "channels.removeLeader",
    "groups.addModerator",
    "groups.addLeader",
    "groups.kick",
    "groups.invite",
    "rooms.muteUser",
    "rooms.unmuteUser",
    "channels.kick",
    "teams.removeMember",
    "channels.invite",
    "findOrCreateInvite",
    "chat.ignoreUser",
];

fn path(name: &str) -> String {
    format!("/api/v1/{name}")
}

fn method(name: &str) -> &'static str {
    if name == "chat.ignoreUser" {
        "GET"
    } else {
        "POST"
    }
}

struct Routes(HashMap<&'static str, Arc<Scripted>>);

impl Routes {
    fn install(mock: &MockRc) -> Self {
        Self(
            WRITES
                .iter()
                .map(|w| {
                    let ok = Reply::json(200, json!({"success": true}));
                    (*w, Scripted::install(mock, method(w), &path(w), ok))
                })
                .collect(),
        )
    }

    fn push(&self, write: &str, reply: Reply) {
        self.0[write].push(reply);
    }
}

/// The requests of this slice's writes so far.
fn writes(mock: &MockRc) -> Vec<(String, Value)> {
    mock.requests()
        .into_iter()
        .filter_map(|r| {
            let name = r.path.strip_prefix("/api/v1/")?.to_owned();
            if !WRITES.contains(&name.as_str()) {
                return None;
            }
            let body = if r.method == "GET" {
                json!({
                    "rid": r.query_param("rid"),
                    "userId": r.query_param("userId"),
                    "ignore": r.query_param("ignore"),
                })
            } else {
                r.json()
            };
            Some((name, body))
        })
        .collect()
}

fn count(mock: &MockRc, write: &str) -> usize {
    mock.requests_to(method(write), &path(write)).len()
}

/// A refusal of the dev server captured in `f11/<name>`, with status 400.
fn captured_refusal(name: &str) -> Reply {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/f11")
        .join(name);
    Reply::raw(400, "application/json", std::fs::read_to_string(p).unwrap())
}

/// The permissions of this slice as Rocket.Chat 8.9.1 grants them by
/// default (`post-readonly` to admins and owners only here, so that a
/// moderator of a read-only room is muted unless unmuted).
fn permissions(mock: &MockRc) {
    let grants: [(&str, &[&str]); 14] = [
        ("set-owner", &["admin", "owner"]),
        ("set-moderator", &["admin", "owner"]),
        ("set-leader", &["admin", "owner"]),
        ("mute-user", &["admin", "owner", "moderator"]),
        ("remove-user", &["admin", "owner", "moderator"]),
        ("add-user-to-joined-room", &["admin", "owner", "moderator"]),
        ("add-user-to-any-c-room", &["admin"]),
        ("add-user-to-any-p-room", &["admin"]),
        ("create-invite-links", &["admin", "owner", "moderator"]),
        ("post-readonly", &["admin", "owner"]),
        ("leave-c", &["admin", "user"]),
        ("leave-p", &["admin", "user"]),
        ("view-c-room", &["admin", "user"]),
        ("view-d-room", &["admin", "user"]),
    ];
    let list: Vec<Value> = grants
        .iter()
        .map(|(id, roles)| json!({"_id": id, "roles": roles, "_updatedAt": iso(T0)}))
        .collect();
    mock.route(
        "GET",
        "/api/v1/permissions.listAll",
        Reply::json(200, json!({"update": list, "remove": [], "success": true})),
    );
}

/// The account's rooms: those of `support::rooms` and `extra_rooms`, alice
/// an owner of MAIN, a moderator of QUIET and RO, a plain member of OTHER;
/// and GROUP, TEAM and MUTED.
fn people_rooms(mock: &MockRc) {
    let (subs, mut all) = extra_rooms();
    let mut subs: Vec<Value> = subs
        .into_iter()
        .map(|mut s| {
            let roles = match s["rid"].as_str().unwrap() {
                MAIN => json!(["owner"]),
                QUIET | RO => json!(["moderator"]),
                _ => return s,
            };
            s["roles"] = roles;
            s
        })
        .collect();
    for (rid, t, extra) in [
        (GROUP, "p", json!({})),
        (TEAM, "c", json!({"teamMain": true, "teamId": TEAM_ID})),
        (MUTED, "c", json!({"muted": ["bob"]})),
    ] {
        let mut s = sub(rid, t, 0, None);
        s["roles"] = json!(["owner"]);
        if rid == MUTED {
            s["ignored"] = json!([CAPTURED_BOB]);
        }
        if rid == TEAM {
            s["teamMain"] = json!(true);
        }
        subs.push(s);
        all.push(room(rid, t, extra));
    }
    serve_rooms(mock, subs, all);
}

/// `me.json` with the global roles `roles`.
fn me_with_roles(mock: &MockRc, roles: &[&str]) {
    let mut me: Value = serde_json::from_str(&support::mock_rc::fixture("me.json")).unwrap();
    me["roles"] = json!(roles);
    mock.route("GET", "/api/v1/me", Reply::json(200, me));
}

fn setup_people(name: &str, admin: bool) -> (Setup, Routes, DetailsRoutes, ActionRoutes) {
    let s = setup_with(name, move |mock| {
        permissions(mock);
        people_rooms(mock);
        if admin {
            me_with_roles(mock, &["user", "admin"]);
        }
    });
    let routes = Routes::install(&s.mock);
    let details = DetailsRoutes::install(&s.mock);
    let actions = ActionRoutes::install(&s.mock);
    // Mute and ignore wait for the stream's copy that shows them, which
    // these tests mostly do not send: the bound applies them.
    s.account
        .set_room_action_wait_for_tests(Duration::from_millis(300));
    (s, routes, details, actions)
}

fn refused(refusal: Refusal) -> FfiError {
    FfiError::Refused { refusal }
}

fn act(room: &Arc<Room>, uid: &str, name: &str, action: MemberAction) -> Result<(), FfiError> {
    let (r, uid, name) = (room.clone(), uid.to_owned(), name.to_owned());
    call("member_action", async move {
        r.member_action(uid, name, action).await
    })
}

/// [`act`] on bob (his captured id) on a thread of its own.
fn act_in_thread(
    room: &Arc<Room>,
    action: MemberAction,
) -> std::thread::JoinHandle<Result<(), FfiError>> {
    let r = room.clone();
    std::thread::spawn(move || act(&r, CAPTURED_BOB, "bob", action))
}

fn invite(room: &Arc<Room>, names: &[&str]) -> Result<InviteOutcome, FfiError> {
    let (r, names) = (
        room.clone(),
        names.iter().map(|n| (*n).to_owned()).collect(),
    );
    call("invite", async move { r.invite(names).await })
}

fn invite_in_thread(
    room: &Arc<Room>,
    names: &[&str],
) -> std::thread::JoinHandle<Result<InviteOutcome, FfiError>> {
    let (r, names): (_, Vec<String>) = (
        room.clone(),
        names.iter().map(|n| (*n).to_owned()).collect(),
    );
    std::thread::spawn(move || {
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        invite(&r, &names)
    })
}

fn invite_link(room: &Arc<Room>) -> Result<InviteLink, FfiError> {
    let r = room.clone();
    call("invite_link", async move { r.invite_link().await })
}

/// The member actions bob's card offers in `rid`, his room roles `roles`.
fn bob_in(
    s: &Setup,
    details: &DetailsRoutes,
    rid: &str,
    group: bool,
    roles: &[&str],
) -> Option<MemberActions> {
    let answer = Reply::json(
        200,
        json!({"roles": [{"u": {"_id": CAPTURED_BOB, "username": "bob"}, "roles": roles}],
               "success": true}),
    );
    if group {
        details.group_roles.push(answer);
    } else {
        details.channel_roles.push(answer);
    }
    user_card_by_id(&s.account, CAPTURED_BOB, Some(rid))
        .unwrap()
        .member
}

/// Every action offered: the roles by `roles` (set or remove), mute by
/// `mute`, removing, ignoring.
fn all(roles: [RoleAction; 3], mute: MuteAction) -> Option<MemberActions> {
    Some(MemberActions {
        owner: roles[0],
        moderator: roles[1],
        leader: roles[2],
        mute,
        remove: true,
        ignore: IgnoreAction::Ignore,
    })
}

const SET3: [RoleAction; 3] = [RoleAction::Set, RoleAction::Set, RoleAction::Set];
const NO3: [RoleAction; 3] = [
    RoleAction::NotOffered,
    RoleAction::NotOffered,
    RoleAction::NotOffered,
];

fn offers(room: &Arc<Room>) -> (bool, bool) {
    let a = details(room).unwrap().actions;
    (a.invite, a.invite_link)
}

/// What a card offers for bob and what a room offers, by alice's role
/// (owner, moderator, plain member) and the room (a channel, a private
/// group, a direct message, a team's main room, a read-only room, a room
/// where bob is muted and ignored), by the core's rule; none without a
/// room; on her own card no mute, removal or ignore.
#[test]
fn what_is_offered() {
    let (s, _routes, d, _actions) = setup_people("people-offered", false);
    use MuteAction::{Mute, Unmute};
    use RoleAction::{NotOffered, Remove, Set};
    // Owner of a channel: everything, the roles by what bob has.
    assert_eq!(bob_in(&s, &d, MAIN, false, &[]), all(SET3, Mute));
    assert_eq!(
        bob_in(&s, &d, MAIN, false, &["moderator", "owner"]),
        all([Remove, Remove, Set], Mute)
    );
    // Moderator: no roles; plain member: ignore only.
    assert_eq!(bob_in(&s, &d, QUIET, false, &[]), all(NO3, Mute));
    assert_eq!(
        bob_in(&s, &d, OTHER, false, &[]),
        Some(MemberActions {
            owner: NotOffered,
            moderator: NotOffered,
            leader: NotOffered,
            mute: MuteAction::NotOffered,
            remove: false,
            ignore: IgnoreAction::Ignore,
        })
    );
    // A private group (its roles asked as a group's), a team's main room.
    assert_eq!(
        bob_in(&s, &d, GROUP, true, &["leader"]),
        all([Set, Set, Remove], Mute)
    );
    assert!(asked(&s.mock, GROUP_ROLES_PATH) >= 1);
    assert_eq!(bob_in(&s, &d, TEAM, false, &[]), all(SET3, Mute));
    // Read-only, alice a moderator without `post-readonly`: bob is muted
    // unless unmuted. A room that lists bob as muted, and him ignored.
    assert_eq!(bob_in(&s, &d, RO, false, &[]), all(NO3, Unmute));
    let mut muted = all(SET3, Unmute).unwrap();
    muted.ignore = IgnoreAction::Unignore;
    assert_eq!(bob_in(&s, &d, MUTED, false, &[]), Some(muted));
    // A direct message, no room named: nothing.
    let jonas = Reply::json(
        200,
        json!({"user": {"_id": "7j72ZLvMHKiAeuv9k", "username": "jonas"}, "success": true}),
    );
    d.users_info.push(jonas);
    let card = user_card(&s.account, "jonas", Some(DM_JONAS)).unwrap();
    assert_eq!(card.member, None);
    assert_eq!(
        user_card_by_id(&s.account, CAPTURED_BOB, None)
            .unwrap()
            .member,
        None
    );
    // Her own card: the roles (she is an owner), nothing else.
    d.users_info.push(captured("users_info_alice.json", ""));
    d.channel_roles.push(captured("channels_roles.json", MAIN));
    let own = user_card(&s.account, "alice", Some(MAIN)).unwrap();
    assert_eq!(
        own.member,
        Some(MemberActions {
            owner: Remove,
            moderator: Set,
            leader: Set,
            mute: MuteAction::NotOffered,
            remove: false,
            ignore: IgnoreAction::NotOffered,
        })
    );
    // The room's own offers.
    for (rid, want) in [
        (MAIN, (true, true)),
        (QUIET, (true, true)),
        (OTHER, (false, false)),
        (GROUP, (true, true)),
        (DM_JONAS, (false, false)),
    ] {
        let room = open(&s.account, rid, &RoomRec::new()).unwrap();
        assert_eq!(offers(&room), want, "{rid}");
        room.detach();
    }
}

/// An administrator is offered everything in a room where she has no room
/// role, and may add people to any channel.
#[test]
fn an_admin_is_offered_everything() {
    let (s, _routes, d, _actions) = setup_people("people-admin", true);
    assert_eq!(
        bob_in(&s, &d, OTHER, false, &["owner"]),
        all(
            [RoleAction::Remove, RoleAction::Set, RoleAction::Set],
            MuteAction::Mute
        )
    );
    let room = open(&s.account, OTHER, &RoomRec::new()).unwrap();
    assert_eq!(offers(&room), (true, true));
}

/// Each action's request as the desktop sends it: the endpoint by the
/// room's type, the role actions and removal by id, mute by name, ignore as
/// a query; removal from a team's main room through the team; on a thread's
/// handle in the thread's room. The call answers after the server.
#[test]
fn each_action_sends_its_request() {
    let (s, _routes, _d, _actions) = setup_people("people-requests", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    use MemberAction as M;
    for a in [
        M::SetOwner,
        M::RemoveOwner,
        M::SetModerator,
        M::RemoveModerator,
        M::SetLeader,
        M::RemoveLeader,
        M::Mute,
        M::Unmute,
        M::Remove,
        M::Ignore,
        M::Unignore,
    ] {
        assert_eq!(act(&main, CAPTURED_BOB, "bob", a), Ok(()), "{a:?}");
    }
    let by_id = json!({"roomId": MAIN, "userId": CAPTURED_BOB});
    let by_name = json!({"roomId": MAIN, "username": "bob"});
    let ignore = |on: &str| json!({"rid": MAIN, "userId": CAPTURED_BOB, "ignore": on});
    let want: Vec<(String, Value)> = [
        ("channels.addOwner", by_id.clone()),
        ("channels.removeOwner", by_id.clone()),
        ("channels.addModerator", by_id.clone()),
        ("channels.removeModerator", by_id.clone()),
        ("channels.addLeader", by_id.clone()),
        ("channels.removeLeader", by_id.clone()),
        ("rooms.muteUser", by_name.clone()),
        ("rooms.unmuteUser", by_name),
        ("channels.kick", by_id),
        ("chat.ignoreUser", ignore("true")),
        ("chat.ignoreUser", ignore("false")),
    ]
    .into_iter()
    .map(|(p, b)| (p.to_owned(), b))
    .collect();
    assert_eq!(writes(&s.mock), want);

    let group = open(&s.account, GROUP, &RoomRec::new()).unwrap();
    assert_eq!(act(&group, CAPTURED_BOB, "bob", M::SetLeader), Ok(()));
    assert_eq!(act(&group, CAPTURED_BOB, "bob", M::Remove), Ok(()));
    let team = open(&s.account, TEAM, &RoomRec::new()).unwrap();
    assert_eq!(act(&team, CAPTURED_BOB, "bob", M::Remove), Ok(()));
    let threads = ThreadRoutes::install(&s.mock, &s.rooms);
    let obs = RoomRec::new();
    let _room = open(&s.account, THREADS, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let th = open_thread(&s.account, THREADS, &mid(THREADS, 0), &RoomRec::new()).unwrap();
    // THREADS: alice is no owner there, ignoring needs the room joined only.
    assert_eq!(act(&th, CAPTURED_BOB, "bob", M::Ignore), Ok(()));
    let tail: Vec<(String, Value)> = writes(&s.mock).split_off(11);
    assert_eq!(
        tail,
        vec![
            (
                "groups.addLeader".to_owned(),
                json!({"roomId": GROUP, "userId": CAPTURED_BOB})
            ),
            (
                "groups.kick".to_owned(),
                json!({"roomId": GROUP, "userId": CAPTURED_BOB})
            ),
            (
                "teams.removeMember".to_owned(),
                json!({"teamId": TEAM_ID, "userId": CAPTURED_BOB})
            ),
            (
                "chat.ignoreUser".to_owned(),
                json!({"rid": THREADS, "userId": CAPTURED_BOB, "ignore": "true"})
            ),
        ]
    );
    drop(threads);
}

/// Refused with nothing asked: what the rule does not offer (a plain
/// member, a direct message), oneself (by id, and by one's own user name
/// with another id), bad arguments, a detached handle.
#[test]
fn refused_with_nothing_asked() {
    let (s, _routes, _d, _actions) = setup_people("people-refused", false);
    use MemberAction as M;
    let other = open(&s.account, OTHER, &RoomRec::new()).unwrap();
    for a in [
        M::SetOwner,
        M::RemoveModerator,
        M::Mute,
        M::Unmute,
        M::Remove,
    ] {
        assert_eq!(
            act(&other, CAPTURED_BOB, "bob", a),
            Err(refused(Refusal::NotAllowed)),
            "{a:?}"
        );
    }
    let quiet = open(&s.account, QUIET, &RoomRec::new()).unwrap();
    assert_eq!(
        act(&quiet, CAPTURED_BOB, "bob", M::SetModerator),
        Err(refused(Refusal::NotAllowed))
    );
    let dm = open(&s.account, DM_JONAS, &RoomRec::new()).unwrap();
    assert_eq!(
        act(&dm, "7j72ZLvMHKiAeuv9k", "jonas", M::Ignore),
        Err(refused(Refusal::NotAllowed))
    );
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    for a in [M::Mute, M::Unmute, M::Remove, M::Ignore, M::Unignore] {
        assert_eq!(
            act(&main, UID, "alice", a),
            Err(refused(Refusal::NotAllowed))
        );
        assert_eq!(
            act(&main, CAPTURED_BOB, "Alice", a),
            Err(refused(Refusal::NotAllowed))
        );
    }
    for (uid, name) in [
        ("", "bob"),
        (CAPTURED_BOB, ""),
        (&"u".repeat(256) as &str, "bob"),
        (CAPTURED_BOB, &"b".repeat(256) as &str),
    ] {
        assert!(matches!(
            act(&main, uid, name, M::Mute),
            Err(FfiError::InvalidArgument { .. })
        ));
    }
    other.detach();
    assert_eq!(
        act(&other, CAPTURED_BOB, "bob", M::Ignore),
        Err(FfiError::UnknownRoom)
    );
    assert!(writes(&s.mock).is_empty());
}

/// The server's refusals by their code (the dev server's answers), never
/// its text; an outcome that is not known keeps its kind and is not asked
/// again; a connection never made is `NotConnected`.
#[test]
fn server_refusals_by_code() {
    let (s, routes, _d, _actions) = setup_people("people-server", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    use MemberAction as M;
    for (write, fixture, action, want) in [
        (
            "channels.addOwner",
            "add_owner_already.json",
            M::SetOwner,
            refused(Refusal::NoChange),
        ),
        (
            "channels.removeModerator",
            "remove_moderator_not.json",
            M::RemoveModerator,
            refused(Refusal::NoChange),
        ),
        (
            "channels.removeOwner",
            "remove_owner_last.json",
            M::RemoveOwner,
            refused(Refusal::LastOwner),
        ),
        (
            "channels.addModerator",
            "add_moderator_not_in_room.json",
            M::SetModerator,
            refused(Refusal::NotInRoom),
        ),
        (
            "channels.kick",
            "kick_not_in_room.json",
            M::Remove,
            refused(Refusal::NotInRoom),
        ),
        (
            "rooms.muteUser",
            "mute_unknown.json",
            M::Mute,
            refused(Refusal::UnknownUser),
        ),
    ] {
        routes.push(write, captured_refusal(fixture));
        let e = act(&main, CAPTURED_BOB, "bob", action).unwrap_err();
        assert_eq!(e, want, "{write}");
        let text = format!("{e} {e:?}");
        for word in ["owner", "moderator", "room", "param"] {
            assert!(!text.contains(word), "{text}");
        }
    }
    routes.push(
        "channels.addLeader",
        Reply::json(403, json!({"success": false, "error": "secret"})),
    );
    assert_eq!(
        act(&main, CAPTURED_BOB, "bob", M::SetLeader),
        Err(refused(Refusal::NotAllowed))
    );
    routes.push(
        "channels.addLeader",
        Reply::json(500, json!({"success": false, "error": "secret"})),
    );
    let e = act(&main, CAPTURED_BOB, "bob", M::SetLeader).unwrap_err();
    assert!(matches!(e, FfiError::Server { .. }) && !e.to_string().contains("secret"));
    routes.push("channels.addLeader", Reply::rate_limited(1500));
    let e = act(&main, CAPTURED_BOB, "bob", M::SetLeader).unwrap_err();
    assert!(matches!(e, FfiError::RateLimited { .. }), "{e:?}");
    // The answer cut after the server read the request: unknown, asked once.
    let before = count(&s.mock, "channels.removeLeader");
    routes.push("channels.removeLeader", Reply::cut());
    let e = act(&main, CAPTURED_BOB, "bob", M::RemoveLeader).unwrap_err();
    assert!(matches!(e, FfiError::Network { .. }), "{e:?}");
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(count(&s.mock, "channels.removeLeader"), before + 1);
    // No connection could be made: nothing was sent.
    s.mock.close();
    assert_eq!(
        act(&main, CAPTURED_BOB, "bob", M::Unmute),
        Err(FfiError::NotConnected)
    );
    assert_eq!(count(&s.mock, "rooms.unmuteUser"), 0);
    main.detach();
}

/// The room's queue: a member action waits behind a favourite whose
/// request runs, and a leave waits behind a member action; each runs after
/// the one before it, in order.
#[test]
fn the_queue_with_a_favourite_and_a_leave() {
    let (s, routes, _d, actions) = setup_people("people-queue", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    actions
        .favorite
        .push(Reply::json(200, json!({"success": true})).held(&gate));
    let r = main.clone();
    let favourite = std::thread::spawn(move || set_favorite(&r, true));
    s.mock.wait_request(|r| r.is("POST", FAVORITE_PATH));
    let member = act_in_thread(&main, MemberAction::SetModerator);
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(count(&s.mock, "channels.addModerator"), 0);
    assert!(!member.is_finished());
    gate.open();
    let mut e = sub_event(MAIN);
    e["roles"] = json!(["owner"]);
    e["f"] = json!(true);
    e["_updatedAt"] = json!({"$date": T0 + 5});
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", e]),
    );
    assert_eq!(join_within(favourite), Ok(()));
    assert_eq!(join_within(member), Ok(()));

    let gate = Gate::new();
    routes.push(
        "channels.removeModerator",
        Reply::json(200, json!({"success": true})).held(&gate),
    );
    let member = act_in_thread(&main, MemberAction::RemoveModerator);
    s.mock
        .wait_request(|r| r.is("POST", &path("channels.removeModerator")));
    let r = main.clone();
    let leaving = std::thread::spawn(move || leave(&r));
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(posted(&s.mock, LEAVE_PATH), 0);
    gate.open();
    assert_eq!(join_within(member), Ok(()));
    s.mock.wait_request(|r| r.is("POST", LEAVE_PATH));
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["removed", sub_event(MAIN)]),
    );
    assert_eq!(join_within(leaving), Ok(()));
    let order: Vec<String> = s
        .mock
        .requests()
        .into_iter()
        .map(|r| r.path)
        .filter(|p| {
            [
                FAVORITE_PATH,
                LEAVE_PATH,
                "/api/v1/channels.addModerator",
                "/api/v1/channels.removeModerator",
            ]
            .contains(&p.as_str())
        })
        .collect();
    assert_eq!(
        order,
        [
            FAVORITE_PATH,
            "/api/v1/channels.addModerator",
            "/api/v1/channels.removeModerator",
            LEAVE_PATH
        ]
    );
}

/// A caller that stops waiting (Kotlin) does not stop a member action or an
/// invite: the action ends, the invite goes on to its last name, and the
/// room's next call runs.
#[test]
fn a_dropped_caller_does_not_stop_the_write() {
    let (s, routes, _d, _actions) = setup_people("people-dropped", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.push(
        "rooms.muteUser",
        Reply::json(200, json!({"success": true})).held(&gate),
    );
    let r = main.clone();
    poll_once_and_drop(async move {
        let _ = r
            .member_action(CAPTURED_BOB.into(), "bob".into(), MemberAction::Mute)
            .await;
    });
    s.mock
        .wait_request(|r| r.is("POST", &path("rooms.muteUser")));
    let gate2 = Gate::new();
    routes.push(
        "channels.invite",
        Reply::json(200, json!({"success": true})).held(&gate2),
    );
    let r = main.clone();
    poll_once_and_drop(async move {
        let _ = r.invite(vec!["carol".into(), "dave".into()]).await;
    });
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(count(&s.mock, "channels.invite"), 0);
    gate.open();
    s.mock
        .wait_request(|r| r.is("POST", &path("channels.invite")));
    gate2.open();
    wait_until("the second name", || count(&s.mock, "channels.invite") == 2);
    assert_eq!(
        act(&main, CAPTURED_BOB, "bob", MemberAction::Unmute),
        Ok(())
    );
    assert_eq!(count(&s.mock, "rooms.muteUser"), 1);
    assert_eq!(count(&s.mock, "channels.invite"), 2);
}

fn suspend(s: &Setup) {
    let rk = s.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
}

/// A suspension: the member action whose request runs answers the server's
/// answer, the call waiting behind it `NotConnected` with nothing asked;
/// an invite stops before its next name. A sign-out answers an invite with
/// what it did and leaves a running member action the server's answer.
#[test]
fn a_suspension_or_a_sign_out_meanwhile() {
    let (s, routes, _d, _actions) = setup_people("people-suspend", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let quiet = open(&s.account, QUIET, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.push(
        "channels.addOwner",
        Reply::json(200, json!({"success": true})).held(&gate),
    );
    let first = act_in_thread(&main, MemberAction::SetOwner);
    s.mock
        .wait_request(|r| r.is("POST", &path("channels.addOwner")));
    let second = act_in_thread(&main, MemberAction::Mute);
    let gate2 = Gate::new();
    routes.push(
        "channels.invite",
        Reply::json(200, json!({"success": true})).held(&gate2),
    );
    let inviting = invite_in_thread(&quiet, &["carol", "dave", "erin"]);
    s.mock
        .wait_request(|r| r.is("POST", &path("channels.invite")));
    std::thread::sleep(QUIET_WINDOW);
    assert!(!second.is_finished());
    suspend(&s);
    gate.open();
    gate2.open();
    assert_eq!(join_within(first), Ok(()));
    assert_eq!(join_within(second), Err(FfiError::NotConnected));
    let out = join_within(inviting).unwrap();
    assert_eq!(out.added, ["carol"]);
    assert!(out.failed.is_empty());
    let stop = out.stopped.unwrap();
    assert_eq!(stop.error.kind, ErrorKind::NotConnected);
    assert_eq!(stop.unsure, None);
    assert_eq!(stop.not_tried, ["dave", "erin"]);
    assert_eq!(count(&s.mock, "rooms.muteUser"), 0);
    assert_eq!(count(&s.mock, "channels.invite"), 1);
    s.rk.resume();

    // Signed out while a member action and an invite run.
    let gate = Gate::new();
    routes.push(
        "channels.removeOwner",
        Reply::json(200, json!({"success": true})).held(&gate),
    );
    routes.push(
        "channels.invite",
        Reply::json(200, json!({"success": true})).held(&gate),
    );
    let member = act_in_thread(&main, MemberAction::RemoveOwner);
    let inviting = invite_in_thread(&quiet, &["frank", "gina"]);
    s.mock
        .wait_request(|r| r.is("POST", &path("channels.removeOwner")));
    wait_until("the invite", || count(&s.mock, "channels.invite") == 2);
    let a = s.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    let out = join_within(inviting).unwrap();
    assert!(out.added.is_empty() && out.failed.is_empty());
    let stop = out.stopped.unwrap();
    assert_eq!(stop.error.kind, ErrorKind::NotSignedIn);
    assert_eq!(stop.unsure.as_deref(), Some("frank"));
    assert_eq!(stop.not_tried, ["gina"]);
    assert!(!member.is_finished(), "answered before the server");
    gate.open();
    assert_eq!(join_within(member), Ok(()));
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(count(&s.mock, "channels.invite"), 2);
}

/// `invite`: one request a name, in order, the next tried after a name's
/// refusal; a refusal for all, a rate limit and an outcome that is not
/// known end the call with what it did, nothing asked again; a group's
/// endpoint; the bounds and the rule with nothing asked.
#[test]
fn invite_outcomes() {
    let (s, routes, _d, _actions) = setup_people("people-invite", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    routes.push(
        "channels.invite",
        Reply::json(200, json!({"success": true})),
    );
    routes.push("channels.invite", captured_refusal("invite_unknown.json"));
    let out = invite(&main, &["bob", "nobody", "carol"]).unwrap();
    assert_eq!(out.added, ["bob", "carol"]);
    assert_eq!(out.failed.len(), 1);
    assert_eq!(out.failed[0].username, "nobody");
    assert_eq!(out.failed[0].refusal, Refusal::UnknownUser);
    assert!(out.stopped.is_none());
    let bodies: Vec<Value> = writes(&s.mock).into_iter().map(|(_, b)| b).collect();
    assert_eq!(
        bodies,
        ["bob", "nobody", "carol"]
            .map(|n| json!({"roomId": MAIN, "username": n}))
            .to_vec()
    );

    // The answer cut on the second name: it is unsure, the third not tried.
    routes.push(
        "channels.invite",
        Reply::json(200, json!({"success": true})),
    );
    routes.push("channels.invite", Reply::cut());
    let out = invite(&main, &["xena", "yuri", "zoe"]).unwrap();
    assert_eq!(out.added, ["xena"]);
    let stop = out.stopped.unwrap();
    assert!(matches!(stop.error.kind, ErrorKind::Network), "{stop:?}");
    assert_eq!(stop.unsure.as_deref(), Some("yuri"));
    assert_eq!(stop.not_tried, ["zoe"]);
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(count(&s.mock, "channels.invite"), 5);

    // A rate limit: nothing carried out, both names not tried.
    routes.push("channels.invite", Reply::rate_limited(1500));
    let out = invite(&main, &["paul", "quinn"]).unwrap();
    assert!(out.added.is_empty());
    let stop = out.stopped.unwrap();
    assert!(matches!(stop.error.kind, ErrorKind::RateLimited { .. }));
    assert_eq!(stop.not_tried, ["paul", "quinn"]);
    // Archived: refused for every name, the call ends at the first.
    routes.push("channels.invite", captured_refusal("invite_archived.json"));
    let out = invite(&main, &["rita", "sam"]).unwrap();
    assert_eq!(out.failed[0].username, "rita");
    assert_eq!(out.failed[0].refusal, Refusal::NotAllowed);
    let stop = out.stopped.unwrap();
    assert_eq!(
        stop.error.kind,
        ErrorKind::Refused {
            refusal: Refusal::NotAllowed
        }
    );
    assert_eq!(stop.not_tried, ["sam"]);
    assert_eq!(count(&s.mock, "channels.invite"), 7);

    let group = open(&s.account, GROUP, &RoomRec::new()).unwrap();
    let out = invite(&group, &["bob"]).unwrap();
    assert_eq!(out.added, ["bob"]);
    assert_eq!(
        writes(&s.mock).last().unwrap(),
        &(
            "groups.invite".to_owned(),
            json!({"roomId": GROUP, "username": "bob"})
        )
    );

    // Refused with nothing asked.
    let asked_before = writes(&s.mock).len();
    let many: Vec<String> = (0..51).map(|i| format!("u{i}")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let long = "u".repeat(256);
    for names in [
        &[][..],
        &many[..],
        &["bob", "Bob"][..],
        &[long.as_str()][..],
        &[""][..],
    ] {
        assert!(matches!(
            invite(&main, names),
            Err(FfiError::InvalidArgument { .. })
        ));
    }
    let other = open(&s.account, OTHER, &RoomRec::new()).unwrap();
    assert_eq!(
        invite(&other, &["bob"]).unwrap_err(),
        refused(Refusal::NotAllowed)
    );
    let dm = open(&s.account, DM_JONAS, &RoomRec::new()).unwrap();
    assert_eq!(
        invite(&dm, &["bob"]).unwrap_err(),
        refused(Refusal::NotAllowed)
    );
    assert_eq!(writes(&s.mock).len(), asked_before);
}

/// `invite_link`: the server's link with its expiry and uses, asked with
/// the desktop's defaults; never in a log line; an address that is neither
/// `https://` nor the account's server is an error that does not quote it;
/// the server's refusal by code; the rule with nothing asked.
#[test]
fn the_invite_link() {
    let logs = logs();
    let (s, routes, _d, _actions) = setup_people("people-link", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/f11/invite_link.json");
    let fixture: Value = serde_json::from_str(&std::fs::read_to_string(fixture).unwrap()).unwrap();
    routes.push("findOrCreateInvite", Reply::json(200, fixture.clone()));
    let link = invite_link(&main).unwrap();
    assert_eq!(link.url, fixture["url"].as_str().unwrap());
    assert!(link.url.contains("F11tok"));
    assert_eq!(link.expires_ms, Some(1_797_491_586_359));
    assert_eq!(link.uses_left, None);
    assert!(!format!("{link:?}").contains("F11tok"));
    assert_eq!(
        writes(&s.mock),
        [(
            "findOrCreateInvite".to_owned(),
            json!({"rid": MAIN, "days": 1, "maxUses": 0})
        )]
    );
    let mut limited = fixture.clone();
    limited["maxUses"] = json!(5);
    limited["uses"] = json!(2);
    limited["expires"] = Value::Null;
    routes.push("findOrCreateInvite", Reply::json(200, limited));
    let link = invite_link(&main).unwrap();
    assert_eq!((link.expires_ms, link.uses_left), (None, Some(3)));

    let mut bad = fixture;
    bad["url"] = json!("http://elsewhere.example/invite/F11secret");
    routes.push("findOrCreateInvite", Reply::json(200, bad));
    let e = invite_link(&main).unwrap_err();
    assert!(matches!(e, FfiError::Server { .. }), "{e:?}");
    assert!(!format!("{e} {e:?}").contains("F11secret"));
    routes.push(
        "findOrCreateInvite",
        Reply::json(
            400,
            json!({"success": false, "error": "[not_authorized]", "errorType": "not_authorized"}),
        ),
    );
    assert_eq!(invite_link(&main), Err(refused(Refusal::NotAllowed)));
    let other = open(&s.account, OTHER, &RoomRec::new()).unwrap();
    assert_eq!(invite_link(&other), Err(refused(Refusal::NotAllowed)));
    assert_eq!(count(&s.mock, "findOrCreateInvite"), 4);
    let lines = logs.flushed();
    assert!(
        !lines
            .iter()
            .any(|l| l.contains("F11tok") || l.contains("F11secret")),
        "a link reached the log"
    );
}

// --- what a call answers: the state shows it, the outcome is never "not
// done" when it may have happened, a later name goes on -----------------------

/// Each streamed copy is newer than the one before.
static STAMP: AtomicI64 = AtomicI64::new(1);

/// `doc` with DDP dates and a newer `_updatedAt`.
fn streamed(mut doc: Value) -> Value {
    for key in ["ts", "ls"] {
        if let Some(d) = doc[key].as_str() {
            let ms = rocketchat::RcDate::parse_iso(d).unwrap().timestamp_millis();
            doc[key] = json!({ "$date": ms });
        }
    }
    doc["_updatedAt"] = json!({"$date": T0 + STAMP.fetch_add(1, Ordering::SeqCst)});
    doc
}

/// The session's stream brings the record of `rid` (one of `extra_rooms`),
/// changed by `change`.
fn room_now(s: &Setup, rid: &str, change: impl FnOnce(&mut Value)) {
    let mut doc = extra_rooms()
        .1
        .into_iter()
        .find(|r| r["_id"] == rid)
        .unwrap();
    change(&mut doc);
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/rooms-changed"),
        json!(["updated", streamed(doc)]),
    );
}

/// The session's stream brings alice's subscription to `rid` (she an owner
/// there), changed by `change`.
fn sub_now(s: &Setup, rid: &str, change: impl FnOnce(&mut Value)) {
    let mut doc = sub_event(rid);
    doc["roles"] = json!(["owner"]);
    change(&mut doc);
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", streamed(doc)]),
    );
}

/// Mute and ignore answer once the account's copy shows them (the room's
/// `muted` list, the subscription's `ignored` list, which the stream brings
/// after the server's answer): the card read once right after the answer
/// offers the opposite action.
#[test]
fn mute_and_ignore_answer_once_the_card_shows_them() {
    let (s, _routes, d, _actions) = setup_people("people-shown", false);
    s.account
        .set_room_action_wait_for_tests(Duration::from_secs(60));
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    assert_eq!(
        bob_in(&s, &d, MAIN, false, &[]).unwrap().mute,
        MuteAction::Mute
    );
    let muting = act_in_thread(&main, MemberAction::Mute);
    s.mock
        .wait_request(|r| r.is("POST", &path("rooms.muteUser")));
    std::thread::sleep(QUIET_WINDOW);
    assert!(!muting.is_finished(), "answered before the room shows it");
    room_now(&s, MAIN, |r| r["muted"] = json!(["bob"]));
    assert_eq!(join_within(muting), Ok(()));
    assert_eq!(
        bob_in(&s, &d, MAIN, false, &[]).unwrap().mute,
        MuteAction::Unmute
    );

    let ignoring = act_in_thread(&main, MemberAction::Ignore);
    s.mock
        .wait_request(|r| r.is("GET", &path("chat.ignoreUser")));
    std::thread::sleep(QUIET_WINDOW);
    assert!(
        !ignoring.is_finished(),
        "answered before the subscription shows it"
    );
    sub_now(&s, MAIN, |e| e["ignored"] = json!([CAPTURED_BOB]));
    assert_eq!(join_within(ignoring), Ok(()));
    let card = bob_in(&s, &d, MAIN, false, &[]).unwrap();
    assert_eq!(card.ignore, IgnoreAction::Unignore);
    assert_eq!(card.mute, MuteAction::Unmute);
}

/// When the stream's copy does not come, the bound applies a mute, an
/// unmute and an ignore to the copy the request started from and the call
/// answers `Ok` after that publish: the card shows it. A newer copy that
/// came meanwhile stands.
#[test]
fn at_the_bound_mute_and_ignore_are_applied() {
    let (s, routes, d, _actions) = setup_people("people-member-bound", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let card = || bob_in(&s, &d, MAIN, false, &[]).unwrap();
    assert_eq!(act(&main, CAPTURED_BOB, "bob", MemberAction::Mute), Ok(()));
    assert_eq!(card().mute, MuteAction::Unmute);
    assert_eq!(
        act(&main, CAPTURED_BOB, "bob", MemberAction::Ignore),
        Ok(())
    );
    assert_eq!(card().ignore, IgnoreAction::Unignore);
    assert_eq!(
        act(&main, CAPTURED_BOB, "bob", MemberAction::Unmute),
        Ok(())
    );
    assert_eq!(card().mute, MuteAction::Mute);
    assert_eq!(
        act(&main, CAPTURED_BOB, "bob", MemberAction::Unignore),
        Ok(())
    );
    assert_eq!(card().ignore, IgnoreAction::Ignore);

    // A newer copy of the room (another client's topic, bob not muted)
    // comes while the mute's request runs: it stands.
    let gate = Gate::new();
    routes.push(
        "rooms.muteUser",
        Reply::json(200, json!({"success": true})).held(&gate),
    );
    let muting = act_in_thread(&main, MemberAction::Mute);
    wait_until("the second mute", || count(&s.mock, "rooms.muteUser") == 2);
    room_now(&s, MAIN, |r| r["topic"] = json!("theirs"));
    wait_until("the newer copy", || {
        details(&main).is_ok_and(|d| d.topic.as_deref() == Some("theirs"))
    });
    gate.open();
    assert_eq!(join_within(muting), Ok(()));
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(card().mute, MuteAction::Mute);
    assert_eq!(details(&main).unwrap().topic.as_deref(), Some("theirs"));
}

/// In a read-only room the account changes the lists as the server does: a
/// mute only takes the member out of `unmuted` (so an owner, who has
/// `post-readonly` and sees as muted only whom `muted` lists, is offered
/// Mute again), an unmute takes him out of `muted` and adds him to
/// `unmuted` (so a moderator without `post-readonly`, who sees as muted
/// whom `unmuted` does not list, is offered Mute). At the bound, no
/// stream's copy.
#[test]
fn in_a_read_only_room_the_lists_change_as_the_servers() {
    let (s, _routes, d, _actions) = setup_people("people-ro-lists", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    room_now(&s, MAIN, |r| {
        r["ro"] = json!(true);
        r["unmuted"] = json!(["bob"]);
    });
    wait_until("the read-only room", || {
        details(&main).is_ok_and(|g| g.read_only)
    });
    let card = |rid| bob_in(&s, &d, rid, false, &[]).unwrap().mute;
    assert_eq!(card(MAIN), MuteAction::Mute);
    assert_eq!(act(&main, CAPTURED_BOB, "bob", MemberAction::Mute), Ok(()));
    assert_eq!(card(MAIN), MuteAction::Mute, "the mute added to `muted`");

    // RO: alice a moderator without `post-readonly`.
    let ro = open(&s.account, RO, &RoomRec::new()).unwrap();
    assert_eq!(card(RO), MuteAction::Unmute);
    assert_eq!(act(&ro, CAPTURED_BOB, "bob", MemberAction::Unmute), Ok(()));
    assert_eq!(card(RO), MuteAction::Mute, "the unmute not in `unmuted`");
    assert_eq!(act(&ro, CAPTURED_BOB, "bob", MemberAction::Mute), Ok(()));
    assert_eq!(card(RO), MuteAction::Unmute);
    assert_eq!(count(&s.mock, "rooms.muteUser"), 2);
    assert_eq!(count(&s.mock, "rooms.unmuteUser"), 1);
}

/// At the bound an ignore is not applied over a subscription copy newer
/// than the one its request started from: that copy stands.
#[test]
fn at_the_bound_an_ignore_leaves_a_newer_subscription() {
    let (s, routes, d, _actions) = setup_people("people-ignore-newer", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.push(
        "chat.ignoreUser",
        Reply::json(200, json!({"success": true})).held(&gate),
    );
    let ignoring = act_in_thread(&main, MemberAction::Ignore);
    s.mock
        .wait_request(|r| r.is("GET", &path("chat.ignoreUser")));
    sub_now(&s, MAIN, |e| {
        e["name"] = json!("theirs");
        e["fname"] = json!("theirs");
    });
    let listed_as = |name: &str| {
        s.account
            .room_list()
            .sections
            .iter()
            .flat_map(|x| &x.rooms)
            .any(|e| e.rid == MAIN && e.room_name == name)
    };
    wait_until("the newer subscription", || listed_as("theirs"));
    gate.open();
    assert_eq!(join_within(ignoring), Ok(()));
    let card = bob_in(&s, &d, MAIN, false, &[]).unwrap();
    assert_eq!(
        card.ignore,
        IgnoreAction::Ignore,
        "applied over the newer copy"
    );
    assert!(listed_as("theirs"));
}

/// Two member actions on the same member, the second asked while the first
/// runs, and a third behind it: three requests in order, the next sent only
/// after the one before answered, each answered once the room shows its
/// own change.
#[test]
fn member_actions_on_one_member_are_each_their_own() {
    let (s, routes, d, _actions) = setup_people("people-member-queue", false);
    s.account
        .set_room_action_wait_for_tests(Duration::from_secs(60));
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.push(
        "rooms.muteUser",
        Reply::json(200, json!({"success": true})).held(&gate),
    );
    let muting = act_in_thread(&main, MemberAction::Mute);
    s.mock
        .wait_request(|r| r.is("POST", &path("rooms.muteUser")));
    let r = main.clone();
    let unmuting = begun(async move {
        r.member_action(CAPTURED_BOB.into(), "bob".into(), MemberAction::Unmute)
            .await
    });
    let r = main.clone();
    let again = begun(async move {
        r.member_action(CAPTURED_BOB.into(), "bob".into(), MemberAction::Mute)
            .await
    });
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(count(&s.mock, "rooms.unmuteUser"), 0);
    gate.open();
    room_now(&s, MAIN, |r| r["muted"] = json!(["bob"]));
    assert_eq!(join_within(muting), Ok(()));
    s.mock
        .wait_request(|r| r.is("POST", &path("rooms.unmuteUser")));
    room_now(&s, MAIN, |r| r["muted"] = json!([]));
    assert_eq!(join_within(unmuting), Ok(()));
    assert_eq!(
        bob_in(&s, &d, MAIN, false, &[]).unwrap().mute,
        MuteAction::Mute
    );
    wait_until("the second mute", || count(&s.mock, "rooms.muteUser") == 2);
    room_now(&s, MAIN, |r| r["muted"] = json!(["bob"]));
    assert_eq!(join_within(again), Ok(()));
    assert_eq!(
        bob_in(&s, &d, MAIN, false, &[]).unwrap().mute,
        MuteAction::Unmute
    );
    let order: Vec<String> = writes(&s.mock).into_iter().map(|(n, _)| n).collect();
    assert_eq!(
        order,
        ["rooms.muteUser", "rooms.unmuteUser", "rooms.muteUser"]
    );
}

/// A reply whose head says 100 bytes and whose body ends after ten: the
/// server read the request (and may have acted); the answer broke off.
fn cut_body() -> Reply {
    Reply::raw(200, "application/json", "{\"success\"")
        .without_length()
        .header("content-length", "100")
}

/// A write whose answer broke off after its headers, or came whole and was
/// not understood, may have happened: never "not tried" (an invite's name is
/// `unsure`), the kind `Network` for an answer cut, `Internal` for one not
/// understood; nothing is asked again.
#[test]
fn an_answer_cut_or_not_understood_may_have_happened() {
    let (s, routes, _d, _actions) = setup_people("people-cut", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    routes.push(
        "channels.invite",
        Reply::json(200, json!({"success": true})),
    );
    routes.push("channels.invite", cut_body());
    let out = invite(&main, &["a1", "b1", "c1"]).unwrap();
    assert_eq!(out.added, ["a1"]);
    let stop = out.stopped.unwrap();
    assert_eq!(stop.error.kind, ErrorKind::Network);
    assert_eq!(stop.unsure.as_deref(), Some("b1"));
    assert_eq!(stop.not_tried, ["c1"]);

    routes.push(
        "channels.invite",
        Reply::raw(200, "text/html", "<html>a proxy's page</html>"),
    );
    let out = invite(&main, &["d1", "e1"]).unwrap();
    assert!(out.added.is_empty() && out.failed.is_empty());
    let stop = out.stopped.unwrap();
    assert_eq!(stop.error.kind, ErrorKind::Internal);
    assert_eq!(stop.unsure.as_deref(), Some("d1"));
    assert_eq!(stop.not_tried, ["e1"]);

    routes.push("channels.addModerator", cut_body());
    let e = act(&main, CAPTURED_BOB, "bob", MemberAction::SetModerator).unwrap_err();
    assert!(matches!(e, FfiError::Network { .. }), "{e:?}");
    routes.push("findOrCreateInvite", cut_body());
    let e = invite_link(&main).unwrap_err();
    assert!(matches!(e, FfiError::Network { .. }), "{e:?}");
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(count(&s.mock, "channels.invite"), 3);
    assert_eq!(count(&s.mock, "channels.addModerator"), 1);
    assert_eq!(count(&s.mock, "findOrCreateInvite"), 1);
}

/// The endpoint of `action` on a member of MAIN.
fn endpoint(action: MemberAction) -> &'static str {
    match action {
        MemberAction::SetOwner => "channels.addOwner",
        MemberAction::Remove => "channels.kick",
        MemberAction::Mute => "rooms.muteUser",
        _ => "chat.ignoreUser",
    }
}

/// A role, a removal, a mute, an ignoring.
const KINDS: [MemberAction; 4] = [
    MemberAction::SetOwner,
    MemberAction::Remove,
    MemberAction::Mute,
    MemberAction::Ignore,
];

/// A failed action says whether it may have been carried out: not after a
/// refusal, a rate limit or a request that never left; perhaps after a failure
/// of the server and an answer lost or cut.
#[test]
fn a_failed_action_says_whether_it_may_have_happened() {
    let (s, routes, _d, _actions) = setup_people("people-outcome", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    for action in KINDS {
        for (reply, open) in outcomes() {
            routes.push(endpoint(action), reply);
            let e = act(&main, CAPTURED_BOB, "bob", action).unwrap_err();
            assert_eq!(e.may_have_happened(), open, "{action:?}: {e:?}");
        }
    }
    s.mock.close();
    for action in KINDS {
        assert_eq!(
            act(&main, CAPTURED_BOB, "bob", action),
            Err(FfiError::NotConnected)
        );
    }
}

/// A sign-out leaves an action whose request is out the server's answer, a
/// closed handle too; the end of the account says that it may have happened;
/// one the server carried out is done although its change never came. Seen
/// red with `NotSignedIn` for all at the sign-out.
#[test]
fn the_ends_of_a_running_action() {
    let log_out = |s: &Setup| {
        let a = s.account.clone();
        call("logout", async move { a.logout(false).await }).unwrap();
    };
    for (n, action) in KINDS.into_iter().enumerate() {
        let (s, routes, _d, _actions) = setup_people(&format!("people-ends-{n}"), false);
        let asked = |n: usize| {
            wait_until("the request", || count(&s.mock, endpoint(action)) == n);
        };
        for (i, lost) in [false, true].into_iter().enumerate() {
            let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
            let gate = Gate::new();
            let ok = Reply::json(200, json!({"success": true}));
            let reply = if lost { Reply::cut() } else { ok };
            routes.push(endpoint(action), reply.held(&gate));
            let running = act_in_thread(&main, action);
            asked(i + 1);
            main.detach();
            log_out(&s);
            std::thread::sleep(QUIET_WINDOW);
            assert!(!running.is_finished(), "{action:?}");
            gate.open();
            let r = join_within(running);
            match lost {
                false => assert_eq!(r, Ok(()), "{action:?}"),
                true => assert!(r.unwrap_err().may_have_happened(), "{action:?}"),
            }
            sign_in(&s.account, &s.rec);
        }
        let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
        let gate = Gate::new();
        routes.push(endpoint(action), Reply::cut().held(&gate));
        let running = act_in_thread(&main, action);
        asked(3);
        let (rk, sid) = (s.rk.clone(), s.account.server_id());
        call("remove_server", async move { rk.remove_server(sid).await }).unwrap();
        assert_eq!(join_within(running), Err(FfiError::AccountStopped));
        gate.open();
    }

    let (s, _routes, _d, _actions) = setup_people("people-ends-confirmed", false);
    s.account
        .set_room_action_wait_for_tests(Duration::from_secs(60));
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let muting = act_in_thread(&main, MemberAction::Mute);
    wait_until("the mute", || count(&s.mock, "rooms.muteUser") == 1);
    std::thread::sleep(QUIET_WINDOW);
    assert!(!muting.is_finished());
    log_out(&s);
    assert_eq!(join_within(muting), Ok(()));
}

/// The room goes away between the server's answer and the change that would
/// show the action: it was carried out. Seen red with the room's `UnknownRoom`.
#[test]
fn done_in_a_room_that_went_away() {
    for action in [MemberAction::Mute, MemberAction::Ignore] {
        let (s, routes, _d, _actions) =
            setup_people(&format!("people-room-gone-{action:?}"), false);
        s.account
            .set_room_action_wait_for_tests(Duration::from_secs(60));
        let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
        let gate = Gate::new();
        let ok = Reply::json(200, json!({"success": true}));
        routes.push(endpoint(action), ok.held(&gate));
        let running = act_in_thread(&main, action);
        wait_until("the request", || count(&s.mock, endpoint(action)) == 1);
        for (what, doc) in [
            (
                "subscriptions-changed",
                json!({"_id": format!("s-{MAIN}"), "rid": MAIN}),
            ),
            ("rooms-changed", json!({"_id": MAIN})),
        ] {
            s.mock.stream(
                "stream-notify-user",
                &format!("{UID}/{what}"),
                json!(["removed", doc]),
            );
        }
        wait_until("the room gone", || {
            let list = s.account.room_list();
            !list
                .sections
                .iter()
                .flat_map(|x| &x.rooms)
                .any(|e| e.rid == MAIN)
        });
        gate.open();
        assert_eq!(join_within(running), Ok(()), "{action:?}");
    }
}

/// An invite goes on to its last name when the host lets its handle go
/// (detached and dropped while the first name's request runs): the handle
/// is checked only at the call's turn.
#[test]
fn an_invite_goes_on_when_its_handle_is_let_go() {
    let (s, routes, _d, _actions) = setup_people("people-let-go", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.push(
        "channels.invite",
        Reply::json(200, json!({"success": true})).held(&gate),
    );
    let r = main.clone();
    poll_once_and_drop(async move {
        let _ = r.invite(vec!["a1".into(), "b1".into(), "c1".into()]).await;
    });
    s.mock
        .wait_request(|r| r.is("POST", &path("channels.invite")));
    main.detach();
    drop(main);
    gate.open();
    wait_until("the three names", || count(&s.mock, "channels.invite") == 3);
    let bodies: Vec<Value> = writes(&s.mock).into_iter().map(|(_, b)| b).collect();
    assert_eq!(
        bodies,
        ["a1", "b1", "c1"]
            .map(|n| json!({"roomId": MAIN, "username": n}))
            .to_vec()
    );
}

/// The authority of `url` as an RFC 3986 parser reads it (Android's `Uri`):
/// what follows `//` up to the first `/`, `?` or `#`.
fn authority(url: &str) -> &str {
    let rest = url.split_once("//").map_or("", |(_, r)| r);
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    &rest[..end]
}

/// The invite link handed to the host is the address as it was checked and
/// written out again: a backslash, which the facade's parser reads as `/`,
/// is a `/` in it, so that another parser reads the same host. Hostile
/// addresses are refused.
#[test]
fn the_invite_link_is_the_address_checked() {
    let (s, routes, _d, _actions) = setup_people("people-link-parsed", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let port = s.mock.port();
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/f11/invite_link.json");
    let fixture: Value = serde_json::from_str(&std::fs::read_to_string(fixture).unwrap()).unwrap();
    let here = format!("127.0.0.1:{port}");
    let cases: Vec<(String, Option<&str>)> = vec![
        (format!("http://{here}/invite/ok"), Some(here.as_str())),
        (
            format!("http://{here}\\@evil.example/invite/x"),
            Some(here.as_str()),
        ),
        (
            "https://evil.example/invite/x".to_owned(),
            Some("evil.example"),
        ),
        (format!("http://{here}@evil.example/invite/x"), None),
        (format!("http://{here}.evil.example/invite/x"), None),
        (
            format!("http://127.0.0.1.evil.example:{port}/invite/x"),
            None,
        ),
        (format!("http://localhost:{port}/invite/x"), None),
        (
            format!("https://go.rocket.chat/{}", "a".repeat(1 << 20)),
            None,
        ),
    ];
    for (url, host) in cases {
        let mut f = fixture.clone();
        f["url"] = json!(url);
        routes.push("findOrCreateInvite", Reply::json(200, f));
        let got = invite_link(&main);
        let short: String = url.chars().take(60).collect();
        match host {
            Some(host) => {
                let link = got.unwrap_or_else(|e| panic!("{short}: {e:?}"));
                assert_eq!(authority(&link.url), host, "{short}");
                assert!(!link.url.contains('\\'), "{short}");
            }
            None => assert!(
                matches!(got, Err(FfiError::Server { .. })),
                "{short}: {:?}",
                got.map(|_| "a link")
            ),
        }
    }
}

/// The rule is asked again before each later name of an invite: alice's
/// owner role goes while the first name's request runs, the next names are
/// not asked.
#[test]
fn the_rule_is_asked_before_each_name() {
    let (s, routes, _d, _actions) = setup_people("people-rule-names", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.push(
        "channels.invite",
        Reply::json(200, json!({"success": true})).held(&gate),
    );
    let inviting = invite_in_thread(&main, &["a1", "b1", "c1"]);
    s.mock
        .wait_request(|r| r.is("POST", &path("channels.invite")));
    sub_now(&s, MAIN, |e| e["roles"] = json!([]));
    wait_until("the role gone", || !offers(&main).0);
    gate.open();
    let out = join_within(inviting).unwrap();
    assert_eq!(out.added, ["a1"]);
    let stop = out.stopped.unwrap();
    assert_eq!(
        stop.error.kind,
        ErrorKind::Refused {
            refusal: Refusal::NotAllowed
        }
    );
    assert_eq!(stop.not_tried, ["b1", "c1"]);
    assert_eq!(count(&s.mock, "channels.invite"), 1);
}

/// No connection could be made: an invite stops `NotConnected` with every
/// name not tried (never unsure), the link is `NotConnected`.
#[test]
fn nothing_sent_without_a_connection() {
    let (s, _routes, _d, _actions) = setup_people("people-unsent", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    s.mock.close();
    let out = invite(&main, &["a1", "b1"]).unwrap();
    assert!(out.added.is_empty() && out.failed.is_empty());
    let stop = out.stopped.unwrap();
    assert_eq!(stop.error.kind, ErrorKind::NotConnected);
    assert_eq!(stop.unsure, None);
    assert_eq!(stop.not_tried, ["a1", "b1"]);
    assert_eq!(invite_link(&main), Err(FfiError::NotConnected));
}

/// A handle closed while its writes wait behind a favourite: each is
/// refused at its turn (an invite's first name too) and asks nothing.
#[test]
fn a_handle_closed_before_the_turn() {
    let (s, _routes, _d, actions) = setup_people("people-closed-turn", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    actions
        .favorite
        .push(Reply::json(200, json!({"success": true})).held(&gate));
    let r = main.clone();
    let favourite = std::thread::spawn(move || set_favorite(&r, true));
    s.mock.wait_request(|r| r.is("POST", FAVORITE_PATH));
    let r = main.clone();
    let member = begun(async move {
        r.member_action(
            CAPTURED_BOB.into(),
            "bob".into(),
            MemberAction::SetModerator,
        )
        .await
    });
    let r = main.clone();
    let inviting = begun(async move { r.invite(vec!["carol".into()]).await });
    let r = main.clone();
    let link = begun(async move { r.invite_link().await });
    main.detach();
    gate.open();
    let _ = join_within(favourite);
    assert_eq!(join_within(member), Err(FfiError::UnknownRoom));
    assert_eq!(join_within(inviting).unwrap_err(), FfiError::UnknownRoom);
    assert_eq!(join_within(link).unwrap_err(), FfiError::UnknownRoom);
    std::thread::sleep(QUIET_WINDOW);
    assert!(writes(&s.mock).is_empty(), "{:?}", writes(&s.mock));
}

/// The invite link has its own rule (`create-invite-links`): a member who
/// may add people but not make links is offered no link and asks nothing.
#[test]
fn the_link_has_its_own_rule() {
    let s = setup_with("people-link-rule", |mock| {
        permissions(mock);
        let grants: [(&str, &[&str]); 5] = [
            ("add-user-to-joined-room", &["admin", "owner", "moderator"]),
            ("create-invite-links", &["admin"]),
            ("leave-c", &["admin", "user"]),
            ("view-c-room", &["admin", "user"]),
            ("set-moderator", &["admin", "owner"]),
        ];
        let list: Vec<Value> = grants
            .iter()
            .map(|(id, roles)| json!({"_id": id, "roles": roles, "_updatedAt": iso(T0)}))
            .collect();
        mock.route(
            "GET",
            "/api/v1/permissions.listAll",
            Reply::json(200, json!({"update": list, "remove": [], "success": true})),
        );
        people_rooms(mock);
    });
    let _routes = Routes::install(&s.mock);
    let _details = DetailsRoutes::install(&s.mock);
    let _actions = ActionRoutes::install(&s.mock);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    wait_until("the add-people offer", || offers(&main).0);
    assert_eq!(offers(&main), (true, false));
    assert_eq!(invite_link(&main), Err(refused(Refusal::NotAllowed)));
    assert_eq!(count(&s.mock, "findOrCreateInvite"), 0);
}

/// "Already a leader" and "not an owner" are `NoChange`.
#[test]
fn no_change_codes() {
    let (s, routes, _d, _actions) = setup_people("people-no-change", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    for (write, code, action) in [
        (
            "channels.addLeader",
            "error-user-already-leader",
            MemberAction::SetLeader,
        ),
        (
            "channels.removeOwner",
            "error-user-not-owner",
            MemberAction::RemoveOwner,
        ),
    ] {
        routes.push(
            write,
            Reply::json(
                400,
                json!({"success": false, "errorType": code, "error": "x"}),
            ),
        );
        assert_eq!(
            act(&main, CAPTURED_BOB, "bob", action),
            Err(refused(Refusal::NoChange)),
            "{code}"
        );
    }
}

/// A muted list longer than the account keeps whole, bob not in its kept
/// tail: whether he is muted is not known, the card offers both.
#[test]
fn an_unknown_mute_offers_either() {
    let (s, _routes, d, _actions) = setup_people("people-mute-either", false);
    let muted: Vec<String> = (0..6_000).map(|i| format!("user{i:0>6}")).collect();
    room_now(&s, MAIN, |r| r["muted"] = json!(muted));
    wait_until("the long list", || {
        bob_in(&s, &d, MAIN, false, &[]).is_some_and(|m| m.mute != MuteAction::Mute)
    });
    assert_eq!(
        bob_in(&s, &d, MAIN, false, &[]).unwrap().mute,
        MuteAction::Either
    );
}
