//! Event values under their bounds (design §3.2.6 and the events table of
//! §3.4): an id over its bound gives no event, a value over its byte bound
//! becomes `Null`, a record goes through its gate on the borrowed frame.
//! Megabyte inputs are generated here.
#![allow(clippy::unwrap_used)]

use rocketchat::bound::Marks;
use rocketchat::models::{Inquiry, Room};
use rocketchat::session::{
    ChangeKind, MAX_BULK_ENTRIES, OmnichannelEvent, ReplaceBy, SessionEvent, decode_stream, streams,
};
use rocketchat::uikit::ServerInteraction;
use serde_json::{Value, json};

const RID: &str = "CS2PFviwDBkDoQDWP";

fn fixture(path: &str) -> Value {
    let path = format!("{}/tests/fixtures/{path}.json", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap()
}

fn long(n: usize) -> String {
    "x".repeat(n)
}

fn room(id: &str) -> Value {
    json!({"_id": id, "t": "c", "name": "general", "ts": {"$date": 1}, "_updatedAt": {"$date": 2}})
}

#[test]
fn rooms_changed_refused_room_is_no_event() {
    let refused = decode_stream(
        streams::NOTIFY_USER,
        "u1/rooms-changed",
        json!(["updated", room(&long(256))]),
    );
    assert_eq!(refused, None);
    let mut sub = json!({"_id": "s1", "rid": long(256), "t": "c", "name": "general",
        "u": {"_id": "u1", "username": "alice"}});
    let refused = decode_stream(
        streams::NOTIFY_USER,
        "u1/subscriptions-changed",
        json!(["updated", sub.clone()]),
    );
    assert_eq!(refused, None);
    // 255 bytes are kept.
    sub["rid"] = json!(long(255));
    assert!(matches!(
        decode_stream(streams::NOTIFY_USER, "u1/subscriptions-changed", json!(["inserted", sub])),
        Some(SessionEvent::SubscriptionChanged { kind: ChangeKind::Inserted, sub }) if sub.rid.len() == 255
    ));
}

#[test]
fn rooms_changed_cut_topic_carries_marks() {
    let mut r = room("r1");
    r["topic"] = json!(long(70 << 10));
    r["_rustketBounded"] = json!({"nameOver": true});
    let Some(SessionEvent::RoomChanged { room, .. }) = decode_stream(
        streams::NOTIFY_USER,
        "u1/rooms-changed",
        json!(["updated", r]),
    ) else {
        panic!()
    };
    assert!(room.bounded.topic_cut);
    assert!(!room.bounded.name_over, "a forged mark is not read");
    assert!(room.topic.unwrap().len() <= 64 << 10);
}

#[test]
fn rooms_and_subscriptions_fixtures_unchanged() {
    for name in [
        "rooms_changed_inserted",
        "rooms_changed_inserted_dm",
        "rooms_changed_updated",
        "synthetic_rooms_changed_removed_partial",
        "subscriptions_changed_inserted",
        "subscriptions_changed_removed",
        "subscriptions_changed_removed_dm",
        "subscriptions_changed_updated",
        "synthetic_subscriptions_changed_removed_partial",
    ] {
        let v = fixture(&format!("ddp/{name}"));
        let args = v["fields"]["args"].clone();
        let ev = decode_stream(
            v["collection"].as_str().unwrap(),
            v["fields"]["eventName"].as_str().unwrap(),
            args.clone(),
        );
        match ev {
            Some(SessionEvent::RoomChanged { room, .. }) => {
                assert!(room.bounded.is_empty(), "{name}");
                assert_eq!(*room, serde_json::from_value(args[1].clone()).unwrap());
            }
            Some(SessionEvent::SubscriptionChanged { sub, .. }) => {
                assert!(sub.bounded.is_empty(), "{name}");
                assert_eq!(*sub, serde_json::from_value(args[1].clone()).unwrap());
            }
            other => panic!("{name}: {other:?}"),
        }
    }
}

#[test]
fn unknown_event_over_1mib_dropped() {
    let over = decode_stream("stream-x", "y", json!([long(1 << 20)]));
    assert_eq!(
        over,
        Some(SessionEvent::Unknown {
            collection: "stream-x".into(),
            event_name: "y".into(),
            args: Value::Null,
        })
    );
    let kept = json!([long((1 << 20) - 64)]);
    assert_eq!(
        decode_stream("stream-x", "y", kept.clone()),
        Some(SessionEvent::Unknown {
            collection: "stream-x".into(),
            event_name: "y".into(),
            args: kept,
        })
    );
}

#[test]
fn user_data_over_64k_is_null() {
    let big = json!([{"id": "u1", "type": "updated", "diff": {"bio": long(70 << 10)}}]);
    assert_eq!(
        decode_stream(streams::NOTIFY_USER, "u1/userData", big),
        Some(SessionEvent::UserData(Value::Null)),
        "the event stays: it is the hint to re-read /me"
    );
    let small = decode_stream(
        streams::NOTIFY_USER,
        "u1/userData",
        json!([{"id": "u1", "type": "updated", "diff": {"bio": "hi"}}]),
    );
    assert!(matches!(small, Some(SessionEvent::UserData(v)) if v["diff"]["bio"] == "hi"));
    for (event, variant) in [
        ("u1/banners", "banner"),
        ("u1/calendar", "calendar"),
        ("u1/webdav", "webdav"),
    ] {
        let ev = decode_stream(streams::NOTIFY_USER, event, json!([{"x": long(70 << 10)}]));
        let v = match ev {
            Some(SessionEvent::Banner(v) | SessionEvent::Calendar(v) | SessionEvent::Webdav(v)) => {
                v
            }
            other => panic!("{variant}: {other:?}"),
        };
        assert_eq!(v, Value::Null, "{variant}");
    }
}

/// A livechat room whose raw last message is megabytes is light once gated:
/// the typed event is decoded before the `Unknown` cap could drop it.
#[test]
fn omnichannel_room_2mib_frame_still_an_event() {
    let mut r = fixture("omnichannel/rooms_info_served")["room"].take();
    r["lastMessage"]["msg"] = json!(long(2 << 20));
    let ev = decode_stream(streams::ROOM_DATA, RID, json!([r])).unwrap();
    let SessionEvent::Omnichannel(OmnichannelEvent::RoomData(room)) = &ev else {
        panic!("{ev:?}")
    };
    assert_eq!(room.id, RID);
    let lm = room.last_message.as_ref().unwrap();
    assert!(lm.msg.len() < 64 << 10, "{}", lm.msg.len());
    assert!(lm.bounded.text_cut.is_some());

    let mut refused = fixture("omnichannel/rooms_info_served")["room"].take();
    refused["_id"] = json!(long(256));
    assert_eq!(
        decode_stream(streams::ROOM_DATA, RID, json!([refused])),
        None
    );
}

#[test]
fn omnichannel_events_ordinary_fixtures_unchanged() {
    let dir = format!(
        "{}/tests/fixtures/omnichannel/ddp",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut typed = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_stem().unwrap().to_str().unwrap().to_owned();
        let v = fixture(&format!("omnichannel/ddp/{name}"));
        let args = v["fields"]["args"].clone();
        let ev = decode_stream(
            v["collection"].as_str().unwrap(),
            v["fields"]["eventName"].as_str().unwrap(),
            args.clone(),
        )
        .unwrap();
        assert!(
            !matches!(ev, SessionEvent::Unknown { .. }),
            "{name}: {ev:?}"
        );
        if let SessionEvent::Omnichannel(o) = ev {
            typed += 1;
            match o {
                OmnichannelEvent::InquiryQueue { inquiry, .. } => {
                    let today: Inquiry = serde_json::from_value(args[0].clone()).unwrap();
                    assert_eq!(*inquiry, today, "{name}");
                }
                OmnichannelEvent::RoomData(room) => {
                    let today: Room = serde_json::from_value(args[0].clone()).unwrap();
                    assert_eq!(*room, today, "{name}");
                }
                _ => {}
            }
        }
    }
    assert!(typed >= 5, "{typed}");
    // The served room on `stream-room-data`, as the dev server sends it.
    let r = fixture("omnichannel/rooms_info_served")["room"].take();
    let Some(SessionEvent::Omnichannel(OmnichannelEvent::RoomData(room))) =
        decode_stream(streams::ROOM_DATA, RID, json!([r.clone()]))
    else {
        panic!()
    };
    assert!(room.bounded.is_empty());
    assert_eq!(*room, serde_json::from_value::<Room>(r).unwrap());
}

#[test]
fn omnichannel_ids_over_their_bound_are_no_event() {
    let inquiry = json!({"type": "added", "_id": long(256), "rid": "r1", "status": "queued"});
    assert_eq!(
        decode_stream(streams::INQUIRY_QUEUE, "public", json!([inquiry])),
        None
    );
    let change =
        json!({"action": "inserted", "_id": "x", "agentId": long(256), "departmentId": "d"});
    assert_eq!(
        decode_stream(
            streams::NOTIFY_USER,
            "u1/departmentAgentData",
            json!([change])
        ),
        None
    );
    assert_eq!(
        decode_stream(
            streams::NOTIFY_LOGGED,
            "omnichannel.priority-changed",
            json!([{"id": long(256), "clientAction": true}])
        ),
        None
    );
    let Some(SessionEvent::Omnichannel(OmnichannelEvent::PriorityChanged { name, .. })) =
        decode_stream(
            streams::NOTIFY_LOGGED,
            "omnichannel.priority-changed",
            json!([{"id": "p1", "clientAction": true, "name": long(1000)}]),
        )
    else {
        panic!()
    };
    assert_eq!(name.unwrap().chars().count(), 300);
    let Some(SessionEvent::Omnichannel(OmnichannelEvent::CannedResponseRemoved { agents, .. })) =
        decode_stream(
            streams::CANNED_RESPONSES,
            "canned-responses",
            json!([{"type": "removed", "_id": "c1"}, {"agentsId": ["u1", long(256), "u2"]}]),
        )
    else {
        panic!()
    };
    assert_eq!(agents.unwrap(), ["u1", "u2"]);
    assert_eq!(
        decode_stream(
            streams::CANNED_RESPONSES,
            "canned-responses",
            json!([{"type": "removed", "_id": long(256)}]),
        ),
        None
    );
}

fn activity(username: &str, activities: Value, extras: Value) -> Option<SessionEvent> {
    decode_stream(
        streams::NOTIFY_ROOM,
        "r1/user-activity",
        json!([username, activities, extras]),
    )
}

#[test]
fn typing_name_over_300_chars_ignored() {
    assert_eq!(
        activity(&"я".repeat(301), json!(["user-typing"]), json!({})),
        None
    );
    assert_eq!(
        activity("bob", json!(["user-typing"]), json!({"tmid": long(256)})),
        None
    );
    let many = Value::Array(vec![json!("user-typing"); 10_000]);
    let Some(SessionEvent::UserActivity { activities, .. }) = activity("bob", many, json!({}))
    else {
        panic!()
    };
    assert_eq!(activities.len(), 8);
    let Some(SessionEvent::UserActivity { activities, .. }) =
        activity("bob", json!([long(65), "user-recording", 7]), json!({}))
    else {
        panic!()
    };
    assert_eq!(activities, ["user-recording"]);
    // The legacy `typing` event follows the same name bound.
    assert_eq!(
        decode_stream(streams::NOTIFY_ROOM, "r1/typing", json!([long(301), true])),
        None
    );
}

/// Real names (`UI_Use_Real_Name`) are kept exact up to 300 characters,
/// whatever their byte length.
#[test]
fn typing_cjk_real_name_200_chars_kept() {
    for name in ["漢".repeat(200), "я".repeat(300)] {
        let Some(SessionEvent::UserActivity { username, .. }) =
            activity(&name, json!(["user-typing"]), json!({}))
        else {
            panic!()
        };
        assert_eq!(username, name);
    }
}

fn bulk(payload: Value) -> Option<SessionEvent> {
    decode_stream(
        streams::NOTIFY_ROOM,
        "r1/deleteMessageBulk",
        json!([payload]),
    )
}

fn reset() -> Option<SessionEvent> {
    Some(SessionEvent::MessagesImported { rid: "r1".into() })
}

#[test]
fn bulk_delete_with_long_username_resets_room() {
    let p = json!({"rid": "r1", "ts": {}, "users": ["bob", long(256)]});
    assert_eq!(bulk(p), reset());
    let p = json!({"rid": "r1", "ts": {}, "users": [], "ids": ["m1", long(256)]});
    assert_eq!(bulk(p), reset());
}

#[test]
fn bulk_delete_over_10000_ids_resets_room() {
    let ids: Vec<String> = (0..=MAX_BULK_ENTRIES).map(|i| format!("{i:024}")).collect();
    let p = json!({"rid": "r1", "ts": {}, "users": [], "ids": ids});
    assert_eq!(bulk(p), reset());
    let users: Vec<String> = (0..=MAX_BULK_ENTRIES).map(|i| format!("u{i}")).collect();
    assert_eq!(
        bulk(json!({"rid": "r1", "ts": {}, "users": users})),
        reset()
    );
    // 10,000 entries are applied.
    let ids = &ids[..MAX_BULK_ENTRIES];
    let Some(SessionEvent::MessagesDeletedBulk(b)) =
        bulk(json!({"rid": "r1", "ts": {}, "users": [], "ids": ids}))
    else {
        panic!()
    };
    assert_eq!(b.ids.unwrap().len(), MAX_BULK_ENTRIES);
}

/// An empty `users` means "all users": a dropped entry must never shorten it.
#[test]
fn bulk_delete_never_shortens_users() {
    assert_eq!(bulk(json!({"rid": "r1", "ts": {}, "users": [7]})), reset());
    assert_eq!(
        bulk(json!({"rid": "r1", "ts": {}, "users": ["bob", null]})),
        reset()
    );
    let Some(SessionEvent::MessagesDeletedBulk(b)) = bulk(
        json!({"rid": "r1", "ts": {}, "users": ["bob"], "filesOnly": true,
            "replaceFileAttachmentsWith": {"type": "removed-file", "x": long(17 << 10)}}),
    ) else {
        panic!()
    };
    assert_eq!(b.users, ["bob"]);
    assert_eq!(b.files_only, Some(true));
    assert_eq!(b.replace_file_attachments_with, None);
    // A payload rid over its bound: the event's rid.
    let Some(SessionEvent::MessagesDeletedBulk(b)) =
        bulk(json!({"rid": long(300), "ts": {}, "users": []}))
    else {
        panic!()
    };
    assert_eq!(b.rid, "r1");
}

fn renamed(payload: Value) -> Option<SessionEvent> {
    decode_stream(
        streams::NOTIFY_LOGGED,
        "Users:NameChanged",
        json!([payload]),
    )
}

#[test]
fn name_changed_username_over_sets_flag() {
    assert_eq!(
        renamed(json!({"_id": "u1", "username": long(256), "name": long(301)})),
        Some(SessionEvent::UserNameChanged {
            uid: "u1".into(),
            username: None,
            name: Some(format!("{}…", long(299))),
            username_over: true,
            name_cut: true,
        })
    );
    assert_eq!(renamed(json!({"_id": long(256), "username": "bob"})), None);
}

fn deleted(payload: Value) -> Option<SessionEvent> {
    decode_stream(streams::NOTIFY_LOGGED, "Users:Deleted", json!([payload]))
}

#[test]
fn users_deleted_replacement_typed() {
    assert_eq!(
        deleted(json!({"userId": "u1", "messageErasureType": "Unlink",
            "replaceByUser": {"_id": "rocket.cat", "username": long(256), "alias": long(1000)}})),
        Some(SessionEvent::UserDeleted {
            uid: "u1".into(),
            message_erasure_type: Some("Unlink".into()),
            replace_by_user: Some(ReplaceBy {
                id: "rocket.cat".into(),
                username: None,
                alias: Some(format!("{}…", long(299))),
            }),
        })
    );
    assert_eq!(
        deleted(json!({"userId": "u1", "messageErasureType": "Unlink",
            "replaceByUser": {"_id": long(256), "username": "x"}})),
        None
    );
    assert_eq!(deleted(json!({"userId": long(256)})), None);
}

#[test]
fn force_logout_long_id_no_event() {
    assert_eq!(
        decode_stream(streams::NOTIFY_USER, "u1/force_logout", json!([long(256)])),
        None,
        "never `session_id: None`, which logs out every session"
    );
    assert_eq!(
        decode_stream(streams::NOTIFY_USER, "u1/force_logout", json!([long(255)])),
        Some(SessionEvent::ForceLogout {
            session_id: Some(long(255))
        })
    );
}

#[test]
fn single_ids_over_255_are_no_event() {
    let room = |event: &str, args: Value| decode_stream(streams::NOTIFY_ROOM, event, args);
    assert_eq!(
        room("r1/deleteMessage", json!([{"_id": long(4 << 20)}])),
        None
    );
    assert_eq!(
        room(
            "r1/messagesRead",
            json!([{"until": {"$date": 1}, "tmid": long(256)}])
        ),
        None
    );
    assert_eq!(room("r1/videoconf", json!([long(256)])), None);
    let user = |event: &str, args: Value| decode_stream(streams::NOTIFY_USER, event, args);
    assert_eq!(user("u1/e2ekeyRequest", json!([long(256), "k"])), None);
    assert_eq!(
        user("u1/e2ekeyRequest", json!(["r1", long((16 << 10) + 1)])),
        None
    );
    let logged = |event: &str, args: Value| decode_stream(streams::NOTIFY_LOGGED, event, args);
    assert_eq!(
        logged("user-status", json!([[long(256), "bob", 1, "", "Bob"]])),
        None
    );
    let Some(SessionEvent::UserStatus {
        username,
        status_text,
        ..
    }) = logged(
        "user-status",
        json!([["u1", long(256), 1, "é".repeat(400), "Bob"]]),
    )
    else {
        panic!()
    };
    assert_eq!(username, "");
    let text = status_text.unwrap();
    assert!(text.len() <= 512 && text.ends_with('…'), "{}", text.len());
    assert_eq!(
        logged("updateAvatar", json!([{"username": long(256)}])),
        None
    );
    assert_eq!(
        logged("updateAvatar", json!([{"rid": long(256), "etag": "e"}])),
        None
    );
    assert_eq!(
        logged(
            "updateAvatar",
            json!([{"username": "bob", "etag": long(256)}])
        ),
        Some(SessionEvent::AvatarUpdated {
            username: Some("bob".into()),
            rid: None,
            etag: None
        })
    );
    assert_eq!(
        logged("roles-change", json!([{"type": "added", "_id": long(256)}])),
        None
    );
    assert_eq!(
        logged(
            "roles-change",
            json!([{"type": "added", "_id": "bot", "u": {"_id": long(256)}}])
        ),
        None
    );
    assert_eq!(
        logged(
            "roles-change",
            json!([{"type": "added", "_id": "bot", "scope": long(256)}])
        ),
        None
    );
    let Some(SessionEvent::RolesChanged(r)) = logged(
        "roles-change",
        json!([{"type": "added", "_id": "bot", "u": {"_id": "u1", "username": long(256), "name": long(1 << 20)}}]),
    ) else {
        panic!()
    };
    let u = r.user.unwrap();
    assert_eq!((u.id.as_str(), u.username, u.name), ("u1", None, None));
}

#[test]
fn notification_sender_long_username_dropped() {
    let mut n = fixture("ddp/notification")["fields"]["args"][0].take();
    n["payload"]["sender"] = json!({"_id": "u1", "username": long(256), "name": long(1000)});
    n["payload"]["conferenceId"] = json!(long(256));
    n["payload"]["audioNotificationValue"] = json!(long(256));
    let Some(SessionEvent::Notification(d)) =
        decode_stream(streams::NOTIFY_USER, "u1/notification", json!([n.clone()]))
    else {
        panic!()
    };
    let sender = d.payload.sender.unwrap();
    assert_eq!(sender.username, None);
    assert_eq!(sender.name.unwrap().chars().count(), 300);
    assert_eq!(d.payload.conference_id, None);
    assert_eq!(d.payload.audio_notification_value, None);
    n["payload"]["sender"]["_id"] = json!(long(256));
    let Some(SessionEvent::Notification(d)) =
        decode_stream(streams::NOTIFY_USER, "u1/notification", json!([n]))
    else {
        panic!()
    };
    assert_eq!(d.payload.sender, None);
}

#[test]
fn ui_interaction_over_4mib_ignored() {
    let view = json!({"type": "modal.open", "triggerId": "t", "appId": "a",
        "view": {"id": "v", "blocks": [{"type": "section", "text": long(5 << 20)}]}});
    assert_eq!(
        decode_stream(streams::NOTIFY_USER, "u1/uiInteraction", json!([view])),
        Some(SessionEvent::UiInteraction(Box::new(
            ServerInteraction::Unknown(Value::Null)
        )))
    );
}

#[test]
fn stream_apps_over_1mib_keep_their_key() {
    let args = json!([["app/settingUpdated", [{"appId": "a", "setting": long(2 << 20)}]]]);
    assert_eq!(
        decode_stream(streams::APPS, "apps", args),
        Some(SessionEvent::Unknown {
            collection: streams::APPS.into(),
            event_name: "apps".into(),
            args: json!([["app/settingUpdated"]]),
        })
    );
    let small = json!([["app/added", ["a"]]]);
    assert_eq!(
        decode_stream(streams::APPS, "apps", small.clone()),
        Some(SessionEvent::Unknown {
            collection: streams::APPS.into(),
            event_name: "apps".into(),
            args: small,
        })
    );
}
