//! A room's details, members, message lists and files, and a user's card
//! (`Room.details`, `members`, `message_list`, `files`,
//! `Account.user_card`) against the mock server of `support/mock_rc.rs`,
//! with the rooms of `support/rooms.rs` and the routes and fixtures of
//! `support/details.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use rustket_ffi::{
    ArchiveAction, FfiError, FileKind, FileShape, MembersPage, MessageListKind, PresenceStatus,
    Refusal, RoomActions, RoomKind, UserRef,
};
use serde_json::{Value, json};
use support::account::*;
use support::details::*;
use support::find::{DM_JONAS, extra_rooms, permission_changed, serve_rooms};
use support::mock_rc::{Gate, MockRc, Reply, UID, WAIT};
use support::proxied;
use support::rooms::*;

fn refused(refusal: Refusal) -> FfiError {
    FfiError::Refused { refusal }
}

/// A broadcast room of the account.
const CAST: &str = "r-cast";

/// The permissions of this slice, granted to `user` (alice's role) unless
/// `except` names them.
fn permissions(mock: &MockRc, except: &[&str]) {
    let list: Vec<Value> = [
        "create-d",
        "leave-c",
        "leave-p",
        "view-c-room",
        "view-d-room",
    ]
    .into_iter()
    .map(|id| {
        let roles = if except.contains(&id) {
            json!(["admin"])
        } else {
            json!(["admin", "user"])
        };
        json!({"_id": id, "roles": roles, "_updatedAt": iso(T0)})
    })
    .collect();
    mock.route(
        "GET",
        "/api/v1/permissions.listAll",
        Reply::json(200, json!({"update": list, "remove": [], "success": true})),
    );
}

/// The texts of [`MAIN`] in these tests.
fn main_texts() -> Value {
    json!({"topic": "The topic", "announcement": "Read **this**",
           "description": "Line one\nLine two", "usersCount": 2})
}

/// The account names people by their real names.
fn real_names(s: &Setup) {
    let mut prefs = s.rk.room_list_prefs();
    prefs.real_names = Some(true);
    s.rk.set_room_list_prefs(prefs);
}

/// A signed-in account with the rooms of `support::rooms`, [`MAIN`] with
/// its texts, the hidden direct message with jonas and a broadcast room,
/// the permissions but `except` and the routes of this slice.
fn setup_details(name: &str, except: &'static [&'static str]) -> (Setup, DetailsRoutes) {
    let s = setup_with(name, move |mock| {
        permissions(mock, except);
        let (mut subs, all) = extra_rooms();
        let mut all: Vec<Value> = all
            .into_iter()
            .map(|r| {
                if r["_id"] == MAIN {
                    room(MAIN, "c", main_texts())
                } else {
                    r
                }
            })
            .collect();
        subs.push(sub(CAST, "c", 0, None));
        all.push(room(CAST, "c", json!({"ro": true, "broadcast": true})));
        serve_rooms(mock, subs, all);
    });
    let routes = DetailsRoutes::install(&s.mock);
    (s, routes)
}

/// The room's details from the workspace, without a request: names, kind,
/// avatar, the texts with their line breaks, the count, the marks and the
/// actions the desktop offers; a direct message names its partner; a
/// broadcast room is marked; a thread's handle answers for its room.
#[test]
fn details_of_rooms() {
    if proxied() {
        return;
    }
    let (s, _routes) = setup_details("details-rooms", &[]);
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    let before = s.mock.requests().len();
    let d = details(&room).unwrap();
    assert_eq!(d.rid, MAIN);
    assert_eq!(d.name, "main");
    assert_eq!(d.room_name, "main");
    assert_eq!(d.kind, RoomKind::Channel);
    assert!(
        d.avatar_url.ends_with("/avatar/room/r-main?size=128"),
        "{}",
        d.avatar_url
    );
    assert_eq!(d.topic.as_deref(), Some("The topic"));
    // Markup is not rendered.
    assert_eq!(d.announcement.as_deref(), Some("Read **this**"));
    assert_eq!(d.description.as_deref(), Some("Line one\nLine two"));
    assert_eq!(d.member_count, Some(2));
    assert!(!d.read_only && !d.archived && !d.encrypted && !d.broadcast);
    assert!(d.joined);
    assert!(!d.favorite);
    assert_eq!(d.dm_username, None);
    assert_eq!(
        d.actions,
        RoomActions {
            favorite: true,
            hide: true,
            leave: true,
            invite: false,
            invite_link: false,
            edit: false,
            archive: ArchiveAction::NotOffered,
            delete: false,
        }
    );
    // Nothing was asked for it (a room handle's own requests aside).
    let asked: Vec<String> = s.mock.requests()[before..]
        .iter()
        .map(|r| r.path.clone())
        .filter(|p| !p.contains("history") && !p.contains("subscriptions.read"))
        .collect();
    assert!(asked.is_empty(), "{asked:?}");

    let dm = open(&s.account, DM_JONAS, &RoomRec::new()).unwrap();
    let d = details(&dm).unwrap();
    assert_eq!(d.kind, RoomKind::Direct);
    assert_eq!(d.dm_username.as_deref(), Some("jonas"));
    assert_eq!(d.room_name, "jonas");
    assert!(d.avatar_url.contains("/avatar/jonas"), "{}", d.avatar_url);
    // Direct messages are left by hiding them, not by `leave`.
    assert!(!d.actions.leave);

    let cast = open(&s.account, CAST, &RoomRec::new()).unwrap();
    let d = details(&cast).unwrap();
    assert!(d.read_only && d.broadcast);
    assert_eq!(d.topic, None);

    let threads = ThreadRoutes::install(&s.mock, &s.rooms);
    let thread_obs = RoomRec::new();
    let _room = open(&s.account, THREADS, &thread_obs).unwrap();
    thread_obs.wait_timeline("the room's first page", first_page);
    let th = open_thread(&s.account, THREADS, &mid(THREADS, 0), &RoomRec::new()).unwrap();
    assert_eq!(details(&th).unwrap().rid, THREADS);
    room.detach();
    assert_eq!(details(&room), Err(FfiError::UnknownRoom));
    drop(threads);
}

/// Without the permission to leave a channel, `leave` is not offered.
#[test]
fn actions_follow_the_permissions() {
    if proxied() {
        return;
    }
    let (s, _routes) = setup_details("details-perms", &["leave-c"]);
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let d = details(&room).unwrap();
    assert!(!d.actions.leave);
    assert!(d.actions.favorite && d.actions.hide);
}

/// A topic changed elsewhere, a favourite set from another client and a
/// member joining each publish the room's timeline with a new
/// `details_digest`, and `details` then answers the change.
#[test]
fn details_follow_changes() {
    if proxied() {
        return;
    }
    let (s, _routes) = setup_details("details-changes", &[]);
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    let first = obs.wait_timeline("the first timeline", |_| true);
    let mut digest = first.header.details_digest;
    let mut changed = |what: &str| {
        let t = obs.wait_timeline(what, |t| t.header.details_digest != digest);
        digest = t.header.details_digest;
    };

    let mut texts = main_texts();
    texts["topic"] = json!("A new topic");
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/rooms-changed"),
        json!(["updated", room_event(MAIN, texts.clone())]),
    );
    changed("the topic");
    assert_eq!(
        details(&room).unwrap().topic.as_deref(),
        Some("A new topic")
    );

    let mut favourite = sub_event(MAIN);
    favourite["f"] = json!(true);
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", favourite]),
    );
    changed("the favourite");
    assert!(details(&room).unwrap().favorite);

    texts["usersCount"] = json!(3);
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/rooms-changed"),
        json!(["updated", room_event(MAIN, texts)]),
    );
    changed("the member count");
    assert_eq!(details(&room).unwrap().member_count, Some(3));
}

/// Every other field of `details` reaches `on_timeline` with a new digest
/// too: the announcement, the description, archived, a rename (through the
/// user's subscription) and an action withdrawn with its permission.
#[test]
fn every_field_reaches_the_digest() {
    if proxied() {
        return;
    }
    let (s, _routes) = setup_details("details-every-field", &[]);
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    let mut digest = obs
        .wait_timeline("the first timeline", |_| true)
        .header
        .details_digest;
    let mut changed = |what: &str| {
        let t = obs.wait_timeline(what, |t| t.header.details_digest != digest);
        digest = t.header.details_digest;
    };
    let mut texts = main_texts();
    for (key, value) in [
        ("announcement", json!("Now")),
        ("description", json!("About")),
        ("archived", json!(true)),
    ] {
        texts[key] = value;
        s.mock.stream(
            "stream-notify-user",
            &format!("{UID}/rooms-changed"),
            json!(["updated", room_event(MAIN, texts.clone())]),
        );
        changed(key);
    }
    let mut renamed = sub_event(MAIN);
    renamed["name"] = json!("renamed");
    renamed["_updatedAt"] = json!({"$date": T0 + 5_000});
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/subscriptions-changed"),
        json!(["updated", renamed]),
    );
    changed("the name");
    let d = details(&room).unwrap();
    assert_eq!(d.name, "renamed");
    assert_eq!(d.announcement.as_deref(), Some("Now"));
    assert_eq!(d.description.as_deref(), Some("About"));
    assert!(d.archived);

    let quiet_obs = RoomRec::new();
    let quiet = open(&s.account, QUIET, &quiet_obs).unwrap();
    let before = quiet_obs
        .wait_timeline("the first timeline", |_| true)
        .header
        .details_digest;
    assert!(details(&quiet).unwrap().actions.leave);
    permission_changed(&s.mock, "leave-c", &["admin"]);
    quiet_obs.wait_timeline("leave withdrawn", |t| t.header.details_digest != before);
    assert!(!details(&quiet).unwrap().actions.leave);
}

/// Hostile texts: a megabyte of description and announcement, bidi and
/// control characters; each text at most 2,000 characters, the name one
/// line of at most 300.
#[test]
fn details_are_bounded() {
    if proxied() {
        return;
    }
    let s = setup_with("details-bounds", |mock| {
        permissions(mock, &[]);
        let mut all = rooms();
        for r in &mut all {
            if r["_id"] == MAIN {
                r["fname"] = json!(format!("long\n{}", "n".repeat(100_000)));
                r["description"] = json!(format!("one\u{202E}\u{7}\n{}", "word ".repeat(200_000)));
                r["announcement"] = json!("x".repeat(1 << 20));
                r["topic"] = json!(" \n \u{2066} ");
            }
        }
        serve_rooms(mock, subscriptions(), all);
    });
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let d = details(&room).unwrap();
    let description = d.description.unwrap();
    assert!(description.starts_with("one\nword word"));
    // At most 2,000: the white space before the `…` is dropped.
    assert!((1990..=2000).contains(&description.chars().count()));
    assert!(description.ends_with('…'));
    assert_eq!(d.announcement.unwrap().chars().count(), 2000);
    assert_eq!(d.topic, None);
    assert!(d.name.chars().count() <= 300 && !d.name.contains('\n'));
}

/// The captured member list: the request as the desktop's list makes it,
/// the rows (the owner's role, names as the timeline gives them, the
/// avatar), the total, no next page; a filter and "online only" reach the
/// server; a direct message asks `im.members`.
#[test]
fn a_page_of_members() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_details("details-members", &[]);
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    routes.members.push(captured("members.json", MAIN));
    let page = members(&room, "", false, 0).unwrap();
    let req = s.mock.wait_request(|r| r.is("GET", MEMBERS_PATH));
    assert_eq!(req.query_param("roomId").as_deref(), Some(MAIN));
    assert_eq!(req.query_param("count").as_deref(), Some("25"));
    assert_eq!(req.query_param("offset").as_deref(), Some("0"));
    assert_eq!(req.query_param("filter"), None);
    assert_eq!(page.total, 2);
    assert_eq!(page.next_offset, None);
    assert_eq!(page.rows.len(), 2);
    let (alice, bob) = (&page.rows[0], &page.rows[1]);
    assert_eq!(alice.user_id, UID);
    assert_eq!(alice.username, "alice");
    assert_eq!(alice.roles, ["owner"]);
    assert_eq!(alice.status, PresenceStatus::Offline);
    assert_eq!(bob.user_id, CAPTURED_BOB);
    assert_eq!(bob.username, "bob");
    // The default: user names, not real names.
    assert_eq!(bob.name, "bob");
    assert!(bob.roles.is_empty());
    assert!(
        bob.avatar_url.ends_with("/avatar/bob?size=128"),
        "{}",
        bob.avatar_url
    );

    real_names(&s);
    routes.members.push(captured("members.json", MAIN));
    let page = members(&room, "  bo ", true, 25).unwrap();
    assert_eq!(page.rows[1].name, "Bob");
    assert_eq!(
        last_param(&s.mock, MEMBERS_PATH, "filter").as_deref(),
        Some("bo")
    );
    assert_eq!(
        last_param(&s.mock, MEMBERS_PATH, "offset").as_deref(),
        Some("25")
    );
    let status = s
        .mock
        .requests_to("GET", MEMBERS_PATH)
        .last()
        .unwrap()
        .clone();
    assert!(status.query.contains("status"), "{}", status.query);

    let dm = open(&s.account, DM_JONAS, &RoomRec::new()).unwrap();
    members(&dm, "", false, 0).unwrap();
    assert_eq!(asked(&s.mock, IM_MEMBERS_PATH), 1);
    assert_eq!(asked(&s.mock, MEMBERS_PATH), 2);
}

/// A hostile member list: 10,000 members, a megabyte of name, ids and user
/// names longer than 255 bytes, a member without a user name, 42 roles.
/// At most 25 rows, none of what is left out, names one line of at
/// most 300 characters, the row's roles only the desktop's three.
#[test]
fn members_are_bounded() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_details("details-members-bounds", &[]);
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    real_names(&s);
    let member = |id: &str, username: Option<&str>, name: &str| {
        let mut m = json!({"_id": id, "name": name, "status": "online"});
        if let Some(u) = username {
            m["username"] = json!(u);
        }
        m
    };
    let mut all = vec![
        member(&"i".repeat(256), Some("long-id"), "x"),
        member("long-username", Some(&"u".repeat(256)), "x"),
        member("no-username", None, "x"),
    ];
    let mut huge = member(
        "huge",
        Some("huge"),
        &format!("big\n{}", "n ".repeat(512 * 1024)),
    );
    let mut roles: Vec<Value> = (0..40).map(|i| json!(format!("role-{i}"))).collect();
    roles.push(json!("moderator"));
    roles.push(json!("owner"));
    huge["roles"] = json!(roles);
    all.push(huge);
    all.extend((0..10_000).map(|i| member(&format!("m-{i:05}"), Some(&format!("m{i}")), "M")));
    routes.members.push(page("members", all));
    let page: MembersPage = members(&room, "", false, 0).unwrap();
    assert_eq!(page.rows.len(), 25);
    assert_eq!(page.next_offset, Some(25));
    let ids: Vec<&str> = page.rows.iter().map(|r| r.user_id.as_str()).collect();
    assert_eq!(ids[0], "huge");
    for left_out in ["long-username", "no-username"] {
        assert!(!ids.contains(&left_out), "{left_out}");
    }
    assert!(ids.iter().all(|id| id.len() <= 255));
    let huge = &page.rows[0];
    assert_eq!(huge.name.chars().count(), 300);
    assert!(huge.name.starts_with("big n n") && huge.name.ends_with('…'));
    assert_eq!(huge.roles, ["moderator", "owner"]);
    assert_eq!(huge.status, PresenceStatus::Online);
}

/// `next_offset` counts the server's page, not the rows kept: a full page
/// of 25 with three rows left out still has a next page.
#[test]
fn next_offset_counts_the_servers_page() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_details("details-next-offset", &[]);
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let mut all: Vec<Value> = (0..22)
        .map(|i| json!({"_id": format!("m{i}"), "username": format!("m{i}"), "name": "M"}))
        .collect();
    all.push(json!({"_id": "x1", "name": "no user name"}));
    all.push(json!({"_id": "i".repeat(300), "username": "long", "name": "L"}));
    all.push(json!({"_id": "x3", "username": "u".repeat(300), "name": "L"}));
    routes.members.push(page("members", all));
    let p = members(&room, "", false, 0).unwrap();
    assert_eq!(p.rows.len(), 22);
    assert_eq!(p.next_offset, Some(25));
}

/// Refused before any request: a text over 256 characters, a detached
/// handle. The server's refusals by kind, never its sentence: a broadcast
/// room without the permission (403), a room the user may not read (404,
/// a bare failure), a rate limit with its wait.
#[test]
fn members_refusals() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_details("details-members-refusals", &[]);
    let room = open(&s.account, CAST, &RoomRec::new()).unwrap();
    assert!(matches!(
        members(&room, &"é".repeat(257), false, 0),
        Err(FfiError::InvalidArgument { reason }) if !reason.contains('é')
    ));
    assert_eq!(asked(&s.mock, MEMBERS_PATH), 0);
    routes.members.push(Reply::json(
        403,
        json!({"success": false, "error": "unauthorized secret"}),
    ));
    assert_eq!(
        members(&room, "", false, 0),
        Err(refused(Refusal::NotAllowed))
    );
    routes.members.push(Reply::json(
        404,
        json!({"success": false, "error": "The required \"roomId\" param does not match any room"}),
    ));
    assert_eq!(
        members(&room, "", false, 0),
        Err(refused(Refusal::NotAllowed))
    );
    routes
        .members
        .push(Reply::json(400, json!({"success": false})));
    assert_eq!(
        members(&room, "", false, 0),
        Err(refused(Refusal::NotAllowed))
    );
    routes.members.push(Reply::rate_limited(30_000));
    match members(&room, "", false, 0) {
        Err(FfiError::RateLimited {
            retry_after_ms: Some(ms),
        }) => assert!(ms > 20_000 && ms <= 30_000, "{ms}"),
        other => panic!("{other:?}"),
    }
    room.detach();
    assert_eq!(members(&room, "", false, 0), Err(FfiError::UnknownRoom));
    assert_eq!(asked(&s.mock, MEMBERS_PATH), 4);
}

/// The three message lists ask their endpoints as the desktop's panels and
/// answer the pages `Room.search` builds from the same answer.
#[test]
fn message_lists_are_search_pages() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_details("details-lists", &[]);
    let search = support::search::install(&s.mock);
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    routes.pinned.push(captured("pinned.json", MAIN));
    let pinned = message_list(&room, MessageListKind::Pinned, 0).unwrap();
    assert_eq!(
        last_param(&s.mock, PINNED_PATH, "roomId").as_deref(),
        Some(MAIN)
    );
    assert_eq!(
        last_param(&s.mock, PINNED_PATH, "count").as_deref(),
        Some("25")
    );
    assert_eq!(pinned.hits.len(), 1);
    let hit = &pinned.hits[0];
    assert_eq!(hit.message_id, CAPTURED_PINNED);
    assert_eq!(hit.text, "pin me");
    assert!(hit.author.is_me);
    assert_eq!(pinned.next_offset, None);
    search.push(captured("pinned.json", MAIN));
    assert_eq!(support::search::search(&room, "pin", 0).unwrap(), pinned);

    routes.starred.push(captured("starred.json", MAIN));
    let starred = message_list(&room, MessageListKind::Starred, 25).unwrap();
    assert_eq!(starred.hits[0].message_id, CAPTURED_PINNED);
    assert_eq!(
        last_param(&s.mock, STARRED_PATH, "offset").as_deref(),
        Some("25")
    );

    routes.mentioned.push(captured("mentioned.json", MAIN));
    let mentions = message_list(&room, MessageListKind::Mentions, 0).unwrap();
    let hit = &mentions.hits[0];
    assert_eq!(hit.message_id, CAPTURED_MENTION);
    assert_eq!(hit.text, "hi @alice");
    assert_eq!(hit.author.user_id, CAPTURED_BOB);
    assert!(!hit.author.is_me);

    // 30 of this room and of another: 25 kept, the next page a page on.
    let mut all = support::search::found(MAIN, "p", 30, T0);
    all.insert(
        0,
        message(OTHER, "of-another-room", T0, ("u-bob", "bob"), "x"),
    );
    routes.pinned.push(page("messages", all));
    let page = message_list(&room, MessageListKind::Pinned, 0).unwrap();
    assert_eq!(page.hits.len(), 25);
    assert_eq!(page.next_offset, Some(25));
    assert!(page.hits.iter().all(|h| h.message_id != "of-another-room"));

    routes.mentioned.push(Reply::json(
        400,
        json!({"success": false, "error": "error-not-allowed"}),
    ));
    assert_eq!(
        message_list(&room, MessageListKind::Mentions, 0),
        Err(refused(Refusal::NotAllowed))
    );
}

/// Pinned messages too heavy for one answer of 25 come in shorter pages:
/// `next_offset` leads through all of them, each once, and ends there. So it
/// does over a page none of whose messages is shown.
#[test]
fn heavy_message_lists_are_reached_to_the_end() {
    const N: usize = 40;
    if proxied() {
        return;
    }
    let (s, _routes) = setup_details("details-heavy-lists", &[]);
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let chain = format!("{}0{}", r#"{"a":"#.repeat(12), "}".repeat(12));
    let blocks: Value =
        serde_json::from_str(&format!("[{}]", vec![chain; 1_000].join(","))).unwrap();
    let all: Vec<Value> = (0..N)
        .map(|i| {
            // The first ones are of another room: asked, not shown.
            let rid = if i < 5 { OTHER } else { MAIN };
            let mut m = message(rid, &format!("p{i}"), T0 - i as i64, ("u-bob", "bob"), "x");
            m["blocks"] = blocks.clone();
            m
        })
        .collect();
    s.mock.route_fn("GET", PINNED_PATH, move |r| {
        let num = |k: &str| r.query_param(k).unwrap().parse::<usize>().unwrap();
        let from = num("offset").min(N);
        let items = &all[from..(from + num("count")).min(N)];
        Reply::json(
            200,
            json!({"messages": items, "count": items.len(), "offset": from, "total": N, "success": true}),
        )
    });
    let mut ids: Vec<String> = Vec::new();
    let mut offset = 0;
    let mut pages = 0;
    loop {
        let page = message_list(&room, MessageListKind::Pinned, offset).unwrap();
        pages += 1;
        ids.extend(page.hits.into_iter().map(|h| h.message_id));
        match page.next_offset {
            Some(next) => {
                assert!(next > offset && next - offset < 25, "{offset} to {next}");
                offset = next;
            }
            None => break,
        }
    }
    let want: Vec<String> = (5..N).map(|i| format!("p{i}")).collect();
    assert_eq!(ids, want);
    assert!(pages > 2, "{pages}");
}

/// The captured files: the request as the desktop's list makes it, the
/// row (name, type, size, this server's address, time, uploader as the
/// timeline names them, the shape); the type group and name reach the
/// server; a private group asks `groups.files`.
#[test]
fn a_page_of_files() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_details("details-files", &[]);
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    routes.channel_files.push(captured("files.json", MAIN));
    let page = files(&room, FileKind::All, "", 0).unwrap();
    let req = s.mock.wait_request(|r| r.is("GET", CHANNEL_FILES_PATH));
    assert_eq!(req.query_param("roomId").as_deref(), Some(MAIN));
    assert_eq!(req.query_param("count").as_deref(), Some("25"));
    assert_eq!(req.query_param("typeGroup"), None);
    assert_eq!(req.query_param("name"), None);
    assert_eq!(page.next_offset, None);
    let f = &page.rows[0];
    assert_eq!(f.file_id, CAPTURED_FILE);
    assert_eq!(f.name, "note.txt");
    assert_eq!(f.mime.as_deref(), Some("text/plain"));
    assert_eq!(f.size, 11);
    assert_eq!(
        f.url,
        format!("{}/file-upload/{CAPTURED_FILE}/note.txt", s.mock.url())
    );
    assert_eq!(f.uploaded_ms, Some(1_797_354_806_610));
    let by = f.uploader.as_ref().unwrap();
    assert_eq!(by.user_id, UID);
    assert!(by.is_me);
    assert_eq!(by.name, "alice");
    assert_eq!(f.shape, FileShape::Other);
    assert!(!f.encrypted);

    files(&room, FileKind::Images, " note ", 25).unwrap();
    assert_eq!(
        last_param(&s.mock, CHANNEL_FILES_PATH, "typeGroup").as_deref(),
        Some("image")
    );
    assert_eq!(
        last_param(&s.mock, CHANNEL_FILES_PATH, "name").as_deref(),
        Some("note")
    );
    assert_eq!(
        last_param(&s.mock, CHANNEL_FILES_PATH, "offset").as_deref(),
        Some("25")
    );

    let enc = open(&s.account, ENC, &RoomRec::new()).unwrap();
    files(&enc, FileKind::Other, "", 0).unwrap();
    assert_eq!(
        last_param(&s.mock, GROUP_FILES_PATH, "typeGroup").as_deref(),
        Some("application")
    );
    assert!(matches!(
        files(&room, FileKind::All, &"é".repeat(257), 0),
        Err(FfiError::InvalidArgument { .. })
    ));
    assert_eq!(asked(&s.mock, CHANNEL_FILES_PATH), 2);
}

/// A file's shape follows its type before the server's type group.
#[test]
fn a_files_shape_follows_its_type() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_details("details-file-shape", &[]);
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    routes.channel_files.push(page(
        "files",
        vec![
            json!({"_id": "f1", "name": "a.ogg", "size": 1, "type": "audio/ogg",
                    "typeGroup": "image", "path": "/file-upload/f1/a.ogg"}),
        ],
    ));
    let p = files(&room, FileKind::All, "", 0).unwrap();
    assert_eq!(p.rows[0].shape, FileShape::Audio);
}

/// Hostile files: 10,000 of them, a megabyte of name, an id longer than
/// 255 bytes, an address of another server, one longer than 8 KiB, an
/// encrypted upload. At most 25 rows; no address but this server's; the
/// encrypted one without an address.
#[test]
fn files_are_bounded() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_details("details-files-bounds", &[]);
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let file = |id: &str, name: &str, path: &str| {
        json!({"_id": id, "name": name, "size": 1, "type": "image/png", "typeGroup": "image",
               "path": path, "uploadedAt": iso(T0)})
    };
    let mut enc = file("enc", "x", "/file-upload/enc/x");
    enc["content"] = json!({"algorithm": "rc.v2.aes-sha2", "ciphertext": "Q2lwaGVy"});
    let mut all = vec![
        file(&"i".repeat(256), "x", "/file-upload/i/x"),
        file("huge", &"n".repeat(1 << 20), "/file-upload/huge/x"),
        file("elsewhere", "x", "https://evil.example.com/file-upload/x/x"),
        file(
            "long-path",
            "x",
            &format!("/file-upload/x/{}", "p".repeat(9 * 1024)),
        ),
        enc,
    ];
    all.extend((0..10_000).map(|i| file(&format!("f-{i:05}"), "f", "/file-upload/f/f")));
    routes.channel_files.push(page("files", all));
    let page = files(&room, FileKind::All, "", 0).unwrap();
    assert_eq!(page.rows.len(), 25);
    assert_eq!(page.next_offset, Some(25));
    let by = |id: &str| page.rows.iter().find(|r| r.file_id == id).unwrap();
    assert!(page.rows.iter().all(|r| r.file_id.len() <= 255));
    assert_eq!(by("huge").name.chars().count(), 300);
    assert_eq!(by("huge").shape, FileShape::Image);
    assert_eq!(by("elsewhere").url, "");
    assert_eq!(by("long-path").url, "");
    assert_eq!(by("enc").url, "");
    assert!(by("enc").encrypted);
    assert!(by("f-00000").url.starts_with(&s.mock.url()));
}

/// The captured cards: bob's (name, status, offset, no server roles, his
/// roles in the room: none), alice's own (her status text, `user` not
/// shown, no direct message), jonas's direct room; the room roles asked at
/// the same time, none in a direct message; an unknown user, an unknown
/// room and bad arguments refused.
#[test]
fn user_cards() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_details("details-cards", &[]);
    routes
        .channel_roles
        .push(captured("channels_roles.json", MAIN));
    let bob = user_card(&s.account, "bob", Some(MAIN)).unwrap();
    assert_eq!(
        last_param(&s.mock, USERS_INFO_PATH, "username").as_deref(),
        Some("bob")
    );
    assert_eq!(
        last_param(&s.mock, CHANNEL_ROLES_PATH, "roomId").as_deref(),
        Some(MAIN)
    );
    assert_eq!(bob.user_id, CAPTURED_BOB);
    assert_eq!(bob.username, "bob");
    assert_eq!(bob.name, "Bob");
    assert_eq!(bob.status, PresenceStatus::Offline);
    assert_eq!(bob.status_text, None);
    assert!(bob.roles.is_empty());
    assert_eq!(bob.room_roles, Some(Vec::new()));
    assert_eq!(bob.utc_offset_min, Some(420));
    assert_eq!(bob.bio, None);
    assert!(!bob.is_me);
    assert_eq!(bob.direct_rid, None);
    assert!(bob.can_message);
    assert!(bob.avatar_url.ends_with("/avatar/bob?size=128"));

    routes
        .users_info
        .push(captured("users_info_alice.json", ""));
    routes
        .channel_roles
        .push(captured("channels_roles.json", MAIN));
    let alice = user_card(&s.account, "alice", Some(MAIN)).unwrap();
    assert!(alice.is_me);
    assert!(!alice.can_message);
    assert_eq!(alice.status_text.as_deref(), Some("rustket test"));
    assert!(alice.roles.is_empty());
    assert_eq!(alice.room_roles, Some(vec!["owner".to_owned()]));
    assert_eq!(asked(&s.mock, CHANNEL_ROLES_PATH), 2);

    routes.users_info.push(Reply::json(
        200,
        json!({"user": {"_id": "7j72ZLvMHKiAeuv9k", "username": "jonas", "name": "Jonas Berg",
                        "roles": ["user", "bot", "admin"], "status": "away"}, "success": true}),
    ));
    let jonas = user_card(&s.account, "jonas", Some(DM_JONAS)).unwrap();
    assert_eq!(jonas.direct_rid.as_deref(), Some(DM_JONAS));
    assert_eq!(jonas.roles, ["bot", "admin"]);
    assert_eq!(jonas.room_roles, Some(Vec::new()));
    assert_eq!(jonas.status, PresenceStatus::Away);
    // A direct message has no room roles to ask.
    assert_eq!(asked(&s.mock, CHANNEL_ROLES_PATH), 2);
    // Without a room: no roles asked, none given.
    assert_eq!(user_card(&s.account, "bob", None).unwrap().room_roles, None);
    assert_eq!(asked(&s.mock, CHANNEL_ROLES_PATH), 2);

    routes.users_info.push(Reply::raw(
        400,
        "application/json",
        fixture("users_info_unknown.json", ""),
    ));
    assert_eq!(
        user_card(&s.account, "nobody", None),
        Err(refused(Refusal::UnknownUser))
    );
    // An answer about another user is no card of this one.
    assert_eq!(
        user_card(&s.account, "carol", None),
        Err(refused(Refusal::UnknownUser))
    );
    let infos = asked(&s.mock, USERS_INFO_PATH);
    assert_eq!(
        user_card(&s.account, "bob", Some("r-none")),
        Err(FfiError::UnknownRoom)
    );
    assert!(matches!(
        user_card(&s.account, "", None),
        Err(FfiError::InvalidArgument { .. })
    ));
    assert!(matches!(
        user_card(&s.account, &"u".repeat(256), None),
        Err(FfiError::InvalidArgument { .. })
    ));
    assert!(matches!(
        user_card(&s.account, "bob", Some(&"r".repeat(256))),
        Err(FfiError::InvalidArgument { .. })
    ));
    assert_eq!(asked(&s.mock, USERS_INFO_PATH), infos);

    // The room's roles failed: the card comes without them.
    routes
        .channel_roles
        .push(Reply::json(500, json!({"success": false})));
    let bob = user_card(&s.account, "bob", Some(MAIN)).unwrap();
    assert_eq!(bob.room_roles, None);
}

/// A card asked by user id (a member's row, a message's author): `users.info`
/// by `userId`, the room's roles found by the holder's id; an answer about
/// another id, or a record without a user name, is no card; bad ids are
/// refused with nothing asked.
#[test]
fn user_cards_by_id() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_details("details-cards-by-id", &[]);
    routes.channel_roles.push(Reply::json(
        200,
        json!({"roles": [
            {"u": {"_id": "someone", "username": "bob"}, "roles": ["owner"]},
            {"u": {"_id": CAPTURED_BOB, "username": "renamed"}, "roles": ["moderator"]},
        ], "success": true}),
    ));
    let bob = user_card_by_id(&s.account, CAPTURED_BOB, Some(MAIN)).unwrap();
    let req = s.mock.wait_request(|r| r.is("GET", USERS_INFO_PATH));
    assert_eq!(req.query_param("userId").as_deref(), Some(CAPTURED_BOB));
    assert_eq!(req.query_param("username"), None);
    assert_eq!(bob.user_id, CAPTURED_BOB);
    assert_eq!(bob.username, "bob");
    assert_eq!(bob.name, "Bob");
    assert_eq!(bob.room_roles, Some(vec!["moderator".to_owned()]));

    // The default answer is bob's: not the user asked about.
    assert_eq!(
        user_card_by_id(&s.account, "someone-else", None),
        Err(refused(Refusal::UnknownUser))
    );
    routes.users_info.push(Reply::json(
        200,
        json!({"user": {"_id": "nameless", "name": "N"}, "success": true}),
    ));
    assert_eq!(
        user_card_by_id(&s.account, "nameless", None),
        Err(refused(Refusal::UnknownUser))
    );
    let infos = asked(&s.mock, USERS_INFO_PATH);
    for bad in [String::new(), "i".repeat(256)] {
        assert!(matches!(
            user_card_by_id(&s.account, &bad, None),
            Err(FfiError::InvalidArgument { .. })
        ));
    }
    assert_eq!(asked(&s.mock, USERS_INFO_PATH), infos);
}

/// A card asked by a user name in another case than the server's: the room's
/// roles are those of the user the server answered.
#[test]
fn a_card_by_a_name_in_another_case() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_details("details-card-case", &[]);
    routes.channel_roles.push(Reply::json(
        200,
        json!({"roles": [{"u": {"_id": CAPTURED_BOB, "username": "bob"}, "roles": ["owner"]}],
               "success": true}),
    ));
    let bob = user_card(&s.account, "BOB", Some(MAIN)).unwrap();
    assert_eq!(bob.username, "bob");
    assert_eq!(bob.room_roles, Some(vec!["owner".to_owned()]));
}

/// A user record the server refuses ends the card at once: the room's
/// roles, asked at the same time, are not waited for.
#[test]
fn a_failed_record_does_not_wait_for_the_roles() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_details("details-card-fails", &[]);
    let gate = Gate::new();
    routes
        .channel_roles
        .push(Reply::json(200, json!({"roles": [], "success": true})).held(&gate));
    routes.users_info.push(Reply::raw(
        400,
        "application/json",
        fixture("users_info_unknown.json", ""),
    ));
    assert_eq!(
        user_card(&s.account, "nobody", Some(MAIN)),
        Err(refused(Refusal::UnknownUser))
    );
    gate.open();
}

/// A hostile card: a megabyte of bio and of status text, 10,000 roles,
/// roles longer than 255 bytes; a room roles answer of 10,000 holders.
#[test]
fn cards_are_bounded() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_details("details-cards-bounds", &[]);
    let mut roles: Vec<Value> = vec![json!("r".repeat(256)), json!("")];
    roles.extend((0..10_000).map(|i| json!(format!("role-{i}"))));
    routes.users_info.push(Reply::json(
        200,
        json!({"user": {"_id": CAPTURED_BOB, "username": "bob", "name": "n".repeat(1 << 20),
                        "bio": format!("line\n\n\n{}", "b ".repeat(512 * 1024)),
                        "statusText": format!("busy\u{200F}\n{}", "s".repeat(1 << 20)),
                        "roles": roles, "utcOffset": 5.5}, "success": true}),
    ));
    let mut holders: Vec<Value> = (0..10_000)
        .map(|i| json!({"u": {"_id": format!("u{i}"), "username": format!("u{i}")}, "roles": ["owner"]}))
        .collect();
    let mut bob_roles: Vec<Value> = vec![json!("moderator")];
    bob_roles.extend((0..100).map(|i| json!(format!("x{i}"))));
    holders.push(json!({"u": {"_id": CAPTURED_BOB, "username": "bob"}, "roles": bob_roles}));
    routes
        .channel_roles
        .push(Reply::json(200, json!({"roles": holders, "success": true})));
    let card = user_card(&s.account, "bob", Some(MAIN)).unwrap();
    assert_eq!(card.name.chars().count(), 300);
    let bio = card.bio.unwrap();
    assert!(bio.starts_with("line\n\nb b"));
    assert_eq!(bio.chars().count(), 1000);
    let status = card.status_text.unwrap();
    assert!(status.starts_with("busy\u{200F} s") && !status.contains('\n'));
    assert_eq!(status.chars().count(), 300);
    assert_eq!(card.roles.len(), 32);
    assert_eq!(card.roles[0], "role-0");
    let room_roles = card.room_roles.unwrap();
    assert_eq!(room_roles.len(), 32);
    assert_eq!(room_roles[0], "moderator");
    assert_eq!(card.utc_offset_min, Some(330));
}

/// A cancelled call (Kotlin) stops its request: the call ends, the client
/// closes the request that never answers. Each of the four reads.
#[test]
fn cancelled_reads_stop_their_requests() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_details("details-cancel", &[]);
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    routes.members.push(Reply::hang());
    routes.pinned.push(Reply::hang());
    routes.channel_files.push(Reply::hang());
    routes.users_info.push(Reply::hang());
    type Read =
        Box<dyn FnOnce() -> std::pin::Pin<Box<dyn std::future::Future<Output = ()>>> + Send>;
    let reads: Vec<(&str, Read)> = vec![
        (MEMBERS_PATH, {
            let r = room.clone();
            Box::new(move || {
                Box::pin(async move {
                    let q = rustket_ffi::MembersQuery {
                        text: String::new(),
                        online_only: false,
                        offset: 0,
                    };
                    let _ = r.members(q).await;
                    panic!("the members call ended");
                })
            })
        }),
        (PINNED_PATH, {
            let r = room.clone();
            Box::new(move || {
                Box::pin(async move {
                    let _ = r.message_list(MessageListKind::Pinned, 0).await;
                    panic!("the list call ended");
                })
            })
        }),
        (CHANNEL_FILES_PATH, {
            let r = room.clone();
            Box::new(move || {
                Box::pin(async move {
                    let q = rustket_ffi::FilesQuery {
                        kind: FileKind::All,
                        text: String::new(),
                        offset: 0,
                    };
                    let _ = r.files(q).await;
                    panic!("the files call ended");
                })
            })
        }),
        (USERS_INFO_PATH, {
            let a = s.account.clone();
            Box::new(move || {
                Box::pin(async move {
                    let _ = a
                        .user_card(
                            UserRef::Username {
                                username: "bob".into(),
                            },
                            None,
                        )
                        .await;
                    panic!("the card call ended");
                })
            })
        }),
    ];
    for (i, (path, read)) in reads.into_iter().enumerate() {
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let thread = std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async move {
                    tokio::select! {
                        () = read() => {}
                        _ = stop_rx => {}
                    }
                });
        });
        s.mock.wait_request(|r| r.is("GET", path));
        assert_eq!(s.mock.abandoned(), i);
        stop_tx.send(()).unwrap();
        join_within(thread);
        wait_until("the request closed", || s.mock.abandoned() == i + 1);
    }
    routes.members.push(captured("members.json", MAIN));
    assert_eq!(members(&room, "", false, 0).unwrap().rows.len(), 2);
}

/// A sign-out answers a read in flight at once (`NotSignedIn`).
#[test]
fn a_sign_out_ends_the_reads() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_details("details-signout", &[]);
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    routes.members.push(Reply::hang());
    routes.users_info.push(Reply::hang());
    let (tx, rx) = std::sync::mpsc::channel();
    let r = room.clone();
    let tx2 = tx.clone();
    std::thread::spawn(move || {
        let _ = tx.send(members(&r, "", false, 0).map(|_| ()));
    });
    let a = s.account.clone();
    std::thread::spawn(move || {
        let _ = tx2.send(user_card(&a, "bob", None).map(|_| ()));
    });
    s.mock.wait_request(|r| r.is("GET", MEMBERS_PATH));
    s.mock.wait_request(|r| r.is("GET", USERS_INFO_PATH));
    let a = s.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    assert_eq!(rx.recv_timeout(WAIT), Ok(Err(FfiError::NotSignedIn)));
    assert_eq!(rx.recv_timeout(WAIT), Ok(Err(FfiError::NotSignedIn)));
    assert!(matches!(
        details(&room),
        Err(FfiError::NotSignedIn | FfiError::UnknownRoom) | Ok(_)
    ));
    assert_eq!(
        user_card(&s.account, "bob", None),
        Err(FfiError::NotSignedIn)
    );
}

/// Filter texts, names, bios and status texts reach no log line, no error
/// text and no `Debug` output of the records that carry them.
#[test]
fn texts_are_not_logged() {
    if proxied() {
        return;
    }
    let logs = logs();
    let (s, routes) = setup_with_secret_room("details-logs");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let d = details(&room).unwrap();
    assert!(d.description.as_deref().unwrap().contains("secret"));
    assert!(!format!("{d:?}").contains("secret"));
    routes.members.push(page(
        "members",
        vec![json!({"_id": "m1", "username": "m1", "name": "secret-name-3"})],
    ));
    members(&room, "secret-filter-1", false, 0).unwrap();
    routes.members.push(Reply::json(
        400,
        json!({"success": false, "error": "no secret-filter-1"}),
    ));
    let e = members(&room, "secret-filter-1", false, 0).unwrap_err();
    assert!(!format!("{e:?} {e}").contains("secret"));
    routes.users_info.push(Reply::json(
        200,
        json!({"user": {"_id": CAPTURED_BOB, "username": "bob", "bio": "secret-bio-4",
                        "statusText": "secret-status-5"}, "success": true}),
    ));
    let card = user_card(&s.account, "bob", None).unwrap();
    assert_eq!(card.bio.as_deref(), Some("secret-bio-4"));
    assert!(!format!("{card:?}").contains("secret"));
    routes.users_info.push(Reply::json(
        400,
        json!({"success": false, "error": "secret-user not found"}),
    ));
    let e = user_card(&s.account, "bob", None).unwrap_err();
    assert!(!format!("{e:?} {e}").contains("secret"));
    let lines = logs.flushed_since_start();
    let leaked: Vec<&String> = lines.iter().filter(|l| l.contains("secret")).collect();
    assert!(leaked.is_empty(), "{leaked:?}");
}

/// [`setup_details`] with a secret in [`MAIN`]'s description.
fn setup_with_secret_room(name: &str) -> (Setup, DetailsRoutes) {
    let s = setup_with(name, |mock| {
        permissions(mock, &[]);
        let mut all = rooms();
        for r in &mut all {
            if r["_id"] == MAIN {
                r["description"] = json!("a secret-description-2");
            }
        }
        serve_rooms(mock, subscriptions(), all);
    });
    let routes = DetailsRoutes::install(&s.mock);
    (s, routes)
}
