//! What a started server holds. `demo` is the invented workspace of
//! `dev/seed-demo.sh`: pictures of it are public, so nothing real goes in.

use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};

use crate::mock_rc::{MockRc, Reply, Request, fixture};

type Setup = fn(&MockRc);

const SCENES: [(&str, Setup); 4] = [
    // The mock's own defaults.
    ("fixtures", |_| {}),
    ("demo", demo),
    ("empty", empty),
    ("wrong-password", wrong_password),
];

pub fn names() -> impl Iterator<Item = &'static str> {
    SCENES.iter().map(|(name, _)| *name)
}

/// A new server with the scene `name`; `None` when there is no such scene.
pub fn start(name: &str) -> Option<MockRc> {
    let (_, setup) = SCENES.iter().find(|(n, _)| *n == name)?;
    let mock = MockRc::start();
    setup(&mock);
    Some(mock)
}

/// Signed in, no rooms.
fn empty(mock: &MockRc) {
    rooms_and_subscriptions(mock, vec![], vec![]);
}

/// The first sign-in is refused, the next ones succeed.
fn wrong_password(mock: &MockRc) {
    mock.push_login(Reply::fixture(401, "login_unauthorized.json"));
}

fn rooms_and_subscriptions(mock: &MockRc, rooms: Vec<Value>, subscriptions: Vec<Value>) {
    for (path, update) in [
        ("/api/v1/rooms.get", rooms),
        ("/api/v1/subscriptions.get", subscriptions),
    ] {
        let body = json!({"update": update, "remove": [], "success": true});
        mock.route("GET", path, Reply::json(200, body));
    }
}

struct User {
    username: &'static str,
    name: &'static str,
}

const MAYA: User = user("maya", "Maya Chen");
const LEO: User = user("leo", "Leo Fischer");
const PRIYA: User = user("priya", "Priya Raman");
const TOMAS: User = user("tomas", "Tomás Novak");
const INES: User = user("ines", "Inês Duarte");
const SAM: User = user("sam", "Sam Okafor");

const fn user(username: &'static str, name: &'static str) -> User {
    User { username, name }
}

impl User {
    fn id(&self) -> String {
        format!("demo-{}", self.username)
    }

    fn json(&self) -> Value {
        json!({"_id": self.id(), "username": self.username, "name": self.name})
    }
}

enum Place {
    /// A channel (`c`) or private group (`p`) of so many members.
    Room(&'static str, &'static str, usize),
    /// Maya's direct messages with this user.
    Direct(User),
}

struct Last<'a> {
    from: User,
    at: &'a str,
    text: &'a str,
}

fn demo(mock: &MockRc) {
    use Place::{Direct, Room};
    mock.set_user(&MAYA.id());
    // The signed-in user, in the shape of the fixtures.
    let mut me: Value = serde_json::from_str(&fixture("me.json")).unwrap_or_default();
    me["_id"] = json!(MAYA.id());
    me["username"] = json!(MAYA.username);
    me["name"] = json!(MAYA.name);
    me["email"] = json!("maya@demo.rustket.local");
    me["emails"] = json!([{"address": "maya@demo.rustket.local", "verified": true}]);
    me["avatarUrl"] = json!(format!("{}/avatar/maya", mock.url()));
    let mut login: Value = serde_json::from_str(&fixture("login_success.json")).unwrap_or_default();
    login["data"]["userId"] = json!(MAYA.id());
    login["data"]["me"] = me.clone();
    mock.route("GET", "/api/v1/me", Reply::json(200, me));
    mock.route("POST", "/api/v1/login", Reply::json(200, login));
    // Encryption is off, as on the dev server: the encrypted room is shown as
    // one, and no error about keys the mock does not have. Said, not left out:
    // the core takes a missing `E2E_Enable` as settings not loaded yet.
    for (id, value) in [
        ("E2E_Enable", json!(false)),
        ("Site_Name", json!("Rustket Demo")),
        ("Site_Url", json!(mock.url())),
        ("UI_Use_Real_Name", json!(true)),
    ] {
        mock.set_setting(id, value);
    }

    let last = |from, at, text| Last { from, at, text };
    // Fixed times: two runs give the same pictures. The last column is what
    // differs from a plain read subscription.
    let list = [
        (
            Room("c", "engineering", 6),
            last(
                SAM,
                "2026-12-21T09:41:00.000Z",
                "Heads-up: the staging database is in maintenance tonight at 22:00 UTC.",
            ),
            json!({"f": true}),
        ),
        (
            Room("c", "design", 6),
            last(
                INES,
                "2026-12-21T09:32:00.000Z",
                "Love the outline weight. Can we get a 16 px variant?",
            ),
            // The default `Unread_Count`: a plain message marks a channel
            // unread without a number.
            json!({"alert": true}),
        ),
        (
            Room("c", "releases", 6),
            last(
                LEO,
                "2026-12-21T09:15:00.000Z",
                "@maya the changelog is ready for review",
            ),
            json!({"alert": true, "unread": 1, "userMentions": 1}),
        ),
        (
            Room("c", "random", 6),
            last(TOMAS, "2026-12-20T11:50:00.000Z", "Count me in"),
            json!({"disableNotifications": true}),
        ),
        (
            Room("p", "platform-team", 4),
            last(TOMAS, "2026-12-20T15:20:00.000Z", ""),
            json!({"encrypted": true}),
        ),
        (
            Direct(PRIYA),
            last(
                MAYA,
                "2026-12-21T08:55:00.000Z",
                "Anytime. The new layout reads much better.",
            ),
            json!({}),
        ),
        (
            Direct(LEO),
            last(
                LEO,
                "2026-12-19T16:05:00.000Z",
                "Got a minute to pair on the thread panel?",
            ),
            json!({}),
        ),
    ];
    let (rooms, subscriptions): (Vec<_>, Vec<_>) = list
        .iter()
        .map(|(place, last, more)| rows(place, last, more))
        .unzip();
    let messages: Vec<Value> = rooms.iter().map(|r| r["lastMessage"].clone()).collect();
    rooms_and_subscriptions(mock, rooms, subscriptions);

    // The defaults would answer another workspace's messages and sign-in
    // buttons. A room holds its last message only.
    mock.route_fn("GET", "/api/v1/rooms.history", move |r: &Request| {
        let rid = r.query_param("roomId").unwrap_or_default();
        let own: Vec<_> = messages.iter().filter(|m| m["rid"] == rid).collect();
        Reply::json(200, json!({"messages": own, "success": true}))
    });
    let none = json!({"result": {"updated": [], "deleted": []}, "success": true});
    mock.route("GET", "/api/v1/chat.syncMessages", Reply::json(200, none));
    // A second apart: the app orders messages of one time by their random ids.
    let count = AtomicU32::new(0);
    mock.route_fn("POST", "/api/v1/chat.sendMessage", move |r: &Request| {
        let n = count.fetch_add(1, Ordering::Relaxed);
        let at = format!("2026-12-21T10:{:02}:{:02}.000Z", n / 60 % 60, n % 60);
        let sent = &r.json()["message"];
        let last = Last {
            from: MAYA,
            at: &at,
            text: sent["msg"].as_str().unwrap_or_default(),
        };
        let mut m = message(sent["rid"].as_str().unwrap_or_default(), &last, false);
        merge(&mut m, sent);
        Reply::json(200, json!({"message": m, "success": true}))
    });
    let none = json!({"services": [], "success": true});
    mock.route("GET", "/api/v1/settings.oauth", Reply::json(200, none));
}

/// The rows of `rooms.get` and `subscriptions.get`, in the shapes of
/// `rooms_get.json` and `subscriptions_get.json`; `more` goes over the
/// subscription's.
fn rows(place: &Place, last: &Last, more: &Value) -> (Value, Value) {
    const CREATED: &str = "2026-12-01T08:00:00.000Z";
    let encrypted = more["encrypted"] == true;
    let (rid, mut room, names) = match place {
        Place::Room(t, name, members) => {
            let rid = format!("demo-{name}");
            let room = json!({"t": t, "name": name, "fname": name, "usersCount": members,
                              "u": TOMAS.json(), "encrypted": encrypted});
            (rid, room, json!({"t": t, "name": name, "fname": name}))
        }
        Place::Direct(with) => {
            let rid = format!("demo-dm-{}", with.username);
            let room = json!({"t": "d", "usersCount": 2, "uids": [MAYA.id(), with.id()],
                              "usernames": [MAYA.username, with.username]});
            let names = json!({"t": "d", "name": with.username, "fname": with.name});
            (rid, room, names)
        }
    };
    let common = json!({"_id": rid, "msgs": 1, "ts": CREATED, "lm": last.at, "_updatedAt": last.at,
                        "ro": false, "default": false, "sysMes": true,
                        "lastMessage": message(&rid, last, encrypted)});
    merge(&mut room, &common);
    let mut sub = json!({"_id": format!("{rid}-sub"), "rid": rid, "u": MAYA.json(), "open": true,
                         "alert": false, "unread": 0, "userMentions": 0, "groupMentions": 0,
                         "ts": CREATED, "ls": last.at, "_updatedAt": last.at});
    merge(&mut sub, &names);
    merge(&mut sub, more);
    if sub["alert"] == true {
        sub["ls"] = json!(CREATED);
    }
    (room, sub)
}

fn message(rid: &str, last: &Last, encrypted: bool) -> Value {
    let mut m = json!({"_id": format!("{rid}-last"), "rid": rid, "msg": last.text, "ts": last.at,
                       "u": last.from.json(), "_updatedAt": last.at,
                       "mentions": [], "channels": [], "urls": []});
    if encrypted {
        // Zeroes: nobody has a key for it.
        m["t"] = json!("e2e");
        m["content"] = json!({"algorithm": "rc.v2.aes-sha2",
                              "ciphertext": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
                              "iv": "AAAAAAAAAAAAAAAA",
                              "kid": "00000000-0000-4000-8000-000000000000"});
        return m;
    }
    let text = |t: &str| json!({"type": "PLAIN_TEXT", "value": t});
    let mut line = Vec::new();
    let mut rest = last.text;
    if let Some(after) = rest.strip_prefix("@maya") {
        line.push(json!({"type": "MENTION_USER", "value": text("maya")}));
        let mut maya = MAYA.json();
        maya["type"] = json!("user");
        m["mentions"] = json!([maya]);
        rest = after;
    }
    line.push(text(rest));
    m["md"] = json!([{"type": "PARAGRAPH", "value": line}]);
    m
}

fn merge(into: &mut Value, from: &Value) {
    for (k, v) in from.as_object().into_iter().flatten() {
        into[k] = v.clone();
    }
}
