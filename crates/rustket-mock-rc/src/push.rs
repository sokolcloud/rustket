//! Push notifications: the records of the devices' push tokens (`push.token`,
//! `push.info`; `api/v1/push.ts`, `services/push`) and the notifications the
//! push gateway makes for Apple of what happens in a room. Nothing is sent to
//! anybody: a test hands the answer to a simulator.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::answers::failure;
use crate::mock_rc::{MockRc, Reply, Request};
use crate::rows::User;

/// The payloads the gateway makes, by its own tests.
const GATEWAY: &str = include_str!("../../rustket-push-gateway/tests/fixtures/apns.json");

/// What the server says of its pushes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sends {
    On,
    /// `Push_enable` is off.
    Off,
    /// Through Rocket.Chat's own gateway.
    Official,
    /// Every request about pushes fails.
    Broken,
}

/// A device's record: one per token and app name, one per login.
struct Record {
    /// The login it belongs to.
    login: String,
    user: String,
    kind: String,
    value: String,
    app: String,
}

struct State {
    mock: MockRc,
    sends: Sends,
    records: Vec<Record>,
}

/// The pushes of one server.
#[derive(Clone)]
pub struct Push(Arc<Mutex<State>>);

/// A refusal of a request's body, as the API's schemas make it.
fn invalid(text: &str) -> Reply {
    Reply::json(
        400,
        json!({"success": false, "error": format!("{text} [invalid-params]"),
               "errorType": "invalid-params"}),
    )
}

fn done() -> Reply {
    Reply::json(200, json!({"success": true}))
}

impl Push {
    pub fn install(mock: &MockRc) -> Self {
        mock.set_setting("Push_enable", json!(true));
        // Random on a real server, one for each: here its address, which no
        // two servers that run share.
        mock.set_setting("uniqueID", json!(format!("mock-{}", mock.port())));
        let push = Self(Arc::new(Mutex::new(State {
            mock: mock.clone(),
            sends: Sends::On,
            records: vec![],
        })));
        type Answer = fn(&mut State, &Request) -> Reply;
        let routes: [(&str, &str, Answer); 3] = [
            ("GET", "/api/v1/push.info", |state, _| state.info()),
            ("POST", "/api/v1/push.token", State::register),
            ("DELETE", "/api/v1/push.token", State::remove),
        ];
        for (method, path, answer) in routes {
            let push = push.clone();
            mock.route_fn(method, path, move |r| {
                let mut state = push.lock();
                if state.sends == Sends::Broken {
                    return failure(500, "Internal server error");
                }
                answer(&mut state, r)
            });
        }
        push
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `GET /__mock/pushTokens`: the records, the oldest registration first.
    pub fn tokens(&self) -> Value {
        let mut state = self.lock();
        state.forget_ended();
        let rows = state.records.iter().map(|r| {
            let digits: String = r.value.chars().take(8).collect();
            json!({"user": r.user, "app": r.app, "kind": r.kind, "token": digits})
        });
        json!({"tokens": rows.collect::<Vec<_>>()})
    }

    /// `POST /__mock/pushServer`.
    pub fn set_server(&self, r: &Request) -> Result<Value, &'static str> {
        let sends = match r.query_param("state").as_deref() {
            Some("on") => Sends::On,
            Some("off") => Sends::Off,
            Some("official") => Sends::Official,
            Some("broken") => Sends::Broken,
            _ => return Err("state must be on, off, official or broken"),
        };
        let mut state = self.lock();
        state.sends = sends;
        let on = json!(sends != Sends::Off);
        if state.mock.setting("Push_enable").as_ref() != Some(&on) {
            state.mock.set_setting("Push_enable", on.clone());
            let args = json!(["updated", {"_id": "Push_enable", "value": on}]);
            let event = "public-settings-changed";
            state.mock.stream("stream-notify-all", event, args);
        }
        Ok(json!({}))
    }
}

impl State {
    /// A record goes with its login (`removeByUserIdExceptTokens`).
    fn forget_ended(&mut self) {
        let mock = &self.mock;
        self.records.retain(|r| mock.accepts_token(&r.login));
    }

    fn info(&self) -> Reply {
        Reply::json(
            200,
            json!({"pushGatewayEnabled": self.sends != Sends::Off,
                   "defaultPushGateway": self.sends == Sends::Official, "success": true}),
        )
    }

    fn register(&mut self, r: &Request) -> Reply {
        let body = r.json();
        let Some(members) = body.as_object() else {
            return invalid("must be object");
        };
        for (name, value) in members {
            if !["id", "type", "value", "appName", "voipToken"].contains(&name.as_str()) {
                return invalid("must NOT have additional properties");
            }
            if !value.is_string() {
                return invalid(&format!("must be string: {name}"));
            }
        }
        let field = |name: &str| members.get(name).and_then(Value::as_str);
        let (Some(kind), Some(value), Some(app)) =
            (field("type"), field("value"), field("appName"))
        else {
            return invalid("must have required property 'type', 'value' and 'appName'");
        };
        if !["gcm", "apn"].contains(&kind) {
            return invalid("must be equal to one of the allowed values");
        }
        if value.is_empty() || app.is_empty() {
            return invalid("must NOT have fewer than 1 characters");
        }
        self.forget_ended();
        let login = r.header("x-auth-token").unwrap_or_default().to_owned();
        let user = self.mock.user();
        // The login's earlier record goes, and one of another login with this
        // token and app is taken over (`registerPushToken`,
        // `removeDuplicateTokens`).
        self.records.retain(|old| {
            old.login != login && (old.kind != kind || old.value != value || old.app != app)
        });
        let id = format!("mock-push-{}", self.records.len() + 1);
        let answer = json!({"_id": id, "token": {kind: value}, "appName": app, "userId": user,
                            "enabled": true});
        self.records.push(Record {
            login,
            user,
            kind: kind.to_owned(),
            value: value.to_owned(),
            app: app.to_owned(),
        });
        Reply::json(200, json!({"result": answer, "success": true}))
    }

    fn remove(&mut self, r: &Request) -> Reply {
        let body = r.json();
        let Some(token) = body["token"].as_str().filter(|t| !t.is_empty()) else {
            return invalid("must have required property 'token'");
        };
        self.forget_ended();
        let (before, user) = (self.records.len(), self.mock.user());
        // Of the user, not of the login alone.
        self.records.retain(|r| r.value != token || r.user != user);
        if self.records.len() == before {
            return failure(404, "Resource not found");
        }
        done()
    }
}

/// What a push is about.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Message,
    Thread,
    Encrypted,
    /// Only the id of the message; `true`: also the room, as the gateway
    /// makes it of a push too large for Apple.
    IdOnly(bool),
    Call,
}

/// What a notification names.
pub struct Subject<'a> {
    /// The server's address.
    pub host: String,
    pub server_id: String,
    pub me: &'a User,
    pub from: &'a User,
    /// How the server writes the sender's name.
    pub shown: &'a str,
    pub rid: &'a str,
    /// The room's `t`.
    pub t: &'a str,
    /// The room's `name`; not of a direct message.
    pub room: &'a str,
    /// The room's name as people see it.
    pub title: &'a str,
    pub text: &'a str,
    /// The message; of a call the call.
    pub id: &'a str,
    pub tmid: &'a str,
    /// When the server made the push, by its clock (`createdAt`, `push.ts`).
    pub sent: DateTime<Utc>,
}

/// The payload the gateway's test `name` expects.
fn case(name: &str) -> Value {
    let cases: Value = serde_json::from_str(GATEWAY).unwrap_or_default();
    let mut cases = cases.as_array().into_iter().flatten();
    let case = cases.find(|c| c["name"] == name);
    case.map(|c| c["payload"].clone()).unwrap_or_default()
}

/// Gives a member that is there another value; the others stay out.
fn put(v: &mut Value, name: &str, value: &str) {
    if let Some(member) = v.get_mut(name) {
        *member = json!(value);
    }
}

/// The gateway's `sent`, of the push made at `at`.
fn put_sent(v: &mut Value, at: DateTime<Utc>) {
    put(v, "sent", &at.timestamp_millis().to_string());
}

/// The longest title and text, in UTF-16 units (`push.ts`).
const TITLE: usize = 65;
const TEXT: usize = 240;

/// The server's `truncateString`: the three dots count, and a pair of
/// surrogates can be cut in two.
fn cut(text: &str, max: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() <= max {
        return text.to_owned();
    }
    format!("{}...", String::from_utf16_lossy(&units[..max - 3]))
}

/// The server's number of a room, or of `<room>|<call>`
/// (`PushNotification.getNotificationId`): a hash over the UTF-16 units, the
/// last first.
fn number_of(server_id: &str, of: &str) -> i32 {
    let units: Vec<u16> = format!("{server_id}|{of}").encode_utf16().collect();
    let step = |hash: i32, unit: &u16| {
        (hash << 5)
            .wrapping_sub(hash)
            .wrapping_add(i32::from(*unit))
    };
    units.iter().rev().fold(0, step)
}

/// The gateway's case for `kind`: in a direct message, elsewhere.
fn case_of(kind: Kind, direct: bool) -> &'static str {
    match (kind, direct) {
        (Kind::Message, true) => "dm",
        (Kind::Message, false) => "mention",
        (Kind::Thread, _) => "thread",
        (Kind::Encrypted, true) => "encrypted-dm",
        (Kind::Encrypted, false) => "encrypted-group",
        (Kind::IdOnly(false), _) => "id-only-server",
        (Kind::IdOnly(true), _) => "id-only-gateway-encrypted",
        (Kind::Call, _) => "ringing",
    }
}

/// The notification for `kind`: the gateway's own case with these names, ids,
/// texts and this host.
pub fn notification(kind: Kind, of: &Subject) -> Value {
    let direct = of.t == "d";
    let mut payload = case(case_of(kind, direct));
    let number = match kind {
        // A ringing is a group of its own (`video-conference/service.ts`).
        Kind::Call => number_of(&of.server_id, &format!("{}|{}", of.rid, of.id)),
        _ => number_of(&of.server_id, of.rid),
    };
    let number = number.to_string();
    put(&mut payload, "userId", &of.me.id);
    put(&mut payload, "notId", &number);
    put(&mut payload["aps"], "thread-id", &number);
    put_sent(&mut payload, of.sent);
    let alert = &mut payload["aps"]["alert"];
    match kind {
        Kind::Message | Kind::Thread | Kind::Encrypted => {
            let room = format!("#{}", of.title);
            let title = if direct { of.shown } else { &room };
            put(alert, "title", &cut(title, TITLE));
            put(alert, "subtitle", of.shown);
            let line = format!("{}: {}", of.shown, of.text);
            let body = if direct { of.text } else { &line };
            put(alert, "body", &cut(body, TEXT));
        }
        Kind::Call => put(alert, "title", &format!("@{}", of.from.username)),
        // The server's sentence, or the phone's.
        Kind::IdOnly(_) => {}
    }
    let mut e: Value =
        serde_json::from_str(payload["ejson"].as_str().unwrap_or_default()).unwrap_or_default();
    for (name, value) in [
        ("host", format!("{}/", of.host).as_str()),
        ("rid", of.rid),
        ("type", of.t),
        ("name", of.room),
        ("messageId", of.id),
        ("callId", of.id),
        ("tmid", of.tmid),
        ("senderName", of.shown),
    ] {
        put(&mut e, name, value);
    }
    if let Some(sender) = e.get_mut("sender") {
        *sender = of.from.json();
    }
    put(&mut payload, "ejson", &e.to_string());
    payload
}

/// The administrator's test push, for `me`.
pub fn test_push(me: &User, sent: DateTime<Utc>) -> Value {
    let mut payload = case("test-push");
    put_sent(&mut payload, sent);
    put(&mut payload, "userId", &me.id);
    let title = format!("@{}", me.username);
    put(&mut payload["aps"]["alert"], "title", &title);
    payload
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::rows::{LEO, MAYA};

    /// Every member of `v` by its path, `ejson` read.
    fn members(v: &Value, at: &str, into: &mut BTreeSet<String>) {
        for (k, v) in v.as_object().into_iter().flatten() {
            let path = format!("{at}.{k}");
            let ejson = v.as_str().filter(|_| k == "ejson");
            members(
                &ejson.map_or(v.clone(), |e| serde_json::from_str(e).unwrap()),
                &path,
                into,
            );
            into.insert(path);
        }
    }

    fn all(v: &Value) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        members(v, "", &mut out);
        out
    }

    /// Every kind has exactly the members of the gateway's own payload, and
    /// nothing of the fixture's names, ids and host is left. Seen red with a
    /// member added, one left out and one not replaced.
    #[test]
    fn a_notification_has_the_members_of_the_gateways() {
        let kinds = [
            Kind::Message,
            Kind::Thread,
            Kind::Encrypted,
            Kind::IdOnly(false),
            Kind::IdOnly(true),
            Kind::Call,
        ];
        let sent = DateTime::from_timestamp_millis(1_600_000_000_123).unwrap();
        let mut made = vec![(test_push(&MAYA, sent), case("test-push"))];
        for kind in kinds {
            for t in ["d", "p"] {
                let of = Subject {
                    host: "http://127.0.0.1:41234".into(),
                    server_id: "s".into(),
                    me: &MAYA,
                    from: &LEO,
                    shown: "Leo Fischer",
                    rid: "demo-room",
                    t,
                    room: "design",
                    title: "design",
                    text: "hello",
                    id: "m1",
                    tmid: "m0",
                    sent,
                };
                let payload = notification(kind, &of);
                assert!(payload["ejson"].as_str().unwrap().contains(":41234/"));
                made.push((payload, case(case_of(kind, t == "d"))));
            }
        }
        for (payload, own) in &made {
            assert!(own.is_object());
            assert_eq!(all(payload), all(own));
            assert_eq!(payload["sent"], "1600000000123");
            let text = payload.to_string();
            for of_the_fixture in [
                "fake", "pushcap", "alice", "example", ":3000", "ZBxY7", "Er3h8", "6b238", "9AZkN",
                "secret",
            ] {
                assert!(!text.contains(of_the_fixture), "{text}");
            }
        }
    }

    /// The numbers are those of the server's `hash`, run in Node.
    #[test]
    fn the_rooms_number_is_the_servers() {
        assert_eq!(number_of("", ""), 124);
        assert_eq!(number_of("abc", "GENERAL"), 1_345_209_326);
        assert_eq!(number_of("mock-41234", "demo-dm-leo"), 1_343_916_461);
    }

    /// The gateway's cases are cut so by a real server (`long-text`,
    /// `lone-surrogate`). Seen red with the dots not counted.
    #[test]
    fn a_long_text_is_cut_as_the_server_cuts_it() {
        let whole = "L".repeat(TEXT);
        assert_eq!(cut(&whole, TEXT), whole);
        let long = case("long-text")["aps"]["alert"]["body"].clone();
        assert_eq!(json!(cut(&"L".repeat(300), TEXT)), long);
        let halved = format!("{}\u{1f600}{}", "x".repeat(236), "y".repeat(9));
        let expected = case("lone-surrogate")["aps"]["alert"]["body"].clone();
        assert_eq!(json!(cut(&halved, TEXT)), expected);
    }
}
