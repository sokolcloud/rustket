//! Tests of the member-written records outside the main ones (commit 6d):
//! their tables, their gates, the containers that hold them, and the
//! corpus of their fixtures.
#![allow(clippy::unwrap_used)]

use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::rules::{
    CALL_MEMBER_WEIGHT, CALL_MEMBERS_SHARE, CONTACT_CHANNELS_SHARE, REPORT_ROOM_WEIGHT,
    REPORT_ROOMS_SHARE,
};
use super::*;
use crate::models::admin::{
    ModerationReport, ReportUser, ReportedMessage, ReportedMessagesRow, UserReportsRow,
};
use crate::models::{
    Contact, ContactChannel, ContactVisitor, JoinableCall, LivechatAgent, ReadReceipt, Team,
    TeamListItem, TeamType, UserTeam, VideoConference, Visitor,
};

const MIB: usize = 1 << 20;

fn long_id() -> String {
    "i".repeat(MAX_ID + 45)
}

fn ends_cut(s: &str, max_chars: usize) {
    assert_eq!(s.chars().count(), max_chars, "{} chars", s.chars().count());
    assert!(s.ends_with(text::ELLIPSIS));
}

const DATE: &str = "2026-11-08T00:00:00.000Z";

/// A call member as the server writes it (`IVideoConferenceUser`), with
/// every field of its table set.
fn member(i: usize) -> Value {
    json!({
        "_id": format!("m{i}"),
        "username": format!("user{i}"),
        "name": format!("User Name {i}"),
        "avatarETag": "aB3dE5fG7hJ9kL1mN",
        "ts": DATE,
        "joined": true,
        "joinedAt": DATE,
        "declined": false,
        "declinedAt": DATE,
        "leftAt": DATE,
        "leftReason": "reported",
        "lastSeenAt": DATE,
        "ringingAt": DATE,
    })
}

/// A call with every field set, as `video-conference.info` answers.
fn call(users: Vec<Value>) -> Value {
    json!({
        "_id": "call1",
        "type": "videoconference",
        "rid": "r1",
        "status": 1,
        "users": users,
        "messages": {"started": "m1", "ended": "m2"},
        "url": "https://meet.example/x",
        "createdBy": {"_id": "u1", "username": "alice", "name": "Alice"},
        "createdAt": DATE,
        "endedBy": {"_id": "u2", "username": "bob", "name": "Bob"},
        "endedAt": DATE,
        "providerName": "jitsi",
        "ringing": true,
        "discussionRid": "d1",
        "title": "Weekly",
        "anonymousUsers": 2,
        "capabilities": {"mic": true, "cam": false, "title": true, "persistentChat": false, "embedded": false},
        "chatAccess": {"rid": "r1", "membersWithoutAccess": [], "canInvite": false},
        "success": true,
    })
}

fn gate<T: DeserializeOwned>(v: Value) -> T {
    serde_json::from_value(v).unwrap()
}

// ===== T1: `VideoConference` =====

/// A 1 MiB title is cut to 300 characters, a `url` over its bound is left
/// out and a `providerName` over its bound is empty; every other field
/// reads as the derived code reads it.
#[test]
fn video_conference_cuts_title_and_keeps_call_fields() {
    let mut v = call(vec![member(0), member(1)]);
    v["title"] = json!("t".repeat(MIB));
    v["url"] = json!(format!("https://meet.example/{}", "u".repeat(MAX_URL)));
    v["providerName"] = json!("p".repeat(MAX_TOKEN + 1));
    let c: VideoConference = gate(v.clone());
    let title = c.title.clone().unwrap();
    ends_cut(&title, MAX_LABEL);
    assert_eq!(c.url, None);
    assert_eq!(c.provider_name, "");
    v["title"] = json!(title);
    v["url"] = Value::Null;
    v["providerName"] = json!("");
    assert_eq!(c, VideoConference::deserialize(v).unwrap());
}

/// Past [`MAX_CALL_MEMBERS`] the newest members are kept (the tail).
#[test]
fn video_conference_keeps_the_last_members() {
    let c: VideoConference = gate(call((0..1_200).map(member).collect()));
    let ids: Vec<String> = c.users.iter().map(|u| u.id.clone()).collect();
    let want: Vec<String> = (200..1_200).map(|i| format!("m{i}")).collect();
    assert_eq!(ids, want);
}

/// Members whose names reach their bound fill the share before
/// [`MAX_CALL_MEMBERS`]: the newest that fit are kept.
#[test]
fn video_conference_members_within_their_share() {
    let heavy = |i: usize| {
        let mut m = member(i);
        m["name"] = json!("😀".repeat(MAX_LABEL));
        m["username"] = json!(format!("{i:0>255}"));
        m["avatarETag"] = json!("e".repeat(MAX_TOKEN));
        m
    };
    let mut v = call((0..MAX_CALL_MEMBERS).map(heavy).collect());
    walk::<()>(&mut v, &VIDEO_CONFERENCE).unwrap();
    let users = v["users"].as_array().unwrap();
    let kept: u64 = users.iter().map(value_weight).sum();
    assert!(kept <= CALL_MEMBERS_SHARE as u64, "{kept}");
    assert!(users.len() < MAX_CALL_MEMBERS);
    assert_eq!(users.last().unwrap()["_id"], "m999");
}

/// Probe P1 of commit 6d: a walked member with every field set weighs at
/// most [`CALL_MEMBER_WEIGHT`], the unit of the members' share.
#[test]
fn call_member_weight_fits_the_share() {
    let weigh = |m: Value| {
        let mut v = call(vec![m]);
        walk::<()>(&mut v, &VIDEO_CONFERENCE).unwrap();
        value_weight(&v["users"][0])
    };
    // A server id, a long ordinary username and name.
    let mut m = member(0);
    m["_id"] = json!("aB3dE5fG7hJ9kL1mN");
    m["username"] = json!("firstname.lastname.ext");
    m["name"] = json!("Firstname Middlename Lastname-Double");
    let ordinary = weigh(m);
    let mut m = member(0);
    m["name"] = json!("😀".repeat(MAX_LABEL));
    m["username"] = json!("u".repeat(MAX_USERNAME));
    m["_id"] = json!("i".repeat(MAX_ID));
    m["avatarETag"] = json!("e".repeat(MAX_TOKEN));
    let hostile = weigh(m);
    println!(
        "P1 member weight: ordinary {ordinary}, hostile {hostile}, share {CALL_MEMBERS_SHARE}, \
         hostile members in the share {}",
        CALL_MEMBERS_SHARE as u64 / hostile
    );
    assert!(ordinary <= CALL_MEMBER_WEIGHT as u64, "{ordinary}");
}

/// The call's parts with an over-long id are absent, never kept with an
/// empty id; the call is kept.
#[test]
fn call_parts_with_long_ids_are_absent() {
    let mut v = call(vec![member(0)]);
    v["createdBy"]["_id"] = json!(long_id());
    v["endedBy"]["_id"] = json!(long_id());
    v["messages"]["started"] = json!(long_id());
    v["discussionRid"] = json!(long_id());
    let c: VideoConference = gate(v);
    assert_eq!(c.id, "call1");
    assert_eq!(c.created_by, None);
    assert_eq!(c.ended_by, None);
    assert_eq!(c.messages.started, None);
    assert_eq!(c.messages.ended.as_deref(), Some("m2"));
    assert_eq!(c.discussion_rid, None);
}

/// A call whose own or room id is over its bound is refused.
#[test]
fn video_conference_with_long_id_is_refused() {
    for key in ["_id", "rid"] {
        let mut v = call(vec![]);
        v[key] = json!(long_id());
        let e = from_value::<VideoConference>(v, &VIDEO_CONFERENCE).unwrap_err();
        assert!(matches!(e, GateError::Refused(Refused { field, .. }) if field == key));
    }
}

#[test]
fn video_conference_chat_access_over_its_bound_is_absent() {
    let mut v = call(vec![member(0)]);
    v["chatAccess"] = json!({"membersWithoutAccess": ["x".repeat(32 << 10)]});
    let c: VideoConference = gate(v);
    assert_eq!(c.chat_access, None);
    assert_eq!(c.id, "call1");
}

// ===== T2: `ReadReceipt` =====

fn receipt() -> Value {
    json!({
        "_id": "rc1", "roomId": "r1", "userId": "u1", "messageId": "m1", "ts": DATE,
        "_updatedAt": DATE, "token": "t",
        "user": {"_id": "u1", "username": "alice", "name": "Alice"},
    })
}

#[test]
fn read_receipt_cuts_the_reader_name() {
    let mut v = receipt();
    v["user"]["name"] = json!("n".repeat(MIB));
    let r: ReadReceipt = gate(v);
    ends_cut(r.user.as_ref().unwrap().name.as_deref().unwrap(), MAX_LABEL);
    assert_eq!(r.ts.map(|d| d.to_iso()).as_deref(), Some(DATE));
}

/// The reader with an over-long id is absent (not a reader with an empty
/// id); an over-long receipt id is empty; an over-long `userId` refuses.
#[test]
fn read_receipt_ids_over_their_bound() {
    let mut v = receipt();
    v["user"]["_id"] = json!(long_id());
    v["_id"] = json!(long_id());
    let r: ReadReceipt = gate(v);
    assert_eq!(r.user, None);
    assert_eq!(r.id, "");
    assert_eq!(r.user_id, "u1");
    let mut v = receipt();
    v["userId"] = json!(long_id());
    let e = from_value::<ReadReceipt>(v, &READ_RECEIPT).unwrap_err();
    assert!(matches!(
        e,
        GateError::Refused(Refused {
            field: "userId",
            ..
        })
    ));
}

// ===== T3: `JoinableCall` =====

fn joinable(participants: usize) -> Value {
    json!({
        "callId": "c1", "name": "Weekly", "createdAt": DATE, "usersCount": 3,
        "participants": (0..participants)
            .map(|i| json!({"_id": format!("p{i}"), "username": format!("p{i}"), "name": "P"}))
            .collect::<Vec<_>>(),
        "joined": false, "declined": false, "ringingAt": DATE,
    })
}

#[test]
fn joinable_call_bounds_name_and_participants() {
    let mut v = joinable(50);
    v["name"] = json!("n".repeat(MIB));
    v["participants"][1]["_id"] = json!(long_id());
    let c: JoinableCall = gate(v);
    ends_cut(&c.name, MAX_LABEL);
    let ids: Vec<&str> = c
        .participants
        .iter()
        .map(|p| p["_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["p0", "p2", "p3", "p4", "p5", "p6", "p7", "p8"]);
    let mut v = joinable(1);
    v["callId"] = json!(long_id());
    assert!(matches!(
        from_value::<JoinableCall>(v, &JOINABLE_CALL),
        Err(GateError::Refused(_))
    ));
}

// ===== T6: `Visitor` =====

/// A visitor with every field set, as `livechat/visitors.info` answers.
fn visitor() -> Value {
    json!({
        "_id": "v1", "username": "guest-8", "name": "Visitor One", "token": "tok1",
        "visitorEmails": [{"address": "one@example.com"}, {"address": "two@example.com"}],
        "phone": [{"phoneNumber": "+15550001"}, {"phoneNumber": "+15550002"}],
        "status": "online", "ts": DATE, "userAgent": "Mozilla/5.0 (X11; Linux x86_64)",
        "ip": "203.0.113.7", "host": "localhost:3000",
        "lastChat": {"_id": "R1", "ts": DATE},
        "lastAgent": {"agentId": "a1", "username": "agent", "ts": DATE},
        "livechatData": {"plan": "gold"}, "contactManager": {"username": "boss"},
        "department": "d1", "activity": ["2026-10", "2026-11"], "_updatedAt": DATE,
    })
}

/// An address or a phone number over its bound drops its entry, never a
/// cut value: the next one is the visitor's first (the transcript goes to
/// it); the first 16 are kept.
#[test]
fn visitor_keeps_its_fixture_and_drops_a_long_address() {
    let mut v = visitor();
    let long = format!("{}@example.com", "a".repeat(MAX_TOKEN));
    v["visitorEmails"][0]["address"] = json!(long);
    v["phone"][0]["phoneNumber"] = json!("5".repeat(MAX_TOKEN + 1));
    let x: Visitor = gate(v);
    assert_eq!(x.email(), Some("two@example.com"));
    assert_eq!(x.phone_number(), Some("+15550002"));
    assert_eq!((x.visitor_emails.len(), x.phone.len()), (1, 1));
    let mut v = visitor();
    v["visitorEmails"] = (0..20)
        .map(|i| json!({"address": format!("v{i}@example.com")}))
        .collect();
    let x: Visitor = gate(v);
    assert_eq!(x.visitor_emails.len(), MAX_CONTACT_ADDRESSES);
    assert_eq!(x.email(), Some("v0@example.com"));
}

/// The visitor's own texts are cut, the values nobody reads are left out
/// past their bounds, a `status` over its bound reads as `Unknown`, and an
/// over-long id refuses the visitor or leaves its last chat out.
#[test]
fn visitor_cuts_its_texts_and_drops_long_values() {
    let mut v = visitor();
    v["name"] = json!("n".repeat(MIB));
    v["userAgent"] = json!("u".repeat(MIB));
    v["host"] = json!("h".repeat(MAX_URL + 1));
    v["token"] = json!("t".repeat(MAX_TOKEN + 1));
    v["livechatData"] = json!({"x": "d".repeat(64 << 10)});
    v["lastChat"]["_id"] = json!(long_id());
    v["status"] = json!("s".repeat(MAX_TOKEN + 1));
    let x: Visitor = gate(v);
    assert_eq!(x.status, Some(crate::models::UserStatus::Unknown));
    ends_cut(x.name.as_deref().unwrap(), MAX_LABEL);
    let ua = x.user_agent.as_deref().unwrap();
    assert!(
        ua.len() <= 1024 && ua.ends_with(text::ELLIPSIS),
        "{}",
        ua.len()
    );
    assert_eq!((x.host, x.token, x.livechat_data), (None, None, None));
    assert_eq!(x.last_chat, None);
    assert_eq!(x.id, "v1");
    let mut v = visitor();
    v["_id"] = json!(long_id());
    let e = from_value::<Visitor>(v, &VISITOR).unwrap_err();
    assert!(matches!(
        e,
        GateError::Refused(Refused { field: "_id", .. })
    ));
}

// ===== T7: `Contact`, `ContactChannel` =====

fn channel(i: usize) -> Value {
    json!({
        "name": "api", "blocked": false, "verified": true,
        "visitor": {"visitorId": format!("v{i}"), "source": {"type": "api", "alias": "Shop"}},
        "details": {"type": "app", "id": "app1", "alias": "WhatsApp", "label": "Shop",
                    "sidebarIcon": "icon", "defaultIcon": "icon", "destination": "+1555"},
        "lastChat": {"_id": format!("R{i}"), "ts": DATE},
    })
}

/// A contact with every field set, as `omnichannel/contacts.get` answers.
fn contact(channels: usize) -> Value {
    json!({
        "_id": "c1", "name": "Contact One",
        "emails": [{"address": "one@example.com"}], "phones": [{"phoneNumber": "+15550001"}],
        "contactManager": "u1", "unknown": false, "customFields": {"plan": "gold"},
        "channels": (0..channels).map(channel).collect::<Vec<_>>(),
        "conflictingFields": [], "lastChat": {"_id": "R1", "ts": DATE},
        "activity": ["2026-11"], "preRegistration": false, "createdAt": DATE, "_updatedAt": DATE,
    })
}

/// Past [`MAX_CONTACT_CHANNELS`] the first channels are kept, and a long
/// name is cut; an address over its bound drops its entry.
#[test]
fn contact_channels_capped_and_long_name_cut() {
    let mut v = contact(100);
    v["name"] = json!("n".repeat(MIB));
    v["emails"] = json!([{"address": "e".repeat(MAX_TOKEN + 1)}, {"address": "two@example.com"}]);
    let c: Contact = gate(v);
    ends_cut(c.name.as_deref().unwrap(), MAX_LABEL);
    let ids: Vec<String> = c
        .channels
        .iter()
        .map(|ch| ch.visitor.visitor_id.clone())
        .collect();
    let want: Vec<String> = (0..MAX_CONTACT_CHANNELS).map(|i| format!("v{i}")).collect();
    assert_eq!(ids, want);
    assert_eq!(c.emails.len(), 1);
    assert_eq!(c.emails[0].address, "two@example.com");
}

/// Channels whose texts reach their bounds fill the share before
/// [`MAX_CONTACT_CHANNELS`]: the first that fit are kept.
#[test]
fn contact_channels_within_their_share() {
    let heavy = |i: usize| {
        let mut ch = channel(i);
        for k in ["alias", "label", "destination"] {
            ch["details"][k] = json!("😀".repeat(MAX_LABEL));
            ch["visitor"]["source"][k] = json!("😀".repeat(MAX_LABEL));
        }
        ch
    };
    let mut v = contact(0);
    v["channels"] = (0..MAX_CONTACT_CHANNELS).map(heavy).collect();
    walk::<()>(&mut v, &CONTACT).unwrap();
    let channels = v["channels"].as_array().unwrap();
    let kept: u64 = channels.iter().map(value_weight).sum();
    assert!(kept <= CONTACT_CHANNELS_SHARE as u64, "{kept}");
    assert!(!channels.is_empty() && channels.len() < MAX_CONTACT_CHANNELS);
    assert_eq!(channels[0]["visitor"]["visitorId"], "v0");
    let heavy_weight = value_weight(&channels[0]);
    // An ordinary channel fits 64 times.
    let mut v = contact(MAX_CONTACT_CHANNELS);
    walk::<()>(&mut v, &CONTACT).unwrap();
    let channels = v["channels"].as_array().unwrap();
    assert_eq!(channels.len(), MAX_CONTACT_CHANNELS);
    println!(
        "contact channel weight: ordinary {}, heavy {heavy_weight}, share {CONTACT_CHANNELS_SHARE}, \
         heavy channels in the share {}",
        value_weight(&channels[0]),
        CONTACT_CHANNELS_SHARE as u64 / heavy_weight
    );
}

/// The parts of a contact with an over-long id are absent, never kept with
/// an empty id; a malformed channel drops only itself; the contact is kept.
/// An over-long contact id refuses the contact.
#[test]
fn contact_parts_with_long_ids_are_absent() {
    let mut v = contact(4);
    v["lastChat"]["_id"] = json!(long_id());
    v["channels"][0]["lastChat"]["_id"] = json!(long_id());
    v["channels"][1]["visitor"]["visitorId"] = json!(long_id());
    v["channels"][2]["blocked"] = json!(true);
    v["channels"][2]["name"] = json!(5);
    let c: Contact = gate(v);
    assert_eq!(c.id, "c1");
    assert_eq!(c.last_chat, None);
    assert_eq!(c.channels.len(), 3);
    assert_eq!(c.channels[0].last_chat, None);
    assert_eq!(c.channels[0].visitor.visitor_id, "v0");
    assert_eq!(c.channels[1].visitor, ContactVisitor::default());
    assert_eq!(c.channels[1].last_chat.as_ref().unwrap().id, "R1");
    assert!(c.channels.iter().all(|ch| !ch.blocked));
    let mut v = contact(1);
    v["_id"] = json!(long_id());
    let e = from_value::<Contact>(v, &CONTACT).unwrap_err();
    assert!(matches!(
        e,
        GateError::Refused(Refused { field: "_id", .. })
    ));
}

/// A channel read on its own (`contacts.channels`) passes its own gate.
#[test]
fn contact_channel_alone_bounds_its_texts() {
    let mut v = channel(0);
    v["details"]["label"] = json!("l".repeat(MIB));
    v["name"] = json!("n".repeat(MAX_TOKEN + 1));
    v["details"]["sidebarIcon"] = json!("i".repeat(MAX_TOKEN + 1));
    let ch: ContactChannel = gate(v);
    ends_cut(
        ch.details.as_ref().unwrap().label.as_deref().unwrap(),
        MAX_LABEL,
    );
    assert_eq!(ch.name, "");
    assert_eq!(ch.details.as_ref().unwrap().sidebar_icon, None);
    assert_eq!(ch.visitor.visitor_id, "v0");
}

// ===== T5: `LivechatAgent` =====

fn agent() -> Value {
    json!({
        "_id": "a1", "username": "agent", "name": "Agent One", "status": "online",
        "statusLivechat": "available",
        "emails": [{"address": "agent@example.com", "verified": true}],
        "departments": ["d1", "d2"], "livechat": {"maxNumberSimultaneousChat": 3},
    })
}

/// An agent's name is cut; an over-long id (the forward's target) refuses
/// the agent; its department ids are exact and at most 1,000.
#[test]
fn livechat_agent_cuts_name_and_refuses_long_id() {
    let mut v = agent();
    v["name"] = json!("n".repeat(MIB));
    v["departments"] = (0..1_200).map(|i| json!(format!("d{i}"))).collect();
    v["departments"][0] = json!(long_id());
    v["livechat"] = json!({"x": "l".repeat(8 << 10)});
    let a: LivechatAgent = gate(v);
    ends_cut(a.name.as_deref().unwrap(), MAX_LABEL);
    assert_eq!(a.departments.len(), 1_000);
    assert_eq!(a.departments[0], "d1");
    assert_eq!(a.livechat, None);
    assert_eq!(a.id, "a1");
    let mut v = agent();
    v["_id"] = json!(long_id());
    let e = from_value::<LivechatAgent>(v, &LIVECHAT_AGENT).unwrap_err();
    assert!(matches!(
        e,
        GateError::Refused(Refused { field: "_id", .. })
    ));
}

// ===== T4: `Team` =====

fn team() -> Value {
    json!({
        "_id": "6aefd8abff2338a3f2a2fab3", "name": "team-one", "type": 1,
        "createdAt": DATE, "createdBy": {"_id": "u1", "username": "alice"},
        "_updatedAt": DATE, "roomId": "6aefd8abff2338a3f2a2fab0",
    })
}

/// A team whose ids are over their bound and whose name is 1 MiB reads
/// with those empty (no consumer reads them) and is never refused; its type
/// and creator are kept.
#[test]
fn team_with_long_ids_reads_with_empty_ids() {
    let mut v = team();
    v["_id"] = json!(long_id());
    v["roomId"] = json!(long_id());
    v["name"] = json!("n".repeat(MIB));
    let t: Team = gate(v);
    assert_eq!(
        (t.id.as_str(), t.room_id.as_str(), t.name.as_str()),
        ("", "", "")
    );
    assert_eq!(t.kind, TeamType::Private);
    assert_eq!(t.created_by.unwrap().username.as_deref(), Some("alice"));
    // A creator with an over-long id is absent, never kept with an empty id.
    let mut v = team();
    v["createdBy"]["_id"] = json!(long_id());
    assert_eq!(gate::<Team>(v).created_by, None);
}

/// The entries of `teams.list` and `users.listTeams` reach the gate of
/// their team through `flatten` and keep their own keys.
#[test]
fn team_list_item_reaches_the_gate_through_flatten() {
    let mut v = team();
    v["name"] = json!("n".repeat(MIB));
    v["rooms"] = json!(3);
    v["numberOfUsers"] = json!(7);
    let item: TeamListItem = gate(v.clone());
    assert_eq!(item.team.name, "");
    assert_eq!(item.team.id, "6aefd8abff2338a3f2a2fab3");
    assert_eq!((item.rooms, item.number_of_users), (Some(3), Some(7)));
    v["isOwner"] = json!(true);
    let mine: UserTeam = gate(v);
    assert_eq!(mine.team.name, "");
    assert!(mine.is_owner);
}

// ===== T9: members without the room key =====

fn without_key(id: &str, key: &str) -> Value {
    json!({"_id": id, "e2e": {"public_key": key}})
}

/// A public key over 16 KiB is removed (the member is then skipped as one
/// without a key), at the top level or under `e2e`; an ordinary key is
/// kept exactly.
#[test]
fn users_without_key_drop_a_long_public_key() {
    use crate::rest::RawUserWithoutKey;
    let jwk = r#"{"kty":"RSA","e":"AQAB","n":"abc"}"#;
    let u = from_value::<RawUserWithoutKey>(without_key("u1", jwk), &RAW_USER_WITHOUT_KEY).unwrap();
    assert_eq!(u.e2e.unwrap().public_key.as_deref(), Some(jwk));
    let long = "k".repeat(MAX_KEY + 1);
    let u =
        from_value::<RawUserWithoutKey>(without_key("u1", &long), &RAW_USER_WITHOUT_KEY).unwrap();
    assert_eq!(u.e2e.unwrap().public_key, None);
    let u = from_value::<RawUserWithoutKey>(
        json!({"_id": "u1", "public_key": long}),
        &RAW_USER_WITHOUT_KEY,
    )
    .unwrap();
    assert_eq!(u.public_key, None);
    let e = from_value::<RawUserWithoutKey>(without_key(&long_id(), jwk), &RAW_USER_WITHOUT_KEY)
        .err()
        .unwrap();
    assert!(matches!(
        e,
        GateError::Refused(Refused { field: "_id", .. })
    ));
}

// ===== T8: the moderation rows =====

fn report_room(i: usize) -> Value {
    json!({"_id": format!("6aefd8abff2338a3f2a2{i:04}"), "name": format!("general-discussion-{i}"),
           "fname": format!("General discussion {i}"), "t": "c", "federated": false})
}

fn reported_row(rooms: usize) -> Value {
    json!({
        "userId": "u1", "username": "spammer", "name": "Spam Mer",
        "message": "buy now", "msgId": "m1", "ts": DATE, "count": 2,
        "rooms": (0..rooms).map(report_room).collect::<Vec<_>>(),
        "roomIds": (0..rooms).map(|i| format!("r{i}")).collect::<Vec<_>>(),
        "isUserDeleted": false,
    })
}

fn report_user(id: &str) -> Value {
    json!({"_id": id, "username": "alice", "name": "Alice",
           "emails": [{"address": "alice@example.com", "verified": true}], "createdAt": DATE})
}

fn report_message(id: &str) -> Value {
    json!({"_id": id, "rid": "r1", "msg": "reported text", "ts": DATE,
           "u": {"_id": "u2", "username": "spammer"}})
}

fn moderation_report() -> Value {
    json!({
        "_id": "rep1", "description": "spam", "reportedBy": report_user("u1"),
        "reportedUser": report_user("u2"), "message": report_message("m1"),
        "room": report_room(0), "ts": DATE, "_hidden": false,
        "moderationInfo": {"hiddenAt": DATE, "moderatedBy": "admin"},
    })
}

/// A row's reported text is cut at 1,000 characters (one table cell), its
/// author's name at 300; it keeps the first 64 rooms and 1,000 room ids.
#[test]
fn reported_row_text_cut_and_rooms_capped() {
    let mut v = reported_row(100);
    v["message"] = json!("t".repeat(MIB));
    v["name"] = json!("n".repeat(MIB));
    v["roomIds"] = (0..1_200).map(|i| json!(format!("r{i}"))).collect();
    let r: ReportedMessagesRow = gate(v);
    ends_cut(r.message.as_deref().unwrap(), MAX_REPORT_ROW_TEXT);
    ends_cut(r.name.as_deref().unwrap(), MAX_LABEL);
    assert_eq!(r.rooms.len(), MAX_REPORT_ROOMS);
    assert_eq!(r.rooms[0].fname.as_deref(), Some("General discussion 0"));
    assert_eq!(r.room_ids.len(), 1_000);
    assert_eq!(r.user_id, "u1");
    // The details open by `userId`: over its bound the row is refused.
    let mut v = reported_row(1);
    v["userId"] = json!(long_id());
    let e = from_value::<ReportedMessagesRow>(v, &REPORTED_MESSAGES_ROW).unwrap_err();
    assert!(matches!(
        e,
        GateError::Refused(Refused {
            field: "userId",
            ..
        })
    ));
}

/// Rooms whose names reach their bounds fill the share before
/// [`MAX_REPORT_ROOMS`] (the first that fit are kept); 64 ordinary rooms
/// fit; a room with an over-long id is dropped, never kept with an empty id.
#[test]
fn report_rooms_within_their_share() {
    let heavy = |i: usize| {
        let mut r = report_room(i);
        r["name"] = json!("n".repeat(MAX_NAME_LIST));
        r["fname"] = json!("😀".repeat(MAX_LABEL));
        r
    };
    let mut v = reported_row(0);
    v["rooms"] = (0..MAX_REPORT_ROOMS).map(heavy).collect();
    walk::<()>(&mut v, &REPORTED_MESSAGES_ROW).unwrap();
    let rooms = v["rooms"].as_array().unwrap();
    let kept: u64 = rooms.iter().map(value_weight).sum();
    assert!(kept <= REPORT_ROOMS_SHARE as u64, "{kept}");
    assert!(!rooms.is_empty() && rooms.len() < MAX_REPORT_ROOMS);
    assert_eq!(rooms[0]["t"], "c");
    let heavy_weight = value_weight(&rooms[0]);
    let mut v = reported_row(MAX_REPORT_ROOMS);
    walk::<()>(&mut v, &REPORTED_MESSAGES_ROW).unwrap();
    let rooms = v["rooms"].as_array().unwrap();
    assert_eq!(rooms.len(), MAX_REPORT_ROOMS);
    let ordinary = value_weight(&rooms[0]);
    println!(
        "report room weight: ordinary {ordinary}, heavy {heavy_weight}, share {REPORT_ROOMS_SHARE}, \
         heavy rooms in the share {}",
        REPORT_ROOMS_SHARE as u64 / heavy_weight
    );
    assert!(ordinary <= REPORT_ROOM_WEIGHT as u64, "{ordinary}");
    let mut v = reported_row(3);
    v["rooms"][1]["_id"] = json!(long_id());
    let r: ReportedMessagesRow = gate(v);
    assert_eq!(r.rooms.len(), 2);
    assert!(r.rooms.iter().all(|x| !x.id.is_empty()));
}

/// A row of `moderation.userReports` is refused when its user's id (the
/// row's actions use it) is absent, not a string or over its bound; the
/// user's name is cut.
#[test]
fn user_reports_row_without_user_id_is_refused() {
    let row = |user: Value| json!({"reportedUser": user, "count": 3, "ts": DATE});
    let mut u = report_user("u1");
    u["name"] = json!("n".repeat(MIB));
    let r: UserReportsRow = gate(row(u));
    assert_eq!(r.reported_user.id, "u1");
    ends_cut(r.reported_user.name.as_deref().unwrap(), MAX_LABEL);
    assert_eq!(r.count, 3);
    for id in [Value::Null, json!(5), json!(long_id())] {
        let mut u = report_user("x");
        u["_id"] = id.clone();
        let e = UserReportsRow::gate(row(u)).unwrap_err();
        assert!(
            matches!(
                e,
                GateError::Refused(Refused {
                    field: "reportedUser._id",
                    ..
                })
            ),
            "{id}"
        );
    }
    let mut u = report_user("x");
    u.as_object_mut().unwrap().remove("_id");
    assert!(matches!(
        UserReportsRow::gate(row(u)),
        Err(GateError::Refused(_))
    ));
    assert!(matches!(
        UserReportsRow::gate(json!(7)),
        Err(GateError::Invalid(_))
    ));
}

/// A report whose message the message gate refuses keeps the report with
/// no message; a reporter or reported user with an over-long id is absent.
#[test]
fn reported_message_with_refused_message_keeps_the_report() {
    let mut v = json!({"_id": "r1", "message": report_message(&long_id()),
                       "room": report_room(0), "ts": DATE});
    let r: ReportedMessage = gate(v.clone());
    assert_eq!(r.id, "r1");
    assert_eq!(r.message, None);
    assert_eq!(r.room.unwrap().t.as_deref(), Some("c"));
    v["room"]["_id"] = json!(long_id());
    assert_eq!(gate::<ReportedMessage>(v).room, None);
    let mut v = moderation_report();
    v["message"]["_id"] = json!(long_id());
    v["reportedBy"]["_id"] = json!(long_id());
    let r: ModerationReport = gate(v);
    assert_eq!((r.message, r.reported_by), (None, None));
    assert_eq!(r.reported_user.unwrap().id, "u2");
    let mut v = moderation_report();
    v["_id"] = json!(long_id());
    let e = from_value::<ModerationReport>(v, &MODERATION_REPORT).unwrap_err();
    assert!(matches!(
        e,
        GateError::Refused(Refused { field: "_id", .. })
    ));
}

/// The message of a report or of a reported message keeps the marks of its
/// cut: the moderation card says that only its beginning is shown.
#[test]
fn reported_messages_keep_their_message_marks() {
    let mut m = report_message("m1");
    m["msg"] = json!("t".repeat(MAX_TEXT + 10));
    let r: ReportedMessage = gate(json!({"_id": "r1", "message": m.clone()}));
    let msg = r.message.unwrap();
    assert_eq!(msg.bounded.text_cut, Some((MAX_TEXT + 10) as u64));
    assert_eq!(msg.msg.len(), MAX_TEXT);
    let mut v = moderation_report();
    v["message"] = m;
    let r: ModerationReport = gate(v);
    assert_eq!(
        r.message.unwrap().bounded.text_cut,
        Some((MAX_TEXT + 10) as u64)
    );
}

/// A report's reason over 64 KiB is cut; its moderation data over 16 KiB
/// (read by no consumer) is absent.
#[test]
fn moderation_report_description_cut() {
    let mut v = moderation_report();
    v["description"] = json!("d".repeat(MIB));
    v["moderationInfo"] = json!({"reason": "x".repeat(32 << 10)});
    let r: ModerationReport = gate(v);
    let d = r.description.unwrap();
    assert!(
        d.len() <= MAX_PROSE && d.len() > MAX_PROSE - 8,
        "{}",
        d.len()
    );
    assert!(d.ends_with(text::ELLIPSIS));
    assert_eq!(r.moderation_info, None);
    assert_eq!(r.id, "rep1");
    let u: ReportUser = gate(report_user("u1"));
    assert_eq!(u.emails.len(), 1);
}

/// A reported message's marks are fitted to the walked message, as a
/// timeline message's: a cut text whose tree also failed to normalize is
/// not `md_dropped`; a tree that failed alone is.
#[test]
fn reported_message_md_dropped_fits_its_message() {
    let tree: Vec<Value> = (0..9_000)
        .map(|i| json!({"type": "PLAIN_TEXT", "value": format!("{i:0>100}")}))
        .collect();
    let tree = json!([{"type": "PARAGRAPH", "value": tree}]);
    let mut v = moderation_report();
    v["message"]["md"] = tree.clone();
    v["message"]["msg"] = json!("t".repeat(MAX_TEXT + 1));
    let r: ModerationReport = gate(v);
    let m = r.message.unwrap();
    assert!(m.md.is_none() && m.bounded.text_cut.is_some());
    assert!(!m.bounded.md_dropped, "{:?}", m.bounded);
    let mut v = moderation_report();
    v["message"]["md"] = tree;
    let r: ModerationReport = gate(v);
    let m = r.message.unwrap();
    assert!(m.md.is_none() && m.bounded.md_dropped, "{:?}", m.bounded);
}

// ===== Wrong types and the corpus =====

/// A value of a wrong JSON type reads through the gate as through the
/// derived code, in each table of the three records.
#[test]
fn member_records_take_wrong_types_as_their_models() {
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
    fn same<T: DeserializeOwned + PartialEq + std::fmt::Debug>(
        v: &Value,
        derived: fn(Value) -> serde_json::Result<T>,
    ) -> bool {
        serde_json::from_value::<T>(v.clone()).ok() == derived(v.clone()).ok()
    }
    let mut cases = 0;
    for (table, place) in [
        (&VIDEO_CONFERENCE_TABLE, ""),
        (&VIDEO_CONF_USER_ENTRY, "/users/0"),
        (&VIDEO_CONF_MESSAGES, "/messages"),
        (&VIDEO_CONF_CAPABILITIES, "/capabilities"),
        (&USER_REF, "/createdBy"),
    ] {
        for rule in table.rules {
            for w in &wrong {
                // serde reads a struct from an array by position; the walk
                // takes only an object (as `wrong_types_are_handled_as_the_models_handle_them`).
                if w.is_array() && matches!(rule.class, Class::Object(_)) {
                    continue;
                }
                let mut v = call(vec![member(0), member(1)]);
                v.pointer_mut(place).unwrap()[rule.key] = w.clone();
                assert!(
                    same(&v, VideoConference::deserialize),
                    "{}.{} = {w}",
                    table.name,
                    rule.key
                );
                cases += 1;
            }
        }
    }
    for (table, place) in [(&READ_RECEIPT_TABLE, ""), (&USER_REF, "/user")] {
        for rule in table.rules {
            for w in &wrong {
                if w.is_array() && matches!(rule.class, Class::Object(_)) {
                    continue;
                }
                let mut v = receipt();
                v.pointer_mut(place).unwrap()[rule.key] = w.clone();
                assert!(
                    same(&v, ReadReceipt::deserialize),
                    "{}.{} = {w}",
                    table.name,
                    rule.key
                );
                cases += 1;
            }
        }
    }
    for rule in JOINABLE_CALL_TABLE.rules {
        for w in &wrong {
            // The model keeps any participant value; the table drops one
            // that is not an object of `USER_REF` (no consumer reads them).
            if rule.key == "participants" && w.as_array().is_some_and(|a| !a.is_empty()) {
                continue;
            }
            let mut v = joinable(2);
            v[rule.key] = w.clone();
            assert!(same(&v, JoinableCall::deserialize), "{} = {w}", rule.key);
            cases += 1;
        }
    }
    assert!(cases > 400, "{cases}");
}

/// A value of a wrong JSON type reads through the gate as through the
/// derived code, in each table of the visitor, the contact, the channel and
/// the agent.
#[test]
fn omnichannel_records_take_wrong_types_as_their_models() {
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
    fn same<T: DeserializeOwned + PartialEq + std::fmt::Debug>(
        v: &Value,
        derived: fn(Value) -> serde_json::Result<T>,
    ) -> bool {
        serde_json::from_value::<T>(v.clone()).ok() == derived(v.clone()).ok()
    }
    type Case = (
        &'static Table,
        &'static str,
        fn() -> Value,
        fn(&Value) -> bool,
    );
    let cases: [Case; 13] = [
        (&VISITOR_TABLE, "", visitor, |v| {
            same(v, Visitor::deserialize)
        }),
        (&VISITOR_EMAIL, "/visitorEmails/0", visitor, |v| {
            same(v, Visitor::deserialize)
        }),
        (&VISITOR_PHONE, "/phone/0", visitor, |v| {
            same(v, Visitor::deserialize)
        }),
        (&LAST_CHAT, "/lastChat", visitor, |v| {
            same(v, Visitor::deserialize)
        }),
        (
            &CONTACT_TABLE,
            "",
            || contact(2),
            |v| same(v, Contact::deserialize),
        ),
        (
            &VISITOR_EMAIL,
            "/emails/0",
            || contact(2),
            |v| same(v, Contact::deserialize),
        ),
        (
            &VISITOR_PHONE,
            "/phones/0",
            || contact(2),
            |v| same(v, Contact::deserialize),
        ),
        (
            &CONTACT_CHANNEL_TABLE,
            "/channels/0",
            || contact(2),
            |v| same(v, Contact::deserialize),
        ),
        (
            &CONTACT_VISITOR,
            "/channels/0/visitor",
            || contact(2),
            |v| same(v, Contact::deserialize),
        ),
        (
            &OMNICHANNEL_SOURCE,
            "/channels/0/details",
            || contact(2),
            |v| same(v, Contact::deserialize),
        ),
        (
            &OMNICHANNEL_SOURCE,
            "/visitor/source",
            || channel(0),
            |v| same(v, ContactChannel::deserialize),
        ),
        (
            &LAST_CHAT,
            "/lastChat",
            || channel(0),
            |v| same(v, ContactChannel::deserialize),
        ),
        (&LIVECHAT_AGENT_TABLE, "", agent, |v| {
            same(v, LivechatAgent::deserialize)
        }),
    ];
    let mut n = 0;
    for (table, place, base, check) in cases {
        for rule in table.rules.iter().filter(|r| !r.omit) {
            for w in &wrong {
                // serde reads a struct from an array by position; the walk
                // takes only an object (as `wrong_types_are_handled_as_the_models_handle_them`).
                if w.is_array() && matches!(rule.class, Class::Object(_)) {
                    continue;
                }
                let mut v = base();
                v.pointer_mut(place).unwrap()[rule.key] = w.clone();
                assert!(check(&v), "{}{place}.{} = {w}", table.name, rule.key);
                n += 1;
            }
        }
    }
    assert!(n > 500, "{n}");
}

// ===== 6b-3: the directory's rows =====

fn directory_room() -> Value {
    json!({"_id": "r1", "t": "p", "name": "dev", "fname": "Dev", "topic": "Hello topic",
           "usersCount": 2, "roomsCount": 3, "teamMain": true, "ts": DATE,
           "avatarETag": "aB3dE5fG7hJ9kL1mN"})
}

fn directory_user() -> Value {
    json!({"_id": "u1", "username": "alice", "name": "Alice", "createdAt": DATE,
           "avatarETag": "aB3dE5fG7hJ9kL1mN"})
}

/// Each rule of a directory row: a long `_id` refuses the row; a long name,
/// username, type or avatar tag is absent; a long title or topic is cut to
/// [`MAX_LABEL`] characters. The rest reads as the derived code reads it.
#[test]
fn directory_rows_are_bounded() {
    use crate::models::DirectoryEntry;
    let mut v = directory_room();
    v["_id"] = json!(long_id());
    let e = from_value::<DirectoryEntry>(v, &DIRECTORY_ENTRY)
        .err()
        .unwrap();
    assert!(matches!(
        e,
        GateError::Refused(Refused { field: "_id", .. })
    ));

    let mut v = directory_room();
    v["name"] = json!("n".repeat(MAX_NAME_LIST + 1));
    v["fname"] = json!("f".repeat(MIB));
    v["topic"] = json!("t".repeat(MIB));
    v["t"] = json!("p".repeat(MAX_TOKEN + 1));
    v["avatarETag"] = json!("a".repeat(MAX_TOKEN + 1));
    let r: DirectoryEntry = gate(v.clone());
    assert_eq!(r.name, None);
    ends_cut(r.fname.as_deref().unwrap(), MAX_LABEL);
    ends_cut(r.topic.as_deref().unwrap(), MAX_LABEL);
    assert_eq!(r.t, None);
    assert_eq!(r.avatar_etag, None);
    for k in ["name", "t", "avatarETag"] {
        v.as_object_mut().unwrap().remove(k);
    }
    v["fname"] = json!(r.fname.clone().unwrap());
    v["topic"] = json!(r.topic.clone().unwrap());
    assert_eq!(r, DirectoryEntry::deserialize(v).unwrap());

    let mut v = directory_user();
    v["username"] = json!("u".repeat(MAX_USERNAME + 1));
    let r: DirectoryEntry = gate(v);
    assert_eq!((r.id.as_str(), r.username), ("u1", None));
    assert_eq!(r.name.as_deref(), Some("Alice"));
}

/// An upload as `channels.files` answers it, with every field of its table
/// set.
fn file_item() -> Value {
    json!({"_id": "f1", "name": "notes.txt", "size": 11, "type": "text/plain",
           "typeGroup": "text", "path": "/file-upload/f1/notes.txt",
           "url": "http://localhost:3000/ufs/GridFS:Uploads/f1/notes.txt", "uploadedAt": DATE,
           "user": {"_id": "u1", "username": "alice", "name": "Alice"},
           "content": {"algorithm": "rc.v1.aes-sha2", "ciphertext": "AAAA"}})
}

/// Each rule of an uploaded file that changes a value: a long `_id` refuses
/// the file; a long name is cut to 1 KiB; a long type, type group, path or
/// address is absent; the uploader with a long id is absent, a long
/// username of theirs absent and a long name cut; encrypted metadata over
/// 64 KiB is dropped and marked (`content_dropped`), 60 KiB is kept;
/// encrypted metadata inside 64 KiB whose weight is over the record's budget
/// (a thousand nulls) is dropped and marked as well, the rest of the file
/// kept. The rest reads as the derived code reads it.
#[test]
fn file_item_name_and_content_bounds() {
    use crate::models::FileItem;
    const KIB: usize = 1024;
    let f: FileItem = gate(file_item());
    assert_eq!(f, FileItem::deserialize(file_item()).unwrap());
    assert!(f.content.is_some() && !f.content_dropped);

    let mut v = file_item();
    v["_id"] = json!(long_id());
    let e = from_value::<FileItem>(v, &FILE_ITEM).err().unwrap();
    assert!(matches!(
        e,
        GateError::Refused(Refused { field: "_id", .. })
    ));

    let mut v = file_item();
    v["name"] = json!("é".repeat(MIB));
    v["type"] = json!("t".repeat(MAX_TOKEN + 1));
    v["typeGroup"] = json!("g".repeat(MAX_TOKEN + 1));
    v["path"] = json!("p".repeat(MAX_URL + 1));
    v["url"] = json!("u".repeat(MAX_URL + 1));
    v["user"]["username"] = json!("a".repeat(MAX_USERNAME + 1));
    v["user"]["name"] = json!("n".repeat(MIB));
    v["content"]["ciphertext"] = json!("c".repeat(64 * KIB));
    let f: FileItem = gate(v.clone());
    assert!(
        f.name.len() <= KIB && f.name.len() > KIB - 8,
        "{}",
        f.name.len()
    );
    assert!(f.name.ends_with(text::ELLIPSIS) && f.name.starts_with("éé"));
    assert_eq!(f.mime, None);
    assert_eq!(f.type_group, None);
    assert_eq!(f.path, None);
    assert_eq!(f.url, None);
    let u = f.user.clone().unwrap();
    assert_eq!((u.id.as_str(), u.username.as_deref()), ("u1", None));
    ends_cut(u.name.as_deref().unwrap(), MAX_LABEL);
    assert_eq!(f.content, None);
    assert!(f.content_dropped);
    for k in ["type", "typeGroup", "path", "url", "content"] {
        v.as_object_mut().unwrap().remove(k);
    }
    v["name"] = json!(f.name.clone());
    v["user"] = json!({"_id": "u1", "name": u.name.clone().unwrap()});
    let derived = FileItem::deserialize(v).unwrap();
    assert_eq!(
        f,
        FileItem {
            content_dropped: true,
            ..derived
        }
    );

    let mut v = file_item();
    v["user"]["_id"] = json!(long_id());
    v["content"]["ciphertext"] = json!("c".repeat(60 * KIB));
    let f: FileItem = gate(v.clone());
    assert_eq!(f.user, None);
    assert_eq!(f.content.as_ref(), v.get("content"));
    assert!(!f.content_dropped);

    let mut v = file_item();
    v["content"] = json!(vec![Value::Null; 1000]);
    assert!(v["content"].to_string().len() < 64 * KIB);
    let f: FileItem = gate(v.clone());
    assert_eq!(f.content, None);
    assert!(f.content_dropped);
    v.as_object_mut().unwrap().remove("content");
    assert_eq!(
        f,
        FileItem {
            content_dropped: true,
            ..FileItem::deserialize(v).unwrap()
        }
    );
}

/// A value of a wrong JSON type reads through the gate as through the
/// derived code, in each table of the team, the member without a key, the
/// moderation rows, a directory row (a room and a user) and an uploaded
/// file (with its uploader). Two differences are the gate's on purpose: a
/// `moderation.userReports` row without a usable user id is refused (the
/// derived code gave a row with an empty id), and a `Class::Record` message
/// given as an array is not read by position.
#[test]
fn rest_records_take_wrong_types_as_their_models() {
    use crate::rest::RawUserWithoutKey;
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
    fn same<T: DeserializeOwned + PartialEq + std::fmt::Debug>(
        v: &Value,
        derived: fn(Value) -> serde_json::Result<T>,
    ) -> bool {
        serde_json::from_value::<T>(v.clone()).ok() == derived(v.clone()).ok()
    }
    type Case = (
        &'static Table,
        &'static str,
        fn() -> Value,
        fn(&Value) -> bool,
    );
    let user_reports_row = || json!({"reportedUser": report_user("u1"), "count": 3, "ts": DATE});
    let cases: [Case; 18] = [
        (&TEAM_TABLE, "", team, |v| same(v, Team::deserialize)),
        (&FILE_ITEM_TABLE, "", file_item, |v| {
            same(v, crate::models::FileItem::deserialize)
        }),
        (&USER_REF, "/user", file_item, |v| {
            same(v, crate::models::FileItem::deserialize)
        }),
        (&DIRECTORY_ENTRY_TABLE, "", directory_room, |v| {
            same(v, crate::models::DirectoryEntry::deserialize)
        }),
        (&DIRECTORY_ENTRY_TABLE, "", directory_user, |v| {
            same(v, crate::models::DirectoryEntry::deserialize)
        }),
        (&USER_REF, "/createdBy", team, |v| {
            same(v, Team::deserialize)
        }),
        (
            &RAW_USER_WITHOUT_KEY_TABLE,
            "",
            || without_key("u1", "k"),
            |v| {
                from_value::<RawUserWithoutKey>(v.clone(), &RAW_USER_WITHOUT_KEY).ok()
                    == RawUserWithoutKey::deserialize(v.clone()).ok()
            },
        ),
        (
            &RAW_E2E,
            "/e2e",
            || without_key("u1", "k"),
            |v| {
                from_value::<RawUserWithoutKey>(v.clone(), &RAW_USER_WITHOUT_KEY).ok()
                    == RawUserWithoutKey::deserialize(v.clone()).ok()
            },
        ),
        (
            &REPORTED_MESSAGES_ROW_TABLE,
            "",
            || reported_row(2),
            |v| same(v, ReportedMessagesRow::deserialize),
        ),
        (
            &REPORT_ROOM,
            "/rooms/0",
            || reported_row(2),
            |v| same(v, ReportedMessagesRow::deserialize),
        ),
        (
            &REPORT_USER_TABLE,
            "",
            || report_user("u1"),
            |v| same(v, ReportUser::deserialize),
        ),
        (&USER_REPORTS_ROW_TABLE, "", user_reports_row, |v| {
            let derived = UserReportsRow::deserialize(v.clone())
                .ok()
                .filter(|r| !r.reported_user.id.is_empty());
            serde_json::from_value::<UserReportsRow>(v.clone()).ok() == derived
        }),
        (&REPORT_USER_ENTRY, "/reportedUser", user_reports_row, |v| {
            let derived = UserReportsRow::deserialize(v.clone())
                .ok()
                .filter(|r| !r.reported_user.id.is_empty());
            serde_json::from_value::<UserReportsRow>(v.clone()).ok() == derived
        }),
        (
            &REPORTED_MESSAGE_TABLE,
            "",
            || json!({"_id": "r1", "message": report_message("m1"), "room": report_room(0), "ts": DATE}),
            |v| same(v, ReportedMessage::deserialize),
        ),
        (&MODERATION_REPORT_TABLE, "", moderation_report, |v| {
            same(v, ModerationReport::deserialize)
        }),
        (&REPORT_USER_ENTRY, "/reportedBy", moderation_report, |v| {
            same(v, ModerationReport::deserialize)
        }),
        (&REPORT_ROOM, "/room", moderation_report, |v| {
            same(v, ModerationReport::deserialize)
        }),
        (&EMAIL, "/reportedUser/emails/0", moderation_report, |v| {
            same(v, ModerationReport::deserialize)
        }),
    ];
    let mut n = 0;
    for (table, place, base, check) in cases {
        for rule in table.rules.iter().filter(|r| !r.omit) {
            for w in &wrong {
                // serde reads a struct from an array by position; the walk
                // takes only an object (as `wrong_types_are_handled_as_the_models_handle_them`).
                if w.is_array() && matches!(rule.class, Class::Object(_) | Class::Record(_)) {
                    continue;
                }
                let mut v = base();
                v.pointer_mut(place).unwrap()[rule.key] = w.clone();
                assert!(check(&v), "{}{place}.{} = {w}", table.name, rule.key);
                n += 1;
            }
        }
    }
    assert!(n > 1010, "{n}");
}

/// Ordinary data: every call, read receipt, joinable call, visitor,
/// contact, contact channel, agent, team (and team list entry), member
/// without a room key and moderation row, report user, report and
/// directory row and uploaded file of the captured fixtures (and the synthetic call of `tests/teams.rs`, the dev
/// server having no call provider, and the synthetic records of this file)
/// reads through the gate as through the derived code, and back from its
/// own serialization (the members without a key have none).
#[test]
fn member_fixtures_pass_unchanged() {
    fn fixture(name: &str) -> Value {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name);
        serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
    }
    fn same<T>(at: &str, items: Vec<Value>, derived: fn(Value) -> serde_json::Result<T>) -> usize
    where
        T: DeserializeOwned + serde::Serialize + PartialEq + std::fmt::Debug,
    {
        let mut n = 0;
        for x in items.into_iter().filter(Value::is_object) {
            let today = derived(x.clone()).unwrap();
            let gate: T = serde_json::from_value(x).unwrap();
            assert_eq!(gate, today, "{at}");
            let back: T = serde_json::from_value(serde_json::to_value(&gate).unwrap()).unwrap();
            assert_eq!(back, gate, "{at}: read back");
            n += 1;
        }
        n
    }
    let list = |name: &str, key: &str| -> Vec<Value> {
        fixture(name)[key].as_array().cloned().unwrap_or_default()
    };
    let synthetic_call = json!({
        "_id": "call1", "type": "direct", "rid": "r1", "status": 0,
        "users": [{"_id": "u1", "username": "alice", "name": "Alice", "avatarETag": null,
                   "ts": "2026-11-08T00:00:00.000Z", "joined": false}],
        "messages": {"started": "m1"}, "url": "https://meet.example/x",
        "createdBy": {"_id": "u1", "username": "alice", "name": "Alice"},
        "createdAt": "2026-11-08T00:00:00.000Z", "providerName": "jitsi",
        "capabilities": {"mic": true, "cam": true, "title": false},
        "chatAccess": {"rid": "r1", "membersWithoutAccess": [], "canInvite": false},
        "providerData": {"secret": 1}, "success": true
    });
    let calls = [
        list("teams/vc_list.json", "data"),
        vec![synthetic_call, call((0..3).map(member).collect())],
    ]
    .concat();
    let n = [
        same("calls", calls, VideoConference::deserialize),
        same(
            "receipts",
            list("synthetic_chat_get_message_read_receipts.json", "receipts"),
            ReadReceipt::deserialize,
        ),
        same(
            "joinable",
            [list("teams/vc_joinable.json", "calls"), vec![joinable(2)]].concat(),
            JoinableCall::deserialize,
        ),
        same(
            "visitors",
            vec![
                fixture("omnichannel/visitors_info.json")["visitor"].clone(),
                visitor(),
            ],
            Visitor::deserialize,
        ),
        same(
            "contacts",
            [
                vec![fixture("omnichannel/contacts_get.json")["contact"].clone()],
                list("omnichannel/contacts_search.json", "contacts"),
                vec![contact(3)],
            ]
            .concat(),
            Contact::deserialize,
        ),
        same(
            "channels",
            [
                list("omnichannel/contacts_channels.json", "channels"),
                vec![channel(0)],
            ]
            .concat(),
            ContactChannel::deserialize,
        ),
        same(
            "agents",
            [
                list("omnichannel/users_agent_list.json", "users"),
                vec![agent()],
            ]
            .concat(),
            LivechatAgent::deserialize,
        ),
    ];
    assert_eq!(n, [2, 4, 1, 2, 2, 2, 2]);

    // Teams: the single records, and the list entries whose team is
    // compared with the derived code of `Team` (their own keys beside it).
    let teams = [
        vec![
            fixture("teams/teams_info.json")["teamInfo"].clone(),
            fixture("teams/teams_create.json")["team"].clone(),
            fixture("teams/rooms_info_team_child.json")["team"].clone(),
        ],
        list("teams/teams_list.json", "teams"),
        list("teams/users_list_teams.json", "teams"),
        list("teams/teams_list_all.json", "teams"),
        vec![team()],
    ]
    .concat();
    let n_teams = same("teams", teams, Team::deserialize);
    let items = [
        list("teams/teams_list.json", "teams"),
        list("teams/teams_list_all.json", "teams"),
    ]
    .concat();
    assert_eq!(items.len(), 2);
    for x in items {
        let item: TeamListItem = serde_json::from_value(x.clone()).unwrap();
        assert_eq!(item.team, Team::deserialize(x.clone()).unwrap());
        assert_eq!(item.rooms, x["rooms"].as_u64());
        assert!(item.number_of_users.is_some());
    }
    for x in list("teams/users_list_teams.json", "teams") {
        let mine: UserTeam = serde_json::from_value(x.clone()).unwrap();
        assert_eq!(mine.team, Team::deserialize(x).unwrap());
        assert!(mine.is_owner);
    }
    // The members without a key (no `Serialize`: only the gate's parse).
    let mut n_keys = 0;
    for x in [
        list("e2e/get_users_of_room_without_key.json", "users"),
        vec![
            without_key("u1", "k"),
            json!({"_id": "u2", "public_key": "k"}),
        ],
    ]
    .concat()
    {
        use crate::rest::RawUserWithoutKey;
        let gate = from_value::<RawUserWithoutKey>(x.clone(), &RAW_USER_WITHOUT_KEY).unwrap();
        assert_eq!(gate, RawUserWithoutKey::deserialize(x).unwrap());
        n_keys += 1;
    }
    // Moderation: the captured list is empty; the synthetic rows and
    // reports of this file.
    let n_moderation = [
        same(
            "reported rows",
            [
                list("admin/moderation_reports_by_users.json", "reports"),
                vec![reported_row(3)],
            ]
            .concat(),
            ReportedMessagesRow::deserialize,
        ),
        same(
            "user rows",
            [
                list("admin/moderation_user_reports.json", "reports"),
                vec![json!({"reportedUser": report_user("u1"), "count": 3, "ts": DATE})],
            ]
            .concat(),
            UserReportsRow::deserialize,
        ),
        same(
            "report users",
            [
                list("admin/moderation_reports_by_user_id.json", "reports")
                    .iter()
                    .flat_map(|r| [r["reportedBy"].clone(), r["reportedUser"].clone()])
                    .collect(),
                vec![report_user("u1")],
            ]
            .concat(),
            ReportUser::deserialize,
        ),
        same(
            "reported messages",
            vec![
                json!({"_id": "r1", "message": report_message("m1"), "room": report_room(0), "ts": DATE}),
            ],
            ReportedMessage::deserialize,
        ),
        same(
            "reports",
            [
                list("admin/moderation_reports_by_user_id.json", "reports"),
                vec![moderation_report()],
            ]
            .concat(),
            ModerationReport::deserialize,
        ),
    ];
    let n_directory = same(
        "directory",
        [
            list("directory_channels.json", "result"),
            list("directory_users.json", "result"),
            list("directory_teams.json", "result"),
            vec![directory_room(), directory_user()],
        ]
        .concat(),
        crate::models::DirectoryEntry::deserialize,
    );
    assert_eq!(n_directory, 9);
    let n_files = same(
        "files",
        [list("channels_files.json", "files"), vec![file_item()]].concat(),
        crate::models::FileItem::deserialize,
    );
    assert_eq!(n_files, 3);
    assert_eq!((n_teams, n_keys), (7, 3));
    assert_eq!(n_moderation, [1, 4, 3, 1, 2]);
}
