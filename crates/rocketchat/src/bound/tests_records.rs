//! Tests of the profiles besides `MESSAGE`: `LAST_MESSAGE`, `PLAINTEXT`,
//! `OUTBOX`, `ROOM`, `SUBSCRIPTION`, `USER`.
#![allow(clippy::unwrap_used)]

use std::fmt;

use serde::de::{self, DeserializeOwned, Visitor};
use serde_json::{Value, json};

use super::walk::{MAX_ATTACHMENTS, MAX_ATTACHMENTS_PER_LEVEL, PREVIEW_SOURCE_CHARS};
use super::*;
use crate::e2e::DecryptedMessage;
use crate::models::admin::{
    AdminRoom, AdminUser, AdminUserRoom, ModerationReport, ReportRoom, ReportUser, ReportedMessage,
    ReportedMessagesRow, UserInRole, UserReportsRow,
};
use crate::models::{
    Contact, ContactChannel, ContactVisitor, Email, Enabled, FileInfo, Inquiry, JoinableCall,
    MemberSubscription, Mention, Message, MessageAttachment, OldRoomKey, ReadReceipt, ResponseBy,
    Room, RoomParent, RoomSummary, SelectedAgent, Subscription, TeamAutocompleteItem, TeamMember,
    TeamMemberUser, User, UserRef, UserServices, UserSettings, UserSummary, VideoConfCapabilities,
    VideoConfMessages, VideoConfUser, VideoConference, VisitorRef, WaitingUser,
};
use crate::models::{
    LastChat, LivechatAgent, OmnichannelSource, Team, Visitor as LivechatVisitor, VisitorEmail,
    VisitorPhone,
};

/// A model as the gate will hand it its walked value.
trait Model: Sized + PartialEq + fmt::Debug {
    fn parse(v: &Value) -> Option<Self>;
}

macro_rules! serde_models {
    ($($t:ty),*) => {$(
        impl Model for $t {
            fn parse(v: &Value) -> Option<Self> {
                serde_json::from_value(v.clone()).ok()
            }
        }
    )*};
}
serde_models!(Message);

/// Today's model: the derived code (`remote = "Self"` keeps it inherent),
/// without the gate its `Deserialize` is.
macro_rules! derived_models {
    ($($t:ty),*) => {$(
        impl Model for $t {
            fn parse(v: &Value) -> Option<Self> {
                <$t>::deserialize(v.clone()).ok()
            }
        }
    )*};
}
derived_models!(Room, Subscription, User, Inquiry);

/// `DecryptedMessage` reads its plaintext by hand.
#[derive(Debug, PartialEq)]
struct Plain(DecryptedMessage);

impl Model for Plain {
    fn parse(v: &Value) -> Option<Self> {
        DecryptedMessage::from_value(v).ok().map(Plain)
    }
}

/// A test model: today's model with the marks and weight next to it.
#[derive(Debug, PartialEq)]
struct Gated<T, M> {
    m: T,
    marks: M,
    weight: u32,
}

impl<T: Model, M: Marks> Bounded for Gated<T, M> {
    type Marks = M;
    fn from_walked(v: Value, marks: M, weight: u32) -> serde_json::Result<Self> {
        T::parse(&v)
            .map(|m| Self { m, marks, weight })
            .ok_or_else(|| de::Error::custom("invalid record"))
    }
}

/// The walk of `v` under `p`, after checking that in place equals copying,
/// that walking again changes nothing and adds no marks, that the weight is
/// the same on every path, that the cache round trip gives the same record
/// and marks, and that the network paths read no stored marks.
fn check<T: Model, M: Marks>(v: &Value, p: &Profile) -> (Value, M, u32) {
    let (copied, wr) = walk_ref::<M>(v, p).unwrap();
    let mut own = v.clone();
    let wo = walk::<M>(&mut own, p).unwrap();
    assert!(copied == own, "{}: in place differs from copying", p.name);
    assert_eq!(wr, wo);
    assert_eq!(weigh(v, p).unwrap(), wr.weight);
    assert_eq!(weight_of(&copied, p), wr.weight);
    let (again, w2) = walk_ref::<M>(&copied, p).unwrap();
    assert!(
        again == copied,
        "{}: a second walk changed the value",
        p.name
    );
    assert_eq!(w2.weight, wr.weight);
    let mut merged = wr.marks.clone();
    merged.merge(&w2.marks);
    assert_eq!(merged, wr.marks, "{}: a second walk added marks", p.name);
    let mut cached = copied.clone();
    store_marks(&mut cached, &wr.marks);
    let net_v = from_value::<Gated<T, M>>(cached.clone(), p);
    let net_r = from_ref::<Gated<T, M>>(&cached, p);
    match (T::parse(&copied), from_cache::<Gated<T, M>>(cached, p)) {
        (Some(m), Ok(back)) => {
            assert!(back.m == m, "{}: the cache read-back differs", p.name);
            assert_eq!(back.marks, wr.marks);
            assert_eq!(back.weight, wr.weight);
            let (a, b) = (net_v.unwrap(), net_r.unwrap());
            assert!(a.m == m && b.m == m);
            assert!(a.marks.is_empty() && b.marks.is_empty());
        }
        (None, Err(GateError::Invalid(_))) => {}
        (m, c) => panic!("{}: parse {} vs cache {:?}", p.name, m.is_some(), c.err()),
    }
    (copied, wr.marks, wr.weight)
}

fn room(v: &Value) -> (Value, RoomMarks, u32) {
    check::<Room, RoomMarks>(v, &ROOM)
}

fn sub(v: &Value) -> (Value, SubscriptionMarks, u32) {
    check::<Subscription, SubscriptionMarks>(v, &SUBSCRIPTION)
}

fn user(v: &Value) -> (Value, UserMarks, u32) {
    check::<User, UserMarks>(v, &USER)
}

fn light(v: &Value) -> (Value, MessageMarks, u32) {
    check::<Message, MessageMarks>(v, &LAST_MESSAGE)
}

fn plaintext(v: &Value) -> (Value, MessageMarks, u32) {
    check::<Plain, MessageMarks>(v, &PLAINTEXT)
}

fn with(mut v: Value, key: &str, x: Value) -> Value {
    v[key] = x;
    v
}

fn base_room() -> Value {
    json!({
        "_id": "r1", "t": "c", "name": "general", "fname": "General",
        "usersCount": 3, "ts": "2026-11-20T10:00:00.000Z",
        "_updatedAt": {"$date": 1_794_000_000_000_i64},
        "u": {"_id": "u1", "username": "bob"},
    })
}

fn base_sub() -> Value {
    json!({
        "_id": "s1", "rid": "r1", "name": "general", "fname": "General", "t": "c",
        "u": {"_id": "u1", "username": "bob"}, "open": true, "alert": false, "f": false,
        "unread": 0, "ts": "2026-11-20T10:00:00.000Z",
    })
}

fn base_user() -> Value {
    json!({
        "_id": "u1", "username": "bob", "name": "Bob", "status": "online",
        "roles": ["user"], "emails": [{"address": "bob@example.org", "verified": true}],
    })
}

fn base_msg() -> Value {
    json!({
        "_id": "m1", "rid": "r1", "msg": "hello",
        "ts": "2026-11-20T10:00:00.000Z",
        "u": {"_id": "u1", "username": "bob", "name": "Bob"},
        "_updatedAt": {"$date": 1_794_000_000_000_i64},
    })
}

fn plain(s: &str) -> Value {
    json!({"type": "PLAIN_TEXT", "value": s})
}

fn keys(v: &Value) -> Vec<&str> {
    v.as_object()
        .map(|o| o.keys().map(String::as_str).collect())
        .unwrap_or_default()
}

/// The first `n` characters of `s` with whitespace runs as one space.
fn collapsed(s: &str, n: usize) -> String {
    let words = s
        .split_whitespace()
        .enumerate()
        .flat_map(|(i, w)| (i > 0).then_some(' ').into_iter().chain(w.chars()));
    let t: String = words.take(n).collect();
    t.trim_end().to_owned()
}

/// 10: the light last message keeps exactly what its readers use.
#[test]
fn light_last_message_shape() {
    let words = "lorem  ipsum\n\tdolor ".repeat(60);
    let mut v = base_msg();
    v["msg"] = json!("word ".repeat(3_000));
    v["md"] = json!([
        {"type": "PARAGRAPH", "value": [{"type": "BOLD", "value": [plain("Hello")]}, plain("  world")]},
        {"type": "PARAGRAPH", "value": [plain(&words)]},
    ]);
    let atts: Vec<Value> = (0..3)
        .map(|i| {
            json!({"title": format!("t{i}"), "text": "x".repeat(5_000), "description": "d",
                "image_url": "/i.png", "color": "good", "author_name": "a", "fields": [],
                "attachments": [{"title": "nested"}]})
        })
        .collect();
    v["attachments"] = json!(atts);
    let mentions: Vec<Value> = (0..2_000)
        .map(|i| json!({"_id": format!("u{i}"), "username": format!("user{i}"), "name": "N", "type": "user"}))
        .collect();
    v["mentions"] = json!(mentions);
    v["files"] = json!([{"_id": "f1", "name": "a.png", "type": "image/png", "size": 5},
        {"_id": "f2", "name": "b.png"}]);
    v["file"] =
        json!({"_id": "f1", "name": "a.png", "type": "image/png", "size": 5, "typeGroup": "image"});
    v["reactions"] = json!({":a:": {"usernames": ["x"]}});
    v["urls"] = json!([{"url": "https://e.org"}]);
    v["channels"] = json!([{"_id": "c1"}]);
    v["replies"] = json!(["x"]);
    v["blocks"] = json!([{"type": "section"}]);
    for (k, x) in [
        ("tmid", json!("p1")),
        ("tshow", json!(true)),
        ("tcount", json!(5)),
        ("drid", json!("d1")),
        ("alias", json!("Al")),
        ("e2e", json!("pending")),
        ("token", json!("tok")),
        ("unread", json!(true)),
        ("t", json!("discussion-created")),
        ("editedBy", json!({"_id": "e"})),
        ("pinned", json!(true)),
        ("emoji", json!(":x:")),
        ("customFields", json!({"a": 1})),
    ] {
        v[k] = x;
    }
    v["content"] = json!({"algorithm": "rc.v2.aes-sha2", "ciphertext": "c"});
    let (out, marks, weight) = light(&v);
    let mut got = keys(&out);
    got.sort_unstable();
    assert_eq!(
        got,
        [
            "_id",
            "_updatedAt",
            "alias",
            "attachments",
            "content",
            "e2e",
            "file",
            "files",
            "md",
            "mentions",
            "msg",
            "rid",
            "t",
            "tmid",
            "token",
            "ts",
            "tshow",
            "u",
            "unread"
        ]
    );
    assert!(weight as usize <= LAST_MESSAGE.budget, "{weight}");
    // `msg`: its first 4 KiB, the original length in the marks.
    assert_eq!(out["msg"].as_str().unwrap().len(), 4 * 1024);
    assert_eq!(marks.text_cut, Some(15_000));
    // 2,000 mentions past the light count of 1,024.
    assert!(marks.mentions_cut);
    let mut only = marks.clone();
    only.text_cut = None;
    only.mentions_cut = false;
    assert!(only.is_empty(), "{marks:?}");
    // `md`: one paragraph of one plain text, the first 512 collapsed characters.
    let full: Message = serde_json::from_value(v.clone()).unwrap();
    let expected = collapsed(&full.plain_text(), LIGHT_MD_CHARS);
    assert!(expected.starts_with("Hello world lorem ipsum dolor lorem"));
    assert_eq!(expected.chars().count(), LIGHT_MD_CHARS);
    assert_eq!(
        out["md"],
        json!([{"type": "PARAGRAPH", "value": [plain(&expected)]}])
    );
    let m: Message = serde_json::from_value(out.clone()).unwrap();
    assert_eq!(m.plain_text(), expected);
    // One attachment, not nested, its texts within 4 KiB.
    let atts = out["attachments"].as_array().unwrap();
    assert_eq!(atts.len(), 1);
    let mut ak = keys(&atts[0]);
    ak.sort_unstable();
    assert_eq!(ak, ["description", "image_url", "text", "title"]);
    assert_eq!(atts[0]["text"].as_str().unwrap().len(), 4 * 1024);
    // Mentions: the head, `_id` and `username` only, within 1,024.
    let ms = out["mentions"].as_array().unwrap();
    assert_eq!(ms.len(), 1024);
    assert!(ms.iter().all(|m| keys(m) == ["_id", "username"]));
    assert_eq!(ms[0]["_id"], "u0");
    // Files: the first, id, name and type.
    assert_eq!(out["files"].as_array().unwrap().len(), 1);
    assert_eq!(keys(&out["file"]), ["_id", "name", "type"]);
    assert_eq!(m.unread, Some(true));
    assert_eq!(m.u.username.as_deref(), Some("bob"));
    // Without a cut, nothing is marked.
    let (out, marks, _) = light(&with(
        base_msg(),
        "md",
        json!([{"type": "PARAGRAPH", "value": [plain("hi")]}]),
    ));
    assert!(marks.is_empty());
    assert_eq!(out["msg"], "hello");
}

/// The light `md` holds the same text the full message shows first.
#[test]
fn light_md_is_the_plain_text_of_the_full_tree() {
    let trees = [
        json!([]),
        json!([{"type": "LINE_BREAK"}]),
        json!([{"type": "PARAGRAPH", "value": [plain("   ")]}]),
        json!([{"type": "QUOTE", "value": [{"type": "PARAGRAPH", "value": [plain("q")]}]},
            {"type": "CODE", "value": [{"type": "CODE_LINE", "value": plain("let  x")}]}]),
        json!([{"type": "PARAGRAPH", "value": [{"type": "LINK", "value": {
            "src": plain(&format!("https://{}", "a".repeat(9_000))), "label": [plain("label")]}}]}]),
        json!([{"type": "PARAGRAPH", "value": [plain(&format!("{}tail", " ".repeat(9_000)))]}]),
        json!([{"type": "PARAGRAPH", "value": [plain(&"é".repeat(600))]}]),
    ];
    for md in trees {
        let v = with(base_msg(), "md", md.clone());
        let (out, marks, _) = light(&v);
        assert!(marks.is_empty());
        let full: Message = serde_json::from_value(v).unwrap();
        let lm: Message = serde_json::from_value(out.clone()).unwrap();
        if md.as_array().unwrap().is_empty() {
            assert_eq!(out["md"], json!([]));
            assert_eq!(lm.plain_text(), "hello");
            continue;
        }
        let source = full.plain_text_prefix(PREVIEW_SOURCE_CHARS);
        assert_eq!(lm.plain_text(), collapsed(&source, LIGHT_MD_CHARS), "{md}");
    }
    // A tree over the md limits is absent, as in the full message.
    let wide: Vec<Value> = (0..30_000).map(|_| plain("x")).collect();
    let v = with(
        base_msg(),
        "md",
        json!([{"type": "PARAGRAPH", "value": wide}]),
    );
    let (out, ..) = light(&v);
    assert!(out.get("md").is_none());
    let (full, ..) = check::<Message, MessageMarks>(&v, &MESSAGE);
    assert!(full.get("md").is_none());
}

/// `content` up to 64 KiB in the light message; past it absent, marked.
#[test]
fn light_content_bound() {
    let content = |n: usize| json!({"algorithm": "rc.v2.aes-sha2", "ciphertext": "c".repeat(n)});
    let size = |n: usize| super::walk::json_size(&content(n), usize::MAX, usize::MAX).unwrap();
    let n = (60_000..66_000).find(|n| size(*n) == 64 * 1024).unwrap();
    let mut v = with(base_msg(), "t", json!("e2e"));
    v["content"] = content(n);
    let (out, marks, _) = light(&v);
    assert!(out.get("content").is_some() && marks.is_empty());
    v["content"] = content(n + 1);
    let (out, marks, _) = light(&v);
    assert!(out.get("content").is_none());
    assert!(marks.encrypted_too_large);
    // Still an E2E message: `t` is kept.
    let m: Message = serde_json::from_value(out).unwrap();
    assert!(m.is_encrypted());
}

/// The room's last message: its own profile, its notes in the room's
/// `last_message` marks, stored under `lastMessage` in the cache.
#[test]
fn room_last_message() {
    let lm = with(base_msg(), "msg", json!("m".repeat(5_000)));
    let v = with(base_room(), "lastMessage", lm);
    let (out, marks, _) = room(&v);
    assert_eq!(marks.last_message.text_cut, Some(5_000));
    let mut own = marks.clone();
    own.last_message = MessageMarks::default();
    assert!(own.is_empty());
    assert_eq!(out["lastMessage"]["msg"].as_str().unwrap().len(), 4 * 1024);
    let mut cached = out.clone();
    store_marks(&mut cached, &marks);
    assert!(cached.get(MARKS_KEY).is_none());
    assert_eq!(cached["lastMessage"][MARKS_KEY]["textCut"], 5_000);
    // Forged marks on a network record are removed at both levels.
    let mut forged = v.clone();
    forged[MARKS_KEY] = json!({"nameOver": true});
    forged["lastMessage"][MARKS_KEY] = json!({"partHidden": true});
    let (out, marks, _) = room(&forged);
    assert!(!serde_json::to_string(&out).unwrap().contains(MARKS_KEY));
    assert_eq!(marks.last_message.text_cut, Some(5_000));
    assert!(!marks.name_over && !marks.last_message.part_hidden);
    // A cached forged mark on a last message the room lacks is dropped.
    let g =
        from_cache::<Gated<Room, RoomMarks>>(with(base_room(), "lastMessage", json!(null)), &ROOM)
            .unwrap();
    assert!(g.marks.is_empty());
    let mut c = with(base_room(), "lastMessage", base_msg());
    c["lastMessage"][MARKS_KEY] = json!({"partHidden": true});
    let g = from_cache::<Gated<Room, RoomMarks>>(c, &ROOM).unwrap();
    assert!(g.marks.last_message.part_hidden);
    // A refused last message is absent; the room stays.
    let bad = with(base_msg(), "_id", json!("i".repeat(256)));
    let (out, marks, _) = room(&with(base_room(), "lastMessage", bad));
    assert!(out.get("lastMessage").is_none());
    assert!(marks.is_empty());
    assert_eq!(out["_id"], "r1");
    // One the model rejects is rejected by the light model too (lenient: `None`).
    let (out, ..) = room(&with(
        base_room(),
        "lastMessage",
        with(base_msg(), "drid", json!(5)),
    ));
    let r: Room = serde_json::from_value(out).unwrap();
    assert!(r.last_message.is_none());
    // The light message is apart from the room's budget.
    let r = ROOM_TABLE.rule("lastMessage").unwrap();
    assert!(ROOM_TABLE.rules.iter().all(|x| x.order <= r.order));
}

/// 6: E2E. `content` over 1 MiB is absent with `encrypted_too_large`; the
/// plaintext (no identifiers) keeps 512 attachments with `payload_pruned`.
#[test]
fn e2e_payloads() {
    let content = json!({"algorithm": "rc.v2.aes-sha2", "ciphertext": "c".repeat(MAX_TEXT)});
    let v = with(with(base_msg(), "t", json!("e2e")), "content", content);
    let (out, marks, _) = check::<Message, MessageMarks>(&v, &MESSAGE);
    assert!(out.get("content").is_none() && marks.encrypted_too_large);

    // 100,000 attachments: 1,000 with 99 nested each.
    let nested: Vec<Value> = (0..99).map(|i| json!({"title": format!("n{i}")})).collect();
    let atts: Vec<Value> = (0..1_000)
        .map(|i| json!({"title": format!("a{i}"), "attachments": nested}))
        .collect();
    let v = json!({"_id": "x".repeat(300), "msg": "secret plan", "attachments": atts});
    let (out, marks, _) = plaintext(&v);
    let mut total = 0;
    let mut stack: Vec<&Value> = out["attachments"].as_array().unwrap().iter().collect();
    while let Some(a) = stack.pop() {
        total += 1;
        stack.extend(a["attachments"].as_array().into_iter().flatten());
    }
    assert_eq!(total, MAX_ATTACHMENTS);
    assert!(marks.payload_pruned);
    assert_eq!(out["msg"], "secret plan");
    assert!(out.get("_id").is_none());
    // Flat, 128 of them per level.
    let flat: Vec<Value> = (0..100_000)
        .map(|i| json!({"title": format!("a{i}")}))
        .collect();
    let (out, marks, _) = plaintext(&json!({"msg": "m", "attachments": flat}));
    assert_eq!(
        out["attachments"].as_array().unwrap().len(),
        MAX_ATTACHMENTS_PER_LEVEL
    );
    assert!(marks.payload_pruned);
    // Silent drops prune too: a fifth attachment level, an over-long file id.
    let mut deep = json!({"title": "leaf"});
    for _ in 0..4 {
        deep = json!({"title": "level", "attachments": [deep]});
    }
    let (_, marks, _) = plaintext(&json!({"msg": "m", "attachments": [deep]}));
    assert!(marks.payload_pruned);
    let (_, marks, _) =
        plaintext(&json!({"msg": "m", "files": [{"_id": "f".repeat(256), "name": "n"}]}));
    assert!(marks.payload_pruned);
    let (out, marks, _) = plaintext(&json!({"text": "t".repeat(MAX_TEXT + 1)}));
    assert!(marks.payload_pruned && marks.text_cut == Some((MAX_TEXT + 1) as u64));
    assert_eq!(Plain::parse(&out).unwrap().0.text().len(), MAX_TEXT);
    // An ordinary plaintext loses nothing.
    let v = json!({"_id": "m", "rid": "r", "u": {"_id": "u"}, "msg": "hi",
        "attachments": [{"title": "t", "image_url": "/i.png", "encryption": {"key": {"k": "x"}, "iv": "i"}}],
        "files": [{"_id": "f", "name": "a.png", "type": "image/png"}],
        "file": {"_id": "f", "name": "a.png"}});
    let (out, marks, _) = plaintext(&v);
    assert!(marks.is_empty(), "{marks:?}");
    assert_eq!(Plain::parse(&out), Plain::parse(&v));
    // Not an object: rejected as before.
    assert!(Plain::parse(&walk_ref::<MessageMarks>(&json!([1]), &PLAINTEXT).unwrap().0).is_none());
}

/// The outbox keeps the user's own unsent text up to 16 MiB.
#[test]
fn outbox_keeps_long_texts() {
    let v = with(base_msg(), "msg", json!("o".repeat(2 << 20)));
    let (out, marks, _) = check::<Message, MessageMarks>(&v, &OUTBOX);
    assert_eq!(out["msg"].as_str().unwrap().len(), 2 << 20);
    assert!(marks.is_empty());
    let (out, marks, _) = check::<Message, MessageMarks>(&v, &MESSAGE);
    assert_eq!(out["msg"].as_str().unwrap().len(), MAX_TEXT);
    assert!(marks.text_cut.is_some());
    let v = with(base_msg(), "msg", json!("o".repeat((16 << 20) + 1)));
    let (out, marks, _) = check::<Message, MessageMarks>(&v, &OUTBOX);
    assert_eq!(out["msg"].as_str().unwrap().len(), 16 << 20);
    assert_eq!(marks.text_cut, Some(((16 << 20) + 1) as u64));
    // Every other rule is the message's.
    for (a, b) in OUTBOX_TABLE.rules.iter().zip(MESSAGE_TABLE.rules) {
        assert_eq!(a.key, b.key);
        assert_eq!(a.bound == b.bound, a.key != "msg", "{}", a.key);
    }
}

/// 12: identifiers, KEYID, old keys, custom fields of rooms, subscriptions, users.
#[test]
fn rooms_subscriptions_users() {
    // `prid`, `teamId` and `_id` place a room: 256 bytes refuse it.
    for key in ["_id", "prid", "teamId"] {
        let at = with(base_room(), key, json!("p".repeat(255)));
        assert_eq!(room(&at).0[key].as_str().unwrap().len(), 255);
        let r = walk_ref::<RoomMarks>(&with(base_room(), key, json!("p".repeat(256))), &ROOM)
            .unwrap_err();
        assert_eq!(
            r,
            Refused {
                field: key,
                len: Some(256)
            }
        );
        assert!(walk_ref::<RoomMarks>(&with(base_room(), key, json!(5)), &ROOM).is_err());
    }
    for key in ["_id", "rid"] {
        assert!(
            walk_ref::<SubscriptionMarks>(
                &with(base_sub(), key, json!("p".repeat(256))),
                &SUBSCRIPTION
            )
            .is_err()
        );
    }
    assert!(
        walk_ref::<UserMarks>(&with(base_user(), "_id", json!("u".repeat(256))), &USER).is_err()
    );
    // Not placing: a subscription's `prid` over 255 is absent.
    let (out, ..) = sub(&with(base_sub(), "prid", json!("p".repeat(256))));
    assert!(out.get("prid").is_none());

    // KEYID: 16 KiB exact; over, absent and marked.
    let (out, marks, _) = room(&with(
        base_room(),
        "e2eKeyId",
        json!("k".repeat(MAX_KEY_ID)),
    ));
    assert_eq!(out["e2eKeyId"].as_str().unwrap().len(), MAX_KEY_ID);
    assert!(marks.is_empty());
    let (out, marks, _) = room(&with(
        base_room(),
        "e2eKeyId",
        json!("k".repeat(MAX_KEY_ID + 1)),
    ));
    assert!(out.get("e2eKeyId").is_none());
    assert!(marks.e2e_key_id_over);
    // Wrapped keys: 16 KiB exact, absent past it.
    let (out, ..) = sub(&with(base_sub(), "E2EKey", json!("w".repeat(MAX_KEY))));
    assert!(out.get("E2EKey").is_some());
    let (out, ..) = sub(&with(base_sub(), "E2EKey", json!("w".repeat(MAX_KEY + 1))));
    assert!(out.get("E2EKey").is_none());

    // 20 old keys keep the 16 newest, newest first; marked.
    let key = |i: i64| {
        json!({"e2eKeyId": format!("k{i}"), "E2EKey": format!("w{i}"),
        "ts": {"$date": 1_700_000_000_000_i64 + i * 1000}})
    };
    let mut list: Vec<Value> = (0..20).map(key).collect();
    list.swap(0, 19);
    list.push(json!({"e2eKeyId": "none", "E2EKey": "w"}));
    let (out, marks, _) = sub(&with(base_sub(), "oldRoomKeys", json!(list)));
    let s: Subscription = serde_json::from_value(out).unwrap();
    let kept: Vec<String> = s
        .old_room_keys
        .unwrap()
        .into_iter()
        .map(|k| k.e2e_key_id)
        .collect();
    let expected: Vec<String> = (4..20).rev().map(|i| format!("k{i}")).collect();
    assert_eq!(kept, expected);
    assert!(marks.old_keys_cut);
    let (out, marks, _) = sub(&with(
        base_sub(),
        "suggestedOldRoomKeys",
        json!(&list[..16]),
    ));
    assert_eq!(out["suggestedOldRoomKeys"].as_array().unwrap().len(), 16);
    assert!(marks.is_empty());
    // An over-long key id drops its entry, marked.
    let bad = json!([key(1), {"e2eKeyId": "k".repeat(MAX_KEY_ID + 1), "E2EKey": "w"}]);
    let (out, marks, _) = sub(&with(base_sub(), "oldRoomKeys", bad));
    assert_eq!(out["oldRoomKeys"].as_array().unwrap().len(), 1);
    assert!(marks.old_keys_cut);

    // `customFields` over 256 KiB (rooms, subscriptions), 64 KiB (users).
    let sized = |n: usize| json!({"service": "s".repeat(n)});
    let size = |n: usize| super::walk::json_size(&sized(n), usize::MAX, usize::MAX).unwrap();
    for (bound, check_at) in [(256 * 1024, true), (64 * 1024, false)] {
        let n = (bound - 64..bound).find(|n| size(*n) == bound).unwrap();
        if check_at {
            let (out, marks, _) = room(&with(base_room(), "customFields", sized(n)));
            assert!(out.get("customFields").is_some() && marks.is_empty());
            let (out, marks, _) = room(&with(base_room(), "customFields", sized(n + 1)));
            assert!(out.get("customFields").is_none() && marks.custom_fields_dropped);
            let (out, marks, _) = sub(&with(base_sub(), "customFields", sized(n + 1)));
            assert!(out.get("customFields").is_none() && marks.custom_fields_dropped);
            let (_, marks, _) = sub(&with(base_sub(), "customFields", sized(n)));
            assert!(marks.is_empty());
        } else {
            let (out, marks, _) = user(&with(base_user(), "customFields", sized(n)));
            assert!(out.get("customFields").is_some() && marks.is_empty());
            let (out, marks, _) = user(&with(base_user(), "customFields", sized(n + 1)));
            assert!(out.get("customFields").is_none() && marks.custom_fields_dropped);
        }
    }
    let (out, marks, _) = room(&with(base_room(), "livechatData", sized(64 * 1024)));
    assert!(out.get("livechatData").is_none() && marks.livechat_data_dropped);
}

/// NAMELIST, LABEL, PROSE and the user's texts at their bounds.
#[test]
fn names_and_texts() {
    // A DM name: each comma-separated part a username, all or nothing.
    let dm = |name: String| with(with(base_room(), "t", json!("d")), "name", json!(name));
    let ok = format!("{}, bob", "a".repeat(255));
    let (out, marks, _) = room(&dm(ok.clone()));
    assert_eq!(out["name"], json!(ok));
    assert!(marks.is_empty());
    let (out, marks, _) = room(&dm(format!("{}, bob", "a".repeat(256))));
    assert!(out.get("name").is_none() && marks.name_over);
    let s = with(
        with(base_sub(), "t", json!("d")),
        "name",
        json!("a".repeat(256)),
    );
    let (out, marks, _) = sub(&s);
    assert_eq!(out["name"], "");
    assert!(marks.name_over);
    // A channel name: 16 KiB exact.
    let (out, marks, _) = room(&with(base_room(), "name", json!("n".repeat(MAX_NAME_LIST))));
    assert!(out["name"].is_string() && marks.is_empty());
    let (out, marks, _) = room(&with(
        base_room(),
        "name",
        json!("n".repeat(MAX_NAME_LIST + 1)),
    ));
    assert!(out.get("name").is_none() && marks.name_over);
    // Labels and room texts are cut and marked.
    let (out, marks, _) = room(&with(
        base_room(),
        "fname",
        json!("é".repeat(MAX_LABEL + 1)),
    ));
    assert_eq!(out["fname"].as_str().unwrap().chars().count(), MAX_LABEL);
    assert!(marks.fname_cut);
    let (_, marks, _) = sub(&with(base_sub(), "fname", json!("é".repeat(MAX_LABEL + 1))));
    assert!(marks.fname_cut);
    for (key, mark) in [
        (
            "topic",
            (|m: &RoomMarks| m.topic_cut) as fn(&RoomMarks) -> bool,
        ),
        ("announcement", |m| m.announcement_cut),
        ("description", |m| m.description_cut),
    ] {
        let (out, marks, _) = room(&with(base_room(), key, json!("t".repeat(MAX_PROSE))));
        assert_eq!(out[key].as_str().unwrap().len(), MAX_PROSE);
        assert!(marks.is_empty());
        let (out, marks, _) = room(&with(base_room(), key, json!("t".repeat(MAX_PROSE + 1))));
        let t = out[key].as_str().unwrap();
        assert!(t.len() <= MAX_PROSE && t.ends_with('…'));
        assert!(mark(&marks), "{key}");
    }
    // The user.
    let (out, marks, _) = user(&with(base_user(), "username", json!("u".repeat(255))));
    assert!(out["username"].is_string() && marks.is_empty());
    let (out, marks, _) = user(&with(base_user(), "username", json!("u".repeat(256))));
    assert!(out.get("username").is_none() && marks.username_over);
    for key in ["name", "nickname"] {
        let (out, marks, _) = user(&with(base_user(), key, json!("é".repeat(MAX_LABEL + 1))));
        assert_eq!(out[key].as_str().unwrap().chars().count(), MAX_LABEL);
        let mark = if key == "name" {
            marks.name_cut
        } else {
            marks.nickname_cut
        };
        assert!(mark, "{key}");
    }
    let (out, marks, _) = user(&with(base_user(), "statusText", json!("s".repeat(512))));
    assert!(out["statusText"].as_str().unwrap().len() == 512 && marks.is_empty());
    let (out, marks, _) = user(&with(base_user(), "statusText", json!("s".repeat(513))));
    assert!(out["statusText"].as_str().unwrap().len() <= 512 && marks.status_text_cut);
    let (out, marks, _) = user(&with(base_user(), "bio", json!("b".repeat(4 * 1024 + 1))));
    assert!(out["bio"].as_str().unwrap().len() <= 4 * 1024 && marks.bio_cut);
    // Enum tokens over 255 bytes stay unknown, as today.
    let (out, ..) = user(&with(base_user(), "status", json!("x".repeat(300))));
    let u: User = serde_json::from_value(out).unwrap();
    assert_eq!(u.status, Some(crate::models::UserStatus::Unknown));
    let (out, ..) = room(&with(base_room(), "t", json!("x".repeat(300))));
    let r: Room = serde_json::from_value(out).unwrap();
    assert_eq!(r.t, crate::models::RoomType::Unknown);
    // Exact strings.
    let (out, ..) = user(&with(
        base_user(),
        "avatarUrl",
        json!("a".repeat(MAX_URL + 1)),
    ));
    assert!(out.get("avatarUrl").is_none());
    let (out, ..) = room(&with(base_room(), "departmentId", json!("d".repeat(256))));
    assert!(out.get("departmentId").is_none());
}

/// Lists of the three records at their counts.
#[test]
fn record_lists() {
    let n_of = |v: &Value, k: &str| v[k].as_array().map_or(0, Vec::len);
    // Muted: the tail within 256 KiB, the total kept.
    let names: Vec<String> = (0..10_000).map(|i| format!("user{i:05}")).collect();
    for (key, total) in [
        (
            "muted",
            (|m: &RoomMarks| m.muted_total) as fn(&RoomMarks) -> Option<u32>,
        ),
        ("unmuted", |m| m.unmuted_total),
    ] {
        let (out, marks, _) = room(&with(base_room(), key, json!(names)));
        let kept = out[key].as_array().unwrap();
        assert!(kept.len() < 10_000 && kept.len() > 4_000, "{}", kept.len());
        assert_eq!(kept.last().unwrap(), "user09999");
        assert_eq!(total(&marks), Some(10_000));
        let (_, marks, _) = room(&with(base_room(), key, json!(&names[..100])));
        assert!(marks.is_empty());
    }
    let ids = |n: usize| -> Vec<String> { (0..n).map(|i| format!("t{i:05}")).collect() };
    for key in ["tunread", "tunreadUser", "tunreadGroup"] {
        let (out, marks, _) = sub(&with(base_sub(), key, json!(ids(1001))));
        assert_eq!(n_of(&out, key), 1000);
        assert_eq!(out[key][0], "t00001");
        assert!(marks.tunread_cut);
        let (_, marks, _) = sub(&with(base_sub(), key, json!(ids(1000))));
        assert!(marks.is_empty());
    }
    // `ignored`: the head of 10,000 (3-byte ids: 10,000 fit the budget).
    let ignored: Vec<String> = (0..10_001)
        .map(|i| char::from_u32(0x4E00 + i).unwrap().to_string())
        .collect();
    let (out, marks, _) = sub(&with(base_sub(), "ignored", json!(ignored)));
    assert_eq!(n_of(&out, "ignored"), 10_000);
    assert_eq!(out["ignored"][0], ignored[0]);
    assert!(marks.is_empty());
    let tags: Vec<String> = (0..257).map(|i| format!("tag{i}")).collect();
    let (out, marks, _) = room(&with(base_room(), "tags", json!(tags)));
    assert_eq!(n_of(&out, "tags"), 256);
    assert!(marks.tags_cut);
    let (out, marks, _) = room(&with(base_room(), "tags", json!(["a", "t".repeat(1025)])));
    assert_eq!(n_of(&out, "tags"), 1);
    assert!(marks.tags_cut);
    let (_, marks, _) = room(&with(
        base_room(),
        "tags",
        json!(["a", "t".repeat(1024), 5]),
    ));
    assert!(marks.is_empty());
    let members: Vec<String> = (0..1001).map(|i| format!("m{i}")).collect();
    for key in ["usernames", "uids"] {
        let (out, marks, _) = room(&with(base_room(), key, json!(members)));
        assert_eq!(n_of(&out, key), 1000);
        assert!(marks.is_empty());
    }
    let waiting: Vec<Value> = (0..1001)
        .map(|i| json!({"userId": format!("u{i}")}))
        .collect();
    let (out, _, _) = room(&with(base_room(), "usersWaitingForE2EKeys", json!(waiting)));
    assert_eq!(n_of(&out, "usersWaitingForE2EKeys"), 1000);
    let roles: Vec<String> = (0..65).map(|i| format!("r{i}")).collect();
    let (out, ..) = user(&with(base_user(), "roles", json!(roles)));
    assert_eq!(n_of(&out, "roles"), 64);
    let (out, ..) = sub(&with(base_sub(), "roles", json!(roles)));
    assert_eq!(n_of(&out, "roles"), 64);
    let emails: Vec<Value> = (0..17)
        .map(|i| json!({"address": format!("a{i}@e.org"), "verified": false}))
        .collect();
    let (out, ..) = user(&with(base_user(), "emails", json!(emails)));
    assert_eq!(n_of(&out, "emails"), 16);
    let bad = json!([{"address": "a".repeat(256), "verified": true}, {"address": "b@e.org"}]);
    let (out, ..) = user(&with(base_user(), "emails", bad));
    assert_eq!(n_of(&out, "emails"), 1);
}

/// Budgets: the room keeps its texts and the values whose absence acts; a
/// user's own settings are apart.
#[test]
fn budgets() {
    let mut v = base_room();
    // Order 2 whole, and order 6, fill the budget before order 8.
    v["topic"] = json!("t".repeat(MAX_PROSE));
    v["announcement"] = json!("a".repeat(MAX_PROSE));
    v["description"] = json!("d".repeat(MAX_PROSE));
    v["customFields"] = json!({"service": "s".repeat(200_000)});
    v["usernames"] = json!((0..1000).map(|i| format!("{i:0>250}")).collect::<Vec<_>>());
    v["uids"] = json!((0..1000).map(|i| format!("{i:0>250}")).collect::<Vec<_>>());
    v["muted"] = json!((0..5000).map(|i| format!("{i:0>200}")).collect::<Vec<_>>());
    v["sysMes"] = json!(["uj"]);
    v["lastMessage"] = with(base_msg(), "msg", json!("m".repeat(4000)));
    let (out, marks, weight) = room(&v);
    assert!(out["topic"].is_string() && out["description"].is_string());
    assert_eq!(out["customFields"], v["customFields"]);
    assert!(out["lastMessage"]["msg"].is_string());
    assert!(marks.muted_total == Some(5000), "{marks:?}");
    assert!(!marks.custom_fields_dropped);
    assert!(n(&out, "muted") < 5000);
    assert!(out.get("sysMes").is_none());
    // The light last message and the capped `customFields` are apart from
    // the room's budget.
    let part = |k: &str| super::walk::field_weight_for_tests(ROOM_TABLE.rule(k).unwrap(), &out[k]);
    let apart = part("lastMessage") + part("customFields");
    assert!(u64::from(weight) - apart <= ROOM.budget as u64, "{weight}");

    let mut v = base_user();
    v["settings"] = json!({"preferences": {"big": "p".repeat(512 * 1024)}});
    v["customFields"] = json!({"a": 1});
    let (out, marks, weight) = user(&v);
    assert!(marks.is_empty());
    assert!(out["settings"]["preferences"]["big"].is_string());
    assert!(out["customFields"].is_object());
    assert!(weight as usize > USER.budget);
}

fn n(v: &Value, k: &str) -> usize {
    v[k].as_array().map_or(0, Vec::len)
}

/// Rustket's service-room `customFields` (`rustket-core/src/flags.rs`
/// `to_value`, 17-character ids): the marker and a flags blob of `live`
/// thread flags and `removed` tombstones of one device.
fn service_fields(live: usize, removed: usize) -> Value {
    let id = |p: char, i: usize| format!("{p}{i:016}");
    let mut threads = serde_json::Map::new();
    for i in 0..live + removed {
        let c = if i < live { json!("red") } else { Value::Null };
        threads.insert(
            id('T', i),
            json!({"c": c, "rid": id('R', i % 50), "t": 1_794_464_953_000_i64 + i as i64,
                "d": "D0123456789abcdef"}),
        );
    }
    json!({
        "rustketService": {"v": 1, "owner": "Er3h8XYKahaopbSA7"},
        "rustketFlags": {"v": 1, "rooms": {"GENERAL": {"c": "red", "t": 1_794_464_953_000_i64}},
            "threads": threads, "names": {"red": {"n": "Срочно", "t": 1_794_464_953_001_i64}}},
    })
}

/// The service room's `customFields` are not decided by the budget: with
/// 654 live thread flags and 1,000 tombstones (weight about 2.2 MB, over
/// both budgets) the room and the subscription keep them whole. Past their
/// weight cap, within the JSON bound, they are removed with the mark.
#[test]
fn service_room_keeps_its_custom_fields() {
    let fields = service_fields(654, 1_000);
    let size = super::walk::json_size(&fields, usize::MAX, usize::MAX).unwrap();
    let weight = super::walk::weight(&fields);
    assert!(size < 256 * 1024 && weight > 2_000_000, "{size} {weight}");
    let (out, marks, _) = room(&with(base_room(), "customFields", fields.clone()));
    assert_eq!(out["customFields"], fields);
    assert!(marks.is_empty(), "{marks:?}");
    let (out, marks, _) = sub(&with(base_sub(), "customFields", fields.clone()));
    assert_eq!(out["customFields"], fields);
    assert!(marks.is_empty(), "{marks:?}");
    // 8,200 one-key maps: 82,009 bytes of JSON, about 4.2 MB of weight.
    let forged = json!({"k": vec![json!({"a": {}}); 8_200]});
    let size = super::walk::json_size(&forged, usize::MAX, usize::MAX).unwrap();
    assert!(size < 256 * 1024 && super::walk::weight(&forged) > MAX_CUSTOM_FIELDS_WEIGHT);
    let (out, marks, _) = room(&with(base_room(), "customFields", forged.clone()));
    assert!(out.get("customFields").is_none() && marks.custom_fields_dropped);
    let (out, marks, _) = sub(&with(base_sub(), "customFields", forged));
    assert!(out.get("customFields").is_none() && marks.custom_fields_dropped);
}

/// An omnichannel room's `v` and `servedBy` (the composer and the room
/// editor act on them) are not decided by the budget; past their weight
/// cap, within their JSON bound, they are removed.
#[test]
fn omnichannel_values_are_not_left_to_the_budget() {
    // Ten years of monthly activity.
    let activity: Vec<String> = (0..120)
        .map(|i| format!("{}-{:02}", 2016 + i / 12, i % 12 + 1))
        .collect();
    let visitor = json!({"_id": "V0123456789abcdef", "username": "guest-1234", "name": "Guest",
        "token": "t".repeat(40), "status": "online", "phone": "+10000000000",
        "lastMessageTs": {"$date": 1_794_000_000_000_i64}, "activity": activity});
    let served = json!({"_id": "A0123456789abcdef", "username": "agent",
        "ts": {"$date": 1_794_000_000_000_i64}});
    let mut v = with(base_room(), "t", json!("l"));
    v["v"] = visitor.clone();
    v["servedBy"] = served.clone();
    for k in ["topic", "announcement", "description"] {
        v[k] = json!("t".repeat(MAX_PROSE));
    }
    v["usernames"] = json!((0..1000).map(|i| format!("{i:0>250}")).collect::<Vec<_>>());
    v["uids"] = json!((0..1000).map(|i| format!("{i:0>250}")).collect::<Vec<_>>());
    v["muted"] = json!((0..5000).map(|i| format!("{i:0>200}")).collect::<Vec<_>>());
    v["sysMes"] = json!(["uj"]);
    let (out, ..) = room(&v);
    assert_eq!(out["v"], visitor);
    assert_eq!(out["servedBy"], served);
    // The budget still decides the other values of that order.
    assert!(out.get("sysMes").is_none());
    // 5,000 empty arrays: 15,002 bytes of JSON, about 1.3 MB of weight.
    let forged = json!(vec![json!([]); 5_000]);
    for k in ["v", "servedBy"] {
        let (out, ..) = room(&with(base_room(), k, forged.clone()));
        assert!(out.get(k).is_none(), "{k}");
    }
}

/// A date over 256 bytes of JSON or deeper than 4 is absent in every slot.
#[test]
fn dates_are_bounded_in_every_slot() {
    let mut v = base_user();
    v["createdAt"] = json!({"$date": 1_794_000_000_000_i64, "pad": "x".repeat(1 << 20)});
    v["lastLogin"] = json!(format!("{}1", "0".repeat(1 << 20)));
    v["_updatedAt"] = json!({"$date": 1_794_000_000_000_i64});
    v["customFields"] = json!({"a": 1});
    v["e2e"] = json!({"public_key": "k"});
    let (out, marks, weight) = user(&v);
    assert!(out.get("createdAt").is_none() && out.get("lastLogin").is_none());
    assert_eq!(out["_updatedAt"], v["_updatedAt"]);
    assert!(out["customFields"].is_object() && out["e2e"].is_object());
    assert_eq!(n(&out, "emails"), 1);
    assert!(marks.is_empty(), "{marks:?}");
    assert!(weight as usize <= USER.budget, "{weight}");
}

/// A subscription's notification preferences are TOKEN and `userHighlights`
/// a list of TOKEN entries; a user's `settings.preferences` to depth 16.
#[test]
fn preferences_are_bounded() {
    let mut v = base_sub();
    v["userHighlights"] = json!(["x".repeat(600 * 1024), "deploy"]);
    v["audioNotificationValue"] = json!("s".repeat(256));
    v["mobilePushNotifications"] = json!("m".repeat(256));
    v["desktopNotifications"] = json!("mentions");
    v["desktopPrefOrigin"] = json!("subscription");
    v["customFields"] = service_fields(1, 0);
    v["tunread"] = json!(["t1", "t2"]);
    let (out, marks, weight) = sub(&v);
    assert_eq!(out["userHighlights"], json!(["deploy"]));
    assert!(out.get("audioNotificationValue").is_none());
    assert!(out.get("mobilePushNotifications").is_none());
    assert_eq!(out["desktopNotifications"], "mentions");
    assert_eq!(out["desktopPrefOrigin"], "subscription");
    assert_eq!(out["customFields"], v["customFields"]);
    assert_eq!(n(&out, "tunread"), 2);
    assert!(marks.is_empty(), "{marks:?}");
    assert!(weight as usize <= SUBSCRIPTION.budget, "{weight}");
    let (out, ..) = sub(&with(
        base_sub(),
        "audioNotificationValue",
        json!("s".repeat(255)),
    ));
    assert_eq!(out["audioNotificationValue"].as_str().unwrap().len(), 255);
    let words: Vec<String> = (0..257).map(|i| format!("w{i}")).collect();
    let (out, ..) = sub(&with(base_sub(), "userHighlights", json!(words)));
    assert_eq!(n(&out, "userHighlights"), 256);
    assert_eq!(out["userHighlights"][0], "w0");
    // Depth 16 is kept, 17 removed.
    let mut deep = json!(1);
    for _ in 0..14 {
        deep = json!([deep]);
    }
    let prefs = |x: Value| with(base_user(), "settings", json!({"preferences": {"p": x}}));
    let (out, marks, _) = user(&prefs(deep.clone()));
    assert!(out["settings"]["preferences"].is_object() && marks.is_empty());
    let (out, ..) = user(&prefs(json!([deep])));
    assert!(out["settings"].get("preferences").is_none());
}

/// The three `tunread*` lists of 1,000 ids of 17 bytes fit their share.
#[test]
fn unread_threads_fit_their_share() {
    let ids: Vec<String> = (0..1_000).map(|i| format!("{i:017}")).collect();
    let mut v = base_sub();
    for k in ["tunread", "tunreadUser", "tunreadGroup"] {
        v[k] = json!(ids);
    }
    let (out, marks, _) = sub(&v);
    for k in ["tunread", "tunreadUser", "tunreadGroup"] {
        assert_eq!(n(&out, k), 1_000, "{k}");
    }
    assert!(marks.is_empty(), "{marks:?}");
}

fn profiles() -> [&'static Profile; 33] {
    [
        &MESSAGE,
        &OUTBOX,
        &PLAINTEXT,
        &LAST_MESSAGE,
        &ROOM,
        &SUBSCRIPTION,
        &USER,
        &INQUIRY,
        &USER_SUMMARY,
        &VIDEO_CONF_USER,
        &ADMIN_USER,
        &ADMIN_ROOM,
        &TEAM_MEMBER,
        &ROOM_SUMMARY,
        &ROOM_PARENT,
        &TEAM_AUTOCOMPLETE,
        &USER_IN_ROLE,
        &VIDEO_CONFERENCE,
        &READ_RECEIPT,
        &JOINABLE_CALL,
        &VISITOR,
        &CONTACT,
        &CONTACT_CHANNEL,
        &LIVECHAT_AGENT,
        &TEAM,
        &RAW_USER_WITHOUT_KEY,
        &REPORT_USER,
        &REPORTED_MESSAGES_ROW,
        &USER_REPORTS_ROW,
        &REPORTED_MESSAGE,
        &MODERATION_REPORT,
        &DIRECTORY_ENTRY,
        &FILE_ITEM,
    ]
}

/// [`profiles`] lists every `static <NAME>: Profile` of `rules.rs`, each
/// once, and nothing else (compared by the profile's `name`, which is its
/// static's name): a profile defined and not listed escapes the checks that
/// walk the list.
#[test]
fn profiles_lists_every_profile() {
    let defined: Vec<&str> = include_str!("rules.rs")
        .lines()
        .filter_map(|l| {
            let (head, rest) = l.split_once("static ")?;
            let (name, ty) = rest.split_once(':')?;
            (!head.contains("//") && ty.trim_start().starts_with("Profile ="))
                .then_some(name.trim())
        })
        .collect();
    let listed: Vec<&str> = profiles().iter().map(|p| p.name).collect();
    let defined_set: std::collections::BTreeSet<&str> = defined.iter().copied().collect();
    let listed_set: std::collections::BTreeSet<&str> = listed.iter().copied().collect();
    assert_eq!(defined_set.len(), defined.len(), "a name defined twice");
    assert_eq!(listed_set.len(), listed.len(), "a profile listed twice");
    assert_eq!(listed_set, defined_set);
}

/// No raw value at the top of a profile is kept whatever its weight
/// (`Short::Keep`): the budget decides it, or its own weight cap does. The
/// one raw value kept apart from the budget is `preferences` inside USER
/// `settings` (design §3.3.1), which is not at the top.
#[test]
fn no_raw_value_is_kept_at_any_weight() {
    for p in profiles() {
        for r in p.table.rules.iter().filter(|r| !r.omit) {
            if matches!(r.class, Class::Value | Class::Exempt) {
                assert!(r.short != Short::Keep, "{}.{}", p.name, r.key);
            }
        }
    }
}

/// An entry of an identifier list weighs only its string bytes: an object
/// entry's table holds only strict string fields.
#[test]
fn identifier_list_entries_hold_only_strings() {
    let mut seen = 0;
    for p in profiles() {
        for t in p.tables() {
            for r in t.rules {
                let Class::List(l) = r.class else {
                    continue;
                };
                let Elem::Object(e) = l.elem else {
                    continue;
                };
                if !l.id_cost {
                    continue;
                }
                seen += 1;
                for x in e.rules.iter().filter(|x| !x.omit) {
                    let string = matches!(
                        x.class,
                        Class::Id
                            | Class::Username
                            | Class::KeyId
                            | Class::Token
                            | Class::Url
                            | Class::NameList
                            | Class::Key
                            | Class::Blob
                            | Class::Label
                            | Class::LabelBytes
                            | Class::Prose
                            | Class::Text
                    );
                    assert!(
                        string && matches!(x.slot, Slot::Opt | Slot::Req),
                        "{}.{}",
                        e.name,
                        x.key
                    );
                }
            }
        }
    }
    assert!(seen > 0);
}

/// The models' tolerance of wrong JSON types is kept for every table of
/// the three records and of the light last message.
#[test]
fn wrong_types_are_handled_as_the_models_handle_them() {
    let wrong = [
        json!(null),
        json!(5),
        json!(-1),
        json!(1.5),
        json!(true),
        json!("s"),
        json!([]),
        json!([1]),
        json!({}),
        json!({"a": 1}),
    ];
    type Place = Box<dyn Fn(Value) -> Value>;
    let obj = || {
        json!({"_id": "x", "userId": "u", "e2eKeyId": "k", "E2EKey": "w",
        "address": "a", "enabled": true, "name": "n"})
    };
    let rooms: Vec<(&Table, Place)> = vec![
        (&ROOM_TABLE, Box::new(|_| base_room())),
        (&USER_REF, Box::new(|o| with(base_room(), "u", o))),
        (&USER_REF, Box::new(|o| with(base_room(), "closedBy", o))),
        (
            &RESPONSE_BY,
            Box::new(|o| with(base_room(), "responseBy", o)),
        ),
        (
            &WAITING_USER,
            Box::new(|o| with(base_room(), "usersWaitingForE2EKeys", json!([o]))),
        ),
    ];
    let subs: Vec<(&Table, Place)> = vec![
        (&SUBSCRIPTION_TABLE, Box::new(|_| base_sub())),
        (&AUTHOR, Box::new(|o| with(base_sub(), "u", o))),
        (&USER_REF, Box::new(|o| with(base_sub(), "inviter", o))),
        (&VISITOR_REF, Box::new(|o| with(base_sub(), "v", o))),
        (
            &OLD_ROOM_KEY,
            Box::new(|o| with(base_sub(), "oldRoomKeys", json!([o]))),
        ),
    ];
    let users: Vec<(&Table, Place)> = vec![
        (&USER_TABLE, Box::new(|_| base_user())),
        (
            &EMAIL,
            Box::new(|o| with(base_user(), "emails", json!([o]))),
        ),
        (
            &USER_SETTINGS,
            Box::new(|o| with(base_user(), "settings", o)),
        ),
        (
            &USER_SERVICES,
            Box::new(|o| with(base_user(), "services", o)),
        ),
        (
            &ENABLED,
            Box::new(|o| with(base_user(), "services", json!({"totp": o}))),
        ),
    ];
    let lm = |m: Value| with(base_room(), "lastMessage", m);
    let lights: Vec<(&Table, Place)> = vec![
        (&LAST_MESSAGE_TABLE, Box::new(|_| base_msg())),
        (
            &LIGHT_MENTION,
            Box::new(|o| with(base_msg(), "mentions", json!([o]))),
        ),
        (&LIGHT_FILE, Box::new(|o| with(base_msg(), "file", o))),
        (
            &LIGHT_FILE,
            Box::new(|o| with(base_msg(), "files", json!([o]))),
        ),
        (
            &LIGHT_ATTACHMENT,
            Box::new(|o| with(base_msg(), "attachments", json!([o, {"title": "next"}]))),
        ),
    ];
    let mut cases = 0;
    let mut each = |places: &[(&Table, Place)], root: &Table, run: &dyn Fn(&Value) -> bool| {
        for (table, place) in places {
            for rule in table.rules {
                for w in &wrong {
                    let object_slot = matches!(rule.class, Class::Object(_) | Class::Record(_));
                    if w.is_array() && object_slot {
                        continue;
                    }
                    let v = if std::ptr::eq(*table, root) {
                        with(place(Value::Null), rule.key, w.clone())
                    } else {
                        let mut o = obj();
                        o[rule.key] = w.clone();
                        place(o)
                    };
                    assert!(run(&v), "{}.{} = {w}", table.name, rule.key);
                    cases += 1;
                }
            }
        }
    };
    fn same<T: Model, M: Marks>(v: &Value, p: &Profile) -> bool {
        let before = T::parse(v);
        let after = match walk_ref::<M>(v, p) {
            Ok((out, _)) => {
                check::<T, M>(v, p);
                T::parse(&out)
            }
            Err(_) => None,
        };
        before == after
    }
    each(&rooms, &ROOM_TABLE, &|v| same::<Room, RoomMarks>(v, &ROOM));
    each(&subs, &SUBSCRIPTION_TABLE, &|v| {
        same::<Subscription, SubscriptionMarks>(v, &SUBSCRIPTION)
    });
    each(&users, &USER_TABLE, &|v| same::<User, UserMarks>(v, &USER));
    // The light message drops fields by design: it is accepted or rejected
    // as the full one, inside the room as on its own.
    // What the light message keeps of a full one.
    fn kept(m: &Message) -> (String, usize, bool, usize, Option<Option<String>>) {
        (
            m.id.clone(),
            m.mentions.as_ref().map_or(0, |x| x.len().min(1024)),
            m.file.is_some(),
            m.files.as_ref().map_or(0, |x| x.len().min(1)),
            m.attachments
                .as_ref()
                .and_then(|a| a.first())
                .map(|a| a.title.clone()),
        )
    }
    each(&lights, &LAST_MESSAGE_TABLE, &|v| {
        let full = Message::parse(v);
        let light = walk_ref::<MessageMarks>(v, &LAST_MESSAGE)
            .ok()
            .and_then(|(out, _)| {
                light(v);
                Message::parse(&out)
            });
        let in_room = room(&lm(v.clone())).0;
        let r: Room = serde_json::from_value(in_room).unwrap();
        full.as_ref().map(kept) == light.as_ref().map(kept)
            && r.last_message.as_deref().map(kept) == full.as_ref().map(kept)
    });
    assert!(cases > 1000, "{cases}");
}

/// Ordinary data through the gate of `T`: on every path (the generic
/// `Deserialize`, in place, copying) today's derived model with empty
/// marks, the same back from the cache, and the same with forged marks.
fn ordinary<T>(x: &Value, p: &Profile, at: &str)
where
    T: Model + Bounded + DeserializeOwned + serde::Serialize,
{
    let today = T::parse(x);
    let gate = serde_json::from_value::<T>(x.clone()).ok();
    assert!(gate == today, "{at}: the gate differs from today's model");
    let Some(gate) = gate else {
        return;
    };
    assert!(
        from_value::<T>(x.clone(), p).ok().as_ref() == Some(&gate),
        "{at}"
    );
    assert!(from_ref::<T>(x, p).ok().as_ref() == Some(&gate), "{at}");
    let back = from_cache::<T>(serde_json::to_value(&gate).unwrap(), p).unwrap();
    assert!(back == gate, "{at}: the cache read-back differs");
    let mut forged = x.clone();
    forged[MARKS_KEY] = json!({"nameOver": true, "nameCut": true, "tunreadCut": true});
    if forged.get("lastMessage").is_some_and(Value::is_object) {
        forged["lastMessage"][MARKS_KEY] = json!({"partHidden": true});
    }
    let forged = serde_json::from_value::<T>(forged).ok();
    assert!(
        forged.as_ref() == Some(&gate),
        "{at}: a forged mark was read"
    );
}

/// Ordinary data: every room, subscription, user and inquiry of the
/// captured fixtures passes with empty marks and reads as today's model
/// ([`ordinary`]); the walked value reads the same (a room's last message
/// is light by design: compared by its preview fields).
#[test]
fn fixtures_pass_unchanged() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let mut dirs = vec![dir];
    let (mut rooms, mut subs, mut users, mut inquiries) = (0, 0, 0, 0);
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
                        stack.extend(o.values());
                        let s = |k: &str| o.get(k).is_some_and(Value::is_string);
                        let room_type = o
                            .get("t")
                            .and_then(Value::as_str)
                            .is_some_and(|t| ["c", "p", "d", "l", "v"].contains(&t));
                        let at = p.display();
                        if s("_id") && room_type && !o.contains_key("rid") && !o.contains_key("msg")
                        {
                            rooms += 1;
                            ordinary::<Room>(x, &ROOM, &at.to_string());
                            let (out, marks, _) = room(x);
                            assert!(marks.is_empty(), "{at}: {marks:?}");
                            let (a, b) = (Room::parse(&out), Room::parse(x));
                            assert_eq!(a.is_some(), b.is_some(), "{at}");
                            let (Some(mut a), Some(mut b)) = (a, b) else {
                                continue;
                            };
                            let (la, lb) = (a.last_message.take(), b.last_message.take());
                            assert!(a == b, "{at}: {}", o["_id"]);
                            assert_eq!(la.is_some(), lb.is_some(), "{at}");
                            if let (Some(la), Some(lb)) = (la, lb) {
                                assert_eq!(
                                    (&la.id, &la.ts, &la.u, &la.t, &la.msg),
                                    (&lb.id, &lb.ts, &lb.u, &lb.t, &lb.msg)
                                );
                                let text = match &lb.md {
                                    Some(md) if !md.is_empty() => collapsed(
                                        &lb.plain_text_prefix(PREVIEW_SOURCE_CHARS),
                                        LIGHT_MD_CHARS,
                                    ),
                                    _ => lb.msg.clone(),
                                };
                                assert_eq!(la.plain_text(), text, "{at}");
                            }
                        } else if s("_id")
                            && s("rid")
                            && o.get("u").is_some_and(Value::is_object)
                            && !o.contains_key("msg")
                            && (o.contains_key("open") || o.contains_key("alert"))
                        {
                            subs += 1;
                            ordinary::<Subscription>(x, &SUBSCRIPTION, &at.to_string());
                            let (out, marks, _) = sub(x);
                            assert!(marks.is_empty(), "{at}: {marks:?}");
                            assert!(Subscription::parse(&out) == Subscription::parse(x), "{at}");
                            assert!(Subscription::parse(x).is_some(), "{at}");
                        } else if s("_id")
                            && s("username")
                            && !o.contains_key("rid")
                            && !o.contains_key("t")
                            && !o.contains_key("msg")
                        {
                            users += 1;
                            ordinary::<User>(x, &USER, &at.to_string());
                            let (out, marks, _) = user(x);
                            assert!(marks.is_empty(), "{at}: {marks:?}");
                            assert!(User::parse(&out) == User::parse(x), "{at}");
                        } else if s("_id")
                            && s("rid")
                            && o.get("t").and_then(Value::as_str) == Some("l")
                            && o.get("status").is_some_and(Value::is_string)
                            && o.get("v").is_some_and(Value::is_object)
                            && !o.contains_key("msg")
                            && !o.contains_key("open")
                            && !o.contains_key("alert")
                        {
                            inquiries += 1;
                            ordinary::<Inquiry>(x, &INQUIRY, &at.to_string());
                            let (out, marks, _) = check::<Inquiry, InquiryMarks>(x, &INQUIRY);
                            assert!(marks.is_empty(), "{at}: {marks:?}");
                            assert!(Inquiry::parse(&out) == Inquiry::parse(x), "{at}");
                            assert!(Inquiry::parse(x).is_some(), "{at}");
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    assert!(
        rooms > 20 && subs > 20 && users > 20 && inquiries >= 5,
        "{rooms} {subs} {users} {inquiries}"
    );
}

#[derive(Debug)]
struct Stop;
impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("stop")
    }
}
impl std::error::Error for Stop {}
impl de::Error for Stop {
    fn custom<T: fmt::Display>(_: T) -> Self {
        Stop
    }
}
struct Rec<'a>(&'a mut &'static [&'static str]);
impl<'de> de::Deserializer<'de> for Rec<'_> {
    type Error = Stop;
    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Stop> {
        Err(Stop)
    }
    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        fields: &'static [&'static str],
        _: V,
    ) -> Result<V::Value, Stop> {
        *self.0 = fields;
        Err(Stop)
    }
    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes
        byte_buf option unit unit_struct newtype_struct seq tuple tuple_struct map enum
        identifier ignored_any
    }
}

/// The field list a derived `deserialize` gives `Rec`.
fn fields_by(read: impl FnOnce(Rec<'_>)) -> &'static [&'static str] {
    let mut f: &'static [&'static str] = &[];
    read(Rec(&mut f));
    f
}

fn fields<T: DeserializeOwned>() -> &'static [&'static str] {
    fields_by(|r| {
        let _ = T::deserialize(r);
    })
}

/// Every serde field of the models of these profiles, the display variants
/// included, has a rule, and every rule names a field.
#[test]
fn every_field_has_a_rule() {
    // The derived field lists of the gated models (their `Deserialize` is
    // the gate; `remote = "Self"` keeps the derived code inherent).
    let message_fields = fields_by(|r| {
        let _ = Message::deserialize(r);
    });
    let room_fields = fields_by(|r| {
        let _ = Room::deserialize(r);
    });
    let sub_fields = fields_by(|r| {
        let _ = Subscription::deserialize(r);
    });
    let user_fields = fields_by(|r| {
        let _ = User::deserialize(r);
    });
    let inquiry_fields = fields_by(|r| {
        let _ = Inquiry::deserialize(r);
    });
    // Through the trait the gate reads a `Value`: no field list.
    assert!(fields::<Room>().is_empty() && fields::<Inquiry>().is_empty());
    let pairs: &[(&'static [&'static str], &Table)] = &[
        (room_fields, &ROOM_TABLE),
        (fields::<WaitingUser>(), &WAITING_USER),
        (fields::<ResponseBy>(), &RESPONSE_BY),
        (fields::<UserRef>(), &USER_REF),
        (sub_fields, &SUBSCRIPTION_TABLE),
        (fields::<UserRef>(), &AUTHOR),
        (fields::<OldRoomKey>(), &OLD_ROOM_KEY),
        (fields::<VisitorRef>(), &VISITOR_REF),
        (user_fields, &USER_TABLE),
        (inquiry_fields, &INQUIRY_TABLE),
        (fields::<SelectedAgent>(), &SELECTED_AGENT),
        (fields::<Email>(), &EMAIL),
        (fields::<UserSettings>(), &USER_SETTINGS),
        (fields::<UserServices>(), &USER_SERVICES),
        (fields::<Enabled>(), &ENABLED),
        (message_fields, &LAST_MESSAGE_TABLE),
        (message_fields, &OUTBOX_TABLE),
        (fields::<Mention>(), &LIGHT_MENTION),
        (fields::<FileInfo>(), &LIGHT_FILE),
        (fields::<MessageAttachment>(), &LIGHT_ATTACHMENT),
    ];
    for (fields, table) in pairs {
        assert!(!fields.is_empty(), "{}", table.name);
        for f in *fields {
            assert!(table.rule(f).is_some(), "{}: no rule for {f}", table.name);
        }
        for k in table.keys() {
            assert!(fields.contains(&k), "{}: {k} names no field", table.name);
        }
    }
    // `DecryptedMessage` reads its plaintext by hand (`e2e/payload.rs`).
    assert_eq!(
        PLAINTEXT.keys().collect::<Vec<_>>(),
        ["msg", "text", "attachments", "files", "file"]
    );
    // Each profile reaches its tables.
    for (p, t) in [
        (&ROOM, &LAST_MESSAGE_TABLE),
        (&ROOM, &RESPONSE_BY),
        (&ROOM, &LIGHT_ATTACHMENT),
        (&SUBSCRIPTION, &OLD_ROOM_KEY),
        (&SUBSCRIPTION, &VISITOR_REF),
        (&USER, &ENABLED),
        (&INQUIRY, &VISITOR_REF),
        (&INQUIRY, &SELECTED_AGENT),
        (&INQUIRY, &LAST_MESSAGE_TABLE),
        (&PLAINTEXT, &ATTACHMENT),
        (&USER_SUMMARY, &MEMBER_SUBSCRIPTION),
        (&ADMIN_USER, &ADMIN_USER_ROOM),
        (&ADMIN_USER, &EMAIL),
        (&TEAM_MEMBER, &TEAM_MEMBER_USER),
        (&TEAM_MEMBER, &USER_REF),
        (&VIDEO_CONFERENCE, &VIDEO_CONF_USER_ENTRY),
        (&VIDEO_CONFERENCE, &VIDEO_CONF_MESSAGES),
        (&VIDEO_CONFERENCE, &VIDEO_CONF_CAPABILITIES),
        (&VIDEO_CONFERENCE, &USER_REF),
        (&READ_RECEIPT, &USER_REF),
        (&JOINABLE_CALL, &USER_REF),
        (&VISITOR, &VISITOR_EMAIL),
        (&VISITOR, &VISITOR_PHONE),
        (&VISITOR, &LAST_CHAT),
        (&CONTACT, &CONTACT_CHANNEL_TABLE),
        (&CONTACT, &CONTACT_VISITOR),
        (&CONTACT, &OMNICHANNEL_SOURCE),
        (&CONTACT, &VISITOR_EMAIL),
        (&CONTACT, &VISITOR_PHONE),
        (&CONTACT, &LAST_CHAT),
        (&CONTACT_CHANNEL, &OMNICHANNEL_SOURCE),
        (&LIVECHAT_AGENT, &EMAIL),
        (&TEAM, &USER_REF),
        (&RAW_USER_WITHOUT_KEY, &RAW_E2E),
        (&REPORT_USER, &EMAIL),
        (&REPORTED_MESSAGES_ROW, &REPORT_ROOM),
        (&USER_REPORTS_ROW, &REPORT_USER_ENTRY),
        (&USER_REPORTS_ROW, &EMAIL),
        (&REPORTED_MESSAGE, &REPORT_ROOM),
        (&REPORTED_MESSAGE, &MESSAGE_TABLE),
        (&MODERATION_REPORT, &REPORT_USER_ENTRY),
        (&MODERATION_REPORT, &REPORT_ROOM),
        (&MODERATION_REPORT, &MESSAGE_TABLE),
        (&FILE_ITEM, &USER_REF),
    ] {
        assert!(
            p.tables().iter().any(|r| std::ptr::eq(*r, t)),
            "{} {}",
            p.name,
            t.name
        );
    }
    // The display variants, each through its own table (commit 6b).
    let variants: &[(&'static [&'static str], &Table)] = &[
        (
            fields_by(|r| {
                let _ = UserSummary::deserialize(r);
            }),
            &USER_SUMMARY_TABLE,
        ),
        (fields::<MemberSubscription>(), &MEMBER_SUBSCRIPTION),
        (
            fields_by(|r| {
                let _ = VideoConfUser::deserialize(r);
            }),
            &VIDEO_CONF_USER_TABLE,
        ),
        (
            fields_by(|r| {
                let _ = AdminUser::deserialize(r);
            }),
            &ADMIN_USER_TABLE,
        ),
        (fields::<AdminUserRoom>(), &ADMIN_USER_ROOM),
        (
            fields_by(|r| {
                let _ = AdminRoom::deserialize(r);
            }),
            &ADMIN_ROOM_TABLE,
        ),
        (
            fields_by(|r| {
                let _ = TeamMember::deserialize(r);
            }),
            &TEAM_MEMBER_TABLE,
        ),
        (fields::<TeamMemberUser>(), &TEAM_MEMBER_USER),
        (
            fields_by(|r| {
                let _ = RoomSummary::deserialize(r);
            }),
            &ROOM_SUMMARY_TABLE,
        ),
        (
            fields_by(|r| {
                let _ = RoomParent::deserialize(r);
            }),
            &ROOM_PARENT_TABLE,
        ),
        (
            fields_by(|r| {
                let _ = TeamAutocompleteItem::deserialize(r);
            }),
            &TEAM_AUTOCOMPLETE_TABLE,
        ),
        (
            fields_by(|r| {
                let _ = UserInRole::deserialize(r);
            }),
            &USER_IN_ROLE_TABLE,
        ),
        // The member-written records (commit 6d). `JoinableCall.participants`
        // is a list of `Value`: only its top table is checked.
        (
            fields_by(|r| {
                let _ = VideoConference::deserialize(r);
            }),
            &VIDEO_CONFERENCE_TABLE,
        ),
        (
            fields_by(|r| {
                let _ = VideoConfUser::deserialize(r);
            }),
            &VIDEO_CONF_USER_ENTRY,
        ),
        (fields::<VideoConfMessages>(), &VIDEO_CONF_MESSAGES),
        (fields::<VideoConfCapabilities>(), &VIDEO_CONF_CAPABILITIES),
        (
            fields_by(|r| {
                let _ = ReadReceipt::deserialize(r);
            }),
            &READ_RECEIPT_TABLE,
        ),
        (
            fields_by(|r| {
                let _ = JoinableCall::deserialize(r);
            }),
            &JOINABLE_CALL_TABLE,
        ),
        (
            fields_by(|r| {
                let _ = LivechatVisitor::deserialize(r);
            }),
            &VISITOR_TABLE,
        ),
        (fields::<VisitorEmail>(), &VISITOR_EMAIL),
        (fields::<VisitorPhone>(), &VISITOR_PHONE),
        (fields::<LastChat>(), &LAST_CHAT),
        (
            fields_by(|r| {
                let _ = Contact::deserialize(r);
            }),
            &CONTACT_TABLE,
        ),
        (
            fields_by(|r| {
                let _ = ContactChannel::deserialize(r);
            }),
            &CONTACT_CHANNEL_TABLE,
        ),
        (fields::<ContactVisitor>(), &CONTACT_VISITOR),
        (fields::<OmnichannelSource>(), &OMNICHANNEL_SOURCE),
        (
            fields_by(|r| {
                let _ = LivechatAgent::deserialize(r);
            }),
            &LIVECHAT_AGENT_TABLE,
        ),
        (
            fields_by(|r| {
                let _ = Team::deserialize(r);
            }),
            &TEAM_TABLE,
        ),
        (
            fields::<crate::rest::RawUserWithoutKey>(),
            &RAW_USER_WITHOUT_KEY_TABLE,
        ),
        (fields::<crate::rest::RawE2e>(), &RAW_E2E),
        // The directory's rows (commit 6b-3).
        (
            fields_by(|r| {
                let _ = crate::models::DirectoryEntry::deserialize(r);
            }),
            &DIRECTORY_ENTRY_TABLE,
        ),
        // A room's uploaded files (commit 9d).
        (
            fields_by(|r| {
                let _ = crate::models::FileItem::deserialize(r);
            }),
            &FILE_ITEM_TABLE,
        ),
        (fields::<ReportRoom>(), &REPORT_ROOM),
        (
            fields_by(|r| {
                let _ = ReportUser::deserialize(r);
            }),
            &REPORT_USER_TABLE,
        ),
        (
            fields_by(|r| {
                let _ = ReportUser::deserialize(r);
            }),
            &REPORT_USER_ENTRY,
        ),
        (
            fields_by(|r| {
                let _ = ReportedMessagesRow::deserialize(r);
            }),
            &REPORTED_MESSAGES_ROW_TABLE,
        ),
        (
            fields_by(|r| {
                let _ = UserReportsRow::deserialize(r);
            }),
            &USER_REPORTS_ROW_TABLE,
        ),
        (
            fields_by(|r| {
                let _ = ReportedMessage::deserialize(r);
            }),
            &REPORTED_MESSAGE_TABLE,
        ),
        (
            fields_by(|r| {
                let _ = ModerationReport::deserialize(r);
            }),
            &MODERATION_REPORT_TABLE,
        ),
    ];
    for (fields, table) in variants {
        assert!(!fields.is_empty(), "{}", table.name);
        for f in *fields {
            assert!(table.rule(f).is_some(), "{}: no rule for {f}", table.name);
        }
        for k in table.keys() {
            assert!(fields.contains(&k), "{}: {k} names no field", table.name);
        }
    }
    // Through the trait the gate reads a `Value`: no field list.
    assert!(fields::<UserSummary>().is_empty() && fields::<AdminUser>().is_empty());
    assert!(fields::<TeamMember>().is_empty() && fields::<RoomParent>().is_empty());
    assert!(fields::<VideoConference>().is_empty() && fields::<ReadReceipt>().is_empty());
    assert!(fields::<JoinableCall>().is_empty() && fields::<LivechatVisitor>().is_empty());
    assert!(fields::<Contact>().is_empty() && fields::<ContactChannel>().is_empty());
    assert!(fields::<LivechatAgent>().is_empty() && fields::<Team>().is_empty());
    assert!(fields::<ReportUser>().is_empty() && fields::<ReportedMessagesRow>().is_empty());
    assert!(fields::<UserReportsRow>().is_empty() && fields::<ReportedMessage>().is_empty());
    assert!(fields::<ModerationReport>().is_empty());
    assert!(fields::<crate::models::FileItem>().is_empty());
}

/// Errors and refusals carry field names and lengths only.
#[test]
fn errors_carry_no_content() {
    let secret = format!("secret{}", "s".repeat(300));
    let e = from_value::<Gated<Room, RoomMarks>>(with(base_room(), "prid", json!(secret)), &ROOM)
        .unwrap_err();
    assert!(!format!("{e} {e:?}").contains("secret"));
    let e = from_value::<Gated<User, UserMarks>>(
        with(base_user(), "name", json!(["secretvalue"])),
        &USER,
    )
    .unwrap_err();
    assert!(matches!(e, GateError::Invalid(_)));
    assert!(!format!("{e} {e:?}").contains("secretvalue"));
}

/// A Head or Tail list given less room than its base is kept as `[]`: a
/// room is over its budget by at most the bases of its Head and Tail rules
/// (design §3.3.3). 1,000 waiting users of about 1 KB pass the budget, the
/// topic's length moves what they leave; `muted ["a"]` and `unmuted ["b"]`
/// then get less than their bases at some lengths.
#[test]
fn a_record_is_over_its_budget_by_at_most_its_list_bases() {
    let bases: u64 = ROOM_TABLE
        .rules
        .iter()
        .filter(|r| matches!(r.short, Short::Head | Short::Tail))
        .map(|r| (r.key.len() + VALUE_COST) as u64)
        .sum();
    let waiting: Vec<Value> = (0..1_000)
        .map(|i| json!({"userId": format!("{i:0>250}"), "ts": "2026-11-20T10:00:00.000Z"}))
        .collect();
    let mut v = base_room();
    v["usersWaitingForE2EKeys"] = json!(waiting);
    v["muted"] = json!(["a"]);
    v["unmuted"] = json!(["b"]);
    let mut most = 0u64;
    for len in (4_000..6_000).step_by(7) {
        v["topic"] = json!("t".repeat(len));
        let (out, w) = walk_ref::<RoomMarks>(&v, &ROOM).unwrap();
        let weight = u64::from(w.weight);
        assert!(weight <= ROOM.budget as u64 + bases, "{len}: {weight}");
        assert!(out["muted"].is_array() && out["unmuted"].is_array());
        most = most.max(weight.saturating_sub(ROOM.budget as u64));
    }
    assert!(most > 0, "never over the budget");
}

/// A user's `settings.profile` is not read: a profile of 2,700 nulls
/// (within the 16 KiB its old rule allowed, about 700 KB of weight) costs
/// nothing and is not kept.
#[test]
fn an_unread_profile_costs_nothing() {
    let profile = json!(vec![Value::Null; 2_700]);
    let plain = with(base_user(), "settings", json!({"preferences": {"p": 1}}));
    let mut heavy = plain.clone();
    heavy["settings"]["profile"] = profile;
    let (out, marks, weight) = user(&heavy);
    assert!(marks.is_empty(), "{marks:?}");
    assert!(out["settings"].get("profile").is_none());
    assert_eq!(weight, user(&plain).2);
}

/// A decrypted payload carries its gate weight, which its equality ignores.
#[test]
fn a_decrypted_payload_carries_its_weight() {
    let v = json!({"msg": "m".repeat(5_000), "attachments": [{"text": "t"}]});
    let (_, _, weight) = plaintext(&v);
    let d = DecryptedMessage::from_value(&v).unwrap();
    assert_eq!(d.weight, weight);
    assert!(d.weight > 5_000);
    let mut other = d.clone();
    other.weight = 0;
    assert_eq!(other, d);
}
