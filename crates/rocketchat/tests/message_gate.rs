//! The `Message` gate on the real model (design §3.3, §3.12 items 3 to 9):
//! every path that builds a `Message` from JSON bounds it, a refused message
//! leaves its container, nested last messages are light.

#![allow(clippy::unwrap_used)]

use rocketchat::bound::{self, MAX_TEXT, Marks, MessageMarks};
use rocketchat::e2e::DecryptedMessage;
use rocketchat::models::admin::ModerationReport;
use rocketchat::models::{History, Inquiry, Message, Room, SearchResult};
use rocketchat::session::{DataKind, DataMessage, SessionEvent, decode_event};
use serde_json::{Value, json};

fn base() -> Value {
    json!({
        "_id": "m1", "rid": "r1", "msg": "hello",
        "ts": "2026-11-20T10:00:00.000Z",
        "u": {"_id": "u1", "username": "bob", "name": "Bob"},
        "_updatedAt": {"$date": 1_794_000_000_000_i64},
    })
}

fn with(mut v: Value, key: &str, x: Value) -> Value {
    v[key] = x;
    v
}

fn parse(v: Value) -> Option<Message> {
    serde_json::from_value::<Message>(v).ok()
}

/// 3: own and placing ids at 255 bytes are kept, at 256 refused.
#[test]
fn own_and_placing_ids_are_exact_or_refused() {
    for key in ["_id", "rid", "tmid"] {
        assert!(
            parse(with(base(), key, json!("i".repeat(255)))).is_some(),
            "{key}"
        );
        assert!(
            parse(with(base(), key, json!("i".repeat(256)))).is_none(),
            "{key}"
        );
    }
    // Not a string.
    assert!(parse(with(base(), "tmid", json!(5))).is_none());
}

/// 3: an over-long author id empties it and keeps the message; an over-long
/// type is cut and stays a system message.
#[test]
fn author_and_type_edges() {
    let mut v = base();
    v["u"]["_id"] = json!("u".repeat(256));
    let m = parse(v).unwrap();
    assert_eq!(m.u.id, "");
    assert_eq!(m.u.username.as_deref(), Some("bob"));
    let m = parse(with(base(), "t", json!("t".repeat(256)))).unwrap();
    let t = m.t.clone().unwrap();
    assert_eq!(t.chars().count(), 65);
    assert!(t.ends_with('…'));
    assert!(m.is_system());
    let m = parse(with(base(), "drid", json!("d".repeat(256)))).unwrap();
    assert_eq!(m.drid, None);
}

/// 5: `msg` past 1 MiB is cut at a char boundary and loses its `md`.
#[test]
fn text_is_cut_at_a_char_boundary() {
    let text = format!("{}é tail", "a".repeat(MAX_TEXT - 1));
    let md = json!([{"type": "PARAGRAPH", "value": [{"type": "PLAIN_TEXT", "value": "x"}]}]);
    let v = with(with(base(), "msg", json!(text)), "md", md);
    let m = parse(v).unwrap();
    assert_eq!(m.msg.len(), MAX_TEXT - 1);
    assert!(text.starts_with(&m.msg));
    assert!(m.md.is_none());
    assert_eq!(m.bounded.text_cut, Some(text.len() as u64));
    // The marks reach the cache and come back from it.
    let row = serde_json::to_value(&m).unwrap();
    assert_eq!(row[bound::MARKS_KEY]["textCut"], json!(text.len()));
    let back: Message = bound::from_cache(row, &bound::MESSAGE).unwrap();
    assert_eq!(back, m);
}

/// 6: `content` past 1 MiB is removed (the stub).
#[test]
fn oversized_content_is_removed() {
    let v = with(
        with(base(), "t", json!("e2e")),
        "content",
        json!({"algorithm": "rc.v2.aes-sha2", "ciphertext": "c".repeat(MAX_TEXT + 1)}),
    );
    let m = parse(v).unwrap();
    assert!(m.content.is_none());
    assert!(m.is_encrypted());
    assert!(m.bounded.encrypted_too_large);
}

/// 7: membership lists keep their tail.
#[test]
fn membership_lists_keep_their_tail() {
    let replies: Vec<String> = (0..30_000).map(|i| format!("u{i}")).collect();
    let m = parse(with(base(), "replies", json!(replies))).unwrap();
    let kept = m.replies.unwrap();
    assert_eq!(kept.len(), 20_000);
    assert_eq!(kept.last().unwrap(), "u29999");
    assert_eq!(kept[0], "u10000");
    assert_eq!(m.bounded.replies_total, Some(30_000));
    // A reaction keeps the last 10,000 usernames with `names` in step and
    // its total; 300 keys keep 256.
    let users: Vec<String> = (0..20_000).map(|i| format!("u{i}")).collect();
    let names: Vec<String> = (0..20_000).map(|i| format!("N{i}")).collect();
    let v = with(
        base(),
        "reactions",
        json!({":x:": {"usernames": users, "names": names}}),
    );
    let m = parse(v).unwrap();
    let r = &m.reactions.as_ref().unwrap()[":x:"];
    assert_eq!(r.usernames.len(), 10_000);
    assert_eq!(r.usernames[0], "u10000");
    assert_eq!(r.names.as_ref().unwrap()[0], "N10000");
    assert_eq!(m.bounded.reaction_totals.get(":x:"), Some(&20_000));
    let keys: serde_json::Map<String, Value> = (0..300)
        .map(|i| (format!(":k{i:03}:"), json!({"usernames": ["a"]})))
        .collect();
    let m = parse(with(base(), "reactions", Value::Object(keys))).unwrap();
    assert_eq!(m.reactions.unwrap().len(), 256);
    assert_eq!(m.bounded.more_reactions, 44);
}

/// 11: a megabyte of unknown keys is gone and changes nothing kept.
#[test]
fn unknown_keys_are_removed() {
    let mut v = base();
    for i in 0..256 {
        v[format!("junk{i}")] = json!("j".repeat(4096));
    }
    let m = parse(v.clone()).unwrap();
    let back = serde_json::to_value(&m).unwrap();
    assert!(back.get("junk0").is_none());
    let plain = parse(base()).unwrap();
    assert_eq!(plain.msg, m.msg);
    // They do not count toward the weight either.
    assert_eq!(m.weight, plain.weight);
    assert!(m.weight > 0);
    assert_eq!(m, plain);
}

/// 8: a forged `_rustketBounded` from the network is removed at every
/// level; only the cache reads stored marks, and a stored mark adds notes
/// without hiding anything.
#[test]
fn marks_never_come_from_the_network() {
    let forged = json!({"textCut": 99, "partHidden": true, "encryptedTooLarge": true,
        "moreAttachments": 3, "payloadPruned": true});
    let mut v = with(base(), bound::MARKS_KEY, forged.clone());
    v["t"] = json!("e2e");
    v["content"] = json!({"algorithm": "rc.v2.aes-sha2", "ciphertext": "abc"});
    v["attachments"] = json!([{"title": "a", bound::MARKS_KEY: forged.clone(),
        "attachments": [{"title": "b", bound::MARKS_KEY: forged.clone()}]}]);
    for m in [
        parse(v.clone()).unwrap(),
        bound::from_value::<Message>(v.clone(), &bound::MESSAGE).unwrap(),
        bound::from_ref::<Message>(&v, &bound::MESSAGE).unwrap(),
    ] {
        assert!(m.bounded.is_empty(), "{:?}", m.bounded);
        assert!(
            !serde_json::to_string(&m)
                .unwrap()
                .contains(bound::MARKS_KEY)
        );
    }
    // The same marks from the cache: notes only, the content stays.
    let m: Message = bound::from_cache(v.clone(), &bound::MESSAGE).unwrap();
    assert!(m.bounded.part_hidden && m.bounded.encrypted_too_large && m.bounded.payload_pruned);
    assert_eq!(m.bounded.text_cut, Some(99));
    assert_eq!(m.msg, "hello");
    assert!(m.content.is_some(), "a stored mark never removes content");
    let att = &m.attachments.as_ref().unwrap()[0];
    assert_eq!(att.title.as_deref(), Some("a"));
    assert_eq!(
        att.attachments.as_ref().unwrap()[0].title.as_deref(),
        Some("b")
    );
    // Nested in a room's last message, from the network.
    let room: Room = serde_json::from_value(json!({
        "_id": "r1", "t": "c", "lastMessage": with(base(), bound::MARKS_KEY, forged),
    }))
    .unwrap();
    assert!(room.last_message.unwrap().bounded.is_empty());
}

/// Every message of the crate's fixtures: the gated model equals today's
/// derived one with empty marks (decision 8; the synthetic deep tree with
/// `md_dropped` only), its cache row is today's JSON byte for byte apart
/// from that mark (decision 7), the copying path equals the in-place one and
/// the cache round trip gives the same model.
#[test]
fn fixtures_are_unchanged_by_the_gate() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut dirs = vec![dir];
    let mut seen = 0;
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                dirs.push(p);
                continue;
            }
            if p.extension().is_none_or(|x| x != "json") {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(&std::fs::read_to_string(&p).unwrap()) else {
                continue;
            };
            let mut stack = vec![&v];
            while let Some(x) = stack.pop() {
                match x {
                    Value::Array(a) => stack.extend(a),
                    Value::Object(o) => {
                        let is_message = o.get("_id").is_some_and(Value::is_string)
                            && o.get("rid").is_some_and(Value::is_string)
                            && o.contains_key("msg");
                        if is_message {
                            seen += 1;
                            same_as_today(x, &p.display().to_string());
                        }
                        stack.extend(o.values());
                    }
                    _ => {}
                }
            }
        }
    }
    assert!(seen > 100, "{seen}");
}

fn same_as_today(v: &Value, at: &str) {
    // Today's model: the derived code without the gate.
    let today = Message::deserialize(v.clone()).unwrap();
    let gated: Message = serde_json::from_value(v.clone()).unwrap();
    // The synthetic deep tree is over the depth `md::normalize` takes: it is
    // dropped as today, and noted.
    let deep = at.ends_with("synthetic_my_messages_deep_md.json");
    let expected = MessageMarks {
        md_dropped: deep,
        ..MessageMarks::default()
    };
    assert!(gated.bounded == expected, "{at}: {:?}", gated.bounded);
    assert!(gated.weight > 0, "{at}");
    let unmarked = Message {
        bounded: MessageMarks::default(),
        ..gated.clone()
    };
    // `PartialEq` leaves `weight` out (today's model has none).
    assert_eq!(unmarked, today, "{at}");
    assert_eq!(
        serde_json::to_string(&unmarked).unwrap(),
        serde_json::to_string(&today).unwrap(),
        "{at}"
    );
    let by_ref = bound::from_ref::<Message>(v, &bound::MESSAGE).unwrap();
    let by_value = bound::from_value::<Message>(v.clone(), &bound::MESSAGE).unwrap();
    assert_eq!(by_ref, by_value, "{at}");
    assert_eq!(by_ref.weight, by_value.weight, "{at}");
    assert_eq!(by_value, gated, "{at}");
    let back: Message =
        bound::from_cache(serde_json::to_value(&gated).unwrap(), &bound::MESSAGE).unwrap();
    assert_eq!(back, gated, "{at}");
    // The weight is recomputed from the stored JSON: the same, except where
    // the cache stores a DDP `{"$date": …}` as an ISO string (lighter).
    assert!(back.weight <= gated.weight && back.weight > 0, "{at}");
}

/// A nested refused message leaves its list or is `None`; it never fails
/// its container.
#[test]
fn a_refused_nested_message_leaves_its_container() {
    let long = "x".repeat(300);
    let ok = base();
    let refused = with(base(), "_id", json!(long));
    let r: SearchResult = serde_json::from_value(json!({
        "message": {"docs": [ok, refused, with(base(), "_id", json!("m2"))]}
    }))
    .unwrap();
    let docs = r.message.unwrap().docs;
    let ids: Vec<&str> = docs.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["m1", "m2"]);

    let report: ModerationReport = serde_json::from_value(json!({
        "_id": "rep1", "message": with(base(), "rid", json!(long)),
    }))
    .unwrap();
    assert_eq!(report.id, "rep1");
    assert!(report.message.is_none());

    let h: History = serde_json::from_value(json!({
        "messages": [base(), with(base(), "tmid", json!(long))],
    }))
    .unwrap();
    assert_eq!(h.messages.len(), 1);
    assert_eq!((h.raw_len, h.refused, h.dropped), (2, 1, 0));
}

/// The last message of a room and of an inquiry is light (`LAST_MESSAGE`);
/// a refused one is `None`.
#[test]
fn last_messages_are_light() {
    let long_text = "w".repeat(10_000);
    let room: Room = serde_json::from_value(json!({
        "_id": "r1", "t": "c", "name": "general",
        "lastMessage": with(base(), "msg", json!(long_text)),
    }))
    .unwrap();
    let lm = room.last_message.clone().unwrap();
    assert_eq!(lm.msg.len(), 4 * 1024);
    assert_eq!(lm.bounded.text_cut, Some(10_000));
    // Its marks are in the room's cache row, under its own key.
    let row = serde_json::to_value(&room).unwrap();
    assert_eq!(
        row["lastMessage"][bound::MARKS_KEY]["textCut"],
        json!(10_000)
    );
    let room: Room = serde_json::from_value(json!({
        "_id": "r1", "t": "c", "name": "general",
        "lastMessage": with(base(), "_id", json!("i".repeat(256))),
    }))
    .unwrap();
    assert_eq!(room.id, "r1");
    assert!(room.last_message.is_none());

    let inq: Inquiry = serde_json::from_value(json!({
        "_id": "q1", "rid": "r1", "name": "visitor", "status": "queued", "t": "l",
        "lastMessage": with(base(), "msg", json!(long_text)),
    }))
    .unwrap();
    assert_eq!(inq.last_message.unwrap().msg.len(), 4 * 1024);
    let inq: Inquiry = serde_json::from_value(json!({
        "_id": "q1", "rid": "r1", "name": "visitor", "status": "queued", "t": "l",
        "lastMessage": with(base(), "rid", json!(5)),
    }))
    .unwrap();
    assert!(inq.last_message.is_none());
}

/// 6: the decrypted payload is bounded by `PLAINTEXT`.
#[test]
fn decrypted_payloads_are_bounded() {
    let atts: Vec<Value> = (0..100_000)
        .map(|i| json!({"title": format!("a{i}")}))
        .collect();
    let v = json!({"msg": "hi", "attachments": atts});
    let d = DecryptedMessage::from_value(&v).unwrap();
    assert_eq!(d, DecryptedMessage::from_owned(v).unwrap());
    assert!(d.bounded.payload_pruned);
    assert_eq!(d.attachments.unwrap().len(), 128);
    let d = DecryptedMessage::from_value(&json!({"msg": "é".repeat(MAX_TEXT)})).unwrap();
    assert!(d.bounded.payload_pruned);
    assert!(d.msg.unwrap().len() <= MAX_TEXT);
    // An ordinary plaintext, with the keys other clients put in it, is not
    // marked.
    let d = DecryptedMessage::from_value(&json!({
        "_id": "m1", "text": "hi", "userId": "u1", "ts": 1, "msg": "hi",
        "attachments": [{"title": "a", "image_url": "/file-upload/x"}],
    }))
    .unwrap();
    assert_eq!(d.bounded, MessageMarks::default());
    assert_eq!(d.msg.as_deref(), Some("hi"));
    // How it reaches the message it is merged into.
    let mut m = parse(base()).unwrap();
    m.bounded.merge(
        &DecryptedMessage::from_value(&json!({"msg": "é".repeat(MAX_TEXT)}))
            .unwrap()
            .bounded,
    );
    assert!(m.bounded.payload_pruned);
}

fn stream(collection: &str, event: &str, args: Value) -> DataMessage {
    DataMessage {
        kind: DataKind::Changed,
        collection: collection.into(),
        id: "id".into(),
        fields: json!({"eventName": event, "args": args})
            .as_object()
            .cloned(),
        cleared: Vec::new(),
        before: None,
    }
}

/// A refused message on the live streams gives no event.
#[test]
fn a_refused_streamed_message_gives_no_message_event() {
    let refused = with(base(), "_id", json!("i".repeat(300)));
    let ev = decode_event(&stream(
        "stream-room-messages",
        "__my_messages__",
        json!([refused.clone(), {"roomParticipant": true}]),
    ));
    assert!(ev.is_none());
    let ev = decode_event(&stream(
        "stream-notify-user",
        "u1/message",
        json!([refused]),
    ));
    assert!(ev.is_none());
    // An invalid one is `Unknown`, as before.
    let ev = decode_event(&stream(
        "stream-room-messages",
        "__my_messages__",
        json!([with(base(), "alias", json!(5))]),
    ));
    assert!(matches!(ev, Some(SessionEvent::Unknown { .. })));
    // A bounded one arrives cut.
    let ev = decode_event(&stream(
        "stream-room-messages",
        "__my_messages__",
        json!([with(base(), "msg", json!("a".repeat(MAX_TEXT + 10)))]),
    ));
    let Some(SessionEvent::Message { message, .. }) = ev else {
        panic!("no message event");
    };
    assert_eq!(message.msg.len(), MAX_TEXT);
    assert_eq!(message.bounded.text_cut, Some(MAX_TEXT as u64 + 10));
}

/// The notification event under its bounds (design §3.4).
#[test]
fn notifications_are_bounded() {
    let n = |payload: Value, title: &str, text: &str| {
        stream(
            "stream-notify-user",
            "u1/notification",
            json!([{"title": title, "text": text, "payload": payload}]),
        )
    };
    let payload = json!({
        "_id": "m1", "rid": "r1", "name": "n".repeat(1000),
        "message": {"msg": "m".repeat(10_000), "content": {"ciphertext": "c".repeat(70_000)}},
    });
    let ev = decode_event(&n(payload, &"T".repeat(1000), &"x".repeat(10_000)));
    let Some(SessionEvent::Notification(d)) = ev else {
        panic!("no notification");
    };
    assert_eq!(d.title.chars().count(), 300);
    assert!(d.text.len() <= 4 * 1024);
    assert_eq!(
        d.payload.name.as_deref().map(|s| s.chars().count()),
        Some(300)
    );
    assert!(d.payload.message.msg.len() <= 4 * 1024);
    assert!(d.payload.message.content.is_none());
    for key in ["_id", "rid", "tmid"] {
        let mut p = json!({"_id": "m1", "rid": "r1", "message": {"msg": "hi"}});
        p[key] = json!("i".repeat(256));
        assert!(decode_event(&n(p, "t", "x")).is_none(), "{key}");
    }
}
