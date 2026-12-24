//! Finding people and rooms (the find slice): `Account.find` (the quick
//! switcher), `Account.directory`, `Account.check_room_name` and
//! `AccountSnapshot.abilities`, against the mock server of
//! `support/mock_rc.rs` with the rooms of `support/rooms.rs` and the extra
//! rooms and routes of `support/find.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use rustket_ffi::{
    Abilities, Account, DirectoryKind, DirectoryRowKind, DirectorySort, FfiError, FindResults,
    JoinOffer, NameCheck, NewRoom, PresenceStatus, Refusal, Room, RoomKind, RoomTarget,
    SendAvailability,
};
use serde_json::{Value, json};
use support::account::*;
use support::find::*;
use support::mock_rc::{Gate, MockRc, Reply, WAIT};
use support::proxied;
use support::rooms::*;

/// A window in which something must not happen (never decides a wait).
const QUIET_WINDOW: Duration = Duration::from_millis(300);

fn refused(refusal: Refusal) -> FfiError {
    FfiError::Refused { refusal }
}

/// A signed-in account with the extra rooms and the find routes; the
/// permissions of `support::find::permissions` but `except`.
fn setup_find(name: &str, except: &'static [&'static str]) -> (Setup, FindRoutes) {
    let s = setup_with(name, move |mock| {
        permissions(mock, except);
        let (subs, all) = extra_rooms();
        serve_rooms(mock, subs, all);
    });
    let routes = install(&s.mock);
    (s, routes)
}

fn spotlights(mock: &MockRc) -> Vec<String> {
    mock.requests_to("GET", "/api/v1/spotlight")
        .iter()
        .map(|r| r.query_param("query").unwrap_or_default())
        .collect()
}

fn rids(r: &FindResults) -> Vec<&str> {
    r.rooms.iter().map(|r| r.rid.as_str()).collect()
}

fn usernames(r: &FindResults) -> Vec<&str> {
    r.people.iter().map(|p| p.user.username.as_str()).collect()
}

/// The people of the captured `spotlight` answer (bob, jonas and a test
/// user), the signed-in user herself, and `rooms`.
fn spotlight_with(rooms: Value) -> Reply {
    let mut v: Value = serde_json::from_str(&fixture("spotlight_people.json")).unwrap();
    v["users"].as_array_mut().unwrap().insert(
        0,
        json!({"_id": support::mock_rc::UID, "username": "alice", "name": "Alice"}),
    );
    v["rooms"] = rooms;
    Reply::json(200, v)
}

/// An empty text answers the user's own rooms without asking the server:
/// unread first, hidden and archived ones too (marked), never the service
/// room.
#[test]
fn an_empty_text_lists_the_own_rooms() {
    if proxied() {
        return;
    }
    let (s, _routes) = setup_find("find-empty", &[]);
    let r = find(&s.account, "  ").unwrap();
    assert!(r.complete);
    assert!(r.people.is_empty());
    assert_eq!(r.retry_after_ms, None);
    let ids = rids(&r);
    assert_eq!(&ids[..2], [MAIN, OTHER], "unread first: {ids:?}");
    for rid in [QUIET, ENC, HIDDEN, ARCHIVED, DM_JONAS] {
        assert!(ids.contains(&rid), "{rid} missing: {ids:?}");
    }
    assert!(!ids.contains(&SERVICE), "{ids:?}");
    let row = |rid: &str| r.rooms.iter().find(|x| x.rid == rid).unwrap();
    assert!(row(HIDDEN).hidden && !row(HIDDEN).archived && row(HIDDEN).joined);
    assert!(row(ARCHIVED).archived && !row(ARCHIVED).hidden);
    assert!(!row(MAIN).hidden && !row(MAIN).archived && row(MAIN).joined);
    let dm = row(DM_JONAS);
    assert_eq!(dm.kind, RoomKind::Direct);
    assert_eq!(dm.name, "jonas");
    assert!(dm.hidden);
    assert!(dm.avatar_url.contains("/avatar/jonas"), "{}", dm.avatar_url);
    assert_eq!(row(MAIN).kind, RoomKind::Channel);
    assert_eq!(row(ENC).kind, RoomKind::Private);
    assert!(
        spotlights(&s.mock).is_empty(),
        "an empty text asked the server"
    );
}

/// The user's matching rooms come first in the quick switcher's order, then
/// the rooms of the server's search the user has not joined; people follow
/// the server's order, without the user and without a person whose direct
/// room is among the rooms.
#[test]
fn the_server_rows_are_merged() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_find("find-merge", &[]);
    routes.spotlight.push(spotlight_with(json!([
        // Joined and among the rows: not added again.
        {"_id": HIDDEN, "t": "c", "name": "hidden-b"},
        {"_id": "r-new-b", "t": "c", "name": "new-b", "fname": "New B"},
        {"_id": "r-team-b", "t": "p", "name": "team-b", "teamMain": true},
        // A direct room is never a found room.
        {"_id": "r-other-dm", "t": "d", "name": "b"},
    ])));
    let r = find(&s.account, " b ").unwrap();
    assert_eq!(spotlights(&s.mock), ["b"]);
    assert!(r.complete);
    // "Jonas Berg" (594), "hidden-b" (593), "archive-b" (592): by score.
    assert_eq!(
        rids(&r),
        [DM_JONAS, HIDDEN, ARCHIVED, "r-new-b", "r-team-b"]
    );
    let new = &r.rooms[3];
    assert!(!new.joined && !new.hidden && !new.archived);
    assert_eq!((new.title.as_str(), new.name.as_str()), ("New B", "new-b"));
    assert_eq!(new.kind, RoomKind::Channel);
    assert!(
        new.avatar_url.contains("/avatar/room/r-new-b"),
        "{}",
        new.avatar_url
    );
    assert_eq!(r.rooms[4].kind, RoomKind::Team { private: true });
    // jonas has his (hidden) direct room among the rooms; alice is the user.
    assert_eq!(usernames(&r), ["bob", "sb-1794757141761-e69i"]);
    let bob = &r.people[0];
    assert_eq!(bob.direct_rid, None);
    assert_eq!(bob.user.user_id, "SLiu9igvh94B9T9Xu");
    assert_eq!(bob.user.name.as_deref(), Some("Bob"));
    assert_eq!(bob.user.status, Some(PresenceStatus::Offline));
    assert!(
        bob.user.avatar_url.contains("/avatar/bob"),
        "{}",
        bob.user.avatar_url
    );
}

/// A person the server finds whose hidden direct room does not match the
/// text carries that room: opening it shows the room again.
#[test]
fn a_person_with_a_hidden_direct_room_carries_it() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_find("find-dm", &[]);
    routes
        .spotlight
        .push(fixture_reply("spotlight_people.json"));
    let r = find(&s.account, "zz").unwrap();
    assert!(r.rooms.is_empty(), "{:?}", rids(&r));
    let jonas = r
        .people
        .iter()
        .find(|p| p.user.username == "jonas")
        .unwrap();
    assert_eq!(jonas.direct_rid.as_deref(), Some(DM_JONAS));
    assert_eq!(jonas.user.name.as_deref(), Some("Jonas Berg"));
    let bob = r.people.iter().find(|p| p.user.username == "bob").unwrap();
    assert_eq!(bob.direct_rid, None);
    // The rooms of the captured answer: none joined.
    routes.spotlight.push(fixture_reply("spotlight_rooms.json"));
    let r = find(&s.account, "#zz").unwrap();
    assert!(r.people.is_empty());
    assert_eq!(r.rooms.len(), 3);
    assert!(
        r.rooms
            .iter()
            .all(|x| !x.joined && x.kind == RoomKind::Channel)
    );
    assert_eq!(r.rooms[1].title, "design");
}

/// Without the server's part the answer holds the user's rooms, with
/// `complete` false; a rate limit says how long to wait.
#[test]
fn a_failed_search_keeps_the_own_rooms() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_find("find-failed", &[]);
    routes.spotlight.push(Reply::json(
        500,
        json!({"success": false, "error": "spotlight broke on b"}),
    ));
    let r = find(&s.account, "b").unwrap();
    assert!(!r.complete);
    assert_eq!(rids(&r), [DM_JONAS, HIDDEN, ARCHIVED]);
    assert!(r.people.is_empty());
    assert_eq!(r.retry_after_ms, None);

    routes.spotlight.push(Reply::rate_limited(30_000));
    let r = find(&s.account, "b").unwrap();
    assert!(!r.complete);
    assert_eq!(rids(&r), [DM_JONAS, HIDDEN, ARCHIVED]);
    let wait = r.retry_after_ms.expect("no wait");
    assert!(wait > 0 && wait <= 30_000, "{wait}");

    // The server is unreachable: the same.
    s.mock.refuse(true);
    let r = find(&s.account, "b").unwrap();
    assert!(!r.complete);
    assert_eq!(rids(&r), [DM_JONAS, HIDDEN, ARCHIVED]);
}

/// One search is on the server at a time: a call made meanwhile waits, a
/// newer one replaces it (`Cancelled`), and only the newest goes out once
/// the first ended.
#[test]
fn a_newer_find_replaces_a_waiting_one() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_find("find-replace", &[]);
    let gate = Gate::new();
    routes
        .spotlight
        .push(Reply::json(200, json!({"users": [], "rooms": [], "success": true})).held(&gate));
    let a = s.account.clone();
    let first = std::thread::spawn(move || find(&a, "a"));
    s.mock.wait_request(|r| {
        r.is("GET", "/api/v1/spotlight") && r.query_param("query").as_deref() == Some("a")
    });
    // "b" and "c" reach the actor in this order: "c" replaces "b".
    let (b_tx, b_rx) = std::sync::mpsc::channel();
    let a = s.account.clone();
    let last = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let b = async {
                    let r = a.find("b".into()).await;
                    b_tx.send(r).unwrap();
                };
                let ((), c) = tokio::join!(b, a.find("c".into()));
                c
            })
    });
    let b = b_rx
        .recv_timeout(WAIT)
        .expect("the replaced find did not end");
    assert_eq!(b, Err(FfiError::Cancelled));
    assert_eq!(spotlights(&s.mock), ["a"], "a second search went out");
    gate.open();
    let a = join_within(first).unwrap();
    assert!(a.complete);
    let c = join_within(last).unwrap();
    assert!(c.complete);
    assert_eq!(spotlights(&s.mock), ["a", "c"]);
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(spotlights(&s.mock), ["a", "c"]);
}

/// A caller that stops waiting (Kotlin) stops its search: the next one goes
/// out at once instead of waiting behind a request nobody reads.
#[test]
fn a_cancelled_find_frees_the_search() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_find("find-cancel", &[]);
    routes.spotlight.push(Reply::hang());
    let stop = find_until_dropped(&s.account, "a");
    s.mock.wait_request(|r| r.is("GET", "/api/v1/spotlight"));
    stop();
    let r = find(&s.account, "c").unwrap();
    assert!(r.complete);
    assert_eq!(spotlights(&s.mock), ["a", "c"]);
}

/// Starts `find(text)` on a thread of its own; the returned function drops
/// the call (a Kotlin cancellation) and waits until it is gone.
fn find_until_dropped(account: &Arc<Account>, text: &str) -> impl FnOnce() {
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let (a, text) = (account.clone(), text.to_owned());
    let thread = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async move {
                tokio::select! {
                    r = a.find(text) => panic!("the find ended: {r:?}"),
                    _ = stop_rx => {}
                }
            });
    });
    move || {
        stop_tx.send(()).unwrap();
        join_within(thread);
    }
}

/// The refusals before anything is read or asked.
#[test]
fn find_refusals() {
    if proxied() {
        return;
    }
    let (s, _routes) = setup_find("find-refusals", &[]);
    let long = "é".repeat(257);
    assert!(matches!(
        find(&s.account, &long),
        Err(FfiError::InvalidArgument { reason }) if !reason.contains('é')
    ));
    assert!(matches!(
        directory(&s.account, dir_query(DirectoryKind::Channels, &long)),
        Err(FfiError::InvalidArgument { .. })
    ));
    assert!(matches!(
        check_name(&s.account, &long),
        Err(FfiError::InvalidArgument { .. })
    ));
    // A sort the kind does not take.
    let mut q = dir_query(DirectoryKind::People, "");
    q.sort = DirectorySort::Members;
    assert!(matches!(
        directory(&s.account, q),
        Err(FfiError::InvalidArgument { .. })
    ));
    let mut q = dir_query(DirectoryKind::Channels, "");
    q.sort = DirectorySort::Username;
    assert!(matches!(
        directory(&s.account, q),
        Err(FfiError::InvalidArgument { .. })
    ));
    assert!(spotlights(&s.mock).is_empty());
    assert!(s.mock.requests_to("GET", "/api/v1/directory").is_empty());
    assert!(
        s.mock
            .requests_to("GET", "/api/v1/rooms.nameExists")
            .is_empty()
    );

    // Signed out: nothing to search, and no abilities.
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "find-signed-out");
    assert_eq!(account.state().abilities, Abilities::default());
    assert_eq!(find(&account, "b"), Err(FfiError::NotSignedIn));
    assert_eq!(
        directory(&account, dir_query(DirectoryKind::Teams, "")),
        Err(FfiError::NotSignedIn)
    );
    assert_eq!(check_name(&account, "fine"), Err(FfiError::NotSignedIn));
}

/// A cleartext server the host no longer allows gets no search, no
/// directory page and no name check, also while its session runs. The
/// server is the mock under `0.0.0.0`, which is not loopback by the
/// facade's rule and reaches the mock on Linux and macOS
/// (`tests/cleartext.rs`).
#[cfg(unix)]
#[test]
fn reads_check_cleartext() {
    if proxied()
        || std::env::vars().any(|(k, v)| k.to_lowercase().ends_with("_proxy") && !v.is_empty())
    {
        return;
    }
    let mock = MockRc::start();
    permissions(&mock, &[]);
    let routes = install(&mock);
    let rk = start(&support::dirs("find-cleartext"));
    rk.set_allow_cleartext(true);
    let elsewhere = format!("http://0.0.0.0:{}", mock.port());
    let account = rk.add_server(probe(&rk, elsewhere).unwrap()).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    assert!(find(&account, "b").unwrap().complete);

    rk.set_allow_cleartext(false);
    let refused = |e: &FfiError| matches!(e, FfiError::CleartextNotAllowed { .. });
    assert!(refused(&find(&account, "b").unwrap_err()));
    assert!(refused(
        &directory(&account, dir_query(DirectoryKind::Teams, "")).unwrap_err()
    ));
    assert!(refused(&check_name(&account, "fine").unwrap_err()));
    assert_eq!(spotlights(&mock), ["b"]);
    assert!(mock.requests_to("GET", "/api/v1/directory").is_empty());
    assert!(
        mock.requests_to("GET", "/api/v1/rooms.nameExists")
            .is_empty()
    );
    drop(routes);
}

/// One page per kind, with the query the server takes; `joined` against
/// the account's rooms; Rustket's service room left out.
#[test]
fn the_directory_lists_each_kind() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_find("find-directory", &[]);
    let page = directory(&s.account, dir_query(DirectoryKind::Channels, " de ")).unwrap();
    let req = s.mock.wait_request(|r| r.is("GET", "/api/v1/directory"));
    assert_eq!(req.query_param("type").as_deref(), Some("channels"));
    assert_eq!(req.query_param("text").as_deref(), Some("de"));
    assert_eq!(req.query_param("sort").as_deref(), Some(r#"{"name":1}"#));
    assert_eq!(req.query_param("count").as_deref(), Some("25"));
    assert_eq!(req.query_param("offset").as_deref(), Some("0"));
    assert_eq!((page.offset, page.total), (0, 98));
    assert_eq!(page.rows.len(), 3);
    assert_eq!(page.next_offset, Some(3));
    let design = &page.rows[1];
    assert_eq!(design.title, "design");
    assert_eq!(design.name, "design");
    assert_eq!(design.kind, DirectoryRowKind::Channel { private: false });
    assert_eq!(design.users_count, Some(6));
    assert!(design.created_ms.is_some());
    assert!(!design.joined);
    assert_eq!(design.username, None);

    routes.directory.push(Reply::json(
        200,
        json!({"result": [
            {"_id": MAIN, "name": "main", "t": "c", "usersCount": 2},
            {"_id": SERVICE, "name": "rustket-sync-b", "t": "p", "usersCount": 1},
            {"_id": "r-x", "name": "x", "fname": "Ex", "t": "p", "topic": "  "},
        ], "count": 3, "offset": 25, "total": 28, "success": true}),
    ));
    let mut q = dir_query(DirectoryKind::Channels, "");
    q.offset = 25;
    q.sort = DirectorySort::Created;
    q.ascending = false;
    let page = directory(&s.account, q).unwrap();
    let req = s
        .mock
        .requests_to("GET", "/api/v1/directory")
        .pop()
        .unwrap();
    assert_eq!(req.query_param("offset").as_deref(), Some("25"));
    assert_eq!(req.query_param("text"), None);
    assert_eq!(
        req.query_param("sort").as_deref(),
        Some(r#"{"createdAt":-1}"#)
    );
    assert_eq!(page.offset, 25);
    // The last page: the server sent 3 of 28 from 25.
    assert_eq!(page.next_offset, None);
    let ids: Vec<&str> = page.rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, [MAIN, "r-x"]);
    assert!(page.rows[0].joined);
    assert!(!page.rows[1].joined);
    assert_eq!(page.rows[1].title, "Ex");
    assert_eq!(page.rows[1].topic, None);
    assert_eq!(
        page.rows[1].kind,
        DirectoryRowKind::Channel { private: true }
    );

    let mut q = dir_query(DirectoryKind::People, "b");
    q.sort = DirectorySort::Username;
    let page = directory(&s.account, q).unwrap();
    let req = s
        .mock
        .requests_to("GET", "/api/v1/directory")
        .pop()
        .unwrap();
    assert_eq!(req.query_param("type").as_deref(), Some("users"));
    assert_eq!(
        req.query_param("sort").as_deref(),
        Some(r#"{"username":1}"#)
    );
    let names: Vec<_> = page
        .rows
        .iter()
        .map(|r| (r.username.as_deref().unwrap(), r.joined))
        .collect();
    assert_eq!(
        names,
        [
            ("bob", false),
            ("jonas", true),
            ("sb-1794757141761-e69i", false)
        ]
    );
    let jonas = &page.rows[1];
    assert_eq!(jonas.kind, DirectoryRowKind::User);
    assert_eq!(jonas.title, "Jonas Berg");
    assert!(
        jonas.avatar_url.contains("/avatar/jonas"),
        "{}",
        jonas.avatar_url
    );

    let page = directory(&s.account, dir_query(DirectoryKind::Teams, "")).unwrap();
    let req = s
        .mock
        .requests_to("GET", "/api/v1/directory")
        .pop()
        .unwrap();
    assert_eq!(req.query_param("type").as_deref(), Some("teams"));
    let team = &page.rows[0];
    assert_eq!(team.kind, DirectoryRowKind::Team { private: true });
    assert_eq!(team.topic.as_deref(), Some("Team topic"));
    assert_eq!(team.rooms_count, Some(0));
}

/// Without its permission a kind is refused before any request; teams need
/// none.
#[test]
fn the_directory_needs_its_ability() {
    if proxied() {
        return;
    }
    let (s, _routes) = setup_find("find-ability", &["view-c-room", "view-d-room"]);
    let abilities = s.account.state().abilities;
    assert!(!abilities.directory_rooms && !abilities.directory_people);
    assert!(abilities.create_channel && abilities.create_private && abilities.create_direct);
    assert_eq!(
        directory(&s.account, dir_query(DirectoryKind::Channels, "")),
        Err(refused(Refusal::NotAllowed))
    );
    assert_eq!(
        directory(&s.account, dir_query(DirectoryKind::People, "")),
        Err(refused(Refusal::NotAllowed))
    );
    assert!(s.mock.requests_to("GET", "/api/v1/directory").is_empty());
    assert!(directory(&s.account, dir_query(DirectoryKind::Teams, "")).is_ok());
    assert_eq!(s.mock.requests_to("GET", "/api/v1/directory").len(), 1);
}

/// A page holds at most 25 rows; a row with a long id is left out, a long
/// topic is one bounded line, an e-mail never crosses, and the server's
/// refusal carries none of its text.
#[test]
fn directory_rows_are_bounded() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_find("find-bounds", &[]);
    let many: Vec<Value> = (0..40)
        .map(|i| json!({"_id": format!("d-{i}"), "name": format!("room-{i}"), "t": "c"}))
        .collect();
    routes.directory.push(Reply::json(
        200,
        json!({"result": many, "count": 40, "offset": 0, "total": 100, "success": true}),
    ));
    let page = directory(&s.account, dir_query(DirectoryKind::Channels, "")).unwrap();
    assert_eq!(page.rows.len(), 25);
    assert_eq!(page.total, 100);

    routes.directory.push(Reply::json(
        200,
        json!({"result": [
            {"_id": "x".repeat(300), "name": "long-id", "t": "c"},
            {"_id": "u-topic", "name": "topic", "t": "c",
             "topic": format!("line\n{}", "t".repeat(1 << 20))},
            {"_id": "u-mail", "username": "mailer", "name": "Mailer",
             "emails": [{"address": "secret@example.com", "verified": true}]},
        ], "count": 3, "offset": 0, "total": 3, "success": true}),
    ));
    let page = directory(&s.account, dir_query(DirectoryKind::People, "")).unwrap();
    let ids: Vec<&str> = page.rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["u-topic", "u-mail"]);
    let topic = page.rows[0].topic.as_deref().unwrap_or_default();
    assert!(topic.chars().count() <= 1000, "{}", topic.len());
    assert!(!topic.contains('\n'));
    assert!(!format!("{page:?}").contains("example.com"));

    routes.directory.push(Reply::json(
        400,
        json!({"success": false, "error": "Please verify the parameters [secret-text]"}),
    ));
    let e = directory(
        &s.account,
        dir_query(DirectoryKind::Channels, "secret-text"),
    )
    .unwrap_err();
    assert!(!format!("{e:?}").contains("secret-text"), "{e:?}");
    assert!(matches!(e, FfiError::Refused { .. }), "{e:?}");

    routes.directory.push(Reply::rate_limited(10_000));
    assert!(matches!(
        directory(&s.account, dir_query(DirectoryKind::Channels, "")),
        Err(FfiError::RateLimited {
            retry_after_ms: Some(_)
        })
    ));
}

/// The name rule first, then the server: each answer, and a request only
/// for a name the rule passes.
#[test]
fn room_names_are_checked() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_find("find-names", &[]);
    assert_eq!(check_name(&s.account, "   "), Ok(NameCheck::Empty));
    assert_eq!(check_name(&s.account, "bad name!"), Ok(NameCheck::Invalid));
    assert!(
        s.mock
            .requests_to("GET", "/api/v1/rooms.nameExists")
            .is_empty()
    );
    assert_eq!(check_name(&s.account, " fine-name "), Ok(NameCheck::Ok));
    let req = s
        .mock
        .wait_request(|r| r.is("GET", "/api/v1/rooms.nameExists"));
    assert_eq!(req.query_param("roomName").as_deref(), Some("fine-name"));
    routes
        .name_exists
        .push(fixture_reply("name_exists_true.json"));
    assert_eq!(check_name(&s.account, "general"), Ok(NameCheck::Taken));
    // The server's refusal repeats the name: none of it crosses.
    routes.name_exists.push(Reply::json(
        400,
        json!({"success": false, "error": "error-x [the-name]", "errorType": "error-x"}),
    ));
    let e = check_name(&s.account, "the-name").unwrap_err();
    assert_eq!(e, refused(Refusal::Other));
    assert_eq!(
        s.mock.requests_to("GET", "/api/v1/rooms.nameExists").len(),
        3
    );
}

/// The abilities follow the server's permissions as they change.
#[test]
fn abilities_follow_the_permissions() {
    if proxied() {
        return;
    }
    let (s, _routes) = setup_find("find-abilities", &[]);
    let all = Abilities {
        create_channel: true,
        create_private: true,
        create_direct: true,
        directory_rooms: true,
        directory_people: true,
        create_encrypted: false,
        create_encrypted_default: false,
        create_encrypted_forced: false,
    };
    assert_eq!(s.account.state().abilities, all);
    permission_changed(&s.mock, "create-c", &["admin"]);
    s.rec.wait_state("create-c taken away", |x| {
        x.abilities
            == Abilities {
                create_channel: false,
                ..all
            }
    });
    permission_changed(&s.mock, "view-outside-room", &["admin"]);
    s.rec.wait_state("view-outside-room taken away", |x| {
        x.abilities
            == Abilities {
                create_channel: false,
                directory_people: false,
                ..all
            }
    });
    permission_changed(&s.mock, "create-c", &["user"]);
    permission_changed(&s.mock, "view-outside-room", &["user"]);
    s.rec.wait_state("both given back", |x| x.abilities == all);
}

/// The search text, the names and the topics reach no log line.
#[test]
fn search_texts_are_not_logged() {
    if proxied() {
        return;
    }
    let logs = logs();
    let (s, routes) = setup_find("find-logs", &[]);
    routes.spotlight.push(Reply::json(
        500,
        json!({"success": false, "error": "no secret-query-7"}),
    ));
    let _ = find(&s.account, "secret-query-7");
    let _ = directory(
        &s.account,
        dir_query(DirectoryKind::Channels, "secret-query-7"),
    );
    let _ = check_name(&s.account, "secret-query-7");
    let lines = logs.flushed_since_start();
    assert!(
        !lines.iter().any(|l| l.contains("secret-query")),
        "{:?}",
        lines
            .iter()
            .filter(|l| l.contains("secret-query"))
            .collect::<Vec<_>>()
    );
}

/// Several accounts' searches do not share the one-search rule.
#[test]
fn each_account_searches_on_its_own() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_find("find-own", &[]);
    routes.spotlight.push(Reply::hang());
    let stop = find_until_dropped(&s.account, "a");
    s.mock.wait_request(|r| r.is("GET", "/api/v1/spotlight"));
    let (t, _routes2) = setup_find("find-own-2", &[]);
    assert!(find(&t.account, "b").unwrap().complete);
    stop();
}

// --- the writes: open_target, create_room, join --------------------------------

/// [`setup_find`] with the write routes, once the first load is in (the
/// abilities are known).
fn setup_writes(
    name: &str,
    except: &'static [&'static str],
) -> (Setup, FindRoutes, Arc<WriteRoutes>) {
    let (s, routes) = setup_find(name, except);
    let w = install_writes(&s.mock);
    s.rec.wait_list("the first load", |l| l.loaded);
    (s, routes, w)
}

fn error_of(r: Result<Arc<Room>, FfiError>) -> FfiError {
    match r {
        Ok(room) => panic!("opened {}", room.rid()),
        Err(e) => e,
    }
}

fn count(mock: &MockRc, method: &str, path: &str) -> usize {
    mock.requests_to(method, path).len()
}

fn infos_of(mock: &MockRc, rid: &str) -> usize {
    mock.requests_to("GET", "/api/v1/rooms.info")
        .iter()
        .filter(|r| r.query_param("roomId").as_deref() == Some(rid))
        .count()
}

fn by_rid(rid: &str) -> RoomTarget {
    RoomTarget::Room { rid: rid.into() }
}

/// A room the account has opens at once, by id or by name, without a
/// request; it is no preview.
#[test]
fn a_known_room_opens_at_once() {
    if proxied() {
        return;
    }
    let (s, _routes, _w) = setup_writes("open-known", &[]);
    let obs = RoomRec::new();
    let room = open_target(&s.account, by_rid(MAIN), &obs).unwrap();
    assert_eq!(room.rid(), MAIN);
    let header = room.snapshot().header;
    assert_eq!(header.send, SendAvailability::Allowed);
    assert_eq!(header.join, None);
    let by_name = open_target(
        &s.account,
        RoomTarget::Name {
            name: " #quiet ".into(),
        },
        &RoomRec::new(),
    )
    .unwrap();
    assert_eq!(by_name.rid(), QUIET);
    assert_eq!(count(&s.mock, "GET", "/api/v1/rooms.info"), 0);
    room.detach();
    by_name.detach();
}

/// A room the user has not joined opens as a preview (by name here): the
/// header says so and offers the join with a code; it is not in the room
/// list, and once its handle is detached the account forgets it.
#[test]
fn an_unjoined_room_opens_as_a_preview() {
    if proxied() {
        return;
    }
    let (s, _routes, _w) = setup_writes("open-preview", &[]);
    let obs = RoomRec::new();
    let room = open_target(
        &s.account,
        RoomTarget::Name {
            name: PUBLIC_NAME.into(),
        },
        &obs,
    )
    .unwrap();
    assert_eq!(room.rid(), PUBLIC);
    let header = room.snapshot().header;
    assert_eq!(header.send, SendAvailability::NotJoined);
    assert_eq!(
        header.join,
        Some(JoinOffer {
            code_required: true
        })
    );
    assert_eq!(header.name, PUBLIC_NAME);
    assert!(!listed(&s.account.room_list(), PUBLIC));
    let infos = s.mock.requests_to("GET", "/api/v1/rooms.info");
    assert_eq!(
        infos[0].query_param("roomName").as_deref(),
        Some(PUBLIC_NAME)
    );
    // The room by name is the one read (no second `rooms.info` by id).
    assert_eq!(infos.len(), 1);
    assert_eq!(infos_of(&s.mock, PUBLIC), 0);
    // The preview's history loads (preview-c-room is granted).
    s.mock.wait_request(|r| {
        r.path.contains("history") && r.query_param("roomId").as_deref() == Some(PUBLIC)
    });
    room.detach();
    // Forgotten: opening it again asks the server again.
    let again = open_target(&s.account, by_rid(PUBLIC), &RoomRec::new()).unwrap();
    assert_eq!(infos_of(&s.mock, PUBLIC), 1);
    again.detach();
}

/// A hidden room is shown again (`rooms.open`) and is in the room list when
/// the call returns.
#[test]
fn a_hidden_room_is_shown_again() {
    if proxied() {
        return;
    }
    let (s, _routes, _w) = setup_writes("open-hidden", &[]);
    assert!(!listed(&s.account.room_list(), HIDDEN));
    let room = open_target(&s.account, by_rid(HIDDEN), &RoomRec::new()).unwrap();
    assert_eq!(room.rid(), HIDDEN);
    let opens = s.mock.requests_to("POST", "/api/v1/rooms.open");
    assert_eq!(opens.len(), 1);
    assert_eq!(opens[0].json()["roomId"], HIDDEN);
    assert!(listed(&s.account.room_list(), HIDDEN));
    assert_eq!(room.snapshot().header.send, SendAvailability::Allowed);
}

/// A person with a (hidden) direct room gets it shown again; a person
/// without one gets one made, after the user was looked up.
#[test]
fn a_person_opens_the_direct_room() {
    if proxied() {
        return;
    }
    let (s, _routes, _w) = setup_writes("open-person", &[]);
    let jonas = open_target(
        &s.account,
        RoomTarget::User {
            username: "@jonas".into(),
        },
        &RoomRec::new(),
    )
    .unwrap();
    assert_eq!(jonas.rid(), DM_JONAS);
    assert_eq!(count(&s.mock, "POST", "/api/v1/rooms.open"), 1);
    assert_eq!(count(&s.mock, "POST", "/api/v1/im.create"), 0);
    assert_eq!(count(&s.mock, "GET", "/api/v1/users.info"), 0);

    let bob = open_target(
        &s.account,
        RoomTarget::Users {
            usernames: vec!["bob".into(), " @bob ".into()],
        },
        &RoomRec::new(),
    )
    .unwrap();
    assert_eq!(bob.rid(), DM_BOB);
    let made = s.mock.requests_to("POST", "/api/v1/im.create");
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].json(), json!({"username": "bob"}));
    assert_eq!(count(&s.mock, "GET", "/api/v1/users.info"), 1);
    assert!(listed(&s.account.room_list(), DM_BOB));
    assert_eq!(bob.snapshot().header.kind, RoomKind::Direct);
    // Now the account has it: at once.
    let again = open_target(
        &s.account,
        RoomTarget::User {
            username: "bob".into(),
        },
        &RoomRec::new(),
    )
    .unwrap();
    assert_eq!(again.rid(), DM_BOB);
    assert_eq!(count(&s.mock, "POST", "/api/v1/im.create"), 1);
}

/// What cannot be opened is refused, without the server's text.
#[test]
fn open_target_refusals() {
    if proxied() {
        return;
    }
    let (s, _routes, w) = setup_writes("open-refusals", &[]);
    let open = |t: RoomTarget| error_of(open_target(&s.account, t, &RoomRec::new()));
    assert_eq!(open(by_rid("r-nope")), FfiError::UnknownRoom);
    assert_eq!(
        open(RoomTarget::Name {
            name: "#nope".into()
        }),
        FfiError::UnknownRoom
    );
    let asked = count(&s.mock, "GET", "/api/v1/rooms.info");
    assert_eq!(asked, 2);
    assert_eq!(open(by_rid(&"r".repeat(256))), FfiError::UnknownRoom);
    assert!(matches!(open(by_rid("")), FfiError::InvalidArgument { .. }));
    assert!(matches!(
        open(RoomTarget::Name { name: " # ".into() }),
        FfiError::InvalidArgument { .. }
    ));
    assert!(matches!(
        open(RoomTarget::Users { usernames: vec![] }),
        FfiError::InvalidArgument { .. }
    ));
    assert!(matches!(
        open(RoomTarget::Users {
            usernames: vec!["bob".into(); 101]
        }),
        FfiError::InvalidArgument { .. }
    ));
    assert_eq!(count(&s.mock, "GET", "/api/v1/rooms.info"), asked);
    // A user nobody has: looked up, no room made.
    assert_eq!(
        open(RoomTarget::User {
            username: "nobody".into()
        }),
        refused(Refusal::Other)
    );
    assert_eq!(count(&s.mock, "POST", "/api/v1/im.create"), 0);
    // The server refuses the room it makes.
    w.im.push(Reply::json(
        400,
        json!({"success": false, "error": "Not allowed", "errorType": "error-not-allowed"}),
    ));
    assert_eq!(
        open(RoomTarget::User {
            username: "bob".into()
        }),
        refused(Refusal::NotAllowed)
    );
    assert!(!listed(&s.account.room_list(), DM_BOB));

    // Without create-d: refused before any request; a direct room the
    // user has still opens.
    let (t, _routes, _w2) = setup_writes("open-no-dm", &["create-d"]);
    let open = |t2: RoomTarget| error_of(open_target(&t.account, t2, &RoomRec::new()));
    assert_eq!(
        open(RoomTarget::User {
            username: "bob".into()
        }),
        refused(Refusal::NotAllowed)
    );
    assert_eq!(
        open(RoomTarget::Users {
            usernames: vec!["bob".into(), "jonas".into()]
        }),
        refused(Refusal::NotAllowed)
    );
    assert_eq!(count(&t.mock, "GET", "/api/v1/users.info"), 0);
    assert_eq!(count(&t.mock, "POST", "/api/v1/im.create"), 0);
    let jonas = open_target(
        &t.account,
        RoomTarget::User {
            username: "jonas".into(),
        },
        &RoomRec::new(),
    )
    .unwrap();
    assert_eq!(jonas.rid(), DM_JONAS);
}

/// A caller that stops waiting (Kotlin) leaves no handle: a preview the
/// answer would have shown is dropped; a direct room the server made stays
/// in the account.
#[test]
fn a_caller_that_stops_waiting_leaves_nothing_behind() {
    if proxied() {
        return;
    }
    let (s, _routes, w) = setup_writes("open-cancel", &[]);
    let gate = Gate::new();
    *w.info_gate.lock().unwrap() = Some(gate.clone());
    let obs = RoomRec::new();
    let (a, o) = (s.account.clone(), obs.clone());
    poll_once_and_drop(async move {
        a.open_target(
            RoomTarget::Name {
                name: PUBLIC_NAME.into(),
            },
            o,
        )
        .await
    });
    s.mock.wait_request(|r| r.is("GET", "/api/v1/rooms.info"));
    gate.open();
    s.mock.wait_request(|r| {
        r.is("GET", "/api/v1/subscriptions.getOne")
            && r.query_param("roomId").as_deref() == Some(PUBLIC)
    });
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(obs.timelines(), 0);
    // Not kept: opening it asks the server again.
    let infos = infos_of(&s.mock, PUBLIC);
    let room = open_target(&s.account, by_rid(PUBLIC), &RoomRec::new()).unwrap();
    assert_eq!(infos_of(&s.mock, PUBLIC), infos + 1);
    room.detach();

    let gate = Gate::new();
    w.im.push(fixture_reply("im_create_bob.json").held(&gate));
    let obs = RoomRec::new();
    let (a, o) = (s.account.clone(), obs.clone());
    poll_once_and_drop(async move {
        a.open_target(
            RoomTarget::User {
                username: "bob".into(),
            },
            o,
        )
        .await
    });
    s.mock.wait_request(|r| r.is("POST", "/api/v1/im.create"));
    gate.open();
    s.rec
        .wait_list("the new direct room", |l| listed(l, DM_BOB));
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(obs.timelines(), 0);
    assert!(obs.closed().is_empty());
}

/// A channel and a private group are made as asked (a group not asked to
/// be encrypted says so); when the call returns the room is in the room list and
/// opens.
#[test]
fn create_room_makes_both_kinds() {
    if proxied() {
        return;
    }
    let (s, _routes, _w) = setup_writes("create-kinds", &[]);
    let rid = create_room(
        &s.account,
        NewRoom {
            topic: Some(" T ".into()),
            members: vec!["@bob".into(), "bob".into()],
            read_only: true,
            broadcast: true,
            encrypted: false,
            ..new_room(" f7-new ")
        },
    )
    .unwrap();
    assert_eq!(rid, NEW_CHANNEL);
    assert!(listed(&s.account.room_list(), NEW_CHANNEL));
    let sent = s.mock.requests_to("POST", "/api/v1/channels.create");
    assert_eq!(
        sent[0].json(),
        json!({"name": "f7-new", "members": ["bob"], "readOnly": true,
               "extraData": {"topic": "T", "broadcast": true}})
    );
    let room = open(&s.account, &rid, &RoomRec::new()).unwrap();
    assert_eq!(room.snapshot().header.send, SendAvailability::Allowed);

    let rid = create_room(
        &s.account,
        NewRoom {
            private: true,
            ..new_room("f7-grp-189498526")
        },
    )
    .unwrap();
    assert_eq!(rid, NEW_GROUP);
    assert!(listed(&s.account.room_list(), NEW_GROUP));
    let sent = s.mock.requests_to("POST", "/api/v1/groups.create");
    assert_eq!(
        sent[0].json(),
        json!({"name": "f7-grp-189498526", "extraData": {"encrypted": false}})
    );
    assert!(open(&s.account, &rid, &RoomRec::new()).is_ok());
}

/// Names the rules refuse, names in use, and a missing permission are
/// refused without the server's text.
#[test]
fn create_room_refusals() {
    if proxied() {
        return;
    }
    let (s, _routes, w) = setup_writes("create-refusals", &[]);
    let create = |r: NewRoom| create_room(&s.account, r).unwrap_err();
    // The local rule: no request.
    assert_eq!(create(new_room("bad name?")), refused(Refusal::NameInvalid));
    assert_eq!(create(new_room("  ")), refused(Refusal::NameInvalid));
    assert!(matches!(
        create(new_room(&"n".repeat(257))),
        FfiError::InvalidArgument { .. }
    ));
    assert!(matches!(
        create(NewRoom {
            topic: Some("t".repeat(1001)),
            ..new_room("f7-ok")
        }),
        FfiError::InvalidArgument { .. }
    ));
    assert!(matches!(
        create(NewRoom {
            members: vec!["bob".into(); 101],
            ..new_room("f7-ok")
        }),
        FfiError::InvalidArgument { .. }
    ));
    assert_eq!(count(&s.mock, "POST", "/api/v1/channels.create"), 0);
    // The server's answers.
    w.channels.push(Reply::raw(
        400,
        "application/json",
        fixture("create_duplicate_name.json"),
    ));
    let e = create(new_room("general"));
    assert_eq!(e, refused(Refusal::NameTaken));
    assert!(!e.to_string().contains("general"), "{e}");
    w.groups.push(Reply::raw(
        400,
        "application/json",
        fixture("create_invalid_name.json"),
    ));
    assert_eq!(
        create(NewRoom {
            private: true,
            ..new_room("f7-bad")
        }),
        refused(Refusal::NameInvalid)
    );

    // Without create-c: refused before any request; groups still allowed.
    let (t, _routes, _w2) = setup_writes("create-no-c", &["create-c"]);
    assert_eq!(
        create_room(&t.account, new_room("f7-ok")).unwrap_err(),
        refused(Refusal::NotAllowed)
    );
    assert_eq!(count(&t.mock, "POST", "/api/v1/channels.create"), 0);
    assert!(
        create_room(
            &t.account,
            NewRoom {
                private: true,
                ..new_room("f7-grp-189498526")
            }
        )
        .is_ok()
    );
}

/// A join with a code: refused without one (no request), refused with a
/// wrong one, then joined; the header shows it when the call returns, and
/// the code reaches no log line. A room without a code joins with none.
#[test]
fn join_with_and_without_a_code() {
    if proxied() {
        return;
    }
    let logs = logs();
    let (s, _routes, w) = setup_writes("join", &[]);
    let room = open_target(&s.account, by_rid(PUBLIC), &RoomRec::new()).unwrap();
    assert_eq!(join(&room, None), Err(refused(Refusal::WrongJoinCode)));
    assert_eq!(
        join(&room, Some("  ")),
        Err(refused(Refusal::WrongJoinCode))
    );
    assert_eq!(count(&s.mock, "POST", "/api/v1/rooms.join"), 0);
    w.join.push(Reply::raw(
        400,
        "application/json",
        fixture("join_code_invalid.json"),
    ));
    assert_eq!(
        join(&room, Some("nope-code-7")),
        Err(refused(Refusal::WrongJoinCode))
    );
    assert_eq!(room.snapshot().header.send, SendAvailability::NotJoined);
    // The server has the subscription once joined.
    w.subs
        .lock()
        .unwrap()
        .insert(PUBLIC.into(), new_sub(PUBLIC, PUBLIC_NAME, "c"));
    join(&room, Some(" sesame-code-7 ")).unwrap();
    let header = room.snapshot().header;
    assert_eq!(header.send, SendAvailability::Allowed);
    assert_eq!(header.join, None);
    assert!(listed(&s.account.room_list(), PUBLIC));
    let joins = s.mock.requests_to("POST", "/api/v1/rooms.join");
    assert_eq!(joins.len(), 2);
    assert_eq!(
        joins[1].json(),
        json!({"roomId": PUBLIC, "joinCode": "sesame-code-7"})
    );
    // Joined already: nothing more.
    join(&room, None).unwrap();
    assert_eq!(count(&s.mock, "POST", "/api/v1/rooms.join"), 2);
    let lines = logs.flushed_since_start();
    assert!(
        !lines.iter().any(|l| l.contains("-code-7")),
        "{:?}",
        lines
            .iter()
            .filter(|l| l.contains("-code-7"))
            .collect::<Vec<_>>()
    );

    // A channel without a code.
    let open_rid = "r-open-pub";
    w.rooms.lock().unwrap().push(room_doc(open_rid));
    let room = open_target(&s.account, by_rid(open_rid), &RoomRec::new()).unwrap();
    assert_eq!(
        room.snapshot().header.join,
        Some(JoinOffer {
            code_required: false
        })
    );
    w.join.push(Reply::json(
        200,
        json!({"room": room_doc(open_rid), "success": true}),
    ));
    w.subs
        .lock()
        .unwrap()
        .insert(open_rid.into(), new_sub(open_rid, "open-pub", "c"));
    join(&room, None).unwrap();
    let joins = s.mock.requests_to("POST", "/api/v1/rooms.join");
    assert_eq!(joins[2].json(), json!({"roomId": open_rid}));
    assert_eq!(room.snapshot().header.send, SendAvailability::Allowed);
    // A detached handle has no room to join.
    room.detach();
    assert_eq!(join(&room, None), Err(FfiError::UnknownRoom));
}

fn room_doc(rid: &str) -> Value {
    support::rooms::room(rid, "c", json!({"usersCount": 3}))
}

/// A sign-out while a creation and an open are in flight answers both
/// `NotSignedIn`; their late results change nothing.
#[test]
fn a_sign_out_ends_writes_in_flight() {
    if proxied() {
        return;
    }
    let (s, _routes, w) = setup_writes("writes-signout", &[]);
    let gate = Gate::new();
    w.channels.push(
        Reply::json(
            200,
            json!({"channel": captured("channels_create.json", "channel",
                json!({"_id": NEW_CHANNEL})), "success": true}),
        )
        .held(&gate),
    );
    *w.info_gate.lock().unwrap() = Some(gate.clone());
    let a = s.account.clone();
    let creating = std::thread::spawn(move || create_room(&a, new_room("f7-new")));
    let a = s.account.clone();
    let opening = std::thread::spawn(move || {
        open_target(&a, by_rid(PUBLIC), &RoomRec::new()).map(|r| r.rid())
    });
    s.mock
        .wait_request(|r| r.is("POST", "/api/v1/channels.create"));
    s.mock.wait_request(|r| r.is("GET", "/api/v1/rooms.info"));
    let a = s.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    assert_eq!(join_within(creating), Err(FfiError::NotSignedIn));
    assert_eq!(join_within(opening), Err(FfiError::NotSignedIn));
    gate.open();
    std::thread::sleep(QUIET_WINDOW);
    assert!(!listed(&s.account.room_list(), NEW_CHANNEL));
}

// --- the fix round: membership, paging, names, bounds, concurrency ----------

/// The answer of `subscriptions.getOne` that a test fails a read with.
fn rate_limited() -> Reply {
    Reply::rate_limited(30_000)
}

fn is_rate_limited(e: &FfiError) -> bool {
    matches!(e, FfiError::RateLimited { .. })
}

/// A public channel of the server that the user has not joined, without a
/// join code.
fn open_channel(w: &WriteRoutes) -> &'static str {
    let rid = "r-open-pub";
    w.rooms
        .lock()
        .unwrap()
        .push(room(rid, "c", json!({"usersCount": 3})));
    rid
}

/// A page of 25 rows from the server with Rustket's service room in the
/// middle: the answer holds 24 rows, and the next page starts after the 25
/// the server sent, so that no row comes twice.
#[test]
fn the_next_page_counts_the_rows_the_server_sent() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_find("find-next-offset", &[]);
    let mut rows: Vec<Value> = (0..25)
        .map(|i| json!({"_id": format!("r-d{i:02}"), "name": format!("d{i:02}"), "t": "c"}))
        .collect();
    rows[12] = json!({"_id": SERVICE, "name": "rustket-sync-b", "t": "p", "usersCount": 1});
    routes.directory.push(Reply::json(
        200,
        json!({"result": rows, "count": 25, "offset": 0, "total": 30, "success": true}),
    ));
    let page = directory(&s.account, dir_query(DirectoryKind::Channels, "")).unwrap();
    assert_eq!(page.rows.len(), 24);
    assert!(page.rows.iter().all(|r| r.id != SERVICE));
    assert_eq!(page.next_offset, Some(25));
    // The rest: 5 from 25 of 30, no more after them.
    routes.directory.push(Reply::json(
        200,
        json!({"result": (25..30).map(|i| json!({"_id": format!("r-d{i:02}"),
               "name": format!("d{i:02}"), "t": "c"})).collect::<Vec<_>>(),
               "count": 5, "offset": 25, "total": 30, "success": true}),
    ));
    let mut q = dir_query(DirectoryKind::Channels, "");
    q.offset = 25;
    let page = directory(&s.account, q).unwrap();
    assert_eq!(page.rows.len(), 5);
    assert_eq!(page.next_offset, None);
    // An empty page has no next one, whatever the total says.
    routes.directory.push(Reply::json(
        200,
        json!({"result": [], "count": 0, "offset": 50, "total": 99, "success": true}),
    ));
    let page = directory(&s.account, dir_query(DirectoryKind::Channels, "")).unwrap();
    assert_eq!(page.next_offset, None);
}

/// The directory before the account's first load: `NotConnected` (its
/// abilities are not known yet), no request.
#[test]
fn the_directory_waits_for_the_first_load() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let _rooms = RoomsMock::install(&mock);
    let gate = Gate::new();
    mock.route(
        "GET",
        "/api/v1/subscriptions.get",
        Reply::json(
            200,
            json!({"update": subscriptions(), "remove": [], "success": true}),
        )
        .held(&gate),
    );
    permissions(&mock, &[]);
    let _routes = install(&mock);
    let (_rk, account, _dirs) = account_on(&mock, "find-dir-unloaded");
    assert_eq!(
        login(&account, "alice", "pw"),
        Ok(rustket_ffi::LoginOutcome::SignedIn)
    );
    mock.wait_request(|r| r.is("GET", "/api/v1/subscriptions.get"));
    assert_eq!(
        directory(&account, dir_query(DirectoryKind::Teams, "")),
        Err(FfiError::NotConnected)
    );
    assert_eq!(
        create_room(&account, new_room("f7-ok")),
        Err(FfiError::NotConnected)
    );
    assert!(mock.requests_to("GET", "/api/v1/directory").is_empty());
    gate.open();
}

/// A hostile search answer (10,000 people and rooms, megabyte names, long
/// ids, an e-mail address): at most 50 rooms and 50 people, bounded texts,
/// no long id and no address in the answer.
#[test]
fn a_hostile_search_answer_is_bounded() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_find("find-hostile", &[]);
    let mega = |c: char| -> String { std::iter::repeat_n(c, 1 << 20).collect() };
    let mut users = vec![
        json!({"_id": "u-mega", "username": "megab", "name": format!("b{}", mega('n'))}),
        json!({"_id": "x".repeat(300), "username": "longidb", "name": "Long Id"}),
        json!({"_id": "u-longname", "username": format!("b{}", "u".repeat(300)), "name": "LN"}),
        json!({"_id": "u-mail", "username": "mailb", "name": "Mail B",
               "emails": [{"address": "secret@example.com", "verified": true}]}),
    ];
    users.extend((0..10_000).map(|i| {
        json!({"_id": format!("u{i}"), "username": format!("user{i}b"),
               "name": format!("User {i} B"), "status": "online"})
    }));
    let mut rooms = vec![
        json!({"_id": "r-mega", "t": "c", "name": format!("b{}", mega('r'))}),
        json!({"_id": "y".repeat(300), "t": "c", "name": "longidb"}),
        json!({"_id": "r-fmega", "t": "c", "name": "fmegab", "fname": mega('f')}),
    ];
    rooms.extend(
        (0..10_000)
            .map(|i| json!({"_id": format!("rr{i}"), "t": "c", "name": format!("room{i}b")})),
    );
    routes.spotlight.push(Reply::json(
        200,
        json!({"users": users, "rooms": rooms, "success": true}),
    ));
    let r = find(&s.account, "b").unwrap();
    assert!(r.complete);
    assert_eq!((r.rooms.len(), r.people.len()), (50, 50));
    let longest = r
        .rooms
        .iter()
        .map(|x| x.title.chars().count().max(x.name.len()).max(x.rid.len()))
        .chain(r.people.iter().map(|p| {
            p.user
                .name
                .as_deref()
                .map_or(0, |n| n.chars().count())
                .max(p.user.username.len())
                .max(p.user.user_id.len())
        }))
        .max()
        .unwrap();
    assert!(longest <= 300, "{longest}");
    let dbg = format!("{r:?}");
    assert!(!dbg.contains("example.com"));
    assert!(!dbg.contains(&"x".repeat(300)) && !dbg.contains(&"y".repeat(300)));
    assert!(dbg.len() < 200_000, "{}", dbg.len());
}

/// A server room whose display name is a megabyte: its title is bounded.
#[test]
fn a_long_display_name_is_bounded() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_find("find-long-fname", &[]);
    let mega: String = std::iter::repeat_n('f', 1 << 20).collect();
    routes.spotlight.push(Reply::json(
        200,
        json!({"users": [], "rooms": [{"_id": "r-fmega", "t": "c", "name": "fmega",
               "fname": mega}], "success": true}),
    ));
    let r = find(&s.account, "fmega").unwrap();
    assert_eq!(rids(&r), ["r-fmega"]);
    assert!(r.rooms[0].title.chars().count() <= 300);
}

/// More than 50 of the user's own rooms match: 50 come back.
#[test]
fn own_rooms_are_capped() {
    if proxied() {
        return;
    }
    let s = setup_with("find-own-cap", |mock| {
        permissions(mock, &[]);
        let (mut subs, mut all) = extra_rooms();
        for i in 0..60 {
            let rid = format!("r-many{i:02}");
            subs.push(sub(&rid, "c", 0, None));
            all.push(room(&rid, "c", json!({})));
        }
        serve_rooms(mock, subs, all);
    });
    let _routes = install(&s.mock);
    s.rec.wait_list("the first load", |l| l.loaded);
    let r = find(&s.account, "many").unwrap();
    assert_eq!(r.rooms.len(), 50);
}

/// Starts `find(text)` on a thread of its own; the receiver gets its answer.
fn find_in_thread(
    account: &Arc<Account>,
    text: &str,
) -> std::sync::mpsc::Receiver<Result<FindResults, FfiError>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let (a, text) = (account.clone(), text.to_owned());
    std::thread::spawn(move || {
        let r = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async move { a.find(text).await });
        let _ = tx.send(r);
    });
    rx
}

/// A sign-out answers the waiting `find` and the one whose request is in
/// flight at once (`NotSignedIn`): the request that never ends is stopped,
/// not waited for.
#[test]
fn a_sign_out_ends_the_searches() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_find("find-signout", &[]);
    routes.spotlight.push(Reply::hang());
    let running = find_in_thread(&s.account, "a");
    s.mock.wait_request(|r| r.is("GET", "/api/v1/spotlight"));
    let waiting = find_in_thread(&s.account, "b");
    // The second one waits behind the first (no request of its own).
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(spotlights(&s.mock), ["a"]);
    let a = s.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    assert_eq!(waiting.recv_timeout(WAIT), Ok(Err(FfiError::NotSignedIn)));
    assert_eq!(running.recv_timeout(WAIT), Ok(Err(FfiError::NotSignedIn)));
}

/// A suspension answers the `find` in flight and the waiting one at once
/// with the user's own rooms, `complete` false; the next search after the
/// resume asks the server again.
#[test]
fn a_suspension_ends_the_searches() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_find("find-suspend", &[]);
    routes.spotlight.push(Reply::hang());
    let running = find_in_thread(&s.account, "quiet");
    s.mock.wait_request(|r| r.is("GET", "/api/v1/spotlight"));
    // "x" then "main" from one task: "x" ends `Cancelled` once "main"
    // replaced it, so "main" waits behind the running search.
    let (tx, waiting) = std::sync::mpsc::channel();
    let (x_tx, x_rx) = std::sync::mpsc::channel();
    let a = s.account.clone();
    std::thread::spawn(move || {
        let r = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let x = async { x_tx.send(a.find("x".into()).await).unwrap() };
                let ((), main) = tokio::join!(x, a.find("main".into()));
                main
            });
        let _ = tx.send(r);
    });
    assert_eq!(x_rx.recv_timeout(WAIT), Ok(Err(FfiError::Cancelled)));
    let rk = s.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
    let r = running.recv_timeout(WAIT).unwrap().unwrap();
    assert!(!r.complete);
    assert_eq!(rids(&r), [QUIET]);
    let w = waiting.recv_timeout(WAIT).unwrap().unwrap();
    assert!(!w.complete);
    assert_eq!(rids(&w), [MAIN]);
    assert_eq!(spotlights(&s.mock), ["quiet"]);
    s.rk.resume();
    assert!(find(&s.account, "b").unwrap().complete);
}

/// A room the account does not have whose subscription read fails (a rate
/// limit, a server error) is no preview: the error passes, nothing is
/// applied, and the next open asks the server again.
#[test]
fn a_failed_membership_read_opens_nothing() {
    if proxied() {
        return;
    }
    let (s, _routes, w) = setup_writes("open-read-fails", &[]);
    w.get_one.lock().unwrap().push_back(rate_limited());
    let obs = RoomRec::new();
    let e = error_of(open_target(&s.account, by_rid(PUBLIC), &obs));
    assert!(is_rate_limited(&e), "{e:?}");
    w.get_one
        .lock()
        .unwrap()
        .push_back(Reply::json(500, json!({"success": false, "error": "boom"})));
    let e = error_of(open_target(&s.account, by_rid(PUBLIC), &RoomRec::new()));
    assert!(matches!(e, FfiError::Server { .. }), "{e:?}");
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(obs.timelines(), 0);
    assert!(!listed(&s.account.room_list(), PUBLIC));
    // Nothing kept: the next open asks again, and opens the preview.
    let infos = infos_of(&s.mock, PUBLIC);
    let room = open_target(&s.account, by_rid(PUBLIC), &RoomRec::new()).unwrap();
    assert_eq!(infos_of(&s.mock, PUBLIC), infos + 1);
    assert_eq!(room.snapshot().header.send, SendAvailability::NotJoined);
}

/// A hidden room whose subscription read is rate-limited: the error passes,
/// no `rooms.open` is sent, the room stays out of the list.
#[test]
fn a_hidden_room_with_a_failed_read_is_not_opened() {
    if proxied() {
        return;
    }
    let (s, _routes, w) = setup_writes("open-hidden-read-fails", &[]);
    w.get_one.lock().unwrap().push_back(rate_limited());
    let e = error_of(open_target(&s.account, by_rid(HIDDEN), &RoomRec::new()));
    assert!(is_rate_limited(&e), "{e:?}");
    assert_eq!(count(&s.mock, "POST", "/api/v1/rooms.open"), 0);
    assert!(!listed(&s.account.room_list(), HIDDEN));
}

/// A person whose direct room `im.create` made but whose read-back fails:
/// the error passes (the room exists on the server), and a retry finds it.
#[test]
fn a_new_direct_room_whose_read_back_fails() {
    if proxied() {
        return;
    }
    let (s, _routes, w) = setup_writes("open-dm-read-fails", &[]);
    w.get_one.lock().unwrap().push_back(rate_limited());
    let bob = || RoomTarget::User {
        username: "bob".into(),
    };
    let e = error_of(open_target(&s.account, bob(), &RoomRec::new()));
    assert!(is_rate_limited(&e), "{e:?}");
    assert_eq!(count(&s.mock, "POST", "/api/v1/im.create"), 1);
    let room = open_target(&s.account, bob(), &RoomRec::new()).unwrap();
    assert_eq!(room.rid(), DM_BOB);
    assert!(listed(&s.account.room_list(), DM_BOB));
}

/// A creation whose subscription read fails waits for the session to bring
/// the subscription: `Ok` once it arrived, with the room in the list. The
/// room comes from `channels.create`'s own answer (no `rooms.info`).
#[test]
fn a_creation_waits_for_its_subscription() {
    if proxied() {
        return;
    }
    let logs = logs();
    let (s, _routes, w) = setup_writes("create-waits", &[]);
    s.account
        .set_membership_wait_for_tests(Duration::from_secs(60));
    w.get_one.lock().unwrap().push_back(rate_limited());
    let a = s.account.clone();
    let creating = std::thread::spawn(move || create_room(&a, new_room("f7-new")));
    wait_log(
        &logs,
        &s.account.server_id(),
        "the new subscription could not be read",
    );
    std::thread::sleep(QUIET_WINDOW);
    assert!(!creating.is_finished());
    assert!(!listed(&s.account.room_list(), NEW_CHANNEL));
    stream_sub(&s.mock, sub_streamed(NEW_CHANNEL, "f7-new", "c"));
    assert_eq!(join_within(creating), Ok(NEW_CHANNEL.to_owned()));
    assert!(listed(&s.account.room_list(), NEW_CHANNEL));
    assert_eq!(infos_of(&s.mock, NEW_CHANNEL), 0);
    let room = open(&s.account, NEW_CHANNEL, &RoomRec::new()).unwrap();
    assert_eq!(room.snapshot().header.send, SendAvailability::Allowed);
}

/// A creation whose subscription never arrives answers the read's error
/// when the wait ends; the server's `subscription: null` for a room it just
/// made is waited for too. A sign-out during the wait answers
/// `NotSignedIn`, a suspension the read's error at once.
#[test]
fn a_creation_without_its_subscription_answers_the_error() {
    if proxied() {
        return;
    }
    let logs = logs();
    let (s, _routes, w) = setup_writes("create-wait-ends", &[]);
    s.account
        .set_membership_wait_for_tests(Duration::from_millis(300));
    w.get_one.lock().unwrap().push_back(rate_limited());
    let e = create_room(&s.account, new_room("f7-new")).unwrap_err();
    assert!(is_rate_limited(&e), "{e:?}");
    assert!(!listed(&s.account.room_list(), NEW_CHANNEL));
    // The server says there is none.
    w.subs.lock().unwrap().remove(NEW_CHANNEL);
    let e = create_room(&s.account, new_room("f7-new")).unwrap_err();
    assert!(matches!(e, FfiError::Server { .. }), "{e:?}");
    assert!(!e.to_string().contains("f7-new"));

    // Suspended while waiting: the read's error at once.
    s.account
        .set_membership_wait_for_tests(Duration::from_secs(60));
    w.get_one.lock().unwrap().push_back(rate_limited());
    let a = s.account.clone();
    let creating = std::thread::spawn(move || create_room(&a, new_room("f7-new")));
    let sid = s.account.server_id();
    wait_until("a second wait", || {
        log_count(&logs, &sid, "the new subscription could not be read") >= 3
    });
    let rk = s.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
    assert!(join_within(creating).is_err_and(|e| is_rate_limited(&e)));
    s.rk.resume();

    // Signed out while waiting: `NotSignedIn`.
    w.get_one.lock().unwrap().push_back(rate_limited());
    let a = s.account.clone();
    let creating = std::thread::spawn(move || create_room(&a, new_room("f7-new")));
    wait_until("a third wait", || {
        log_count(&logs, &sid, "the new subscription could not be read") >= 4
    });
    let a = s.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    assert_eq!(join_within(creating), Err(FfiError::NotSignedIn));
}

/// A subscription read that answers another room's subscription is not
/// taken: that room is not listed, the creation waits and then fails.
#[test]
fn another_rooms_subscription_is_not_taken() {
    if proxied() {
        return;
    }
    let (s, _routes, w) = setup_writes("create-other-sub", &[]);
    s.account
        .set_membership_wait_for_tests(Duration::from_millis(300));
    w.get_one.lock().unwrap().push_back(Reply::json(
        200,
        json!({"subscription": new_sub(PUBLIC, PUBLIC_NAME, "c"), "success": true}),
    ));
    assert!(matches!(
        create_room(&s.account, new_room("f7-new")),
        Err(FfiError::Server { .. })
    ));
    assert!(!listed(&s.account.room_list(), PUBLIC));
    assert!(!listed(&s.account.room_list(), NEW_CHANNEL));
}

/// A creation that ends while the app is suspended does not wait for a
/// subscription no session will bring: the read's error at once.
#[test]
fn a_creation_ending_in_a_suspension_does_not_wait() {
    if proxied() {
        return;
    }
    let (s, _routes, w) = setup_writes("create-ends-suspended", &[]);
    s.account
        .set_membership_wait_for_tests(Duration::from_secs(600));
    w.get_one.lock().unwrap().push_back(rate_limited());
    let gate = Gate::new();
    w.channels.push(
        Reply::json(
            200,
            json!({"channel": captured("channels_create.json", "channel",
                json!({"_id": NEW_CHANNEL, "name": "f7-new"})), "success": true}),
        )
        .held(&gate),
    );
    let a = s.account.clone();
    let creating = std::thread::spawn(move || create_room(&a, new_room("f7-new")));
    s.mock
        .wait_request(|r| r.is("POST", "/api/v1/channels.create"));
    let rk = s.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
    gate.open();
    assert!(join_within(creating).is_err_and(|e| is_rate_limited(&e)));
    s.rk.resume();
}

/// A join whose subscription read fails waits for the session to bring it;
/// a join whose read fails and nothing arrives answers the error, the
/// header still `NotJoined`.
#[test]
fn a_join_waits_for_its_subscription() {
    if proxied() {
        return;
    }
    let logs = logs();
    let (s, _routes, w) = setup_writes("join-waits", &[]);
    let rid = open_channel(&w);
    let room_h = open_target(&s.account, by_rid(rid), &RoomRec::new()).unwrap();
    w.join.set_default(Reply::json(
        200,
        json!({"room": room_doc(rid), "success": true}),
    ));
    s.account
        .set_membership_wait_for_tests(Duration::from_millis(300));
    w.get_one.lock().unwrap().push_back(rate_limited());
    let e = join(&room_h, None).unwrap_err();
    assert!(is_rate_limited(&e), "{e:?}");
    assert_eq!(room_h.snapshot().header.send, SendAvailability::NotJoined);

    s.account
        .set_membership_wait_for_tests(Duration::from_secs(60));
    w.get_one.lock().unwrap().push_back(rate_limited());
    let h = room_h.clone();
    let joining = std::thread::spawn(move || join(&h, None));
    let sid = s.account.server_id();
    wait_until("the second wait", || {
        log_count(&logs, &sid, "the new subscription could not be read") >= 2
    });
    // A join asked meanwhile is answered with it, without a request.
    let h = room_h.clone();
    let second = std::thread::spawn(move || join(&h, Some("other-code")));
    std::thread::sleep(QUIET_WINDOW);
    assert!(!joining.is_finished() && !second.is_finished());
    stream_sub(&s.mock, sub_streamed(rid, "open-pub", "c"));
    assert_eq!(join_within(joining), Ok(()));
    assert_eq!(join_within(second), Ok(()));
    assert_eq!(count(&s.mock, "POST", "/api/v1/rooms.join"), 2);
    assert_eq!(room_h.snapshot().header.send, SendAvailability::Allowed);
    assert!(listed(&s.account.room_list(), rid));
}

/// `join` and `create_room` answer after the state that shows them is
/// published: read in the reply's continuation, the header is no longer
/// `NotJoined` and the room is listed (the actor's unit test
/// `replies_wait_for_the_publish` checks the order itself).
#[test]
fn writes_answer_after_the_state_is_published() {
    if proxied() {
        return;
    }
    let (s, _routes, w) = setup_writes("writes-published", &[]);
    let rid = open_channel(&w);
    let room_h = open_target(&s.account, by_rid(rid), &RoomRec::new()).unwrap();
    w.subs
        .lock()
        .unwrap()
        .insert(rid.into(), new_sub(rid, "open-pub", "c"));
    let gate = Gate::new();
    w.join
        .push(Reply::json(200, json!({"room": room_doc(rid), "success": true})).held(&gate));
    let (h, a) = (room_h.clone(), s.account.clone());
    let joining = std::thread::spawn(move || {
        call("join", async move {
            let r = h.join(None).await;
            (r, h.snapshot().header.send, listed(&a.room_list(), rid))
        })
    });
    s.mock.wait_request(|r| r.is("POST", "/api/v1/rooms.join"));
    gate.open();
    assert_eq!(
        join_within(joining),
        (Ok(()), SendAvailability::Allowed, true)
    );

    let gate = Gate::new();
    w.channels.push(
        Reply::json(
            200,
            json!({"channel": captured("channels_create.json", "channel",
                json!({"_id": NEW_CHANNEL, "name": "f7-new"})), "success": true}),
        )
        .held(&gate),
    );
    let a = s.account.clone();
    let creating = std::thread::spawn(move || {
        call("create_room", async move {
            let r = a.create_room(new_room("f7-new")).await;
            (r, listed(&a.room_list(), NEW_CHANNEL))
        })
    });
    s.mock
        .wait_request(|r| r.is("POST", "/api/v1/channels.create"));
    gate.open();
    assert_eq!(join_within(creating), (Ok(NEW_CHANNEL.to_owned()), true));
}

/// Two joins of one room at once with different codes: the second waits
/// for the first and, the room still not joined, runs with its own code.
#[test]
fn two_joins_never_share_a_code() {
    if proxied() {
        return;
    }
    let (s, _routes, w) = setup_writes("join-two-codes", &[]);
    let a = open_target(&s.account, by_rid(PUBLIC), &RoomRec::new()).unwrap();
    let b = open_target(&s.account, by_rid(PUBLIC), &RoomRec::new()).unwrap();
    let gate = Gate::new();
    w.join
        .push(Reply::raw(400, "application/json", fixture("join_code_invalid.json")).held(&gate));
    let a2 = a.clone();
    let ja = std::thread::spawn(move || join(&a2, Some("wrong-1")));
    s.mock.wait_request(|r| r.is("POST", "/api/v1/rooms.join"));
    let b2 = b.clone();
    let jb = std::thread::spawn(move || join(&b2, Some("right-2")));
    std::thread::sleep(QUIET_WINDOW);
    // Waiting behind the first: no second request yet.
    assert_eq!(count(&s.mock, "POST", "/api/v1/rooms.join"), 1);
    w.subs
        .lock()
        .unwrap()
        .insert(PUBLIC.into(), new_sub(PUBLIC, PUBLIC_NAME, "c"));
    gate.open();
    assert_eq!(join_within(ja), Err(refused(Refusal::WrongJoinCode)));
    assert_eq!(join_within(jb), Ok(()));
    let joins = s.mock.requests_to("POST", "/api/v1/rooms.join");
    assert_eq!(joins.len(), 2);
    assert_eq!(joins[1].json()["joinCode"], "right-2");
    assert_eq!(b.snapshot().header.send, SendAvailability::Allowed);
}

/// `can_join` decides the header's offer and the call: a private group's
/// preview offers no join, and a join is refused with no request.
#[test]
fn a_room_that_cannot_be_joined_offers_no_join() {
    if proxied() {
        return;
    }
    let (s, _routes, w) = setup_writes("join-not-joinable", &[]);
    let rid = "r-grp-preview";
    w.rooms
        .lock()
        .unwrap()
        .push(room(rid, "p", json!({"usersCount": 3})));
    let room_h = open_target(&s.account, by_rid(rid), &RoomRec::new()).unwrap();
    let h = room_h.snapshot().header;
    assert_eq!(h.send, SendAvailability::NotJoined);
    assert_eq!(h.join, None);
    assert_eq!(join(&room_h, None), Err(refused(Refusal::NotAllowed)));
    assert_eq!(count(&s.mock, "POST", "/api/v1/rooms.join"), 0);
}

/// A preview whose history the server does not let non-members read asks
/// for no page: not loaded, not loading, no error (join to read); a thread
/// of a preview offers no join.
#[test]
fn a_preview_that_cannot_be_read() {
    if proxied() {
        return;
    }
    let (s, _routes, _w) = setup_writes("preview-unreadable", &["preview-c-room"]);
    let room_h = open_target(&s.account, by_rid(PUBLIC), &RoomRec::new()).unwrap();
    let t = room_h.snapshot();
    assert_eq!(t.header.send, SendAvailability::NotJoined);
    assert!(t.header.join.is_some());
    assert!(!t.first_page_loaded && !t.loading_before && t.history_error.is_none());
    std::thread::sleep(QUIET_WINDOW);
    assert!(
        !s.mock
            .requests()
            .iter()
            .any(|r| r.path.contains("history")
                && r.query_param("roomId").as_deref() == Some(PUBLIC))
    );
}

/// A thread opened in a preview: its header offers no join (the room's
/// handle does).
#[test]
fn a_thread_header_offers_no_join() {
    if proxied() {
        return;
    }
    let (s, _routes, _w) = setup_writes("preview-thread", &[]);
    let parent = "pub-parent";
    let mut m = message(PUBLIC, parent, T0, (BOB, "bob"), "a parent");
    m["tcount"] = json!(1);
    m["tlm"] = json!(iso(T0 + 1000));
    s.rooms
        .history
        .lock()
        .unwrap()
        .insert(PUBLIC.into(), vec![(T0, m)]);
    let obs = RoomRec::new();
    let room_h = open_target(&s.account, by_rid(PUBLIC), &obs).unwrap();
    obs.wait_timeline("the parent", |t| t.rows.iter().any(|r| r.id == parent));
    assert!(room_h.snapshot().header.join.is_some());
    let thread = open_thread(&s.account, PUBLIC, parent, &RoomRec::new()).unwrap();
    let h = thread.snapshot().header;
    assert_eq!(h.send, SendAvailability::NotJoined);
    assert_eq!(h.join, None);
    assert_eq!(join(&thread, None), Err(FfiError::UnknownRoom));
}

/// A name never opens a direct room: the partner's user name of one the
/// account has is asked of the server as a room name, and a direct room
/// the server answers by name is `UnknownRoom`.
#[test]
fn a_name_never_opens_a_direct_room() {
    if proxied() {
        return;
    }
    let (s, _routes, w) = setup_writes("open-name-not-dm", &[]);
    let dm = open_target(
        &s.account,
        RoomTarget::User {
            username: "bob".into(),
        },
        &RoomRec::new(),
    )
    .unwrap();
    assert_eq!(dm.rid(), DM_BOB);
    let by_name = |n: &str| {
        open_target(
            &s.account,
            RoomTarget::Name { name: n.into() },
            &RoomRec::new(),
        )
    };
    assert_eq!(error_of(by_name("bob")), FfiError::UnknownRoom);
    let asked: Vec<String> = s
        .mock
        .requests_to("GET", "/api/v1/rooms.info")
        .iter()
        .filter_map(|r| r.query_param("roomName"))
        .collect();
    assert_eq!(asked, ["bob"]);
    // A channel of that name: its preview.
    w.rooms.lock().unwrap().push(room(
        "r-chan-bob",
        "c",
        json!({"name": "bob", "fname": "bob"}),
    ));
    assert_eq!(by_name("#bob").unwrap().rid(), "r-chan-bob");
    // The server answers a direct room by name.
    w.rooms
        .lock()
        .unwrap()
        .push(room("r-dm-x", "d", json!({"name": "dmname"})));
    assert_eq!(error_of(by_name("dmname")), FfiError::UnknownRoom);
    assert!(!listed(&s.account.room_list(), "r-dm-x"));
}

/// `Users`: the user's own name and repeated names are dropped first, then
/// at most as many as a direct room may have besides the user (7 here, the
/// server's setting unknown); a lookup counts only for the exact user name;
/// a rate-limited lookup passes with its wait.
#[test]
fn direct_room_users_are_checked() {
    if proxied() {
        return;
    }
    let (s, _routes, w) = setup_writes("open-users", &[]);
    let open = |t: RoomTarget| error_of(open_target(&s.account, t, &RoomRec::new()));
    let names = |n: usize| (0..n).map(|i| format!("u{i}")).collect::<Vec<_>>();
    assert!(matches!(
        open(RoomTarget::Users {
            usernames: names(8)
        }),
        FfiError::InvalidArgument { .. }
    ));
    assert!(matches!(
        open(RoomTarget::Users {
            usernames: vec!["alice".into(), "@alice".into()]
        }),
        FfiError::InvalidArgument { .. }
    ));
    assert_eq!(count(&s.mock, "GET", "/api/v1/users.info"), 0);
    // 7 others, the user's own name and a repeat besides: asked.
    let mut seven = names(7);
    seven.extend(["alice".to_owned(), "u0".to_owned()]);
    assert_eq!(
        open(RoomTarget::Users { usernames: seven }),
        refused(Refusal::Other)
    );
    assert_eq!(count(&s.mock, "GET", "/api/v1/users.info"), 1);
    // The server's lookup answers another user (it also matches ids).
    w.users.lock().unwrap().push("jonas-id".into());
    s.mock.route(
        "GET",
        "/api/v1/users.info",
        Reply::json(
            200,
            json!({"user": {"_id": "jonas-id", "username": "jonas"}, "success": true}),
        ),
    );
    assert_eq!(
        open(RoomTarget::User {
            username: "jonas-id".into()
        }),
        refused(Refusal::Other)
    );
    s.mock
        .route("GET", "/api/v1/users.info", Reply::rate_limited(30_000));
    let e = open(RoomTarget::User {
        username: "carol".into(),
    });
    assert!(is_rate_limited(&e), "{e:?}");
    assert_eq!(count(&s.mock, "POST", "/api/v1/im.create"), 0);
}

/// The server's `DirectMesssage_maxUsers` (the user included) sets the
/// limit of `Users`.
#[test]
fn the_servers_direct_room_limit_counts() {
    if proxied() {
        return;
    }
    let s = setup_with("open-users-limit", |mock| {
        mock.set_setting("DirectMesssage_maxUsers", json!(3));
        permissions(mock, &[]);
        let (subs, all) = extra_rooms();
        serve_rooms(mock, subs, all);
    });
    let _routes = install(&s.mock);
    let _w = install_writes(&s.mock);
    s.rec.wait_list("the first load", |l| l.loaded);
    let users = |n: usize| RoomTarget::Users {
        usernames: (0..n).map(|i| format!("u{i}")).collect(),
    };
    assert!(matches!(
        error_of(open_target(&s.account, users(3), &RoomRec::new())),
        FfiError::InvalidArgument { .. }
    ));
    assert_eq!(count(&s.mock, "GET", "/api/v1/users.info"), 0);
    // Two others pass the limit (and are then looked up).
    assert_eq!(
        error_of(open_target(&s.account, users(2), &RoomRec::new())),
        refused(Refusal::Other)
    );
}

/// The length bounds of the writes, each before any request: a join code
/// over 1,024 bytes, a member name over 255 bytes or empty after its `@`,
/// a user name over 255 bytes (a name nobody can have) or empty after its
/// `@`.
#[test]
fn write_bounds() {
    if proxied() {
        return;
    }
    let (s, _routes, _w) = setup_writes("write-bounds", &[]);
    let room_h = open_target(&s.account, by_rid(PUBLIC), &RoomRec::new()).unwrap();
    assert!(matches!(
        join(&room_h, Some(&"c".repeat(1025))),
        Err(FfiError::InvalidArgument { .. })
    ));
    assert_eq!(count(&s.mock, "POST", "/api/v1/rooms.join"), 0);
    for member in ["m".repeat(256), "@".into(), " @ ".into()] {
        assert!(matches!(
            create_room(
                &s.account,
                NewRoom {
                    members: vec![member],
                    ..new_room("f7-ok")
                }
            ),
            Err(FfiError::InvalidArgument { .. })
        ));
    }
    assert_eq!(count(&s.mock, "POST", "/api/v1/channels.create"), 0);
    let user = |u: String| {
        error_of(open_target(
            &s.account,
            RoomTarget::User { username: u },
            &RoomRec::new(),
        ))
    };
    assert_eq!(user("u".repeat(256)), refused(Refusal::Other));
    assert!(matches!(user("@".into()), FfiError::InvalidArgument { .. }));
    assert_eq!(count(&s.mock, "GET", "/api/v1/users.info"), 0);
}

/// The writes refuse a cleartext server the host no longer allows, also
/// while the session runs, and send nothing (`reads_check_cleartext`).
#[cfg(unix)]
#[test]
fn writes_check_cleartext() {
    if proxied()
        || std::env::vars().any(|(k, v)| k.to_lowercase().ends_with("_proxy") && !v.is_empty())
    {
        return;
    }
    let mock = MockRc::start();
    let _rooms = RoomsMock::install(&mock);
    permissions(&mock, &[]);
    let (subs, all) = extra_rooms();
    serve_rooms(&mock, subs, all);
    let _routes = install(&mock);
    let w = install_writes(&mock);
    let rk = start(&support::dirs("writes-cleartext"));
    rk.set_allow_cleartext(true);
    let elsewhere = format!("http://0.0.0.0:{}", mock.port());
    let account: Arc<Account> = rk.add_server(probe(&rk, elsewhere).unwrap()).unwrap();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    rec.wait_list("the first load", |l| l.loaded);
    let rid = open_channel(&w);
    let preview = open_target(&account, by_rid(rid), &RoomRec::new()).unwrap();
    rk.set_allow_cleartext(false);
    let ct = |e: &FfiError| matches!(e, FfiError::CleartextNotAllowed { .. });
    assert!(join(&preview, None).is_err_and(|e| ct(&e)));
    assert!(ct(&error_of(open_target(
        &account,
        by_rid("r-other-x"),
        &RoomRec::new()
    ))));
    assert!(create_room(&account, new_room("f7-ok")).is_err_and(|e| ct(&e)));
    assert_eq!(count(&mock, "POST", "/api/v1/rooms.join"), 0);
    assert_eq!(infos_of(&mock, "r-other-x"), 0);
    assert_eq!(count(&mock, "POST", "/api/v1/channels.create"), 0);
}

/// A server that leaves the key out for a room the user is not in (an
/// older server's `{"success": true}`) is read as not joined: a preview.
#[test]
fn a_missing_subscription_key_is_not_joined() {
    if proxied() {
        return;
    }
    let (s, _routes, w) = setup_writes("open-missing-key", &[]);
    w.get_one
        .lock()
        .unwrap()
        .push_back(Reply::json(200, json!({"success": true})));
    let room = open_target(&s.account, by_rid(PUBLIC), &RoomRec::new()).unwrap();
    assert_eq!(room.snapshot().header.send, SendAvailability::NotJoined);
}

/// A sign-out answers a `directory` whose request is in flight at once
/// (`NotSignedIn`): the request that never ends is stopped.
#[test]
fn a_sign_out_ends_a_directory_request() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_find("dir-signout", &[]);
    routes.directory.push(Reply::hang());
    let (tx, rx) = std::sync::mpsc::channel();
    let a = s.account.clone();
    std::thread::spawn(move || {
        let r = directory(&a, dir_query(DirectoryKind::Channels, ""));
        let _ = tx.send(r.map(|p| p.rows.len()));
    });
    s.mock.wait_request(|r| r.is("GET", "/api/v1/directory"));
    let a = s.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    assert_eq!(rx.recv_timeout(WAIT), Ok(Err(FfiError::NotSignedIn)));
}

/// A server room's display name with a line break and a bidi override
/// comes back as one line without the control.
#[test]
fn a_remote_title_is_one_line() {
    if proxied() {
        return;
    }
    let (s, routes) = setup_find("find-one-line", &[]);
    routes.spotlight.push(Reply::json(
        200,
        json!({"users": [], "rooms": [{"_id": "r-lines", "t": "c", "name": "lines",
               "fname": "two\nlines \u{202e}here"}], "success": true}),
    ));
    let r = find(&s.account, "lines").unwrap();
    assert_eq!(rids(&r), ["r-lines"]);
    assert_eq!(r.rooms[0].title, "two lines here");
}

/// A room's shown name opens it only with the sign of a mention; without it
/// (as a link names a room) the name is asked of the server.
#[test]
fn a_shown_name_opens_a_room_only_as_a_mention() {
    if proxied() {
        return;
    }
    const RID: &str = "r-finance-1";
    let s = setup_with("open-shown-name", |mock| {
        permissions(mock, &[]);
        let (mut subs, mut all) = extra_rooms();
        let mut own = sub(RID, "p", 0, None);
        own["fname"] = json!("finance");
        subs.push(own);
        all.push(room(
            RID,
            "p",
            json!({"name": "finance-1", "fname": "finance"}),
        ));
        serve_rooms(mock, subs, all);
    });
    let _routes = install(&s.mock);
    let _w = install_writes(&s.mock);
    s.rec.wait_list("the first load", |l| l.loaded);
    let by_name = |n: &str| {
        let target = RoomTarget::Name { name: n.into() };
        open_target(&s.account, target, &RoomRec::new())
    };
    assert_eq!(by_name("#finance").unwrap().rid(), RID);
    assert_eq!(by_name("finance-1").unwrap().rid(), RID);
    assert_eq!(count(&s.mock, "GET", "/api/v1/rooms.info"), 0);
    assert_eq!(error_of(by_name("finance")), FfiError::UnknownRoom);
}
