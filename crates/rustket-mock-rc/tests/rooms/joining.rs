//! Rooms joined and made: what each does to the records, what the sockets
//! hear, what is refused, the answers on command and the lists, and the same
//! in the scene `find` through the facade.

use rustket_ffi::{NewRoom, Refusal, Room, RoomTarget, SendAvailability, SendOptions};

use super::changes::{of_message, of_room};
use super::people::{bare, plain, thrown};
use super::reading::{Raw, list};
use super::sending::{Socket, names};
use super::*;

const PARTY: &str = "demo-garden-party";
const GATED: &str = "demo-greenhouse";
const CODE: &str = "tulip-42";

/// The subscription, then the room.
fn inserted(rid: &str) -> [String; 2] {
    [
        format!("notify-user subscriptions-changed inserted {rid}-sub"),
        format!("notify-user rooms-changed inserted {rid}"),
    ]
}

/// What a schema says of a body.
fn unfit(what: &str) -> [Value; 3] {
    [json!(what), json!("invalid-params"), Value::Null]
}

impl Program {
    /// A server of `find` whose sockets hear before the answer comes.
    fn findable(&self) -> (u64, Raw) {
        let (id, url) = self.server("find");
        self.echo(id, "before");
        (id, Raw::new(&url))
    }

    /// The code and whether it was done, of every `rooms.join`.
    fn codes(&self, id: u64) -> Vec<(Value, bool)> {
        let of = |v: &Value| (v["code"].clone(), v["done"] == true);
        self.listed(id, "joins").iter().map(of).collect()
    }
}

#[test]
fn who_joins_a_room_is_in_it() {
    let p = Program::start();
    let (id, raw) = p.findable();
    let mut socket = Socket::new(&p, id, &raw);
    let before = raw.info(PARTY);
    let room = raw.done("rooms.join", &json!({"roomId": PARTY}))["room"].clone();
    assert_eq!(room, raw.info(PARTY));
    let more = |key: &str| room[key].as_u64().unwrap() - before[key].as_u64().unwrap();
    assert_eq!([more("usersCount"), more("msgs")], [1, 1]);
    // The line is no last message.
    assert_eq!(room["lastMessage"], before["lastMessage"]);
    assert_eq!(raw.last_line(PARTY)[..2], ["uj", "maya"]);
    let sub = raw.sub(PARTY);
    let marks = ["open", "alert", "unread", "userMentions", "groupMentions"];
    assert_eq!(
        marks.map(|key| sub[key].clone()),
        [json!(true), json!(true), json!(1), json!(1), json!(0)]
    );
    assert!(sub.get("ls").is_none());
    assert_eq!(
        (&sub["name"], &sub["u"]["username"]),
        (&json!("garden-party"), &json!("maya"))
    );
    assert!(ms(sub["ts"].as_str().unwrap()) >= ms("2026-12-21T12:00:00Z"));
    let events = socket.heard();
    let after = [of_message(PARTY, "uj"), of_room(PARTY)];
    assert_eq!(names(&events), [inserted(PARTY), after].concat());
    assert!(raw.members(PARTY).contains(&"maya".to_owned()));

    // Once more nothing changes.
    let again = raw.done("rooms.join", &json!({"roomName": "garden-party"}));
    assert_eq!(again["room"], room);
    assert_eq!(names(&socket.heard()), [""; 0]);
    assert_eq!(raw.sub(PARTY), sub);

    // It is a room like any other: in the lists, written in and read.
    let rooms = list(&raw.ok("rooms.get")["update"]);
    assert!(rooms.iter().any(|one| one["_id"] == PARTY));
    p.room(
        id,
        &format!("do=message&rid={PARTY}&from=otto&text=Welcome"),
    );
    let sent = json!({"message": {"_id": "first", "rid": PARTY, "msg": "Thank you"}});
    raw.done("chat.sendMessage", &sent);
    raw.done("subscriptions.read", &json!({"rid": PARTY}));
    assert_eq!(raw.sub(PARTY)["unread"], 0);

    // A discussion and a team have lines of their own.
    for (rid, line) in [("demo-benches", "ut"), ("demo-orchard", "ujt")] {
        raw.done("rooms.join", &json!({"roomId": rid}));
        assert_eq!(raw.last_line(rid)[0], line);
    }
    assert_eq!(raw.sub("demo-benches")["prid"], PARTY);

    // Nothing was done for who was in the room already.
    let of = |v: &Value| (v["rid"].clone(), v["done"] == true);
    let joins: Vec<_> = p.listed(id, "joins").iter().map(of).collect();
    let expected = [
        (PARTY, true),
        (PARTY, false),
        ("demo-benches", true),
        ("demo-orchard", true),
    ];
    assert_eq!(joins, expected.map(|(rid, done)| (json!(rid), done)));
}

#[test]
fn who_left_can_join_again() {
    let p = Program::start();
    let (id, raw) = p.findable();
    p.room(id, "do=remove&rid=demo-garden");
    assert_eq!(raw.sub("demo-garden"), Value::Null);
    let removed = |raw: &Raw| {
        let since = "2026-12-21T12:00:00.000Z";
        let answer = raw.ok(&format!("subscriptions.get?updatedSince={since}"));
        list(&answer["remove"]).len()
    };
    assert_eq!(removed(&raw), 1);
    raw.done("rooms.join", &json!({"roomId": "demo-garden"}));
    assert_eq!(raw.sub("demo-garden")["open"], true);
    assert_eq!(removed(&raw), 0, "the id is that of a live one again");
}

#[test]
fn a_join_is_refused_as_the_server_does() {
    let p = Program::start();
    let (id, raw) = p.findable();
    let mut socket = Socket::new(&p, id, &raw);
    let join = |body: Value| raw.refused("rooms.join", &body);
    let gated = |code: &str| join(json!({"roomId": GATED, "joinCode": code}));
    let required = thrown("Code required", "error-code-required", "joinRoom");
    let invalid = thrown("Invalid code", "error-code-invalid", "joinRoom");
    assert_eq!(join(json!({"roomId": GATED})), required);
    assert_eq!(gated(""), required);
    assert_eq!(gated("TULIP-42"), invalid);
    assert_eq!(raw.sub(GATED), Value::Null);

    let not_allowed = thrown("Not allowed", "error-not-allowed", "joinRoom");
    for rid in ["demo-safe", "demo-dm-leo"] {
        assert_eq!(join(json!({"roomId": rid})), not_allowed, "{rid}");
    }
    let unknown = "The required \"roomId\" or \"roomName\" param provided does not match any \
                   channel";
    for body in [json!({"roomId": "none"}), json!({"roomName": "none"})] {
        assert_eq!(join(body), plain(unknown, "error-room-not-found"));
    }
    let archived = plain("The channel, pond, is archived", "error-room-archived");
    assert_eq!(join(json!({"roomId": "demo-pond"})), archived);
    for body in [
        json!({}),
        json!({"roomId": ""}),
        json!({"roomId": PARTY, "roomName": "garden-party"}),
        json!({"roomId": PARTY, "code": "x"}),
        json!({"roomId": PARTY, "joinCode": {}}),
    ] {
        assert_eq!(join(body), unfit("must match exactly one schema in oneOf"));
    }
    assert_eq!(names(&socket.heard()), [""; 0]);

    // The right one lets in, and is asked for again.
    raw.done("rooms.join", &json!({"roomId": GATED, "joinCode": CODE}));
    assert_eq!(join(json!({"roomId": GATED})), required);
    // One where none is asked for is no matter.
    raw.done("rooms.join", &json!({"roomId": PARTY, "joinCode": CODE}));

    let joins = p.listed(id, "joins");
    let code = |n: usize| (joins[n]["code"].clone(), joins[n]["done"] == true);
    assert_eq!(code(0), (json!("none"), false));
    assert_eq!(code(1), (json!("none"), false));
    assert_eq!(code(2), (json!("wrong"), false));
    let last = joins.len() - 3;
    assert_eq!(code(last), (json!("right"), true));
    assert_eq!(code(last + 1), (json!("none"), false));
    assert_eq!(code(last + 2), (Value::Null, true));
    let told = json!(joins).to_string().to_lowercase();
    assert!(!told.contains("tulip"), "no code in the list");

    // Nobody has `view-c-room` in the other scenes.
    let raw = Raw::new(&p.server("people").1);
    let body = json!({"roomId": "demo-outside"});
    assert_eq!(raw.refused("rooms.join", &body), not_allowed);
    raw.done("rooms.join", &json!({"roomId": "demo-people"}));
}

#[test]
fn a_room_is_made() {
    let p = Program::start();
    let (id, raw) = p.findable();
    let mut socket = Socket::new(&p, id, &raw);
    let body = json!({"name": "meadow", "members": ["otto", "leo", "nobody", "maya"],
                      "readOnly": true, "extraData": {"topic": "H\u{e4}y", "broadcast": false,
                                                      "encrypted": false}});
    let room = raw.done("channels.create", &body)["channel"].clone();
    let rid = "demo-meadow";
    assert_eq!(room, raw.info(rid));
    let fields = [
        "_id",
        "broadcast",
        "default",
        "encrypted",
        "fname",
        "msgs",
        "name",
        "ro",
        "sysMes",
        "t",
        "topic",
        "ts",
        "u",
        "usersCount",
    ];
    for key in fields {
        assert!(room.get(key).is_some(), "{key}");
    }
    assert_eq!(room["u"]["username"], "maya");
    let of = ["_id", "t", "fname", "topic", "ro", "usersCount", "msgs"].map(|k| room[k].clone());
    let expected = json!([rid, "c", "meadow", "H\u{e4}y", true, 3, 0]);
    assert_eq!(json!(of), expected);
    // No line says so.
    assert_eq!(raw.messages(rid), [Value::Null; 0]);
    let sub = raw.sub(rid);
    let marks = ["open", "alert", "unread"].map(|key| sub[key].clone());
    assert_eq!(marks, [json!(true), json!(false), json!(0)]);
    assert!(sub["ls"].is_string());
    assert_eq!(raw.roles(rid), json!({"maya": ["owner"]}));
    let mut members = raw.members(rid);
    members.sort();
    assert_eq!(members, ["leo", "maya", "otto"]);
    assert_eq!(names(&socket.heard()), inserted(rid));

    // A broadcast is read-only, whatever was said.
    let body = json!({"name": "Hill.top_1", "extraData": {"broadcast": true, "encrypted": true}});
    let room = raw.done("groups.create", &body)["group"].clone();
    let of = ["t", "ro", "broadcast", "encrypted", "usersCount"].map(|key| room[key].clone());
    assert_eq!(json!(of), json!(["p", true, true, true, 1]));
    assert!(room.get("topic").is_none());

    // It can be written in and renamed like any other.
    p.room(id, &format!("do=message&rid={rid}&from=leo&text=Hello"));
    assert_eq!(raw.messages(rid).len(), 1);

    let without = |v: &Value| {
        let mut v = v.clone();
        v.as_object_mut().unwrap().remove("atMs").unwrap();
        v
    };
    let made: Vec<_> = p.listed(id, "made").iter().map(without).collect();
    assert_eq!(
        made,
        [
            json!({"what": "channel", "rid": rid, "name": "meadow", "readOnly": true,
                   "members": ["otto", "leo", "nobody", "maya"], "encrypted": false,
                   "topicLength": 3, "done": true}),
            json!({"what": "group", "rid": "demo-Hill.top_1", "name": "Hill.top_1",
                   "readOnly": false, "members": [], "encrypted": true, "topicLength": 0,
                   "done": true}),
        ]
    );
}

#[test]
fn a_new_room_is_refused_as_the_server_does() {
    let p = Program::start();
    let (id, raw) = p.findable();
    let channel = |body: &Value| raw.refused("channels.create", body);
    let named = |name: &str| channel(&json!({"name": name}));
    let of = |kind: &str, text: &str, name: &str| {
        [
            json!(format!("{text} [{kind}]")),
            json!(kind),
            json!({"function": "RocketChat.getValidRoomName", "channel_name": name}),
        ]
    };
    for name in ["garden", "safe-keys"] {
        let text = format!("A channel with name '{name}' exists");
        let expected = of("error-duplicate-channel-name", &text, name);
        assert_eq!(named(name), expected);
        assert_eq!(
            raw.refused("groups.create", &json!({"name": name})),
            expected
        );
    }
    for name in ["pond", "harvest"] {
        let text = format!("There's an archived channel with name {name}");
        let expected = of("error-archived-duplicate-name", &text, name);
        assert_eq!(named(name), expected);
    }
    for (name, shown) in [
        ("two words", "two words"),
        ("Admin", "Admin"),
        ("<b>", "&lt;b&gt;"),
        ("b\u{e9}b\u{e9}", "b\u{e9}b\u{e9}"),
    ] {
        let text = format!("{shown} is not a valid room name.");
        assert_eq!(named(name), of("error-invalid-room-name", &text, shown));
    }
    assert_eq!(named(""), bare("Param \"name\" is required"));
    assert_eq!(
        raw.refused("groups.create", &json!({"name": ""})),
        bare("Body param \"name\" is required")
    );
    assert_eq!(
        named("  "),
        [
            json!("Invalid name [error-invalid-name]"),
            json!("error-invalid-name"),
            json!({"function": "RocketChat.createRoom"})
        ]
    );
    for (body, what) in [
        (json!({}), "must have required property 'name'"),
        (json!({"name": "x", "members": "otto"}), "must be array"),
        (json!({"name": "x", "readOnly": "yes"}), "must be boolean"),
        (
            json!({"name": "x", "extraData": {"topic": {}}}),
            "must be string",
        ),
    ] {
        assert_eq!(channel(&body), unfit(what));
    }
    channel(&json!({"name": "x", "extraData": {"teamId": "demo-orchard-team"}}));
    assert!(
        p.listed(id, "made")
            .iter()
            .all(|v| v["done"] == false && v["rid"].is_null())
    );

    // Nobody has the permission in the other scenes; the two say it in
    // different words.
    let raw = Raw::new(&p.server("people").1);
    let body = json!({"name": "meadow"});
    let refused = raw.post("channels.create", &body).unwrap();
    assert_eq!(
        refused,
        (403, json!({"success": false, "error": "unauthorized"}))
    );
    assert_eq!(
        raw.refused("groups.create", &body),
        thrown("Not allowed", "error-not-allowed", "createPrivateGroup")
    );
}

#[test]
fn no_two_rooms_have_one_id() {
    let p = Program::start();
    let (_, raw) = p.findable();
    let channel = |name: &str| {
        let made = raw.done("channels.create", &json!({"name": name}));
        made["channel"]["_id"].as_str().unwrap().to_owned()
    };
    let direct = |name: &str| {
        let made = raw.done("im.create", &json!({"username": name}));
        made["room"]["rid"].as_str().unwrap().to_owned()
    };
    // In either order.
    let first = channel("dm-otto");
    let otto = [first, direct("otto")];
    let first = direct("wren");
    let wren = [channel("dm-wren"), first];
    for [channel, direct] in [otto, wren] {
        assert_ne!(channel, direct);
        for (rid, t) in [(&channel, "c"), (&direct, "d")] {
            assert_eq!(raw.info(rid)["t"], t, "{rid}");
            let sub = raw.sub(rid);
            assert_eq!((&sub["t"], &sub["rid"]), (&json!(t), &json!(rid)));
            assert_eq!(sub["_id"], format!("{rid}-sub"));
        }
    }
    assert_eq!(direct("otto"), direct("otto"));
}

#[test]
fn somebody_whose_account_is_off_is_counted_but_not_listed() {
    let p = Program::start();
    let (_, raw) = p.findable();
    let body = json!({"name": "shed", "members": ["edwin", "otto"]});
    raw.done("channels.create", &body);
    assert_eq!(raw.info("demo-shed")["usersCount"], 3);
    assert_eq!(raw.members("demo-shed"), ["maya", "otto"]);

    // Two of whom one is off cannot write to each other, three can.
    for (names, closed) in [("edwin", true), ("otto", false), ("edwin,otto", false)] {
        let made = raw.done("im.create", &json!({"usernames": names}));
        let room = raw.info(made["room"]["rid"].as_str().unwrap());
        assert_eq!(room["ro"], closed, "{names}");
        assert_eq!(room["reactWhenReadOnly"] == false, closed, "{names}");
    }
    let members = raw.ok("im.members?roomId=demo-dm-edwin");
    assert_eq!(
        (&members["total"], &members["members"][0]["username"]),
        (&json!(1), &json!("maya"))
    );
}

#[test]
fn joins_and_new_rooms_are_answered_on_command() {
    let p = Program::start();
    let (id, raw) = p.findable();
    let raw = Arc::new(raw);
    type Ask = fn(&Raw, u32) -> Option<(u16, Value)>;
    let asks: [(&str, &str, Ask); 3] = [
        ("join", "joins", |raw, n| {
            raw.post(
                "rooms.join",
                &json!({"roomId": format!("demo-plot-{n:02}")}),
            )
        }),
        ("new-room", "made", |raw, n| {
            raw.post("channels.create", &json!({"name": format!("new-{n}")}))
        }),
        ("new-room", "made", |raw, n| {
            raw.post("groups.create", &json!({"name": format!("group-{n}")}))
        }),
    ];
    let mut listed = [0, 0];
    for (on, list, ask) in asks {
        let listed = &mut listed[usize::from(on == "new-room")];
        let done = || p.listed(id, list).pop().unwrap()["done"] == true;
        // One that fails does nothing: the next of the same name is the first.
        for (how, status) in [
            ("cut", None),
            ("error", Some(500)),
            ("refused", Some(400)),
            ("limit", Some(429)),
        ] {
            p.answer(id, on, how);
            assert_eq!(ask(&raw, 1).map(|(status, _)| status), status, "{on} {how}");
            *listed += 1;
            assert_eq!(p.listed(id, list).len(), *listed, "{on} {how}");
            assert!(!done(), "{on} {how}");
        }
        assert_eq!(ask(&raw, 1).unwrap().0, 200);
        p.answer(id, on, "lost");
        assert_eq!(ask(&raw, 2), None);
        assert!(done(), "{on} lost");
        *listed += 2;
        // Held it is done at once, and broken off it stays so.
        for (n, end) in [(3, "ok"), (4, "cut")] {
            p.answer(id, on, "hold");
            let held = {
                let raw = raw.clone();
                std::thread::spawn(move || ask(&raw, n))
            };
            *listed += 1;
            wait("the request", || p.listed(id, list).len() == *listed);
            wait("what it does", done);
            assert!(!held.is_finished());
            p.answer(id, on, end);
            assert_eq!(join(held).is_some(), end == "ok", "{on} {end}");
        }
        p.answer(id, on, "ok");
        let path = format!("/__mock/answer?id={id}&on={on}&how=not-found");
        assert_eq!(p.call("POST", &path).0, 400);
    }
    for rid in ["demo-plot-02", "demo-plot-04", "demo-new-4", "demo-group-4"] {
        assert!(raw.sub(rid).is_object(), "{rid}");
    }
}

impl App {
    fn join_room(&self, room: &Arc<Room>, code: Option<&str>) -> Result<(), FfiError> {
        let (room, code) = (room.clone(), code.map(str::to_owned));
        on_app(async move { room.join(code).await })
    }

    fn create(&self, room: NewRoom) -> Result<String, FfiError> {
        let a = self.account.clone();
        on_app(async move { a.create_room(room).await })
    }
}

/// What the app asked for that the mock does not have. Its session asks for the
/// workspace's own statuses too, in every scene. A POST is asked again with an
/// empty body, so this comes last in a test; a sign-out is left out.
pub fn unknown(p: &Program, id: u64, url: &str) -> Vec<String> {
    let (_, who) = sign_in(url);
    let all = list(&p.ok("GET", &format!("/__mock/requests?id={id}")));
    let text = |v: &Value| v.as_str().unwrap().to_owned();
    let mut asked: Vec<_> = all
        .iter()
        .map(|r| {
            let path = format!("{}?{}", text(&r["path"]), text(&r["query"]));
            (text(&r["method"]), path)
        })
        .collect();
    asked.sort();
    asked.dedup();
    assert!(asked.iter().any(|(method, _)| method == "POST"));
    let headers = [(who[0].0, who[0].1.as_str()), (who[1].0, who[1].1.as_str())];
    let missing = |(method, path): &(String, String)| {
        path.starts_with("/api/")
            && !path.contains("custom-user-status.list")
            && !path.starts_with("/api/v1/logout")
            && http(url, method, path, &headers, "{}").unwrap().0 == 404
    };
    let asked = asked.into_iter().filter(missing);
    asked
        .map(|(method, path)| format!("{method} {path}"))
        .collect()
}

#[test]
fn the_app_looks_into_a_room_and_joins_it() {
    let p = Program::start();
    let (id, url) = p.server("find");
    let (app, _) = App::listed(&url);
    let room = app.open(PARTY);
    assert_eq!(room.snapshot().rows.len(), 12);
    let header = room.snapshot().header;
    assert_eq!(header.send, SendAvailability::NotJoined);
    assert!(!header.join.unwrap().code_required);

    let room = app.open(GATED);
    assert!(room.snapshot().header.join.unwrap().code_required);
    let wrong = FfiError::Refused {
        refusal: Refusal::WrongJoinCode,
    };
    assert_eq!(app.join_room(&room, Some("wrong")), Err(wrong));
    assert_eq!(room.snapshot().header.send, SendAvailability::NotJoined);
    assert_eq!(app.join_room(&room, Some(CODE)), Ok(()));
    wait("the composer", || {
        room.snapshot().header.send == SendAvailability::Allowed
    });
    app.wait_row("the room in the list", GATED, |_| true);
    let sent = room.clone();
    on_app(async move { sent.send("Hello".into(), SendOptions::default()).await }).unwrap();
    wait("the message", || {
        p.sent(id).iter().any(|m| m["stored"] == true)
    });
    assert_eq!(
        p.codes(id),
        [(json!("wrong"), false), (json!("right"), true)]
    );

    // By a name, and to somebody new; a read-only one stays so.
    let name = "gazette".to_owned();
    let room = app.target(RoomTarget::Name { name }).unwrap();
    assert_eq!(app.join_room(&room, None), Ok(()));
    wait("the composer", || {
        room.snapshot().header.send == SendAvailability::ReadOnly
    });
    let username = "otto".to_owned();
    let room = app.target(RoomTarget::User { username }).unwrap();
    wait("the composer", || {
        room.snapshot().header.send == SendAvailability::Allowed
    });
    let username = "edwin".to_owned();
    let room = app.target(RoomTarget::User { username }).unwrap();
    wait("the composer", || {
        room.snapshot().header.send == SendAvailability::ReadOnly
    });
    let usernames = vec!["wren".to_owned(), "barnaby".to_owned()];
    app.target(RoomTarget::Users { usernames }).unwrap();
    app.wait_row("the group", "demo-dm-barnaby-wren", |_| true);

    assert_eq!(unknown(&p, id, &url), [""; 0]);
}

#[test]
fn the_app_makes_a_room() {
    let p = Program::start();
    let (id, url) = p.server("find");
    let (app, _) = App::listed(&url);
    let new = |private: bool, name: &str| NewRoom {
        private,
        name: name.to_owned(),
        topic: Some("Hay".into()),
        members: vec!["otto".into()],
        read_only: false,
        broadcast: false,
        encrypted: false,
    };
    for (private, name) in [(false, "meadow"), (true, "brook")] {
        let rid = app.create(new(private, name)).unwrap();
        assert_eq!(rid, format!("demo-{name}"));
        app.wait_row("the room in the list", &rid, |_| true);
        let header = app.open(&rid).snapshot().header;
        assert_eq!(header.send, SendAvailability::Allowed);
        assert_eq!(header.topic.as_deref(), Some("Hay"));
    }
    let taken = FfiError::Refused {
        refusal: Refusal::NameTaken,
    };
    assert_eq!(app.create(new(false, "pond")), Err(taken));
    p.answer(id, "new-room", "limit");
    let error = app.create(new(false, "later")).unwrap_err();
    assert!(
        matches!(
            error,
            FfiError::RateLimited {
                retry_after_ms: Some(0..=2_000)
            }
        ),
        "{error:?}"
    );
    let done: Vec<_> = p
        .listed(id, "made")
        .iter()
        .map(|v| v["done"] == true)
        .collect();
    assert_eq!(done, [true, true, false, false]);
    assert_eq!(unknown(&p, id, &url), [""; 0]);

    // One that is not there is seen.
    let gone = Raw::new(&url).post("rooms.createDiscussion", &json!({}));
    assert_eq!(gone.unwrap().0, 404);
    let path = "POST /api/v1/rooms.createDiscussion?";
    assert_eq!(unknown(&p, id, &url), [path]);
}
