//! The record endpoints beyond the message lists (`rest::record`): rooms,
//! subscriptions, users, search, teams, livechat, admin and moderation. Each
//! envelope shape gives the models of the `Value` parse it replaces, keeps
//! the other elements when one is refused, and a single record past the cap
//! is `Refused`. Decided by results, never by time.

#![allow(clippy::unwrap_used)]

mod common;

use common::{Chunks, chunk, serve_stream};
use rocketchat::bound;
use rocketchat::models::admin::{
    AdminRoom, AdminUser, ModerationReport, ReportedMessagesRow, UserInRole, UserReportedMessages,
    UserReportsByUser, UsersFilter,
};
use rocketchat::models::{
    Contact, ContactChannel, Inquiry, JoinableCall, LivechatAgent, Message, Paginated, Presence,
    ReadReceipt, Room, RoomInfoExtended, RoomSummary, SpotlightResult, Subscription, TeamMember,
    TeamRoomOfUser, UpdatedSince, User, UserSummary, VideoConference, Visitor, lenient,
};
use rocketchat::rest::admin::{ModerationFilter, Page as AdminPage};
use rocketchat::rest::{
    AgentQuery, LivechatPage, LivechatRoomsQuery, MemberFilter, Page, RestConfig,
    RoomMembersOptions, TeamRef, UserLookup,
};
use rocketchat::{Credentials, Error, RcDate, RestClient, ServerUrl, TlsConfig};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

/// Element weight cap of the tests that refuse by a small cap.
const SMALL_CAP: usize = 16 << 10;
/// Padding that puts an element past [`SMALL_CAP`].
const HEAVY_PAD: usize = 20_000;

fn client_with(port: u16, cap: usize) -> RestClient {
    let tls = TlsConfig::new().build().unwrap();
    let url = ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap();
    let config = RestConfig {
        element_weight_cap: cap,
        ..RestConfig::default()
    };
    let c = RestClient::with_config(url, &tls, config).unwrap();
    c.set_credentials(Some(Credentials::new("UID123", "SECRET-AUTH-TOKEN")));
    c
}

fn ok_json(body: impl Into<String>) -> (String, Vec<(String, String)>, Chunks) {
    ("200 OK".into(), Vec::new(), chunk(body))
}

/// A client of a server that answers every request with `body`.
async fn serving(body: &str, cap: usize) -> RestClient {
    let body = body.to_owned();
    let (port, _) = serve_stream(move |_| ok_json(body.clone())).await;
    client_with(port, cap)
}

async fn serve(body: &str) -> RestClient {
    serving(body, rocketchat::bound::ELEMENT_HARD_CAP).await
}

/// A client whose server answers `body` and refuses anything past
/// [`SMALL_CAP`].
async fn serve_small(body: &str) -> RestClient {
    serving(body, SMALL_CAP).await
}

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).unwrap()
}

// ===== today's parses, for the comparisons =====

fn value(body: &str) -> Value {
    serde_json::from_str(body).unwrap()
}

/// `rest::field`: the typed value under `key`.
fn old_field<T: DeserializeOwned>(body: &str, key: &str) -> T {
    serde_json::from_value(value(body)[key].clone()).unwrap()
}

/// `rest::paginated`: `lenient::counted` on the list under `key`.
fn old_paginated<T: DeserializeOwned>(body: &str, key: &str) -> Paginated<T> {
    let v = value(body);
    let num = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
    let c = lenient::counted::<T>(v[key].clone());
    Paginated {
        items: c.items,
        count: num("count"),
        offset: num("offset"),
        total: num("total"),
        raw_len: c.raw_len,
        refused: c.refused,
        dropped: c.dropped,
    }
}

/// `admin::paged`: [`old_paginated`] with the request's paging where the
/// answer has none.
fn old_paged<T: DeserializeOwned>(body: &str, key: &str, page: &AdminPage) -> Paginated<T> {
    let v = value(body);
    let has = |k: &str| v.get(k).and_then(Value::as_u64).is_some();
    let mut p = old_paginated(body, key);
    if !has("offset") {
        p.offset = page.offset;
    }
    if !has("count") {
        p.count = p.raw_len as u64;
    }
    p
}

/// `lenient::vec_from_value` on the list under `key` (missing: empty).
fn old_items<T: DeserializeOwned>(body: &str, key: &str) -> Vec<T> {
    lenient::vec_from_value(value(body).get(key).cloned().unwrap_or_default())
}

/// A room, user or other record's JSON with `pad` bytes of padding.
fn padded(id: &str, extra: &str, pad: usize) -> String {
    format!(
        r#"{{"_id":"{id}"{extra},"pad":"{}","_updatedAt":"2026-01-0{}T00:00:00.000Z"}}"#,
        "p".repeat(pad),
        if pad > 0 { 2 } else { 1 }
    )
}

fn message(id: &str, pad: usize) -> String {
    format!(
        r#"{{"_id":"{id}","rid":"R","msg":"{id}","pad":"{}","ts":{{"$date":5}},"u":{{"_id":"x","username":"x"}}}}"#,
        "p".repeat(pad)
    )
}

fn ids<T>(items: &[T], id: impl Fn(&T) -> &str) -> Vec<String> {
    items.iter().map(|t| id(t).to_owned()).collect()
}

// ===== parity on the captured fixtures =====

/// Every captured answer of a moved endpoint gives the models the `Value`
/// parse gave.
#[tokio::test]
async fn fixtures_parse_as_before() {
    for name in [
        "rooms_get.json",
        "rooms_get_updated_since.json",
        "subscriptions_get.json",
        "subscriptions_get_updated_since.json",
    ] {
        let body = fixture(name);
        let c = serve(&body).await;
        if name.starts_with("rooms") {
            let new = c.rooms_get(None).await.unwrap();
            let old: UpdatedSince<Room> = serde_json::from_value(value(&body)).unwrap();
            assert!(!new.update.is_empty() || !new.remove.is_empty(), "{name}");
            assert_eq!(new, old, "{name}");
            assert_eq!(new.raw_newest_updated, old.raw_newest_updated, "{name}");
        } else {
            let new = c.subscriptions_get(None).await.unwrap();
            let old: UpdatedSince<Subscription> = serde_json::from_value(value(&body)).unwrap();
            assert!(!new.update.is_empty() || !new.remove.is_empty(), "{name}");
            assert_eq!(new, old, "{name}");
            assert_eq!(new.raw_newest_updated, old.raw_newest_updated, "{name}");
        }
    }
    for name in [
        "subscriptions_get_one.json",
        "subscriptions_get_one_service.json",
        "subscriptions_get_one_service_groups.json",
        "subscriptions_get_one_service_later.json",
        "omnichannel/subscriptions_get_one_livechat.json",
    ] {
        let body = fixture(name);
        let c = serve(&body).await;
        let old: Subscription = old_field(&body, "subscription");
        assert_eq!(c.subscriptions_get_one("R").await.unwrap(), old, "{name}");
        let service = c.read_service_subscription("R").await.unwrap();
        assert_eq!(service, Some(old.service_fields()), "{name}");
    }
    for name in [
        "rooms_info.json",
        "teams/rooms_info_team_child.json",
        "omnichannel/rooms_info_served.json",
        "omnichannel/rooms_info_closed.json",
    ] {
        let body = fixture(name);
        let c = serve(&body).await;
        let old: Room = old_field(&body, "room");
        assert_eq!(c.rooms_info("R").await.unwrap(), old, "{name}");
        assert_eq!(c.rooms_info_by_name("n").await.unwrap(), old, "{name}");
        let old: RoomInfoExtended = serde_json::from_value(value(&body)).unwrap();
        assert_eq!(c.rooms_info_extended("R").await.unwrap(), old, "{name}");
    }
    for (name, key) in [
        ("channels_create.json", "channel"),
        ("groups_set_custom_fields.json", "group"),
        ("rooms_create_discussion.json", "discussion"),
        ("teams/teams_remove_room.json", "room"),
        ("teams/teams_update_room.json", "room"),
    ] {
        let body = fixture(name);
        let c = serve(&body).await;
        let old: Room = old_field(&body, key);
        let new = match key {
            "channel" => c.channels_create(&Default::default()).await,
            "group" => c.groups_set_custom_fields("R", &json!({})).await,
            "discussion" => c.rooms_create_discussion("R", "n", None, &[]).await,
            _ if name.contains("remove") => c.teams_remove_room(TeamRef::Id("T"), "R").await,
            _ => c.teams_update_room("R", true).await,
        };
        assert_eq!(new.unwrap(), old, "{name}");
    }
    for name in [
        "room_members.json",
        "room_members_online.json",
        "channels_members.json",
    ] {
        let body = fixture(name);
        let c = serve(&body).await;
        let new = c
            .room_members("R", &RoomMembersOptions::default())
            .await
            .unwrap();
        assert!(new.raw_len > 0, "{name}");
        assert_eq!(
            new,
            old_paginated::<UserSummary>(&body, "members"),
            "{name}"
        );
    }
    {
        let body = fixture("rooms_autocomplete.json");
        let new = serve(&body)
            .await
            .rooms_autocomplete_channel_and_private("x")
            .await
            .unwrap();
        let old: Vec<RoomSummary> = old_field(&body, "items");
        assert!(!new.is_empty());
        assert_eq!(new, old);
    }
    {
        let body = fixture("users_autocomplete.json");
        let new = serve(&body).await.users_autocomplete("x").await.unwrap();
        let old: Vec<UserSummary> = old_field(&body, "items");
        assert!(!new.is_empty());
        assert_eq!(new, old);
    }
    {
        let body = fixture("spotlight.json");
        let new = serve(&body).await.spotlight("x").await.unwrap();
        let old: SpotlightResult = serde_json::from_value(value(&body)).unwrap();
        assert!(!new.users.is_empty() || !new.rooms.is_empty());
        assert_eq!(new, old);
    }
    {
        let body = fixture("users_presence.json");
        let new = serve(&body).await.users_presence(None, &[]).await.unwrap();
        let old: Presence = serde_json::from_value(value(&body)).unwrap();
        assert!(!new.users.is_empty());
        assert_eq!(new, old);
    }
    for name in [
        "users_info.json",
        "users_info_status_expiry.json",
        "users_info_utc_offset.json",
    ] {
        let body = fixture(name);
        let new = serve(&body)
            .await
            .users_info(UserLookup::Id("U"))
            .await
            .unwrap();
        assert_eq!(new, old_field::<User>(&body, "user"), "{name}");
    }
    {
        let body = fixture("chat_search.json");
        let new = serve(&body)
            .await
            .search_messages("R", "x", 0, 10)
            .await
            .unwrap();
        let old: Vec<Message> = old_field(&body, "messages");
        assert!(!new.is_empty());
        assert_eq!(new, old);
    }
    {
        let body = fixture("method_call_provider_search.json");
        let new = serve(&body)
            .await
            .provider_search("x", None, 10)
            .await
            .unwrap();
        let outer = value(&body);
        let frame = value(outer["message"].as_str().unwrap());
        let old: Vec<Message> =
            serde_json::from_value(frame["result"]["message"]["docs"].clone()).unwrap();
        assert!(!new.is_empty());
        assert_eq!(new, old);
    }
    {
        let body = fixture("synthetic_chat_get_message_read_receipts.json");
        let new = serve(&body).await.message_read_receipts("M").await.unwrap();
        let old = lenient::counted::<ReadReceipt>(value(&body)["receipts"].clone()).items;
        assert!(!new.is_empty());
        assert_eq!(new, old);
    }
    {
        let body = fixture("rooms_media_confirm.json");
        let new = serve(&body)
            .await
            .confirm_media("R", "F", None, None, None)
            .await
            .unwrap();
        assert_eq!(new, old_field::<Message>(&body, "message"));
    }
    // Teams.
    for (name, key) in [
        ("teams/teams_list_rooms.json", "rooms"),
        ("teams/teams_list_children.json", "data"),
    ] {
        let body = fixture(name);
        let c = serve(&body).await;
        let mut old = old_paginated::<Room>(&body, key);
        let new = if key == "data" {
            old.count = old.raw_len as u64;
            c.teams_list_children(TeamRef::Id("T"), None, None, Page::new(0, 10))
                .await
        } else {
            c.teams_list_rooms(TeamRef::Id("T"), None, false, Page::new(0, 10))
                .await
        };
        let new = new.unwrap();
        assert!(new.raw_len > 0, "{name}");
        assert_eq!(new, old, "{name}");
    }
    {
        let body = fixture("teams/teams_list_rooms_of_user.json");
        let new = serve(&body)
            .await
            .teams_list_rooms_of_user(TeamRef::Id("T"), "U", false, Page::new(3, 10))
            .await
            .unwrap();
        let mut old = old_paginated::<TeamRoomOfUser>(&body, "rooms");
        old.offset = 3;
        assert!(new.raw_len > 0);
        assert_eq!(new, old);
    }
    {
        let body = fixture("teams/teams_members.json");
        let new = serve(&body)
            .await
            .teams_members(TeamRef::Id("T"), &MemberFilter::default(), Page::new(0, 10))
            .await
            .unwrap();
        assert!(new.raw_len > 0);
        assert_eq!(new, old_paginated::<TeamMember>(&body, "members"));
    }
    {
        let body = fixture("teams/teams_add_rooms.json");
        let new = serve(&body)
            .await
            .teams_add_rooms(TeamRef::Id("T"), &["R"])
            .await
            .unwrap();
        assert!(!new.is_empty());
        assert_eq!(new, old_items::<Room>(&body, "rooms"));
    }
    {
        let body = fixture("teams/rooms_available_for_teams.json");
        let new = serve(&body)
            .await
            .rooms_autocomplete_available_for_teams(None)
            .await
            .unwrap();
        assert_eq!(new, old_items::<Room>(&body, "items"));
    }
    {
        let body = fixture("teams/vc_list.json");
        let new = serve(&body)
            .await
            .videoconf_list("R", Page::new(0, 10))
            .await
            .unwrap();
        assert_eq!(new, old_paginated::<VideoConference>(&body, "data"));
    }
    // Livechat.
    for (name, key) in [
        ("omnichannel/contacts_history.json", "history"),
        ("omnichannel/visitors_chat_history.json", "history"),
        ("omnichannel/visitors_search_chats.json", "history"),
        ("omnichannel/livechat_rooms.json", "rooms"),
    ] {
        let body = fixture(name);
        let c = serve(&body).await;
        let page = LivechatPage::new(0, 10);
        let new = match name {
            n if n.contains("contacts") => c.omnichannel_contact_history("C", None, page).await,
            n if n.contains("chat_history") => {
                c.livechat_visitor_chat_history("R", "V", page).await
            }
            n if n.contains("search") => {
                c.livechat_visitor_search_chats("R", "V", None, false, false, page)
                    .await
            }
            _ => c.livechat_rooms(&LivechatRoomsQuery::default()).await,
        };
        assert_eq!(new.unwrap(), old_paginated::<Room>(&body, key), "{name}");
    }
    {
        let body = fixture("omnichannel/livechat_room_messages.json");
        let new = serve(&body)
            .await
            .livechat_room_messages("R", None, LivechatPage::new(0, 10), false)
            .await
            .unwrap();
        assert!(new.raw_len > 0);
        assert_eq!(new, old_paginated::<Message>(&body, "messages"));
    }
    {
        let body = fixture("omnichannel/inquiries_queued_for_user.json");
        let new = serve(&body)
            .await
            .livechat_inquiries_queued(None, None)
            .await
            .unwrap();
        assert_eq!(new, old_paginated::<Inquiry>(&body, "inquiries"));
    }
    for name in [
        "omnichannel/inquiries_get_one_queued.json",
        "omnichannel/inquiries_get_one_taken.json",
    ] {
        let body = fixture(name);
        let new = serve(&body)
            .await
            .livechat_inquiry_for_room("R")
            .await
            .unwrap();
        let old = value(&body)
            .get("inquiry")
            .cloned()
            .filter(|i| !i.is_null())
            .and_then(lenient::try_convert::<Inquiry>);
        assert_eq!(new, old, "{name}");
    }
    {
        let body = fixture("omnichannel/users_agent_list.json");
        let new = serve(&body)
            .await
            .livechat_agents(&AgentQuery::default())
            .await
            .unwrap();
        assert!(new.raw_len > 0);
        assert_eq!(new, old_paginated::<LivechatAgent>(&body, "users"));
    }
    // Admin and moderation (`paged`: the request's paging where the answer
    // has none, as `roles.getUsersInRole`'s `{users, total}`).
    let page = AdminPage::new(7, 10);
    {
        let body = fixture("admin/users_list_by_status.json");
        let new = serve(&body)
            .await
            .admin_users_list(&UsersFilter::default(), &page)
            .await
            .unwrap();
        assert!(new.raw_len > 0);
        assert_eq!(new, old_paged::<AdminUser>(&body, "users", &page));
    }
    {
        let body = fixture("admin/rooms_admin_rooms.json");
        let new = serve(&body)
            .await
            .admin_rooms("", &[], &page)
            .await
            .unwrap();
        assert!(new.raw_len > 0);
        assert_eq!(new, old_paged::<AdminRoom>(&body, "rooms", &page));
    }
    {
        let body = fixture("admin/roles_get_users_in_role.json");
        let new = serve(&body)
            .await
            .roles_get_users_in_role("admin", None, &page)
            .await
            .unwrap();
        assert!(new.raw_len > 0);
        assert_eq!(new, old_paged::<UserInRole>(&body, "users", &page));
    }
    {
        let body = fixture("admin/moderation_reports_by_users.json");
        let new = serve(&body)
            .await
            .moderation_reports_by_users(&ModerationFilter::default(), &page)
            .await
            .unwrap();
        assert_eq!(
            new,
            old_paged::<ReportedMessagesRow>(&body, "reports", &page)
        );
    }
    // Moderation reports of one message, and the report lists read as a
    // whole object, from a body made here (no captured fixture).
    let body = format!(
        r#"{{"reports":[{{"_id":"p1","description":"d","message":{},"ts":"2026-01-01T00:00:00.000Z"}},7],"user":{{"_id":"U"}},"messages":[{{"_id":"r1","message":{}}}],"count":1,"total":4,"success":true}}"#,
        message("m1", 0),
        message("m2", 0)
    );
    let c = serve(&body).await;
    let new = c.moderation_message_reports("M", &page).await.unwrap();
    assert_eq!(new, old_paged::<ModerationReport>(&body, "reports", &page));
    assert_eq!(new.dropped, 1);
    let new = c
        .moderation_user_reports_by_user_id("U", &page)
        .await
        .unwrap();
    assert_eq!(
        new,
        serde_json::from_value::<UserReportsByUser>(value(&body)).unwrap()
    );
    let new = c
        .moderation_user_reported_messages("U", None, &page)
        .await
        .unwrap();
    assert_eq!(
        new,
        serde_json::from_value::<UserReportedMessages>(value(&body)).unwrap()
    );
    assert_eq!(new.messages.len(), 1);
}

// ===== one refused element among good ones =====

/// A refused element of each list shape leaves the others, counted in
/// `refused`, never in `dropped`; the raw time of a refused room still moves
/// the delta's newest `_updatedAt`.
#[tokio::test]
async fn a_refused_element_leaves_the_others() {
    // `rooms.get`: `update` and `remove`, the refused room the newest.
    let body = format!(
        r#"{{"update":[{},{},{}],"remove":[{{"_id":"gone","_updatedAt":"2026-01-01T00:00:00.000Z"}}],"success":true}}"#,
        padded("a", r#","t":"c""#, 0),
        padded("big", r#","t":"c""#, HEAVY_PAD),
        padded("b", r#","t":"p""#, 0),
    );
    let c = serve_small(&body).await;
    let rooms = c.rooms_get(None).await.unwrap();
    assert_eq!(ids(&rooms.update, |r| &r.id), ["a", "b"]);
    assert_eq!(ids(&rooms.remove, |r| &r.id), ["gone"]);
    assert_eq!((rooms.refused, rooms.dropped), (1, 0));
    assert_eq!(
        rooms.raw_newest_updated.map(|d| d.to_iso()),
        Some("2026-01-02T00:00:00.000Z".to_owned())
    );
    // The same body read without the small cap: nothing refused.
    let all = serve(&body).await.rooms_get(None).await.unwrap();
    assert_eq!(all.update.len(), 3);
    assert_eq!(all.refused, 0);

    // `subscriptions.get`.
    let body = format!(
        r#"{{"update":[{},{}],"remove":[],"success":true}}"#,
        padded("s1", r#","rid":"r1","t":"c""#, 0),
        padded("s2", r#","rid":"r2","t":"c""#, HEAVY_PAD),
    );
    let subs = serve_small(&body)
        .await
        .subscriptions_get(None)
        .await
        .unwrap();
    assert_eq!(ids(&subs.update, |s| &s.id), ["s1"]);
    assert_eq!(subs.refused, 1);

    // Spotlight: a refused user and a refused room.
    let body = format!(
        r#"{{"users":[{},{}],"rooms":[{},{}],"success":true}}"#,
        padded("u1", r#","username":"u1""#, HEAVY_PAD),
        padded("u2", r#","username":"u2""#, 0),
        padded("r1", r#","t":"c","name":"r1""#, 0),
        padded("r2", r#","t":"c","name":"r2""#, HEAVY_PAD),
    );
    let s = serve_small(&body).await.spotlight("x").await.unwrap();
    assert_eq!(ids(&s.users, |u| &u.id), ["u2"]);
    assert_eq!(ids(&s.rooms, |r| &r.id), ["r1"]);

    // Presence.
    let body = format!(
        r#"{{"users":[{},{}],"full":true,"success":true}}"#,
        padded("u1", r#","status":"online""#, 0),
        padded("u2", r#","status":"online""#, HEAVY_PAD),
    );
    let p = serve_small(&body)
        .await
        .users_presence(None, &[])
        .await
        .unwrap();
    assert_eq!(ids(&p.users, |u| &u.id), ["u1"]);
    assert!(p.full);

    // Autocomplete lists.
    let body = format!(
        r#"{{"items":[{},{}],"success":true}}"#,
        padded("u1", "", HEAVY_PAD),
        padded("u2", "", 0),
    );
    let c = serve_small(&body).await;
    let users = c.users_autocomplete("u").await.unwrap();
    assert_eq!(ids(&users, |u| &u.id), ["u2"]);
    let rooms = c.rooms_autocomplete_channel_and_private("u").await.unwrap();
    assert_eq!(ids(&rooms, |r| &r.id), ["u2"]);
    let rooms = c
        .rooms_autocomplete_available_for_teams(None)
        .await
        .unwrap();
    assert_eq!(ids(&rooms, |r| &r.id), ["u2"]);

    // `chat.search`.
    let body = format!(
        r#"{{"messages":[{},{},{}],"success":true}}"#,
        message("m1", 0),
        message("m2", HEAVY_PAD),
        message("m3", 0),
    );
    let found = serve_small(&body)
        .await
        .search_messages("R", "x", 0, 10)
        .await
        .unwrap();
    assert_eq!(ids(&found, |m| &m.id), ["m1", "m3"]);

    // The provider search: its docs inside the `method.call` frame.
    let frame = format!(
        r#"{{"msg":"result","id":"1","result":{{"message":{{"docs":[{},{},{}]}}}}}}"#,
        message("d1", HEAVY_PAD),
        message("d2", 0),
        message("d3", 0),
    );
    let body = json!({ "success": true, "message": frame }).to_string();
    let found = serve_small(&body)
        .await
        .provider_search("x", Some("R"), 10)
        .await
        .unwrap();
    assert_eq!(ids(&found, |m| &m.id), ["d2", "d3"]);

    // A paginated list (members) keeps its numbers.
    let body = format!(
        r#"{{"members":[{},{}],"count":2,"offset":4,"total":9,"success":true}}"#,
        padded("u1", "", HEAVY_PAD),
        padded("u2", "", 0),
    );
    let m = serve_small(&body)
        .await
        .room_members("R", &RoomMembersOptions::default())
        .await
        .unwrap();
    assert_eq!(ids(&m.items, |u| &u.id), ["u2"]);
    assert_eq!((m.count, m.offset, m.total), (2, 4, 9));
    assert_eq!((m.raw_len, m.refused, m.dropped), (2, 1, 0));

    // Moderation: reported messages of a user, with the user beside them.
    let body = format!(
        r#"{{"user":{{"_id":"U","username":"u"}},"messages":[{{"_id":"r1","message":{}}},{{"_id":"r2","message":{}}}],"count":2,"offset":0,"total":2,"success":true}}"#,
        message("m1", 0),
        message("m2", HEAVY_PAD),
    );
    let r = serve_small(&body)
        .await
        .moderation_user_reported_messages("U", None, &AdminPage::new(0, 10))
        .await
        .unwrap();
    assert_eq!(ids(&r.messages, |m| &m.id), ["r1"]);
    assert_eq!(r.user.unwrap().id, "U");
    assert_eq!((r.count, r.total), (2, 2));
}

// ===== single records =====

/// A single record past the cap is `Refused`, its text without payload;
/// `team` and `parent` beside a room are lenient.
#[tokio::test]
async fn a_refused_single_record_is_refused() {
    let room = padded("SECRET-ROOM", r#","t":"c""#, HEAVY_PAD);
    let body = format!(r#"{{"room":{room},"success":true}}"#);
    let c = serve_small(&body).await;
    for e in [
        c.rooms_info("R").await.unwrap_err(),
        c.rooms_info_by_name("n").await.unwrap_err(),
        c.rooms_join("R", None).await.unwrap_err(),
        c.im_create("bob").await.unwrap_err(),
        c.rooms_info_extended("R").await.unwrap_err(),
    ] {
        assert!(matches!(e, Error::Refused), "{e:?}");
        assert!(!e.to_string().contains("SECRET"));
    }
    let user = padded("SECRET-USER", r#","username":"u""#, HEAVY_PAD);
    let c = serve_small(&format!(r#"{{"user":{user},"success":true}}"#)).await;
    let e = c.users_info(UserLookup::Id("U")).await.unwrap_err();
    assert!(matches!(e, Error::Refused), "{e:?}");
    let e = c.admin_user_info(UserLookup::Id("U")).await.unwrap_err();
    assert!(matches!(e, Error::Refused), "{e:?}");
    let sub = padded("SECRET-SUB", r#","rid":"R""#, HEAVY_PAD);
    let c = serve_small(&format!(r#"{{"subscription":{sub},"success":true}}"#)).await;
    let e = c.subscriptions_get_one("R").await.unwrap_err();
    assert!(matches!(e, Error::Refused), "{e:?}");
    let e = c.read_service_subscription("R").await.unwrap_err();
    assert!(matches!(e, Error::Refused), "{e:?}");
    let c = serve_small(&format!(
        r#"{{"message":{},"success":true}}"#,
        message("SECRET-MSG", HEAVY_PAD)
    ))
    .await;
    let e = c
        .confirm_media("R", "F", None, None, None)
        .await
        .unwrap_err();
    assert!(matches!(e, Error::Refused), "{e:?}");

    // A refused team beside a kept room: the room, no team.
    let body = format!(
        r#"{{"room":{},"team":{{"_id":"T","name":"t","type":0,"roomId":"R","pad":"{}"}},"parent":{{"_id":"P","t":"c"}},"success":true}}"#,
        padded("R", r#","t":"c""#, 0),
        "p".repeat(HEAVY_PAD)
    );
    let info = serve_small(&body)
        .await
        .rooms_info_extended("R")
        .await
        .unwrap();
    assert_eq!(info.room.id, "R");
    assert!(info.team.is_none());
    assert_eq!(info.parent.unwrap().id, "P");

    // Lenient single fetches: a refused inquiry or report is none.
    let c = serve_small(&format!(
        r#"{{"inquiry":{},"report":{},"success":true}}"#,
        padded("I", r#","rid":"R""#, HEAVY_PAD),
        padded("P", "", HEAVY_PAD)
    ))
    .await;
    assert_eq!(c.livechat_inquiry_for_room("R").await.unwrap(), None);
    assert_eq!(c.moderation_report_info("P").await.unwrap(), None);
}

/// `subscriptions.getOne` of a room the user left (`null`), and the
/// absent and `null` parts of the other shapes, read as before.
#[tokio::test]
async fn absent_and_null_parts_read_as_before() {
    let c = serve(r#"{"subscription":null,"success":true}"#).await;
    assert_eq!(c.read_service_subscription("R").await.unwrap(), None);
    assert!(matches!(
        c.subscriptions_get_one("R").await.unwrap_err(),
        Error::Json(_)
    ));
    // Missing keys: today's protocol error, or an empty default.
    let c = serve(r#"{"success":true}"#).await;
    for e in [
        c.rooms_info("R").await.unwrap_err(),
        c.users_info(UserLookup::Id("U")).await.unwrap_err(),
        c.search_messages("R", "x", 0, 1)
            .await
            .map(drop)
            .unwrap_err(),
        c.message_read_receipts("M").await.map(drop).unwrap_err(),
        c.users_autocomplete("x").await.map(drop).unwrap_err(),
    ] {
        assert!(
            e.to_string().starts_with("unexpected response: missing `"),
            "{e}"
        );
    }
    assert_eq!(c.rooms_get(None).await.unwrap(), UpdatedSince::default());
    assert_eq!(c.spotlight("x").await.unwrap(), SpotlightResult::default());
    assert_eq!(
        c.users_presence(None, &[]).await.unwrap(),
        Presence::default()
    );
    assert_eq!(
        c.rooms_info_extended("R").await.unwrap(),
        RoomInfoExtended::default()
    );
    assert!(
        c.teams_add_rooms(TeamRef::Id("T"), &[])
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(c.livechat_inquiry_for_room("R").await.unwrap(), None);
    assert_eq!(c.moderation_report_info("P").await.unwrap(), None);
    let r = c
        .moderation_user_reports_by_user_id("U", &AdminPage::new(0, 1))
        .await
        .unwrap();
    assert_eq!(r, UserReportsByUser::default());
    let r = c
        .moderation_user_reported_messages("U", None, &AdminPage::new(0, 1))
        .await
        .unwrap();
    assert_eq!(r, UserReportedMessages::default());
    // A `null` room in `rooms.info` was an invalid type, as was a body that
    // is not an object for the whole-object shapes.
    let c = serve(r#"{"room":null,"success":true}"#).await;
    assert!(matches!(
        c.rooms_info("R").await.unwrap_err(),
        Error::Json(_)
    ));
    assert!(matches!(
        c.rooms_info_extended("R").await.unwrap_err(),
        Error::Json(_)
    ));
    let c = serve("null").await;
    assert!(matches!(
        c.rooms_get(None).await.unwrap_err(),
        Error::Json(_)
    ));
    assert!(matches!(
        c.spotlight("x").await.unwrap_err(),
        Error::Json(_)
    ));
    // The provider search: a `null` result is not a search result; a
    // `null` message has no docs.
    let frame = |result: &str| {
        json!({ "success": true, "message": format!(r#"{{"msg":"result","id":"1","result":{result}}}"#) })
            .to_string()
    };
    let c = serve(&frame("null")).await;
    assert!(matches!(
        c.provider_search("x", None, 1).await.unwrap_err(),
        Error::Json(_)
    ));
    let c = serve(&frame(r#"{"message":null}"#)).await;
    assert!(c.provider_search("x", None, 1).await.unwrap().is_empty());
}

/// Repeated keys: the last one wins, as in a `Value`.
#[tokio::test]
async fn repeated_keys_take_the_last() {
    let body = format!(
        r#"{{"update":[{}],"remove":[{{"_id":"x"}}],"update":[{},{}],"success":true}}"#,
        padded("a", r#","t":"c""#, 0),
        padded("b", r#","t":"c""#, 0),
        padded("c", r#","t":"c""#, 0),
    );
    let new = serve(&body).await.rooms_get(None).await.unwrap();
    let old: UpdatedSince<Room> = serde_json::from_value(value(&body)).unwrap();
    assert_eq!(ids(&new.update, |r| &r.id), ["b", "c"]);
    assert_eq!(new, old);

    let body = format!(
        r#"{{"users":[{}],"rooms":[],"users":[{}],"full":false,"full":true}}"#,
        padded("u1", "", 0),
        padded("u2", "", 0),
    );
    let c = serve(&body).await;
    let s = c.spotlight("x").await.unwrap();
    assert_eq!(
        s,
        serde_json::from_value::<SpotlightResult>(value(&body)).unwrap()
    );
    assert_eq!(ids(&s.users, |u| &u.id), ["u2"]);
    let p = c.users_presence(None, &[]).await.unwrap();
    assert_eq!(p, serde_json::from_value::<Presence>(value(&body)).unwrap());
    assert!(p.full);
}

/// A `rooms.get` past 8 MiB (streamed) gives what the same rooms give in a
/// small answer.
#[tokio::test]
async fn a_long_room_delta_reads_as_a_short_one() {
    const ROOMS: usize = 9_000;
    let room = |i: usize| padded(&format!("r{i}"), r#","t":"c""#, 1_000);
    let (port, _) = serve_stream(move |req| {
        let short = req.contains("updatedSince");
        let n = if short { 3 } else { ROOMS };
        let head = std::iter::once(r#"{"success":true,"update":["#.to_owned());
        let items = (0..n).map(move |i| format!("{}{}", if i == 0 { "" } else { "," }, room(i)));
        let tail = std::iter::once(r#"],"remove":[]}"#.to_owned());
        let body: Chunks = Box::new(head.chain(items).chain(tail).map(String::into_bytes));
        ("200 OK".into(), Vec::new(), body)
    })
    .await;
    let c = client_with(port, rocketchat::bound::ELEMENT_HARD_CAP);
    let (started, _) = rocketchat::rest::streamed_parses();
    let long = c.rooms_get(None).await.unwrap();
    assert!(rocketchat::rest::streamed_parses().0 > started);
    assert_eq!(long.update.len(), ROOMS);
    let short = c
        .rooms_get(Some(RcDate::from_millis(1).unwrap()))
        .await
        .unwrap();
    assert_eq!(long.update[..3], short.update[..]);
    assert_eq!(long.raw_newest_updated, short.raw_newest_updated);
}

// ===== commit 6: the gates of rooms, subscriptions and users =====

/// A room or subscription whose own or placing id is over 255 bytes is
/// refused by the gate in a delta: counted in `refused`, never `dropped`,
/// the others kept.
#[tokio::test]
async fn room_id_over_255_refused() {
    let long = "L".repeat(256);
    let body = format!(
        r#"{{"update":[{},{},{},{}],"remove":[],"success":true}}"#,
        padded("a", r#","t":"c""#, 0),
        padded(&long, r#","t":"c""#, 0),
        padded("p", &format!(r#","t":"p","prid":"{long}""#), 0),
        padded("b", r#","t":"p""#, 0),
    );
    let rooms = serve(&body).await.rooms_get(None).await.unwrap();
    assert_eq!(ids(&rooms.update, |r| &r.id), ["a", "b"]);
    assert_eq!((rooms.refused, rooms.dropped), (2, 0));
    let body = format!(
        r#"{{"update":[{},{}],"remove":[],"success":true}}"#,
        padded("s1", r#","rid":"r1","t":"c""#, 0),
        padded("s2", &format!(r#","rid":"{long}","t":"c""#), 0),
    );
    let subs = serve(&body).await.subscriptions_get(None).await.unwrap();
    assert_eq!(ids(&subs.update, |s| &s.id), ["s1"]);
    assert_eq!((subs.refused, subs.dropped), (1, 0));
    // A single record: `Refused`, nothing of the id in the text.
    let body = format!(
        r#"{{"room":{},"success":true}}"#,
        padded(&long, r#","t":"c""#, 0)
    );
    let e = serve(&body).await.rooms_info("R").await.unwrap_err();
    assert!(matches!(e, Error::Refused), "{e:?}");
    assert!(!e.to_string().contains("LLL"));
}

/// A `remove` entry whose `_id` or `rid` is over 255 bytes or not a string
/// is refused, never looked up.
#[tokio::test]
async fn removed_id_over_255_refused() {
    let long = "L".repeat(256);
    let body = format!(
        r#"{{"update":[],"remove":[{{"_id":"gone"}},{{"_id":"{long}"}},{{"_id":"x","rid":"{long}"}},{{"_id":5}},{{"_id":"ok","rid":null}},{{"_id":"{at}","rid":"{at}"}}],"success":true}}"#,
        at = "A".repeat(255)
    );
    let rooms = serve(&body).await.rooms_get(None).await.unwrap();
    let at = "A".repeat(255);
    assert_eq!(ids(&rooms.remove, |r| &r.id), ["gone", "ok", at.as_str()]);
    assert_eq!((rooms.refused, rooms.dropped), (3, 0));
    let subs = serve(&body).await.subscriptions_get(None).await.unwrap();
    assert_eq!(ids(&subs.remove, |r| &r.id), ["gone", "ok", at.as_str()]);
    assert_eq!(subs.refused, 3);
}

/// The service room's `customFields` past their bounds: every service read
/// and write says so, never "the marker is gone".
#[tokio::test]
async fn service_room_with_dropped_fields_is_unreadable() {
    let fields = json!({"rustketService": {"v": 1, "owner": "U1"}, "pad": "x".repeat(300 * 1024)});
    let room =
        json!({"_id": "R", "t": "p", "usersCount": 1, "u": {"_id": "U1"}, "customFields": fields});
    let sub = json!({"_id": "s", "rid": "R", "t": "p", "u": {"_id": "U1"}, "roles": ["owner"],
        "open": false, "alert": false, "f": false, "customFields": fields});
    let body =
        json!({"room": room, "group": room, "subscription": sub, "success": true}).to_string();
    let c = serve(&body).await;
    let e = c.read_service_fields("R").await.unwrap_err();
    assert!(matches!(e, Error::ServiceDataUnreadable), "{e:?}");
    let e = c.read_service_subscription("R").await.unwrap_err();
    assert!(matches!(e, Error::ServiceDataUnreadable), "{e:?}");
    let f = rocketchat::models::ServiceFields::new("U1");
    let e = c.write_service_fields("R", &f).await.unwrap_err();
    assert!(matches!(e, Error::ServiceDataUnreadable), "{e:?}");
    // Within their bounds: read as before.
    let small = json!({"rustketService": {"v": 1, "owner": "U1"}});
    let body = json!({"room": {"_id": "R", "t": "p", "customFields": small},
        "subscription": {"_id": "s", "rid": "R", "customFields": small}, "success": true})
    .to_string();
    let c = serve(&body).await;
    assert!(c.read_service_fields("R").await.unwrap().is_some());
    assert!(
        c.read_service_subscription("R")
            .await
            .unwrap()
            .unwrap()
            .is_some()
    );
}

/// `isLastOwner` beside a flattened gated room stays the team's.
#[tokio::test]
async fn team_room_of_user_keeps_is_last_owner() {
    let body = json!({"rooms": [
        {"_id": "R1", "t": "p", "name": "a", "isLastOwner": true, "topic": "t".repeat(70_000)},
        {"_id": "R2", "t": "c", "name": "b", "isLastOwner": false},
    ], "success": true})
    .to_string();
    let rooms = serve(&body)
        .await
        .teams_list_rooms_of_user(TeamRef::Id("T"), "U", false, Page::default())
        .await
        .unwrap()
        .items;
    assert_eq!(ids(&rooms, |r| &r.room.id), ["R1", "R2"]);
    assert_eq!(
        rooms.iter().map(|r| r.is_last_owner).collect::<Vec<_>>(),
        [true, false]
    );
    assert!(rooms[0].room.bounded.topic_cut);
}

// ===== commit 6d: member-written records outside the main ones =====

/// `video-conference.list`: a call whose id is over 255 bytes is refused
/// and counted, the others kept.
#[tokio::test]
async fn videoconf_list_counts_a_refused_call() {
    let call = |id: &str| json!({"_id": id, "type": "videoconference", "rid": "R", "status": 1});
    let body = json!({
        "data": [call("c1"), call(&"c".repeat(300)), call("c3")],
        "count": 3, "offset": 0, "total": 3, "success": true,
    })
    .to_string();
    let page = serve(&body)
        .await
        .videoconf_list("R", Page::new(0, 10))
        .await
        .unwrap();
    assert_eq!(ids(&page.items, |c| &c.id), ["c1", "c3"]);
    assert_eq!((page.raw_len, page.refused, page.dropped), (3, 1, 0));
}

/// A client signed in as `uid` (`None`: signed out) of a server that
/// answers every request with `body`.
async fn serve_as(body: &str, uid: Option<&str>) -> RestClient {
    let c = serve(body).await;
    c.set_credentials(uid.map(|u| Credentials::new(u, "SECRET-AUTH-TOKEN")));
    c
}

/// A `video-conference.info` body of `n` members, `me` first and then
/// `m1`..; `heavy` sets every field of a member, its strings at their
/// bounds.
fn call_info(n: usize, heavy: bool) -> String {
    let users: Vec<Value> = (0..n)
        .map(|i| {
            let mut u = json!({"_id": call_member_id(i), "username": format!("user{i}"),
                               "ts": "2026-11-08T00:00:00.000Z", "joined": true});
            if heavy {
                u["name"] = json!("😀".repeat(bound::MAX_LABEL));
                u["username"] = json!(format!("{i:0>255}"));
                u["avatarETag"] = json!("e".repeat(bound::MAX_TOKEN));
                for k in ["joinedAt", "declinedAt", "leftAt", "ringingAt"] {
                    u[k] = json!("2026-11-08T00:00:00.000Z");
                }
                u["declined"] = json!(false);
            }
            u
        })
        .collect();
    json!({"_id": "c1", "type": "videoconference", "rid": "R", "status": 1,
           "providerName": "jitsi", "users": users, "success": true})
    .to_string()
}

fn call_member_id(i: usize) -> String {
    if i == 0 {
        "me".to_owned()
    } else {
        format!("m{i}")
    }
}

/// The member ids of [`call_info`] at the server's places `r`, in order.
fn server_order(r: std::ops::Range<usize>) -> Vec<String> {
    r.map(call_member_id).collect()
}

/// `video-conference.info` of a call past [`bound::MAX_CALL_MEMBERS`]
/// keeps the signed-in user's own entry, moved last, before it the
/// server's last 999 in their order; a client not in the call or signed
/// out gets the server's last 1,000; a call of exactly 1,000 keeps the
/// server's order; when the members' share keeps fewer than 1,000, the own
/// entry is still kept, last, after the server's last members.
#[tokio::test]
async fn videoconf_info_keeps_the_signed_in_member() {
    let body = call_info(1_500, false);
    let got = serve_as(&body, Some("me")).await.videoconf_info("c1").await;
    let mut want = server_order(501..1_500);
    want.push("me".into());
    assert_eq!(ids(&got.unwrap().users, |u| &u.id), want);
    for uid in [Some("UID123"), None] {
        let got = serve_as(&body, uid).await.videoconf_info("c1").await;
        let got = ids(&got.unwrap().users, |u| &u.id);
        assert_eq!(got, server_order(500..1_500), "{uid:?}");
    }
    let body = call_info(bound::MAX_CALL_MEMBERS, false);
    let got = serve_as(&body, Some("me")).await.videoconf_info("c1").await;
    let got = ids(&got.unwrap().users, |u| &u.id);
    assert_eq!(got, server_order(0..bound::MAX_CALL_MEMBERS));
    let body = call_info(1_500, true);
    let got = serve_as(&body, Some("me")).await.videoconf_info("c1").await;
    let got = ids(&got.unwrap().users, |u| &u.id);
    assert!(got.len() < bound::MAX_CALL_MEMBERS, "{}", got.len());
    let (last, rest) = got.split_last().unwrap();
    assert_eq!(last, "me");
    assert_eq!(rest, server_order(1_500 - rest.len()..1_500));
}

/// `video-conference.info` reads what the whole-body read gave (the gate's
/// `Deserialize` on the body), signed in or not: an API error envelope is
/// [`Error::Api`]; a call whose `_id` is over 255 bytes and a body that is
/// not an object are [`Error::Json`] with the gate's fixed texts; an object
/// without the call's keys, `users` that is not an array and non-object
/// entries in a long list read as before.
#[tokio::test]
async fn videoconf_info_errors_as_before() {
    for uid in [Some("me"), None] {
        let r = serve_as(r#"{"success":false,"error":"not-found"}"#, uid)
            .await
            .videoconf_info("c1")
            .await;
        assert!(
            matches!(&r, Err(Error::Api { error: Some(e), .. }) if e == "not-found"),
            "{uid:?} {r:?}"
        );
    }
    let mut long = value(&call_info(1_500, false));
    long["_id"] = json!("c".repeat(300));
    let mut odd = value(&call_info(1_500, false));
    odd["users"][1_497] = json!("me");
    odd["users"][1_498] = json!(null);
    odd["users"][1_499] = json!({"_id": 5});
    for (body, text) in [
        (long.to_string(), Some(bound::REFUSED_TEXT)),
        ("[1,2]".to_owned(), Some(bound::INVALID_TEXT)),
        (r#""me""#.to_owned(), Some(bound::INVALID_TEXT)),
        (r#"{"success":true}"#.to_owned(), None),
        (r#"{"_id":"c1","rid":"R","users":"me"}"#.to_owned(), None),
        (odd.to_string(), None),
    ] {
        let old = serde_json::from_value::<VideoConference>(value(&body));
        assert_eq!(old.as_ref().err().map(ToString::to_string).as_deref(), text);
        for uid in [Some("me"), None] {
            let r = serve_as(&body, uid).await.videoconf_info("c1").await;
            match (&r, &old) {
                (Err(Error::Json(e)), Err(o)) => assert_eq!(e.to_string(), o.to_string()),
                (Ok(new), Ok(o)) if uid.is_none() || o.users.len() < 1_000 => assert_eq!(new, o),
                (Ok(new), Ok(o)) => {
                    // Signed in as `me`: the same call, `me` moved last.
                    let mut want = o.clone();
                    want.users = o.users[1..].to_vec();
                    want.users.push(new.users.last().unwrap().clone());
                    assert_eq!(new.users.last().unwrap().id, "me");
                    assert_eq!(new, &want);
                }
                _ => panic!("{r:?} {old:?}"),
            }
        }
    }
}

/// `chat.getMessageReadReceipts`: a receipt whose `userId` is over 255
/// bytes is left out, never kept as a reader with an empty id.
#[tokio::test]
async fn read_receipts_drop_only_the_refused_reader() {
    let fixture = value(&fixture("synthetic_chat_get_message_read_receipts.json"));
    let mut body = fixture.clone();
    body["receipts"].as_array_mut().unwrap().push(json!({
        "_id": "x", "roomId": "R", "userId": "u".repeat(300), "messageId": "M",
        "user": {"_id": "u", "username": "mallory"},
    }));
    let new = serve(&body.to_string())
        .await
        .message_read_receipts("M")
        .await
        .unwrap();
    let old = lenient::counted::<ReadReceipt>(fixture["receipts"].clone()).items;
    assert_eq!(old.len(), 4);
    assert_eq!(new, old);
}

/// `video-conference.joinable` through the record transport: the fixture
/// reads as before, a long name is cut, participants are capped, a call
/// with an over-long id is left out, a body past 8 MiB is streamed, and a
/// call past the element cap is left out (only the record transport weighs
/// an element against its cap).
#[tokio::test]
async fn joinable_calls_through_records() {
    let body = fixture("teams/vc_joinable.json");
    let c = serve(&body).await;
    assert_eq!(
        c.videoconf_joinable().await.unwrap(),
        old_items::<JoinableCall>(&body, "calls")
    );
    let call = |id: &str, name: String, participants: usize| {
        json!({
            "callId": id, "name": name, "usersCount": participants, "joined": false,
            "declined": false,
            "participants": (0..participants)
                .map(|i| json!({"_id": format!("p{i}"), "username": format!("p{i}")}))
                .collect::<Vec<_>>(),
        })
    };
    let mut heavy = call("heavy", "h".into(), 1);
    heavy["pad"] = json!("p".repeat(HEAVY_PAD));
    let body = json!({"calls": [heavy, call("c1", "n".into(), 1)], "success": true}).to_string();
    let got = serve_small(&body).await.videoconf_joinable().await.unwrap();
    assert_eq!(ids(&got, |c| &c.call_id), ["c1"]);
    let mut calls = vec![
        call("c0", "Weekly".into(), 50),
        call(&"c".repeat(300), "x".into(), 1),
    ];
    calls.extend((1..10).map(|i| call(&format!("c{i}"), "n".repeat(1 << 20), 2)));
    let body = json!({"calls": calls, "success": true}).to_string();
    assert!(body.len() > 9 << 20);
    let c = serve(&body).await;
    let (started, _) = rocketchat::rest::streamed_parses();
    let got = c.videoconf_joinable().await.unwrap();
    assert!(rocketchat::rest::streamed_parses().0 > started);
    let want: Vec<String> = (0..10).map(|i| format!("c{i}")).collect();
    assert_eq!(ids(&got, |c| &c.call_id), want);
    assert_eq!(got[0].participants.len(), bound::MAX_JOINABLE_PARTICIPANTS);
    assert!(
        got[1..]
            .iter()
            .all(|c| c.name.chars().count() == bound::MAX_LABEL)
    );
}

/// `livechat/visitors.info` through the record transport: the fixture reads
/// as before, a visitor whose id is over 255 bytes is [`Error::Refused`]
/// (before: a JSON error), a missing `visitor` is a protocol error.
#[tokio::test]
async fn visitor_info_through_records() {
    let body = fixture("omnichannel/visitors_info.json");
    let got = serve(&body).await.livechat_visitor_info("V").await.unwrap();
    assert_eq!(got, old_field::<Visitor>(&body, "visitor"));
    assert_eq!(got.email(), Some("omnicap-v-1794094719964@example.com"));
    let mut v = value(&body);
    v["visitor"]["_id"] = json!("v".repeat(300));
    let r = serve(&v.to_string()).await.livechat_visitor_info("V").await;
    assert!(matches!(r, Err(Error::Refused)), "{r:?}");
    let r = serve(r#"{"success":true}"#)
        .await
        .livechat_visitor_info("V")
        .await;
    assert!(matches!(r, Err(Error::Protocol(_))), "{r:?}");
}

/// The three contact readers read their fixtures as before; `contacts.get`
/// gives `None` for a missing, `null`, refused contact and a 404; the
/// search and the channels are read from a stream past 8 MiB. Only the
/// record transport weighs an element against its cap: past it a contact
/// is `None` from `contacts.get` and a channel is dropped from the channels.
#[tokio::test]
async fn contacts_keep_their_fixtures() {
    let body = fixture("omnichannel/contacts_get.json");
    let got = serve(&body).await.omnichannel_contact("C").await.unwrap();
    let old = value(&body)
        .get("contact")
        .cloned()
        .and_then(lenient::try_convert::<Contact>);
    assert!(got.is_some());
    assert_eq!(got, old);
    let mut v = value(&body);
    v["contact"]["_id"] = json!("c".repeat(300));
    for body in [
        v.to_string(),
        r#"{"contact":null,"success":true}"#.to_owned(),
        r#"{"success":true}"#.to_owned(),
    ] {
        let got = serve(&body).await.omnichannel_contact("C").await.unwrap();
        assert_eq!(got, None);
    }
    let (port, _) = serve_stream(|_| {
        (
            "404 Not Found".into(),
            Vec::new(),
            chunk(r#"{"success":false,"error":"error-contact-not-found"}"#),
        )
    })
    .await;
    let got = client_with(port, bound::ELEMENT_HARD_CAP)
        .omnichannel_contact("C")
        .await
        .unwrap();
    assert_eq!(got, None);
    let mut v = value(&fixture("omnichannel/contacts_get.json"));
    v["contact"]["pad"] = json!("p".repeat(HEAVY_PAD));
    let got = serve_small(&v.to_string())
        .await
        .omnichannel_contact("C")
        .await
        .unwrap();
    assert_eq!(got, None);
    // Past 8 MiB: streamed, the long name cut.
    let mut v = value(&fixture("omnichannel/contacts_get.json"));
    v["contact"]["name"] = json!("n".repeat(9 << 20));
    let c = serve(&v.to_string()).await;
    let (started, _) = rocketchat::rest::streamed_parses();
    let got = c.omnichannel_contact("C").await.unwrap().unwrap();
    assert!(rocketchat::rest::streamed_parses().0 > started);
    assert_eq!(got.name.unwrap().chars().count(), bound::MAX_LABEL);

    let body = fixture("omnichannel/contacts_search.json");
    let got = serve(&body)
        .await
        .omnichannel_contacts_search(None, None, LivechatPage::default())
        .await
        .unwrap();
    assert_eq!(got, old_paginated::<Contact>(&body, "contacts"));
    let body = fixture("omnichannel/contacts_channels.json");
    let got = serve(&body)
        .await
        .omnichannel_contact_channels("C")
        .await
        .unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got, old_items::<ContactChannel>(&body, "channels"));

    let channel = |i: usize, label: usize| {
        json!({"name": "api", "visitor": {"visitorId": format!("v{i}")},
               "details": {"type": "app", "label": "l".repeat(label)}})
    };
    let mut heavy = channel(0, 1);
    heavy["pad"] = json!("p".repeat(HEAVY_PAD));
    let body = json!({"channels": [heavy, channel(1, 1)], "success": true}).to_string();
    let got = serve_small(&body)
        .await
        .omnichannel_contact_channels("C")
        .await
        .unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].visitor.visitor_id, "v1");
    // Past 8 MiB: streamed, each long label cut.
    let channels: Vec<Value> = (0..10).map(|i| channel(i, 1 << 20)).collect();
    let body = json!({"channels": channels, "success": true}).to_string();
    assert!(body.len() > 9 << 20);
    let c = serve(&body).await;
    let (started, _) = rocketchat::rest::streamed_parses();
    let got = c.omnichannel_contact_channels("C").await.unwrap();
    assert!(rocketchat::rest::streamed_parses().0 > started);
    assert_eq!(got.len(), 10);
    assert!(got.iter().all(|ch| {
        ch.details
            .as_ref()
            .unwrap()
            .label
            .as_deref()
            .unwrap()
            .chars()
            .count()
            == bound::MAX_LABEL
    }));
}

/// `omnichannel/contacts.search`: a contact whose id is over 255 bytes is
/// refused and counted, the others kept; the page is read from a stream
/// past 8 MiB; a contact past the element cap is refused and counted (only
/// the record transport weighs an element against its cap).
#[tokio::test]
async fn contact_search_drops_only_the_refused_contact() {
    let contact = |id: &str, name: String| json!({"_id": id, "name": name, "unknown": false});
    let mut heavy = contact("heavy", "h".into());
    heavy["pad"] = json!("p".repeat(HEAVY_PAD));
    let body = json!({
        "contacts": [heavy, contact("c2", "n".into())],
        "count": 2, "offset": 0, "total": 2, "success": true,
    })
    .to_string();
    let page = serve_small(&body)
        .await
        .omnichannel_contacts_search(None, None, LivechatPage::new(0, 2))
        .await
        .unwrap();
    assert_eq!(ids(&page.items, |c| &c.id), ["c2"]);
    assert_eq!((page.raw_len, page.refused, page.dropped), (2, 1, 0));
    let body = json!({
        "contacts": [
            contact("c1", "n".repeat(5 << 20)),
            contact(&"c".repeat(300), "x".into()),
            contact("c3", "n".repeat(5 << 20)),
        ],
        "count": 3, "offset": 0, "total": 3, "success": true,
    })
    .to_string();
    let c = serve(&body).await;
    let (started, _) = rocketchat::rest::streamed_parses();
    let page = c
        .omnichannel_contacts_search(Some("x"), None, LivechatPage::new(0, 3))
        .await
        .unwrap();
    assert!(rocketchat::rest::streamed_parses().0 > started);
    assert_eq!(ids(&page.items, |c| &c.id), ["c1", "c3"]);
    assert_eq!((page.raw_len, page.refused, page.dropped), (3, 1, 0));
    assert_eq!(page.total, 3);
    assert!(
        page.items
            .iter()
            .all(|c| c.name.as_deref().unwrap().chars().count() == bound::MAX_LABEL)
    );
}

/// `livechat/users/agent`: an agent whose id (the forward's target) is over
/// 255 bytes is refused and counted, never offered with an empty id.
#[tokio::test]
async fn livechat_agents_drop_only_the_refused_agent() {
    let agent = |id: &str| json!({"_id": id, "username": id.get(..8).unwrap_or(id), "name": "A"});
    let body = json!({
        "users": [agent("a1"), agent(&"a".repeat(300)), agent("a3")],
        "count": 3, "offset": 0, "total": 3, "success": true,
    })
    .to_string();
    let page = serve(&body)
        .await
        .livechat_agents(&AgentQuery::default())
        .await
        .unwrap();
    assert_eq!(ids(&page.items, |a| &a.id), ["a1", "a3"]);
    assert_eq!((page.raw_len, page.refused, page.dropped), (3, 1, 0));
}

// ===== commit 6d, writer 3: teams, members without a key, moderation =====

/// The team readers read their fixtures as before, now through the record
/// transport (a body past 8 MiB is streamed); a missing `teamInfo` or
/// `team` is the protocol error `field` gave, a missing `teams` list of
/// `users.listTeams` an empty list.
#[tokio::test]
async fn team_readers_keep_their_fixtures() {
    use rocketchat::models::{Team, TeamListItem, UserTeam};
    use rocketchat::rest::CreateTeam;
    let body = fixture("teams/teams_info.json");
    let got = serve(&body)
        .await
        .teams_info(TeamRef::Id("T"))
        .await
        .unwrap();
    assert_eq!(got, old_field::<Team>(&body, "teamInfo"));
    let body = fixture("teams/teams_create.json");
    let c = serve(&body).await;
    let old = old_field::<Team>(&body, "team");
    let create = CreateTeam {
        name: "t".into(),
        ..CreateTeam::default()
    };
    assert_eq!(c.teams_create(&create).await.unwrap(), old);
    assert_eq!(c.channels_convert_to_team("R").await.unwrap(), old);
    assert_eq!(c.groups_convert_to_team("R").await.unwrap(), old);
    let body = fixture("teams/teams_list.json");
    let c = serve(&body).await;
    let got = c.teams_list(Page::default()).await.unwrap();
    assert_eq!(got.items.len(), 1);
    assert_eq!(got, old_paginated::<TeamListItem>(&body, "teams"));
    assert_eq!(c.teams_list_all(Page::default()).await.unwrap(), got);
    let body = fixture("teams/users_list_teams.json");
    let got = serve(&body).await.users_list_teams("U").await.unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got, old_items::<UserTeam>(&body, "teams"));

    let c = serve(r#"{"success":true}"#).await;
    assert!(matches!(
        c.teams_info(TeamRef::Id("T")).await,
        Err(Error::Protocol(_))
    ));
    assert!(matches!(
        c.channels_convert_to_team("R").await,
        Err(Error::Protocol(_))
    ));
    assert!(matches!(
        c.teams_list(Page::default()).await,
        Err(Error::Protocol(_))
    ));
    assert_eq!(c.users_list_teams("U").await.unwrap(), Vec::new());

    // Past 8 MiB: streamed; the name over its bound is empty, the team kept.
    let mut v = value(&fixture("teams/teams_info.json"));
    v["teamInfo"]["name"] = json!("n".repeat(9 << 20));
    let c = serve(&v.to_string()).await;
    let (started, _) = rocketchat::rest::streamed_parses();
    let got = c.teams_info(TeamRef::Id("T")).await.unwrap();
    assert!(rocketchat::rest::streamed_parses().0 > started);
    assert_eq!(got.name, "");
    assert_eq!(got.room_id, "6aefd8abff2338a3f2a2fab0");

    // Only the record transport weighs an element against its cap (the
    // streamed-parse counter is shared by the tests running beside this one).
    let mut v = value(&fixture("teams/teams_info.json"));
    v["teamInfo"]["pad"] = json!("p".repeat(HEAVY_PAD));
    v["team"] = v["teamInfo"].clone();
    v["teams"] = json!([v["teamInfo"].clone(), {"_id": "t2", "roomId": "r2"}]);
    let c = serve_small(&v.to_string()).await;
    assert!(matches!(
        c.teams_info(TeamRef::Id("T")).await,
        Err(Error::Refused)
    ));
    assert!(matches!(c.teams_create(&create).await, Err(Error::Refused)));
    assert!(matches!(
        c.channels_convert_to_team("R").await,
        Err(Error::Refused)
    ));
    assert!(matches!(
        c.groups_convert_to_team("R").await,
        Err(Error::Refused)
    ));
    let mine = c.users_list_teams("U").await.unwrap();
    assert_eq!(ids(&mine, |t| &t.team.id), ["t2"]);
}

/// A team list entry whose `_id` or `roomId` is over 255 bytes is refused
/// and counted, never listed with an empty id; the others are kept.
#[tokio::test]
async fn team_lists_drop_only_the_entry_with_a_long_id() {
    let team = |id: &str, rid: &str| json!({"_id": id, "name": "t", "type": 0, "roomId": rid, "rooms": 1, "isOwner": true});
    let body = json!({
        "teams": [team("t1", "r1"), team(&"t".repeat(300), "r2"), team("t3", &"r".repeat(300)),
                  team("t4", "r4")],
        "count": 4, "offset": 0, "total": 4, "success": true,
    })
    .to_string();
    let c = serve(&body).await;
    let page = c.teams_list(Page::default()).await.unwrap();
    assert_eq!(ids(&page.items, |t| &t.team.id), ["t1", "t4"]);
    assert_eq!((page.raw_len, page.refused, page.dropped), (4, 2, 0));
    let page = c.teams_list_all(Page::default()).await.unwrap();
    assert_eq!(ids(&page.items, |t| &t.team.id), ["t1", "t4"]);
    assert_eq!((page.raw_len, page.refused, page.dropped), (4, 2, 0));
    let mine = c.users_list_teams("U").await.unwrap();
    assert_eq!(ids(&mine, |t| &t.team.id), ["t1", "t4"]);
}

/// `e2e.getUsersOfRoomWithoutKey` reads its fixture as before, through the
/// record transport (a body past 8 MiB is streamed); a member whose id is
/// over 255 bytes is refused and a member whose public key is over 16 KiB
/// is skipped as one without a key.
#[tokio::test]
async fn users_without_key_through_records() {
    let body = fixture("e2e/get_users_of_room_without_key.json");
    let got = serve(&body)
        .await
        .e2e_users_of_room_without_key("R")
        .await
        .unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].user_id, "ebGaj7x9sYuAAaKZC");
    let key = value(&body)["users"][0]["e2e"]["public_key"].clone();
    assert_eq!(got[0].public_key, key.as_str().unwrap());
    let user = |id: &str, key: &str| json!({"_id": id, "e2e": {"public_key": key}});
    let long_key = "k".repeat(1 << 20);
    let mut users: Vec<Value> = (0..10).map(|i| user(&format!("l{i}"), &long_key)).collect();
    users.push(user(&"u".repeat(300), "jwk"));
    users.push(user("good", "jwk"));
    let body = json!({"users": users, "success": true}).to_string();
    assert!(body.len() > 9 << 20);
    let c = serve(&body).await;
    let (started, _) = rocketchat::rest::streamed_parses();
    let got = c.e2e_users_of_room_without_key("R").await.unwrap();
    assert!(rocketchat::rest::streamed_parses().0 > started);
    assert_eq!(ids(&got, |u| &u.user_id), ["good"]);
    assert_eq!(got[0].public_key, "jwk");
    // Only the record transport weighs an element against its cap.
    let mut heavy = user("heavy", "jwk");
    heavy["pad"] = json!("p".repeat(HEAVY_PAD));
    let body = json!({"users": [heavy, user("good", "jwk")], "success": true}).to_string();
    let got = serve_small(&body)
        .await
        .e2e_users_of_room_without_key("R")
        .await
        .unwrap();
    assert_eq!(ids(&got, |u| &u.user_id), ["good"]);
    let got = serve(r#"{"success":true}"#)
        .await
        .e2e_users_of_room_without_key("R")
        .await
        .unwrap();
    assert!(got.is_empty());
}

/// `e2e.fetchUsersWaitingForGroupKey` gates each entry of each room: an
/// over-long key or id skips that member only.
#[tokio::test]
async fn waiting_users_are_gated_per_entry() {
    let body = json!({
        "usersWaitingForE2EKeys": {
            "r1": [
                {"_id": "long-key", "public_key": "k".repeat(1 << 20)},
                {"_id": "good", "public_key": "jwk"},
                {"_id": "u".repeat(300), "public_key": "jwk"},
                7,
            ],
            "r2": [{"_id": "good2", "public_key": "jwk2"}],
        },
        "success": true,
    })
    .to_string();
    let got = serve(&body)
        .await
        .e2e_users_waiting_for_group_key(&["r1", "r2"])
        .await
        .unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(ids(&got["r1"], |u| &u.user_id), ["good"]);
    assert_eq!(got["r1"][0].public_key, "jwk");
    assert_eq!(ids(&got["r2"], |u| &u.user_id), ["good2"]);
}

/// `moderation.userReports`: a row whose reported user has no usable id
/// (absent, or over 255 bytes) is refused and counted, never listed with
/// an empty id; `moderation.reportsByUsers` refuses a row whose `userId`
/// is over 255 bytes the same way.
#[tokio::test]
async fn user_reports_drop_only_the_row_without_a_user_id() {
    let row = |user: Value| json!({"reportedUser": user, "count": 1});
    let body = json!({
        "reports": [row(json!({"_id": "u1"})), row(json!({"username": "x"})),
                    row(json!({"_id": "u".repeat(300)})), row(json!({"_id": "u4"}))],
        "count": 4, "offset": 0, "total": 4, "success": true,
    })
    .to_string();
    let page = serve(&body)
        .await
        .moderation_user_reports(&ModerationFilter::default(), &AdminPage::new(0, 4))
        .await
        .unwrap();
    assert_eq!(ids(&page.items, |r| &r.reported_user.id), ["u1", "u4"]);
    assert_eq!((page.raw_len, page.refused, page.dropped), (4, 2, 0));

    let row = |id: &str| json!({"userId": id, "count": 1, "message": "m".repeat(5000)});
    let body = json!({
        "reports": [row("a1"), row(&"a".repeat(300)), row("a3")],
        "count": 3, "offset": 0, "total": 3, "success": true,
    })
    .to_string();
    let page = serve(&body)
        .await
        .moderation_reports_by_users(&ModerationFilter::default(), &AdminPage::new(0, 3))
        .await
        .unwrap();
    assert_eq!(ids(&page.items, |r| &r.user_id), ["a1", "a3"]);
    assert_eq!((page.raw_len, page.refused, page.dropped), (3, 1, 0));
    assert!(
        page.items.iter().all(|r| {
            r.message.as_deref().unwrap().chars().count() == bound::MAX_REPORT_ROW_TEXT
        })
    );
}

/// `directory` (commit 6b-3): a row past the element cap is left out (only
/// the record transport weighs a row against its cap), a row with an
/// over-long id is refused and one that is not a row is dropped, each
/// alone; the fixtures read as through `serde_json`; a body past 8 MiB is
/// streamed and its long titles and topics are cut.
#[tokio::test]
async fn directory_rows_through_records() {
    use rocketchat::models::DirectoryEntry;
    use rocketchat::rest::Query;
    let q = Query::new().push("type", "channels");
    let row = |id: &str, text: &str| {
        json!({"_id": id, "t": "c", "name": id, "fname": text, "topic": text, "usersCount": 2,
               "ts": "2026-11-07T21:48:45.593Z"})
    };
    let mut heavy = row("heavy", "h");
    heavy["pad"] = json!("p".repeat(HEAVY_PAD));
    let body = json!({"result": [row("r1", "a"), heavy, row("r3", "b")],
                      "count": 3, "offset": 0, "total": 3, "success": true})
    .to_string();
    let page = serve_small(&body).await.directory(&q).await.unwrap();
    assert_eq!(ids(&page.items, |r| &r.id), ["r1", "r3"]);
    assert_eq!((page.raw_len, page.refused, page.dropped), (3, 1, 0));

    for name in [
        "directory_channels.json",
        "directory_users.json",
        "directory_teams.json",
    ] {
        let body = fixture(name);
        let got = serve(&body).await.directory(&q).await.unwrap();
        assert_eq!(
            got,
            old_paginated::<DirectoryEntry>(&body, "result"),
            "{name}"
        );
        assert!(!got.items.is_empty() && got.total > 0, "{name}");
    }

    let body = json!({"result": [row("r1", "a"), row(&"r".repeat(300), "x"), json!(5),
                                 json!({"name": "no id"}), row("r5", "b")],
                      "count": 5, "offset": 25, "total": 60, "success": true})
    .to_string();
    let page = serve(&body).await.directory(&q).await.unwrap();
    assert_eq!(ids(&page.items, |r| &r.id), ["r1", "r5"]);
    assert_eq!((page.raw_len, page.refused, page.dropped), (5, 1, 2));
    assert_eq!((page.offset, page.total), (25, 60));

    let rows: Vec<Value> = (0..10)
        .map(|i| row(&format!("r{i}"), &"t".repeat(1 << 20)))
        .collect();
    let body =
        json!({"result": rows, "count": 10, "offset": 0, "total": 10, "success": true}).to_string();
    assert!(body.len() > 9 << 20);
    let c = serve(&body).await;
    let (started, _) = rocketchat::rest::streamed_parses();
    let page = c.directory(&q).await.unwrap();
    assert!(rocketchat::rest::streamed_parses().0 > started);
    assert_eq!(page.items.len(), 10);
    assert!(page.items.iter().all(|r| {
        r.fname.as_deref().unwrap().chars().count() == bound::MAX_LABEL
            && r.topic.as_deref().unwrap().chars().count() == bound::MAX_LABEL
    }));
}

/// `im.members` and the files lists (`channels.files`, `groups.files`,
/// `im.files`) read one record at a time: a member or a file past the cap is
/// left out alone. The captured answers give the models of the whole-body
/// read; a file with an over-long id is refused and a non-object dropped,
/// each counted, and the page keeps the server's numbers; encrypted
/// metadata over 64 KiB is dropped and marked.
#[tokio::test]
async fn files_and_direct_members_through_records() {
    use rocketchat::models::{FileItem, RoomType};
    let opts = RoomMembersOptions::default();
    let body = format!(
        r#"{{"members":[{},{}],"count":2,"offset":4,"total":9,"success":true}}"#,
        padded("u1", "", HEAVY_PAD),
        padded("u2", "", 0),
    );
    let m = serve_small(&body)
        .await
        .im_members("D", &opts)
        .await
        .unwrap();
    assert_eq!(ids(&m.items, |u| &u.id), ["u2"]);
    assert_eq!((m.count, m.offset, m.total), (2, 4, 9));
    assert_eq!((m.raw_len, m.refused, m.dropped), (2, 1, 0));
    let file = |id: &str| json!({"_id": id, "name": format!("{id}.txt"), "size": 3});
    let mut heavy = file("heavy");
    heavy["pad"] = json!("p".repeat(HEAVY_PAD));
    let body = json!({"files": [file("f1"), heavy, file("f3")],
                      "count": 3, "offset": 0, "total": 3, "success": true})
    .to_string();
    for t in [RoomType::Channel, RoomType::Private, RoomType::Direct] {
        let p = serve_small(&body)
            .await
            .room_files(t, "R", None, None, 0, 25)
            .await
            .unwrap();
        assert_eq!(ids(&p.items, |f| &f.id), ["f1", "f3"], "{t:?}");
        assert_eq!((p.raw_len, p.refused, p.dropped), (3, 1, 0));
    }

    let body = fixture("channels_files.json");
    let got = serve(&body)
        .await
        .room_files(RoomType::Channel, "R", None, None, 0, 25)
        .await
        .unwrap();
    assert_eq!(got.items.len(), 2);
    assert_eq!(got, old_paginated::<FileItem>(&body, "files"));
    let body = fixture("channels_members.json");
    let got = serve(&body).await.im_members("D", &opts).await.unwrap();
    assert!(!got.items.is_empty());
    assert_eq!(got, old_paginated::<UserSummary>(&body, "members"));

    let mut big = file("f5");
    big["content"] = json!({"algorithm": "rc.v1.aes-sha2", "ciphertext": "c".repeat(70 << 10)});
    let body = json!({"files": [file("f1"), file(&"f".repeat(300)), json!(5), big],
                      "count": 4, "offset": 25, "total": 60, "success": true})
    .to_string();
    let p = serve(&body)
        .await
        .room_files(RoomType::Channel, "R", None, None, 25, 25)
        .await
        .unwrap();
    assert_eq!(ids(&p.items, |f| &f.id), ["f1", "f5"]);
    assert_eq!((p.raw_len, p.refused, p.dropped), (4, 1, 1));
    assert_eq!((p.offset, p.total), (25, 60));
    assert!(p.has_more());
    assert!(p.items[1].content.is_none() && p.items[1].content_dropped);
}
