//! Commit 6: `Room`, `Subscription`, `User` and `Inquiry` pass the gate on
//! every path (their `Deserialize` is it), their marks reach the model, and
//! a dropped link entry is marked only when it would show a card.
#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};

use super::*;
use crate::models::{
    Inquiry, Message, Room, ServiceVerdict, Subscription, User, own_service_verdict,
};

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

fn base_inquiry() -> Value {
    json!({
        "_id": "i1", "rid": "r1", "name": "Visitor", "status": "queued", "t": "l",
        "message": "hello", "ts": "2026-11-20T10:00:00.000Z",
        "v": {"_id": "v1", "username": "guest-1", "token": "tok"},
        "source": {"type": "widget"},
    })
}

fn net<T: serde::de::DeserializeOwned>(v: &Value) -> T {
    serde_json::from_value(v.clone()).unwrap()
}

/// The gate of `T` under `p`: the generic `Deserialize`, the in-place and the
/// copying walks give the same model; the cache round trip keeps it.
fn same_on_every_path<T>(v: &Value, p: &Profile) -> T
where
    T: Bounded + serde::de::DeserializeOwned + serde::Serialize + PartialEq + std::fmt::Debug,
{
    let a: T = net(v);
    let b = from_value::<T>(v.clone(), p).unwrap();
    let c = from_ref::<T>(v, p).unwrap();
    assert!(
        a == b,
        "{}: the network paths differ:\n{a:?}\n{b:?}",
        p.name
    );
    assert!(b == c, "{}: the in-place and copying walks differ", p.name);
    let cached = serde_json::to_value(&a).unwrap();
    let back = from_cache::<T>(cached, p).unwrap();
    assert_eq!(back, a, "{}: the cache read-back differs", p.name);
    a
}

#[test]
fn room_topic_over_64k_cut_and_marked() {
    let v = with(base_room(), "topic", json!("t".repeat(MAX_PROSE + 1)));
    let r: Room = same_on_every_path(&v, &ROOM);
    assert!(r.bounded.topic_cut, "{:?}", r.bounded);
    let topic = r.topic.as_deref().unwrap();
    assert!(topic.len() <= MAX_PROSE + 3 && topic.ends_with('…'));
    let cached = serde_json::to_value(&r).unwrap();
    assert_eq!(cached[MARKS_KEY], json!({"topicCut": true}));
    // At the bound: whole, no mark.
    let r: Room = net(&with(base_room(), "topic", json!("t".repeat(MAX_PROSE))));
    assert_eq!(r.topic.unwrap().len(), MAX_PROSE);
    assert!(r.bounded.is_empty());
}

/// The last message's marks live in `last_message.bounded`; the room's own
/// marks never hold them, so its cache row has no root mark object.
#[test]
fn room_last_message_marks_move_into_message() {
    let lm = with(base_msg(), "msg", json!("m".repeat(5_000)));
    let v = with(base_room(), "lastMessage", lm);
    let r: Room = same_on_every_path(&v, &ROOM);
    assert!(r.bounded.is_empty(), "{:?}", r.bounded);
    let light = r.last_message.as_deref().unwrap();
    assert_eq!(light.bounded.text_cut, Some(5_000));
    assert_eq!(light.msg.len(), 4 * 1024);
    let cached = serde_json::to_value(&r).unwrap();
    assert!(
        cached.get(MARKS_KEY).is_none(),
        "{:?}",
        cached.get(MARKS_KEY)
    );
    assert_eq!(cached["lastMessage"][MARKS_KEY]["textCut"], 5_000);
    // With a cut topic as well: each mark in its place.
    let v = with(v, "topic", json!("t".repeat(MAX_PROSE + 1)));
    let r: Room = same_on_every_path(&v, &ROOM);
    let cached = serde_json::to_value(&r).unwrap();
    assert_eq!(cached[MARKS_KEY], json!({"topicCut": true}));
    assert_eq!(cached["lastMessage"][MARKS_KEY]["textCut"], 5_000);
}

/// A room, subscription, user or inquiry whose own or placing id is over
/// 255 bytes or not a string is refused on every path, its text without
/// the value.
#[test]
fn room_id_over_255_refused() {
    let long = format!("SECRET{}", "p".repeat(250));
    let cases: [(Value, &[&str], &Profile); 4] = [
        (base_room(), &["_id", "prid", "teamId"], &ROOM),
        (base_sub(), &["_id", "rid"], &SUBSCRIPTION),
        (base_user(), &["_id"], &USER),
        (base_inquiry(), &["_id", "rid"], &INQUIRY),
    ];
    for (base, keys, p) in cases {
        for key in keys {
            for bad in [json!(long), json!(5)] {
                let v = with(base.clone(), key, bad);
                let e = match p.name {
                    "ROOM" => serde_json::from_value::<Room>(v.clone()).map(drop),
                    "SUBSCRIPTION" => serde_json::from_value::<Subscription>(v.clone()).map(drop),
                    "USER" => serde_json::from_value::<User>(v.clone()).map(drop),
                    _ => serde_json::from_value::<Inquiry>(v.clone()).map(drop),
                }
                .unwrap_err();
                assert!(is_refusal(&e), "{}.{key}: {e}", p.name);
                assert!(!e.to_string().contains("SECRET"));
            }
        }
    }
    // At 255 bytes: kept.
    let r: Room = net(&with(base_room(), "prid", json!("p".repeat(255))));
    assert_eq!(r.prid.unwrap().len(), 255);
}

#[test]
fn subscription_tunread_tail_kept() {
    let ids: Vec<String> = (0..1_200).map(|i| format!("t{i:05}")).collect();
    let v = with(base_sub(), "tunread", json!(ids));
    let s: Subscription = same_on_every_path(&v, &SUBSCRIPTION);
    let kept = s.tunread.as_ref().unwrap();
    assert_eq!(kept.len(), 1_000);
    assert_eq!((kept[0].as_str(), kept[999].as_str()), ("t00200", "t01199"));
    assert!(s.bounded.tunread_cut);
    assert_eq!(
        serde_json::to_value(&s).unwrap()[MARKS_KEY],
        json!({"tunreadCut": true})
    );
}

/// A cut nickname is its own mark: it never locks the name.
#[test]
fn user_name_and_nickname_marked_apart() {
    let long = "n".repeat(MAX_LABEL + 1);
    let u: User = same_on_every_path(&with(base_user(), "name", json!(long)), &USER);
    assert!(
        u.bounded.name_cut && !u.bounded.nickname_cut,
        "{:?}",
        u.bounded
    );
    let u: User = same_on_every_path(&with(base_user(), "nickname", json!(long)), &USER);
    assert!(
        u.bounded.nickname_cut && !u.bounded.name_cut,
        "{:?}",
        u.bounded
    );
    assert!(u.nickname.unwrap().ends_with('…'));
    assert_eq!(u.name.as_deref(), Some("Bob"));
}

/// Cut records keep their marks through the cache.
#[test]
fn room_sub_user_marks_roundtrip_from_cache() {
    let mut v = base_room();
    v["topic"] = json!("t".repeat(MAX_PROSE + 1));
    v["e2eKeyId"] = json!("k".repeat(MAX_KEY_ID + 1));
    v["tags"] = json!((0..300).map(|i| format!("tag{i}")).collect::<Vec<_>>());
    v["muted"] = json!((0..6_000).map(|i| format!("{i:0>60}")).collect::<Vec<_>>());
    v["lastMessage"] = with(base_msg(), "msg", json!("m".repeat(5_000)));
    let r: Room = same_on_every_path(&v, &ROOM);
    let b = &r.bounded;
    assert!(b.topic_cut && b.e2e_key_id_over && b.tags_cut, "{b:?}");
    assert_eq!(b.muted_total, Some(6_000));
    assert!(r.e2e_key_id.is_none());
    assert_eq!(r.tags.as_ref().unwrap().len(), 256);

    let mut v = with(
        with(base_sub(), "t", json!("d")),
        "name",
        json!(format!("{}, bob", "a".repeat(256))),
    );
    v["fname"] = json!("f".repeat(MAX_LABEL + 1));
    let s: Subscription = same_on_every_path(&v, &SUBSCRIPTION);
    assert!(
        s.bounded.name_over && s.bounded.fname_cut,
        "{:?}",
        s.bounded
    );
    assert_eq!(s.name, "");

    let mut v = base_user();
    v["username"] = json!("u".repeat(MAX_USERNAME + 1));
    v["bio"] = json!("b".repeat(4 * 1024 + 1));
    v["statusText"] = json!("s".repeat(513));
    let u: User = same_on_every_path(&v, &USER);
    let b = &u.bounded;
    assert!(b.username_over && b.bio_cut && b.status_text_cut, "{b:?}");
    assert!(u.username.is_none());
}

/// A forged `_rustketBounded` from the network is removed at every level:
/// only what the walk cut is marked.
#[test]
fn marks_never_from_network_room_sub_user() {
    let forged_room = json!({"nameOver": true, "customFieldsDropped": true, "mutedTotal": 9});
    let forged_msg = json!({"partHidden": true, "textCut": 9});
    let mut v = with(base_room(), MARKS_KEY, forged_room.clone());
    v["lastMessage"] = with(base_msg(), MARKS_KEY, forged_msg.clone());
    let r: Room = same_on_every_path(&v, &ROOM);
    assert!(r.bounded.is_empty(), "{:?}", r.bounded);
    assert!(r.last_message.as_ref().unwrap().bounded.is_empty());
    // With a real cut: that one only.
    v["topic"] = json!("t".repeat(MAX_PROSE + 1));
    let r: Room = same_on_every_path(&v, &ROOM);
    assert_eq!(
        serde_json::to_value(&r.bounded).unwrap(),
        json!({"topicCut": true})
    );
    assert!(r.last_message.as_ref().unwrap().bounded.is_empty());

    let v = with(base_sub(), MARKS_KEY, json!({"tunreadCut": true}));
    let s: Subscription = same_on_every_path(&v, &SUBSCRIPTION);
    assert!(s.bounded.is_empty());
    let v = with(v, "fname", json!("f".repeat(MAX_LABEL + 1)));
    let s: Subscription = same_on_every_path(&v, &SUBSCRIPTION);
    assert!(s.bounded.fname_cut && !s.bounded.tunread_cut);

    let v = with(base_user(), MARKS_KEY, json!({"nameCut": true}));
    let u: User = same_on_every_path(&v, &USER);
    assert!(u.bounded.is_empty());
    let v = with(v, "bio", json!("b".repeat(4 * 1024 + 1)));
    let u: User = same_on_every_path(&v, &USER);
    assert!(u.bounded.bio_cut && !u.bounded.name_cut);

    let v = with(
        base_inquiry(),
        "lastMessage",
        with(base_msg(), MARKS_KEY, forged_msg),
    );
    let i: Inquiry = net(&v);
    assert!(i.last_message.unwrap().bounded.is_empty());
}

/// Rustket's service room with `customFields` past their bounds: the gate
/// drops them, and the room is `Unreadable`, never "not a service room".
#[test]
fn service_room_with_dropped_fields_is_unreadable() {
    let uid = "U1";
    let fields =
        |pad: usize| json!({"rustketService": {"v": 1, "owner": uid}, "pad": "x".repeat(pad)});
    let room = |pad: usize| {
        json!({"_id": "S", "t": "p", "name": "rustket-sync-u1", "usersCount": 1,
            "u": {"_id": uid, "username": "me"}, "customFields": fields(pad)})
    };
    let sub = |pad: usize| {
        json!({"_id": "s", "rid": "S", "name": "rustket-sync-u1", "t": "p",
            "u": {"_id": uid, "username": "me"}, "roles": ["owner"], "open": false,
            "alert": false, "f": false, "customFields": fields(pad)})
    };
    let (r, s): (Room, Subscription) = (net(&room(10)), net(&sub(10)));
    assert!(r.service_verdict(uid).is_service() && s.service_verdict(uid).is_service());
    assert!(own_service_verdict(&s, &r, uid).is_service());

    let big = 300 * 1024;
    let (r, s): (Room, Subscription) = (net(&room(big)), net(&sub(big)));
    assert!(r.custom_fields.is_none() && r.bounded.custom_fields_dropped);
    assert!(s.custom_fields.is_none() && s.bounded.custom_fields_dropped);
    assert_eq!(r.service_verdict(uid), ServiceVerdict::Unreadable);
    assert_eq!(s.service_verdict(uid), ServiceVerdict::Unreadable);
    assert!(!r.is_service_room_of(uid) && !s.is_service_room_of(uid));
    let small_room: Room = net(&room(10));
    assert_eq!(
        own_service_verdict(&s, &small_room, uid),
        ServiceVerdict::Unreadable
    );
    assert!(!crate::models::is_own_service_room(&s, &small_room, uid));
    // Not of the shape: not a service room, whatever the fields.
    let other: Room = net(&with(room(big), "t", json!("c")));
    assert_eq!(other.service_verdict(uid), ServiceVerdict::NotService);
    assert_eq!(r.service_verdict("U2"), ServiceVerdict::NotService);
    // The mark survives the cache.
    let back = from_cache::<Room>(serde_json::to_value(&r).unwrap(), &ROOM).unwrap();
    assert_eq!(back.service_verdict(uid), ServiceVerdict::Unreadable);
}

/// The visitor's first message is cut; its last message's marks are in
/// `last_message.bounded`.
#[test]
fn inquiry_message_cut() {
    let v = with(base_inquiry(), "message", json!("m".repeat(2 << 20)));
    let i: Inquiry = same_on_every_path(&v, &INQUIRY);
    let m = i.message.as_deref().unwrap();
    assert!(m.len() <= MAX_PROSE + 3 && m.ends_with('…'), "{}", m.len());
    let i: Inquiry = net(&with(base_inquiry(), "name", json!("n".repeat(1_000))));
    assert_eq!(i.name.chars().count(), MAX_LABEL);
    assert!(i.name.ends_with('…'));
    let v = with(
        base_inquiry(),
        "lastMessage",
        with(base_msg(), "msg", json!("m".repeat(5_000))),
    );
    let i: Inquiry = same_on_every_path(&v, &INQUIRY);
    assert_eq!(i.last_message.unwrap().bounded.text_cut, Some(5_000));
    // An over-long agent id drops `defaultAgent`; a long visitor id `v`.
    let mut v = base_inquiry();
    v["defaultAgent"] = json!({"agentId": "a".repeat(256), "username": "agent"});
    v["v"] = json!({"_id": "v".repeat(256), "username": "guest"});
    let i: Inquiry = net(&v);
    assert!(i.default_agent.is_none());
    assert_eq!(i.v, Default::default());
}

/// A link entry dropped by the gate is marked only when the desktop would
/// draw it as a card: a title, a description or an image under the
/// preview's keys, or an image content type; the two site keys alone, a
/// blank title or a key no preview reads make none.
#[test]
fn url_shown_site_keys_only_not_shown() {
    let entry = |meta: Value| json!({"url": format!("https://e.org/{}", "u".repeat(MAX_URL)), "meta": meta});
    for (meta, shown) in [
        (json!({"ogSiteName": "Site"}), false),
        (
            json!({"ogSiteName": "Site", "oembedProviderName": "P"}),
            false,
        ),
        (json!({"ogTitle": "  "}), false),
        (json!({"fbAppId": "123"}), false),
        (json!({"ogTitle": "Title"}), true),
        (json!({"description": "D"}), true),
        (json!({"twitterImageSrc": "https://e.org/i.png"}), true),
    ] {
        let v = with(
            base_msg(),
            "urls",
            json!([entry(meta.clone()), {"url": "https://ok"}]),
        );
        let m: Message = net(&v);
        assert_eq!(m.urls.as_ref().unwrap().len(), 1);
        assert_eq!(m.bounded.part_hidden, shown, "{meta}");
    }
}

/// A stored mark the walked record contradicts is not this row's (a forged
/// or damaged cache row) where it would add an action or stop sending: a
/// muted or unmuted total without its list or not above its kept length,
/// `e2e_key_id_over` beside a key id. Real cuts keep theirs.
#[test]
fn cached_totals_and_kid_mark_fit_the_walked_room() {
    let cached = |v: Value| -> Room { from_cache(v, &ROOM).unwrap() };
    let mut v = with(base_room(), "ro", json!(true));
    v["unmuted"] = json!(["bob"]);
    v["muted"] = json!(["eve"]);
    let r = cached(with(
        v.clone(),
        MARKS_KEY,
        json!({"unmutedTotal": 1, "mutedTotal": 1}),
    ));
    assert_eq!(
        (r.bounded.muted_total, r.bounded.unmuted_total),
        (None, None)
    );
    let r = cached(with(
        base_room(),
        MARKS_KEY,
        json!({"unmutedTotal": 999, "mutedTotal": 999}),
    ));
    assert_eq!(
        (r.bounded.muted_total, r.bounded.unmuted_total),
        (None, None),
        "no list, no total"
    );
    let r = cached(with(v, MARKS_KEY, json!({"unmutedTotal": 5})));
    assert_eq!(r.bounded.unmuted_total, Some(5), "above the kept list");
    let v = with(base_room(), "e2eKeyId", json!("k1"));
    let r = cached(with(
        v,
        MARKS_KEY,
        json!({"e2eKeyIdOver": true, "topicCut": true}),
    ));
    assert!(
        !r.bounded.e2e_key_id_over && r.bounded.topic_cut,
        "{:?}",
        r.bounded
    );
    assert_eq!(r.e2e_key_id.as_deref(), Some("k1"));
    // The marks of real cuts survive the cache.
    let mut v = base_room();
    v["e2eKeyId"] = json!("k".repeat(MAX_KEY_ID + 1));
    v["muted"] = json!((0..6_000).map(|i| format!("{i:0>60}")).collect::<Vec<_>>());
    let r: Room = same_on_every_path(&v, &ROOM);
    assert!(r.bounded.e2e_key_id_over && r.bounded.muted_total == Some(6_000));
}

/// A stored "dropped" mark beside the key it says was dropped is not the
/// row's, on every record; without the key it stays.
#[test]
fn cached_drop_marks_fit_the_walked_record() {
    let room = with(
        with(base_room(), "customFields", json!({"a": 1})),
        "livechatData",
        json!({"b": 2}),
    );
    let forged =
        json!({"nameOver": true, "customFieldsDropped": true, "livechatDataDropped": true});
    let r: Room = from_cache(with(room, MARKS_KEY, forged.clone()), &ROOM).unwrap();
    assert!(r.bounded.is_empty(), "{:?}", r.bounded);
    let mut bare = base_room();
    bare.as_object_mut().unwrap().remove("name");
    let r: Room = from_cache(with(bare, MARKS_KEY, forged), &ROOM).unwrap();
    assert!(
        r.bounded.name_over && r.bounded.custom_fields_dropped && r.bounded.livechat_data_dropped
    );
    let sub = with(base_sub(), "customFields", json!({"a": 1}));
    let marks = json!({"nameOver": true, "customFieldsDropped": true});
    let s: Subscription = from_cache(with(sub, MARKS_KEY, marks.clone()), &SUBSCRIPTION).unwrap();
    assert!(s.bounded.is_empty(), "{:?}", s.bounded);
    let s: Subscription = from_cache(
        with(with(base_sub(), "name", json!("")), MARKS_KEY, marks),
        &SUBSCRIPTION,
    )
    .unwrap();
    assert!(s.bounded.name_over && s.bounded.custom_fields_dropped);
    let user = with(base_user(), "customFields", json!({"a": 1}));
    let marks = json!({"usernameOver": true, "customFieldsDropped": true, "nameCut": true});
    let u: User = from_cache(with(user, MARKS_KEY, marks), &USER).unwrap();
    assert!(!u.bounded.username_over && !u.bounded.custom_fields_dropped && u.bounded.name_cut);
    // Without the key, the user's mark stays.
    assert!(base_user().get("customFields").is_none());
    let u: User = from_cache(
        with(base_user(), MARKS_KEY, json!({"customFieldsDropped": true})),
        &USER,
    )
    .unwrap();
    assert!(u.bounded.custom_fields_dropped);
}

// ===== 6b-2: totals need their list (B5), `md_dropped` (B6) =====

/// A paragraph of `n` plain texts of 100 bytes: `3n + 2` values.
fn plain_md(n: usize) -> Value {
    let value: Vec<Value> = (0..n)
        .map(|i| json!({"type": "PLAIN_TEXT", "value": format!("{i:0>100}")}))
        .collect();
    json!([{"type": "PARAGRAPH", "value": value}])
}

/// A stored replies or starred total whose list the walked message does not
/// have is not the row's: it is dropped. With the list present (even empty)
/// and shorter, it stays.
#[test]
fn cached_total_without_its_list_is_dropped() {
    let marks = json!({"repliesTotal": 9, "starredTotal": 4});
    let m: Message = from_cache(with(base_msg(), MARKS_KEY, marks.clone()), &MESSAGE).unwrap();
    assert_eq!(
        (m.bounded.replies_total, m.bounded.starred_total),
        (None, None)
    );
    let mut v = with(base_msg(), MARKS_KEY, marks);
    v["replies"] = json!([]);
    v["starred"] = json!([{"_id": "u1"}]);
    let m: Message = from_cache(v, &MESSAGE).unwrap();
    assert_eq!(
        (m.bounded.replies_total, m.bounded.starred_total),
        (Some(9), Some(4))
    );
}

/// A stored reaction total stays only when the walked reaction has its
/// `usernames` and they are fewer than the total.
#[test]
fn cached_reaction_total_needs_usernames() {
    let marks = json!({"reactionTotals": {":x:": 7, ":y:": 7}});
    let mut v = with(base_msg(), MARKS_KEY, marks);
    v["reactions"] = json!({":x:": {"names": []}, ":y:": {"usernames": []}});
    let m: Message = from_cache(v, &MESSAGE).unwrap();
    assert_eq!(
        m.bounded.reaction_totals,
        [(":y:".to_owned(), 7)].into(),
        "{:?}",
        m.bounded
    );
}

/// The budget can cut a membership list to `[]`: the list stays, so its
/// total does, on every path and through the cache. Here one reaction of
/// 10,000 long user names takes the shared 2 MiB, and no reply id fits in
/// what it leaves.
#[test]
fn walked_empty_list_keeps_total() {
    let users: Vec<String> = (0..10_000).map(|i| format!("{i:0>250}")).collect();
    let mut v = base_msg();
    v["reactions"] = json!({":x:": {"usernames": users}});
    v["replies"] = json!((0..3).map(|i| format!("{i:0>255}")).collect::<Vec<_>>());
    let m: Message = same_on_every_path(&v, &MESSAGE);
    assert_eq!(m.replies.as_deref(), Some(&[][..]));
    assert_eq!(m.bounded.replies_total, Some(3));
    assert!(m.bounded.reaction_totals.get(":x:") == Some(&10_000));
}

/// The budget drops a body tree past what the message has left: the
/// message notes it (`md_dropped`), on every path and through the cache.
/// The text and a reaction of 10,000 long names take 3 MiB of the budget
/// (the capped `content` takes none of it).
#[test]
fn md_dropped_by_budget_is_marked() {
    let mut v = with(base_msg(), "msg", json!("a".repeat(MAX_TEXT)));
    v["content"] = json!({"algorithm": "rc.v1.aes-sha2", "ciphertext": "c".repeat(MAX_TEXT - 64)});
    let users: Vec<String> = (0..10_000).map(|i| format!("{i:0>250}")).collect();
    v["reactions"] = json!({":x:": {"usernames": users}});
    v["md"] = plain_md(8_000);
    assert!(crate::models::md::within_limits(&v["md"]));
    let m: Message = same_on_every_path(&v, &MESSAGE);
    assert!(m.md.is_none());
    assert_eq!(m.msg.len(), MAX_TEXT);
    assert!(m.content.is_some());
    assert!(m.bounded.md_dropped, "{:?}", m.bounded);
    assert_eq!(m.bounded.text_cut, None);
    // With room left the tree stays and nothing is noted.
    v.as_object_mut().unwrap().remove("reactions");
    let m: Message = same_on_every_path(&v, &MESSAGE);
    assert!(m.md.is_some() && !m.bounded.md_dropped);
}

/// A body tree that fails to normalize (over its node count) is dropped and
/// noted; an attachment's tree that fails is dropped without the note.
#[test]
fn md_failed_normalize_is_marked() {
    let v = with(base_msg(), "md", plain_md(9_000));
    assert!(!crate::models::md::within_limits(&v["md"]));
    let m: Message = same_on_every_path(&v, &MESSAGE);
    assert!(m.md.is_none());
    assert!(m.bounded.md_dropped, "{:?}", m.bounded);
    let v = with(
        base_msg(),
        "attachments",
        json!([{"text": "a", "md": plain_md(9_000)}]),
    );
    let m: Message = same_on_every_path(&v, &MESSAGE);
    assert!(m.attachments.unwrap()[0].md.is_none());
    assert!(!m.bounded.md_dropped, "{:?}", m.bounded);
}

/// A cut `msg` drops `md` and shows plain with its note: no `md_dropped`,
/// also when the tree failed to normalize first.
#[test]
fn md_dropped_not_set_on_text_cut() {
    let long = with(base_msg(), "msg", json!("a".repeat(MAX_TEXT + 1)));
    for md in [plain_md(1), plain_md(9_000)] {
        let v = with(long.clone(), "md", md);
        let m: Message = same_on_every_path(&v, &MESSAGE);
        assert!(m.md.is_none());
        assert!(m.bounded.text_cut.is_some());
        assert!(!m.bounded.md_dropped, "{:?}", m.bounded);
    }
}

/// A stored `md_dropped` beside a tree, or beside a cut text, is not the
/// row's; without either it stays. A room's light last message never has
/// it.
#[test]
fn cached_md_dropped_with_md_present_is_cleared() {
    let marks = json!({"mdDropped": true});
    let tree = json!([{"type": "PARAGRAPH", "value": [{"type": "PLAIN_TEXT", "value": "hello"}]}]);
    let v = with(with(base_msg(), "md", tree), MARKS_KEY, marks.clone());
    let m: Message = from_cache(v, &MESSAGE).unwrap();
    assert!(!m.bounded.md_dropped);
    let v = with(
        base_msg(),
        MARKS_KEY,
        json!({"mdDropped": true, "textCut": 5_000_000}),
    );
    let m: Message = from_cache(v, &MESSAGE).unwrap();
    assert!(!m.bounded.md_dropped && m.bounded.text_cut == Some(5_000_000));
    let m: Message = from_cache(with(base_msg(), MARKS_KEY, marks.clone()), &MESSAGE).unwrap();
    assert!(m.bounded.md_dropped);
    let mut room = base_room();
    room["lastMessage"] = with(base_msg(), MARKS_KEY, marks);
    let r: Room = from_cache(room, &ROOM).unwrap();
    let light = r.last_message.as_deref().unwrap();
    assert!(light.md.is_none() && !light.bounded.md_dropped);
}
