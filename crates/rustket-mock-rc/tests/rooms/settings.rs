//! What a room is and its end: the settings, the archive and the deletion, in
//! the records, on the sockets, refused, on command, in the list and by
//! another client, and the same in the scene `manage` through the facade.

use rustket_ffi::{ArchiveAction, Refusal, Room, RoomSettings, RoomSettingsChanges};

use super::changes::{of_message, of_room, of_sub};
use super::inviting::{ALLOTMENT, COUNCIL, FOUNTAIN, SHED, WINTER, kind_of};
use super::joining::{unfit, unknown};
use super::people::{plain, thrown};
use super::reading::{Raw, list};
use super::sending::{Socket, names};
use super::*;

const SAVE: &str = "rooms.saveRoomSettings";
const ARCHIVE: &str = "rooms.changeArchivationState";
const DELETE: &str = "rooms.delete";
const SEEDS: &str = "demo-council-seeds";
const POTTING: &str = "demo-potting";

fn form(rid: &str, more: &Value) -> Value {
    let mut body = more.clone();
    body["rid"] = json!(rid);
    body
}

fn archive(rid: &str, on: bool) -> Value {
    let action = if on { "archive" } else { "unarchive" };
    json!({"rid": rid, "action": action})
}

/// A refusal that names the action too.
fn no_action(text: &str, action: &str) -> [Value; 3] {
    let [error, kind, mut details] = thrown(text, "error-action-not-allowed", "saveRoomSettings");
    details["action"] = json!(action);
    [error, kind, details]
}

fn gone(rid: &str) -> String {
    format!("notify-user subscriptions-changed removed {rid}-sub")
}

impl Raw {
    /// The newest lines of the room, the oldest first: type, text and author.
    fn lines(&self, rid: &str, count: usize) -> Vec<Value> {
        let all = self.messages(rid);
        let of = |m: &Value| json!([m["t"], m["msg"], m["u"]["username"]]);
        all[all.len() - count..].iter().map(of).collect()
    }
}

/// What a form with one field does: the field and what it is, what it makes of
/// the room, and the line of it.
#[test]
fn each_field_of_the_form_is_saved() {
    let p = Program::start();
    let (id, raw) = p.managed();
    let mut socket = Socket::new(&p, id, &raw);
    let line = |t: &str, text: &str| Some(json!([t, text, "maya"]));
    for (field, value, room, line) in [
        (
            "roomTopic",
            json!("Rakes"),
            json!({"topic": "Rakes"}),
            line("room_changed_topic", "Rakes"),
        ),
        (
            "roomAnnouncement",
            json!("No water"),
            json!({"announcement": "No water"}),
            line("room_changed_announcement", "No water"),
        ),
        (
            "roomDescription",
            json!(""),
            json!({"description": ""}),
            line("room_changed_description", ""),
        ),
        (
            "readOnly",
            json!(true),
            json!({"ro": true}),
            line("room-set-read-only", ""),
        ),
        (
            "reactWhenReadOnly",
            json!(true),
            json!({"reactWhenReadOnly": true}),
            line("room-allowed-reacting", ""),
        ),
        (
            "reactWhenReadOnly",
            json!(false),
            json!({"reactWhenReadOnly": false}),
            line("room-disallowed-reacting", ""),
        ),
        (
            "readOnly",
            json!(false),
            json!({"ro": false}),
            line("room-removed-read-only", ""),
        ),
        (
            "systemMessages",
            json!(["uj", "ul"]),
            json!({"sysMes": ["uj", "ul"]}),
            None,
        ),
        ("systemMessages", json!([]), json!({"sysMes": null}), None),
        (
            "joinCode",
            json!(" seeds "),
            json!({"joinCodeRequired": true, "joinCode": null}),
            None,
        ),
        (
            "joinCode",
            json!(""),
            json!({"joinCodeRequired": false}),
            None,
        ),
        (
            "favorite",
            json!({"favorite": true, "defaultValue": true}),
            json!({"favorite": true}),
            None,
        ),
        (
            "favorite",
            json!({"favorite": true, "defaultValue": false}),
            json!({"favorite": null}),
            None,
        ),
        (
            "roomCustomFields",
            json!({"beds": 12}),
            json!({"customFields": {"beds": 12}}),
            None,
        ),
        (
            "retentionOverrideGlobal",
            json!(true),
            json!({"retention": {"overrideGlobal": true}}),
            None,
        ),
    ] {
        let answer = raw.done(SAVE, &form(ALLOTMENT, &json!({field: value})));
        assert_eq!(answer, json!({"rid": ALLOTMENT, "success": true}));
        let info = raw.info(ALLOTMENT);
        for (key, value) in room.as_object().unwrap() {
            assert_eq!(info[key], *value, "{field} {key}");
        }
        let events = socket.heard();
        let mut expected = vec![of_room(ALLOTMENT)];
        if let Some(line) = line {
            assert_eq!(raw.lines(ALLOTMENT, 1)[0], line, "{field}");
            let t = line[0].as_str().unwrap();
            expected.push(of_message(ALLOTMENT, t));
        }
        assert_eq!(names(&events), expected, "{field}");
    }
    // The same once more puts no line into the room.
    let same = json!({"roomTopic": "Rakes", "roomAnnouncement": "No water",
                      "roomDescription": "", "readOnly": false, "reactWhenReadOnly": false,
                      "roomType": "c", "roomName": "allotment"});
    raw.done(SAVE, &form(ALLOTMENT, &same));
    assert_eq!(names(&socket.heard()), [of_room(ALLOTMENT)]);
    // The name and the type are in the subscription too.
    raw.done(SAVE, &form(ALLOTMENT, &json!({"roomName": "beds"})));
    let heard = [
        of_sub(ALLOTMENT),
        of_room(ALLOTMENT),
        of_message(ALLOTMENT, "r"),
    ];
    assert_eq!(names(&socket.heard()), heard);
    let of = |v: &Value| [v["name"].clone(), v["fname"].clone(), v["t"].clone()];
    let now = [json!("beds"), json!("beds"), json!("c")];
    assert_eq!(
        (of(&raw.info(ALLOTMENT)), of(&raw.sub(ALLOTMENT))),
        (now.clone(), now)
    );
    assert_eq!(raw.sub(ALLOTMENT)["alert"], true);
    for (t, word) in [("p", "private"), ("c", "public")] {
        raw.done(SAVE, &form(ALLOTMENT, &json!({"roomType": t})));
        let heard = [
            of_sub(ALLOTMENT),
            of_room(ALLOTMENT),
            of_message(ALLOTMENT, "room_changed_privacy"),
        ];
        assert_eq!(names(&socket.heard()), heard);
        assert_eq!(raw.lines(ALLOTMENT, 1)[0][1], word);
        assert_eq!(raw.sub(ALLOTMENT)["t"], t);
    }
    // The server lets a default channel be made private.
    raw.done(SAVE, &form("demo-square", &json!({"roomType": "p"})));
    assert_eq!(raw.info("demo-square")["t"], "p");
    p.setting(id, "E2E_Enable", "true");
    socket.heard();
    for (on, t) in [(true, "room_e2e_enabled"), (false, "room_e2e_disabled")] {
        raw.done(SAVE, &form("demo-diary", &json!({"encrypted": on})));
        assert_eq!(raw.info("demo-diary")["encrypted"], on);
        let heard = [of_room("demo-diary"), of_message("demo-diary", t)];
        assert_eq!(names(&socket.heard()), heard);
    }
    // A name of its own blank is none.
    raw.done(SAVE, &form(ALLOTMENT, &json!({"roomName": "  "})));
    assert_eq!(raw.info(ALLOTMENT)["name"], "beds");
}

/// Who joins says the code that a form set.
#[test]
fn a_code_of_the_form_is_asked_for() {
    let p = Program::start();
    let (_, raw) = p.managed();
    raw.done(SAVE, &form(ALLOTMENT, &json!({"joinCode": "seeds"})));
    raw.done("rooms.leave", &json!({"roomId": ALLOTMENT}));
    let join = |code: &str| {
        let body = json!({"roomId": ALLOTMENT, "joinCode": code});
        raw.post("rooms.join", &body).unwrap().0
    };
    assert_eq!([join("weeds"), join("seeds")], [400, 200]);
}

#[test]
fn a_form_is_refused_as_the_server_does() {
    let p = Program::start();
    let (id, raw) = p.managed();
    let mut socket = Socket::new(&p, id, &raw);
    let refused = |rid: &str, more: Value| raw.refused(SAVE, &form(rid, &more));
    let body = json!({"roomTopic": "x"});
    let text = "must have required property 'rid'";
    assert_eq!(raw.refused(SAVE, &body), unfit(text));
    for (more, text) in [
        (
            json!({"colour": "red"}),
            "must NOT have additional properties",
        ),
        // Before the types of the others.
        (
            json!({"colour": "red", "roomTopic": ["a"]}),
            "must NOT have additional properties",
        ),
        (json!({"roomTopic": ["a"]}), "must be string"),
        (json!({"readOnly": "yes"}), "must be boolean"),
        (json!({"retentionMaxAge": "x"}), "must be number"),
        (json!({"systemMessages": "uj"}), "must be array"),
        (json!({"systemMessages": [["uj"]]}), "must be string"),
        (json!({"roomCustomFields": "x"}), "must be object"),
        (json!({"favorite": 1}), "must be object"),
        (
            json!({"favorite": {}}),
            "must have required property 'defaultValue'",
        ),
        (
            json!({"favorite": {"defaultValue": true}}),
            "must have required property 'favorite'",
        ),
        (
            json!({"favorite": {"defaultValue": true, "favorite": "x"}}),
            "must be boolean",
        ),
    ] {
        assert_eq!(refused(ALLOTMENT, more), unfit(text));
    }
    let text = "Invalid room";
    let kind = "error-invalid-room";
    let method = "saveRoomSettings";
    assert_eq!(refused("nowhere", body.clone()), thrown(text, kind, method));
    let text = "Editing room is not allowed";
    for rid in [FOUNTAIN, "demo-dm-priya"] {
        let expected = no_action(text, "Editing_room");
        assert_eq!(refused(rid, body.clone()), expected, "{rid}");
    }
    // Checked before anything is saved, so the topic stays too.
    let before = raw.info(ALLOTMENT);
    for (field, value, text, action) in [
        (
            "default",
            json!(true),
            "Viewing room administration is not allowed",
            "Viewing_room_administration",
        ),
        (
            "encrypted",
            json!(true),
            "Only groups or direct channels can enable encryption",
            "Change_Room_Encrypted",
        ),
        (
            "retentionMaxAge",
            json!(7),
            "Editing room retention policy is not allowed",
            "Editing_room",
        ),
    ] {
        let more = json!({field: value, "roomAnnouncement": "never"});
        assert_eq!(refused(ALLOTMENT, more), no_action(text, action), "{field}");
    }
    assert_eq!(raw.info(ALLOTMENT), before);
    // The server keeps no room from being encrypted only where it has it on.
    let more = json!({"encrypted": true});
    let text = "Only groups or direct channels can enable encryption";
    let expected = no_action(text, "Change_Room_Encrypted");
    assert_eq!(refused(SHED, more.clone()), expected);
    p.setting(id, "E2E_Enable", "true");
    let text = "You do not have permission to toggle E2E encryption";
    assert_eq!(
        refused(SHED, more),
        no_action(text, "Change_Room_Encrypted")
    );
    assert!(p.writes(id).iter().all(|w| w[3] == false));
    let heard: Vec<_> = socket.heard();
    assert_eq!(names(&heard).len(), 1, "the setting alone");
    let fields = json!({"fields": ["encrypted"], "saved": []});
    assert_eq!(
        p.writes(id).pop().unwrap(),
        json!(["saveRoomSettings", SHED, fields, false])
    );
}

/// The server saves one field after the other: what stands before the name in
/// the form is saved, what stands after it is not.
#[test]
fn a_form_is_saved_up_to_the_refused_field() {
    let p = Program::start();
    let (id, raw) = p.managed();
    let mut socket = Socket::new(&p, id, &raw);
    let before = raw.info(ALLOTMENT);
    let of = "RocketChat.updateRoomName";
    let taken = |name: &str| {
        let text = format!("A room, team or user with name '{name}' already exists");
        let kind = "error-duplicate-handle";
        let details = json!({"function": of, "handle": name});
        [json!(format!("{text} [{kind}]")), json!(kind), details]
    };
    for (n, name) in ["priya", "council"].into_iter().enumerate() {
        let note = format!("No. {n}");
        let more = json!({"roomAnnouncement": note, "readOnly": n == 0, "roomName": name,
                          "roomTopic": "never", "roomType": "p", "systemMessages": ["uj"]});
        let refused = raw.refused(SAVE, &form(ALLOTMENT, &more));
        assert_eq!(refused, taken(name));
        let after = raw.info(ALLOTMENT);
        assert_eq!(
            (&after["announcement"], &after["ro"]),
            (&json!(note), &json!(n == 0))
        );
        for key in ["name", "topic", "t", "sysMes"] {
            assert_eq!(after[key], before[key], "{key}");
        }
        let t = if n == 0 {
            "room-set-read-only"
        } else {
            "room-removed-read-only"
        };
        let heard = [
            of_room(ALLOTMENT),
            of_message(ALLOTMENT, t),
            of_room(ALLOTMENT),
            of_message(ALLOTMENT, "room_changed_announcement"),
        ];
        assert_eq!(names(&socket.heard()), heard);
        let value = json!({
            "fields": ["readOnly", "roomAnnouncement", "roomName", "roomTopic", "roomType",
                       "systemMessages"],
            "saved": ["readOnly", "roomAnnouncement"]});
        assert_eq!(
            p.writes(id).pop().unwrap(),
            json!(["saveRoomSettings", ALLOTMENT, value, false])
        );
    }
    // Another channel's name, one that no room can have, and a word of the
    // server's.
    for (name, kind) in [
        ("fountain", "error-duplicate-channel-name"),
        ("two beds", "error-invalid-room-name"),
        ("here", "error-blocked-username"),
    ] {
        let refused = raw.refused(SAVE, &form(ALLOTMENT, &json!({"roomName": name})));
        assert_eq!(refused[1], kind, "{name}");
        assert_eq!(names(&socket.heard()), [""; 0], "{name}");
    }
    let more = json!({"systemMessages": ["uj", "nothing"]});
    let refused = raw.refused(SAVE, &form(ALLOTMENT, &more));
    assert_eq!(refused[..2], plain("Invalid option", "invalid-room")[..2]);
}

#[test]
fn a_room_is_archived_and_comes_back() {
    let p = Program::start();
    let (id, raw) = p.managed();
    let mut socket = Socket::new(&p, id, &raw);
    for (on, t) in [(true, "room-archived"), (false, "room-unarchived")] {
        let answer = raw.done(ARCHIVE, &archive(ALLOTMENT, on));
        assert_eq!(answer, json!({"success": true}));
        assert_eq!(raw.info(ALLOTMENT)["archived"], on);
        let sub = raw.sub(ALLOTMENT);
        assert_eq!((&sub["archived"], &sub["open"]), (&json!(on), &json!(!on)));
        assert_eq!(sub["alert"], false);
        assert_eq!(raw.lines(ALLOTMENT, 1), [json!([t, "", "maya"])]);
        let heard = [
            of_sub(ALLOTMENT),
            of_room(ALLOTMENT),
            of_message(ALLOTMENT, t),
        ];
        assert_eq!(names(&socket.heard()), heard);
        // The way back takes the mark off too.
        p.room(id, &format!("do=message&rid={ALLOTMENT}&from=leo&text=x"));
        assert_eq!(raw.sub(ALLOTMENT)["alert"], true, "{on}");
        socket.heard();
    }
    // Of a room that is not archived the subscription stays as it is.
    raw.done(ARCHIVE, &archive(ALLOTMENT, false));
    let t = "room-unarchived";
    let heard = [of_room(ALLOTMENT), of_message(ALLOTMENT, t)];
    assert_eq!(names(&socket.heard()), heard);
    assert_eq!(raw.sub(ALLOTMENT)["alert"], true);
    let not = |method| thrown("Not authorized", "error-not-authorized", method);
    for rid in [SHED, FOUNTAIN] {
        let refused = raw.refused(ARCHIVE, &archive(rid, true));
        assert_eq!(refused, not("archiveRoom"), "{rid}");
        let refused = raw.refused(ARCHIVE, &archive(rid, false));
        assert_eq!(refused, not("unarchiveRoom"), "{rid}");
    }
    let text = "rooms type: d can not be archived";
    let refused = raw.refused(ARCHIVE, &archive("demo-dm-priya", true));
    let kind = "error-direct-message-room";
    assert_eq!(refused, thrown(text, kind, "archiveRoom"));
    let refused = raw.refused(ARCHIVE, &archive("nowhere", true));
    let kind = "error-invalid-room";
    assert_eq!(refused, thrown("Invalid room", kind, "archiveRoom"));
    let text = "must have required property 'rid'";
    assert_eq!(raw.refused(ARCHIVE, &json!({})), unfit(text));
    let refused = raw.refused(ARCHIVE, &json!({"rid": WINTER, "action": ["a"]}));
    assert_eq!(refused, unfit("must be string"));
    // No action is the way back.
    raw.done(ARCHIVE, &json!({"rid": WINTER}));
    assert_eq!(raw.info(WINTER)["archived"], false);
    let writes = p.writes(id);
    let of =
        |rid: &str, action: Value, done: bool| json!(["changeArchivationState", rid, action, done]);
    assert_eq!(writes[0], of(ALLOTMENT, json!("archive"), true));
    assert_eq!(writes[1], of(ALLOTMENT, json!("unarchive"), true));
    assert_eq!(writes[3], of(SHED, json!("archive"), false));
    assert_eq!(writes.last().unwrap(), &of(WINTER, Value::Null, true));
}

#[test]
fn a_deleted_room_is_gone() {
    let p = Program::start();
    let (id, raw) = p.managed();
    let mut socket = Socket::new(&p, id, &raw);
    let since = "2026-12-21T12:00:00.000Z";
    assert_eq!(
        raw.done(DELETE, &json!({"roomId": ALLOTMENT})),
        json!({"success": true})
    );
    // Of the room itself no socket hears.
    assert_eq!(names(&socket.heard()), [gone(ALLOTMENT)]);
    assert_eq!(raw.get(&format!("rooms.info?roomId={ALLOTMENT}")).0, 400);
    assert_eq!(raw.sub(ALLOTMENT), Value::Null);
    for (path, name) in [
        ("rooms.get", ALLOTMENT.to_owned()),
        ("subscriptions.get", format!("{ALLOTMENT}-sub")),
    ] {
        let sync = raw.ok(&format!("{path}?updatedSince={since}"));
        let removed = list(&sync["remove"]);
        assert!(removed.iter().any(|r| r["_id"] == name), "{path}");
    }
    // Its name is free again.
    raw.done(SAVE, &form(POTTING, &json!({"roomName": "allotment"})));
    socket.heard();

    // One of a team leaves a line in its main room.
    raw.done(DELETE, &json!({"roomId": SEEDS}));
    let t = "user-deleted-room-from-team";
    let heard = [gone(SEEDS), of_room(COUNCIL), of_message(COUNCIL, t)];
    assert_eq!(names(&socket.heard()), heard);
    assert_eq!(raw.lines(COUNCIL, 1), [json!([t, "council-seeds", "maya"])]);

    let erase = |text: &str, kind: &str| thrown(text, kind, "eraseRoom");
    for (rid, expected) in [
        (
            COUNCIL,
            erase(
                "Cannot delete a team channel",
                "error-cannot-delete-team-channel",
            ),
        ),
        (SHED, erase("Not allowed", "error-not-allowed")),
        (FOUNTAIN, erase("Not allowed", "error-not-allowed")),
        ("demo-dm-priya", erase("Not allowed", "error-not-allowed")),
        (ALLOTMENT, erase("Invalid room", "error-invalid-room")),
    ] {
        let refused = raw.refused(DELETE, &json!({"roomId": rid}));
        assert_eq!(refused, expected, "{rid}");
    }
    let writes = p.writes(id);
    assert_eq!(writes[0], json!(["delete", ALLOTMENT, null, true]));
    assert_eq!(writes[3], json!(["delete", COUNCIL, null, false]));
}

#[test]
fn another_client_changes_what_a_room_is() {
    let p = Program::start();
    let (id, raw) = p.managed();
    let mut socket = Socket::new(&p, id, &raw);
    let line = |t: &str| {
        let t = of_message(ALLOTMENT, t);
        vec![of_room(ALLOTMENT), t]
    };
    let with_sub = |t: &str| {
        let mut all = line(t);
        all.insert(0, of_sub(ALLOTMENT));
        all
    };
    // As the member's request does it: the room comes last.
    let with_role = |t: &str| {
        vec![
            of_sub(ALLOTMENT),
            of_message(ALLOTMENT, t),
            of_room(ALLOTMENT),
            "notify-logged roles-change ".into(),
        ]
    };
    for (change, said, heard) in [
        (
            "do=topic&text=Worms",
            ["room_changed_topic", "Worms"],
            line("room_changed_topic"),
        ),
        (
            "do=private&on=1",
            ["room_changed_privacy", "private"],
            with_sub("room_changed_privacy"),
        ),
        (
            "do=private&on=0",
            ["room_changed_privacy", "public"],
            with_sub("room_changed_privacy"),
        ),
        ("do=invite&user=guest-01", ["au", "guest-01"], line("au")),
        (
            "do=role&role=owner&on=0",
            ["subscription-role-removed", "maya"],
            with_role("subscription-role-removed"),
        ),
        (
            "do=role&role=moderator&on=1",
            ["subscription-role-added", "maya"],
            with_role("subscription-role-added"),
        ),
    ] {
        p.room(id, &format!("{change}&rid={ALLOTMENT}"));
        let expected = json!([said[0], said[1], "tomas"]);
        assert_eq!(raw.lines(ALLOTMENT, 1), [expected], "{change}");
        assert_eq!(names(&socket.heard()), heard, "{change}");
    }
    assert_eq!(raw.sub(ALLOTMENT)["roles"], json!(["moderator"]));
    for query in [
        "do=private&on=0",
        "do=private&on=2",
        "do=topic",
        "do=invite&user=guest-01",
        "do=invite&user=nobody",
        "do=role&role=king&on=1",
        "do=role&role=owner&on=0",
    ] {
        let path = format!("/__mock/rooms?id={id}&{query}&rid={ALLOTMENT}");
        assert_eq!(p.call("POST", &path).0, 400, "{query}");
    }
    for query in [
        "do=role&role=owner&on=0&rid=demo-potting",
        "do=delete-room&rid=demo-dm-priya",
        "do=delete-room&rid=nowhere",
    ] {
        let path = format!("/__mock/rooms?id={id}&{query}");
        assert_eq!(p.call("POST", &path).0, 400, "{query}");
    }
    p.room(id, &format!("do=delete-room&rid={ALLOTMENT}"));
    assert_eq!(names(&socket.heard()), [gone(ALLOTMENT)]);
    assert_eq!(p.writes(id), [Value::Null; 0]);
}

/// What a request of each command does and whether it is done: on the fourth
/// of its rooms or fields at most.
type Ask = fn(&Raw, usize) -> Option<(u16, Value)>;
type There = fn(&Raw, usize) -> bool;
const FOUR: [&str; 4] = [ALLOTMENT, POTTING, "demo-square", "demo-rulebook"];

fn nickname(n: usize) -> String {
    format!("May {n}")
}

fn asks() -> [(&'static str, Ask, There); 6] {
    [
        (
            "invite",
            |raw, n| {
                let who = format!("guest-{:02}", n + 1);
                let body = json!({"roomId": ALLOTMENT, "username": who});
                raw.post("channels.invite", &body)
            },
            |raw, n| {
                let all = raw.members(&format!("{ALLOTMENT}&count=100"));
                all.contains(&format!("guest-{:02}", n + 1))
            },
        ),
        (
            "invite-link",
            |raw, n| {
                let body = json!({"rid": FOUR[n], "days": 1, "maxUses": 0});
                raw.post("findOrCreateInvite", &body)
            },
            |_, _| true,
        ),
        (
            "room-settings",
            |raw, n| raw.post(SAVE, &form(FOUR[n], &json!({"roomTopic": "Snails"}))),
            |raw, n| raw.info(FOUR[n])["topic"] == "Snails",
        ),
        (
            "archive",
            |raw, n| raw.post(ARCHIVE, &archive(FOUR[n], true)),
            |raw, n| raw.info(FOUR[n])["archived"] == true,
        ),
        (
            "profile",
            |raw, n| {
                let body = json!({"data": {"nickname": nickname(n)}});
                raw.post("users.updateOwnBasicInfo", &body)
            },
            |raw, n| raw.ok("me")["nickname"] == nickname(n),
        ),
        (
            "delete-room",
            |raw, n| raw.post(DELETE, &json!({"roomId": FOUR[n]})),
            |raw, n| raw.get(&format!("rooms.info?roomId={}", FOUR[n])).0 == 400,
        ),
    ]
}

#[test]
fn what_is_done_to_a_room_is_answered_on_command() {
    let p = Program::start();
    let (id, raw) = p.managed();
    let raw = Arc::new(raw);
    let mut listed = 0;
    for (on, ask, there) in asks() {
        let done = || p.listed(id, "writes").pop().unwrap()["done"] == true;
        let unchanged = |n| on == "invite-link" || !there(&raw, n);
        for (how, status) in [
            ("cut", None),
            ("error", Some(500)),
            ("refused", Some(400)),
            ("not-found", Some(404)),
            ("limit", Some(429)),
        ] {
            p.answer(id, on, how);
            assert_eq!(ask(&raw, 0).map(|(status, _)| status), status, "{on} {how}");
            listed += 1;
            assert_eq!(p.listed(id, "writes").len(), listed, "{on} {how}");
            assert!(!done() && unchanged(0), "{on} {how}");
        }
        // The limit is for one.
        assert_eq!(ask(&raw, 0).unwrap().0, 200, "{on}");
        assert!(done() && there(&raw, 0), "{on}");
        p.answer(id, on, "lost");
        assert_eq!(ask(&raw, 1), None);
        assert!(done() && there(&raw, 1), "{on} lost");
        listed += 2;
        // Held it is done at once, and broken off it stays so.
        for (n, end) in [(2, "ok"), (3, "cut")] {
            p.answer(id, on, "hold");
            let held = {
                let raw = raw.clone();
                std::thread::spawn(move || ask(&raw, n))
            };
            listed += 1;
            wait("the request", || p.listed(id, "writes").len() == listed);
            wait("what it does", done);
            assert!(there(&raw, n) && !held.is_finished());
            p.answer(id, on, end);
            assert_eq!(join(held).is_some(), end == "ok", "{on} {end}");
        }
        p.answer(id, on, "ok");
    }
    // So many pass before the limit.
    let set = |query: &str| {
        let path = format!("/__mock/answer?id={id}&on=profile&{query}");
        p.call("POST", &path).0
    };
    assert_eq!(set("how=limit&after=2"), 200);
    let body = json!({"data": {}});
    let asked = |_| raw.post("users.updateOwnBasicInfo", &body).unwrap().0;
    assert_eq!([0; 4].map(asked), [200, 200, 429, 200]);
    for query in ["how=cut&after=2", "how=limit&after=x"] {
        assert_eq!(set(query), 400, "{query}");
    }
}

fn settings(room: &Arc<Room>) -> RoomSettings {
    let room = room.clone();
    on_app(async move { room.settings().await }).unwrap()
}

fn save(room: &Arc<Room>, changes: RoomSettingsChanges) -> Result<(), FfiError> {
    let room = room.clone();
    on_app(async move { room.save_settings(changes).await })
}

fn set_archived(room: &Arc<Room>, on: bool) -> Result<(), FfiError> {
    let room = room.clone();
    on_app(async move { room.set_archived(on).await })
}

fn delete(room: &Arc<Room>) -> Result<(), FfiError> {
    let room = room.clone();
    on_app(async move { room.delete().await })
}

fn refused(refusal: Refusal) -> Result<(), FfiError> {
    Err(FfiError::Refused { refusal })
}

#[test]
fn the_app_offers_what_each_room_of_manage_allows() {
    let p = Program::start();
    let (id, url) = p.server("manage");
    let (app, _) = App::listed(&url);
    let offered = |rid: &str| {
        let room = app.open(rid);
        let of = on_app(async move { room.details().await }).unwrap().actions;
        let archive = of.archive != ArchiveAction::NotOffered;
        [of.invite, of.invite_link, of.edit, archive, of.delete]
    };
    for (rid, expected) in [
        (ALLOTMENT, [true; 5]),
        (SHED, [true, true, true, false, false]),
        (FOUNTAIN, [false; 5]),
        (COUNCIL, [true, true, true, true, false]),
        (SEEDS, [true; 5]),
        ("demo-dm-priya", [false; 5]),
    ] {
        assert_eq!(offered(rid), expected, "{rid}");
    }
    // The app alone keeps a default channel from being made private.
    for (rid, locked) in [(ALLOTMENT, false), ("demo-square", true)] {
        assert_eq!(settings(&app.open(rid)).locks.private, locked, "{rid}");
    }
    let locks = settings(&app.open(SHED)).locks;
    assert!(!locks.topic && !locks.private);
    assert_eq!(unknown(&p, id, &url), [""; 0]);
}

#[test]
fn the_app_saves_the_settings_of_a_room() {
    let p = Program::start();
    let (id, url) = p.server("manage");
    let (app, _) = App::listed(&url);
    let room = app.open(ALLOTMENT);
    let before = settings(&room);
    let changes = RoomSettingsChanges {
        name: Some("beds".into()),
        topic: Some("Snails".into()),
        announcement: Some(String::new()),
        description: Some("Two\nlines".into()),
        private: Some(true),
        read_only: Some(true),
        react_when_read_only: Some(true),
        hide_system_messages: Some(true),
    };
    assert_eq!(save(&room, changes), Ok(()));
    let after = settings(&room);
    assert_eq!(
        [
            &*after.name,
            &after.topic,
            &after.announcement,
            &after.description
        ],
        ["beds", "Snails", "", "Two\nlines"]
    );
    assert!(after.private && after.read_only && after.react_when_read_only);
    assert!(after.hide_system_messages && !before.hide_system_messages);
    app.wait_row("the new name", ALLOTMENT, |r| r.name == "beds");

    // A name that is taken: what comes before it is saved.
    let partly = RoomSettingsChanges {
        name: Some("priya".into()),
        announcement: Some("Partly".into()),
        topic: Some("never".into()),
        ..RoomSettingsChanges::default()
    };
    assert_eq!(save(&room, partly), refused(Refusal::NameTaken));
    let now = settings(&room);
    assert_eq!(
        [&*now.name, &now.announcement, &now.topic],
        ["beds", "Partly", "Snails"]
    );

    let topic = |text: &str| RoomSettingsChanges {
        topic: Some(text.into()),
        ..RoomSettingsChanges::default()
    };
    for (how, kind) in [("cut", "Network"), ("error", "Server")] {
        p.answer(id, "room-settings", how);
        assert_eq!(kind_of(save(&room, topic("Slugs"))), kind);
        assert_eq!(settings(&room).topic, "Snails");
    }
    p.answer(id, "room-settings", "limit");
    assert_eq!(kind_of(save(&room, topic("Slugs"))), "RateLimited");
    // The lost answer was done.
    p.answer(id, "room-settings", "lost");
    assert_eq!(kind_of(save(&room, topic("Slugs"))), "Network");
    wait("the topic", || settings(&room).topic == "Slugs");
    p.answer(id, "room-settings", "ok");

    p.room(id, &format!("do=topic&rid={ALLOTMENT}&text=Worms"));
    wait("the topic of another", || settings(&room).topic == "Worms");
    p.room(id, &format!("do=private&rid={ALLOTMENT}&on=0"));
    wait("the public room", || !settings(&room).private);
    for on in [0, 1] {
        let role = if on == 1 { "moderator" } else { "owner" };
        p.room(id, &format!("do=role&rid={ALLOTMENT}&role={role}&on={on}"));
        wait("the role", || settings(&room).locks.topic == (on == 0));
    }
    assert_eq!(unknown(&p, id, &url), [""; 0]);
}

#[test]
fn the_app_archives_and_deletes_a_room() {
    let p = Program::start();
    let (id, url) = p.server("manage");
    let (app, _) = App::listed(&url);
    let room = app.open(ALLOTMENT);
    let archived = || {
        let room = room.clone();
        on_app(async move { room.details().await })
            .unwrap()
            .archived
    };
    assert_eq!(set_archived(&room, true), Ok(()));
    assert!(archived());
    wait("the row to go", || app.row(ALLOTMENT).is_none());
    assert_eq!(set_archived(&room, false), Ok(()));
    app.wait_row("the row again", ALLOTMENT, |_| true);
    p.answer(id, "archive", "lost");
    assert_eq!(kind_of(set_archived(&room, true)), "Network");
    wait("the archive", archived);
    p.answer(id, "archive", "ok");
    assert_eq!(set_archived(&room, false), Ok(()));
    p.room(id, &format!("do=state&rid={ALLOTMENT}&archived=1"));
    wait("the archive of another", archived);

    for (how, kind) in [("cut", "Network"), ("error", "Server")] {
        p.answer(id, "delete-room", how);
        assert_eq!(kind_of(delete(&app.open(POTTING))), kind);
        assert!(app.row(POTTING).is_some());
    }
    p.answer(id, "delete-room", "lost");
    assert_eq!(kind_of(delete(&app.open(POTTING))), "Network");
    wait("the deletion", || app.row(POTTING).is_none());
    p.answer(id, "delete-room", "ok");
    assert_eq!(delete(&room), Ok(()));
    assert_eq!(delete(&app.open(SEEDS)), Ok(()));
    assert!(app.row(SEEDS).is_none());
    assert_eq!(delete(&app.open(COUNCIL)), refused(Refusal::NotAllowed));
    app.wait_row("a room", "demo-rulebook", |_| true);
    p.room(id, "do=delete-room&rid=demo-rulebook");
    wait("the deletion of another", || {
        app.row("demo-rulebook").is_none()
    });
    // The app asks once more for the messages of a room that went.
    let other = |r: &String| !r.contains("rooms.history");
    assert!(!unknown(&p, id, &url).iter().any(other));
}

#[test]
fn a_member_who_is_added_elsewhere_comes_into_the_app() {
    let p = Program::start();
    let (id, url) = p.server("manage");
    let (app, _) = App::listed(&url);
    let count = || {
        let room = app.open(SHED);
        on_app(async move { room.details().await })
            .unwrap()
            .member_count
    };
    let before = count();
    p.room(id, &format!("do=invite&rid={SHED}&user=guest-05"));
    wait("the member", || count() != before);
}

const MILL: &str = "demo-mill";
const OVENS: &str = "demo-ovens";
const LINE: &str = "demo-mill-discussion";

/// What a request may say in another type, as the server's schemas take it.
#[test]
fn a_form_is_taken_in_other_types() {
    let p = Program::start();
    let (_, raw) = p.managed();
    for (field, value, key, kept) in [
        ("roomTopic", json!(1), "topic", json!("1")),
        ("roomTopic", json!(true), "topic", json!("true")),
        ("readOnly", json!("true"), "ro", json!(true)),
        ("readOnly", json!(0), "ro", json!(false)),
        ("readOnly", json!(1), "ro", json!(true)),
        (
            "favorite",
            json!({"favorite": "true", "defaultValue": 1}),
            "favorite",
            json!(true),
        ),
        ("roomName", Value::Null, "name", json!("allotment")),
    ] {
        raw.done(SAVE, &form(ALLOTMENT, &json!({field: value})));
        assert_eq!(raw.info(ALLOTMENT)[key], kept, "{field} {value}");
    }
    let refused = raw.refused(SAVE, &form(ALLOTMENT, &json!({"systemMessages": [1]})));
    assert_eq!(refused[1], "invalid-room");
    let refused = raw.refused(SAVE, &json!({"rid": null, "roomTopic": "x"}));
    assert_eq!(refused[1], "error-invalid-room");
    assert_eq!(
        raw.refused(DELETE, &json!({"roomId": ["a"]})),
        unfit("must be string")
    );
    assert_eq!(
        raw.refused(DELETE, &json!({"roomId": null}))[1],
        "error-invalid-room"
    );
}

/// A room takes its discussions with it.
#[test]
fn the_discussions_of_a_deleted_room_go_too() {
    let p = Program::start();
    let (id, raw) = p.managed();
    let mut socket = Socket::new(&p, id, &raw);
    p.room(id, &format!("do=delete-room&rid={MILL}"));
    assert_eq!(names(&socket.heard()), [gone(MILL), gone(OVENS)]);
    let since = "2026-12-21T12:00:00.000Z";
    for rid in [MILL, OVENS] {
        assert_eq!(raw.get(&format!("rooms.info?roomId={rid}")).0, 400, "{rid}");
        assert_eq!(raw.sub(rid), Value::Null, "{rid}");
        for (path, name) in [
            ("rooms.get", rid.to_owned()),
            ("subscriptions.get", format!("{rid}-sub")),
        ] {
            let sync = raw.ok(&format!("{path}?updatedSince={since}"));
            let removed = list(&sync["remove"]);
            assert!(removed.iter().any(|r| r["_id"] == name), "{path} {rid}");
        }
    }
}

/// The line of a deleted discussion stays, and is one of none.
#[test]
fn a_deleted_discussion_is_linked_no_more() {
    let p = Program::start();
    let (id, raw) = p.managed();
    let listed = || {
        let all = raw.ok(&format!("chat.getDiscussions?roomId={MILL}"));
        list(&all["messages"]).len()
    };
    assert_eq!((listed(), &raw.message(LINE)["drid"]), (1, &json!(OVENS)));
    let before = ms(raw.message(LINE)["_updatedAt"].as_str().unwrap());
    let mut socket = Socket::new(&p, id, &raw);
    p.room(id, &format!("do=delete-room&rid={OVENS}"));
    // The server tells nobody of the line.
    assert_eq!(names(&socket.heard()), [gone(OVENS)]);
    assert_eq!(listed(), 0);
    let line = raw.message(LINE);
    for key in ["drid", "dcount", "dlm"] {
        assert!(line.get(key).is_none(), "{key}");
    }
    assert_eq!(line["t"], "discussion-created");
    assert!(ms(line["_updatedAt"].as_str().unwrap()) > before);
    assert_eq!(raw.info(MILL)["_id"], MILL);
}

/// What is written into a discussion counts at its message in the parent, and
/// a new name of the parent is the topic of the discussion.
#[test]
fn a_discussion_and_its_parent_hear_of_each_other() {
    let p = Program::start();
    let (id, raw) = p.managed();
    let mut socket = Socket::new(&p, id, &raw);
    let mut count = raw.message(LINE)["dcount"].as_i64().unwrap();
    for (change, t) in [
        ("do=topic&text=Stones", "room_changed_topic"),
        ("do=invite&user=guest-01", "au"),
        ("do=topic&text=mill", "room_changed_topic"),
    ] {
        p.room(id, &format!("{change}&rid={OVENS}"));
        let heard = [
            of_room(OVENS),
            of_message(OVENS, t),
            of_message(MILL, "discussion-created"),
        ];
        assert_eq!(names(&socket.heard()), heard, "{change}");
        count += 1;
        let line = raw.message(LINE);
        assert_eq!(line["dcount"], count, "{change}");
        assert_eq!(line["dlm"], raw.info(OVENS)["lm"]);
    }
    p.room(id, &format!("do=rename&rid={MILL}&name=bakery"));
    let heard = [of_sub(MILL), of_room(MILL), of_message(MILL, "r")];
    assert_eq!(names(&socket.heard()), heard);
    assert_eq!(raw.info(OVENS)["topic"], "bakery");
    // A topic of its own stays.
    p.room(id, &format!("do=topic&rid={OVENS}&text=Stones"));
    p.room(id, &format!("do=rename&rid={MILL}&name=mill"));
    assert_eq!(raw.info(OVENS)["topic"], "Stones");
    // A discussion keeps its inner name, and only that of a channel marks it.
    assert_eq!(raw.sub(MILL)["alert"], true);
    p.room(id, &format!("do=rename&rid={OVENS}&name=Stones"));
    assert_eq!(raw.sub(OVENS)["fname"], "Stones");
    assert_ne!(raw.sub(OVENS)["alert"], true);
}

/// The files go with the room.
#[test]
fn a_file_of_a_deleted_room_is_gone() {
    let p = Program::start();
    let (id, raw) = p.managed();
    let path = "/file-upload/demo-files-text-file/friday.txt";
    let who = &raw.who;
    let path = format!("{path}?rc_uid={}&rc_token={}", who[0].1, who[1].1);
    let status = || http(&raw.url, "GET", &path, &[], "").unwrap().0;
    assert_eq!(status(), 200);
    p.room(id, "do=delete-room&rid=demo-files");
    assert_eq!(status(), 404);
}
