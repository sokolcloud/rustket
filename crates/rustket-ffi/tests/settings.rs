//! A room's settings, archiving and deleting (`Room.settings`,
//! `Room.save_settings`, `Room.set_archived`, `Room.delete`,
//! `RoomActions.edit`, `archive`, `delete`) against the mock server of
//! `support/mock_rc.rs`, with the rooms of `support/rooms.rs` and the dev
//! server's refusals captured in `tests/fixtures/f11/`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use rocketchat::RcDate;
use rustket_ffi::{
    ArchiveAction, FfiError, Refusal, Room, RoomClosedReason, RoomKind, RoomSettings,
    RoomSettingsChanges, SettingLocks,
};
use serde_json::{Value, json};
use support::account::*;
use support::details::*;
use support::find::{ARCHIVED, DM_JONAS, Scripted, extra_rooms, listed, serve_rooms};
use support::mock_rc::{Gate, MockRc, Reply, UID};
use support::proxied;
use support::rooms::*;

/// Bounds a window in which something must not happen.
const QUIET_WINDOW: Duration = Duration::from_millis(300);

/// A private group of which alice is an owner.
const GROUP: &str = "r-group";
/// A team's main room of which alice is an owner.
const TEAM: &str = "r-team";
/// A broadcast channel of which alice is an owner.
const BCAST: &str = "r-bcast";
/// A default channel of which alice is an owner.
const DEFAULT: &str = "r-default";
/// A channel of which alice is an owner, whose topic is longer than the
/// facade keeps (3,000 characters) and whose description has a double space.
const LONG: &str = "r-long";

const SAVE_PATH: &str = "/api/v1/rooms.saveRoomSettings";
const ARCHIVE_PATH: &str = "/api/v1/rooms.changeArchivationState";
const DELETE_PATH: &str = "/api/v1/rooms.delete";

fn refused(refusal: Refusal) -> FfiError {
    FfiError::Refused { refusal }
}

fn ok() -> Reply {
    Reply::json(200, json!({"success": true}))
}

/// The permissions of this slice as Rocket.Chat 8.9.1 grants them by
/// default.
fn permissions(mock: &MockRc) {
    let grants: [(&str, &[&str]); 13] = [
        ("edit-room", &["admin", "owner", "moderator"]),
        ("archive-room", &["admin", "owner"]),
        ("unarchive-room", &["admin"]),
        ("delete-c", &["admin", "owner"]),
        ("delete-p", &["admin", "owner"]),
        ("delete-d", &["admin"]),
        ("create-c", &["admin", "user"]),
        ("create-p", &["admin", "user"]),
        ("set-readonly", &["admin", "owner"]),
        ("set-react-when-readonly", &["admin", "owner"]),
        ("leave-c", &["admin", "user"]),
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

fn long_topic() -> String {
    "t".repeat(3000)
}

/// The account's rooms as REST serves them: those of `support::rooms` and
/// `extra_rooms`, alice an owner of MAIN, RO, ARCHIVED and THREADS, a moderator of
/// QUIET, a plain member of OTHER; and GROUP, TEAM, BCAST, DEFAULT, LONG.
fn all_rooms() -> (Vec<Value>, Vec<Value>) {
    let (subs, mut all) = extra_rooms();
    let mut subs: Vec<Value> = subs
        .into_iter()
        .map(|mut s| {
            let roles = match s["rid"].as_str().unwrap() {
                MAIN | RO | ARCHIVED | THREADS => json!(["owner"]),
                QUIET => json!(["moderator"]),
                _ => return s,
            };
            s["roles"] = roles;
            s
        })
        .collect();
    for r in &mut all {
        if r["_id"] == MAIN {
            r["topic"] = json!("The topic");
            r["announcement"] = json!("News");
            r["description"] = json!("About");
        }
    }
    for (rid, t, extra) in [
        (GROUP, "p", json!({})),
        (TEAM, "c", json!({"teamMain": true, "teamId": "t-1"})),
        (BCAST, "c", json!({"broadcast": true, "ro": true})),
        (DEFAULT, "c", json!({"default": true})),
        (
            LONG,
            "c",
            json!({"topic": long_topic(), "description": "two  spaces"}),
        ),
    ] {
        let mut s = sub(rid, t, 0, None);
        s["roles"] = json!(["owner"]);
        if rid == TEAM {
            s["teamMain"] = json!(true);
        }
        subs.push(s);
        all.push(room(rid, t, extra));
    }
    (subs, all)
}

/// `me.json` with the global roles `roles`.
fn me_with_roles(mock: &MockRc, roles: &[&str]) {
    let mut me: Value = serde_json::from_str(&support::mock_rc::fixture("me.json")).unwrap();
    me["roles"] = json!(roles);
    mock.route("GET", "/api/v1/me", Reply::json(200, me));
}

struct Routes {
    save: Arc<Scripted>,
    archive: Arc<Scripted>,
    delete: Arc<Scripted>,
}

fn setup_settings(name: &str, admin: bool) -> (Setup, Routes, ActionRoutes) {
    let s = setup_with(name, move |mock| {
        permissions(mock);
        let (subs, all) = all_rooms();
        serve_rooms(mock, subs, all);
        if admin {
            me_with_roles(mock, &["user", "admin"]);
        }
    });
    let post = |path: &str| Scripted::install(&s.mock, "POST", path, ok());
    let routes = Routes {
        save: post(SAVE_PATH),
        archive: post(ARCHIVE_PATH),
        delete: post(DELETE_PATH),
    };
    let actions = ActionRoutes::install(&s.mock);
    (s, routes, actions)
}

/// Each streamed change is newer than the one before.
static STAMP: AtomicI64 = AtomicI64::new(1);

/// `doc` with DDP dates and a newer `_updatedAt`.
fn streamed(mut doc: Value) -> Value {
    for key in ["ts", "ls"] {
        if let Some(d) = doc[key].as_str() {
            let ms = RcDate::parse_iso(d).unwrap().timestamp_millis();
            doc[key] = json!({ "$date": ms });
        }
    }
    doc["_updatedAt"] = json!({"$date": T0 + STAMP.fetch_add(1, Ordering::SeqCst)});
    doc
}

fn room_doc(rid: &str) -> Value {
    all_rooms().1.into_iter().find(|r| r["_id"] == rid).unwrap()
}

fn sub_doc(rid: &str) -> Value {
    all_rooms().0.into_iter().find(|s| s["rid"] == rid).unwrap()
}

/// The session's stream brings the room's record of `rid`, changed by
/// `change` (from the served record).
fn room_changed(s: &Setup, rid: &str, change: impl FnOnce(&mut Value)) {
    let mut doc = room_doc(rid);
    change(&mut doc);
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/rooms-changed"),
        json!(["updated", streamed(doc)]),
    );
}

/// The session's stream brings the user's subscription to `rid`, changed by
/// `change`.
fn sub_changed(s: &Setup, rid: &str, change: impl FnOnce(&mut Value)) {
    let mut doc = sub_doc(rid);
    change(&mut doc);
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", streamed(doc)]),
    );
}

/// The session's stream says `rid` is gone (the subscription and the room).
fn deleted(s: &Setup, rid: &str) {
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["removed", streamed(sub_doc(rid))]),
    );
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/rooms-changed"),
        json!(["removed", streamed(room_doc(rid))]),
    );
}

fn settings(room: &Arc<Room>) -> Result<RoomSettings, FfiError> {
    let r = room.clone();
    call("settings", async move { r.settings().await })
}

fn save(room: &Arc<Room>, changes: RoomSettingsChanges) -> Result<(), FfiError> {
    let r = room.clone();
    call(
        "save_settings",
        async move { r.save_settings(changes).await },
    )
}

fn save_in_thread(
    room: &Arc<Room>,
    changes: RoomSettingsChanges,
) -> std::thread::JoinHandle<Result<(), FfiError>> {
    let r = room.clone();
    std::thread::spawn(move || save(&r, changes))
}

fn archive(room: &Arc<Room>, on: bool) -> Result<(), FfiError> {
    let r = room.clone();
    call("set_archived", async move { r.set_archived(on).await })
}

fn delete(room: &Arc<Room>) -> Result<(), FfiError> {
    let r = room.clone();
    call("delete", async move { r.delete().await })
}

fn changes() -> RoomSettingsChanges {
    RoomSettingsChanges::default()
}

fn saves(mock: &MockRc) -> Vec<Value> {
    mock.requests_to("POST", SAVE_PATH)
        .iter()
        .map(|r| r.json())
        .collect()
}

const NONE_LOCKED: SettingLocks = SettingLocks {
    name: false,
    topic: false,
    announcement: false,
    description: false,
    private: false,
    read_only: false,
    react_when_read_only: false,
    hide_system_messages: false,
};

const ALL_LOCKED: SettingLocks = SettingLocks {
    name: true,
    topic: true,
    announcement: true,
    description: true,
    private: true,
    read_only: true,
    react_when_read_only: true,
    hide_system_messages: true,
};

/// The offer of edit, archive and delete of `rid`, and its locks.
fn offer(s: &Setup, rid: &str) -> (bool, ArchiveAction, bool, SettingLocks) {
    let room = open(&s.account, rid, &RoomRec::new()).unwrap();
    let a = details(&room).unwrap().actions;
    let locks = settings(&room).unwrap().locks;
    room.detach();
    (a.edit, a.archive, a.delete, locks)
}

/// What is offered and locked, by the desktop's rules, for an owner, a
/// moderator and a plain member, in a channel, a private group, a direct
/// message, a team's main room, a broadcast room, a default room, an
/// archived room; and the values `settings` shows, bounded. Nothing asked.
#[test]
fn what_is_offered_and_locked() {
    if proxied() {
        return;
    }
    let (s, _routes, _actions) = setup_settings("settings-offered", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let before = s.mock.requests().len();
    let got = settings(&main).unwrap();
    assert_eq!(
        got,
        RoomSettings {
            name: "main".into(),
            topic: "The topic".into(),
            announcement: "News".into(),
            description: "About".into(),
            private: false,
            read_only: false,
            react_when_read_only: false,
            hide_system_messages: false,
            locks: NONE_LOCKED,
        }
    );
    // An owner of a channel.
    assert_eq!(
        offer(&s, MAIN),
        (true, ArchiveAction::Archive, true, NONE_LOCKED)
    );
    // An owner of a private group.
    let group = open(&s.account, GROUP, &RoomRec::new()).unwrap();
    assert!(settings(&group).unwrap().private);
    assert_eq!(
        offer(&s, GROUP),
        (true, ArchiveAction::Archive, true, NONE_LOCKED)
    );
    // A moderator: edits, but neither the read-only marks, archiving nor
    // deleting.
    let moderator = SettingLocks {
        read_only: true,
        react_when_read_only: true,
        ..NONE_LOCKED
    };
    assert_eq!(
        offer(&s, QUIET),
        (true, ArchiveAction::NotOffered, false, moderator)
    );
    // A plain member, a direct message: nothing.
    for rid in [OTHER, DM_JONAS] {
        assert_eq!(
            offer(&s, rid),
            (false, ArchiveAction::NotOffered, false, ALL_LOCKED),
            "{rid}"
        );
    }
    // A team's main room is not deleted from here.
    assert_eq!(
        offer(&s, TEAM),
        (true, ArchiveAction::Archive, false, NONE_LOCKED)
    );
    // A broadcast room keeps read-only.
    let broadcast = SettingLocks {
        read_only: true,
        react_when_read_only: true,
        ..NONE_LOCKED
    };
    assert_eq!(
        offer(&s, BCAST),
        (true, ArchiveAction::Archive, true, broadcast)
    );
    // A default room changes type only for an administrator.
    let default = SettingLocks {
        private: true,
        ..NONE_LOCKED
    };
    assert_eq!(
        offer(&s, DEFAULT),
        (true, ArchiveAction::Archive, true, default)
    );
    // An archived room: only an administrator unarchives it.
    assert_eq!(offer(&s, ARCHIVED).1, ArchiveAction::NotOffered);
    // A topic longer than the facade keeps: shown cut, locked. A
    // description within the bound: the room's own, its double space kept.
    let long = open(&s.account, LONG, &RoomRec::new()).unwrap();
    let got = settings(&long).unwrap();
    assert_eq!(got.topic.chars().count(), 2000);
    assert!(got.topic.ends_with('…'));
    assert!(got.locks.topic && !got.locks.description);
    assert_eq!(got.description, "two  spaces");
    // `settings` and `details` asked nothing (the handles' own requests
    // aside).
    let asked: Vec<String> = s.mock.requests()[before..]
        .iter()
        .map(|r| r.path.clone())
        .filter(|p| !p.contains("history") && !p.contains("subscriptions.read"))
        .collect();
    assert!(asked.is_empty(), "{asked:?}");
    main.detach();
    assert_eq!(settings(&main), Err(FfiError::UnknownRoom));
}

/// An administrator may change the type of a default room, and unarchive.
#[test]
fn an_admin_changes_a_default_room() {
    if proxied() {
        return;
    }
    let (s, _routes, _actions) = setup_settings("settings-admin", true);
    assert_eq!(
        offer(&s, DEFAULT),
        (true, ArchiveAction::Archive, true, NONE_LOCKED)
    );
    assert_eq!(offer(&s, ARCHIVED).1, ArchiveAction::Unarchive);
}

/// Each field alone, then several together: one request whose body holds
/// only the changed fields (the desktop's body), answered once the stream
/// brought the room (and, for the name and the type, the subscription)
/// that shows it; `settings` then shows it.
#[test]
fn each_field_alone_and_several_together() {
    if proxied() {
        return;
    }
    let (s, routes, _actions) = setup_settings("settings-fields", false);
    s.account
        .set_room_action_wait_for_tests(Duration::from_secs(60));
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    type Change = (
        RoomSettingsChanges,
        Value,
        fn(&mut Value),
        Option<fn(&mut Value)>,
        fn(&RoomSettings) -> bool,
    );
    let cases: Vec<Change> = vec![
        (
            RoomSettingsChanges {
                name: Some("  renamed ".into()),
                ..changes()
            },
            json!({"roomName": "renamed"}),
            |r| {
                r["name"] = json!("renamed");
                r["fname"] = json!("renamed");
            },
            Some(|s| {
                s["name"] = json!("renamed");
                s["fname"] = json!("renamed");
            }),
            |g| g.name == "renamed",
        ),
        (
            RoomSettingsChanges {
                topic: Some("New topic".into()),
                ..changes()
            },
            json!({"roomTopic": "New topic"}),
            |r| r["topic"] = json!("New topic"),
            None,
            |g| g.topic == "New topic",
        ),
        (
            RoomSettingsChanges {
                announcement: Some(String::new()),
                ..changes()
            },
            json!({"roomAnnouncement": ""}),
            |r| r["announcement"] = json!(""),
            None,
            |g| g.announcement.is_empty(),
        ),
        (
            RoomSettingsChanges {
                description: Some("Line one\nLine two".into()),
                ..changes()
            },
            json!({"roomDescription": "Line one\nLine two"}),
            |r| r["description"] = json!("Line one\nLine two"),
            None,
            |g| g.description == "Line one\nLine two",
        ),
        (
            RoomSettingsChanges {
                read_only: Some(true),
                ..changes()
            },
            json!({"readOnly": true}),
            |r| r["ro"] = json!(true),
            None,
            |g| g.read_only,
        ),
        (
            RoomSettingsChanges {
                react_when_read_only: Some(true),
                ..changes()
            },
            json!({"reactWhenReadOnly": true}),
            |r| r["reactWhenReadOnly"] = json!(true),
            None,
            |g| g.react_when_read_only,
        ),
        (
            RoomSettingsChanges {
                hide_system_messages: Some(true),
                ..changes()
            },
            json!({"systemMessages": "ALL"}),
            |r| r["sysMes"] = json!(["uj", "ul"]),
            None,
            |g| g.hide_system_messages,
        ),
    ];
    // What the stream shows so far (each change keeps the ones before).
    let mut room_now = room_doc(MAIN);
    let mut sub_now = sub_doc(MAIN);
    for (i, (asked, mut body, on_room, on_sub, shows)) in cases.into_iter().enumerate() {
        let pending = save_in_thread(&room, asked);
        wait_until("the request", || saves(&s.mock).len() == i + 1);
        let sent = saves(&s.mock)[i].clone();
        body["rid"] = json!(MAIN);
        if body.get("systemMessages") == Some(&json!("ALL")) {
            assert_eq!(sent["systemMessages"].as_array().unwrap().len(), 37);
            body["systemMessages"] = sent["systemMessages"].clone();
        }
        assert_eq!(sent, body, "case {i}");
        std::thread::sleep(QUIET_WINDOW);
        assert!(
            !pending.is_finished(),
            "case {i} answered before the change"
        );
        on_room(&mut room_now);
        let doc = room_now.clone();
        s.mock.stream(
            "stream-notify-user",
            &format!("{UID}/rooms-changed"),
            json!(["updated", streamed(doc)]),
        );
        if let Some(on_sub) = on_sub {
            std::thread::sleep(QUIET_WINDOW);
            assert!(!pending.is_finished(), "case {i} before the subscription");
            on_sub(&mut sub_now);
            s.mock.stream(
                "stream-notify-user",
                &format!("{UID}/subscriptions-changed"),
                json!(["updated", streamed(sub_now.clone())]),
            );
        }
        assert_eq!(join_within(pending), Ok(()), "case {i}");
        assert!(shows(&settings(&room).unwrap()), "case {i}");
    }
    let _ = routes;

    // Several together: one request.
    let n = saves(&s.mock).len();
    let pending = save_in_thread(
        &room,
        RoomSettingsChanges {
            topic: Some("Both".into()),
            private: Some(true),
            read_only: Some(false),
            ..changes()
        },
    );
    wait_until("the request", || saves(&s.mock).len() == n + 1);
    assert_eq!(
        saves(&s.mock)[n],
        json!({"rid": MAIN, "roomTopic": "Both", "roomType": "p", "readOnly": false})
    );
    room_now["topic"] = json!("Both");
    room_now["t"] = json!("p");
    room_now["ro"] = json!(false);
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/rooms-changed"),
        json!(["updated", streamed(room_now.clone())]),
    );
    std::thread::sleep(QUIET_WINDOW);
    assert!(
        !pending.is_finished(),
        "answered before the subscription's type"
    );
    sub_now["t"] = json!("p");
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", streamed(sub_now)]),
    );
    assert_eq!(join_within(pending), Ok(()));
    let got = settings(&room).unwrap();
    assert!(got.private && !got.read_only && got.topic == "Both");
    // The type changed: the room and its handle stay.
    assert_eq!(details(&room).unwrap().kind, RoomKind::Private);
    push_message(
        &s.mock,
        live_message(MAIN, "m-after-type", T0 + 900_000, "still here"),
    );
    obs.wait_timeline("the new message", |t| row(t, "m-after-type").is_some());
    assert!(obs.closed().is_empty());
}

/// Nothing goes out for a field passed with the value `settings` shows, for
/// a field the server has already (a text the facade shows normalised), or
/// for no field: `Ok` at once. A locked field that differs refuses the whole
/// call; a bad name and texts over the bounds are `InvalidArgument`. Nothing
/// asked in every case.
#[test]
fn nothing_sent_for_what_did_not_change() {
    if proxied() {
        return;
    }
    let (s, _routes, _actions) = setup_settings("settings-nothing", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let shown = settings(&main).unwrap();
    assert_eq!(save(&main, changes()), Ok(()));
    let same = RoomSettingsChanges {
        name: Some(shown.name.clone()),
        topic: Some(shown.topic.clone()),
        announcement: Some(shown.announcement.clone()),
        description: Some(shown.description.clone()),
        private: Some(shown.private),
        read_only: Some(shown.read_only),
        react_when_read_only: Some(shown.react_when_read_only),
        hide_system_messages: Some(shown.hide_system_messages),
    };
    assert_eq!(save(&main, same), Ok(()));
    // The server's own value, which `settings` shows normalised.
    let long = open(&s.account, LONG, &RoomRec::new()).unwrap();
    let raw = RoomSettingsChanges {
        description: Some("two  spaces".into()),
        ..changes()
    };
    assert_eq!(save(&long, raw), Ok(()));
    // A locked field with its value: not sent, no refusal.
    let cut = settings(&long).unwrap().topic;
    let locked_same = RoomSettingsChanges {
        topic: Some(cut),
        ..changes()
    };
    assert_eq!(save(&long, locked_same), Ok(()));
    // A locked field that differs: refused, also with an allowed one.
    let locked = RoomSettingsChanges {
        topic: Some("short".into()),
        description: Some("fine".into()),
        ..changes()
    };
    assert_eq!(save(&long, locked), Err(refused(Refusal::NotAllowed)));
    let quiet = open(&s.account, QUIET, &RoomRec::new()).unwrap();
    let not_allowed = RoomSettingsChanges {
        read_only: Some(true),
        ..changes()
    };
    assert_eq!(save(&quiet, not_allowed), Err(refused(Refusal::NotAllowed)));
    let other = open(&s.account, OTHER, &RoomRec::new()).unwrap();
    let plain = RoomSettingsChanges {
        topic: Some("mine".into()),
        ..changes()
    };
    assert_eq!(save(&other, plain), Err(refused(Refusal::NotAllowed)));
    // Archiving and deleting where not offered.
    assert_eq!(archive(&quiet, true), Err(refused(Refusal::NotAllowed)));
    assert_eq!(delete(&quiet), Err(refused(Refusal::NotAllowed)));
    // The state the room has already: nothing asked. Unarchiving is an
    // administrator's.
    let archived = open(&s.account, ARCHIVED, &RoomRec::new()).unwrap();
    assert_eq!(archive(&archived, true), Ok(()));
    assert_eq!(archive(&archived, false), Err(refused(Refusal::NotAllowed)));
    // Bad names and texts over the bounds.
    for (bad, what) in [
        (
            RoomSettingsChanges {
                name: Some("   ".into()),
                ..changes()
            },
            "empty",
        ),
        (
            RoomSettingsChanges {
                name: Some("two words".into()),
                ..changes()
            },
            "spaces",
        ),
        (
            RoomSettingsChanges {
                name: Some("n".repeat(301)),
                ..changes()
            },
            "long name",
        ),
        (
            RoomSettingsChanges {
                announcement: Some("a".repeat(2001)),
                ..changes()
            },
            "long text",
        ),
    ] {
        let e = save(&main, bad).unwrap_err();
        assert!(
            matches!(e, FfiError::InvalidArgument { .. }),
            "{what}: {e:?}"
        );
    }
    for path in [SAVE_PATH, ARCHIVE_PATH, DELETE_PATH] {
        assert_eq!(posted(&s.mock, path), 0, "{path}");
    }
}

/// A captured refusal of the dev server (`f11/<name>`), status 400.
fn captured_refusal(name: &str) -> Reply {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/f11")
        .join(name);
    Reply::raw(400, "application/json", std::fs::read_to_string(p).unwrap())
}

/// The server's refusals by their code, never its text; an outcome that is
/// not known keeps its kind and nothing is asked again; a connection that
/// could not be made sent nothing.
#[test]
fn server_refusals_by_code() {
    if proxied() {
        return;
    }
    let (s, routes, _actions) = setup_settings("settings-refusals", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let rename = |n: &str| RoomSettingsChanges {
        name: Some(n.into()),
        ..changes()
    };
    for (fixture, want) in [
        ("settings_name_taken.json", refused(Refusal::NameTaken)),
        ("settings_name_invalid.json", refused(Refusal::NameInvalid)),
        ("settings_not_allowed.json", refused(Refusal::NotAllowed)),
    ] {
        routes.save.push(captured_refusal(fixture));
        let e = save(&main, rename("general")).unwrap_err();
        assert_eq!(e, want, "{fixture}");
        assert!(!format!("{e} {e:?}").contains("general"), "{fixture}");
    }
    routes
        .archive
        .push(captured_refusal("archive_not_authorized.json"));
    assert_eq!(archive(&main, true), Err(refused(Refusal::NotAllowed)));
    routes
        .delete
        .push(captured_refusal("delete_not_allowed.json"));
    assert_eq!(delete(&main), Err(refused(Refusal::NotAllowed)));
    routes.delete.push(captured_refusal("delete_gone.json"));
    assert_eq!(delete(&main), Err(FfiError::UnknownRoom));
    routes.save.push(Reply::rate_limited(1500));
    let e = save(&main, rename("x1")).unwrap_err();
    assert!(matches!(e, FfiError::RateLimited { .. }), "{e:?}");
    routes.save.push(Reply::json(
        500,
        json!({"success": false, "error": "secret"}),
    ));
    let e = save(&main, rename("x2")).unwrap_err();
    assert!(matches!(e, FfiError::Server { .. }), "{e:?}");
    assert!(!e.to_string().contains("secret"));
    // Cut after the server read it: not known, asked once.
    routes.delete.push(Reply::cut());
    let e = delete(&main).unwrap_err();
    assert!(matches!(e, FfiError::Network { .. }), "{e:?}");
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(posted(&s.mock, DELETE_PATH), 3);
    // Nothing changed locally after the refusals.
    assert_eq!(settings(&main).unwrap().name, "main");
    assert!(listed(&s.account.room_list(), MAIN));
    // No connection could be made: nothing was sent.
    let n = (posted(&s.mock, SAVE_PATH), posted(&s.mock, ARCHIVE_PATH));
    s.mock.close();
    assert_eq!(save(&main, rename("x3")), Err(FfiError::NotConnected));
    assert_eq!(archive(&main, true), Err(FfiError::NotConnected));
    assert_eq!(
        (posted(&s.mock, SAVE_PATH), posted(&s.mock, ARCHIVE_PATH)),
        n
    );
    main.detach();
}

/// Archiving and unarchiving (as an administrator: `unarchive-room` is
/// theirs by default): the request, the answer once the room and the
/// subscription show it; the archived room leaves the room list, its handle
/// goes on; unarchived, it is back.
#[test]
fn archive_and_unarchive() {
    if proxied() {
        return;
    }
    let (s, _routes, _actions) = setup_settings("settings-archive", true);
    s.account
        .set_room_action_wait_for_tests(Duration::from_secs(60));
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let r = room.clone();
    let pending = std::thread::spawn(move || archive(&r, true));
    let asked = s.mock.wait_request(|r| r.is("POST", ARCHIVE_PATH));
    assert_eq!(asked.json(), json!({"rid": MAIN, "action": "archive"}));
    room_changed(&s, MAIN, |r| r["archived"] = json!(true));
    std::thread::sleep(QUIET_WINDOW);
    assert!(!pending.is_finished(), "answered before the subscription");
    sub_changed(&s, MAIN, |e| {
        e["archived"] = json!(true);
        e["open"] = json!(false);
    });
    assert_eq!(join_within(pending), Ok(()));
    let d = details(&room).unwrap();
    assert!(d.archived);
    assert_eq!(d.actions.archive, ArchiveAction::Unarchive);
    assert!(!listed(&s.account.room_list(), MAIN));
    assert!(obs.closed().is_empty());

    let r = room.clone();
    let pending = std::thread::spawn(move || archive(&r, false));
    wait_until("the second request", || posted(&s.mock, ARCHIVE_PATH) == 2);
    assert_eq!(
        s.mock.requests_to("POST", ARCHIVE_PATH)[1].json(),
        json!({"rid": MAIN, "action": "unarchive"})
    );
    room_changed(&s, MAIN, |r| r["archived"] = json!(false));
    sub_changed(&s, MAIN, |e| e["archived"] = json!(false));
    assert_eq!(join_within(pending), Ok(()));
    assert!(!details(&room).unwrap().archived);
    assert!(listed(&s.account.room_list(), MAIN));
}

/// `delete` answers once the room is out of the account; each open handle
/// of it (a second one and a thread's too) ends once with `Gone`, before
/// the answer, and its calls answer `UnknownRoom`.
#[test]
fn delete_ends_the_handles_once() {
    if proxied() {
        return;
    }
    let (s, routes, _actions) = setup_settings("settings-delete", false);
    s.account
        .set_room_action_wait_for_tests(Duration::from_secs(60));
    let threads = ThreadRoutes::install(&s.mock, &s.rooms);
    let (obs, other, thread_obs) = (RoomRec::new(), RoomRec::new(), RoomRec::new());
    let room = open(&s.account, THREADS, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let _second = open(&s.account, THREADS, &other).unwrap();
    let thread = open_thread(&s.account, THREADS, &mid(THREADS, 0), &thread_obs).unwrap();
    let gate = Gate::new();
    routes.delete.push(ok().held(&gate));
    let r = room.clone();
    let pending = std::thread::spawn(move || delete(&r));
    let asked = s.mock.wait_request(|r| r.is("POST", DELETE_PATH));
    assert_eq!(asked.json(), json!({"roomId": THREADS}));
    gate.open();
    std::thread::sleep(QUIET_WINDOW);
    assert!(!pending.is_finished());
    deleted(&s, THREADS);
    assert_eq!(join_within(pending), Ok(()));
    assert!(!listed(&s.account.room_list(), THREADS));
    for o in [&obs, &other, &thread_obs] {
        wait_until("the handle ended", || !o.closed().is_empty());
    }
    std::thread::sleep(QUIET_WINDOW);
    for o in [&obs, &other, &thread_obs] {
        assert_eq!(o.closed(), vec![RoomClosedReason::Gone]);
    }
    assert_eq!(details(&room), Err(FfiError::UnknownRoom));
    assert_eq!(settings(&thread), Err(FfiError::UnknownRoom));
    assert_eq!(delete(&room), Err(FfiError::UnknownRoom));
    assert_eq!(posted(&s.mock, DELETE_PATH), 1);
    drop(threads);
}

/// A change that does not arrive within the wait is applied by the account
/// to the copies the request started from, and the call answers with the
/// state that shows it: a save (the name in the room list too), an
/// archiving, a delete (the handle ends once). A newer copy of the room
/// that came meanwhile stays, and the call answers `Ok`.
#[test]
fn the_bound_applies_and_a_newer_copy_stands() {
    if proxied() {
        return;
    }
    let (s, routes, _actions) = setup_settings("settings-bound", false);
    s.account
        .set_room_action_wait_for_tests(Duration::from_millis(300));
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let rename = RoomSettingsChanges {
        name: Some("applied".into()),
        private: Some(true),
        ..changes()
    };
    assert_eq!(save(&main, rename), Ok(()));
    let got = settings(&main).unwrap();
    assert_eq!(got.name, "applied");
    assert!(got.private);
    assert_eq!(details(&main).unwrap().name, "applied");
    assert_eq!(details(&main).unwrap().kind, RoomKind::Private);
    assert_eq!(archive(&main, true), Ok(()));
    assert!(details(&main).unwrap().archived);

    // A newer copy (another client's topic) is in before the answer.
    let group = open(&s.account, GROUP, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.save.push(ok().held(&gate));
    let pending = save_in_thread(
        &group,
        RoomSettingsChanges {
            topic: Some("mine".into()),
            ..changes()
        },
    );
    s.mock
        .wait_request(|r| r.is("POST", SAVE_PATH) && r.json()["rid"] == GROUP);
    room_changed(&s, GROUP, |r| r["topic"] = json!("theirs"));
    wait_until("the newer copy", || {
        settings(&group).is_ok_and(|g| g.topic == "theirs")
    });
    gate.open();
    assert_eq!(join_within(pending), Ok(()));
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(settings(&group).unwrap().topic, "theirs");

    let obs = RoomRec::new();
    let quiet_owner = open(&s.account, BCAST, &obs).unwrap();
    assert_eq!(delete(&quiet_owner), Ok(()));
    assert!(!listed(&s.account.room_list(), BCAST));
    wait_until("the handle ended", || !obs.closed().is_empty());
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(obs.closed(), vec![RoomClosedReason::Gone]);
}

/// The room's queue: a save waits behind a favourite whose request runs, a
/// delete behind the save; each runs after the one before it. A second
/// archiving joins the one running (one request); two saves never join.
#[test]
fn the_queue_keeps_the_order() {
    if proxied() {
        return;
    }
    let (s, routes, actions) = setup_settings("settings-queue", false);
    s.account
        .set_room_action_wait_for_tests(Duration::from_millis(300));
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    actions.favorite.push(ok().held(&gate));
    let r = main.clone();
    let favourite = std::thread::spawn(move || set_favorite(&r, true));
    s.mock.wait_request(|r| r.is("POST", FAVORITE_PATH));
    let first = save_in_thread(
        &main,
        RoomSettingsChanges {
            topic: Some("one".into()),
            ..changes()
        },
    );
    let second = save_in_thread(
        &main,
        RoomSettingsChanges {
            topic: Some("one".into()),
            ..changes()
        },
    );
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(posted(&s.mock, SAVE_PATH), 0);
    gate.open();
    assert_eq!(join_within(favourite), Ok(()));
    assert_eq!(join_within(first), Ok(()));
    // The second save finds the topic saved: nothing to send.
    assert_eq!(join_within(second), Ok(()));
    assert_eq!(posted(&s.mock, SAVE_PATH), 1);

    let gate = Gate::new();
    routes.archive.push(ok().held(&gate));
    let r = main.clone();
    let a1 = std::thread::spawn(move || archive(&r, true));
    s.mock.wait_request(|r| r.is("POST", ARCHIVE_PATH));
    // The second archiving's command is sent before the delete's.
    let r = main.clone();
    let a2 = begun(async move { r.set_archived(true).await });
    let r = main.clone();
    let deleting = begun(async move { r.delete().await });
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(posted(&s.mock, DELETE_PATH), 0);
    gate.open();
    assert_eq!(join_within(a1), Ok(()));
    assert_eq!(join_within(a2), Ok(()));
    assert_eq!(posted(&s.mock, ARCHIVE_PATH), 1);
    assert_eq!(join_within(deleting), Ok(()));
    let order: Vec<String> = s
        .mock
        .requests()
        .into_iter()
        .map(|r| r.path)
        .filter(|p| [FAVORITE_PATH, SAVE_PATH, ARCHIVE_PATH, DELETE_PATH].contains(&p.as_str()))
        .collect();
    assert_eq!(order, [FAVORITE_PATH, SAVE_PATH, ARCHIVE_PATH, DELETE_PATH]);
}

/// A caller that stops waiting (Kotlin) does not stop a save: it ends, the
/// state shows it, and the room's next call runs.
#[test]
fn a_dropped_caller_does_not_stop_the_save() {
    if proxied() {
        return;
    }
    let (s, routes, _actions) = setup_settings("settings-dropped", false);
    s.account
        .set_room_action_wait_for_tests(Duration::from_secs(60));
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.save.push(ok().held(&gate));
    let r = main.clone();
    poll_once_and_drop(async move {
        let changes = RoomSettingsChanges {
            topic: Some("dropped".into()),
            ..RoomSettingsChanges::default()
        };
        let _ = r.save_settings(changes).await;
    });
    s.mock.wait_request(|r| r.is("POST", SAVE_PATH));
    let r = main.clone();
    let next = std::thread::spawn(move || archive(&r, true));
    gate.open();
    room_changed(&s, MAIN, |r| r["topic"] = json!("dropped"));
    wait_until("the topic shown", || {
        settings(&main).is_ok_and(|g| g.topic == "dropped")
    });
    s.mock.wait_request(|r| r.is("POST", ARCHIVE_PATH));
    room_changed(&s, MAIN, |r| {
        r["topic"] = json!("dropped");
        r["archived"] = json!(true);
    });
    sub_changed(&s, MAIN, |e| e["archived"] = json!(true));
    assert_eq!(join_within(next), Ok(()));
    assert_eq!(posted(&s.mock, SAVE_PATH), 1);
}

fn suspend(s: &Setup) {
    let rk = s.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
}

/// A suspension: the save whose request runs answers once the server
/// answered, with what it confirmed applied (no session brings it); a call
/// whose turn comes while suspended is `NotConnected` with nothing asked. A
/// sign-out answers the call that runs and the one waiting `NotSignedIn`.
#[test]
fn a_suspension_or_a_sign_out_meanwhile() {
    if proxied() {
        return;
    }
    let (s, routes, _actions) = setup_settings("settings-suspend", false);
    s.account
        .set_room_action_wait_for_tests(Duration::from_secs(60));
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.save.push(ok().held(&gate));
    let pending = save_in_thread(
        &main,
        RoomSettingsChanges {
            topic: Some("while asleep".into()),
            ..changes()
        },
    );
    s.mock.wait_request(|r| r.is("POST", SAVE_PATH));
    let r = main.clone();
    let behind = std::thread::spawn(move || archive(&r, true));
    std::thread::sleep(QUIET_WINDOW);
    suspend(&s);
    gate.open();
    assert_eq!(join_within(pending), Ok(()));
    assert_eq!(settings(&main).unwrap().topic, "while asleep");
    assert_eq!(join_within(behind), Err(FfiError::NotConnected));
    assert_eq!(delete(&main), Err(FfiError::NotConnected));
    assert_eq!(posted(&s.mock, ARCHIVE_PATH), 0);
    assert_eq!(posted(&s.mock, DELETE_PATH), 0);
    s.rk.resume();

    // Signed out: the save waiting for its change and the delete behind it.
    let r = main.clone();
    let waiting = std::thread::spawn(move || {
        save(
            &r,
            RoomSettingsChanges {
                description: Some("never shown".into()),
                ..RoomSettingsChanges::default()
            },
        )
    });
    s.mock
        .wait_request(|r| r.is("POST", SAVE_PATH) && r.json()["roomDescription"].is_string());
    let r = main.clone();
    let deleting = std::thread::spawn(move || delete(&r));
    std::thread::sleep(QUIET_WINDOW);
    let a = s.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    assert_eq!(join_within(waiting), Err(FfiError::NotSignedIn));
    assert_eq!(join_within(deleting), Err(FfiError::NotSignedIn));
    assert_eq!(posted(&s.mock, DELETE_PATH), 0);
}

// --- what a call answers: the room's own texts, a refused save of several
// fields, an answer cut, the bound's promise; the rules no test guarded ---------

/// The room's record of `rid` as REST serves it, changed by `change`, with an
/// `_updatedAt` newer than any streamed so far.
fn rest_room(rid: &str, change: impl FnOnce(&mut Value)) -> Value {
    let mut doc = room_doc(rid);
    change(&mut doc);
    doc["_updatedAt"] = json!(iso(T0 + 1_000_000));
    doc
}

/// What an editable text shows is exactly what the room holds: white space,
/// blank lines and indentation kept, and a save of a one-word edit sends
/// exactly the room's text with that word.
#[test]
fn texts_are_the_rooms_own() {
    if proxied() {
        return;
    }
    let (s, routes, _actions) = setup_settings("settings-own-texts", false);
    s.account
        .set_room_action_wait_for_tests(Duration::from_millis(200));
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let list = "a\n\n\n  - x\n    - y";
    room_changed(&s, MAIN, |r| r["description"] = json!(list));
    wait_until("the description", || {
        settings(&main).is_ok_and(|g| g.description != "About")
    });
    let got = settings(&main).unwrap();
    assert_eq!(got.description, list);
    assert!(!got.locks.description);
    let edited = RoomSettingsChanges {
        description: Some(format!("{} z", got.description)),
        ..changes()
    };
    assert_eq!(save(&main, edited), Ok(()));
    assert_eq!(
        saves(&s.mock),
        [json!({"rid": MAIN, "roomDescription": format!("{list} z")})]
    );
    // A code block's indentation, a tab, a table's spaces, blank lines.
    let rules = "Rules:\n```\n    indented code\n\tand a tab\n```\n| a  | b |\n\n\n\nend";
    room_changed(&s, MAIN, |r| r["announcement"] = json!(rules));
    wait_until("the announcement", || {
        settings(&main).is_ok_and(|g| g.announcement == rules)
    });
    let got = settings(&main).unwrap();
    assert!(!got.locks.announcement);
    let edited = RoomSettingsChanges {
        announcement: Some(format!("{}!", got.announcement)),
        ..changes()
    };
    assert_eq!(save(&main, edited), Ok(()));
    assert_eq!(
        saves(&s.mock)[1]["roomAnnouncement"],
        json!(format!("{rules}!"))
    );
    drop(routes);
}

/// A text with a control character other than a line feed, a carriage
/// return or a tab (U+0007, the bidi override U+202E) or a separator of paragraphs (U+2029) is shown in its
/// display form and locked: a save that gives another value for it is
/// refused with nothing asked, one that gives the value shown is no change.
#[test]
fn texts_with_control_characters_are_locked() {
    if proxied() {
        return;
    }
    let (s, _routes, _actions) = setup_settings("settings-control", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    room_changed(&s, MAIN, |r| {
        r["topic"] = json!("ring\u{7}bell");
        r["announcement"] = json!("\u{202E}gnp.exe");
        r["description"] = json!("one\u{2029}two");
    });
    wait_until("the texts", || {
        settings(&main).is_ok_and(|g| g.topic != "The topic")
    });
    let got = settings(&main).unwrap();
    assert_eq!(got.topic, "ringbell");
    assert_eq!(got.announcement, "gnp.exe");
    assert_eq!(got.description, "one\ntwo");
    assert!(got.locks.topic && got.locks.announcement && got.locks.description);
    for c in [
        RoomSettingsChanges {
            topic: Some("ring\u{7}bell!".into()),
            ..changes()
        },
        RoomSettingsChanges {
            announcement: Some("other".into()),
            ..changes()
        },
        RoomSettingsChanges {
            description: Some("one\ntwo!".into()),
            ..changes()
        },
    ] {
        assert_eq!(save(&main, c), Err(refused(Refusal::NotAllowed)));
    }
    let same = RoomSettingsChanges {
        topic: Some(got.topic),
        announcement: Some(got.announcement),
        description: Some(got.description),
        ..changes()
    };
    assert_eq!(save(&main, same), Ok(()));
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(posted(&s.mock, SAVE_PATH), 0);
}

/// The server runs a save's fields in the order of the request's keys, and
/// one that refuses (a taken name) leaves the earlier ones saved
/// (`readOnly`) without telling any client: the account reads the room once
/// and answers the refusal after the publish, `settings` showing what the
/// room holds. A refused save of one field reads nothing; a read that fails
/// still answers the refusal.
#[test]
fn a_refused_save_of_several_fields_shows_the_room() {
    if proxied() {
        return;
    }
    let (s, routes, _actions) = setup_settings("settings-reread", false);
    let info = Scripted::install(
        &s.mock,
        "GET",
        "/api/v1/rooms.info",
        Reply::json(
            200,
            json!({"room": rest_room(MAIN, |r| r["ro"] = json!(true)), "success": true}),
        ),
    );
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    routes
        .save
        .push(captured_refusal("settings_name_taken.json"));
    let both = RoomSettingsChanges {
        name: Some("general".into()),
        read_only: Some(true),
        ..changes()
    };
    assert_eq!(save(&main, both), Err(refused(Refusal::NameTaken)));
    let got = settings(&main).unwrap();
    assert!(got.read_only);
    assert_eq!(got.name, "main");
    let infos = s.mock.requests_to("GET", "/api/v1/rooms.info");
    assert_eq!(infos.len(), 1);
    assert_eq!(infos[0].query_param("roomId").as_deref(), Some(MAIN));

    // One field: nothing read.
    routes
        .save
        .push(captured_refusal("settings_not_allowed.json"));
    let one = RoomSettingsChanges {
        topic: Some("one field".into()),
        ..changes()
    };
    assert_eq!(save(&main, one), Err(refused(Refusal::NotAllowed)));
    // A read that fails: the refusal all the same.
    routes
        .save
        .push(captured_refusal("settings_name_taken.json"));
    info.push(Reply::json(500, json!({"success": false})));
    let two = RoomSettingsChanges {
        name: Some("general".into()),
        description: Some("two fields".into()),
        ..changes()
    };
    assert_eq!(save(&main, two), Err(refused(Refusal::NameTaken)));
    assert_eq!(s.mock.requests_to("GET", "/api/v1/rooms.info").len(), 2);
    assert_eq!(settings(&main).unwrap().description, "About");
}

/// A reply whose head says 100 bytes and whose body ends after ten.
fn cut_body() -> Reply {
    Reply::raw(200, "application/json", "{\"success\"")
        .without_length()
        .header("content-length", "100")
}

/// An answer that broke off after its headers (the server read the
/// request): `Network` for a save, an archiving and a delete, each asked
/// once.
#[test]
fn an_answer_cut_after_its_headers_is_network() {
    if proxied() {
        return;
    }
    let (s, routes, _actions) = setup_settings("settings-cut", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    routes.save.push(cut_body());
    let topic = RoomSettingsChanges {
        topic: Some("cut".into()),
        ..changes()
    };
    let e = save(&main, topic).unwrap_err();
    assert!(matches!(e, FfiError::Network { .. }), "{e:?}");
    routes.archive.push(cut_body());
    let e = archive(&main, true).unwrap_err();
    assert!(matches!(e, FfiError::Network { .. }), "{e:?}");
    routes.delete.push(cut_body());
    let e = delete(&main).unwrap_err();
    assert!(matches!(e, FfiError::Network { .. }), "{e:?}");
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(
        (
            posted(&s.mock, SAVE_PATH),
            posted(&s.mock, ARCHIVE_PATH),
            posted(&s.mock, DELETE_PATH)
        ),
        (1, 1, 1)
    );
}

/// A room known only by the user's subscription (no record): editing is not
/// offered, every field is locked, a save of another value is refused with
/// nothing asked.
#[test]
fn a_room_known_only_by_its_subscription() {
    if proxied() {
        return;
    }
    let s = setup_with("settings-sub-only", |mock| {
        permissions(mock);
        let (mut subs, all) = all_rooms();
        let mut only = sub("r-subonly", "c", 0, None);
        only["roles"] = json!(["owner"]);
        subs.push(only);
        serve_rooms(mock, subs, all);
    });
    let _save = Scripted::install(&s.mock, "POST", SAVE_PATH, ok());
    let room = open(&s.account, "r-subonly", &RoomRec::new()).unwrap();
    assert!(!details(&room).unwrap().actions.edit);
    assert_eq!(settings(&room).unwrap().locks, ALL_LOCKED);
    let topic = RoomSettingsChanges {
        topic: Some("x".into()),
        ..changes()
    };
    assert_eq!(save(&room, topic), Err(refused(Refusal::NotAllowed)));
    assert_eq!(save(&room, changes()), Ok(()));
    assert_eq!(posted(&s.mock, SAVE_PATH), 0);
}

/// Where the server allows special characters a room is edited by its
/// display name: a new name equal to its address name (`name`) is no change
/// on the server, so none is sent.
#[test]
fn a_name_equal_to_the_address_name_is_no_change() {
    if proxied() {
        return;
    }
    let s = setup_with("settings-slug", |mock| {
        permissions(mock);
        let (subs, all) = all_rooms();
        serve_rooms(mock, subs, all);
        mock.set_setting("UI_Allow_room_names_with_special_chars", json!(true));
    });
    let _save = Scripted::install(&s.mock, "POST", SAVE_PATH, ok());
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    room_changed(&s, MAIN, |r| r["fname"] = json!("Main Room"));
    wait_until("the display name", || {
        settings(&main).is_ok_and(|g| g.name == "Main Room")
    });
    for name in ["main", " main "] {
        let c = RoomSettingsChanges {
            name: Some(name.into()),
            ..changes()
        };
        assert_eq!(save(&main, c), Ok(()));
    }
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(posted(&s.mock, SAVE_PATH), 0);
    assert_eq!(settings(&main).unwrap().name, "Main Room");
}

/// What the bound promises: a second save is answered `Ok` at the bound
/// when its own copy never comes, also when the first save's late copy
/// came meanwhile; that newer copy stands (the first save's value shows)
/// until the server's next copy corrects it.
#[test]
fn a_late_copy_of_an_earlier_save_stands_at_the_bound() {
    if proxied() {
        return;
    }
    let (s, routes, _actions) = setup_settings("settings-late-copy", false);
    s.account
        .set_room_action_wait_for_tests(Duration::from_millis(300));
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let topic = |t: &str| RoomSettingsChanges {
        topic: Some(t.into()),
        ..changes()
    };
    assert_eq!(save(&main, topic("one")), Ok(()));
    assert_eq!(settings(&main).unwrap().topic, "one");
    let gate = Gate::new();
    routes.save.push(ok().held(&gate));
    let second = save_in_thread(&main, topic("two"));
    s.mock
        .wait_request(|r| r.is("POST", SAVE_PATH) && r.json()["roomTopic"] == "two");
    // The first save's copy, late (its announcement marks its arrival).
    room_changed(&s, MAIN, |r| {
        r["topic"] = json!("one");
        r["announcement"] = json!("late");
    });
    wait_until("the late copy", || {
        settings(&main).is_ok_and(|g| g.announcement == "late")
    });
    gate.open();
    assert_eq!(join_within(second), Ok(()));
    assert_eq!(settings(&main).unwrap().topic, "one");
}

/// A second save asked while the first runs (and nothing else waits) is
/// its own request, never joined to the first.
#[test]
fn a_second_save_is_sent() {
    if proxied() {
        return;
    }
    let (s, routes, _actions) = setup_settings("settings-two-saves", false);
    s.account
        .set_room_action_wait_for_tests(Duration::from_secs(60));
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.save.push(ok().held(&gate));
    let topic = |t: &str| RoomSettingsChanges {
        topic: Some(t.into()),
        ..changes()
    };
    let first = save_in_thread(&main, topic("one"));
    s.mock.wait_request(|r| r.is("POST", SAVE_PATH));
    let r = main.clone();
    let changes2 = topic("two");
    let second = begun(async move { r.save_settings(changes2).await });
    gate.open();
    room_changed(&s, MAIN, |r| r["topic"] = json!("one"));
    assert_eq!(join_within(first), Ok(()));
    s.mock
        .wait_request(|r| r.is("POST", SAVE_PATH) && r.json()["roomTopic"] == "two");
    room_changed(&s, MAIN, |r| r["topic"] = json!("two"));
    assert_eq!(join_within(second), Ok(()));
    assert_eq!(settings(&main).unwrap().topic, "two");
}

/// An unarchiving asked while an archiving runs does not join it: it waits
/// for its turn, where an owner (no `unarchive-room`) is refused.
#[test]
fn an_unarchiving_does_not_join_an_archiving() {
    if proxied() {
        return;
    }
    let (s, routes, _actions) = setup_settings("settings-archive-join", false);
    s.account
        .set_room_action_wait_for_tests(Duration::from_secs(60));
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.archive.push(ok().held(&gate));
    let r = main.clone();
    let on = std::thread::spawn(move || archive(&r, true));
    s.mock.wait_request(|r| r.is("POST", ARCHIVE_PATH));
    let r = main.clone();
    let off = begun(async move { r.set_archived(false).await });
    gate.open();
    room_changed(&s, MAIN, |r| r["archived"] = json!(true));
    sub_changed(&s, MAIN, |e| {
        e["archived"] = json!(true);
        e["open"] = json!(false);
    });
    assert_eq!(join_within(on), Ok(()));
    assert_eq!(join_within(off), Err(refused(Refusal::NotAllowed)));
    assert_eq!(posted(&s.mock, ARCHIVE_PATH), 1);
}

/// At the bound a newer copy of the subscription (another client's name)
/// stands.
#[test]
fn at_the_bound_a_newer_subscription_stands() {
    if proxied() {
        return;
    }
    let (s, routes, _actions) = setup_settings("settings-newer-sub", false);
    s.account
        .set_room_action_wait_for_tests(Duration::from_millis(300));
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.save.push(ok().held(&gate));
    let pending = save_in_thread(
        &main,
        RoomSettingsChanges {
            name: Some("applied".into()),
            ..changes()
        },
    );
    s.mock.wait_request(|r| r.is("POST", SAVE_PATH));
    sub_changed(&s, MAIN, |e| {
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
    assert_eq!(join_within(pending), Ok(()));
    std::thread::sleep(QUIET_WINDOW);
    assert!(
        listed_as("theirs"),
        "the newer subscription was overwritten"
    );
}

/// A locked flag given with the value shown is no change: nothing sent, no
/// refusal.
#[test]
fn a_locked_flag_as_shown_is_no_change() {
    if proxied() {
        return;
    }
    let (s, _routes, _actions) = setup_settings("settings-locked-flag", false);
    let other = open(&s.account, OTHER, &RoomRec::new()).unwrap();
    let shown = settings(&other).unwrap();
    assert!(shown.locks.private && shown.locks.read_only);
    let same = RoomSettingsChanges {
        private: Some(shown.private),
        read_only: Some(shown.read_only),
        ..changes()
    };
    assert_eq!(save(&other, same), Ok(()));
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(posted(&s.mock, SAVE_PATH), 0);
}

/// A name longer than a label keeps (300 characters) is shown cut and
/// locked.
#[test]
fn a_long_name_is_locked() {
    if proxied() {
        return;
    }
    let (s, _routes, _actions) = setup_settings("settings-long-name", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let long = "n".repeat(400);
    room_changed(&s, MAIN, |r| {
        r["name"] = json!(long);
        r["fname"] = json!(long);
    });
    wait_until("the long name", || {
        settings(&main).is_ok_and(|g| g.name.starts_with("nnnn"))
    });
    let got = settings(&main).unwrap();
    assert!(got.name.chars().count() <= 300);
    assert!(got.locks.name);
}

/// A name with the marks Hebrew and Arabic need is the room's own: shown as
/// it is, editable, and untouched by a save of another field.
#[test]
fn a_name_with_direction_marks_is_editable() {
    if proxied() {
        return;
    }
    let (s, _routes, _actions) = setup_settings("settings-marked-name", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    for name in ["פרויקט C++\u{200F}", "\u{200F}Rustket צוות"] {
        room_changed(&s, MAIN, |r| {
            r["name"] = json!(name);
            r["fname"] = json!(name);
        });
        wait_until("the name", || {
            settings(&main).is_ok_and(|g| g.name.contains(name.trim_matches('\u{200F}')))
        });
        let got = settings(&main).unwrap();
        assert_eq!(got.name, name);
        assert!(!got.locks.name);
        // The name as shown is no change; another field goes out alone.
        let before = posted(&s.mock, SAVE_PATH);
        let c = RoomSettingsChanges {
            name: Some(got.name),
            topic: Some(format!("about {name}")),
            ..changes()
        };
        s.account
            .set_room_action_wait_for_tests(Duration::from_millis(300));
        assert_eq!(save(&main, c), Ok(()));
        assert_eq!(posted(&s.mock, SAVE_PATH), before + 1);
        let sent = s.mock.wait_request(|r| {
            r.is("POST", SAVE_PATH) && r.json()["roomTopic"] == format!("about {name}")
        });
        assert_eq!(sent.json().get("roomName"), None);
    }
}

/// The server's "not for this kind of room" codes are `NotAllowed`.
#[test]
fn room_kind_codes() {
    if proxied() {
        return;
    }
    let (s, routes, _actions) = setup_settings("settings-kind-codes", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let refusal = |code: &str| {
        Reply::json(
            400,
            json!({"success": false, "errorType": code, "error": "x"}),
        )
    };
    for code in ["error-invalid-room-type", "error-direct-room"] {
        routes.save.push(refusal(code));
        let c = RoomSettingsChanges {
            topic: Some(code.into()),
            ..changes()
        };
        assert_eq!(save(&main, c), Err(refused(Refusal::NotAllowed)), "{code}");
    }
    routes
        .delete
        .push(refusal("error-cannot-delete-federated-room"));
    assert_eq!(delete(&main), Err(refused(Refusal::NotAllowed)));
}

/// A name whose label differs from it (a line feed, a bidi mark) is shown
/// as the label and locked: a save that gives another name is refused with
/// nothing asked.
#[test]
fn a_name_its_label_changes_is_locked() {
    if proxied() {
        return;
    }
    let (s, _routes, _actions) = setup_settings("settings-name-label", false);
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    for (i, (name, shown)) in [
        ("line\nbreak", "line break"),
        ("\u{202E}gnp.exe", "gnp.exe"),
    ]
    .into_iter()
    .enumerate()
    {
        room_changed(&s, MAIN, |r| {
            r["name"] = json!(name);
            r["fname"] = json!(name);
        });
        wait_until("the name", || {
            settings(&main).is_ok_and(|g| g.name == shown)
        });
        assert!(settings(&main).unwrap().locks.name, "{shown}");
        let other = RoomSettingsChanges {
            name: Some(format!("other{i}")),
            ..changes()
        };
        assert_eq!(save(&main, other), Err(refused(Refusal::NotAllowed)));
    }
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(posted(&s.mock, SAVE_PATH), 0);
}

/// The rooms.info route serving `room` after a refused save.
fn reread_route(s: &Setup, room: Value) -> Arc<Scripted> {
    Scripted::install(
        &s.mock,
        "GET",
        "/api/v1/rooms.info",
        Reply::json(200, json!({"room": room, "success": true})),
    )
}

/// A save of two fields whose second the server refuses (a taken name).
fn name_and_read_only() -> RoomSettingsChanges {
    RoomSettingsChanges {
        name: Some("general".into()),
        read_only: Some(true),
        ..changes()
    }
}

fn infos(s: &Setup) -> usize {
    s.mock.requests_to("GET", "/api/v1/rooms.info").len()
}

/// No read of the room after a save of several fields that failed other
/// than by a refusal, nor after a refusal that comes while the app is
/// suspended: the call answers its error with nothing asked.
#[test]
fn no_read_after_a_failure_or_while_suspended() {
    if proxied() {
        return;
    }
    let (s, routes, _actions) = setup_settings("settings-reread-none", false);
    let _info = reread_route(&s, rest_room(MAIN, |r| r["ro"] = json!(true)));
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    routes
        .save
        .push(Reply::json(500, json!({"success": false})));
    let e = save(&main, name_and_read_only()).unwrap_err();
    assert!(matches!(e, FfiError::Server { .. }), "{e:?}");
    assert_eq!(infos(&s), 0);

    let gate = Gate::new();
    routes
        .save
        .push(captured_refusal("settings_name_taken.json").held(&gate));
    let saving = save_in_thread(&main, name_and_read_only());
    wait_until("the second save", || posted(&s.mock, SAVE_PATH) == 2);
    suspend(&s);
    gate.open();
    assert_eq!(join_within(saving), Err(refused(Refusal::NameTaken)));
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(infos(&s), 0);
    assert!(!settings(&main).unwrap().read_only);
    s.rk.resume();
}

/// The read after a refused save of several fields applies only the room
/// it was made for: an answer that is another room's changes nothing, and
/// a room deleted while the read runs is not brought back.
#[test]
fn a_read_of_another_room_or_of_a_room_gone_is_not_applied() {
    if proxied() {
        return;
    }
    let (s, routes, _actions) = setup_settings("settings-reread-other", false);
    let info = reread_route(&s, rest_room(OTHER, |r| r["ro"] = json!(true)));
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let other = open(&s.account, OTHER, &RoomRec::new()).unwrap();
    routes
        .save
        .push(captured_refusal("settings_name_taken.json"));
    assert_eq!(
        save(&main, name_and_read_only()),
        Err(refused(Refusal::NameTaken))
    );
    assert_eq!(infos(&s), 1);
    assert!(!settings(&main).unwrap().read_only);
    assert!(!details(&other).unwrap().read_only);

    let gate = Gate::new();
    info.push(
        Reply::json(
            200,
            json!({"room": rest_room(MAIN, |r| r["ro"] = json!(true)), "success": true}),
        )
        .held(&gate),
    );
    routes
        .save
        .push(captured_refusal("settings_name_taken.json"));
    let saving = save_in_thread(&main, name_and_read_only());
    wait_until("the read", || infos(&s) == 2);
    deleted(&s, MAIN);
    wait_until("the room gone", || !listed(&s.account.room_list(), MAIN));
    gate.open();
    assert_eq!(join_within(saving), Err(refused(Refusal::NameTaken)));
    assert!(!listed(&s.account.room_list(), MAIN));
    assert_eq!(settings(&main).unwrap_err(), FfiError::UnknownRoom);
    assert_eq!(
        open(&s.account, MAIN, &RoomRec::new()).map(|_| ()),
        Err(FfiError::UnknownRoom)
    );
}
