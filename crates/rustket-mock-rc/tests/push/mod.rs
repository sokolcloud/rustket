//! The records of the push tokens, the four answers of a server about its
//! notifications, and the notification of what happens in a room, read by the
//! facade as the iPhone's app reads it.

use rustket_ffi::{PushNote, PushNoteKind, PushStatus, PushTokenKind};

use super::*;

const APP: &str = "io.example.app.sandbox";

type Who = [(&'static str, String); 2];

/// A request about the caller's push token.
fn token_call(url: &str, method: &str, who: &Who, body: &Value) -> (u16, Value) {
    let headers = [(who[0].0, who[0].1.as_str()), (who[1].0, who[1].1.as_str())];
    let path = "/api/v1/push.token";
    let (status, body) = http(url, method, path, &headers, &body.to_string()).unwrap();
    (status, serde_json::from_str(&body).unwrap())
}

fn register(url: &str, who: &Who, kind: &str, value: &str) -> u16 {
    let body = json!({"type": kind, "value": value, "appName": APP});
    token_call(url, "POST", who, &body).0
}

impl Program {
    fn tokens(&self, id: u64) -> Vec<Value> {
        let all = self.ok("GET", &format!("/__mock/pushTokens?id={id}"));
        all["tokens"].as_array().unwrap().clone()
    }

    fn push_server(&self, id: u64, state: &str) {
        self.ok("POST", &format!("/__mock/pushServer?id={id}&state={state}"));
    }

    /// The answer of `push` with `query`.
    fn push(&self, id: u64, query: &str) -> Value {
        self.ok("POST", &format!("/__mock/push?id={id}&{query}"))
    }
}

impl App {
    fn token(&self, value: &str) {
        let (rk, value) = (self.rk.clone(), value.to_owned());
        on_app(async move {
            rk.set_push_token(PushTokenKind::Apns, value, APP.to_owned())
                .await
        })
        .unwrap();
    }

    fn wait_push(&self, status: PushStatus) {
        wait(&format!("{status:?}"), || {
            self.account.state().push.status == status
        });
    }

    fn note(&self, payload: &Value) -> PushNote {
        let note = self.rk.push_note_apple(payload.to_string());
        note.unwrap_or_else(|| panic!("no note: {payload}"))
    }

    fn new_session(&self) {
        let rk = self.rk.clone();
        on_app(async move { rk.suspend().await }).unwrap();
        self.rk.resume();
        self.wait_online();
    }
}

/// One record per token and app and one per login, the last to register
/// takes over; a record goes with its login, whoever ends it. Seen red with
/// the other login's record kept, and with `forget_ended` left out.
#[test]
fn a_token_has_one_record_and_goes_with_its_login() {
    let p = Program::start();
    let (id, url) = p.server("sign-in");
    let (first, second) = (sign_in(&url).1, sign_in(&url).1);
    let row = |kind: &str, token: &str| json!({"user": "demo-maya", "app": APP, "kind": kind, "token": token});
    assert_eq!(p.tokens(id), [json!(null); 0]);
    assert_eq!(register(&url, &first, "apn", "0123456789abcdef"), 200);
    assert_eq!(p.tokens(id), [row("apn", "01234567")]);
    assert_eq!(register(&url, &second, "gcm", "fedcba9876543210"), 200);
    assert_eq!(
        p.tokens(id),
        [row("apn", "01234567"), row("gcm", "fedcba98")]
    );
    // The same token of another login, then its own earlier one.
    assert_eq!(register(&url, &second, "apn", "0123456789abcdef"), 200);
    assert_eq!(p.tokens(id), [row("apn", "01234567")]);
    let logout = |who: &Who| {
        let headers = [(who[0].0, who[0].1.as_str()), (who[1].0, who[1].1.as_str())];
        http(&url, "POST", "/api/v1/logout", &headers, "")
            .unwrap()
            .0
    };
    assert_eq!(logout(&first), 200);
    assert_eq!(p.tokens(id).len(), 1, "it is the second's");
    assert_eq!(logout(&second), 200);
    assert!(p.tokens(id).is_empty());

    let third = sign_in(&url).1;
    let gone = json!({"token": "0123"});
    assert_eq!(token_call(&url, "DELETE", &third, &gone).0, 404);
    assert_eq!(register(&url, &third, "apn", "0123"), 200);
    assert_eq!(token_call(&url, "DELETE", &third, &gone).0, 200);
    assert!(p.tokens(id).is_empty());
    for bad in [
        json!({"value": "1", "appName": APP}),
        json!({"type": "apn", "value": "", "appName": APP}),
        json!({"type": "apn", "value": "1"}),
        json!({"type": "apns", "value": "1", "appName": APP}),
        json!({"type": "apn", "value": 1, "appName": APP}),
        json!({"type": "apn", "value": "1", "appName": APP, "x": "1"}),
        json!([]),
    ] {
        assert_eq!(token_call(&url, "POST", &third, &bad).0, 400, "{bad}");
    }
    assert_eq!(token_call(&url, "DELETE", &third, &json!({})).0, 400);
    assert_eq!(register(&url, &second, "apn", "1"), 401, "signed out");
    assert_eq!(register(&url, &third, "apn", "0123"), 200);
    p.ok("POST", &format!("/__mock/force-logout?id={id}"));
    assert!(p.tokens(id).is_empty());
}

/// Each state of `pushServer` brings the status it is there for. Seen red
/// with `push.info` never naming the default gateway.
#[test]
fn a_server_answers_about_its_notifications_on_command() {
    let p = Program::start();
    let (id, url) = p.server("sign-in");
    let app = App::new(&url);
    app.token("0123456789abcdef");
    assert_eq!(app.login("any"), SIGNED_IN);
    app.wait_push(PushStatus::Registered);
    assert_eq!(p.tokens(id).len(), 1);
    p.push_server(id, "off");
    app.wait_push(PushStatus::ServerOff);
    p.push_server(id, "official");
    app.new_session();
    app.wait_push(PushStatus::OfficialGateway);
    wait("the token's removal", || p.tokens(id).is_empty());
    p.push_server(id, "broken");
    app.new_session();
    app.token("fedcba9876543210");
    // What the last answer said of the gateway stays until another says
    // otherwise, so the failure shows in a new login.
    app.logout();
    assert_eq!(app.login("any"), SIGNED_IN);
    app.wait_push(PushStatus::Failed);
    p.push_server(id, "on");
    app.new_session();
    app.wait_push(PushStatus::Registered);
    assert_eq!(p.tokens(id)[0]["token"], "fedcba98");

    for bad in ["", "&state=", "&state=On"] {
        let (status, _) = p.call("POST", &format!("/__mock/pushServer?id={id}{bad}"));
        assert_eq!(status, 400, "{bad}");
    }
}

/// Two accounts of one phone on one server, under two of its addresses: one
/// record, the newer one's; when that one signs out the older one has it
/// again. Seen red with `push::login_ended` left out of the facade.
#[test]
fn of_two_accounts_the_one_that_stays_gets_the_record() {
    let p = Program::start();
    let (id, url) = p.server("sign-in");
    let app = App::new(&url);
    app.token("0123456789abcdef");
    assert_eq!(app.login("any"), SIGNED_IN);
    app.wait_push(PushStatus::Registered);
    let (rk, other) = (app.rk.clone(), url.replace("127.0.0.1", "localhost"));
    let candidate = on_app(async move { rk.probe_server(other).await.unwrap() });
    let newer = app.rk.add_server(candidate).unwrap();
    let a = newer.clone();
    let signed_in = on_app(async move { a.login_password("anybody".into(), "any".into()).await });
    assert_eq!(signed_in, SIGNED_IN);
    let posts = || {
        let all = p.ok("GET", &format!("/__mock/requests?id={id}"));
        let all = all.as_array().unwrap().iter();
        all.filter(|r| r["method"] == "POST" && r["path"] == "/api/v1/push.token")
            .count()
    };
    wait("the newer one's registration", || posts() == 2);
    wait("the newer one's record", || {
        newer.state().push.status == PushStatus::Registered
    });
    assert_eq!(p.tokens(id).len(), 1);
    on_app(async move { newer.logout(false).await }).unwrap();
    wait("the older one's registration", || posts() == 3);
    wait("the older one's record", || p.tokens(id).len() == 1);
    app.wait_push(PushStatus::Registered);
}

/// What happens in a room, each kind once: the message is there, and its
/// notification names the account, the room, the thread and the person as
/// the facade reads them. Seen red with the message not posted, with the
/// fixture's own host, and with the ids of the thread and its reply swapped.
#[test]
fn a_notification_names_what_happened() {
    let p = Program::start();
    let (id, url) = p.server("rooms");
    let app = App::new(&url);
    assert_eq!(app.login("any"), SIGNED_IN);
    app.wait_online();
    let sid = app.account.server_id();
    let (_, who) = sign_in(&url);
    let message = |id: &str| {
        get(&url, &format!("/api/v1/chat.getMessage?msgId={id}"), &who).1["message"].clone()
    };
    let text = "text=See%20you%20at%20nine";

    let dm = p.push(
        id,
        &format!("kind=message&room=demo-dm-leo&from=leo&{text}"),
    );
    let n = app.note(&dm);
    assert_eq!(n.account_id.as_ref(), Some(&sid));
    assert_eq!(n.kind, PushNoteKind::Message);
    assert_eq!(n.room_id.as_deref(), Some("demo-dm-leo"));
    assert_eq!(n.title.as_deref(), Some("Leo Fischer"));
    assert_eq!(n.text.as_deref(), Some("See you at nine"));
    assert_eq!(n.sender_username.as_deref(), Some("leo"));
    let m = message(n.message_id.as_deref().unwrap());
    assert_eq!(
        (&m["msg"], &m["u"]["username"]),
        (&json!("See you at nine"), &json!("leo"))
    );
    let direct = n.group;

    let n = app.note(&p.push(
        id,
        &format!("kind=message&room=demo-design&from=ines&{text}"),
    ));
    assert_eq!(n.title.as_deref(), Some("#design"));
    assert_eq!(n.text.as_deref(), Some("Inês Duarte: See you at nine"));
    assert_eq!(n.room_name.as_deref(), Some("design"));
    assert_ne!(n.group, direct, "a number for each room");

    let n = app.note(&p.push(id, &format!("kind=thread&room=demo-design&from=leo&{text}")));
    let (reply, parent) = (n.message_id.unwrap(), n.thread_id.unwrap());
    assert_eq!(message(&reply)["tmid"], json!(parent));
    assert!(
        message(&parent)["replies"]
            .as_array()
            .unwrap()
            .contains(&json!("demo-leo"))
    );

    let encrypted = p.push(id, "kind=encrypted&room=demo-platform-team&from=tomas");
    assert!(encrypted["aps"]["alert"]["body"].is_null());
    let n = app.note(&encrypted);
    assert!(n.encrypted);
    assert_eq!((n.title.as_deref(), n.text), (Some("#platform-team"), None));
    assert_eq!(message(&n.message_id.unwrap())["t"], "e2e");

    let server = p.push(id, &format!("kind=idOnly&room=demo-dm-leo&from=leo&{text}"));
    let n = app.note(&server);
    assert_eq!((n.kind, n.room_id), (PushNoteKind::IdOnly, None));
    assert!(message(&n.message_id.unwrap())["msg"].is_string());
    let gateway = format!("kind=idOnly&by=gateway&room=demo-dm-leo&from=leo&{text}");
    let n = app.note(&p.push(id, &gateway));
    assert_eq!(n.kind, PushNoteKind::IdOnly);
    assert_eq!(n.room_id.as_deref(), Some("demo-dm-leo"));
    assert_eq!((n.title, n.text), (None, None));

    let n = app.note(&p.push(id, "kind=call&room=demo-dm-leo&from=leo"));
    assert_eq!(n.title.as_deref(), Some("@leo"));
    assert_eq!(
        (n.room_id.as_deref(), n.message_id),
        (Some("demo-dm-leo"), None)
    );
    let first = n.group;
    assert_ne!(first, direct, "a ringing is no message of its room");
    let n = app.note(&p.push(id, "kind=call&room=demo-dm-leo&from=leo"));
    assert_ne!(n.group, first, "a number for each call");
    let n = app.note(&p.push(id, "kind=test"));
    assert_eq!(
        (n.kind, n.title.as_deref()),
        (PushNoteKind::Plain, Some("@maya"))
    );

    // Three messages in Leo's room, none for the ringing; a thread marks its
    // own room without a number.
    let subs = get(&url, "/api/v1/subscriptions.get", &who).1;
    let sub = |rid: &str| {
        let mut all = subs["update"].as_array().unwrap().iter();
        all.find(|s| s["rid"] == rid).unwrap().clone()
    };
    assert_eq!(sub("demo-dm-leo")["unread"], 3);
    assert_eq!(sub("demo-design")["unread"], 0);
    assert_eq!(sub("demo-design")["tunread"], json!([parent]));
}

/// The time of a notification is by the scene's clock, behind its message and
/// before every reading that saw it, in a scene whose clock is the machine's
/// and in one with its own. Seen red with the machine's clock, and with the
/// time taken before the message; the test push alone, with the machine's clock.
#[test]
fn a_notification_is_sent_between_its_message_and_the_reading() {
    let p = Program::start();
    for (scene, rid, from) in [
        ("rooms", "demo-design", "ines"),
        ("reading", "demo-short", "leo"),
    ] {
        let (id, url) = p.server(scene);
        let app = App::new(&url);
        assert_eq!(app.login("any"), SIGNED_IN);
        app.wait_online();
        let (_, who) = sign_in(&url);
        let ms = |v: &Value| {
            let at = chrono::DateTime::parse_from_rfc3339(v.as_str().unwrap());
            at.unwrap().timestamp_millis()
        };
        let seen = || {
            let subs = get(&url, "/api/v1/subscriptions.get", &who).1;
            let mut all = subs["update"].as_array().unwrap().iter();
            ms(&all.find(|s| s["rid"] == rid).unwrap()["ls"])
        };
        let note = |query: &str| app.note(&p.push(id, query)).sent_ms.unwrap();
        let mut last = 0;
        for kind in ["message", "thread", "idOnly"] {
            let payload = p.push(id, &format!("kind={kind}&room={rid}&from={from}&text=x"));
            let n = app.note(&payload);
            let path = format!("/api/v1/chat.getMessage?msgId={}", n.message_id.unwrap());
            let made = ms(&get(&url, &path, &who).1["message"]["ts"]);
            let sent = n.sent_ms.unwrap();
            assert!(last < made && made < sent, "{scene} {kind}: {made} {sent}");
            assert!(sent - made < 60_000, "{scene} {kind}: {made} {sent}");
            assert!(seen() < sent, "{scene} {kind}");
            last = sent;
        }
        p.ok("POST", &format!("/__mock/rooms?id={id}&do=read&rid={rid}"));
        assert!(seen() > last, "{scene}");
        let test = note("kind=test");
        assert!(test > seen(), "{scene}");
        let next = note(&format!("kind=message&room={rid}&from={from}&text=x"));
        assert!(next > test, "{scene}: {test} {next}");
    }
}

/// A discussion is named by its title, another room by its name for people
/// only where special characters are allowed; the room's `name` goes beside it
/// as it is, and the title is cut. Seen red with the room's name for
/// the discussion's title, with the title sent as `name`, and with nothing cut.
#[test]
fn a_notification_names_the_room_as_the_server_does() {
    let p = Program::start();
    let ask = |id: u64, room: &str, from: &str| {
        let query = format!("kind=message&room={room}&from={from}&text=x");
        let payload = p.push(id, &query);
        let ejson: Value = serde_json::from_str(payload["ejson"].as_str().unwrap()).unwrap();
        let title = payload["aps"]["alert"]["title"]
            .as_str()
            .unwrap()
            .to_owned();
        (title, ejson["name"].as_str().unwrap().to_owned())
    };
    let (id, _) = p.server("rooms");
    let discussion = ask(id, "demo-thread-panel", "leo");
    assert_eq!(discussion.0, "#Thread panel: one pane or two?");
    assert_eq!(discussion.1, "Hq7TzX2mBv9RkLp4d");
    let (id, _) = p.server("many-rooms");
    let special = ask(id, "demo-room-010", "tomas");
    assert_eq!(special, ("#Release notes".into(), "room-010".into()));
    let (title, name) = ask(id, "demo-room-030", "tomas");
    assert_eq!((title.len(), name.as_str()), (65, "room-030"));
    assert!(title.starts_with("#Everything about the move") && title.ends_with("..."));
}

#[test]
fn a_notification_that_cannot_be_is_refused_and_posts_nothing() {
    let p = Program::start();
    let (id, url) = p.server("rooms");
    let (_, who) = sign_in(&url);
    let rows = || get(&url, "/api/v1/rooms.get", &who).1;
    let before = rows();
    for query in [
        "",
        "&room=demo-dm-leo&from=leo&text=x",
        "&kind=mail&room=demo-dm-leo&from=leo&text=x",
        "&kind=message&room=nowhere&from=leo&text=x",
        "&kind=message&from=leo&text=x",
        "&kind=message&room=demo-dm-leo&text=x",
        "&kind=message&room=demo-dm-leo&from=ines&text=x",
        "&kind=message&room=demo-dm-leo&from=maya&text=x",
        "&kind=message&room=demo-dm-leo&from=leo",
        "&kind=message&room=demo-dm-leo-priya&from=leo&text=x",
        "&kind=thread&room=demo-dm-leo&from=leo&text=x",
        "&kind=thread&room=demo-quiet-corner&from=leo&text=x",
        "&kind=idOnly&by=me&room=demo-dm-leo&from=leo&text=x",
        "&kind=call&room=demo-design&from=leo",
    ] {
        let (status, body) = p.call("POST", &format!("/__mock/push?id={id}{query}"));
        assert_eq!(status, 400, "{query}: {body}");
    }
    assert_eq!(rows(), before);
    let (plain, _) = p.server("fixtures");
    let path = format!("/__mock/push?id={plain}&kind=test");
    assert_eq!(p.call("POST", &path).0, 400, "a scene without rows");
}
