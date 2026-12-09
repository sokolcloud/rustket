//! Tests of the display variants (commit 6b): their tables, their gates, and
//! the containers that hold them.
#![allow(clippy::unwrap_used)]

use serde_json::{Value, json};

use super::rules::{extend_for_tests, shares_named};
use super::*;
use crate::models::admin::{AdminRoom, AdminUser, UserInRole};
use crate::models::{
    Presence, RoomInfoExtended, RoomParent, RoomSummary, SpotlightResult, TeamAutocompleteItem,
    TeamMember, UserStatus, UserSummary, VideoConfUser, VideoConference, lenient,
};

const MIB: usize = 1 << 20;

fn long_id() -> String {
    "i".repeat(MAX_ID + 45)
}

fn ends_cut(s: &str, max_chars: usize) {
    assert_eq!(s.chars().count(), max_chars, "{} chars", s.chars().count());
    assert!(s.ends_with(text::ELLIPSIS));
}

// ===== A0: `extend` =====

const fn rule(key: &'static str) -> Rule {
    Rule::new(key, key, Class::Token, MAX_TOKEN, Slot::Opt)
}

const BASE: [Rule; 4] = [rule("a"), rule("b"), rule("c"), rule("d")];

/// The kept rules in the base's order (not `keep`'s), the replaced one in
/// its place, the extra keys after them; the left-out keys are absent.
#[test]
fn extend_adds_only_new_keys() {
    let t: [Rule; 4] = extend_for_tests(
        &BASE,
        &["c", "a", "d"],
        &[rule("c").slot(Slot::Lenient)],
        &[rule("x")],
    );
    let keys: Vec<&str> = t.iter().map(|r| r.key).collect();
    assert_eq!(keys, ["a", "c", "d", "x"]);
    assert_eq!(t[1].slot, Slot::Lenient);
    assert_eq!(t[0].slot, Slot::Opt);
    assert!(t.iter().all(|r| !r.omit));
}

#[test]
#[should_panic]
fn extend_refuses_an_extra_key_of_its_base() {
    let _: [Rule; 2] = extend_for_tests(&BASE, &["a"], &[], &[rule("b")]);
}

#[test]
#[should_panic]
fn extend_refuses_a_count_that_is_not_kept_plus_extra() {
    let _: [Rule; 4] = extend_for_tests(&BASE, &["a", "b"], &[], &[rule("x")]);
}

#[test]
#[should_panic]
fn extend_refuses_a_replacement_of_a_key_not_kept() {
    let _: [Rule; 1] = extend_for_tests(&BASE, &["a"], &[rule("b")], &[]);
}

#[test]
#[should_panic]
fn extend_refuses_a_kept_key_not_in_its_base() {
    let _: [Rule; 2] = extend_for_tests(&BASE, &["a", "z"], &[], &[]);
}

#[test]
#[should_panic]
fn extend_refuses_a_key_kept_twice() {
    let _: [Rule; 2] = extend_for_tests(&BASE, &["a", "a"], &[], &[]);
}

#[test]
#[should_panic]
fn extend_refuses_a_key_replaced_twice() {
    let _: [Rule; 1] = extend_for_tests(
        &BASE,
        &["a"],
        &[rule("a").slot(Slot::Lenient), rule("a").slot(Slot::Any)],
        &[],
    );
}

#[test]
#[should_panic]
fn extend_refuses_an_extra_key_twice() {
    let _: [Rule; 3] = extend_for_tests(&BASE, &["a"], &[], &[rule("x"), rule("x")]);
}

/// The check behind the const assert of `rules.rs` (risk R1): a share whose
/// order names no trimmed list fails it; every profile passes.
#[test]
fn every_share_names_a_trimmed_list() {
    static T: Table = Table {
        name: "T",
        model: "T",
        rules: &[Rule::new("a", "a", Class::Prose, MAX_PROSE, Slot::Opt).order(2, Short::Keep)],
    };
    static P: Profile = Profile {
        name: "P",
        table: &T,
        budget: 1 << 20,
        shares: &[(2, 1 << 10)],
        pruned: None,
    };
    assert!(!shares_named(&P));
    for p in [
        &MESSAGE,
        &OUTBOX,
        &LAST_MESSAGE,
        &PLAINTEXT,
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
    ] {
        assert!(shares_named(p), "{}", p.name);
    }
}

// ===== A1: `UserSummary` =====

#[test]
fn user_summary_cuts_member_texts() {
    let v = json!({
        "_id": "u1",
        "username": "alice",
        "name": "n".repeat(MIB),
        "statusText": "s".repeat(64 << 10),
        "status": "away",
        "subscription": {"ts": "2026-01-02T03:04:05.000Z"},
        "outside": true,
    });
    let u: UserSummary = serde_json::from_value(v).unwrap();
    ends_cut(u.name.as_deref().unwrap(), MAX_LABEL);
    assert!(u.status_text.as_deref().unwrap().len() <= 512);
    assert_eq!(u.status, Some(UserStatus::Away));
    assert_eq!(u.outside, Some(true));
    assert_eq!(
        u.subscription.and_then(|s| s.ts).map(|d| d.to_iso()),
        Some("2026-01-02T03:04:05.000Z".to_owned())
    );
}

fn user(id: &str) -> Value {
    json!({"_id": id, "username": format!("user-{}", id.len()), "status": "online"})
}

/// `users.presence` and spotlight: a refused user (its `_id` over 255
/// bytes) or room drops out alone, counted as refused in a counted list.
#[test]
fn presence_page_keeps_others_when_one_user_is_refused() {
    let users = json!([user("a"), user(&long_id()), user("b")]);
    let p: Presence = serde_json::from_value(json!({"users": users, "full": true})).unwrap();
    let ids: Vec<&str> = p.users.iter().map(|u| u.id.as_str()).collect();
    assert_eq!(ids, ["a", "b"]);
    assert!(p.full);
    let c = lenient::counted::<UserSummary>(users);
    assert_eq!((c.items.len(), c.refused, c.dropped), (2, 1, 0));
}

#[test]
fn spotlight_keeps_others_when_one_entry_is_refused() {
    let room = |id: &str, prid: &str| json!({"_id": id, "t": "c", "name": id, "prid": prid});
    let s: SpotlightResult = serde_json::from_value(json!({
        "users": [user(&long_id()), user("u")],
        "rooms": [room("r1", &long_id()), room("r2", "p")],
    }))
    .unwrap();
    assert_eq!(s.users.len(), 1);
    assert_eq!(s.users[0].id, "u");
    assert_eq!(s.rooms.len(), 1);
    assert_eq!(s.rooms[0].id, "r2");
}

// ===== A2: `VideoConfUser` =====

#[test]
fn video_conf_user_keeps_call_fields() {
    let d = |s: u32| format!("2026-01-01T00:00:{s:02}.000Z");
    let u: VideoConfUser = serde_json::from_value(json!({
        "_id": "u1",
        "username": "alice",
        "name": "n".repeat(MIB),
        "avatarETag": 7,
        "ts": d(1),
        "joined": false,
        "joinedAt": d(2),
        "declined": true,
        "declinedAt": d(3),
        "leftAt": d(4),
        "ringingAt": d(5),
    }))
    .unwrap();
    ends_cut(u.name.as_deref().unwrap(), MAX_LABEL);
    assert_eq!(u.avatar_etag, None);
    assert_eq!((u.joined, u.declined), (Some(false), Some(true)));
    let iso = |x: Option<crate::RcDate>| x.map(|d| d.to_iso());
    assert_eq!(
        [
            iso(u.ts),
            iso(u.joined_at),
            iso(u.declined_at),
            iso(u.left_at),
            iso(u.ringing_at)
        ],
        [1, 2, 3, 4, 5].map(|s| Some(d(s)))
    );
}

/// `VideoConference.users`: a member refused for its id drops out alone;
/// no member is kept with an empty id.
#[test]
fn video_conference_drops_only_a_refused_user() {
    let c: VideoConference = serde_json::from_value(json!({
        "_id": "c1",
        "type": "videoconference",
        "rid": "r",
        "status": 1,
        "users": [{"_id": "a", "username": "a"}, {"_id": long_id(), "username": "x"}, {"_id": "b"}],
    }))
    .unwrap();
    let ids: Vec<&str> = c.users.iter().map(|u| u.id.as_str()).collect();
    assert_eq!(ids, ["a", "b"]);
}

// ===== A3: `AdminUser` =====

fn admin_user(rooms: usize) -> Value {
    let rooms: Vec<Value> = (0..rooms)
        .map(|i| json!({"_id": format!("s{i}"), "rid": format!("r{i}"), "name": format!("room{i}"), "t": "c"}))
        .collect();
    json!({"_id": "u1", "username": "bob", "name": "Bob", "active": true, "rooms": rooms})
}

#[test]
fn admin_user_rooms_capped_with_total() {
    assert_eq!(MAX_ADMIN_USER_ROOMS, 1_000);
    let u: AdminUser = serde_json::from_value(admin_user(12_000)).unwrap();
    assert_eq!(u.rooms.len(), MAX_ADMIN_USER_ROOMS);
    assert_eq!(u.rooms[0].id, "s0");
    assert_eq!(u.rooms[999].rid, "r999");
    assert_eq!(u.bounded.rooms_total, Some(12_000));
    // A list within the cap carries no total.
    let u: AdminUser = serde_json::from_value(admin_user(3)).unwrap();
    assert_eq!((u.rooms.len(), u.bounded.rooms_total), (3, None));
    assert!(u.bounded.is_empty());
}

/// The share, not the count, cuts heavy entries: what is kept weighs at
/// most the share, and the total counts every entry.
#[test]
fn admin_user_rooms_within_their_share() {
    let name = "n".repeat(MAX_NAME_LIST);
    let rooms: Vec<Value> = (0..900)
        .map(|i| json!({"_id": format!("s{i}"), "rid": "r", "name": name}))
        .collect();
    let mut v = json!({"_id": "u1", "rooms": rooms});
    let w = walk::<AdminUserMarks>(&mut v, &ADMIN_USER).unwrap();
    let kept = v["rooms"].as_array().unwrap().len();
    assert!(kept > 100 && kept < 900, "{kept}");
    assert_eq!(w.marks.rooms_total, Some(900));
    assert_eq!(ADMIN_USER.shares, [(7, 4 * MIB)]);
    assert!(walk::weight(&v["rooms"]) <= 4 * MIB as u64);
}

/// An entry whose `_id` or `rid` is over its bound is dropped, never kept
/// with an empty id; a malformed entry drops alone.
#[test]
fn admin_user_room_with_long_id_is_dropped_not_emptied() {
    let u: AdminUser = serde_json::from_value(json!({
        "_id": "u1",
        "rooms": [
            {"_id": long_id(), "rid": "r1"},
            {"_id": "s2", "rid": long_id()},
            {"_id": "s3", "rid": "r3", "unread": "x"},
            {"_id": "s4", "rid": "r4", "roles": ["owner", 5], "name": "n".repeat(MAX_NAME_LIST + 1)},
        ],
    }))
    .unwrap();
    assert_eq!(u.rooms.len(), 1);
    let r = &u.rooms[0];
    assert_eq!((r.id.as_str(), r.rid.as_str()), ("s4", "r4"));
    assert_eq!(r.roles, ["owner"]);
    assert_eq!(r.name, None);
    // The two rooms left out for their ids are counted as not shown (the
    // malformed entry is not a room the model would have read).
    assert_eq!(u.bounded.rooms_total, Some(3));
}

#[test]
fn admin_user_reason_cut_marked() {
    let mut v = admin_user(0);
    v["reason"] = json!("r".repeat(MIB));
    v["bio"] = json!("b".repeat(MIB));
    let u: AdminUser = serde_json::from_value(v).unwrap();
    assert!(u.reason.as_deref().unwrap().len() <= 4 << 10);
    assert!(u.bounded.reason_cut);
    assert!(u.bio.as_deref().unwrap().len() <= 4 << 10);
    assert!(u.bounded.user.bio_cut);
    assert!(!u.bounded.user.status_text_cut);
}

/// `customFields` are kept whole up to their cap, after the rooms; over it
/// they are dropped with their mark and the rest stays.
#[test]
fn admin_user_custom_fields_capped() {
    let mut v = admin_user(10);
    let fields: serde_json::Map<String, Value> = (0..200)
        .map(|i| (format!("f{i}"), json!("v".repeat(1 << 10))))
        .collect();
    v["customFields"] = Value::Object(fields.clone());
    let u: AdminUser = serde_json::from_value(v).unwrap();
    assert_eq!(u.custom_fields, Some(Value::Object(fields)));
    assert_eq!(u.rooms.len(), 10);
    assert!(u.bounded.is_empty());

    let mut v = admin_user(10);
    v["customFields"] = json!({"f": "c".repeat(MAX_CUSTOM_FIELDS_WEIGHT as usize)});
    v["bio"] = json!("b".repeat(MIB));
    let u: AdminUser = serde_json::from_value(v).unwrap();
    assert_eq!(u.custom_fields, None);
    assert!(u.bounded.user.custom_fields_dropped);
    assert!(u.bounded.user.bio_cut);
    assert_eq!(u.rooms.len(), 10);
}

fn roles(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("role{i}")).collect()
}

/// `AdminUser.roles` keeps up to 1,000 roles, and marks a list that lost an
/// entry (the count, or a role over its bound); USER's rule is unchanged.
#[test]
fn admin_user_roles_marked_when_cut() {
    let mut v = admin_user(0);
    v["roles"] = json!(roles(70));
    let u: AdminUser = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(u.roles, roles(70));
    assert!(u.bounded.is_empty());
    // USER's own rule still keeps 64, unmarked.
    let mut w = v;
    let marks = walk::<UserMarks>(&mut w, &USER).unwrap().marks;
    assert_eq!(w["roles"].as_array().unwrap().len(), 64);
    assert!(marks.is_empty());

    let mut v = admin_user(0);
    v["roles"] = json!(roles(1_200));
    let u: AdminUser = serde_json::from_value(v).unwrap();
    assert_eq!(u.roles, roles(1_000));
    assert!(u.bounded.roles_cut);

    let mut v = admin_user(0);
    v["roles"] = json!(["user", "r".repeat(MAX_TOKEN + 1), "admin"]);
    let u: AdminUser = serde_json::from_value(v).unwrap();
    assert_eq!(u.roles, ["user", "admin"]);
    assert!(u.bounded.roles_cut);
    assert!(!u.bounded.email_dropped);
}

/// An e-mail entry dropped for its address marks the list.
#[test]
fn admin_user_email_dropped_marked() {
    let long = format!("{}@example.com", "a".repeat(300));
    let mut v = admin_user(0);
    v["emails"] =
        json!([{"address": long, "verified": true}, {"address": "b@x.io", "verified": false}]);
    let u: AdminUser = serde_json::from_value(v).unwrap();
    assert_eq!(u.emails.len(), 1);
    assert_eq!(u.emails[0].address, "b@x.io");
    assert!(u.bounded.email_dropped);
    assert!(!u.bounded.roles_cut);

    let mut v = admin_user(0);
    v["emails"] = json!([{"address": long, "verified": true}]);
    let u: AdminUser = serde_json::from_value(v).unwrap();
    assert!(u.emails.is_empty());
    assert!(u.bounded.email_dropped);

    let mut v = admin_user(0);
    v["emails"] = json!([{"address": "b@x.io", "verified": true}]);
    let u: AdminUser = serde_json::from_value(v).unwrap();
    assert_eq!(u.emails.len(), 1);
    assert!(u.bounded.is_empty());
}

/// Ordinary admin users read as the derived model, with no marks.
#[test]
fn admin_user_lenient_fields_stay_lenient() {
    let u: AdminUser = serde_json::from_value(json!({
        "_id": "u1",
        "roles": ["user", 5],
        "emails": [{"address": "a@b"}, 7],
        "status": 3,
        "active": "yes",
        "createdAt": [],
        "federated": "no",
    }))
    .unwrap();
    assert_eq!(u.roles, ["user"]);
    assert_eq!(u.emails.len(), 1);
    assert_eq!(
        (u.status, u.active, u.created_at, u.federated),
        (None, None, None, None)
    );
}

// ===== A4: `AdminRoom` =====

#[test]
fn admin_room_keeps_favorite_and_marks_cut_texts() {
    let muted: Vec<String> = (0..10_000).map(|i| format!("muted-user-{i:020}")).collect();
    let v = json!({
        "_id": "r1",
        "t": "c",
        "name": "general",
        "favorite": true,
        "topic": "t".repeat(MIB),
        "muted": muted,
        "usernames": ["a", 7, "b"],
    });
    let mut walked = v.clone();
    walk::<RoomMarks>(&mut walked, &ADMIN_ROOM).unwrap();
    let r: AdminRoom = serde_json::from_value(v).unwrap();
    assert_eq!(r.favorite, Some(true));
    assert!(r.topic.as_deref().unwrap().len() <= MAX_PROSE);
    assert!(r.bounded.topic_cut);
    // `muted` within its 256 KiB share: the newest kept, all counted.
    assert!(
        !r.muted.is_empty() && r.muted.len() < 5_000,
        "{}",
        r.muted.len()
    );
    assert_eq!(r.muted.last(), muted.last());
    assert_eq!(r.bounded.muted_total, Some(10_000));
    let rule = ADMIN_ROOM_TABLE.rule("muted").unwrap();
    assert!(walk::field_weight_for_tests(rule, &walked["muted"]) <= 256 << 10);
    assert_eq!(r.usernames, ["a", "b"]);
}

/// A bad element of `muted`, `uids` or `usernames` costs only that element
/// (the model's `lenient::vec`; the table's `Lenient` keeps the walk from
/// replacing the list); a list that is not an array reads as empty.
#[test]
fn admin_room_lists_keep_their_good_elements() {
    let r: AdminRoom = serde_json::from_value(json!({
        "_id": "r1", "t": "c", "name": "n",
        "muted": ["a", 5, "b"],
        "uids": ["u1", {}, "u2"],
        "usernames": ["x", null, "y"],
    }))
    .unwrap();
    assert_eq!(r.muted, ["a", "b"]);
    assert_eq!(r.uids, ["u1", "u2"]);
    assert_eq!(r.usernames, ["x", "y"]);
    for (k, bad) in [
        ("muted", json!("x")),
        ("uids", json!(5)),
        ("usernames", json!({})),
    ] {
        let mut v = json!({"_id": "r1", "t": "c", "name": "n"});
        v[k] = bad;
        let r: AdminRoom = serde_json::from_value(v).unwrap();
        assert!(r.muted.is_empty() && r.uids.is_empty() && r.usernames.is_empty());
    }
}

// ===== A5: `TeamMember` =====

fn member(id: Option<Value>) -> Value {
    let mut user = json!({"username": "u", "name": "U"});
    if let Some(id) = id {
        user["_id"] = id;
    }
    json!({"user": user, "roles": ["member"], "createdAt": "2026-01-01T00:00:00.000Z"})
}

/// A member without a usable `user._id` (absent, not a string, over 255
/// bytes, no `user` at all) is refused, never kept with an empty id.
#[test]
fn team_member_without_user_id_is_refused() {
    let page = json!([
        member(Some(json!("a"))),
        member(None),
        member(Some(json!("b"))),
    ]);
    let c = lenient::counted::<TeamMember>(page);
    let ids: Vec<&str> = c.items.iter().map(|m| m.user.id.as_str()).collect();
    assert_eq!(ids, ["a", "b"]);
    assert_eq!((c.refused, c.dropped), (1, 0));
    for bad in [
        member(Some(json!(long_id()))),
        member(Some(json!(7))),
        json!({"roles": []}),
        json!({"user": null}),
    ] {
        assert!(
            matches!(TeamMember::gate(bad), Err(GateError::Refused(_))),
            "refused"
        );
    }
}

/// A member that is not an object is malformed (dropped), not refused.
#[test]
fn team_member_not_an_object_is_invalid() {
    for bad in [
        json!("x"),
        json!(7),
        json!(null),
        json!([member(Some(json!("a")))]),
    ] {
        assert!(
            matches!(TeamMember::gate(bad), Err(GateError::Invalid(_))),
            "invalid"
        );
    }
    let c = lenient::counted::<TeamMember>(json!([member(Some(json!("a"))), "x", member(None)]));
    assert_eq!((c.items.len(), c.refused, c.dropped), (1, 1, 1));
}

#[test]
fn team_member_bounds_its_user() {
    let mut v = member(Some(json!("a")));
    v["user"]["name"] = json!("n".repeat(MIB));
    v["user"]["status"] = json!(5);
    v["createdBy"] = json!({"_id": long_id(), "username": "x"});
    let m: TeamMember = serde_json::from_value(v).unwrap();
    ends_cut(m.user.name.as_deref().unwrap(), MAX_LABEL);
    assert_eq!(m.user.status, None);
    assert_eq!(m.created_by, None);
    assert_eq!(m.roles, ["member"]);
}

// ===== A6 =====

#[test]
fn room_summary_through_its_table() {
    let r: RoomSummary = serde_json::from_value(
        json!({"_id": "r", "t": "p", "fname": "f".repeat(MIB), "usersCount": "x"}),
    )
    .unwrap();
    ends_cut(r.fname.as_deref().unwrap(), MAX_LABEL);
    assert_eq!(r.users_count, None);
}

#[test]
fn room_parent_through_its_table() {
    let r: RoomParent =
        serde_json::from_value(json!({"_id": "r", "t": "c", "fname": "f".repeat(MIB)})).unwrap();
    ends_cut(r.fname.as_deref().unwrap(), MAX_LABEL);
    assert!(serde_json::from_value::<RoomParent>(json!({"_id": long_id(), "t": "c"})).is_err());
}

/// `RoomInfoExtended.parent`: a refused parent is absent, the room stays.
#[test]
fn room_info_drops_only_a_refused_parent() {
    let i: RoomInfoExtended = serde_json::from_value(json!({
        "room": {"_id": "r", "t": "c"},
        "parent": {"_id": long_id(), "t": "c", "name": "p"},
    }))
    .unwrap();
    assert_eq!(i.room.id, "r");
    assert_eq!(i.parent, None);
}

#[test]
fn team_autocomplete_item_through_its_table() {
    let r: TeamAutocompleteItem = serde_json::from_value(
        json!({"_id": "r", "t": "c", "name": "n", "fname": "f".repeat(MIB), "teamId": "t"}),
    )
    .unwrap();
    ends_cut(r.fname.as_deref().unwrap(), MAX_LABEL);
    assert_eq!(r.team_id.as_deref(), Some("t"));
    let c = lenient::counted::<TeamAutocompleteItem>(json!([
        {"_id": "a", "t": "c", "teamId": long_id()},
        {"_id": "b", "t": "c"},
    ]));
    assert_eq!((c.items.len(), c.refused), (1, 1));
}

#[test]
fn user_in_role_through_its_table() {
    let u: UserInRole = serde_json::from_value(json!({
        "_id": "u",
        "name": "n".repeat(MIB),
        "emails": [{"address": "a@b", "verified": true}, 3],
        "createdAt": 5_000_000_000_000_000u64,
    }))
    .unwrap();
    ends_cut(u.name.as_deref().unwrap(), MAX_LABEL);
    assert_eq!(u.emails.len(), 1);
}

// ===== The captured fixtures =====

/// Each variant of the captured fixtures reads through its gate as through
/// the derived code, with no marks.
#[test]
fn variant_fixtures_pass_unchanged() {
    fn fixture(name: &str) -> Value {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name);
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }
    fn items(v: &Value, ptr: &str) -> Vec<Value> {
        match v.pointer(ptr).unwrap() {
            Value::Array(a) => a.clone(),
            x => vec![x.clone()],
        }
    }
    fn same<T, M>(
        file: &str,
        ptr: &str,
        p: &Profile,
        derived: fn(Value) -> serde_json::Result<T>,
    ) -> usize
    where
        T: serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
        M: Marks,
    {
        let all = items(&fixture(file), ptr);
        for x in &all {
            let gate: T = serde_json::from_value(x.clone()).unwrap();
            assert_eq!(gate, derived(x.clone()).unwrap(), "{file}{ptr}");
            let mut w = x.clone();
            let marks = walk::<M>(&mut w, p).unwrap().marks;
            assert!(marks.is_empty(), "{file}{ptr}: {marks:?}");
        }
        all.len()
    }
    let n = [
        same::<UserSummary, UserMarks>(
            "users_autocomplete.json",
            "/items",
            &USER_SUMMARY,
            UserSummary::deserialize,
        ),
        same::<UserSummary, UserMarks>(
            "room_members.json",
            "/members",
            &USER_SUMMARY,
            UserSummary::deserialize,
        ),
        same::<UserSummary, UserMarks>(
            "channels_members.json",
            "/members",
            &USER_SUMMARY,
            UserSummary::deserialize,
        ),
        same::<UserSummary, UserMarks>(
            "room_members_online.json",
            "/members",
            &USER_SUMMARY,
            UserSummary::deserialize,
        ),
        same::<UserSummary, UserMarks>(
            "users_presence.json",
            "/users",
            &USER_SUMMARY,
            UserSummary::deserialize,
        ),
        same::<UserSummary, UserMarks>(
            "spotlight.json",
            "/users",
            &USER_SUMMARY,
            UserSummary::deserialize,
        ),
        same::<RoomSummary, RoomMarks>(
            "rooms_autocomplete.json",
            "/items",
            &ROOM_SUMMARY,
            RoomSummary::deserialize,
        ),
        same::<RoomParent, RoomMarks>(
            "teams/rooms_info_team_child.json",
            "/parent",
            &ROOM_PARENT,
            RoomParent::deserialize,
        ),
        same::<TeamAutocompleteItem, RoomMarks>(
            "teams/teams_autocomplete.json",
            "/teams",
            &TEAM_AUTOCOMPLETE,
            TeamAutocompleteItem::deserialize,
        ),
        same::<TeamMember, UserMarks>(
            "teams/teams_members.json",
            "/members",
            &TEAM_MEMBER,
            TeamMember::deserialize,
        ),
        same::<AdminUser, AdminUserMarks>(
            "admin/users_list_by_status.json",
            "/users",
            &ADMIN_USER,
            AdminUser::deserialize,
        ),
        same::<AdminUser, AdminUserMarks>(
            "admin/users_info_rooms.json",
            "/user",
            &ADMIN_USER,
            AdminUser::deserialize,
        ),
        same::<AdminRoom, RoomMarks>(
            "admin/rooms_admin_rooms.json",
            "/rooms",
            &ADMIN_ROOM,
            AdminRoom::deserialize,
        ),
        same::<AdminRoom, RoomMarks>(
            "admin/rooms_admin_get_room.json",
            "",
            &ADMIN_ROOM,
            AdminRoom::deserialize,
        ),
        same::<UserInRole, UserMarks>(
            "admin/roles_get_users_in_role.json",
            "/users",
            &USER_IN_ROLE,
            UserInRole::deserialize,
        ),
    ];
    assert!(n.iter().all(|n| *n > 0), "{n:?}");
}
