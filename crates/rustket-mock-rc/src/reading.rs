//! The rows of the scenes `reading` and `many-messages`: rooms with a
//! history. Every time is before the clock of these scenes ([`CLOCK`]); the
//! texts and trees of `demo-blocks` that need the server's parser are in
//! `blocks.json`, made by the parser of Rocket.Chat 8.9.1
//! (`packages/message-parser`).

use chrono::{DateTime, TimeDelta, Utc};
use serde_json::{Value, json};

use crate::rows::{
    INES, LEO, MAYA, PRIYA, Row, SAM, TOMAS, User, What, encrypted, iso, merge, message,
};

/// When these scenes begin.
pub const CLOCK: &str = "2026-12-21T12:00:00Z";

/// Stands for the server's address in `blocks.json`.
const HERE: &str = "{url}";

/// What people say. Their number is a prime, so that a step through them
/// meets each.
const SAID: [&str; 31] = [
    "The green one is easier to read.",
    "I moved the boxes to the second floor.",
    "Can somebody bring the long ladder?",
    "The printer is out of paper again.",
    "We have two weeks for the new shelves.",
    "I would keep the old door.",
    "Lunch is at one today.",
    "The lamps arrive on Thursday.",
    "That is a good question for the next meeting.",
    "I checked the list twice and nothing is missing.",
    "The window on the left does not close.",
    "Let us try it with fewer colours.",
    "The plants need water on Monday.",
    "My train is ten minutes late.",
    "The second draft is shorter and clearer.",
    "Who has the key for the store room?",
    "It works on the small screen too.",
    "I would start with the kitchen.",
    "The map in the hall is upside down.",
    "Three chairs are still missing.",
    "We could paint the wall blue.",
    "The meeting room is free after four.",
    "I wrote down what we decided.",
    "Nobody uses the back entrance.",
    "The clock in the hall is five minutes fast.",
    "Please keep the invoice.",
    "The tea is in the upper drawer.",
    "That was quicker than I thought.",
    "The new sign looks good from the street.",
    "I will ask the neighbours.",
    "Tomorrow is better for me.",
];

/// The text of message `n`.
fn said(n: usize, lines: usize) -> String {
    let line = |i: usize| SAID[(n * 11 + i) % SAID.len()];
    (0..lines).map(line).collect::<Vec<_>>().join("\n")
}

fn time(at: &str) -> DateTime<Utc> {
    let at = DateTime::parse_from_rfc3339(at).unwrap_or_default();
    at.to_utc()
}

fn seconds(n: usize) -> TimeDelta {
    TimeDelta::seconds(i64::try_from(n).unwrap_or_default())
}

/// Message `n` of a room, counted from 1.
fn nth(rid: &str, n: usize, from: &User, at: DateTime<Utc>, what: &What) -> Value {
    message(&format!("{rid}-h{n:03}"), rid, from, &iso(at), what)
}

/// So many messages of `lines(n)` lines, `apart` seconds from each other, by
/// `people` in turn.
fn talk(
    rid: &str,
    count: usize,
    (first, apart): (&str, usize),
    people: &[User],
    lines: fn(usize) -> usize,
) -> Vec<Value> {
    let one = |n: usize| {
        let at = time(first) + seconds((n - 1) * apart);
        let from = &people[(n - 1) % people.len()];
        nth(rid, n, from, at, &What::Text(&said(n, lines(n))))
    };
    (1..=count).map(one).collect()
}

/// The time of the last of `messages`: all of them read.
fn end(messages: &[Value]) -> String {
    let last = messages.last().and_then(|m| m["ts"].as_str());
    last.unwrap_or_default().to_owned()
}

fn read(row: Row, messages: Vec<Value>) -> Row {
    let seen = end(&messages);
    row.holds(messages, Some(&seen))
}

pub fn reading(url: &str) -> Vec<Row> {
    let long = long();
    let blocks = blocks(url, &long);
    let channel = Row::channel;
    vec![
        channel("long")
            .sub(&json!({"alert": true}))
            .holds(long, Some("2026-12-15T09:00:00.000Z"))
            .named("release-planning"),
        short(),
        direct(),
        read(channel("blocks"), blocks)
            .named("formatting")
            .sub(&json!({"ignored": [TOMAS.id]})),
        quiet(),
        channel("empty").named("new-room"),
        invited(),
        hidden(),
        threads(),
        read(
            channel("notices"),
            talk(
                "demo-notices",
                3,
                ("2026-12-15T09:00:00Z", 86_400),
                &[PRIYA],
                |_| 2,
            ),
        )
        .room(&json!({"ro": true})),
        secret(),
        read(
            channel("outside"),
            talk(
                "demo-outside",
                30,
                ("2026-12-18T10:00:00Z", 7_200),
                &[LEO, INES, SAM],
                |n| 1 + n % 2,
            ),
        )
        .named("guests")
        .left(),
        read(
            Row::new("p", "closed", 3),
            talk(
                "demo-closed",
                3,
                ("2026-12-19T10:00:00Z", 600),
                &[PRIYA, SAM],
                |_| 1,
            ),
        )
        .named("leads")
        .left(),
    ]
}

/// The rows of `many-messages`.
pub fn many_messages() -> Vec<Row> {
    let people = [MAYA, LEO, PRIYA, TOMAS, INES, SAM];
    let start = ("2026-12-02T17:09:00Z", 540);
    let messages = talk("demo-many", 3_000, start, &people, |n| 1 + n % 3);
    vec![read(Row::channel("many"), messages), quiet()]
}

/// Runs of three by one author, 40 seconds apart, the runs spread over the
/// hours from 08:00 to 18:00 of 1 to 21 December; the last message at 11:00.
fn long() -> Vec<Value> {
    // Unread from run 93 on (`h280`), so none of those is Maya's.
    let before = [MAYA, PRIYA, TOMAS, LEO, INES, SAM];
    let after = [LEO, INES, SAM, PRIYA, TOMAS];
    let one = |n: usize| {
        let (run, i) = ((n - 1) / 3, (n - 1) % 3);
        let from = match run.checked_sub(93) {
            None => &before[run % before.len()],
            Some(run) => &after[run % after.len()],
        };
        // 20 days of 10 hours and 3 hours, in 133 steps.
        let open = run * (203 * 3_600) / 133;
        let (day, second) = (open / 36_000, open % 36_000);
        let at = time("2026-12-01T08:00:00Z") + seconds(day * 86_400 + second + i * 40);
        let lines = if n % 10 == 5 {
            15 + n * 7 % 26
        } else {
            1 + n % 4
        };
        let text = match n {
            200 => "The date stays the 18th.".to_owned(),
            280 => "Shall we close the list today?".to_owned(),
            400 => "See you at the stand-up.".to_owned(),
            _ => said(n, lines),
        };
        let what = match n % 80 {
            20 => What::System("room_changed_topic", "Everything for the next release"),
            60 => What::System("uj", &from.username),
            _ => What::Text(&text),
        };
        nth("demo-long", n, from, at, &what)
    };
    (1..=400).map(one).collect()
}

fn short() -> Row {
    let people = [
        SAM, LEO, INES, MAYA, PRIYA, TOMAS, LEO, INES, SAM, PRIYA, TOMAS, LEO,
    ];
    let messages = talk(
        "demo-short",
        12,
        ("2026-12-21T09:00:00Z", 300),
        &people,
        |_| 1,
    );
    Row::channel("short")
        .sub(&json!({"alert": true}))
        .holds(messages, Some("2026-12-21T09:36:00.000Z"))
        .named("standup")
}

/// 130 messages, an hour and three quarters apart, the last on the 21st at
/// 11:20.
fn direct() -> Row {
    let rid = "demo-dm-priya";
    let one = |n: usize| {
        let (from, lines) = match n {
            1..=80 => (if n % 5 < 3 { &PRIYA } else { &MAYA }, 1 + n % 3),
            81..=100 => (if n % 4 < 2 { &PRIYA } else { &MAYA }, 6 + n % 5),
            _ => (&PRIYA, 1 + n % 2),
        };
        let at = time("2026-12-21T11:20:00Z") - seconds((130 - n) * 6_300);
        nth(rid, n, from, at, &What::Text(&said(n, lines)))
    };
    Row::direct(&[PRIYA])
        .sub(&json!({"alert": true, "unread": 30}))
        // `h100` is of 06:50, `h101` of 08:35.
        .holds(
            (1..=130).map(one).collect(),
            Some("2026-12-19T07:00:00.000Z"),
        )
}

fn quiet() -> Row {
    let people = [INES, MAYA, TOMAS, INES, MAYA];
    let messages = talk(
        "demo-quiet",
        5,
        ("2026-12-19T15:00:00Z", 19_800),
        &people,
        |n| 1 + n % 2,
    );
    read(Row::channel("quiet"), messages).named("quiet-corner")
}

/// As the server makes the subscription of one who was added
/// (`services/room/service.ts`): 1 unread that mentions, no last seen time.
fn invited() -> Row {
    let people = [INES, SAM, LEO];
    let messages = talk(
        "demo-invited",
        40,
        ("2026-12-18T09:00:00Z", 5_400),
        &people,
        |n| 1 + n % 3,
    );
    Row::new("p", "invited", 4)
        .sub(&json!({"alert": true, "unread": 1, "userMentions": 1}))
        .holds(messages, None)
        .named("offsite")
}

/// `h010` is of a type that the room hides.
fn hidden() -> Row {
    let rid = "demo-hidden";
    let mut messages = talk(
        rid,
        9,
        ("2026-12-20T09:00:00Z", 3_600),
        &[LEO, PRIYA, MAYA],
        |n| 1 + n % 2,
    );
    let at = time("2026-12-21T10:30:00Z");
    messages.push(nth(rid, 10, &INES, at, &What::System("uj", &INES.username)));
    Row::channel("hidden")
        .room(&json!({"sysMes": ["uj"]}))
        .sub(&json!({"alert": true}))
        .holds(messages, Some("2026-12-21T09:00:00.000Z"))
        .named("arrivals")
}

/// Two threads, each with one reply that the room does not show.
fn threads() -> Row {
    let rid = "demo-threads";
    let people = [LEO, INES, MAYA];
    let mut messages = talk(rid, 6, ("2026-12-20T10:00:00Z", 1_800), &people, |n| {
        1 + n % 2
    });
    let parents = [2, 4].map(|n| format!("{rid}-h{n:03}"));
    for (parent, at) in parents.iter().zip([9, 10]) {
        let at = time("2026-12-21T00:00:00Z") + seconds(at * 3_600);
        let mut m = message(
            &format!("{parent}-r1"),
            rid,
            &SAM,
            &iso(at),
            &What::Text("I looked at it this morning."),
        );
        m["tmid"] = json!(parent);
        reply(&mut messages, &m);
        messages.push(m);
    }
    read(Row::channel("threads"), messages)
        .named("roadmap")
        .sub(&json!({"alert": true, "tunread": parents, "ls": "2026-12-21T11:00:00.000Z"}))
}

/// Notes the reply `m` on its parent among `messages`.
fn reply(messages: &mut [Value], m: &Value) {
    let parent = messages.iter_mut().find(|p| p["_id"] == m["tmid"]);
    let Some(parent) = parent else { return };
    let count = parent["tcount"].as_u64().unwrap_or(0) + 1;
    let mut who = parent["replies"].as_array().cloned().unwrap_or_default();
    if !who.contains(&m["u"]["_id"]) {
        who.push(m["u"]["_id"].clone());
    }
    merge(
        parent,
        &json!({"tcount": count, "tlm": m["ts"], "replies": who, "_updatedAt": m["ts"]}),
    );
}

fn secret() -> Row {
    let rid = "demo-secret";
    let one = |(n, from): (usize, &User)| {
        let at = time("2026-12-20T15:00:00Z") + seconds(n * 1_200);
        nth(rid, n, from, at, &What::Encrypted)
    };
    let people = [TOMAS, PRIYA, TOMAS];
    let messages = (1..).zip(&people).map(one).collect();
    encrypted(read(Row::new("p", "secret", 4), messages).named("platform-team"))
}

/// One message of every kind, `demo-blocks-<word>`, four minutes apart on
/// the 21st from 07:00. `long` has the message that one of them quotes.
fn blocks(url: &str, long: &[Value]) -> Vec<Value> {
    let texts: Value = serde_json::from_str(include_str!("blocks.json")).unwrap_or_default();
    let mut all = Blocks {
        texts,
        url: url.to_owned(),
        at: time("2026-12-21T07:00:00Z"),
        messages: vec![],
    };
    // 52 of them.
    let animals = "dog cat mouse hamster rabbit fox bear panda_face koala tiger cow pig frog \
                   monkey chicken penguin bird duck eagle owl bat wolf boar horse unicorn bee bug \
                   butterfly snail apple pear tangerine lemon banana watermelon grapes strawberry \
                   cherries peach pineapple tomato eggplant corn bread cheese egg cooking pizza \
                   taco popcorn doughnut cookie";

    for word in [
        "text", "headings", "lists", "tasks", "code", "quote", "spoiler", "links",
    ] {
        all.parsed(word, &LEO, &json!({}));
    }
    let everybody = json!([
        {"_id": MAYA.id, "username": MAYA.username, "name": MAYA.name, "type": "user"},
        {"_id": PRIYA.id, "username": PRIYA.username, "name": PRIYA.name, "type": "user"},
        {"_id": "all", "username": "all"},
    ]);
    let standup = json!([{"_id": "demo-short", "name": "standup"}]);
    all.parsed(
        "mentions",
        &INES,
        &json!({"mentions": everybody, "channels": standup}),
    );
    for word in ["emoji", "rule", "time", "table"] {
        all.parsed(word, &INES, &json!({}));
    }
    all.add(
        "image",
        &SAM,
        &What::File("shelves.png", "image/png"),
        &json!({}),
    );
    all.add(
        "audio",
        &SAM,
        &What::File("Audio record.mp3", "audio/mpeg"),
        &json!({}),
    );
    all.add(
        "video",
        &SAM,
        &What::File("walk-through.mp4", "video/mp4"),
        &json!({}),
    );
    let caption = all.texts["file"].clone();
    all.add(
        "file",
        &SAM,
        &What::File("floor plan.pdf", "application/pdf"),
        &caption,
    );
    let gone = json!([{"type": "removed-file", "color": "#FD745E", "text": "_File removed_",
                       "fileId": "demo-blocks-file-removed-file"}]);
    all.text("file-removed", &SAM, "", &json!({"attachments": gone}));
    all.add("encrypted", &PRIYA, &What::Encrypted, &json!({}));
    let call = "demo-blocks-call-id";
    let card = json!([{"type": "video_conf", "blockId": call, "callId": call,
                       "appId": "videoconf-core"}]);
    all.add(
        "call",
        &PRIYA,
        &What::System("videoconf", "Video Conference"),
        &json!({"blocks": card}),
    );
    let far = long.iter().find(|m| m["_id"] == "demo-long-h280").cloned();
    all.quote("reply", &MAYA, "release-planning", &far.unwrap_or_default());
    let near = all.messages[0].clone();
    all.quote("reply-here", &MAYA, "formatting", &near);
    let card = json!([{"title": "Build 1042", "title_link": "https://example.com/builds/1042",
                       "author_name": "Build Bot", "text": "All checks passed\n12 minutes",
                       "color": "#2DE0A5", "fields": [{"short": true, "title": "Branch",
                                                       "value": "main"}]}]);
    all.text(
        "card",
        &LEO,
        "The last build",
        &json!({"attachments": card}),
    );
    let page = json!([{"url": "https://example.org/garden", "headers": {"contentType": "text/html"},
                       "meta": {"pageTitle": "The garden on the roof",
                                "ogTitle": "The garden on the roof",
                                "ogDescription": "What grows there, and who waters it.",
                                "ogSiteName": "Example House"}}]);
    all.parsed("preview", &LEO, &json!({"urls": page}));
    let part = |n: u32| json!({"title": format!("Shelf {n}"), "text": format!("{} boxes", n * 3)});
    let parts: Vec<_> = (1..=35).map(part).collect();
    all.text(
        "many",
        &LEO,
        "All the shelves",
        &json!({"attachments": parts}),
    );

    let by = |users: &[User]| {
        let of = |f: fn(&User) -> &str| users.iter().map(f).collect::<Vec<_>>();
        json!({"usernames": of(|u| &u.username), "names": of(|u| &u.name)})
    };
    let three = json!({":thumbsup:": by(&[MAYA, LEO, INES]), ":rocket:": by(&[SAM]),
                       ":eyes:": by(&[LEO, TOMAS])});
    all.text(
        "reactions",
        &PRIYA,
        "We open on Friday",
        &json!({"reactions": three}),
    );
    let zoo = animals.split_whitespace();
    let zoo: Value = zoo.map(|name| (format!(":{name}:"), by(&[SAM]))).collect();
    all.text(
        "reactions-many",
        &PRIYA,
        "Which one is your favourite?",
        &json!({"reactions": zoo}),
    );

    all.text("thread", &INES, "Where do we put the plants?", &json!({}));
    let thread = json!("demo-blocks-thread");
    for (word, from, text) in [
        ("thread-r1", &SAM, "Next to the window"),
        ("thread-r2", &LEO, "Not too close to the heater"),
    ] {
        all.text(word, from, text, &json!({"tmid": thread}));
    }
    all.text(
        "in-thread",
        &SAM,
        "Then the window it is",
        &json!({"tmid": thread, "tshow": true}),
    );
    for i in 1..=3 {
        let m = all.messages[all.messages.len() - i].clone();
        reply(&mut all.messages, &m);
    }
    all.text(
        "in-thread-far",
        &SAM,
        "This belongs to an older conversation",
        &json!({"tmid": "demo-blocks-far", "tshow": true}),
    );
    let by_ines = json!({"_id": INES.id, "username": INES.username});
    let later = "2026-12-21T10:30:00.000Z";
    let edited = json!({"editedAt": later, "editedBy": by_ines, "_updatedAt": later});
    all.text(
        "edited",
        &INES,
        "The door opens at nine, not at eight",
        &edited,
    );
    let bot = json!({"alias": "Build Bot", "avatar": "/avatar/build-bot", "groupable": false,
                     "bot": {"i": "demo-integration"}});
    all.text("alias", &SAM, "Nightly build: green", &bot);
    all.add(
        "system",
        &SAM,
        &What::System("uj", &SAM.username),
        &json!({}),
    );
    let mut removed = edited.clone();
    merge(&mut removed, &json!({"attachments": [], "reactions": {}}));
    all.add("removed", &INES, &What::System("rm", ""), &removed);

    let mut text = String::new();
    for n in 0.. {
        text += &said(n, 3);
        text += "\n\n";
        if text.len() >= 20_000 {
            break;
        }
    }
    text.truncate(20_000);
    all.text("long", &PRIYA, &text, &json!({}));
    let word: String = "withoutanyspace".chars().cycle().take(3_000).collect();
    all.text("line", &PRIYA, &word, &json!({}));
    all.parsed("rtl", &PRIYA, &json!({}));
    let marks = ('\u{300}'..='\u{36f}').cycle().take(200);
    let tall: String = std::iter::once('a').chain(marks).collect();
    all.text("tall", &PRIYA, &tall, &json!({}));
    all.text(
        "ignored",
        &TOMAS,
        "You only see this when you ask for it",
        &json!({}),
    );
    all.messages
}

struct Blocks {
    /// `blocks.json`: the `msg` and `md` of a word.
    texts: Value,
    url: String,
    /// The time of the next message.
    at: DateTime<Utc>,
    messages: Vec<Value>,
}

impl Blocks {
    /// `more` goes over the fields of the message.
    fn add(&mut self, word: &str, from: &User, what: &What, more: &Value) {
        let mut m = message(
            &format!("demo-blocks-{word}"),
            "demo-blocks",
            from,
            &iso(self.at),
            what,
        );
        merge(&mut m, more);
        put(&mut m, &self.url);
        self.at += TimeDelta::minutes(4);
        self.messages.push(m);
    }

    /// A text without markup.
    fn text(&mut self, word: &str, from: &User, text: &str, more: &Value) {
        self.add(word, from, &What::Text(text), more);
    }

    /// A text of `blocks.json`.
    fn parsed(&mut self, word: &str, from: &User, more: &Value) {
        let mut all = self.texts[word].clone();
        merge(&mut all, more);
        self.add(word, from, &What::Text(""), &all);
    }

    /// A reply of the room `room` or another one to its message `m`
    /// (`lib/createQuoteAttachment.ts`).
    fn quote(&mut self, word: &str, from: &User, room: &str, m: &Value) {
        let id = m["_id"].as_str().unwrap_or_default();
        let link = format!("{HERE}/channel/{room}?msg={id}");
        let who = m["u"]["username"].as_str().unwrap_or_default();
        let quote = json!({"text": m["msg"], "md": m["md"], "message_link": link,
                           "author_name": m["u"]["name"], "author_icon": format!("/avatar/{who}"),
                           "attachments": [], "ts": m["ts"]});
        let urls = json!([{"url": link, "meta": {}, "ignoreParse": true}]);
        self.parsed(word, from, &json!({"attachments": [quote], "urls": urls}));
    }
}

/// Puts the server's address into every string of `v`.
fn put(v: &mut Value, url: &str) {
    match v {
        Value::String(s) if s.contains(HERE) => *s = s.replace(HERE, url),
        Value::Array(all) => all.iter_mut().for_each(|v| put(v, url)),
        Value::Object(all) => all.values_mut().for_each(|v| put(v, url)),
        _ => {}
    }
}
