//! Event values under their bounds (design §3.2.6 and the events table of
//! §3.4): an id over its bound gives no event, a value over its byte bound
//! becomes `Null`, a record goes through its gate on the borrowed frame.
//! Megabyte inputs are generated here.
#![allow(clippy::unwrap_used)]

use rocketchat::bound::Marks;
use rocketchat::models::{Inquiry, Room};
use rocketchat::session::{
    ChangeKind, DataKind, DataMessage, DesktopNotification, MAX_BULK_ENTRIES, MAX_EVENT_NAME,
    OmnichannelEvent, ReplaceBy, SessionEvent, decode_event, decode_omnichannel, decode_stream,
    streams,
};
use rocketchat::uikit::ServerInteraction;
use serde::Deserialize;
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
    n["payload"]["sender"]["_id"] = json!(long(255));
    let Some(SessionEvent::Notification(d)) =
        decode_stream(streams::NOTIFY_USER, "u1/notification", json!([n.clone()]))
    else {
        panic!()
    };
    assert_eq!(d.payload.sender.unwrap().id, long(255));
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

/// A data message as the session's feed hands it over: the name is not
/// checked by [`decode_stream`] first, so [`decode_event`]'s own check is
/// what decides.
fn frame(collection: &str, event_name: &str, args: Value) -> DataMessage {
    let mut fields = serde_json::Map::new();
    fields.insert("eventName".into(), json!(event_name));
    fields.insert("args".into(), args);
    DataMessage {
        kind: DataKind::Changed,
        collection: collection.into(),
        id: "id".into(),
        fields: Some(fields),
        cleared: Vec::new(),
        before: None,
    }
}

/// An event name of [`MAX_EVENT_NAME`] (319) bytes decodes as before on
/// `stream-room-messages`, `stream-apps`, the inquiry queue (its key is the
/// name), `stream-notify-room` (an unmodelled `{rid}/…` event of a short room
/// id) and an unknown collection; one byte more gives no event, through
/// [`decode_event`], [`decode_stream`] and [`decode_omnichannel`].
#[test]
fn event_name_over_its_bound_gives_no_event() {
    assert_eq!(MAX_EVENT_NAME, 319);
    let message = json!([{"_id": "m1", "rid": "r1", "msg": "hi", "ts": {"$date": 1}}]);
    let inquiry = fixture("omnichannel/ddp/inquiry_changed_queued")["fields"]["args"].take();
    let apps = json!([["app/added", ["a"]]]);
    let cases: [(&str, &str, &Value); 5] = [
        (streams::ROOM_MESSAGES, "", &message),
        (streams::APPS, "", &apps),
        (streams::INQUIRY_QUEUE, "", &inquiry),
        (streams::NOTIFY_ROOM, "r1/x", &json!([{}])),
        ("stream-x", "", &json!([{}])),
    ];
    for (collection, prefix, args) in cases {
        let named = |len: usize| {
            if prefix.is_empty() {
                long(len)
            } else {
                format!("{prefix}{}", long(len - prefix.len()))
            }
        };
        let within = named(MAX_EVENT_NAME);
        let over = named(MAX_EVENT_NAME + 1);
        let ev = decode_event(&frame(collection, &within, (*args).clone()));
        match &ev {
            Some(SessionEvent::Message { message, .. }) => {
                assert_eq!(collection, streams::ROOM_MESSAGES);
                assert_eq!(message.id, "m1");
            }
            Some(SessionEvent::Omnichannel(OmnichannelEvent::InquiryQueue { key, .. })) => {
                assert_eq!(collection, streams::INQUIRY_QUEUE);
                assert_eq!(key, &within);
            }
            Some(SessionEvent::Unknown {
                collection: c,
                event_name,
                args: a,
            }) => {
                assert_eq!((c.as_str(), event_name), (collection, &within));
                assert_eq!(a, args);
            }
            other => panic!("{collection}: {other:?}"),
        }
        assert_eq!(
            decode_stream(collection, &within, (*args).clone()),
            ev,
            "{collection}"
        );
        assert_eq!(
            decode_event(&frame(collection, &over, (*args).clone())),
            None,
            "{collection}"
        );
        assert_eq!(
            decode_stream(collection, &over, (*args).clone()),
            None,
            "{collection}"
        );
    }
    let args = inquiry.as_array().unwrap();
    let Some(OmnichannelEvent::InquiryQueue { key, .. }) =
        decode_omnichannel(streams::INQUIRY_QUEUE, &long(MAX_EVENT_NAME), args)
    else {
        panic!("no inquiry event")
    };
    assert_eq!(key.len(), MAX_EVENT_NAME);
    assert_eq!(
        decode_omnichannel(streams::INQUIRY_QUEUE, &long(MAX_EVENT_NAME + 1), args),
        None
    );
}

/// Guard (green before and after the bound): every captured and synthetic
/// stream fixture still decodes to an event, and the longest names the
/// server passes decode with an id of 255 bytes: `{uid}/subscriptions-changed`
/// (the longest suffix, 21 bytes), `department/{id}` of the inquiry queue,
/// a room's `{rid}/messagesImported` and the bare `omnichannel.priority-changed`.
#[test]
fn ordinary_event_names_decode_as_before() {
    let mut seen = 0;
    for dir in ["ddp", "omnichannel/ddp"] {
        let path = format!("{}/tests/fixtures/{dir}", env!("CARGO_MANIFEST_DIR"));
        for entry in std::fs::read_dir(path).unwrap() {
            let path = entry.unwrap().path();
            let stem = path.file_stem().unwrap().to_str().unwrap().to_owned();
            let v = fixture(&format!("{dir}/{stem}"));
            let ev = decode_event(&frame(
                v["collection"].as_str().unwrap(),
                v["fields"]["eventName"].as_str().unwrap(),
                v["fields"]["args"].clone(),
            ));
            assert!(ev.is_some(), "{dir}/{stem}");
            seen += 1;
        }
    }
    assert!(seen >= 80, "{seen}");
    let id = long(255);
    let sub = fixture("ddp/subscriptions_changed_inserted")["fields"]["args"].take();
    let longest = format!("{id}/subscriptions-changed");
    assert_eq!(longest.len(), 255 + 22);
    assert!(matches!(
        decode_event(&frame(streams::NOTIFY_USER, &longest, sub)),
        Some(SessionEvent::SubscriptionChanged { .. })
    ));
    let inquiry = fixture("omnichannel/ddp/inquiry_changed_queued")["fields"]["args"].take();
    let department = format!("department/{id}");
    let Some(SessionEvent::Omnichannel(OmnichannelEvent::InquiryQueue { key, .. })) =
        decode_event(&frame(streams::INQUIRY_QUEUE, &department, inquiry))
    else {
        panic!("no inquiry event")
    };
    assert_eq!(key, department);
    assert_eq!(
        decode_event(&frame(
            streams::NOTIFY_ROOM,
            &format!("{id}/messagesImported"),
            json!([])
        )),
        Some(SessionEvent::MessagesImported { rid: id.clone() })
    );
    assert!(matches!(
        decode_event(&frame(
            streams::NOTIFY_LOGGED,
            "omnichannel.priority-changed",
            json!([{"id": "p1", "clientAction": true, "name": "High"}])
        )),
        Some(SessionEvent::Omnichannel(
            OmnichannelEvent::PriorityChanged { .. }
        ))
    ));
}

fn notify(n: &Value) -> Option<SessionEvent> {
    decode_stream(streams::NOTIFY_USER, "u1/notification", json!([n]))
}

/// A notification with every field the server sends, of ordinary sizes.
fn full_notification() -> Value {
    json!({
        "title": "#room", "text": "bob: hi", "icon": "/avatar/bob",
        "duration": 5, "requireInteraction": true,
        "actions": [{"action": "reply", "title": "Reply"}, {"action": "open"}],
        "payload": {
            "_id": "m1", "rid": "r1", "tmid": "t1",
            "sender": {"_id": "u2", "username": "bob", "name": "Bob"},
            "type": "p", "name": "room", "conferenceId": "c1",
            "message": {"msg": "hi", "t": "e2e",
                "content": {"algorithm": "rc.v1.aes-sha2", "ciphertext": "abc"}},
            "audioNotificationValue": "chime",
            "unknownKey": [1, 2]
        }
    })
}

/// Guard half: the notification fixtures and ordinary variants (every
/// field; a float duration; an unknown room type; a sender that is not a
/// user reference; a `null` content and sender; the structs as arrays of
/// their fields) decode equal to the derived [`DesktopNotification`] of the
/// same payload, and payloads the derive refuses (a wrong-typed field, a
/// `null` payload, an action that is not an action) are still `Unknown`.
/// Bound half: a payload id over 255 bytes in sequence form drops it; of
/// 100 actions the first 8 whose `action` is within 255 bytes are kept, an
/// action's title is cut as a label; an `icon` over 8 KiB is `None` (8 KiB
/// is kept); a message type over 255 bytes is cut to 64 characters and "…";
/// the text and `msg` are cut to 4 KiB.
#[test]
fn notification_bounds_hold_and_ordinary_ones_are_equal() {
    let derived = |n: &Value| DesktopNotification::deserialize(n);
    let mut ordinary = vec![
        fixture("ddp/notification")["fields"]["args"][0].take(),
        fixture("omnichannel/ddp/notification_livechat")["fields"]["args"][0].take(),
        fixture("omnichannel/ddp/synthetic_notification_queued_inquiry")["fields"]["args"][0]
            .take(),
        full_notification(),
    ];
    let mut n = full_notification();
    n["duration"] = json!(2.5);
    n["payload"]["type"] = json!("x");
    n["payload"]["sender"] = json!("bob");
    ordinary.push(n);
    let mut n = full_notification();
    n["payload"]["sender"] = json!({"_id": 5});
    n["payload"]["message"]["content"] = Value::Null;
    n["actions"] = Value::Null;
    ordinary.push(n);
    let mut n = full_notification();
    n["payload"]["sender"] = Value::Null;
    ordinary.push(n);
    // Sequence forms: the payload and its message as arrays of their fields,
    // then the whole notification.
    let mut n = full_notification();
    let p = n["payload"].clone();
    let m = &p["message"];
    n["payload"] = json!([
        p["_id"],
        p["rid"],
        p["tmid"],
        p["sender"],
        p["type"],
        p["name"],
        p["conferenceId"],
        [m["msg"], m["t"], m["content"]],
        p["audioNotificationValue"]
    ]);
    ordinary.push(n.clone());
    ordinary.push(json!([
        n["title"],
        n["text"],
        n["icon"],
        n["duration"],
        n["requireInteraction"],
        [["reply", "Reply"]],
        n["payload"]
    ]));
    for (i, n) in ordinary.iter().enumerate() {
        let today = derived(n).unwrap();
        assert_eq!(
            notify(n),
            Some(SessionEvent::Notification(Box::new(today))),
            "{i}"
        );
    }
    let mut refused = Vec::new();
    for (path, bad) in [
        ("/title", json!(5)),
        ("/duration", json!("x")),
        ("/actions", json!({})),
        ("/actions", json!([5])),
        ("/actions", json!([{"action": 5}])),
        ("/payload", Value::Null),
        ("/payload/message/msg", Value::Null),
        ("/payload/tmid", json!(1)),
        ("/payload/type", json!(1)),
    ] {
        let mut n = full_notification();
        *n.pointer_mut(path).unwrap() = bad;
        refused.push((path, n));
    }
    for (path, n) in refused {
        assert!(derived(&n).is_err(), "{path}");
        assert!(
            matches!(notify(&n), Some(SessionEvent::Unknown { .. })),
            "{path}"
        );
    }
    // A payload id over its bound drops the notification in sequence form too.
    for at in 0..3 {
        let mut n = full_notification();
        let mut p = json!(["m1", "r1", "t1"]);
        p[at] = json!(long(256));
        n["payload"] = p;
        assert_eq!(notify(&n), None, "{at}");
    }

    let mut n = full_notification();
    let mut actions: Vec<Value> = (0..100)
        .map(|i| json!({"action": format!("a{i}"), "title": format!("t{i}")}))
        .collect();
    actions[1] = json!({"action": long(256), "title": "skipped"});
    actions[2] = json!({"action": long(255), "title": long(1000)});
    n["actions"] = json!(actions);
    n["icon"] = json!(long(8 * 1024 + 1));
    n["text"] = json!(long(5000));
    n["payload"]["message"]["msg"] = json!(long(5000));
    n["payload"]["message"]["t"] = json!("é".repeat(128));
    let Some(SessionEvent::Notification(d)) = notify(&n) else {
        panic!("no notification")
    };
    let actions = d.actions.unwrap();
    let kept: Vec<&str> = actions.iter().map(|a| a.action.as_str()).collect();
    let mut expected = vec!["a0".to_owned(), long(255)];
    expected.extend((3..9).map(|i| format!("a{i}")));
    assert_eq!(kept, expected);
    assert_eq!(actions[1].title.chars().count(), 300);
    assert!(actions[1].title.ends_with('…'));
    assert_eq!(actions[7].title, "t8");
    assert_eq!(d.icon, None);
    assert_eq!((d.text.len(), d.payload.message.msg.len()), (4096, 4096));
    let t = d.payload.message.t.unwrap();
    assert_eq!(t, format!("{}…", "é".repeat(64)));
    n["icon"] = json!(long(8 * 1024));
    n["payload"]["message"]["t"] = json!("é".repeat(127));
    let Some(SessionEvent::Notification(d)) = notify(&n) else {
        panic!("no notification")
    };
    assert_eq!(d.icon.unwrap().len(), 8 * 1024);
    assert_eq!(d.payload.message.t.unwrap(), "é".repeat(127));
}

/// Resident memory now and its peak since the last reset, in bytes (Linux).
#[cfg(target_os = "linux")]
fn rss() -> (u64, u64) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let kb = |key: &str| {
        status
            .lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|v| v.split_whitespace().next())
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap()
            * 1024
    };
    (kb("VmRSS:"), kb("VmHWM:"))
}

/// Probe (ignored; run it under the memory cap in a release build): the
/// peak resident memory over 100 decodes of a notification frame with a
/// 15 MiB `text` and a 15 MiB encrypted `content`, over the resident memory
/// before them (the frame is built first and stays).
#[cfg(target_os = "linux")]
#[test]
#[ignore]
fn probe_notification_decode_memory() {
    let n = json!({
        "title": "t",
        "text": long(15 << 20),
        "payload": {"_id": "m1", "rid": "r1", "type": "d",
            "message": {"msg": "x", "t": "e2e",
                "content": {"algorithm": "rc.v1.aes-sha2", "ciphertext": long(15 << 20)}}},
    });
    let frame = frame(streams::NOTIFY_USER, "u1/notification", json!([n]));
    let frame_bytes = serde_json::to_string(&frame.fields).unwrap().len();
    // Resets the peak to the current resident memory.
    std::fs::write("/proc/self/clear_refs", "5").unwrap();
    let (base, _) = rss();
    let start = std::time::Instant::now();
    let mut kept = (0, false);
    for _ in 0..100 {
        let Some(SessionEvent::Notification(d)) = decode_event(&frame) else {
            panic!("no notification")
        };
        kept = (d.text.len(), d.payload.message.content.is_some());
    }
    let took = start.elapsed() / 100;
    let (_, peak) = rss();
    println!(
        "PROBE notification: frame {frame_bytes} B, base {base} B, peak {peak} B, \
         transient {} B, {took:?} a decode, (text bytes, content kept) {kept:?}",
        peak.saturating_sub(base)
    );
}
