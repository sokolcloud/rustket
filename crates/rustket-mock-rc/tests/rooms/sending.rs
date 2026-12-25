//! `chat.sendMessage` in the scenes with rows, the controls of its answer and
//! of what the sockets hear, and the same through the facade: what a row says
//! while its message is on its way, refused or lost.

use rustket_ffi::{
    AttachmentContent, Delivery, MessageRow, Refusal, Room, SendAvailability, SendOptions,
    UnencryptedReason,
};

use super::reading::{NOON, Raw, date, ids, list};
use super::*;

const SEND: &str = "/api/v1/chat.sendMessage";
/// The server's answer to an id it has.
const TWICE: &str = "Cannot read properties of undefined (reading 'starred')";
const READONLY: &str = "You can't send messages because the room is readonly.";

impl Raw {
    /// `None`: no answer.
    fn send(&self, rid: &str, id: &str, text: &str) -> Option<(u16, Value)> {
        let message = json!({"_id": id, "rid": rid, "msg": text});
        self.post("chat.sendMessage", &json!({"message": message}))
    }

    /// The message as the server answers it.
    fn sent(&self, rid: &str, id: &str, text: &str) -> Value {
        let (status, body) = self.send(rid, id, text).unwrap();
        assert_eq!((status, &body["success"]), (200, &json!(true)), "{id}");
        body["message"].clone()
    }

    fn there(&self, id: &str) -> bool {
        self.get(&format!("chat.getMessage?msgId={id}")).0 == 200
    }
}

impl Program {
    fn echo(&self, id: u64, how: &str) {
        self.ok("POST", &format!("/__mock/echo?id={id}&how={how}"));
    }

    fn port(&self, id: u64, open: u8) {
        self.ok("POST", &format!("/__mock/port?id={id}&open={open}"));
    }

    fn state(&self, id: u64, rid: &str, state: &str) {
        self.room(id, &format!("do=state&rid={rid}&{state}"));
    }

    fn sent(&self, id: u64) -> Vec<Value> {
        list(&self.ok("GET", &format!("/__mock/sent?id={id}"))["sent"])
    }

    /// The id and `stored` of every send.
    fn sent_ids(&self, id: u64) -> Vec<(String, bool)> {
        let one = |s: &Value| {
            let id = s["id"].as_str().unwrap().to_owned();
            (id, s["stored"].as_bool().unwrap())
        };
        self.sent(id).iter().map(one).collect()
    }
}

/// A live socket with the user's streams.
struct Socket<'a> {
    p: &'a Program,
    id: u64,
    ws: Ddp,
}

impl<'a> Socket<'a> {
    fn new(p: &'a Program, id: u64, raw: &Raw) -> Self {
        let mut ws = open_ddp(&raw.url);
        resume(&mut ws, &raw.who[1].1);
        for (n, (stream, event)) in [
            ("notify-user", "demo-maya/subscriptions-changed"),
            ("notify-user", "demo-maya/rooms-changed"),
            ("notify-user", "demo-maya/message"),
            ("room-messages", "__my_messages__"),
            ("notify-all", "public-settings-changed"),
            ("notify-logged", "updateAvatar"),
        ]
        .into_iter()
        .enumerate()
        {
            let frame = json!({"msg": "sub", "id": format!("s{n}"),
                               "name": format!("stream-{stream}"), "params": [event, false]});
            assert_eq!(ask(&mut ws, &frame)["msg"], "ready");
        }
        Self { p, id, ws }
    }

    fn next(&mut self) -> Value {
        let frame = self.ws.read().unwrap();
        let frame: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
        assert!(has_event_dates(&frame["fields"]["args"]), "the dates");
        frame
    }

    /// The next event: its description and its arguments.
    fn event(&mut self) -> (String, Value) {
        let frame = self.next();
        (told(&frame), frame["fields"]["args"].clone())
    }

    /// The next so many events, which may still be on their way.
    fn some(&mut self, count: usize) -> Vec<(String, Value)> {
        (0..count).map(|_| self.event()).collect()
    }

    /// What was told so far and not read yet.
    fn heard(&mut self) -> Vec<(String, Value)> {
        let mark = format!("/__mock/avatar?id={}&user=ines&how=letter", self.id);
        self.p.ok("POST", &mark);
        let mut all = vec![];
        loop {
            let event = self.event();
            if event.0 == "notify-logged updateAvatar ines false" {
                return all;
            }
            all.push(event);
        }
    }
}

fn names(events: &[(String, Value)]) -> Vec<&str> {
    events.iter().map(|(name, _)| name.as_str()).collect()
}

/// The three events of a kept message.
fn told_of(rid: &str) -> [String; 3] {
    [
        format!("notify-user subscriptions-changed updated {rid}-sub"),
        format!("room-messages __my_messages__ {rid} none"),
        format!("notify-user rooms-changed updated {rid}"),
    ]
}

#[test]
fn a_sent_message_is_kept_and_reads_the_room() {
    let p = Program::start();
    let (id, url) = p.server("reading");
    let raw = Raw::new(&url);
    let rid = "demo-dm-priya";
    // Nothing late on the socket below.
    p.echo(id, "never");
    assert_eq!(raw.sub(rid)["unread"], 30);
    let before = now_ms();
    let m = raw.sent(rid, "own-1", "Hi\n\nPriya");
    assert_eq!(
        (&m["_id"], &m["rid"], &m["msg"], &m["u"]["username"]),
        (
            &json!("own-1"),
            &json!(rid),
            &json!("Hi\n\nPriya"),
            &json!("maya")
        )
    );
    assert!(date(&m) >= ms(NOON));
    assert_eq!(raw.ok("chat.getMessage?msgId=own-1")["message"], m);
    assert_eq!(*raw.messages(rid).last().unwrap(), m);
    assert_eq!(ids(&list(&raw.sync(rid, ms(NOON))["updated"])), ["own-1"]);
    let sub = raw.sub(rid);
    assert_eq!((&sub["unread"], &sub["alert"]), (&json!(0), &json!(false)));
    assert!(ms(sub["ls"].as_str().unwrap()) >= ms(NOON));
    let room = raw.ok(&format!("rooms.info?roomId={rid}"))["room"].clone();
    assert_eq!(
        (&room["lastMessage"], &room["lm"], &room["msgs"]),
        (&m, &m["ts"], &json!(131))
    );

    // The same id again, with the same or another text, in this or another
    // room: refused, and nothing changes.
    let mut socket = Socket::new(&p, id, &raw);
    let lists_before = lists(&url);
    for (rid, text) in [
        (rid, "Hi\n\nPriya"),
        (rid, "other"),
        ("demo-quiet", "other"),
    ] {
        let refused = json!({"success": false, "error": TWICE});
        assert_eq!(raw.send(rid, "own-1", text), Some((400, refused)));
    }
    assert_eq!(names(&socket.heard()), [""; 0]);
    assert!(lists(&url) == lists_before);
    assert_eq!(raw.messages(rid).iter().filter(|x| **x == m).count(), 1);

    let mut sent = p.sent(id);
    for s in &mut sent {
        let at = s.as_object_mut().unwrap().remove("atMs").unwrap();
        // Both cut to milliseconds.
        assert!((before - 1..=now_ms()).contains(&at.as_i64().unwrap()));
    }
    let one = |rid: &str, text: &str, stored: bool| json!({"rid": rid, "id": "own-1", "text": text, "stored": stored});
    assert_eq!(
        sent,
        [
            one(rid, "Hi\n\nPriya", true),
            one(rid, "Hi\n\nPriya", false),
            one(rid, "other", false),
            one("demo-quiet", "other", false),
        ]
    );
}

/// Without a clock the messages stand where the pictures of these scenes need
/// them, a second apart; in `empty` a room that a control made takes them.
#[test]
fn every_scene_with_rows_keeps_what_is_sent() {
    let p = Program::start();
    for scene in ["demo", "rooms", "new-keys", "services"] {
        let raw = Raw::new(&p.server(scene).1);
        raw.sent("demo-design", "own-1", "one");
        raw.sent("demo-design", "own-2", "two");
        let last = raw.messages("demo-design").split_off(1);
        assert_eq!(ids(&last), ["own-1", "own-2"], "{scene}");
        assert_eq!(last[0]["ts"], "2026-12-21T10:00:00.000Z", "{scene}");
        assert_eq!(last[1]["ts"], "2026-12-21T10:00:01.000Z", "{scene}");
        // A catch-up brings them, whatever time they show.
        let since = now_ms() - 60_000;
        let synced = list(&raw.sync("demo-design", since)["updated"]);
        assert_eq!(synced.len(), 2, "{scene}");
    }
    let (id, url) = p.server("empty");
    let raw = Raw::new(&url);
    p.room(id, "do=add&name=one");
    assert_eq!(raw.sent("demo-one", "own", "x")["u"]["username"], "alice");
    assert!(raw.there("own"));
}

/// Each rule by itself, and which of two that both apply speaks.
#[test]
fn a_message_that_may_not_be_sent_is_refused_in_the_servers_words() {
    let p = Program::start();
    let (id, url) = p.server("reading");
    let raw = Raw::new(&url);
    let mut socket = Socket::new(&p, id, &raw);
    // Only the notices are told.
    p.echo(id, "never");
    let plain = |error: &str| json!({"success": false, "error": error});
    // Before every rule of the room; a pair counts as two, and 5,000 pass.
    let code = "error-message-size-exceeded";
    let error = format!("Message size exceeds Message_MaxAllowedSize [{code}]");
    let size = json!({"success": false, "error": error, "errorType": code,
                      "details": {"method": "sendMessage"}});
    let long = "🙂".repeat(2_500);
    for rid in ["demo-quiet", "demo-notices", "nowhere"] {
        let longer = format!("{long}x");
        assert_eq!(raw.send(rid, "long", &longer), Some((400, size.clone())));
    }
    assert_eq!(names(&socket.heard()), [""; 0]);
    raw.sent("demo-quiet", "long", &long);

    let archived = ("room_is_archived", "This room is archived");
    let blocked = ("room_is_blocked", "This room is blocked");
    let muted = (
        "You_have_been_muted",
        "You have been muted and cannot speak in this room",
    );
    let cases = [
        ("nowhere", "", ("error-invalid-room", "Invalid room")),
        ("demo-closed", "", ("error-not-allowed", "Not allowed")),
        ("demo-notices", "", (READONLY, READONLY)),
        ("demo-quiet", "muted", muted),
        ("demo-quiet", "ro", (READONLY, READONLY)),
        ("demo-quiet", "muted ro", (READONLY, READONLY)),
        ("demo-quiet", "muted ro archived", archived),
        ("demo-invited", "archived", archived),
        ("demo-dm-priya", "blocked", blocked),
        ("demo-dm-priya", "blocker", blocked),
        ("demo-dm-priya", "blocker ro", blocked),
    ];
    for (n, (rid, states, (error, notice))) in cases.into_iter().enumerate() {
        let mid = format!("own-{n}");
        for state in states.split_whitespace() {
            p.state(id, rid, &format!("{state}=1"));
        }
        socket.heard();
        let refused = raw.send(rid, &mid, "x");
        assert_eq!(refused, Some((400, plain(error))), "{rid} {states}");
        assert!(!raw.there(&mid), "{rid} {states}");
        // The notice, and nothing else.
        let heard = socket.heard();
        assert_eq!(names(&heard), ["notify-user message "], "{rid} {states}");
        let m = &heard[0].1[0];
        assert_eq!((&m["rid"], &m["msg"]), (&json!(rid), &json!(notice)));
        assert_eq!(
            (&m["private"], &m["u"]["_id"]),
            (&json!(true), &json!("rocket.cat"))
        );
        assert!(!raw.there(m["_id"].as_str().unwrap()), "{rid} {states}");
        for state in states.split_whitespace() {
            p.state(id, rid, &format!("{state}=0"));
        }
        if !states.is_empty() {
            raw.sent(rid, &mid, "x");
        }
    }
    // A channel one is not in takes a message, as on the server; encryption
    // is off in this scene.
    raw.sent("demo-outside", "guest", "x");
    assert_eq!(raw.sub("demo-outside"), Value::Null);
    raw.sent("demo-secret", "secret", "x");
}

#[test]
fn a_plain_text_is_refused_in_an_encrypted_room() {
    let p = Program::start();
    let (id, url) = p.server("new-keys");
    let raw = Raw::new(&url);
    let code = "error-not-allowed";
    let error = format!("Not allowed to send un-encrypted messages in an encrypted room [{code}]");
    let refused = json!({"success": false, "error": error, "errorType": code,
                         "details": {"method": "sendMessage"}});
    let room = "demo-platform-team";
    assert_eq!(raw.send(room, "plain", "x"), Some((400, refused.clone())));
    let sealed = json!({"_id": "sealed", "rid": room, "msg": "", "t": "e2e",
                        "content": {"algorithm": "rc.v2.aes-sha2", "ciphertext": "AAAA"}});
    let (status, _) = raw
        .post("chat.sendMessage", &json!({"message": sealed}))
        .unwrap();
    assert_eq!(status, 200);
    let kept = raw.ok("chat.getMessage?msgId=sealed")["message"].clone();
    assert_eq!(
        (&kept["t"], &kept["content"]),
        (&json!("e2e"), &sealed["content"])
    );

    raw.sent("demo-design", "before", "x");
    p.state(id, "demo-design", "encrypted=1");
    assert_eq!(raw.send("demo-design", "during", "x"), Some((400, refused)));
    p.state(id, "demo-design", "encrypted=0");
    raw.sent("demo-design", "during", "x");
}

/// The state of a room and the largest message, told and refused.
#[test]
fn a_room_and_a_setting_change_on_command() {
    let p = Program::start();
    let (id, url) = p.server("reading");
    let raw = Raw::new(&url);
    let mut socket = Socket::new(&p, id, &raw);
    let of_sub = |rid: &str| format!("notify-user subscriptions-changed updated {rid}-sub");
    let of_room = |rid: &str| format!("notify-user rooms-changed updated {rid}");
    let (quiet, priya) = ("demo-quiet", "demo-dm-priya");
    let maya = json!(["maya"]);
    let key = json!("00000000-0000-4000-8000-000000000000");
    // What the last event of a change says.
    for (rid, state, told, field, value) in [
        (quiet, "ro=1", vec![of_room(quiet)], "ro", json!(true)),
        (quiet, "ro=0", vec![of_room(quiet)], "ro", json!(false)),
        (
            quiet,
            "muted=1",
            vec![of_room(quiet)],
            "muted",
            maya.clone(),
        ),
        (quiet, "muted=1", vec![of_room(quiet)], "muted", maya),
        (quiet, "muted=0", vec![of_room(quiet)], "muted", json!([])),
        (
            quiet,
            "archived=1",
            vec![of_sub(quiet), of_room(quiet)],
            "archived",
            json!(true),
        ),
        (
            quiet,
            "archived=0",
            vec![of_sub(quiet), of_room(quiet)],
            "archived",
            json!(false),
        ),
        (
            quiet,
            "encrypted=1",
            vec![of_sub(quiet), of_room(quiet)],
            "e2eKeyId",
            key,
        ),
        (
            quiet,
            "encrypted=0",
            vec![of_sub(quiet), of_room(quiet)],
            "encrypted",
            json!(false),
        ),
        (
            priya,
            "blocked=1",
            vec![of_sub(priya)],
            "blocked",
            json!(true),
        ),
        (
            priya,
            "blocked=0",
            vec![of_sub(priya)],
            "blocked",
            json!(false),
        ),
        (
            priya,
            "blocker=1",
            vec![of_sub(priya)],
            "blocker",
            json!(true),
        ),
        (
            priya,
            "blocker=0",
            vec![of_sub(priya)],
            "blocker",
            json!(false),
        ),
    ] {
        p.state(id, rid, state);
        let heard = socket.heard();
        assert_eq!(names(&heard), told, "{rid} {state}");
        let record = &heard.last().unwrap().1[1];
        assert_eq!(record[field], value, "{rid} {state}");
        // The requests say the same.
        let kept = if told.last() == Some(&of_room(rid)) {
            raw.ok(&format!("rooms.info?roomId={rid}"))["room"].clone()
        } else {
            raw.sub(rid)
        };
        assert_eq!(kept[field], value, "{rid} {state}");
        assert!(
            date(&json!({"ts": kept["_updatedAt"]})) >= ms(NOON),
            "{state}"
        );
        if state.starts_with("archived") {
            // An archived room is not in the list.
            assert_eq!(heard[0].1[1]["open"], json!(state == "archived=0"));
        }
    }
    for query in [
        "rid=demo-quiet",
        "rid=demo-quiet&ro=2",
        "rid=demo-quiet&ro=",
        "rid=demo-quiet&ro=1&muted=1",
        "rid=demo-quiet&ro=1&ro=0",
        "rid=demo-quiet&hidden=1",
        "rid=demo-quiet&blocked=1",
        "rid=demo-quiet&blocker=1",
        "rid=demo-dm-priya&archived=1",
        "rid=demo-dm-priya&muted=1",
        "rid=demo-outside&ro=1",
        "ro=1",
    ] {
        let path = format!("/__mock/rooms?id={id}&do=state&{query}");
        let (status, body) = p.call("POST", &path);
        assert_eq!((status, body["error"].is_string()), (400, true), "{query}");
    }
    let setting = |query: &str| p.call("POST", &format!("/__mock/setting?id={id}&{query}"));
    for query in [
        "",
        "key=Message_MaxAllowedSize",
        "key=Message_MaxAllowedSize&value=0",
        "key=Message_MaxAllowedSize&value=x",
        "key=E2E_Enable&value=1",
    ] {
        assert_eq!(setting(query).0, 400, "{query}");
    }
    assert_eq!(names(&socket.heard()), [""; 0]);
    assert_eq!(setting("key=Message_MaxAllowedSize&value=4").0, 200);
    let heard = socket.heard();
    assert_eq!(
        heard[0].1,
        json!(["updated", {"_id": "Message_MaxAllowedSize", "value": 4}])
    );
    assert_eq!(raw.send(quiet, "five", "12345").unwrap().0, 400);
    raw.sent(quiet, "four", "1234");
}

#[test]
fn a_link_to_a_message_at_the_start_is_a_quote() {
    let p = Program::start();
    let raw = Raw::new(&p.server("reading").1);
    let link = |room: &str, id: &str| format!("{}/channel/{room}?msg={id}", raw.url);
    let near = link("release-planning", "demo-long-h200");
    let far = link("guests", "demo-outside-h010");
    let text = format!("[ ]({near})\n[ ]({far})\nBoth\nof them");
    let m = raw.sent("demo-quiet", "two", &text);
    assert_eq!(m["msg"], text);
    let quotes = list(&m["attachments"]);
    let links: Vec<_> = quotes.iter().map(|q| q["message_link"].clone()).collect();
    assert_eq!(links, [near.as_str(), far.as_str()]);
    let quoted = raw.ok("chat.getMessage?msgId=demo-long-h200")["message"].clone();
    for key in ["ts", "md"] {
        assert_eq!(quotes[0][key], quoted[key], "{key}");
    }
    assert_eq!(quotes[0]["text"], "The date stays the 18th.");
    assert_eq!(quotes[0]["author_name"], quoted["u"]["name"]);
    let kinds = |m: &Value| -> Vec<Value> {
        let line = |b: &Value| b["value"][0]["type"].clone();
        list(&m["md"]).iter().map(line).collect()
    };
    assert_eq!(kinds(&m), ["LINK", "LINK", "PLAIN_TEXT", "PLAIN_TEXT"]);
    assert_eq!(list(&m["urls"]).len(), 2);

    // On the line of the text, as the web app writes it. A quote of a quote
    // holds that one, and no third.
    let m = raw.sent(
        "demo-quiet",
        "three",
        &format!("[ ]({}) Yes", link("quiet-corner", "two")),
    );
    assert_eq!(kinds(&m), ["LINK"]);
    assert_eq!(m["md"][0]["value"][1]["value"], " Yes");
    assert_eq!(list(&m["attachments"][0]["attachments"]).len(), 2);
    let m = raw.sent(
        "demo-quiet",
        "four",
        &format!("[ ]({})", link("quiet-corner", "three")),
    );
    let inner = &m["attachments"][0]["attachments"][0];
    assert_eq!(inner["text"], text);
    assert_eq!(inner["attachments"], json!([]));

    // Not one that Maya cannot read or that is not there, not in the middle
    // of a text, not of another server.
    let other = "[ ](http://127.0.0.1:1/channel/a?msg=demo-long-h200) x".to_owned();
    for (n, text) in [
        format!("[ ]({}) x", link("leads", "demo-closed-h001")),
        format!("[ ]({}) x", link("release-planning", "demo-long-h999")),
        format!("x [ ]({near})"),
        other,
    ]
    .iter()
    .enumerate()
    {
        let m = raw.sent("demo-quiet", &format!("none-{n}"), text);
        assert!(m.get("attachments").is_none(), "{n}");
        assert_eq!(m["msg"], *text, "{n}");
    }
}

#[test]
fn a_reply_is_counted_at_its_parent() {
    let p = Program::start();
    let (id, url) = p.server("reading");
    let raw = Raw::new(&url);
    let mut socket = Socket::new(&p, id, &raw);
    let last = |raw: &Raw| {
        let room = raw.ok("rooms.info?roomId=demo-quiet")["room"].clone();
        (room["lastMessage"]["_id"].clone(), room["msgs"].clone())
    };
    let reply = |mid: &str, tmid: &str, tshow: bool| {
        let mut m = json!({"_id": mid, "rid": "demo-quiet", "msg": "x", "tmid": tmid});
        if tshow {
            m["tshow"] = json!(true);
        }
        let answer = raw
            .post("chat.sendMessage", &json!({"message": m}))
            .unwrap();
        assert_eq!(answer.0, 200);
        assert_eq!(answer.1["message"]["tmid"], "demo-quiet-h002");
    };
    let message = "room-messages __my_messages__ demo-quiet none";
    let room = "notify-user rooms-changed updated demo-quiet";
    reply("r1", "demo-quiet-h002", false);
    assert_eq!(names(&socket.some(3)), [message, message, room]);
    assert_eq!(last(&raw), (json!("demo-quiet-h005"), json!(6)));
    // A reply to a reply belongs to the same thread. Shown in the room too,
    // it still reads nothing.
    p.room(id, "do=message&rid=demo-quiet&from=leo&text=new");
    socket.heard();
    let unread = |raw: &Raw| {
        let sub = raw.sub("demo-quiet");
        (
            sub["unread"].clone(),
            sub["alert"].clone(),
            sub["ls"].clone(),
        )
    };
    let before = unread(&raw);
    assert_eq!(before.1, true);
    reply("r2", "r1", true);
    assert_eq!(names(&socket.some(3)), [message, message, room]);
    assert_eq!(unread(&raw), before);
    assert_eq!(last(&raw), (json!("r2"), json!(8)));
    let parent = raw.ok("chat.getMessage?msgId=demo-quiet-h002")["message"].clone();
    assert_eq!(parent["tcount"], 2);
    assert!(list(&parent["replies"]).contains(&json!("demo-maya")));
}

/// When the sockets hear of a message, beside each way its answer can go.
#[test]
fn the_echo_comes_when_it_was_asked_for() {
    let p = Program::start();
    let (id, url) = p.server("reading");
    let raw = Arc::new(Raw::new(&url));
    let mut socket = Socket::new(&p, id, &raw);
    let rid = "demo-quiet";
    let own = told_of(rid);
    let nothing = [""; 0];
    let send = |mid: &str| {
        let (raw, mid) = (raw.clone(), mid.to_owned());
        move || raw.send(rid, &mid, "x")
    };
    // Runs a held send up to `look`, then lets it go.
    let held = |mid: &str, look: &mut dyn FnMut()| {
        p.answer(id, "send", "hold");
        let before = p.count(id, SEND);
        let thread = std::thread::spawn(send(mid));
        wait("the held send", || p.count(id, SEND) > before);
        assert!(raw.there(mid), "{mid}");
        look();
        assert!(!thread.is_finished(), "{mid}");
        p.answer(id, "send", "ok");
        assert_eq!(join(thread).unwrap().0, 200, "{mid}");
    };
    assert_eq!(send("after")().unwrap().0, 200);
    assert_eq!(names(&socket.some(3)), own);
    held("after-held", &mut || {
        assert_eq!(names(&socket.heard()), nothing)
    });
    assert_eq!(names(&socket.some(3)), own);
    p.answer(id, "send", "lost");
    assert_eq!(send("after-lost")(), None);
    let heard = socket.some(3);
    assert_eq!(names(&heard), own);
    assert_eq!(heard[1].1[0]["_id"], "after-lost");
    p.answer(id, "send", "ok");

    p.echo(id, "before");
    let start = Instant::now();
    assert_eq!(send("before")().unwrap().0, 200);
    assert!(start.elapsed() >= Duration::from_millis(300));
    assert_eq!(names(&socket.heard()), own);
    held("before-held", &mut || {
        assert_eq!(names(&socket.heard()), own)
    });
    p.answer(id, "send", "lost");
    assert_eq!(send("before-lost")(), None);
    assert_eq!(names(&socket.heard()), own);
    p.answer(id, "send", "ok");

    p.echo(id, "never");
    assert_eq!(send("never")().unwrap().0, 200);
    held("never-held", &mut || ());
    p.answer(id, "send", "lost");
    assert_eq!(send("never-lost")(), None);
    // The next message is the next that is told.
    p.answer(id, "send", "ok");
    p.echo(id, "after");
    assert_eq!(send("last")().unwrap().0, 200);
    let heard = socket.some(3);
    assert_eq!(names(&heard), own);
    assert_eq!(heard[1].1[0]["_id"], "last");

    // What is told late is told as it is then.
    held("late", &mut || {
        p.room(id, "do=message&rid=demo-quiet&from=leo&text=newer");
        p.room(id, "do=edit&rid=demo-quiet&id=late&text=edited");
        socket.heard();
    });
    let heard = socket.some(3);
    assert_eq!(heard[0].1[1]["alert"], true);
    assert_eq!(heard[1].1[0]["msg"], "edited");
    assert_eq!(heard[2].1[1]["lastMessage"]["msg"], "newer");

    // All of it is in the room, in order.
    let kept = ids(&raw.messages(rid)).split_off(5);
    let made = kept.iter().position(|id| id.starts_with("demo-")).unwrap();
    let mut kept = kept;
    kept.remove(made);
    assert_eq!(
        kept,
        [
            "after",
            "after-held",
            "after-lost",
            "before",
            "before-held",
            "before-lost",
            "never",
            "never-held",
            "never-lost",
            "last",
            "late"
        ]
    );
    let (status, body) = p.call("POST", &format!("/__mock/echo?id={id}&how=late"));
    assert!(status == 400 && body["error"].is_string());
}

/// Every way to answer a send, and what is kept and listed.
#[test]
fn a_send_is_answered_on_command() {
    let p = Program::start();
    let (id, url) = p.server("reading");
    let raw = Raw::new(&url);
    let send = |mid: &str| raw.send("demo-quiet", mid, "x");
    for (how, status) in [
        ("cut", None),
        ("lost", None),
        ("error", Some(500)),
        ("refused", Some(400)),
        ("limit", Some(429)),
        ("ok", Some(200)),
    ] {
        p.answer(id, "send", how);
        let answer = send(how);
        assert_eq!(answer.as_ref().map(|(status, _)| *status), status, "{how}");
        if how == "refused" {
            let refused = json!({"success": false, "error": "error-not-allowed"});
            assert_eq!(answer.unwrap().1, refused);
        }
        assert_eq!(raw.there(how), matches!(how, "lost" | "ok"), "{how}");
    }
    // `limit` is for one request.
    p.answer(id, "send", "limit");
    assert_eq!(send("limit-1").unwrap().0, 429);
    assert_eq!(send("limit-2").unwrap().0, 200);
    // A lost refusal keeps nothing either.
    p.answer(id, "send", "lost");
    assert_eq!(send("lost"), None);
    assert_eq!(raw.send("demo-notices", "closed", "x"), None);
    let listed = [
        ("cut", false),
        ("lost", true),
        ("error", false),
        ("refused", false),
        ("limit", false),
        ("ok", true),
        ("limit-1", false),
        ("limit-2", true),
        ("lost", false),
        ("closed", false),
    ];
    let listed = listed.map(|(id, stored)| (id.to_owned(), stored));
    assert_eq!(p.sent_ids(id), listed);
    for query in [
        "on=send&how=not-found",
        "on=history&how=lost",
        "on=message&how=refused",
        "on=login&how=lost",
    ] {
        let (status, _) = p.call("POST", &format!("/__mock/answer?id={id}&{query}"));
        assert_eq!(status, 400, "{query}");
    }

    // One of which only a part came is not listed.
    let host = url.strip_prefix("http://").unwrap();
    let mut s = TcpStream::connect(host).unwrap();
    let head = format!("POST {SEND} HTTP/1.1\r\nhost: {host}\r\ncontent-length: 900\r\n\r\n");
    s.write_all(format!("{head}{{\"message\"").as_bytes())
        .unwrap();
    s.shutdown(std::net::Shutdown::Write).unwrap();
    let _ = s.read_to_end(&mut vec![]);
    assert_eq!(p.sent(id).len(), listed.len());

    // The scenes with the captured rooms answer as before and list nothing.
    let (plain, url) = p.server("fixtures");
    assert_eq!(Raw::new(&url).send("any", "any", "x").unwrap().0, 200);
    assert_eq!(p.call("GET", &format!("/__mock/sent?id={plain}")).0, 400);
}

/// A held send ends in a new ending too: `lost` and `cut` break it off, the
/// others are for the requests that come later.
#[test]
fn a_held_send_can_break_off() {
    let p = Program::start();
    let (id, url) = p.server("reading");
    let raw = Arc::new(Raw::new(&url));
    let hold = |mid: &str| {
        p.answer(id, "send", "hold");
        let before = p.count(id, SEND);
        let (raw, held) = (raw.clone(), mid.to_owned());
        let thread = std::thread::spawn(move || raw.send("demo-quiet", &held, "x"));
        wait("the held send", || p.count(id, SEND) > before);
        thread
    };
    for how in ["lost", "cut"] {
        let held = hold(how);
        assert!(!held.is_finished());
        p.answer(id, "send", how);
        assert_eq!(join(held), None, "{how}");
        assert!(raw.there(how), "{how}");
        let later = format!("{how}-later");
        assert_eq!(raw.send("demo-quiet", &later, "x"), None);
        assert_eq!(raw.there(&later), how == "lost");
    }
    let held = hold("error");
    p.answer(id, "send", "error");
    let later = raw.send("demo-quiet", "error-later", "x");
    assert_eq!(later.unwrap().0, 500);
    assert!(!held.is_finished());
    p.answer(id, "send", "ok");
    assert_eq!(join(held).unwrap().0, 200);
}

/// Closed, no connection is made and none is left; opened, the same address
/// answers with what the server held.
#[test]
fn the_port_closes_and_opens_again() {
    let p = Program::start();
    let (id, url) = p.server("reading");
    let raw = Raw::new(&url);
    let host = url.strip_prefix("http://").unwrap();
    raw.sent("demo-quiet", "own", "x");
    // Twice in one state changes nothing.
    p.port(id, 1);
    for _ in 0..3 {
        let mut ws = open_ddp(&url);
        for _ in 0..2 {
            p.port(id, 0);
            let refused = TcpStream::connect(host).unwrap_err();
            assert_eq!(refused.kind(), std::io::ErrorKind::ConnectionRefused);
        }
        while ws.read().is_ok() {}
        for _ in 0..2 {
            p.port(id, 1);
            assert!(raw.there("own"));
        }
    }
    let _ws = open_ddp(&url);
    for query in ["", "&open=2", "&open=true"] {
        assert_eq!(
            p.call("POST", &format!("/__mock/port?id={id}{query}")).0,
            400
        );
    }
}

/// An open room of the app, for sending.
struct Open {
    app: App,
    room: Arc<Room>,
}

impl Open {
    fn new(url: &str, rid: &str) -> Self {
        let (app, _) = App::listed(url);
        let room = app.open(rid);
        Self { app, room }
    }

    fn send(&self, text: &str) -> Result<String, FfiError> {
        self.quote(text, vec![])
    }

    fn quote(&self, text: &str, quoting: Vec<String>) -> Result<String, FfiError> {
        let (room, text) = (self.room.clone(), text.to_owned());
        let options = SendOptions {
            quoting,
            also_to_room: false,
        };
        on_app(async move { room.send(text, options).await })
    }

    fn retry(&self, id: &str) {
        let (room, id) = (self.room.clone(), id.to_owned());
        on_app(async move { room.retry_send(id).await }).unwrap();
    }

    fn row(&self, id: &str) -> MessageRow {
        let rows = self.room.snapshot().rows;
        let mut all = rows.into_iter().filter(|r| r.id == id);
        let row = all.next().unwrap();
        assert!(all.next().is_none(), "one row for one message");
        row
    }

    fn wait_sent(&self, id: &str) {
        wait("the message to be sent", || {
            self.row(id).delivery == Delivery::Sent
        });
        assert!(!self.row(id).maybe_sent);
    }

    /// Waits for the failure: its kind and whether the message may be there.
    fn wait_failed(&self, id: &str) -> (ErrorKind, bool) {
        wait("the failure", || {
            matches!(self.row(id).delivery, Delivery::Failed { .. })
        });
        let row = self.row(id);
        let Delivery::Failed { error } = row.delivery else {
            panic!("no failure any more")
        };
        (error.kind, row.maybe_sent)
    }

    fn wait_send(&self, what: &str, send: &SendAvailability) {
        wait(what, || self.room.snapshot().header.send == *send);
    }
}

#[test]
fn a_held_send_stays_on_its_way_in_the_app() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let (id, url) = p.server("reading");
    let o = Open::new(&url, "demo-quiet");
    p.answer(id, "send", "hold");
    let mid = o.send("one").unwrap();
    wait("the request", || p.count(id, SEND) == 1);
    // It is on the server already; nothing may say so.
    let until = Instant::now() + Duration::from_secs(2);
    while Instant::now() < until {
        assert_eq!(o.row(&mid).delivery, Delivery::Sending);
        std::thread::sleep(Duration::from_millis(20));
    }
    p.answer(id, "send", "ok");
    o.wait_sent(&mid);

    // Told before the answer, the sockets' word is enough.
    p.echo(id, "before");
    p.answer(id, "send", "hold");
    let mid = o.send("two").unwrap();
    o.wait_sent(&mid);
    p.answer(id, "send", "ok");

    // Never told, the answer is.
    p.echo(id, "never");
    let mid = o.send("three").unwrap();
    o.wait_sent(&mid);
    assert!(p.sent_ids(id).iter().all(|(_, stored)| *stored));
}

#[test]
fn a_held_send_that_breaks_off_is_a_doubt_in_the_app() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let (id, url) = p.server("reading");
    let o = Open::new(&url, "demo-quiet");
    p.echo(id, "never");
    p.answer(id, "send", "hold");
    let mid = o.send("one").unwrap();
    wait("the request", || p.count(id, SEND) == 1);
    assert_eq!(o.row(&mid).delivery, Delivery::Sending);
    p.answer(id, "send", "cut");
    assert_eq!(o.wait_failed(&mid), (ErrorKind::Network, true));
    p.answer(id, "send", "ok");
    o.retry(&mid);
    o.wait_sent(&mid);
    assert_eq!(p.sent_ids(id), [(mid.clone(), true), (mid, false)]);
}

#[test]
fn a_closed_port_is_a_certain_failure_in_the_app() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let (id, url) = p.server("reading");
    let o = Open::new(&url, "demo-quiet");
    p.port(id, 0);
    wait("the end of the connection", || {
        o.app.account.state().connection != Connection::Online
    });
    let mid = o.send("one").unwrap();
    let (kind, maybe) = o.wait_failed(&mid);
    assert!(matches!(kind, ErrorKind::Network | ErrorKind::NotConnected));
    assert!(!maybe);
    assert_eq!(p.sent(id), [Value::Null; 0]);
    p.port(id, 1);
    o.retry(&mid);
    o.wait_sent(&mid);
    assert_eq!(p.sent_ids(id), [(mid, true)]);
}

/// The answer is lost and nobody tells: the reconnect brings the message, and
/// so does the look after a refused retry.
#[test]
fn a_lost_answer_is_found_out_by_the_app() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let (id, url) = p.server("reading");
    let o = Open::new(&url, "demo-quiet");
    let raw = Raw::new(&url);
    p.echo(id, "never");
    p.answer(id, "send", "lost");
    let first = o.send("one").unwrap();
    assert_eq!(o.wait_failed(&first), (ErrorKind::Network, true));
    let second = o.send("two").unwrap();
    assert_eq!(o.wait_failed(&second), (ErrorKind::Network, true));
    p.answer(id, "send", "ok");
    o.retry(&second);
    o.wait_sent(&second);
    assert_eq!(p.count(id, "/api/v1/chat.getMessage"), 1);
    p.ok("POST", &format!("/__mock/kill?id={id}"));
    o.wait_sent(&first);
    let kept = ids(&raw.messages("demo-quiet")).split_off(5);
    assert_eq!(kept, [first.as_str(), second.as_str()]);
    let listed = [(first, true), (second.clone(), true), (second, false)];
    assert_eq!(p.sent_ids(id), listed);
}

#[test]
fn the_app_tells_a_refusal_from_a_doubt() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let (id, url) = p.server("reading");
    let o = Open::new(&url, "demo-quiet");
    let refused = ErrorKind::Refused {
        refusal: Refusal::NotAllowed,
    };
    p.answer(id, "send", "refused");
    let mid = o.send("one").unwrap();
    assert_eq!(o.wait_failed(&mid), (refused, false));
    p.answer(id, "send", "limit");
    let mid = o.send("two").unwrap();
    let (kind, maybe) = o.wait_failed(&mid);
    assert!(matches!(kind, ErrorKind::RateLimited { .. }) && !maybe);
    for how in ["cut", "error"] {
        p.answer(id, "send", how);
        let mid = o.send(how).unwrap();
        assert!(o.wait_failed(&mid).1, "{how}");
        p.answer(id, "send", "ok");
        o.retry(&mid);
        o.wait_sent(&mid);
    }
    let path = format!("/__mock/setting?id={id}&key=Message_MaxAllowedSize&value=20");
    p.ok("POST", &path);
    let sends = p.count(id, SEND);
    let too_long = Err(FfiError::MessageTooLong { max: 20 });
    // The setting comes by the socket: the text fits the server until then.
    wait("the setting", || o.send(&"x".repeat(5_001)) == too_long);
    assert_eq!(o.send(&"x".repeat(21)), too_long);
    assert_eq!(p.count(id, SEND), sends);
}

#[test]
fn the_app_hears_when_a_room_closes_for_writing() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let (id, url) = p.server("reading");
    let o = Open::new(&url, "demo-quiet");
    // A read-only room is closed for all while the rights are not loaded.
    o.wait_send("the room", &SendAvailability::Allowed);
    for (state, send) in [
        ("ro", SendAvailability::ReadOnly),
        ("muted", SendAvailability::Muted),
        ("archived", SendAvailability::Archived),
    ] {
        p.state(id, "demo-quiet", &format!("{state}=1"));
        o.wait_send(state, &send);
        assert_eq!(o.room.snapshot().rows.len(), 5, "{state}");
        p.state(id, "demo-quiet", &format!("{state}=0"));
        o.wait_send(state, &SendAvailability::Allowed);
    }
    let encrypted = || o.room.snapshot().header.encryption.encrypted;
    p.state(id, "demo-quiet", "encrypted=1");
    wait("the encryption", encrypted);
    // Nothing readable goes into a room that is or was encrypted before the
    // person has agreed to it.
    let ask = |why| SendAvailability::AskUnencrypted {
        why,
        key_locked: false,
    };
    let off = ask(UnencryptedReason::ServerOff);
    assert_eq!(o.room.snapshot().header.send, off);
    p.state(id, "demo-quiet", "encrypted=0");
    wait("the end of the encryption", || !encrypted());
    o.wait_send("was encrypted", &ask(UnencryptedReason::RoomOff));

    let priya = o.app.open("demo-dm-priya");
    for (state, send) in [
        ("blocked", SendAvailability::BlockedByPartner),
        ("blocker", SendAvailability::YouBlocked),
    ] {
        p.state(id, "demo-dm-priya", &format!("{state}=1"));
        wait(state, || priya.snapshot().header.send == send);
        p.state(id, "demo-dm-priya", &format!("{state}=0"));
        wait(state, || {
            priya.snapshot().header.send == SendAvailability::Allowed
        });
    }
}

#[test]
fn a_quote_of_the_app_is_an_attachment() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let (_, url) = p.server("reading");
    let o = Open::new(&url, "demo-quiet");
    let quoting = ["demo-quiet-h004", "demo-quiet-h002"].map(str::to_owned);
    let mid = o.quote("Both", quoting.to_vec()).unwrap();
    o.wait_sent(&mid);
    let quoted = |r: &MessageRow| -> Vec<String> {
        let one = |a: &rustket_ffi::Attachment| match &a.content {
            AttachmentContent::Quote { message_id, .. } => message_id.clone(),
            _ => None,
        };
        r.attachments.iter().filter_map(one).collect()
    };
    wait("the quotes", || quoted(&o.row(&mid)) == quoting);
    let raw = Raw::new(&url);
    assert_eq!(
        list(&raw.messages("demo-quiet").last().unwrap()["attachments"]).len(),
        2
    );
}
