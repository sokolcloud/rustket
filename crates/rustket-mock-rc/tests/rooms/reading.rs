//! The scenes with a history, the requests about one room or message and
//! the controls of single messages.

use rustket_ffi::{
    AttachmentContent, BlockKind, MessageBody, MessageRow, Room, RoomClosedReason, RoomObserver,
    RoomReading, RoomTarget, TimelineSnapshot, UploadRow,
};

use super::*;

type Who = [(&'static str, String); 2];

/// A signed-in client without the facade.
pub struct Raw {
    pub url: String,
    pub who: Who,
}

impl Raw {
    pub fn new(url: &str) -> Self {
        let (status, who) = sign_in(url);
        assert_eq!(status, 200);
        Self {
            url: url.to_owned(),
            who,
        }
    }

    pub fn get(&self, path: &str) -> (u16, Value) {
        get(&self.url, &format!("/api/v1/{path}"), &self.who)
    }

    pub fn ok(&self, path: &str) -> Value {
        let (status, body) = self.get(path);
        assert_eq!((status, &body["success"]), (200, &json!(true)), "{path}");
        body
    }

    pub fn post(&self, path: &str, body: &Value) -> Option<(u16, Value)> {
        let [id, token] = &self.who;
        let headers = [(id.0, id.1.as_str()), (token.0, token.1.as_str())];
        let path = format!("/api/v1/{path}");
        let (status, body) = http(&self.url, "POST", &path, &headers, &body.to_string())?;
        Some((status, serde_json::from_str(&body).unwrap_or(Value::Null)))
    }

    fn read(&self, body: &Value) -> (u16, Value) {
        self.post("subscriptions.read", body).unwrap()
    }

    fn history(&self, query: &str) -> Value {
        self.ok(&format!("rooms.history?roomId={query}"))
    }

    /// The newest hundred, oldest first.
    pub fn messages(&self, rid: &str) -> Vec<Value> {
        let mut all = list(&self.history(&format!("{rid}&count=100"))["messages"]);
        all.reverse();
        all
    }

    pub fn sub(&self, rid: &str) -> Value {
        self.ok(&format!("subscriptions.getOne?roomId={rid}"))["subscription"].clone()
    }

    pub fn sync(&self, rid: &str, since: i64) -> Value {
        let since = iso(since);
        self.ok(&format!(
            "chat.syncMessages?roomId={rid}&lastUpdate={since}"
        ))["result"]
            .clone()
    }
}

pub fn list(v: &Value) -> Vec<Value> {
    v.as_array().unwrap().clone()
}

pub fn ids(messages: &[Value]) -> Vec<String> {
    let id = |m: &Value| m["_id"].as_str().unwrap().to_owned();
    messages.iter().map(id).collect()
}

/// The number in `<rid>-h<number>`.
fn number(m: &Value) -> usize {
    let id = m["_id"].as_str().unwrap();
    id.rsplit_once("-h").unwrap().1.parse().unwrap()
}

pub fn date(m: &Value) -> i64 {
    ms(m["ts"].as_str().unwrap())
}

fn iso(ms: i64) -> String {
    let at = chrono::DateTime::from_timestamp_millis(ms).unwrap();
    at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

fn lines(m: &Value) -> usize {
    m["msg"].as_str().unwrap().lines().count()
}

/// The clock of the scenes when their server starts.
pub const NOON: &str = "2026-12-21T12:00:00Z";

/// Asks as the app does, from the newest message to the first: a page
/// repeats the oldest message of the one before.
#[test]
fn a_long_room_comes_in_nine_pages() {
    let p = Program::start();
    let raw = Raw::new(&p.server("reading").1);
    let seen = raw.sub("demo-long")["ls"].as_str().unwrap().to_owned();
    let ask = format!("demo-long&count=50&showThreadMessages=false&lastSeen={seen}");
    let mut pages: Vec<Value> = vec![];
    let mut all: Vec<Value> = vec![];
    let mut before = String::new();
    loop {
        let page = raw.history(&format!("{ask}{before}"));
        let messages = list(&page["messages"]);
        let (newest, oldest) = (&messages[0], messages.last().unwrap());
        let cursor = |m: &Value| json!(date(m).to_string());
        // The first page starts at the newest message, every other has newer
        // ones.
        let next = (!before.is_empty()).then(|| cursor(newest));
        assert_eq!(page["cursor"]["next"], json!(next));
        let start = number(oldest) == 1;
        let previous = (!start).then(|| cursor(oldest));
        assert_eq!(page["cursor"]["previous"], json!(previous));
        let skip = usize::from(!before.is_empty());
        if skip == 1 {
            assert!(messages[0] == *all.last().unwrap(), "the repeated message");
        }
        all.extend_from_slice(&messages[skip..]);
        before = format!("&previous={}", date(oldest) + 1);
        pages.push(page);
        if start {
            break;
        }
    }
    let starts = pages
        .iter()
        .map(|p| number(&list(&p["messages"]).pop().unwrap()));
    let starts: Vec<_> = starts.collect();
    assert_eq!(starts, [351, 302, 253, 204, 155, 106, 57, 8, 1]);
    let numbers: Vec<_> = all.iter().map(number).collect();
    assert_eq!(numbers, (1..=400).rev().collect::<Vec<_>>());

    // What is unread and not on the page: `h280` to the page's start.
    let unread = |page: &Value| {
        let first = page.get("firstUnread").map(number);
        (first, page["unreadNotLoaded"].as_u64().unwrap())
    };
    assert_eq!(unread(&pages[0]), (Some(280), 71));
    assert_eq!(unread(&pages[1]), (Some(280), 22));
    assert!(pages[2..].iter().all(|page| unread(page) == (None, 0)));

    all.reverse();
    let author = |n: usize| all[n - 1]["u"]["username"].as_str().unwrap();
    let mut authors: Vec<_> = (1..=400).map(author).collect();
    authors.sort_unstable();
    authors.dedup();
    assert_eq!(authors.len(), 6);
    for (i, run) in all.chunks(3).enumerate() {
        let first = 3 * i + 1;
        assert!(run.iter().all(|m| m["u"] == run[0]["u"]), "run {i}");
        assert!(
            date(&run[run.len() - 1]) - date(&run[0]) < 120_000,
            "run {i}"
        );
        assert!(first == 1 || author(first) != author(first - 1), "run {i}");
        // None of the unread ones is the user's own.
        assert!(first < 280 || author(first) != "maya", "run {i}");
    }
    for (n, m) in (1..).zip(&all) {
        assert!(n == 1 || date(m) > date(&all[n - 2]), "message {n}");
        assert_eq!(m["t"].is_string(), n % 40 == 20, "message {n}");
        let expected = if n % 10 == 5 { 15..=40 } else { 1..=4 };
        assert!(expected.contains(&lines(m)), "message {n}");
    }
    assert!([280, 281, 282].iter().all(|n| author(*n) == "leo"));
    for (n, text) in [
        (200, "The date stays the 18th."),
        (280, "Shall we close the list today?"),
        (400, "See you at the stand-up."),
    ] {
        assert!(all[n - 1]["msg"] == text, "message {n}");
    }
    assert_eq!(date(&all[0]), ms("2026-12-01T08:00:00Z"));
    assert_eq!(date(&all[399]), ms("2026-12-21T11:00:00Z"));
    let seen = ms(&seen);
    assert!(date(&all[278]) < seen && seen < date(&all[279]));
}

#[test]
fn a_page_of_history_is_cut_as_the_server_cuts_it() {
    let p = Program::start();
    let raw = Raw::new(&p.server("reading").1);
    let count = |query: &str| list(&raw.history(query)["messages"]).len();
    assert_eq!(count("demo-long"), 20);
    assert_eq!(count("demo-long&count=7"), 7);
    assert_eq!(count("demo-long&count=250"), 100);
    let empty = raw.history("demo-empty&count=50");
    let nothing = json!({"messages": [], "cursor": {"next": null, "previous": null},
                         "unreadNotLoaded": 0, "success": true});
    assert_eq!(empty, nothing);

    // Forward: the messages right after the cursor, the newest first too.
    let short = raw.messages("demo-short");
    let from = date(&short[3]);
    let page = raw.history(&format!("demo-short&count=3&next={from}"));
    assert_eq!(
        ids(&list(&page["messages"])),
        [6, 5, 4].map(|i| ids(&short)[i].clone())
    );
    let cursor = |i: usize| date(&short[i]).to_string();
    assert_eq!(
        page["cursor"],
        json!({"next": cursor(6), "previous": cursor(4)})
    );
    let rest = raw.history(&format!("demo-short&count=50&next={}", cursor(6)));
    assert_eq!(rest["cursor"], json!({"next": null, "previous": cursor(7)}));

    // Messages of one time, in a scene without a clock: the id decides, not
    // which one came first (`m10` is before `m9`). A cursor leaves all of
    // them out.
    let (id, url) = p.server("rooms");
    let rooms = Raw::new(&url);
    let send = |at: &str| {
        let query = format!("do=message&rid=demo-design&from=leo&text=x&at={at}");
        p.room(id, &query)["id"].as_str().unwrap().to_owned()
    };
    let mut same: Vec<_> = (0..10).map(|_| send("2026-12-22T09:00:00Z")).collect();
    let newest = send("2026-12-22T09:00:01Z");
    assert!(same[9] < same[8]);
    same.sort_unstable_by(|a, b| b.cmp(a));
    let page = |query: &str| rooms.history(&format!("demo-design&{query}"));
    let got = |query: &str| ids(&list(&page(query)["messages"]));
    let at = ms("2026-12-22T09:00:00Z");
    assert_eq!(got("count=11")[1..], same);
    assert_eq!(got(&format!("count=10&previous={}", at + 1)), same);
    let older = got(&format!("count=10&previous={at}"));
    assert!(!older.is_empty() && older.iter().all(|id| !same.contains(id)));
    // What was seen at a message's own time is not unread.
    let unread = |seen: i64| {
        let page = page(&format!("count=1&lastSeen={}", iso(seen)));
        assert_eq!(ids(&list(&page["messages"])), [newest.as_str()]);
        (
            page["firstUnread"]["_id"].clone(),
            page["unreadNotLoaded"].clone(),
        )
    };
    assert_eq!(unread(at), (Value::Null, json!(0)));
    assert_eq!(unread(at - 1), (json!(same[9]), json!(10)));

    // Replies that the room does not show, and a type that it hides.
    let threads = |query: &str| ids(&list(&raw.history(query)["messages"]));
    let shown = threads("demo-blocks&count=100&showThreadMessages=false");
    let all = threads("demo-blocks&count=100");
    let reply = |id: &String| id == "demo-blocks-thread-r1" || id == "demo-blocks-thread-r2";
    assert_eq!(all.len(), shown.len() + 2);
    assert_eq!(all.iter().filter(|id| reply(id)).count(), 2);
    assert!(!shown.iter().any(reply));
    assert!(shown.iter().any(|id| id == "demo-blocks-in-thread"));
    assert_eq!(raw.messages("demo-hidden").len(), 9);
    let of_type = |m: &Value| m["t"] == "uj";
    let synced = list(&raw.sync("demo-hidden", 0)["updated"]);
    assert!(synced.len() == 10 && of_type(&synced[0]));
}

#[test]
fn requests_about_a_room_are_refused_as_the_server_does() {
    let p = Program::start();
    let raw = Raw::new(&p.server("reading").1);
    let kinds = [
        ("rooms.history", "invalid-params"),
        ("rooms.history?roomId=demo-long&count=0", "invalid-params"),
        ("rooms.history?roomId=demo-long&count=x", "invalid-params"),
        (
            "rooms.history?roomId=demo-long&lastSeen=x",
            "invalid-params",
        ),
        (
            "rooms.history?roomId=demo-long&previous=x",
            "error-invalid-cursor",
        ),
        (
            "rooms.history?roomId=demo-long&previous=-1",
            "error-invalid-cursor",
        ),
        (
            "rooms.history?roomId=demo-long&next=%2B1",
            "error-invalid-cursor",
        ),
        (
            "rooms.history?roomId=demo-long&previous=9999999999999999",
            "error-invalid-cursor",
        ),
        (
            "rooms.history?roomId=demo-long&previous=1&next=1",
            "error-cursor-conflict",
        ),
        // Looked at before the room.
        (
            "rooms.history?roomId=nowhere&previous=1&aroundId=x",
            "error-cursor-conflict",
        ),
        (
            "chat.syncMessages?lastUpdate=2026-12-21T00:00:00Z",
            "error-param-required",
        ),
        ("chat.syncMessages?roomId=demo-long", "error-param-required"),
        (
            "chat.syncMessages?roomId=demo-long&lastUpdate=x",
            "error-lastUpdate-param-invalid",
        ),
        (
            "chat.syncMessages?roomId=demo-closed&lastUpdate=2026-12-21T00:00:00Z",
            "error-not-allowed",
        ),
        (
            "chat.syncMessages?roomId=nowhere&lastUpdate=2026-12-21T00:00:00Z",
            "error-not-allowed",
        ),
        (
            "chat.getMessage?msgId=demo-closed-h001",
            "error-not-allowed",
        ),
        ("rooms.info", "error-roomid-param-not-provided"),
        ("rooms.info?roomId=nowhere", "error-room-not-found"),
        ("rooms.info?roomName=nowhere", "error-room-not-found"),
        ("rooms.info?roomId=demo-closed", "Not Allowed"),
        ("rooms.info?roomName=leads", "Not Allowed"),
    ];
    for (path, kind) in kinds {
        let (status, body) = raw.get(path);
        assert_eq!((status, &body["success"]), (400, &json!(false)), "{path}");
        assert_eq!(body["errorType"], kind, "{path}");
    }
    let failed = |error: &str| json!({"success": false, "error": error});
    for (path, status, body) in [
        (
            "rooms.history?roomId=nowhere",
            404,
            failed("Resource not found"),
        ),
        (
            "rooms.history?roomId=demo-closed",
            403,
            failed("unauthorized"),
        ),
        (
            "chat.getMessage?msgId=demo-long-h999",
            400,
            json!({"success": false}),
        ),
        (
            "chat.getMessage",
            400,
            failed("The \"msgId\" query parameter must be provided."),
        ),
        (
            "subscriptions.getOne",
            400,
            failed("The 'roomId' param is required"),
        ),
    ] {
        assert_eq!(raw.get(path), (status, body), "{path}");
    }
    let (_, body) = raw.get("rooms.history?roomId=demo-long&previous=x");
    assert_eq!(
        body["error"],
        "Invalid pagination cursor [error-invalid-cursor]"
    );
}

#[test]
fn a_room_and_a_message_are_found_alone() {
    let p = Program::start();
    let (id, url) = p.server("reading");
    let raw = Raw::new(&url);
    let (rooms, subs) = lists(&url);
    let of =
        |all: &[Value], key: &str, rid: &str| all.iter().find(|v| v[key] == rid).cloned().unwrap();
    let long = of(&rooms, "_id", "demo-long");
    assert!(raw.ok("rooms.info?roomId=demo-long")["room"] == long);
    assert!(raw.ok("rooms.info?roomName=release-planning")["room"] == long);
    assert!(raw.sub("demo-long") == of(&subs, "rid", "demo-long"));

    // A channel is open to all; the user is no member.
    let guests = raw.ok("rooms.info?roomName=guests")["room"].clone();
    assert!(guests["_id"] == "demo-outside" && guests["msgs"] == 30);
    assert_eq!(raw.sub("demo-outside"), Value::Null);
    assert_eq!(raw.sub("demo-closed"), Value::Null);
    let messages = raw.messages("demo-outside");
    assert_eq!(messages.len(), 30);
    let one = raw.ok("chat.getMessage?msgId=demo-outside-h010");
    assert!(one["message"] == messages[9]);

    // A discussion names its parent.
    let discussion = Raw::new(&p.server("rooms").1).ok("rooms.info?roomId=demo-thread-panel");
    assert_eq!(discussion["parent"]["_id"], "demo-engineering");

    // One that was removed from a private room may not look into it any more.
    p.room(id, "do=remove&rid=demo-invited");
    assert_eq!(raw.get("rooms.history?roomId=demo-invited").0, 403);
}

/// Rows, last seen times and marks, as the table of `scenes.rs` has them.
#[test]
fn reading_holds_the_rooms_of_its_table() {
    let p = Program::start();
    let url = p.server("reading").1;
    let raw = Raw::new(&url);
    let (rooms, subs) = lists(&url);
    let table = [
        // Name, kind, messages, unread, alert.
        ("demo-long", "release-planning", "c", 400, 0, true),
        ("demo-short", "standup", "c", 12, 0, true),
        ("demo-dm-priya", "Priya Raman", "d", 130, 30, true),
        ("demo-blocks", "formatting", "c", 42, 0, false),
        ("demo-quiet", "quiet-corner", "c", 5, 0, false),
        ("demo-empty", "new-room", "c", 0, 0, false),
        ("demo-invited", "offsite", "p", 40, 1, true),
        ("demo-hidden", "arrivals", "c", 10, 0, true),
        ("demo-threads", "roadmap", "c", 8, 0, true),
        ("demo-notices", "notices", "c", 3, 0, false),
        ("demo-secret", "platform-team", "p", 3, 0, false),
    ];
    assert_eq!((rooms.len(), subs.len()), (table.len(), table.len()));
    for (i, (rid, name, t, count, unread, alert)) in table.into_iter().enumerate() {
        let (room, sub) = (&rooms[i], &subs[i]);
        assert_eq!((&room["_id"], &sub["rid"]), (&json!(rid), &json!(rid)));
        assert_eq!(sub["fname"], name, "{rid}");
        assert_eq!(
            (&room["t"], &room["msgs"]),
            (&json!(t), &json!(count)),
            "{rid}"
        );
        assert_eq!(sub["unread"], unread, "{rid}");
        assert_eq!(sub["alert"], alert, "{rid}");
        // Everything is older than the scene's clock.
        assert!(ms(room["_updatedAt"].as_str().unwrap()) < ms(NOON), "{rid}");
        let messages = raw.messages(rid);
        assert!(messages.iter().all(|m| date(m) < ms(NOON)), "{rid}");
        let last = room["lastMessage"].as_object().map(|m| &m["_id"]);
        let shown = messages.last().map(|m| &m["_id"]);
        assert!(rid == "demo-threads" || last == shown, "the last of {rid}");
    }
    let seen = |rid: &str| ms(raw.sub(rid)["ls"].as_str().unwrap());
    let between = |rid: &str, messages: &[Value], n: usize| {
        let seen = seen(rid);
        date(&messages[n - 2]) < seen && seen < date(&messages[n - 1])
    };
    let by = |m: &Value| m["u"]["username"].as_str().unwrap().to_owned();

    let short = raw.messages("demo-short");
    assert!(between("demo-short", &short, 9));
    assert!(short.iter().all(|m| lines(m) == 1));
    assert!(short.iter().all(|m| date(m) >= ms("2026-12-21T00:00:00Z")));
    assert!(short[8..].iter().all(|m| by(m) != "maya"));

    let direct = raw.messages("demo-dm-priya");
    // The newest hundred: from `h031`.
    let direct_at = |n: usize| &direct[n - 31];
    assert_eq!(number(&direct[0]), 31);
    assert!(between("demo-dm-priya", &direct, 101 - 30));
    for n in 101..=130 {
        let m = direct_at(n);
        assert!(by(m) == "priya" && lines(m) <= 2, "message {n}");
    }
    assert!((81..=100).all(|n| (6..=10).contains(&lines(direct_at(n)))));

    let invited = raw.sub("demo-invited");
    assert!(invited.get("ls").is_none() && invited.get("status").is_none());
    let hidden = list(&raw.sync("demo-hidden", 0)["updated"]);
    let seen_there = seen("demo-hidden");
    let after: Vec<_> = hidden.iter().filter(|m| date(m) > seen_there).collect();
    assert!(after.len() == 1 && after[0]["t"] == "uj");
    let threads = raw.sub("demo-threads");
    assert_eq!(
        threads["tunread"],
        json!(["demo-threads-h002", "demo-threads-h004"])
    );
    let shown = list(&raw.history("demo-threads&showThreadMessages=false")["messages"]);
    assert_eq!(shown.len(), 6);
    let parents: Vec<_> = shown.iter().filter(|m| m["tcount"] == 1).collect();
    assert_eq!(parents.len(), 2);
    let quiet = raw.messages("demo-quiet");
    let mut days: Vec<_> = quiet.iter().map(|m| date(m) / 86_400_000).collect();
    days.dedup();
    assert_eq!(days.len(), 2);
    let secret = raw.messages("demo-secret");
    assert!(secret.iter().all(|m| m["t"] == "e2e"));
    let notices = rooms.iter().find(|r| r["_id"] == "demo-notices").unwrap();
    assert_eq!(notices["ro"], true);
}

#[test]
fn many_messages_has_three_thousand() {
    let p = Program::start();
    let url = p.server("many-messages").1;
    let raw = Raw::new(&url);
    let mut before = String::new();
    let mut numbers: Vec<usize> = vec![];
    loop {
        let page = raw.history(&format!("demo-many&count=100{before}"));
        numbers.extend(list(&page["messages"]).iter().map(number));
        match page["cursor"]["previous"].as_str() {
            Some(cursor) => before = format!("&previous={cursor}"),
            None => break,
        }
    }
    assert!(numbers.into_iter().eq((1..=3_000).rev()));
    let (rooms, subs) = lists(&url);
    let rids: Vec<_> = rooms.iter().map(|r| r["_id"].as_str().unwrap()).collect();
    assert_eq!(rids, ["demo-many", "demo-quiet"]);
    assert!(subs.iter().all(|s| s["alert"] == false && s["unread"] == 0));
}

#[test]
fn the_scene_has_a_clock_of_its_own() {
    let p = Program::start();
    let started = Instant::now();
    let (id, url) = p.server("reading");
    let raw = Raw::new(&url);
    let noon = ms(NOON);
    // At most as long after noon as the server is up.
    let now = |at: i64| {
        let up = i64::try_from(started.elapsed().as_millis()).unwrap();
        at >= noon && at <= noon + up + 1_000
    };
    assert_eq!(raw.read(&json!({"rid": "demo-short"})).0, 200);
    let sub = raw.sub("demo-short");
    let at = |v: &Value| ms(v.as_str().unwrap());
    assert!(now(at(&sub["ls"])) && now(at(&sub["_updatedAt"])));

    let made = p.room(id, "do=message&rid=demo-short&from=leo&text=one");
    let mid = made["id"].as_str().unwrap();
    let m = raw.ok(&format!("chat.getMessage?msgId={mid}"))["message"].clone();
    assert!(now(at(&m["ts"])) && now(at(&m["_updatedAt"])));
    assert!(at(&m["ts"]) > at(&sub["ls"]));
    let room = raw.ok("rooms.info?roomId=demo-short")["room"].clone();
    assert_eq!(
        (&room["lm"], &room["lastMessage"]["_id"]),
        (&m["ts"], &json!(mid))
    );

    p.room(id, &format!("do=edit&rid=demo-short&id={mid}&text=two"));
    let m = raw.ok(&format!("chat.getMessage?msgId={mid}"))["message"].clone();
    assert!(now(at(&m["editedAt"])) && at(&m["editedAt"]) > at(&m["ts"]));
    p.room(id, &format!("do=delete&rid=demo-short&id={mid}"));
    let gone = raw.sync("demo-short", noon)["deleted"].clone();
    assert!(now(at(&gone[0]["_deletedAt"])));

    let sent = json!({"message": {"_id": "mine", "rid": "demo-short", "msg": "x"}});
    let (_, answer) = raw.post("chat.sendMessage", &sent).unwrap();
    assert!(now(at(&answer["message"]["ts"])));

    // Who changed since, for ten minutes of the scene's time. Maya, Priya
    // and Leo are there from the start, Sam since now.
    p.presence(id, "sam", "busy");
    let presence = |from: i64| {
        let answer = raw.ok(&format!("users.presence?from={}", iso(from)));
        (answer["full"] == true, list(&answer["users"]).len())
    };
    assert_eq!(presence(noon), (false, 1));
    assert_eq!(presence(noon + 9 * 60_000), (false, 0));
    assert_eq!(presence(noon - 11 * 60_000), (true, 4));

    let path = format!("/__mock/rooms?id={id}&do=message&rid=demo-short&from=leo&text=x");
    let (status, body) = p.call("POST", &format!("{path}&at=2026-12-21T11:59:00Z"));
    assert_eq!(status, 400);
    assert!(body["error"].as_str().unwrap().starts_with("at "));
}

#[test]
fn a_read_room_is_unread_again_with_the_next_message() {
    let p = Program::start();
    let (id, url) = p.server("reading");
    let raw = Raw::new(&url);
    let before = now_ms();
    let read = json!({"rid": "demo-dm-priya", "readThreads": true});
    assert_eq!(raw.read(&read), (200, json!({"success": true})));
    let sub = raw.sub("demo-dm-priya");
    assert_eq!((&sub["alert"], &sub["unread"]), (&json!(false), &json!(0)));
    let seen = sub["ls"].as_str().unwrap().to_owned();

    let made: Vec<_> = ["one", "two"]
        .map(|text| {
            p.room(
                id,
                &format!("do=message&rid=demo-dm-priya&from=priya&text={text}"),
            )
        })
        .into();
    let made: Vec<_> = made.iter().map(|m| m["id"].as_str().unwrap()).collect();
    let sub = raw.sub("demo-dm-priya");
    assert_eq!((&sub["alert"], &sub["unread"]), (&json!(true), &json!(2)));
    assert_eq!(sub["ls"], seen);
    // On a page of one the second is there, the first is missing.
    let page = raw.history(&format!("demo-dm-priya&count=1&lastSeen={seen}"));
    assert_eq!(ids(&list(&page["messages"])), [made[1]]);
    assert_eq!(page["firstUnread"]["_id"], made[0]);
    assert_eq!(page["unreadNotLoaded"], 1);

    // The threads stay unread, and the room with them, unless they are read
    // too. The older name of the room's field is known.
    assert_eq!(raw.read(&json!({"roomId": "demo-threads"})).0, 200);
    let sub = raw.sub("demo-threads");
    assert_eq!(
        (&sub["alert"], &sub["tunread"].as_array().map(Vec::len)),
        (&json!(true), &Some(2))
    );
    assert_eq!(
        raw.read(&json!({"rid": "demo-threads", "readThreads": true}))
            .0,
        200
    );
    let sub = raw.sub("demo-threads");
    assert!(sub["alert"] == false && sub.get("tunread").is_none());

    let refused = json!({"success": false, "error": "error-invalid-subscription"});
    for rid in ["nowhere", "demo-outside"] {
        assert_eq!(
            raw.read(&json!({"rid": rid})),
            (400, refused.clone()),
            "{rid}"
        );
    }
    // One that is cut off never reached the server.
    p.answer(id, "read", "cut");
    assert!(raw.post("subscriptions.read", &read).is_none());
    p.answer(id, "read", "ok");
    let after = now_ms();
    let mut reads = list(&p.ok("GET", &format!("/__mock/reads?id={id}"))["reads"]);
    let mut last = before;
    for read in &mut reads {
        let at = read.as_object_mut().unwrap().remove("atMs").unwrap();
        let at = at.as_i64().unwrap();
        // The clock and the time since the request, both cut to milliseconds.
        assert!(at >= last - 1 && at <= after, "the time of a read");
        last = at;
    }
    assert_eq!(
        json!(reads),
        json!([
            {"rid": "demo-dm-priya", "readThreads": true, "newest": "demo-dm-priya-h130"},
            {"rid": "demo-threads", "readThreads": false, "newest": "demo-threads-h004-r1"},
            {"rid": "demo-threads", "readThreads": true, "newest": "demo-threads-h004-r1"},
            {"rid": "nowhere", "readThreads": false, "newest": null},
            {"rid": "demo-outside", "readThreads": false, "newest": "demo-outside-h030"},
        ])
    );
    assert_eq!(p.call("GET", "/__mock/reads?id=9").0, 404);
}

/// The controls of single messages on a raw WebSocket: the events between
/// one control and the next.
#[test]
fn an_edit_a_deletion_and_typing_are_told() {
    let p = Program::start();
    let (id, url) = p.server("reading");
    let raw = Raw::new(&url);
    let mut ws = open_ddp(&url);
    resume(&mut ws, &raw.who[1].1);
    for (n, (stream, event)) in [
        ("notify-user", "demo-maya/subscriptions-changed"),
        ("notify-user", "demo-maya/rooms-changed"),
        ("room-messages", "__my_messages__"),
        ("notify-room", "demo-quiet/deleteMessage"),
        ("notify-room", "demo-quiet/user-activity"),
        ("notify-logged", "updateAvatar"),
    ]
    .into_iter()
    .enumerate()
    {
        let frame = json!({"msg": "sub", "id": format!("s{n}"),
                           "name": format!("stream-{stream}"), "params": [event, false]});
        assert_eq!(ask(&mut ws, &frame)["msg"], "ready");
    }
    let mut events = |what: &str, act: &dyn Fn() -> Value, expected: &[&str]| {
        let answer = act();
        let end = format!("/__mock/avatar?id={id}&user=ines&how=letter");
        p.ok("POST", &end);
        let mut frames: Vec<Value> = vec![];
        loop {
            let frame = ws.read().unwrap();
            let frame: Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
            if told(&frame) == "notify-logged updateAvatar ines false" {
                break;
            }
            frames.push(frame);
        }
        let all: Vec<_> = frames.iter().map(told).collect();
        assert_eq!(all, expected, "{what}");
        assert!(frames.iter().all(has_event_dates), "the dates of {what}");
        let args = frames.iter().map(|f| f["fields"]["args"].clone());
        (answer, args.collect::<Vec<_>>())
    };
    let sub = "notify-user subscriptions-changed updated demo-quiet-sub";
    let room = "notify-user rooms-changed updated demo-quiet";
    let message = "room-messages __my_messages__ demo-quiet none";

    let control = |query: &'static str| {
        let p = &p;
        move || p.room(id, query)
    };
    let send = control("do=message&rid=demo-quiet&from=priya&text=one");
    let (made, args) = events("a message", &send, &[sub, message, room]);
    assert_eq!(made, json!({"id": args[1][0]["_id"]}));
    let newest = made["id"].as_str().unwrap().to_owned();

    // The room's last message changes with it, an older one leaves the room
    // alone. A line gets a paragraph.
    let edit = || {
        let text = "text=*first*%0A%0A@leo";
        p.room(id, &format!("do=edit&rid=demo-quiet&id={newest}&{text}"))
    };
    let (_, args) = events("the last one's edit", &edit, &[message, room]);
    let m = &args[0][0];
    assert!(m["msg"] == "*first*\n\n@leo" && args[1][1]["lastMessage"] == *m);
    let kinds: Vec<_> = list(&m["md"]).iter().map(|b| b["type"].clone()).collect();
    assert_eq!(kinds, ["PARAGRAPH", "LINE_BREAK", "PARAGRAPH"]);
    // The text as it is, without markup and mentions.
    let line = |text: &str| json!([{"type": "PLAIN_TEXT", "value": text}]);
    assert_eq!(m["md"][0]["value"], line("*first*"));
    assert_eq!(m["md"][2]["value"], line("@leo"));
    assert_eq!(m["mentions"], json!([]));
    assert_eq!(m["editedAt"], m["_updatedAt"]);
    assert_eq!(m["editedBy"]["username"], "priya");
    let edit = control("do=edit&rid=demo-quiet&id=demo-quiet-h003&text=new");
    let (_, args) = events("an older one's edit", &edit, &[message]);
    assert_eq!(args[0][0]["_id"], "demo-quiet-h003");
    let stored = raw.ok("chat.getMessage?msgId=demo-quiet-h003");
    assert!(stored["message"]["msg"] == "new" && stored["message"]["editedAt"].is_string());
    let synced = list(&raw.sync("demo-quiet", ms(NOON))["updated"]);
    assert_eq!(ids(&synced), [newest.as_str(), "demo-quiet-h003"]);

    let delete = || p.room(id, &format!("do=delete&rid=demo-quiet&id={newest}"));
    let told = format!("notify-room demo-quiet/deleteMessage {newest}");
    let (_, args) = events("a deletion", &delete, &[&told, room]);
    assert_eq!(args[0], json!([{"_id": newest}]));
    let after = &args[1][1];
    assert_eq!(
        (&after["msgs"], &after["lastMessage"]["_id"]),
        (&json!(5), &json!("demo-quiet-h005"))
    );
    assert_eq!(raw.get(&format!("chat.getMessage?msgId={newest}")).0, 400);
    assert_eq!(raw.messages("demo-quiet").len(), 5);
    let gone = raw.sync("demo-quiet", ms(NOON))["deleted"].clone();
    assert!(gone[0]["_id"] == newest.as_str() && list(&gone).len() == 1);
    let later = ms(gone[0]["_deletedAt"].as_str().unwrap());
    assert_eq!(raw.sync("demo-quiet", later)["deleted"], json!([]));
    assert_eq!(raw.sync("demo-short", ms(NOON))["deleted"], json!([]));

    let typing = control("do=typing&rid=demo-quiet&from=tomas&on=1");
    events(
        "typing",
        &typing,
        &[r#"notify-room demo-quiet/user-activity Tomás Novak ["user-typing"] {}"#],
    );
    let typing = control("do=typing&rid=demo-quiet&from=tomas&on=0");
    events(
        "no typing",
        &typing,
        &["notify-room demo-quiet/user-activity Tomás Novak [] {}"],
    );

    // What the app itself reads is told to the user's other devices.
    let read = || raw.read(&json!({"rid": "demo-quiet"})).1;
    let (_, args) = events("a read", &read, &[sub]);
    assert!(args[0][1]["alert"] == false && args[0][1]["ls"]["$date"].is_i64());

    // And what they mark unread to the app: from just before that message on.
    // One that is unread already changes nothing.
    let unread = control("do=unread&rid=demo-quiet&id=demo-quiet-h003");
    let (_, args) = events("a mark unread", &unread, &[sub]);
    let now = &args[0][1];
    assert_eq!((&now["alert"], &now["unread"]), (&json!(true), &json!(1)));
    let stored = raw.ok("chat.getMessage?msgId=demo-quiet-h003");
    let first = ms(stored["message"]["ts"].as_str().unwrap());
    assert_eq!(now["ls"]["$date"], first - 1);
    let listed = raw.sub("demo-quiet");
    assert_eq!(ms(listed["ls"].as_str().unwrap()), first - 1);
    let later = control("do=unread&rid=demo-quiet&id=demo-quiet-h004");
    events("a mark unread of an unread message", &later, &[]);
    assert_eq!(raw.sub("demo-quiet"), listed);
}

#[test]
fn a_change_of_a_message_that_cannot_be_is_refused() {
    let p = Program::start();
    let (id, url) = p.server("reading");
    let raw = Raw::new(&url);
    let before = (lists(&url), raw.messages("demo-blocks"));
    for query in [
        "do=edit&rid=demo-quiet&id=demo-quiet-h003",
        "do=edit&rid=demo-quiet&text=x",
        "do=edit&rid=demo-quiet&id=demo-long-h003&text=x",
        "do=edit&rid=nowhere&id=demo-quiet-h003&text=x",
        "do=edit&rid=demo-blocks&id=demo-blocks-system&text=x",
        "do=edit&rid=demo-outside&id=demo-outside-h001&text=x",
        "do=delete&rid=demo-quiet",
        "do=delete&rid=demo-quiet&id=nothing",
        "do=delete&rid=nowhere&id=demo-quiet-h003",
        "do=delete&rid=demo-blocks&id=demo-blocks-thread",
        "do=delete&rid=demo-blocks&id=demo-blocks-in-thread",
        "do=unread&rid=demo-quiet",
        "do=unread&rid=demo-quiet&id=demo-long-h003",
        "do=unread&rid=nowhere&id=demo-quiet-h003",
        "do=typing&rid=demo-quiet&from=leo",
        "do=typing&rid=demo-quiet&from=leo&on=true",
        "do=typing&rid=demo-quiet&from=nobody&on=1",
        "do=typing&rid=demo-dm-priya&from=leo&on=1",
        "do=typing&rid=nowhere&from=leo&on=1",
    ] {
        let (status, body) = p.call("POST", &format!("/__mock/rooms?id={id}&{query}"));
        assert_eq!(status, 400, "{query}");
        assert!(body["error"].is_string(), "{query}");
    }
    // The server marks nothing unread from the user's own message on.
    let own = raw.messages("demo-blocks");
    let own = own.iter().find(|m| m["u"]["username"] == "maya").unwrap();
    let own = own["_id"].as_str().unwrap();
    let query = format!("/__mock/rooms?id={id}&do=unread&rid=demo-blocks&id={own}");
    assert_eq!(p.call("POST", &query).0, 400);
    assert!((lists(&url), raw.messages("demo-blocks")) == before);
    let (plain, _) = p.server("fixtures");
    assert_eq!(p.call("GET", &format!("/__mock/reads?id={plain}")).0, 400);
}

/// The five kinds of an open room, each answered in every way.
#[test]
fn the_requests_of_an_open_room_are_answered_on_command() {
    let p = Program::start();
    let (id, url) = p.server("reading");
    let raw = Arc::new(Raw::new(&url));
    let since = "lastUpdate=2026-12-21T11:59:00Z";
    for (on, path) in [
        ("history", "rooms.history?roomId=demo-long".to_owned()),
        (
            "sync",
            format!("chat.syncMessages?roomId=demo-long&{since}"),
        ),
        ("info", "rooms.info?roomId=demo-long".to_owned()),
        ("message", "chat.getMessage?msgId=demo-long-h200".to_owned()),
        ("read", "subscriptions.read".to_owned()),
    ] {
        let ask = {
            let (raw, path) = (raw.clone(), path.clone());
            move || {
                if on == "read" {
                    return raw.post(&path, &json!({"rid": "demo-long"}));
                }
                let headers = raw.who.each_ref().map(|(k, v)| (*k, v.as_str()));
                let path = format!("/api/v1/{path}");
                let (status, body) = http(&raw.url, "GET", &path, &headers, "")?;
                Some((status, serde_json::from_str(&body).unwrap_or(Value::Null)))
            }
        };
        let name = path.split('?').next().unwrap();
        let held = p.held(id, on, &format!("/api/v1/{name}"), ask.clone());
        assert_eq!(held.unwrap().0, 200, "{on}");
        p.answer(id, on, "cut");
        assert!(ask().is_none(), "{on}");
        p.answer(id, on, "error");
        for _ in 0..2 {
            let (status, body) = ask().unwrap();
            assert_eq!((status, &body["success"]), (500, &json!(false)), "{on}");
        }
        // Once.
        p.answer(id, on, "limit");
        let before = now_ms();
        let headers = raw.who.each_ref().map(|(k, v)| (*k, v.as_str()));
        let method = if on == "read" { "POST" } else { "GET" };
        let whole = format!("/api/v1/{path}");
        let body = json!({"rid": "demo-long"}).to_string();
        let (head, _) = exchange(&raw.url, method, &whole, &headers, &body).unwrap();
        assert!(head.starts_with("HTTP/1.1 429"), "{on}");
        let mut names = head.lines().filter_map(|l| l.split_once(": "));
        let reset = names.find(|(k, _)| k.eq_ignore_ascii_case("x-ratelimit-reset"));
        let reset: i64 = reset.unwrap().1.parse().unwrap();
        assert!((before + 2_000..=now_ms() + 2_000).contains(&reset), "{on}");
        assert_eq!(ask().unwrap().0, 200, "{on}");
        if on != "history" {
            p.answer(id, on, "not-found");
            assert_eq!(ask().unwrap(), (404, Value::Null), "{on}");
            p.answer(id, on, "ok");
        }
    }
}

struct Quiet;

impl RoomObserver for Quiet {
    fn on_timeline(&self, _: TimelineSnapshot) -> Result<(), FfiError> {
        Ok(())
    }

    fn on_closed(&self, _: RoomClosedReason) -> Result<(), FfiError> {
        Ok(())
    }

    fn on_uploads(&self, _: Vec<UploadRow>) -> Result<(), FfiError> {
        Ok(())
    }
}

impl App {
    fn target(&self, target: RoomTarget) -> Result<Arc<Room>, FfiError> {
        let a = self.account.clone();
        on_app(async move { a.open_target(target, Arc::new(Quiet)).await })
    }

    /// The room with its first page.
    pub fn open(&self, rid: &str) -> Arc<Room> {
        let rid = rid.to_owned();
        let room = self.target(RoomTarget::Room { rid }).unwrap();
        wait("the first page", || room.snapshot().first_page_loaded);
        room
    }
}

/// Every kind of block, body and attachment is somewhere in `demo-blocks`.
/// The matches have no wildcard: a new kind needs a message there.
#[test]
fn formatting_has_every_kind_of_block() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let url = p.server("reading").1;
    let (app, _) = App::listed(&url);
    let room = app.open("demo-blocks");
    let rows = room.snapshot().rows;
    // Without the two replies that the room does not show.
    assert_eq!(rows.len(), 40);
    let block = |kind: &BlockKind| match kind {
        BlockKind::Paragraph => 0,
        BlockKind::Heading { .. } => 1,
        BlockKind::Code { .. } => 2,
        BlockKind::ListItem { .. } => 3,
        BlockKind::Task { .. } => 4,
        BlockKind::BigEmoji => 5,
        BlockKind::Rule => 6,
    };
    let body = |body: &MessageBody| match body {
        MessageBody::Rich { .. } => 0,
        MessageBody::System { .. } => 1,
        MessageBody::Encrypted { .. } => 2,
        MessageBody::Removed => 3,
    };
    let attachment = |content: &AttachmentContent| match content {
        AttachmentContent::Image { .. } => 0,
        AttachmentContent::File { .. } => 1,
        AttachmentContent::Quote { .. } => 2,
        AttachmentContent::Card { .. } => 3,
        AttachmentContent::LinkPreview { .. } => 4,
        AttachmentContent::Removed => 5,
    };
    let (mut blocks, mut bodies, mut attachments) = ([0; 7], [0; 4], [0; 6]);
    for row in &rows {
        bodies[body(&row.body)] += 1;
        if let MessageBody::Rich { text, .. } = &row.body {
            for b in &text.blocks {
                blocks[block(&b.kind)] += 1;
            }
        }
        for a in &row.attachments {
            attachments[attachment(&a.content)] += 1;
        }
    }
    assert!(!blocks.contains(&0), "{blocks:?}");
    assert!(!bodies.contains(&0), "{bodies:?}");
    assert!(!attachments.contains(&0), "{attachments:?}");

    let row = |word: &str| -> &MessageRow {
        let id = format!("demo-blocks-{word}");
        let row = rows.iter().find(|r| r.id == id);
        row.unwrap_or_else(|| panic!("{id} is missing"))
    };
    let text = |word: &str| match &row(word).body {
        MessageBody::Rich { text, .. } => text.clone(),
        _ => panic!("{word} has no text"),
    };
    let plain = |word: &str| -> String {
        let blocks = text(word).blocks;
        let line = |b: &rustket_ffi::TextBlock| -> String {
            b.spans.iter().map(|s| s.text.as_str()).collect()
        };
        blocks.iter().map(line).collect::<Vec<_>>().join("\n")
    };
    // One span with every style at once.
    let spans = |word: &str| -> Vec<_> {
        text(word)
            .blocks
            .into_iter()
            .flat_map(|b| b.spans)
            .collect()
    };
    assert!(
        spans("text")
            .iter()
            .any(|s| s.bold && s.italic && s.strike && s.code)
    );
    let kinds = |word: &str| -> Vec<_> { text(word).blocks.into_iter().map(|b| b.kind).collect() };
    let levels: Vec<_> = (1..=4).map(|level| BlockKind::Heading { level }).collect();
    assert_eq!(kinds("headings"), levels);
    let item = |number| BlockKind::ListItem {
        ordered: number > 0,
        number: (number > 0).then_some(number),
        level: 0,
    };
    assert_eq!(kinds("lists"), [0, 0, 0, 3, 4].map(item));
    let code = plain("code");
    assert_eq!(code.lines().count(), 12);
    assert_eq!(code.lines().filter(|l| l.chars().count() == 200).count(), 1);
    assert_eq!(spans("spoiler").iter().filter(|s| s.spoiler).count(), 3);
    let both = spans("spoiler-link");
    assert_eq!(both.iter().filter(|s| s.spoiler).count(), 1);
    let link = both.iter().find_map(|s| s.link.as_deref());
    assert_eq!(link, Some(format!("{url}/handbook").as_str()));
    let many = row("many");
    assert_eq!((many.attachments.len(), many.more_attachments), (32, 3));
    let reactions = &row("reactions").reactions;
    assert_eq!(reactions.len(), 3);
    assert_eq!(reactions.iter().filter(|r| r.mine).count(), 1);
    let many = row("reactions-many");
    assert_eq!((many.reactions.len(), many.more_reactions), (50, 2));
    // All of them are known emoji.
    assert!(
        many.reactions
            .iter()
            .chain(reactions)
            .all(|r| !r.emoji.contains(':'))
    );
    let thread = row("thread").thread.clone().unwrap();
    assert_eq!(thread.replies, 3);
    assert_eq!(thread.last_reply_ms, Some(row("in-thread").ts_ms));
    let parent = Some("demo-blocks-thread".to_owned());
    assert!(row("in-thread").tmid == parent);
    assert!(row("in-thread-far").tmid.is_some() && row("in-thread-far").tmid != parent);
    assert!(row("edited").edited && !row("text").edited);
    assert!(row("alias").author.name == "Build Bot");
    assert!(row("ignored").collapsed.is_some());
    assert!(row("call").call.is_some());
    assert!(plain("long").chars().count() > 19_000);
    assert_eq!(plain("line").chars().count(), 3_000);
    assert_eq!(plain("tall").chars().count(), 201);

    // Where the links lead.
    let links: Vec<_> = spans("links").into_iter().filter_map(|s| s.link).collect();
    assert_eq!(links.len(), 7);
    let target = |link: &str| {
        let (a, link) = (app.account.clone(), link.to_owned());
        let found = on_app(async move { a.link_target(link).await })?;
        let of = match found.target {
            RoomTarget::Room { rid } => rid,
            RoomTarget::Name { name } => format!("#{name}"),
            RoomTarget::User { .. } | RoomTarget::Users { .. } => panic!("a person"),
        };
        Some((of, found.message_id))
    };
    let targets: Vec<_> = links.iter().map(|l| target(l)).collect();
    let to = |room: &str, id: &str| Some((room.to_owned(), id.to_owned()));
    assert_eq!(
        targets,
        [
            None,
            None,
            None,
            to("demo-long", "demo-long-h200"),
            to("#guests", "demo-outside-h010"),
            to("#leads", "demo-closed-h001"),
            to("demo-long", "demo-long-h999"),
        ]
    );
    for (word, id) in [
        ("reply", "demo-long-h280"),
        ("reply-here", "demo-blocks-text"),
    ] {
        let quoted = row(word).attachments.iter().find_map(|a| match &a.content {
            AttachmentContent::Quote {
                message_id, text, ..
            } => {
                assert!(text.is_some(), "{word}");
                message_id.clone()
            }
            _ => None,
        });
        assert_eq!(quoted.as_deref(), Some(id), "{word}");
    }
}

#[test]
fn an_unread_room_waits_as_its_table_says() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let (id, url) = p.server("reading");
    let (app, _) = App::listed(&url);
    let raw = Raw::new(&url);
    for (rid, reading, first) in [
        ("demo-long", RoomReading::OlderMessages, None),
        (
            "demo-short",
            RoomReading::FirstUnread,
            Some("demo-short-h009"),
        ),
        (
            "demo-dm-priya",
            RoomReading::FirstUnread,
            Some("demo-dm-priya-h101"),
        ),
    ] {
        let room = app.open(rid);
        room.set_visible(true);
        let is = || {
            let s = room.snapshot();
            s.reading == reading && s.first_unread_id.as_deref() == first
        };
        wait(rid, is);
        room.detach();
    }

    // Opening marks these two: one was never opened before, in the other
    // only a row that the room hides is new.
    let invited = app.open("demo-invited");
    let hidden = app.open("demo-hidden");
    let threads = app.open("demo-threads");
    let reads = || list(&p.ok("GET", &format!("/__mock/reads?id={id}"))["reads"]);
    let sync = "/api/v1/chat.syncMessages";
    let asked = || {
        let rids = p.asked(id, sync, "roomId");
        rids.iter()
            .position(|rid| rid.as_deref() == Some("demo-hidden"))
    };
    p.answer(id, "sync", "hold");
    for room in [&threads, &invited, &hidden] {
        room.set_visible(true);
    }
    // The hidden row is not on a page: the app asks for it, and the room
    // stays unread until the answer.
    wait("the question about demo-hidden", || asked().is_some());
    assert_eq!(hidden.snapshot().reading, RoomReading::AskingServer);
    assert!(reads().iter().all(|r| r["rid"] != "demo-hidden"));
    let since = p.asked(id, sync, "lastUpdate")[asked().unwrap()].clone();
    p.answer(id, "sync", "ok");
    // What the app asked for brings the row that explains the mark.
    let brought = raw.sync("demo-hidden", ms(&since.unwrap()))["updated"].clone();
    assert!(
        list(&brought)
            .iter()
            .any(|m| m["_id"] == "demo-hidden-h010")
    );
    for rid in ["demo-invited", "demo-hidden"] {
        app.wait_row(rid, rid, |r| !r.indicator.marked);
        assert_eq!(raw.sub(rid)["alert"], false, "{rid}");
    }
    let mut rids: Vec<_> = reads().iter().map(|r| r["rid"].clone()).collect();
    rids.sort_by_key(|r| r.to_string());
    // The answer of the app's question marks `demo-hidden` once or twice.
    rids.dedup();
    // The room that is unread by its threads alone is left as it was.
    assert_eq!(rids, ["demo-hidden", "demo-invited"]);
    assert_eq!(threads.snapshot().reading, RoomReading::NotWaiting);
    assert_eq!(raw.sub("demo-threads")["alert"], true);

    // One that was read is unread again with the next message.
    let made = p.room(id, "do=message&rid=demo-invited&from=ines&text=one");
    let mid = made["id"].as_str().unwrap();
    wait("the message", || {
        let s = invited.snapshot();
        s.rows.last().is_some_and(|r| r.id == mid)
            && s.reading == RoomReading::FirstUnread
            && s.first_unread_id.as_deref() == Some(mid)
    });
}

/// The app asks who changed since the newest record of its last sync, a time
/// of the scene: first one of long ago, then one of a moment ago, which gets
/// the answer of a short absence.
#[test]
fn a_short_absence_is_short_by_the_scenes_clock() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let (id, url) = p.server("reading");
    let (app, _) = App::listed(&url);
    let raw = Raw::new(&url);
    let path = "/api/v1/users.presence";
    p.room(id, "do=message&rid=demo-dm-priya&from=priya&text=one");
    for (status, expected, full) in [
        ("offline", PresenceStatus::Offline, true),
        ("busy", PresenceStatus::Busy, false),
    ] {
        let before = p.count(id, path);
        app.suspend();
        p.presence(id, "priya", status);
        app.resume();
        app.wait_row("the partner's status", "demo-dm-priya", |r| {
            r.dm_status == Some(expected)
        });
        wait("the end of the catch-up", || {
            app.account.state().sync == SyncStatus::Idle
        });
        let from = p.asked(id, path, "from")[before].clone().unwrap();
        let answer = raw.ok(&format!("users.presence?from={from}"));
        assert_eq!(answer["full"], full, "{status}");
    }
}

#[test]
fn a_control_reaches_an_open_room() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let (id, url) = p.server("reading");
    let (app, _) = App::listed(&url);
    let room = app.open("demo-quiet");
    let has = |mid: &str| room.snapshot().rows.into_iter().find(|r| r.id == mid);
    // Whether the app has the room's own streams by now is not to be seen:
    // told until it is heard.
    wait("typing", || {
        p.room(id, "do=typing&rid=demo-quiet&from=tomas&on=1");
        room.snapshot().typing.is_some()
    });
    p.room(id, "do=typing&rid=demo-quiet&from=tomas&on=0");
    wait("no typing", || room.snapshot().typing.is_none());
    p.room(id, "do=edit&rid=demo-quiet&id=demo-quiet-h003&text=new");
    wait("the edit", || {
        has("demo-quiet-h003").is_some_and(|r| r.edited)
    });
    p.room(id, "do=delete&rid=demo-quiet&id=demo-quiet-h003");
    wait("the deletion", || has("demo-quiet-h003").is_none());
    assert_eq!(room.snapshot().rows.len(), 4);
}

#[test]
fn a_room_opens_by_its_name_unless_it_is_closed() {
    if proxied() {
        return;
    }
    let p = Program::start();
    let (app, _) = App::listed(&p.server("reading").1);
    let named = |name: &str| RoomTarget::Name { name: name.into() };
    let guests = app.target(named("guests")).unwrap();
    assert_eq!(guests.rid(), "demo-outside");
    wait("the preview", || guests.snapshot().rows.len() == 30);
    assert!(guests.snapshot().header.join.is_some());
    assert!(app.target(named("leads")).is_err());
    let leads = RoomTarget::Room {
        rid: "demo-closed".into(),
    };
    assert!(app.target(leads).is_err());
}
