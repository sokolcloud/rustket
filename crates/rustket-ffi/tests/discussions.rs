//! A room's discussions, starting one, and a team's rooms
//! (`Room.discussions`, `discussion_draft`, `create_discussion`,
//! `team_channels`, `MessageRow.discussion`) against the mock server of
//! `support/mock_rc.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use rustket_ffi::{
    DiscussionDraft, DiscussionsPage, FfiError, MessageAction, NewDiscussion, Refusal, Room,
    RoomKind, RoomTarget, RoomsQuery, StartedDiscussion, TeamChannelsPage,
};
use serde_json::{Value, json};
use support::account::wait_until;
use support::details::details;
use support::find::{
    Scripted, WriteRoutes, extra_rooms, install_writes, listed, new_sub, open_target, serve_rooms,
    stream_sub, sub_streamed,
};
use support::mock_rc::{Gate, MockRc, Reply, UID};
use support::rooms::*;

const LIST: &str = "/api/v1/chat.getDiscussions";
const ROOMS: &str = "/api/v1/teams.listRooms";
const CREATE: &str = "/api/v1/rooms.createDiscussion";
/// The discussion the mock makes.
const NEW: &str = "r-disc-new";
/// A discussion of [`MAIN`] the user is in.
const OLD: &str = "r-disc-old";
/// A team's main room, and an encrypted group.
const TEAM: &str = "r-team";
const SECRET: &str = "r-secret";

fn refused(refusal: Refusal) -> FfiError {
    FfiError::Refused { refusal }
}

fn doc(rid: &str, name: &str) -> Value {
    room(
        rid,
        "p",
        json!({"fname": name, "prid": MAIN, "u": {"_id": UID, "username": "alice"}}),
    )
}

fn made(name: &str) -> Reply {
    Reply::json(200, json!({"discussion": doc(NEW, name), "success": true}))
}

fn announced(i: usize, rid: &str, by: &str, name: &str) -> Value {
    json!({"_id": format!("a{i}"), "t": "discussion-created", "rid": MAIN, "msg": name,
           "ts": iso(T0 + i as i64), "u": {"_id": by, "username": "x"}, "drid": rid,
           "dcount": i, "dlm": iso(T0 + 1000)})
}

fn page(key: &str, items: Vec<Value>, total: usize) -> Reply {
    let n = items.len();
    Reply::json(
        200,
        json!({key: items, "count": n, "offset": 0, "total": total, "success": true}),
    )
}

struct Routes {
    list: Arc<Scripted>,
    rooms: Arc<Scripted>,
    create: Arc<Scripted>,
    writes: Arc<WriteRoutes>,
}

/// A signed-in account with [`MAIN`], a discussion of it, a team and an
/// encrypted group; `except` names permissions only an admin has, or the
/// setting that is off.
fn setup(name: &str, except: &'static [&'static str]) -> (Setup, Routes) {
    let s = setup_with(name, move |mock| {
        mock.set_setting(
            "Discussion_enabled",
            json!(!except.contains(&"Discussion_enabled")),
        );
        let list: Vec<Value> = [
            "start-discussion",
            "start-discussion-other-user",
            "view-c-room",
        ]
        .into_iter()
        .map(|id| {
            let roles = if except.contains(&id) {
                json!(["admin"])
            } else {
                json!(["user"])
            };
            json!({"_id": id, "roles": roles, "_updatedAt": iso(T0)})
        })
        .collect();
        mock.route(
            "GET",
            "/api/v1/permissions.listAll",
            Reply::json(200, json!({"update": list, "remove": [], "success": true})),
        );
        let (mut subs, mut all) = extra_rooms();
        let mut old = new_sub(OLD, "old", "p");
        old["prid"] = json!(MAIN);
        subs.push(old);
        all.push(doc(OLD, "old"));
        let mut team = new_sub(TEAM, "team", "c");
        team["teamMain"] = json!(true);
        team["teamId"] = json!("T1");
        subs.push(team);
        all.push(room(TEAM, "c", json!({"teamMain": true, "teamId": "T1"})));
        let mut secret = new_sub(SECRET, "secret", "p");
        secret["encrypted"] = json!(true);
        subs.push(secret);
        all.push(room(SECRET, "p", json!({"encrypted": true})));
        serve_rooms(mock, subs, all);
    });
    let writes = install_writes(&s.mock);
    writes
        .subs
        .lock()
        .unwrap()
        .insert(NEW.into(), new_sub(NEW, "Plans", "p"));
    writes.rooms.lock().unwrap().push(doc(NEW, "Plans"));
    let routes = Routes {
        list: Scripted::install(&s.mock, "GET", LIST, page("messages", vec![], 0)),
        rooms: Scripted::install(&s.mock, "GET", ROOMS, page("rooms", vec![], 0)),
        create: Scripted::install(&s.mock, "POST", CREATE, made("Plans")),
        writes,
    };
    (s, routes)
}

fn query(text: &str, offset: u32) -> RoomsQuery {
    RoomsQuery {
        text: text.into(),
        offset,
    }
}

fn discussions(room: &Arc<Room>, q: RoomsQuery) -> Result<DiscussionsPage, FfiError> {
    let r = room.clone();
    call("discussions", async move { r.discussions(q).await })
}

fn channels(room: &Arc<Room>, q: RoomsQuery) -> Result<TeamChannelsPage, FfiError> {
    let r = room.clone();
    call("team_channels", async move { r.team_channels(q).await })
}

fn draft(room: &Arc<Room>, id: Option<&str>) -> Result<DiscussionDraft, FfiError> {
    let (r, id) = (room.clone(), id.map(str::to_owned));
    call(
        "discussion_draft",
        async move { r.discussion_draft(id).await },
    )
}

fn begin(room: &Arc<Room>, new: NewDiscussion) -> Result<StartedDiscussion, FfiError> {
    let r = room.clone();
    call("create_discussion", async move {
        r.create_discussion(new).await
    })
}

/// [`begin`], its room; nothing of the call may be missing there.
fn create(room: &Arc<Room>, new: NewDiscussion) -> Result<String, FfiError> {
    begin(room, new).map(|s| {
        assert_eq!((&s.unsent, s.not_added.len()), (&None, 0));
        s.rid
    })
}

/// `new` once more, after an error that leaves its outcome open.
fn again(new: NewDiscussion) -> NewDiscussion {
    NewDiscussion { again: true, ..new }
}

fn with(first: &str, members: &[&str]) -> NewDiscussion {
    NewDiscussion {
        members: members.iter().map(|m| (*m).to_owned()).collect(),
        first_message: Some(first.to_owned()),
        ..plans()
    }
}

/// The user's discussion [`NEW`] as the list has it, with `messages`.
fn found(messages: usize) -> Reply {
    let mut m = announced(1, NEW, UID, "Plans");
    m["dcount"] = json!(messages);
    page("messages", vec![m], 1)
}

/// The session brings [`NEW`]: the subscription and the room, whose last message
/// tells that both are there (the subscription alone lists it).
fn stream_new(s: &Setup) {
    let mut sub = sub_streamed(NEW, "Plans", "p");
    sub["prid"] = json!(MAIN);
    stream_sub(&s.mock, sub);
    let mut room = doc(NEW, "Plans");
    room["lm"] = json!({"$date": T0 + 7});
    s.mock.stream(
        "stream-notify-user",
        &format!("{UID}/rooms-changed"),
        json!(["inserted", room]),
    );
    wait_until("the discussion in the list, with its room", || {
        let list = s.account.room_list();
        let mut rows = list.sections.iter().flat_map(|s| &s.rooms);
        rows.any(|r| r.rid == NEW && r.last_message_ms == Some(T0 + 7))
    });
}

fn plans() -> NewDiscussion {
    NewDiscussion {
        message_id: None,
        name: "Plans".into(),
        members: Vec::new(),
        first_message: None,
        again: false,
    }
}

fn posted(mock: &MockRc) -> Vec<Value> {
    mock.requests_to("POST", CREATE)
        .iter()
        .map(|r| r.json())
        .collect()
}

fn asked(mock: &MockRc, path: &str) -> usize {
    mock.requests_to("GET", path).len()
}

fn param(mock: &MockRc, path: &str, key: &str) -> Option<String> {
    mock.requests_to("GET", path)
        .last()
        .and_then(|r| r.query_param(key))
}

fn shown_room(s: &Setup, rid: &str) -> Arc<Room> {
    let obs = RoomRec::new();
    let room = open(&s.account, rid, &obs).unwrap();
    // The mock has the history of this one only.
    if rid == MAIN {
        obs.wait_timeline("the first page", first_page);
    }
    room
}

/// Pages follow the server's count; a list that shrank between two pages
/// ends, also where the next one is empty; words go to the server trimmed.
#[test]
fn discussions_come_in_pages() {
    let (s, r) = setup("disc-pages", &[]);
    let room = shown_room(&s, MAIN);
    let first: Vec<Value> = (0..25)
        .map(|i| announced(i, &format!("d{i}"), UID, "One"))
        .collect();
    r.list.push(page("messages", first, 26));
    let p = discussions(&room, query("  one ", 0)).unwrap();
    assert_eq!((p.rows.len(), p.total, p.next_offset), (25, 26, Some(25)));
    assert_eq!((p.rows[3].rid.as_str(), p.rows[3].messages), ("d3", 3));
    assert_eq!(p.rows[3].last_ms, Some(T0 + 1000));
    assert!(!p.rows[3].joined);
    assert_eq!(param(&s.mock, LIST, "text").as_deref(), Some("one"));
    assert_eq!(param(&s.mock, LIST, "roomId").as_deref(), Some(MAIN));
    // One was deleted meanwhile.
    r.list.push(page("messages", Vec::new(), 25));
    let p = discussions(&room, query("one", 25)).unwrap();
    assert_eq!((p.rows.len(), p.next_offset), (0, None));
    assert_eq!(param(&s.mock, LIST, "offset").as_deref(), Some("25"));
    // The user's own is marked.
    r.list
        .push(page("messages", vec![announced(1, OLD, UID, "old")], 1));
    assert!(discussions(&room, query("", 0)).unwrap().rows[0].joined);
    let e = discussions(&room, query(&"x".repeat(257), 0));
    assert!(matches!(e, Err(FfiError::InvalidArgument { .. })));
}

/// A team's rooms, of its main room only.
#[test]
fn a_team_lists_its_rooms() {
    let (s, r) = setup("disc-team", &[]);
    let team = shown_room(&s, TEAM);
    let one = |rid: &str, t: &str| json!({"_id": rid, "t": t, "name": rid, "fname": "Shown", "teamId": "T1", "usersCount": 4});
    r.rooms
        .push(page("rooms", vec![one("x1", "p"), one(MAIN, "c")], 2));
    let p = channels(&team, query("sh", 0)).unwrap();
    assert_eq!(param(&s.mock, ROOMS, "teamId").as_deref(), Some("T1"));
    assert_eq!(param(&s.mock, ROOMS, "filter").as_deref(), Some("sh"));
    assert_eq!((p.rows.len(), p.next_offset), (2, None));
    let x = &p.rows[0];
    assert_eq!(
        (x.name.as_str(), x.private, x.joined),
        ("Shown", true, false)
    );
    assert_eq!(x.member_count, Some(4));
    assert!(p.rows[1].joined && !p.rows[1].private);

    let e = Reply::json(
        400,
        json!({"success": false, "error": "user-not-on-private-team"}),
    );
    r.rooms.push(e);
    assert_eq!(
        channels(&team, query("", 0)).err(),
        Some(refused(Refusal::NotAllowed))
    );
    let main = shown_room(&s, MAIN);
    let before = asked(&s.mock, ROOMS);
    let e = channels(&main, query("", 0));
    assert!(matches!(e, Err(FfiError::InvalidArgument { .. })));
    assert_eq!(asked(&s.mock, ROOMS), before);
}

/// What the details offer: not inside a discussion, whose parent they name.
#[test]
fn details_offer_the_lists() {
    let (s, _r) = setup("disc-details", &[]);
    let d = details(&shown_room(&s, MAIN)).unwrap();
    assert!(d.discussions && d.start_discussion && !d.team_channels);
    assert!(d.parent.is_none());
    let d = details(&shown_room(&s, TEAM)).unwrap();
    assert!(d.discussions && d.team_channels);
    let d = details(&shown_room(&s, OLD)).unwrap();
    assert!(!d.discussions && !d.start_discussion);
    assert_eq!(d.kind, RoomKind::Discussion);
    let parent = d.parent.unwrap();
    assert_eq!(
        (parent.rid.as_str(), parent.name.as_deref()),
        (MAIN, Some("main"))
    );

    let (off, _r) = setup("disc-off", &["Discussion_enabled"]);
    let d = details(&shown_room(&off, MAIN)).unwrap();
    assert!(!d.discussions && !d.start_discussion);

    let (t, _r) = setup(
        "disc-no-right",
        &["start-discussion", "start-discussion-other-user"],
    );
    let room = shown_room(&t, MAIN);
    let d = details(&room).unwrap();
    assert!(d.discussions && !d.start_discussion);
    assert_eq!(draft(&room, None).err(), Some(refused(Refusal::NotAllowed)));
    assert_eq!(create(&room, plans()), Err(refused(Refusal::NotAllowed)));
    assert!(posted(&t.mock).is_empty());
}

/// One made from a message: its menu offers it, the form is filled in from
/// it, the server gets what was asked for, and the room is the user's own.
#[test]
fn a_discussion_starts_from_a_message() {
    let (s, _r) = setup("disc-create", &[]);
    let obs = RoomRec::new();
    let room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    push_message(
        &s.mock,
        live_message(MAIN, "m-start", T0 + 9_000_000, "Let us\nplan it"),
    );
    obs.wait_timeline("the message", |t| row(t, "m-start").is_some());
    let r = room.clone();
    let acts = call("actions", async move {
        r.message_actions("m-start".into()).await
    })
    .unwrap();
    assert!(acts.contains(&MessageAction::StartDiscussion), "{acts:?}");
    let d = draft(&room, Some("m-start")).unwrap();
    assert_eq!(d.name, "Let us plan it");
    assert_eq!(
        (d.parent.rid.as_str(), d.encrypted, d.first_message),
        (MAIN, false, true)
    );
    let rid = create(
        &room,
        NewDiscussion {
            message_id: Some("m-start".into()),
            name: " Plans ".into(),
            members: vec!["@bob".into(), "bob".into()],
            first_message: Some(" Hello ".into()),
            again: false,
        },
    )
    .unwrap();
    assert_eq!(rid, NEW);
    assert_eq!(
        posted(&s.mock),
        [
            json!({"prid": MAIN, "pmid": "m-start", "t_name": "Plans", "users": ["bob"],
                "reply": "Hello"})
        ]
    );
    assert!(listed(&s.account.room_list(), NEW));
    assert!(open(&s.account, NEW, &RoomRec::new()).is_ok());
    assert_eq!(
        draft(&room, Some("nope")).err(),
        Some(refused(Refusal::MessageGone))
    );
}

/// An encrypted room: its discussion will be too, and nothing readable goes
/// into it. The draft says so, and a first message is refused before any
/// request.
#[test]
fn an_encrypted_parent_takes_no_first_message() {
    let (s, _r) = setup("disc-encrypted", &[]);
    let room = shown_room(&s, SECRET);
    let d = draft(&room, None).unwrap();
    assert!(d.encrypted && !d.first_message);
    let new = NewDiscussion {
        first_message: Some("words".into()),
        ..plans()
    };
    assert_eq!(create(&room, new), Err(FfiError::EncryptionRequired));
    assert!(posted(&s.mock).is_empty());
    assert_eq!(create(&room, plans()), Ok(NEW.to_owned()));
    assert_eq!(posted(&s.mock)[0].get("reply"), None);
}

/// Checks before any request, and the server's refusal without its text.
#[test]
fn creations_are_refused() {
    let (s, r) = setup("disc-refused", &[]);
    let room = shown_room(&s, MAIN);
    let bad = |new: NewDiscussion| create(&room, new).unwrap_err();
    for name in ["  ".to_owned(), "n".repeat(257)] {
        let e = bad(NewDiscussion { name, ..plans() });
        assert!(matches!(e, FfiError::InvalidArgument { .. }));
    }
    let e = bad(NewDiscussion {
        members: vec!["@".into()],
        ..plans()
    });
    assert!(matches!(e, FfiError::InvalidArgument { .. }));
    let first_message = Some("w".repeat(200_000));
    let e = bad(NewDiscussion {
        first_message,
        ..plans()
    });
    assert!(matches!(e, FfiError::MessageTooLong { .. }));
    assert!(posted(&s.mock).is_empty());
    r.create.push(Reply::json(
        400,
        json!({"success": false, "error": "secret words [error-action-not-allowed]",
               "errorType": "error-action-not-allowed"}),
    ));
    let e = bad(plans());
    assert_eq!(e, refused(Refusal::NotAllowed));
    assert!(!e.to_string().contains("secret"));
}

/// The answer was lost: the same call again finds what the server made and
/// makes no second one. Another one's, one the user was in before and one
/// they are not in are not it.
#[test]
fn a_lost_answer_makes_no_second_discussion() {
    let (s, r) = setup("disc-lost", &[]);
    let room = shown_room(&s, MAIN);
    r.create.push(Reply::cut());
    let e = create(&room, plans()).unwrap_err();
    assert!(
        matches!(e, FfiError::Network { .. } | FfiError::Timeout),
        "{e:?}"
    );
    // It cannot be looked for: nothing is made.
    r.list.push(Reply::json(502, json!({})));
    assert!(matches!(
        create(&room, plans()),
        Err(FfiError::Server { .. })
    ));
    assert_eq!(posted(&s.mock).len(), 1);
    r.list.push(page(
        "messages",
        vec![
            announced(5, "d-left", UID, "Plans"),
            announced(4, OLD, UID, "Plans"),
            announced(3, "d-bob", BOB, "Plans"),
            announced(2, "d-longer", UID, "Plans B"),
            announced(1, NEW, UID, "Plans"),
        ],
        5,
    ));
    assert_eq!(create(&room, plans()), Ok(NEW.to_owned()));
    assert_eq!(posted(&s.mock).len(), 1);
    assert!(listed(&s.account.room_list(), NEW));
    // It is known now: another of the name is another.
    let looked = asked(&s.mock, LIST);
    assert_eq!(create(&room, plans()), Ok(NEW.to_owned()));
    assert_eq!((posted(&s.mock).len(), asked(&s.mock, LIST)), (2, looked));
}

/// The server never got it: the next call looks, finds none and makes it.
#[test]
fn a_creation_that_did_not_arrive_is_made_again() {
    let (s, r) = setup("disc-again", &[]);
    let room = shown_room(&s, MAIN);
    r.create.push(Reply::cut());
    assert!(create(&room, plans()).is_err());
    assert_eq!(create(&room, plans()), Ok(NEW.to_owned()));
    assert_eq!((posted(&s.mock).len(), asked(&s.mock, LIST)), (2, 1));
}

/// Made, but the user's subscription could not be read: the same call again
/// finds it; once the session brought it, it is no longer looked for.
#[test]
fn a_discussion_without_its_subscription_is_looked_for() {
    let (s, r) = setup("disc-no-sub", &[]);
    let room = shown_room(&s, MAIN);
    s.account
        .set_membership_wait_for_tests(Duration::from_millis(200));
    r.writes
        .get_one
        .lock()
        .unwrap()
        .push_back(Reply::rate_limited(30_000));
    assert!(create(&room, plans()).is_err());
    r.list
        .push(page("messages", vec![announced(1, NEW, UID, "Plans")], 1));
    assert_eq!(create(&room, plans()), Ok(NEW.to_owned()));
    assert_eq!(posted(&s.mock).len(), 1);

    let (s, r) = setup("disc-late-sub", &[]);
    let room = shown_room(&s, MAIN);
    s.account
        .set_membership_wait_for_tests(Duration::from_secs(60));
    r.writes
        .get_one
        .lock()
        .unwrap()
        .push_back(Reply::rate_limited(30_000));
    let r2 = room.clone();
    let creating = std::thread::spawn(move || create(&r2, plans()));
    s.mock
        .wait_request(|r| r.is("GET", "/api/v1/subscriptions.getOne"));
    let mut sub = sub_streamed(NEW, "Plans", "p");
    sub["prid"] = json!(MAIN);
    stream_sub(&s.mock, sub);
    assert_eq!(creating.join().unwrap(), Ok(NEW.to_owned()));
    assert_eq!(create(&room, plans()), Ok(NEW.to_owned()));
    assert_eq!((posted(&s.mock).len(), asked(&s.mock, LIST)), (2, 0));
}

/// The same call while one runs gets that one's discussion, and is told what
/// of its own is not in it.
#[test]
fn two_calls_at_once_make_one() {
    let (s, r) = setup("disc-twice", &[]);
    let room = shown_room(&s, MAIN);
    let gate = Gate::new();
    r.create.push(made("Plans").held(&gate));
    let calls = {
        let (room, gate) = (room.clone(), gate.clone());
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async {
                    // Polled in this order: both reached the actor before the
                    // server may answer the first.
                    tokio::join!(biased;
                        room.create_discussion(with("one", &["bob"])),
                        room.create_discussion(with("two", &["bob", "carol"])),
                        async { gate.open() },
                    )
                })
        })
    };
    let (first, second, ()) = calls.join().unwrap();
    let first = first.unwrap();
    assert_eq!((first.rid.as_str(), first.unsent), (NEW, None));
    assert!(first.not_added.is_empty());
    let second = second.unwrap();
    assert_eq!(second.rid, NEW);
    assert_eq!(second.unsent.as_deref(), Some("two"));
    assert_eq!(second.not_added, ["carol"]);
    assert_eq!(posted(&s.mock).len(), 1);
}

/// What the call that finds an earlier one's discussion wanted besides:
/// told, and sent or added by nobody.
#[test]
fn what_a_found_discussion_lacks_is_told() {
    // The earlier call's words, how many messages the discussion has, the
    // repeated call's words and what is told as unsent.
    for (messages, words, unsent) in [
        (1, "hello", None),
        (1, "other words", Some("other words")),
        (0, "hello", Some("hello")),
    ] {
        let (s, r) = setup("disc-lacks", &[]);
        let room = shown_room(&s, MAIN);
        r.create.push(Reply::cut());
        assert!(begin(&room, with("hello", &["bob"])).is_err());
        r.list.push(found(messages));
        let got = begin(&room, again(with(words, &["bob", "carol"]))).unwrap();
        assert_eq!(got.rid, NEW);
        assert_eq!(got.unsent.as_deref(), unsent);
        assert_eq!(got.not_added, ["carol"]);
        assert_eq!(posted(&s.mock).len(), 1);
        assert!(
            s.mock
                .requests_to("POST", "/api/v1/chat.sendMessage")
                .is_empty()
        );
    }
}

/// The server refuses a first message after it made the room: the discussion
/// is looked for at once. A refusal that made none stays one.
#[test]
fn a_refused_first_message_leaves_its_discussion() {
    let (s, r) = setup("disc-refused-first", &[]);
    let room = shown_room(&s, MAIN);
    let no = || {
        Reply::json(
            400,
            json!({"success": false, "error": "[error-app-prevented]",
                   "errorType": "error-app-prevented"}),
        )
    };
    r.create.push(no());
    assert_eq!(
        begin(&room, with("hello", &[])).err(),
        Some(refused(Refusal::NotAllowed))
    );
    assert_eq!(asked(&s.mock, LIST), 1);
    r.create.push(no());
    r.list.push(page("messages", Vec::new(), 0));
    // Somebody else has written there by then.
    r.list.push(found(1));
    let got = begin(&room, again(with("hello", &["bob"]))).unwrap();
    assert_eq!(got.rid, NEW);
    assert_eq!(got.unsent.as_deref(), Some("hello"));
    assert!(got.not_added.is_empty());
    assert_eq!(posted(&s.mock).len(), 2);
    assert!(listed(&s.account.room_list(), NEW));
}

/// Once the room list has the discussion of a lost answer, a new call of its
/// name makes another; the caller that asks again still gets the first.
#[test]
fn a_discussion_that_arrived_is_not_a_new_ones() {
    let (s, r) = setup("disc-arrived", &[]);
    let room = shown_room(&s, MAIN);
    r.create.push(Reply::cut());
    assert!(create(&room, plans()).is_err());
    stream_new(&s);
    r.list.push(found(0));
    assert_eq!(create(&room, again(plans())), Ok(NEW.to_owned()));
    assert_eq!((posted(&s.mock).len(), asked(&s.mock, LIST)), (1, 1));

    let (s, r) = setup("disc-arrived-new", &[]);
    let room = shown_room(&s, MAIN);
    r.create.push(Reply::cut());
    assert!(create(&room, plans()).is_err());
    stream_new(&s);
    assert!(create(&room, plans()).is_ok());
    assert_eq!((posted(&s.mock).len(), asked(&s.mock, LIST)), (2, 0));
}

/// Ten minutes after the lost answer a new call makes a new discussion; the
/// caller that asks again still gets the first.
#[test]
fn a_lost_answer_is_forgotten_in_time() {
    let (s, r) = setup("disc-old", &[]);
    let room = shown_room(&s, MAIN);
    r.create.push(Reply::cut());
    assert!(create(&room, plans()).is_err());
    s.account
        .advance_reading_clock_for_tests(Duration::from_secs(8 * 60));
    // It cannot be looked for: that does not make it a younger one.
    r.list.push(Reply::json(502, json!({})));
    assert!(create(&room, again(plans())).is_err());
    assert_eq!((posted(&s.mock).len(), asked(&s.mock, LIST)), (1, 1));
    s.account
        .advance_reading_clock_for_tests(Duration::from_secs(2 * 60));
    r.list.push(found(0));
    assert_eq!(create(&room, again(plans())), Ok(NEW.to_owned()));
    assert_eq!((posted(&s.mock).len(), asked(&s.mock, LIST)), (1, 2));

    let (s, r) = setup("disc-old-new", &[]);
    let room = shown_room(&s, MAIN);
    r.create.push(Reply::cut());
    assert!(create(&room, plans()).is_err());
    s.account
        .advance_reading_clock_for_tests(Duration::from_secs(10 * 60));
    assert!(create(&room, plans()).is_ok());
    assert_eq!((posted(&s.mock).len(), asked(&s.mock, LIST)), (2, 0));
}

/// A request that never left says so; one after a lost answer does not say
/// that nothing was made.
#[test]
fn without_a_connection_nothing_was_started() {
    let (s, r) = setup("disc-offline", &[]);
    let room = shown_room(&s, MAIN);
    r.create.push(Reply::cut());
    let other = NewDiscussion {
        name: "Other".into(),
        ..plans()
    };
    assert!(create(&room, other.clone()).is_err());
    let n = posted(&s.mock).len();
    s.mock.close();
    assert_eq!(create(&room, plans()), Err(FfiError::NotConnected));
    assert_eq!(
        begin(&room, with("hello", &[])).err(),
        Some(FfiError::NotConnected)
    );
    let e = create(&room, again(other)).unwrap_err();
    assert!(matches!(e, FfiError::Network { .. }), "{e:?}");
    assert_eq!(posted(&s.mock).len(), n);
}

/// A sign-out answers a list and a creation in flight; the late answer
/// changes nothing.
#[test]
fn a_sign_out_ends_them() {
    let (s, r) = setup("disc-signout", &[]);
    let room = shown_room(&s, MAIN);
    let gate = Gate::new();
    r.create.push(made("Plans").held(&gate));
    r.list.push(page("messages", vec![], 0).held(&gate));
    let r2 = room.clone();
    let creating = std::thread::spawn(move || create(&r2, plans()));
    let r2 = room.clone();
    let listing = std::thread::spawn(move || discussions(&r2, query("", 0)).err());
    s.mock.wait_request(|r| r.is("POST", CREATE));
    s.mock.wait_request(|r| r.is("GET", LIST));
    let a = s.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    assert_eq!(creating.join().unwrap(), Err(FfiError::NotSignedIn));
    assert_eq!(listing.join().unwrap(), Some(FfiError::NotSignedIn));
    gate.open();
    std::thread::sleep(Duration::from_millis(300));
    assert!(!listed(&s.account.room_list(), NEW));
}

/// The row that announces a discussion carries it, follows its count, and a
/// deleted one's row does not; one the user is not in opens as a preview
/// they may join.
#[test]
fn a_row_leads_to_its_discussion() {
    let (s, r) = setup("disc-row", &[]);
    let obs = RoomRec::new();
    let _room = open(&s.account, MAIN, &obs).unwrap();
    obs.wait_timeline("the first page", first_page);
    let live = |extra: Value| {
        let mut m = live_message(MAIN, "m-disc", T0 + 9_000_000, "Talk");
        m["t"] = json!("discussion-created");
        for (k, x) in extra.as_object().unwrap() {
            m[k] = x.clone();
        }
        m
    };
    push_message(&s.mock, live(json!({"drid": "d-far", "dcount": 0})));
    let t = obs.wait_timeline("the row", |t| row(t, "m-disc").is_some());
    let first = row(&t, "m-disc").unwrap().clone();
    let d = first.discussion.unwrap();
    assert_eq!((d.rid.as_str(), d.messages, d.last_ms), ("d-far", 0, None));
    push_message(
        &s.mock,
        live(
            json!({"drid": "d-far", "dcount": 2, "dlm": {"$date": T0 + 5}, "_updatedAt": {"$date": T0 + 9_000_001}}),
        ),
    );
    let t = obs.wait_timeline("the count", |t| {
        row(t, "m-disc")
            .and_then(|r| r.discussion.as_ref())
            .is_some_and(|d| d.messages == 2)
    });
    let next = row(&t, "m-disc").unwrap();
    assert_ne!(next.revision, first.revision);
    push_message(
        &s.mock,
        live(json!({"_updatedAt": {"$date": T0 + 9_000_002}})),
    );
    obs.wait_timeline("the deletion", |t| {
        row(t, "m-disc").is_some_and(|r| r.discussion.is_none())
    });

    r.writes.rooms.lock().unwrap().push(doc("d-far", "Talk"));
    let target = RoomTarget::Room {
        rid: "d-far".into(),
    };
    let far = open_target(&s.account, target, &RoomRec::new()).unwrap();
    assert!(far.snapshot().header.join.is_some());
}
