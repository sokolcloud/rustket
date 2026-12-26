//! What the composer suggests while the user types (`Room.suggest`,
//! `apply_suggestion`) against the mock server of `support/mock_rc.rs`, with
//! the rooms of `support/rooms.rs`: the triggers at a cursor in UTF-16
//! units, the two passes, the kept members and commands, the server's
//! additions, cancellation, sign-out, suspension and the bounds.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use rustket_ffi::{
    FfiError, PresenceStatus, Room, RoomKind, SuggestIcon, SuggestKind, Suggestions,
    apply_suggestion, suggest_delay_ms,
};
use serde_json::{Value, json};
use support::account::*;
use support::details::{IM_MEMBERS_PATH, MEMBERS_PATH, asked, page};
use support::find::{DM_JONAS, Scripted, extra_rooms, serve_rooms};
use support::mock_rc::{Gate, MockRc, Reply, WAIT};
use support::rooms::*;

const USERS_PATH: &str = "/api/v1/users.autocomplete";
const ROOMS_PATH: &str = "/api/v1/rooms.autocomplete.channelAndPrivate";
const COMMANDS_PATH: &str = "/api/v1/commands.list";

/// The routes of this slice: each an empty answer unless a test queued
/// its answers.
struct Routes {
    members: Arc<Scripted>,
    im_members: Arc<Scripted>,
    users: Arc<Scripted>,
    rooms: Arc<Scripted>,
    commands: Arc<Scripted>,
}

fn items(list: Vec<Value>) -> Reply {
    Reply::json(200, json!({"items": list, "success": true}))
}

impl Routes {
    fn install(mock: &MockRc) -> Self {
        let get = |path: &str, default: Reply| Scripted::install(mock, "GET", path, default);
        Self {
            members: get(MEMBERS_PATH, page("members", Vec::new())),
            im_members: get(IM_MEMBERS_PATH, page("members", Vec::new())),
            users: get(USERS_PATH, items(Vec::new())),
            rooms: get(ROOMS_PATH, items(Vec::new())),
            commands: get(COMMANDS_PATH, page("commands", commands())),
        }
    }
}

/// The server's commands: one for admins only, one for whoever may create
/// a channel, two for everyone, one of an app.
fn commands() -> Vec<Value> {
    vec![
        json!({"command": "leave", "clientOnly": false}),
        json!({"command": "archive", "permission": "archive-room",
               "description": "Archive"}),
        json!({"command": "gimme", "params": "your_message_optional",
               "description": "Slash_Gimme_Description"}),
        json!({"command": "create", "permission": ["create-c", "create-p"],
               "params": "#channel"}),
        // Not suggested: `run_command` does not run it.
        json!({"command": "cpoll", "appId": "app-poll"}),
    ]
}

/// `@all` for the room's owners, `@here` for every user; the commands'
/// permissions.
fn permissions(mock: &MockRc) {
    let list: Vec<Value> = [
        ("mention-all", json!(["admin", "owner"])),
        ("mention-here", json!(["admin", "user"])),
        ("archive-room", json!(["admin"])),
        ("create-c", json!(["admin", "user"])),
    ]
    .into_iter()
    .map(|(id, roles)| json!({"_id": id, "roles": roles, "_updatedAt": iso(T0)}))
    .collect();
    mock.route(
        "GET",
        "/api/v1/permissions.listAll",
        Reply::json(200, json!({"update": list, "remove": [], "success": true})),
    );
}

/// The server's custom emoji: `smirk_parrot`, also named `parrot_smiling`.
fn custom_emoji(mock: &MockRc) {
    mock.route(
        "GET",
        "/api/v1/emoji-custom.list",
        Reply::json(
            200,
            json!({"emojis": {"update": [{"_id": "e1", "name": "smirk_parrot",
                   "aliases": ["parrot_smiling"], "extension": "gif", "etag": "t1"}],
                   "remove": []}, "success": true}),
        ),
    );
}

/// A signed-in account with the rooms of `support::rooms` (the user owns
/// [`MAIN`]), the permissions, the custom emoji and the routes.
fn setup_suggest(name: &str) -> (Setup, Routes) {
    setup_suggest_with(name, |_, _| {})
}

/// [`setup_suggest`] with `extra` run on the subscriptions and the rooms
/// before the login.
fn setup_suggest_with(
    name: &str,
    extra: impl FnOnce(&mut Vec<Value>, &mut Vec<Value>),
) -> (Setup, Routes) {
    let s = setup_with(name, |mock| {
        permissions(mock);
        custom_emoji(mock);
        let (subs, mut all) = extra_rooms();
        let mut subs: Vec<Value> = subs
            .into_iter()
            .map(|mut s| {
                if s["rid"] == MAIN {
                    s["roles"] = json!(["owner"]);
                }
                s
            })
            .collect();
        extra(&mut subs, &mut all);
        serve_rooms(mock, subs, all);
    });
    let routes = Routes::install(&s.mock);
    (s, routes)
}

fn suggest(
    room: &Arc<Room>,
    text: &str,
    cursor: u32,
    ask_server: bool,
) -> Result<Option<Suggestions>, FfiError> {
    let (r, t) = (room.clone(), text.to_owned());
    call(
        "suggest",
        async move { r.suggest(t, cursor, ask_server).await },
    )
}

/// The suggestions with the cursor at the end of `text`.
fn at_end(room: &Arc<Room>, text: &str, ask_server: bool) -> Option<Suggestions> {
    suggest(room, text, units(text), ask_server).unwrap()
}

fn units(s: &str) -> u32 {
    u32::try_from(s.encode_utf16().count()).unwrap()
}

fn inserts(s: &Suggestions) -> Vec<&str> {
    s.items.iter().map(|i| i.insert.as_str()).collect()
}

/// The requests of this slice's routes so far.
fn slice_requests(mock: &MockRc) -> usize {
    mock.requests()
        .iter()
        .filter(|r| {
            [
                MEMBERS_PATH,
                IM_MEMBERS_PATH,
                USERS_PATH,
                ROOMS_PATH,
                COMMANDS_PATH,
            ]
            .contains(&r.path.as_str())
        })
        .count()
}

fn member(id: &str, username: &str, name: &str) -> Value {
    json!({"_id": id, "username": username, "name": name, "status": "online"})
}

/// The members of the tests: ranked by the core, `bob` and `carol` (whose
/// name starts with "Bo") before `xbob`, which only contains it.
fn members() -> Vec<Value> {
    vec![
        member("u-xbob", "xbob", "X"),
        member("u-alice", "alice", "Alice"),
        member("u-carol", "carol", "Bo Carol"),
        member(BOB, "bob", "Bob Builder"),
    ]
}

/// Each trigger at a cursor in the middle of a text with an emoji and a
/// Cyrillic word before it: the token's offsets in UTF-16 units; a cursor
/// inside a surrogate pair moved back; no trigger; `/` only at the start.
#[test]
fn triggers_at_a_cursor_in_utf16_units() {
    let (s, _routes) = setup_suggest("suggest-triggers");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let head = "😀 Привет ";
    let start = units(head);
    assert_eq!(start, 10);
    for (token, kind) in [
        ("@al", SuggestKind::User),
        ("#mai", SuggestKind::Room),
        (":smi", SuggestKind::Emoji),
    ] {
        let text = format!("{head}{token}xy and more");
        // The cursor after the token's third character; the token ends
        // with its word.
        let got = suggest(&room, &text, start + 3, false).unwrap().unwrap();
        assert_eq!(got.kind, kind, "{token}");
        assert_eq!((got.start, got.end), (start, start + units(token) + 2));
    }
    let main = at_end(&room, &format!("{head}#mai"), false).unwrap();
    assert_eq!(inserts(&main), ["#main"]);
    let all = at_end(&room, &format!("{head}@al"), false).unwrap();
    assert_eq!(inserts(&all), ["@all"]);
    // Inside the pair after `@al`: moved back to its start.
    let got = suggest(&room, "@al😀", 4, false).unwrap().unwrap();
    assert_eq!((got.kind, got.start, got.end), (SuggestKind::User, 0, 5));
    assert_eq!(inserts(&got), ["@all"]);
    // Inside the pair at the start: no token before the cursor.
    assert_eq!(suggest(&room, "😀@al", 1, false), Ok(None));
    assert_eq!(suggest(&room, "Привет мир", 3, false), Ok(None));
    assert_eq!(suggest(&room, "", 0, false), Ok(None));
    // `:` needs two characters, `!` is a canned response's.
    assert_eq!(at_end(&room, "a :s", false), None);
    assert_eq!(at_end(&room, "!hi", false), None);
    // `/` only at the very start of the text.
    let cmd = at_end(&room, "/ar", false).unwrap();
    assert_eq!((cmd.kind, cmd.start, cmd.end), (SuggestKind::Command, 0, 3));
    assert_eq!(at_end(&room, "😀 /ar", false), None);
    assert_eq!(at_end(&room, " /ar", false), None);
    room.detach();
}

/// The local answer with nothing loaded: `pending`, and the members' load
/// started once, not once per call; after it the same call ranks the
/// members as the core ranks them (the user left out) and offers `@all`
/// and `@here` by the room's rule, as the account names people.
#[test]
fn the_members_load_once_and_rank() {
    let (s, routes) = setup_suggest("suggest-members");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.members.push(page("members", members()).held(&gate));
    for _ in 0..3 {
        let first = at_end(&room, "hi @bo", false).unwrap();
        assert!(first.pending);
        assert!(first.items.is_empty(), "{first:?}");
    }
    s.mock.wait_request(|r| r.is("GET", MEMBERS_PATH));
    assert_eq!(asked(&s.mock, MEMBERS_PATH), 1);
    assert_eq!(
        support::details::last_param(&s.mock, MEMBERS_PATH, "count").as_deref(),
        Some("100")
    );
    gate.open();
    wait_until("the members kept", || {
        !at_end(&room, "hi @bo", false).unwrap().items.is_empty()
    });
    let got = at_end(&room, "hi @bo", false).unwrap();
    assert!(got.pending, "the server may add people");
    assert_eq!(inserts(&got), ["@carol", "@bob", "@xbob"]);
    let bob = &got.items[1];
    assert_eq!(bob.title, "bob");
    assert_eq!(bob.subtitle.as_deref(), Some("@bob"));
    match &bob.icon {
        SuggestIcon::User { avatar_url, status } => {
            assert!(avatar_url.ends_with("/avatar/bob?size=128"), "{avatar_url}");
            assert_eq!(*status, PresenceStatus::Online);
        }
        other => panic!("{other:?}"),
    }
    // A bare `@`: the owner's `@all`, then `@here`, then the members.
    let bare = at_end(&room, "@", false).unwrap();
    assert_eq!(inserts(&bare), ["@all", "@here", "@xbob", "@carol", "@bob"]);
    assert_eq!(bare.items[0].icon, SuggestIcon::Broad);
    // Not an owner in QUIET: `@here` only (its members load now).
    let quiet = open(&s.account, QUIET, &RoomRec::new()).unwrap();
    assert_eq!(inserts(&at_end(&quiet, "@", false).unwrap()), ["@here"]);
    // Real names: the title is the name.
    let mut prefs = s.rk.room_list_prefs();
    prefs.real_names = Some(true);
    s.rk.set_room_list_prefs(prefs);
    wait_until("real names", || {
        at_end(&room, "hi @bo", false).unwrap().items[1].title == "Bob Builder"
    });
    // QUIET's load goes on in the background.
    wait_until("QUIET's members asked", || {
        asked(&s.mock, MEMBERS_PATH) == 2
    });
    quiet.detach();
    room.detach();
}

/// With `ask_server`: the server's users after the room's, without the ones
/// listed already, cut to ten; one request; `pending` false. The rooms of
/// the server after the account's own, with their kind and avatar.
#[test]
fn ask_server_merges_the_servers_answer() {
    let (s, routes) = setup_suggest("suggest-merge");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    routes.members.push(page("members", members()));
    let mut found = vec![member(BOB, "bob", "Bob Builder")];
    found.extend((0..12).map(|i| member(&format!("u-b{i}"), &format!("bo{i:02}"), "")));
    routes.users.push(items(found));
    let got = at_end(&room, "@bo", true).unwrap();
    assert!(!got.pending);
    assert_eq!(
        inserts(&got),
        [
            "@carol", "@bob", "@xbob", "@bo00", "@bo01", "@bo02", "@bo03", "@bo04", "@bo05",
            "@bo06"
        ]
    );
    assert_eq!(asked(&s.mock, USERS_PATH), 1);
    let selector = support::details::last_param(&s.mock, USERS_PATH, "selector").unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&selector).unwrap()["term"],
        "bo"
    );
    // Rooms: the account's `other`, then the server's `otters`.
    routes.rooms.push(items(vec![
        json!({"_id": OTHER, "name": "other", "t": "c"}),
        json!({"_id": "r-otters", "name": "otters", "t": "p"}),
    ]));
    let local = at_end(&room, "#ot", false).unwrap();
    assert!(local.pending);
    assert_eq!(inserts(&local), ["#other"]);
    let got = at_end(&room, "#ot", true).unwrap();
    assert!(!got.pending);
    assert_eq!(inserts(&got), ["#other", "#otters"]);
    match &got.items[1].icon {
        SuggestIcon::Room { kind, avatar_url } => {
            assert_eq!(*kind, RoomKind::Private);
            assert!(avatar_url.ends_with("/avatar/room/r-otters?size=128"));
        }
        other => panic!("{other:?}"),
    }
    match &got.items[0].icon {
        SuggestIcon::Room { kind, avatar_url } => {
            assert_eq!(*kind, RoomKind::Channel);
            assert!(avatar_url.ends_with("/avatar/room/r-other?size=128"));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(asked(&s.mock, ROOMS_PATH), 1);
    // Emoji ask the server nothing.
    let before = slice_requests(&s.mock);
    assert!(!at_end(&room, ":smi", true).unwrap().pending);
    assert_eq!(slice_requests(&s.mock), before);
    room.detach();
}

/// A cancelled `ask_server` call (Kotlin) ends at once and drops its query;
/// the members' load it waited for goes on, and a later local call has the
/// members.
#[test]
fn a_cancelled_call_stops_its_query_and_its_wait() {
    let (s, routes) = setup_suggest("suggest-cancel");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.members.push(page("members", members()).held(&gate));
    routes.users.push(Reply::hang());
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let r = room.clone();
    let thread = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async move {
                tokio::select! {
                    _ = r.suggest("@bo".into(), 3, true) => panic!("the call ended"),
                    _ = stop_rx => {}
                }
            });
    });
    s.mock.wait_request(|r| r.is("GET", USERS_PATH));
    s.mock.wait_request(|r| r.is("GET", MEMBERS_PATH));
    assert_eq!(s.mock.abandoned(), 0);
    stop_tx.send(()).unwrap();
    join_within(thread);
    wait_until("the query closed", || s.mock.abandoned() == 1);
    gate.open();
    wait_until("the members kept", || {
        at_end(&room, "@bo", false).unwrap().items.len() == 3
    });
    assert_eq!(asked(&s.mock, MEMBERS_PATH), 1);
    room.detach();
}

/// A failed members' load: the waiting call answers what there is; the
/// load is not asked again at every keystroke, only after the retry pause
/// (15 seconds); an empty list the server answered is kept for the
/// members' five minutes.
#[test]
fn a_failed_members_load_waits_for_its_pause() {
    let (s, routes) = setup_suggest("suggest-members-failed");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes
        .members
        .push(Reply::json(500, json!({"success": false, "error": "boom"})).held(&gate));
    routes
        .users
        .push(items(vec![member("u-dora", "bodo", "Dora")]));
    let (tx, rx) = std::sync::mpsc::channel();
    let r = room.clone();
    std::thread::spawn(move || {
        let _ = tx.send(suggest(&r, "@bo", 3, true));
    });
    s.mock.wait_request(|r| r.is("GET", USERS_PATH));
    // The query answered; the call waits for the load.
    assert!(rx.recv_timeout(Duration::from_millis(300)).is_err());
    gate.open();
    let got = rx.recv_timeout(WAIT).unwrap().unwrap().unwrap();
    assert!(!got.pending);
    assert_eq!(inserts(&got), ["@bodo"]);
    for _ in 0..3 {
        assert!(at_end(&room, "@bo", false).unwrap().items.is_empty());
    }
    assert_eq!(asked(&s.mock, MEMBERS_PATH), 1);
    // Tried again after the retry pause, not before.
    s.account
        .advance_reading_clock_for_tests(Duration::from_secs(14));
    at_end(&room, "@bo", false).unwrap();
    assert_eq!(asked(&s.mock, MEMBERS_PATH), 1);
    routes.members.push(page("members", Vec::new()));
    routes.users.push(items(Vec::new()));
    s.account
        .advance_reading_clock_for_tests(Duration::from_secs(2));
    // Starts the load and waits for it.
    let got = at_end(&room, "@bo", true).unwrap();
    assert!(got.items.is_empty());
    assert_eq!(asked(&s.mock, MEMBERS_PATH), 2);
    // An empty list the server answered is kept for the members' time to
    // live.
    routes.members.push(page("members", members()));
    s.account
        .advance_reading_clock_for_tests(Duration::from_secs(299));
    // With `ask_server`: it would wait for a load that started.
    at_end(&room, "@bo", true).unwrap();
    assert_eq!(asked(&s.mock, MEMBERS_PATH), 2);
    s.account
        .advance_reading_clock_for_tests(Duration::from_secs(2));
    at_end(&room, "@bo", false).unwrap();
    wait_until("the members kept", || {
        at_end(&room, "@bo", false).unwrap().items.len() == 3
    });
    assert_eq!(asked(&s.mock, MEMBERS_PATH), 3);
    room.detach();
}

/// The commands: loaded the first time a `/` asks; an empty list counts as
/// failed (the server's Apps-Engine still loading) and is asked again only
/// after the desktop's 15 seconds; the user sees only the commands they may
/// run, by name, with their texts, the server's i18n keys apart.
#[test]
fn commands_by_permission_and_their_retry_pause() {
    let (s, routes) = setup_suggest("suggest-commands");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    routes.commands.push(page("commands", Vec::new()));
    let first = at_end(&room, "/", false).unwrap();
    assert!(first.pending && first.items.is_empty());
    let waited = at_end(&room, "/", true).unwrap();
    assert!(!waited.pending && waited.items.is_empty());
    assert_eq!(asked(&s.mock, COMMANDS_PATH), 1);
    let again = at_end(&room, "/", false).unwrap();
    assert!(!again.pending);
    s.account
        .advance_reading_clock_for_tests(Duration::from_secs(14));
    assert!(!at_end(&room, "/", false).unwrap().pending);
    assert_eq!(asked(&s.mock, COMMANDS_PATH), 1);
    s.account
        .advance_reading_clock_for_tests(Duration::from_secs(2));
    let got = at_end(&room, "/", true).unwrap();
    assert_eq!(asked(&s.mock, COMMANDS_PATH), 2);
    assert_eq!(inserts(&got), ["/create", "/gimme", "/leave"]);
    assert_eq!(got.items[0].title, "/create #channel");
    assert_eq!(got.items[0].icon, SuggestIcon::Command);
    // The server's i18n keys apart from the texts to show.
    assert_eq!(got.items[1].title, "/gimme");
    assert_eq!(
        got.items[1].hint_key.as_deref(),
        Some("your_message_optional")
    );
    assert_eq!(got.items[1].subtitle, None);
    assert_eq!(
        got.items[1].subtitle_key.as_deref(),
        Some("Slash_Gimme_Description")
    );
    assert_eq!(got.items[2].subtitle, None);
    let le = at_end(&room, "/LE", false).unwrap();
    assert!(!le.pending);
    assert_eq!(inserts(&le), ["/leave"]);
    room.detach();
}

/// Emoji: the server's own first, with their picture; one found by another
/// of its names says which; the Unicode ones with their glyph. No request.
#[test]
fn emoji_with_the_servers_own_first() {
    let (s, _routes) = setup_suggest("suggest-emoji");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    wait_until("the custom emoji", || {
        at_end(&room, ":smi", false)
            .unwrap()
            .items
            .first()
            .is_some_and(|i| i.insert == ":smirk_parrot:")
    });
    let got = at_end(&room, "say :smi", false).unwrap();
    assert_eq!(got.kind, SuggestKind::Emoji);
    assert!(!got.pending);
    assert_eq!(got.items.len(), 10);
    match &got.items[0].icon {
        SuggestIcon::CustomEmoji { url } => {
            assert!(
                url.ends_with("/emoji-custom/smirk_parrot.gif?etag=t1"),
                "{url}"
            );
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(got.items[0].title, ":smirk_parrot:");
    assert_eq!(got.items[0].subtitle, None);
    let smile = got
        .items
        .iter()
        .find(|i| i.insert == ":smile:")
        .expect(":smile:");
    assert_eq!(
        smile.icon,
        SuggestIcon::Emoji {
            glyph: "😄".into()
        }
    );
    let alias = at_end(&room, ":parrot_s", false).unwrap();
    assert_eq!(inserts(&alias), [":smirk_parrot:"]);
    assert_eq!(alias.items[0].subtitle.as_deref(), Some(":parrot_smiling:"));
    room.detach();
}

/// Nothing where the composer may not send (`send` refuses it): a
/// read-only channel, an encrypted group (no `/` either); nothing is asked.
#[test]
fn nothing_where_the_composer_may_not_send() {
    let (s, _routes) = setup_suggest("suggest-refused");
    let before = slice_requests(&s.mock);
    for rid in [RO, ENC] {
        let room = open(&s.account, rid, &RoomRec::new()).unwrap();
        for text in ["@b", "/", "#ma", ":smi"] {
            assert_eq!(at_end(&room, text, false), None, "{rid} {text}");
            assert_eq!(at_end(&room, text, true), None, "{rid} {text}");
        }
        room.detach();
    }
    assert_eq!(slice_requests(&s.mock), before);
    // After `detach`.
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    room.detach();
    assert_eq!(suggest(&room, "@b", 2, false), Err(FfiError::UnknownRoom));
}

/// A direct message's members come from `im.members`, as the desktop asks
/// them (`rooms.membersOrderedByRole` refuses direct rooms).
#[test]
fn a_direct_message_asks_its_members_by_its_type() {
    let (s, routes) = setup_suggest("suggest-dm");
    let room = open(&s.account, DM_JONAS, &RoomRec::new()).unwrap();
    routes.im_members.push(page(
        "members",
        vec![member("7j72ZLvMHKiAeuv9k", "jonas", "Jonas Berg")],
    ));
    let got = at_end(&room, "@jo", true).unwrap();
    assert_eq!(inserts(&got), ["@jonas"]);
    let r = s.mock.requests_to("GET", IM_MEMBERS_PATH).pop().unwrap();
    assert_eq!(r.query_param("roomId").as_deref(), Some(DM_JONAS));
    assert_eq!(r.query_param("count").as_deref(), Some("100"));
    assert_eq!(asked(&s.mock, MEMBERS_PATH), 0);
    room.detach();
}

/// A thread's handle suggests for the thread's room.
#[test]
fn a_thread_suggests_for_its_room() {
    let (s, _threads) = thread_setup("suggest-thread");
    let routes = Routes::install(&s.mock);
    routes.members.push(page("members", members()));
    let thread = open_thread(&s.account, THREADS, &mid(THREADS, 0), &RoomRec::new()).unwrap();
    let got = at_end(&thread, "@bo", true).unwrap();
    assert_eq!(inserts(&got), ["@carol", "@bob", "@xbob"]);
    let asked_rid = support::details::last_param(&s.mock, MEMBERS_PATH, "roomId");
    assert_eq!(asked_rid.as_deref(), Some(THREADS));
    thread.detach();
}

/// The bounds: a hostile members list (more than asked, a huge name, a
/// user name and an id longer than an id may be, bidi controls) is kept
/// bounded and shown cut; a text over 1 MiB and a token over 256
/// characters answer `None`.
#[test]
fn suggestions_are_bounded() {
    let (s, routes) = setup_suggest("suggest-bounds");
    let mut prefs = s.rk.room_list_prefs();
    prefs.real_names = Some(true);
    s.rk.set_room_list_prefs(prefs);
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let mut list = vec![
        member("u-huge", "zhuge", &format!("Z{}", "x".repeat(100_000))),
        member("u-long", &format!("z{}", "l".repeat(300)), "Long"),
        member(&"i".repeat(300), "zid", "Id"),
        member("u-bidi", "zbidi", "Z\u{202e}evil"),
    ];
    list.extend((0..200).map(|i| member(&format!("u-{i}"), &format!("zz{i:03}"), "")));
    routes.members.push(page("members", list));
    let got = at_end(&room, "@z", true).unwrap();
    assert_eq!(got.items.len(), 10);
    let huge = &got.items[0];
    assert_eq!(huge.insert, "@zhuge");
    assert_eq!(huge.title.chars().count(), 300);
    assert!(huge.title.ends_with('…'));
    assert_eq!(got.items[1].insert, "@zbidi");
    assert_eq!(got.items[1].title, "Zevil");
    // The long user name and the long id are not there; the members past
    // the first hundred are not kept.
    assert!(at_end(&room, "@zid", false).unwrap().items.is_empty());
    assert!(at_end(&room, "@zl", false).unwrap().items.is_empty());
    assert_eq!(
        inserts(&at_end(&room, "@zz09", false).unwrap()),
        [
            "@zz090", "@zz091", "@zz092", "@zz093", "@zz094", "@zz095", "@zz096", "@zz097"
        ]
    );
    let over = format!("@z {}", "x".repeat(1024 * 1024));
    assert_eq!(suggest(&room, &over, 2, false), Ok(None));
    let long = format!("@{}", "z".repeat(256));
    assert_eq!(at_end(&room, &long, false), None);
    assert!(at_end(&room, &long[..256], false).is_some());
    room.detach();
}

/// A sign-out answers a waiting call at once: one whose query runs and one
/// parked for the commands' load.
#[test]
fn a_sign_out_ends_the_waiting_calls() {
    let (s, routes) = setup_suggest("suggest-signout");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    routes.members.push(Reply::hang());
    routes.users.push(Reply::hang());
    routes.commands.push(Reply::hang());
    let (tx, rx) = std::sync::mpsc::channel();
    for text in ["@bo", "/"] {
        let (r, tx) = (room.clone(), tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(suggest(&r, text, units(text), true));
        });
    }
    s.mock.wait_request(|r| r.is("GET", USERS_PATH));
    s.mock.wait_request(|r| r.is("GET", COMMANDS_PATH));
    let a = s.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    assert_eq!(rx.recv_timeout(WAIT), Ok(Err(FfiError::NotSignedIn)));
    assert_eq!(rx.recv_timeout(WAIT), Ok(Err(FfiError::NotSignedIn)));
}

/// A call parked for one room's members is not answered when another
/// room's load ends first.
#[test]
fn a_call_waits_for_its_own_rooms_load() {
    let (s, routes) = setup_suggest("suggest-two-rooms");
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let quiet = open(&s.account, QUIET, &RoomRec::new()).unwrap();
    let gate = Gate::new();
    routes.members.push(page("members", members()).held(&gate));
    routes
        .members
        .push(page("members", vec![member("u-q", "quinn", "Q")]));
    let (tx, rx) = std::sync::mpsc::channel();
    let m = main.clone();
    std::thread::spawn(move || {
        let _ = tx.send(suggest(&m, "@bo", 3, true));
    });
    s.mock.wait_request(|r| r.is("GET", USERS_PATH));
    s.mock.wait_request(|r| r.is("GET", MEMBERS_PATH));
    // QUIET's load ends while MAIN's runs.
    wait_until("QUIET's members", || {
        inserts(&at_end(&quiet, "@q", false).unwrap()) == ["@quinn"]
    });
    assert!(
        rx.recv_timeout(Duration::from_millis(300)).is_err(),
        "answered before its own load"
    );
    gate.open();
    let got = rx.recv_timeout(WAIT).unwrap().unwrap().unwrap();
    assert_eq!(inserts(&got), ["@carol", "@bob", "@xbob"]);
    main.detach();
    quiet.detach();
}

/// The members of at most 64 rooms are kept: at the 65th room's store the
/// oldest goes (it loads again), the others stay.
#[test]
fn the_members_of_at_most_sixty_four_rooms_are_kept() {
    let rids: Vec<String> = (0..65).map(|i| format!("r-k{i:02}")).collect();
    let more = rids.clone();
    let (s, _routes) = setup_suggest_with("suggest-65", move |subs, all| {
        for rid in &more {
            subs.push(sub(rid, "c", 0, None));
            all.push(room(rid, "c", json!({})));
        }
    });
    let handles: Vec<Arc<Room>> = rids
        .iter()
        .map(|rid| open(&s.account, rid, &RoomRec::new()).unwrap())
        .collect();
    for (i, h) in handles.iter().enumerate() {
        // Waits for the room's load.
        assert!(at_end(h, "@", true).is_some());
        assert_eq!(asked(&s.mock, MEMBERS_PATH), i + 1);
    }
    at_end(&handles[64], "@", true).unwrap();
    at_end(&handles[1], "@", true).unwrap();
    assert_eq!(asked(&s.mock, MEMBERS_PATH), 65);
    at_end(&handles[0], "@", true).unwrap();
    assert_eq!(asked(&s.mock, MEMBERS_PATH), 66);
    for h in handles {
        h.detach();
    }
}

/// A query in flight when the app is suspended answers `NotConnected` and
/// its request is dropped.
#[test]
fn a_suspension_stops_a_query_in_flight() {
    let (s, routes) = setup_suggest("suggest-suspend-query");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    routes.users.push(Reply::hang());
    let (tx, rx) = std::sync::mpsc::channel();
    let r = room.clone();
    std::thread::spawn(move || {
        let _ = tx.send(suggest(&r, "@bo", 3, true));
    });
    s.mock.wait_request(|r| r.is("GET", USERS_PATH));
    let abandoned = s.mock.abandoned();
    let rk = s.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
    assert_eq!(rx.recv_timeout(WAIT).unwrap(), Err(FfiError::NotConnected));
    wait_until("the query dropped", || s.mock.abandoned() > abandoned);
    s.rk.resume();
    room.detach();
}

/// A sign-out drops a load in flight and what is kept: after a new login
/// the members and the commands load again and the new lists show.
#[test]
fn a_sign_out_drops_the_loads_and_what_is_kept() {
    let (s, routes) = setup_suggest("suggest-relogin");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let quiet = open(&s.account, QUIET, &RoomRec::new()).unwrap();
    routes.members.push(page("members", members()));
    assert_eq!(at_end(&room, "@bo", true).unwrap().items.len(), 3);
    assert_eq!(at_end(&room, "/", true).unwrap().items.len(), 3);
    routes.members.push(Reply::hang());
    assert!(at_end(&quiet, "@bo", false).unwrap().pending);
    s.mock.wait_request(|r| {
        r.is("GET", MEMBERS_PATH) && r.query_param("roomId").as_deref() == Some(QUIET)
    });
    let abandoned = s.mock.abandoned();
    let a = s.account.clone();
    call("logout", async move { a.logout(false).await }).unwrap();
    wait_until("the held load dropped", || s.mock.abandoned() > abandoned);
    routes
        .members
        .push(page("members", vec![member("u-d", "bodo", "D")]));
    routes
        .commands
        .push(page("commands", vec![json!({"command": "leave"})]));
    sign_in(&s.account, &s.rec);
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    wait_until("the new members", || {
        inserts(&at_end(&room, "@bo", false).unwrap()) == ["@bodo"]
    });
    wait_until("the new commands", || {
        inserts(&at_end(&room, "/", false).unwrap()) == ["/leave"]
    });
    assert_eq!(asked(&s.mock, MEMBERS_PATH), 3);
    assert_eq!(asked(&s.mock, COMMANDS_PATH), 2);
    room.detach();
}

/// A room whose name is longer than a row shows takes none of the ten
/// places, also where it sorts first.
#[test]
fn a_long_room_name_takes_no_place() {
    let (s, _routes) = setup_suggest_with("suggest-long-room", |subs, all| {
        for i in 0..10 {
            let rid = format!("r-kb{i}");
            subs.push(sub(&rid, "c", 0, None));
            all.push(room(&rid, "c", json!({})));
        }
        let long = format!("ka{}", "a".repeat(300));
        let mut s = sub("r-klong", "c", 0, None);
        s["name"] = json!(long);
        s["fname"] = json!(long);
        subs.push(s);
        all.push(room("r-klong", "c", json!({"name": long, "fname": long})));
    });
    let main = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    let got = at_end(&main, "#k", false).unwrap();
    let want: Vec<String> = (0..10).map(|i| format!("#kb{i}")).collect();
    assert_eq!(inserts(&got), want);
    main.detach();
}

/// While the app is suspended the local answer works (`pending` false: the
/// server cannot be asked) and `ask_server` answers `NotConnected`, also
/// for a call that waited when the suspension came.
#[test]
fn a_suspension_ends_the_server_part() {
    let (s, routes) = setup_suggest("suggest-suspend");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    routes.commands.push(Reply::hang());
    let (tx, rx) = std::sync::mpsc::channel();
    let r = room.clone();
    std::thread::spawn(move || {
        let _ = tx.send(suggest(&r, "/", 1, true));
    });
    s.mock.wait_request(|r| r.is("GET", COMMANDS_PATH));
    let rk = s.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
    assert_eq!(rx.recv_timeout(WAIT), Ok(Err(FfiError::NotConnected)));
    let local = at_end(&room, "@a", false).unwrap();
    assert!(!local.pending);
    assert_eq!(inserts(&local), ["@all"]);
    assert_eq!(suggest(&room, "@a", 2, true), Err(FfiError::NotConnected));
    room.detach();
}

/// The text, the query and the names reach no log line, no error text and
/// no `Debug` output.
#[test]
fn texts_are_not_logged() {
    let logs = logs();
    let (s, routes) = setup_suggest("suggest-logs");
    let room = open(&s.account, MAIN, &RoomRec::new()).unwrap();
    routes.members.push(Reply::json(
        400,
        json!({"success": false, "error": "secret-members"}),
    ));
    routes.users.push(Reply::json(
        400,
        json!({"success": false, "error": "no secretquery"}),
    ));
    let got = at_end(&room, "say @secretquery", true).unwrap();
    assert!(!format!("{got:?}").contains("secret"));
    routes
        .users
        .push(items(vec![member("u-s", "secretname", "secret-real")]));
    let got = at_end(&room, "say @secretq", true).unwrap();
    assert_eq!(inserts(&got), ["@secretname"]);
    let debug = format!("{got:?}");
    assert!(!debug.contains("secret"), "{debug}");
    let e = apply_suggestion("a @secr".into(), 2, 7, "@secretname".into());
    assert!(!format!("{e:?}").contains("secret"));
    let lines = logs.flushed_since_start();
    let leaked: Vec<&String> = lines.iter().filter(|l| l.contains("secret")).collect();
    assert!(leaked.is_empty(), "{leaked:?}");
    room.detach();
}

/// `apply_suggestion`: the token replaced, a space added unless one
/// follows, the cursor after it, in UTF-16 units across an emoji and a
/// Cyrillic word; the pause the host waits.
#[test]
fn applying_a_suggestion() {
    let text = "😀 Привет @bo";
    let e = apply_suggestion(text.into(), 10, 13, "@bob".into());
    assert_eq!(e.text, "😀 Привет @bob ");
    assert_eq!(e.cursor, 15);
    let e = apply_suggestion("😀 @bo мир".into(), 3, 6, "@bob".into());
    assert_eq!(e.text, "😀 @bob мир");
    assert_eq!(e.cursor, 8);
    let e = apply_suggestion("/le".into(), 0, 3, "/leave".into());
    assert_eq!((e.text.as_str(), e.cursor), ("/leave ", 7));
    let e = apply_suggestion("x :smi y".into(), 2, 6, "😄".into());
    assert_eq!((e.text.as_str(), e.cursor), ("x 😄 y", 5));
    assert_eq!(suggest_delay_ms(), 250);
}
