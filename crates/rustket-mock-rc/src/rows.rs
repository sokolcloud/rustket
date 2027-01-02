//! The people of the invented workspace and the rows of its scenes, in the
//! shapes of `rooms_get.json` and `subscriptions_get.json`.

use std::borrow::Cow;

use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use serde_json::{Value, json};

/// When a room was made, unless its row says otherwise.
const CREATED: &str = "2026-12-01T08:00:00.000Z";
/// The key of the encrypted room.
pub const NOBODYS_KEY: &str = "00000000-0000-4000-8000-000000000000";

#[derive(Clone)]
pub struct User {
    pub id: Cow<'static, str>,
    pub username: Cow<'static, str>,
    pub name: Cow<'static, str>,
}

pub const MAYA: User = user("demo-maya", "maya", "Maya Chen");
pub const LEO: User = user("demo-leo", "leo", "Leo Fischer");
pub const PRIYA: User = user("demo-priya", "priya", "Priya Raman");
pub const TOMAS: User = user("demo-tomas", "tomas", "Tomás Novak");
pub const INES: User = user("demo-ines", "ines", "Inês Duarte");
pub const SAM: User = user("demo-sam", "sam", "Sam Okafor");
/// Has no name but the user name; only in the scene `people`.
pub const NILS: User = user("demo-nils", "nils", "");

pub const fn user(id: &'static str, username: &'static str, name: &'static str) -> User {
    User {
        id: Cow::Borrowed(id),
        username: Cow::Borrowed(username),
        name: Cow::Borrowed(name),
    }
}

impl User {
    pub fn json(&self) -> Value {
        let mut user = json!({"_id": self.id, "username": self.username});
        if !self.name.is_empty() {
            user["name"] = json!(self.name);
        }
        user
    }

    /// The name, or the user name where there is none.
    pub fn shown(&self) -> &str {
        if self.name.is_empty() {
            &self.username
        } else {
            &self.name
        }
    }

    pub fn about(&self) -> About {
        let (status, bio, offset) = match &*self.username {
            "leo" => (
                "Back at two",
                "Builds the shelves and the benches.",
                Some(1.0),
            ),
            "priya" => (
                "In the workshop until five",
                "Plans the rooms.\nAsk me for a key.",
                Some(5.5),
            ),
            "tomas" => ("", "Keeps the store room.", Some(1.0)),
            "ines" => ("On the train", "", Some(0.0)),
            _ => ("", "", None),
        };
        About {
            status,
            bio,
            offset,
        }
    }
}

/// What a person says of themselves; empty: nothing.
pub struct About {
    pub status: &'static str,
    pub bio: &'static str,
    /// Hours ahead of UTC.
    pub offset: Option<f64>,
}

/// `person-01` to `person-60` of `many-rooms`.
pub fn person(n: u32) -> User {
    let name = format!("person-{n:02}");
    User {
        id: format!("demo-{name}").into(),
        username: name.clone().into(),
        name: name.into(),
    }
}

pub fn iso(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub enum What<'a> {
    Text(&'a str),
    /// A key nobody has.
    Encrypted,
    /// A file of this name and type.
    File(&'a str, &'a str),
    /// A system message of this type with its argument.
    System(&'a str, &'a str),
}

/// The part of a message's text that mentions.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mention {
    Me,
    All,
}

pub fn message(id: &str, rid: &str, from: &User, at: &str, what: &What) -> Value {
    let mut m = json!({"_id": id, "rid": rid, "msg": "", "ts": at, "u": from.json(),
                       "_updatedAt": at, "mentions": [], "channels": [], "urls": []});
    match what {
        What::Text(text) => {
            m["msg"] = json!(text);
            if !text.is_empty() {
                m["md"] = paragraphs(text);
            }
        }
        What::Encrypted => {
            // Zeroes: nobody has a key for it.
            m["t"] = json!("e2e");
            m["content"] = json!({"algorithm": "rc.v2.aes-sha2",
                                  "ciphertext": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
                                  "iv": "AAAAAAAAAAAAAAAA",
                                  "kid": NOBODYS_KEY});
        }
        What::File(name, mime) => {
            let (group, format) = mime.split_once('/').unwrap_or((mime, ""));
            let file_id = format!("{id}-file");
            let link = format!("/file-upload/{file_id}/{}", name.replace(' ', "%20"));
            let file = json!({"_id": file_id, "name": name, "type": mime, "size": 48_213,
                              "format": format, "typeGroup": group});
            let mut a = json!({"title": name, "title_link": link, "title_link_download": true,
                               "type": "file", "fileId": file_id});
            if matches!(group, "image" | "audio" | "video") {
                a[format!("{group}_url")] = json!(link);
                a[format!("{group}_type")] = json!(mime);
                a[format!("{group}_size")] = json!(48_213);
            } else {
                a["format"] = json!(format.to_uppercase());
                a["size"] = json!(48_213);
            }
            if group == "image" {
                a["image_dimensions"] = json!({"width": 640, "height": 480});
            }
            m["groupable"] = json!(false);
            m["files"] = json!([file]);
            m["file"] = file;
            m["attachments"] = json!([a]);
        }
        What::System(t, argument) => {
            m["t"] = json!(t);
            m["msg"] = json!(argument);
            m["groupable"] = json!(false);
        }
    }
    m
}

/// Puts a mention of `me` or of everybody before the text of `m`.
pub fn mention(m: &mut Value, who: Mention, me: &User) {
    let rest = format!(" {}", m["msg"].as_str().unwrap_or_default());
    mention_before(m, who, me, &rest);
}

/// Makes the text of `m` a mention with `rest` right after it.
pub fn mention_before(m: &mut Value, who: Mention, me: &User, rest: &str) {
    let (name, entry) = match who {
        Mention::Me => {
            let mut entry = me.json();
            entry["type"] = json!("user");
            (&*me.username, entry)
        }
        Mention::All => ("all", json!({"_id": "all", "username": "all"})),
    };
    m["msg"] = json!(format!("@{name}{rest}"));
    m["mentions"] = json!([entry]);
    let mut line = vec![json!({"type": "MENTION_USER", "value": plain(name)})];
    let (same_line, others) = rest.split_once('\n').unwrap_or((rest, ""));
    if !same_line.is_empty() {
        line.push(plain(same_line));
    }
    let mut md = json!([{"type": "PARAGRAPH", "value": line}]);
    if let (Some(md), Value::Array(others)) = (md.as_array_mut(), paragraphs(others)) {
        md.extend(others);
    }
    m["md"] = md;
}

/// The tree of a text without markup: a paragraph for each line.
pub fn paragraphs(text: &str) -> Value {
    let line = |line: &str| {
        if line.is_empty() {
            json!({"type": "LINE_BREAK", "value": null})
        } else {
            json!({"type": "PARAGRAPH", "value": [plain(line)]})
        }
    };
    text.lines().map(line).collect()
}

/// The attachment that quotes `m` (`lib/createQuoteAttachment.ts`). What `m`
/// itself quotes is in it, what those quote is not (`Message_QuoteChainLimit`
/// is 2).
pub fn quote(m: &Value, link: &str) -> Value {
    let who = m["u"]["username"].as_str().unwrap_or_default();
    let name = if m["alias"].is_string() {
        &m["alias"]
    } else {
        &m["u"]["name"]
    };
    let is_quote = |a: &Value| a["message_link"].is_string();
    let mut kept = m["attachments"].as_array().cloned().unwrap_or_default();
    for a in kept.iter_mut().filter(|a| is_quote(a)) {
        if let Some(deeper) = a["attachments"].as_array_mut() {
            deeper.retain(|a| !is_quote(a));
        }
    }
    json!({"text": m["msg"], "md": m["md"], "message_link": link, "author_name": name,
           "author_icon": format!("/avatar/{who}"), "attachments": kept, "ts": m["ts"]})
}

/// The tree of a line `[ ](<url>)` with `rest` right after it.
pub fn quote_line(url: &str, rest: &str) -> Value {
    let mut line =
        vec![json!({"type": "LINK", "value": {"src": plain(url), "label": [plain(" ")]}})];
    if !rest.is_empty() {
        line.push(plain(rest));
    }
    json!({"type": "PARAGRAPH", "value": line})
}

fn plain(text: &str) -> Value {
    json!({"type": "PLAIN_TEXT", "value": text})
}

pub fn merge(into: &mut Value, from: &Value) {
    for (k, v) in from.as_object().into_iter().flatten() {
        into[k] = v.clone();
    }
}

/// Somebody else in a room.
#[derive(Clone)]
pub struct Member {
    pub user: User,
    /// Those of the subscription: null for one who never had any.
    pub roles: Value,
}

/// A room, the user's subscription to it and its messages, oldest first.
#[derive(Clone)]
pub struct Row {
    pub room: Value,
    /// `None`: the user is not in the room.
    pub sub: Option<Value>,
    pub messages: Vec<Value>,
    /// Everybody but the user. Empty until [`Row::fill`] for a room that does
    /// not say who they are.
    pub others: Vec<Member>,
    /// What joining it asks for; no answer has it.
    pub code: Option<Cow<'static, str>>,
    /// Who may not be added again, by id.
    pub banned: Vec<String>,
}

impl Row {
    pub fn rid(&self) -> &str {
        self.room["_id"].as_str().unwrap_or_default()
    }

    /// A room of so many members that Tomás made, its name also its
    /// `fname`.
    pub fn new(t: &str, name: &str, members: usize) -> Self {
        let rid = format!("demo-{name}");
        let room = json!({"_id": rid, "t": t, "name": name, "fname": name, "msgs": 0,
                          "usersCount": members, "u": TOMAS.json(), "encrypted": false,
                          "ts": CREATED, "_updatedAt": CREATED, "ro": false, "default": false,
                          "sysMes": true});
        let names = json!({"name": name, "fname": name});
        Self::of(room, &names)
    }

    pub fn channel(name: &str) -> Self {
        Self::new("c", name, 6)
    }

    /// Maya's direct messages with `others`, in the order of their names
    /// (`services/room/getNameForDMs.ts`).
    pub fn direct(others: &[User]) -> Self {
        let join = |f: fn(&User) -> &str, by: &str| {
            let all: Vec<_> = others.iter().map(f).collect();
            all.join(by)
        };
        let rid = format!("demo-dm-{}", join(|u| &u.username, "-"));
        let all = || [MAYA].into_iter().chain(others.iter().cloned());
        let ids: Vec<_> = all().map(|u| u.id).collect();
        let usernames: Vec<_> = all().map(|u| u.username).collect();
        let room = json!({"_id": rid, "t": "d", "msgs": 0, "usersCount": ids.len(), "uids": ids,
                          "usernames": usernames, "ts": CREATED, "_updatedAt": CREATED,
                          "ro": false, "default": false, "sysMes": true});
        let names = json!({"name": join(|u| &u.username, ", "), "fname": join(User::shown, ", ")});
        Self::of(room, &names)
    }

    fn of(room: Value, names: &Value) -> Self {
        let rid = &room["_id"];
        let id = format!("{}-sub", rid.as_str().unwrap_or_default());
        let mut sub = json!({"_id": id, "rid": rid, "t": room["t"], "u": MAYA.json(),
                             "open": true, "alert": false, "unread": 0, "userMentions": 0,
                             "groupMentions": 0, "ts": room["ts"], "_updatedAt": room["ts"]});
        merge(&mut sub, names);
        Self {
            room,
            sub: Some(sub),
            messages: vec![],
            others: vec![],
            code: None,
            banned: vec![],
        }
    }

    /// These people beside the user, with their roles.
    pub fn with(mut self, others: &[(User, &[&str])]) -> Self {
        let member = |(user, roles): &(User, &[&str])| Member {
            user: user.clone(),
            roles: if roles.is_empty() {
                Value::Null
            } else {
                json!(roles)
            },
        };
        self.others = others.iter().map(member).collect();
        let count = self.others.len() + usize::from(self.sub.is_some());
        self.room["usersCount"] = json!(count);
        self
    }

    /// Says who is in a room that does not say it: in a direct message its
    /// members, elsewhere who made it, as its owner, who wrote in it, and as
    /// many of `people` as its number of members has room for. `people`: the
    /// user first.
    pub fn fill(&mut self, people: &[User]) {
        if !self.others.is_empty() {
            return;
        }
        let Some((me, people)) = people.split_first() else {
            return;
        };
        let direct = self.room["uids"].as_array();
        let maker = &self.room["u"]["_id"];
        let count = self.room["usersCount"].as_u64().unwrap_or(0) as usize;
        let count = count.saturating_sub(usize::from(self.sub.is_some()));
        let wrote = |user: &User| self.messages.iter().any(|m| m["u"]["_id"] == *user.id);
        let (sure, more): (Vec<_>, Vec<_>) = people.iter().partition(|user| match direct {
            Some(uids) => uids.contains(&json!(user.id)),
            None => *maker == *user.id || wrote(user),
        });
        let left = match direct {
            Some(_) => 0,
            None => count.saturating_sub(sure.len()),
        };
        let all = sure.into_iter().chain(more.into_iter().take(left));
        let all = all.filter(|user| user.id != me.id).map(|user| Member {
            user: user.clone(),
            roles: if direct.is_none() && *maker == *user.id {
                json!(["owner"])
            } else {
                Value::Null
            },
        });
        self.others = all.collect();
    }

    /// Fields that go over those of the room.
    pub fn room(mut self, more: &Value) -> Self {
        merge(&mut self.room, more);
        self
    }

    /// Fields that go over those of the subscription.
    pub fn sub(mut self, more: &Value) -> Self {
        if let Some(sub) = &mut self.sub {
            merge(sub, more);
            // Read once, long before the last message.
            if more["alert"] == true && more.get("ls").is_none() && sub.get("ls").is_some() {
                sub["ls"] = json!(CREATED);
            }
        }
        self
    }

    /// These messages, the oldest first, read up to `seen`; `None`: the user
    /// never opened the room.
    pub fn holds(mut self, messages: Vec<Value>, seen: Option<&str>) -> Self {
        self.messages = messages;
        self.set_last();
        let at = self.messages.last().map(|m| m["ts"].clone());
        let more = json!({"lm": self.room["lastMessage"]["ts"], "msgs": self.messages.len(),
                          "_updatedAt": at});
        let row = self.room(&more).sub(&json!({"_updatedAt": at}));
        match seen {
            Some(seen) => row.sub(&json!({"ls": seen})),
            None => row,
        }
    }

    /// Another name than the one its id is made from.
    pub fn named(self, name: &str) -> Self {
        let names = json!({"name": name, "fname": name});
        self.room(&names).sub(&names)
    }

    /// Who joins has to say `code`.
    pub fn asks(self, code: &'static str) -> Self {
        let row = self.room(&json!({"joinCodeRequired": true}));
        Self {
            code: Some(code.into()),
            ..row
        }
    }

    /// `user` has a new subscription to the room; `more` goes over it.
    pub fn subscribe(&mut self, user: &User, more: &Value) {
        let mut of_room = json!({"u": user.json()});
        for key in ["name", "fname", "prid", "customFields"] {
            if let Some(v) = self.room.get(key) {
                of_room[key] = v.clone();
            }
        }
        merge(&mut of_room, more);
        self.sub = Self::of(self.room.clone(), &of_room).sub;
    }

    /// These people were banned from it.
    pub fn bans(mut self, who: &[User]) -> Self {
        self.banned = who.iter().map(|user| user.id.to_string()).collect();
        self
    }

    /// The user is not in the room.
    pub fn left(self) -> Self {
        Self { sub: None, ..self }
    }

    /// The room's last message is its newest that is no system message and is
    /// shown in the room.
    pub fn set_last(&mut self) {
        let of_room = |m: &&Value| {
            (m["t"].is_null() || m["t"] == "e2e") && (m["tmid"].is_null() || m["tshow"] == true)
        };
        let last = self.messages.iter().filter(of_room);
        let last = last.max_by_key(|m| m["ts"].as_str()).cloned();
        if let Some(room) = self.room.as_object_mut() {
            match last {
                Some(m) => room.insert("lastMessage".into(), m),
                None => room.remove("lastMessage"),
            };
        }
    }

    /// The last message, and everything read up to it.
    fn last(mut self, from: &User, at: &str, what: &What) -> Self {
        let rid = self.rid().to_owned();
        let m = message(&format!("{rid}-last"), &rid, from, at, what);
        merge(
            &mut self.room,
            &json!({"lastMessage": m, "lm": at, "msgs": 1, "_updatedAt": at}),
        );
        self.messages = vec![m];
        self.sub(&json!({"ls": at, "_updatedAt": at}))
    }

    fn text(self, from: &User, at: &str, text: &str) -> Self {
        self.last(from, at, &What::Text(text))
    }

    /// The last message mentions.
    fn mentions(mut self, who: Mention) -> Self {
        if let Some(m) = self.messages.last_mut() {
            mention(m, who, &MAYA);
            self.room["lastMessage"] = m.clone();
        }
        self
    }
}

fn platform_team() -> Row {
    let row = Row::new("p", "platform-team", 4);
    encrypted(row.last(&TOMAS, "2026-12-20T15:20:00.000Z", &What::Encrypted))
}

/// `row` as an encrypted room. Without the key's id the app would take it for
/// one that needs a key made.
pub fn encrypted(row: Row) -> Row {
    row.room(&json!({"encrypted": true, "e2eKeyId": NOBODYS_KEY}))
        .sub(&json!({"encrypted": true}))
}

fn engineering() -> Row {
    let text = "Heads-up: the staging database is in maintenance tonight at 22:00 UTC.";
    Row::channel("engineering")
        .text(&SAM, "2026-12-21T09:41:00.000Z", text)
        .sub(&json!({"f": true}))
}

/// The default `Unread_Count`: a plain message marks a channel unread without
/// a number.
fn design() -> Row {
    let text = "Love the outline weight. Can we get a 16 px variant?";
    Row::channel("design")
        .text(&INES, "2026-12-21T09:32:00.000Z", text)
        .sub(&json!({"alert": true}))
}

fn releases() -> Row {
    let text = "the changelog is ready for review";
    Row::channel("releases")
        .text(&LEO, "2026-12-21T09:15:00.000Z", text)
        .mentions(Mention::Me)
        .sub(&json!({"alert": true, "unread": 1, "userMentions": 1}))
}

fn random() -> Row {
    Row::channel("random")
        .text(&TOMAS, "2026-12-20T11:50:00.000Z", "Count me in")
        .sub(&json!({"disableNotifications": true}))
}

fn leo() -> Row {
    let text = "Got a minute to pair on the thread panel?";
    Row::direct(&[LEO]).text(&LEO, "2026-12-19T16:05:00.000Z", text)
}

/// The rows of `demo`. Fixed times: two runs give the same pictures.
pub fn demo() -> Vec<Row> {
    let text = "Anytime. The new layout reads much better.";
    vec![
        engineering(),
        design(),
        releases(),
        random(),
        platform_team(),
        Row::direct(&[PRIYA]).text(&MAYA, "2026-12-21T08:55:00.000Z", text),
        leo(),
    ]
}

/// The rows of `rooms`: one of every kind and mark.
pub fn rooms() -> Vec<Row> {
    let title = "Thread panel: one pane or two?";
    let discussion = json!({"_id": "demo-thread-panel", "name": "Hq7TzX2mBv9RkLp4d", "fname": title,
                            "prid": "demo-engineering", "topic": "engineering",
                            "description": null});
    let replies = json!(["demo-thread-panel-t1", "demo-thread-panel-t2"]);
    let team = |t: &str, rid: &str, name: &str| {
        let of_room = json!({"_id": rid, "teamId": format!("{rid}-team"), "teamMain": true});
        renamed(Row::new(t, name, 6), &of_room)
    };
    let joined = "2025-11-30T09:00:00.000Z";
    let made = json!({"ts": "2025-11-30T08:00:00.000Z"});
    vec![
        engineering(),
        design(),
        releases(),
        Row::channel("announcements")
            .text(
                &PRIYA,
                "2026-12-21T09:05:00.000Z",
                "the office closes at 15:00 on Thursday",
            )
            .mentions(Mention::All)
            .room(&json!({"ro": true}))
            .sub(&json!({"alert": true, "unread": 1, "groupMentions": 1})),
        random(),
        Row::channel("support")
            .text(
                &SAM,
                "2026-12-20T10:00:00.000Z",
                "two customers ask about the export",
            )
            .mentions(Mention::Me)
            .sub(
                &json!({"alert": true, "unread": 2, "userMentions": 2, "disableNotifications": true}),
            ),
        Row::channel("build-log")
            .text(&LEO, "2026-12-21T08:00:00.000Z", "Nightly build: green")
            .sub(&json!({"alert": true, "unread": 3, "hideUnreadStatus": true})),
        Row::channel("quiet-corner"),
        platform_team(),
        // As the server makes an invitation (`services/room/service.ts`).
        Row::new("p", "offsite", 3)
            .sub(&json!({"status": "INVITED", "inviter": INES.json(), "alert": true,
                         "unread": 1, "userMentions": 1})),
        team("c", "demo-mobile", "Mobile").last(
            &PRIYA,
            "2026-12-17T14:00:00.000Z",
            &What::File("roadmap.pdf", "application/pdf"),
        ),
        team("p", "demo-board", "Board").text(
            &MAYA,
            "2026-12-16T10:00:00.000Z",
            "The agenda is in the calendar",
        ),
        renamed(Row::channel("thread-panel"), &discussion)
            .text(
                &INES,
                "2026-12-21T07:30:00.000Z",
                "Two panes from 900 px on, one below",
            )
            .sub(
                &json!({"prid": "demo-engineering", "alert": true, "tunread": replies,
                        "ls": "2026-12-21T07:30:00.000Z", "lr": "2026-12-21T07:30:00.000Z"}),
            ),
        Row::direct(&[PRIYA])
            .text(
                &PRIYA,
                "2026-12-21T11:20:00.000Z",
                "Can you look at the new icons?",
            )
            .sub(&json!({"alert": true, "unread": 2})),
        leo(),
        Row::direct(&[SAM])
            .last(
                &SAM,
                "2026-12-18T14:20:00.000Z",
                &What::File("whiteboard.png", "image/png"),
            )
            .sub(&json!({"f": true})),
        Row::direct(&[TOMAS]).last(
            &TOMAS,
            "2026-12-03T15:45:00.000Z",
            &What::File("Audio record.mp3", "audio/mpeg"),
        ),
        Row::direct(&[LEO, PRIYA])
            .last(&LEO, joined, &What::System("uj", "leo"))
            .room(&made)
            .sub(&made),
    ]
}

/// A room whose id or names are not made from one name; `of_room` goes over
/// the room.
fn renamed(row: Row, of_room: &Value) -> Row {
    let row = row.room(of_room);
    let id = format!("{}-sub", row.rid());
    let names = json!({"_id": id, "rid": row.rid(), "name": row.room["name"],
                       "fname": row.room["fname"]});
    row.sub(&names)
}

/// The rows of `many-rooms`: 300 channels, then 60 direct messages, each a
/// minute older than the one before.
pub fn many_rooms() -> Vec<Row> {
    let long = "Everything about the move to the new building ".repeat(7);
    let long: String = long.chars().take(300).collect();
    let newest = DateTime::parse_from_rfc3339("2026-12-21T10:59:00Z").unwrap_or_default();
    let channel = |n: u32| {
        let name = format!("room-{n:03}");
        let fname = match n {
            10 | 20 => "Release notes",
            30 => &long,
            40 => "room-\u{202e}040",
            50 => "🎉🚀",
            60 => "Дизайн",
            70 => "ห้องออกแบบ",
            _ => &name,
        };
        renamed(Row::channel(&name), &json!({"fname": fname}))
    };
    let all = (1..=300)
        .map(channel)
        .chain((1..=60).map(|n| Row::direct(&[person(n)])));
    all.zip(0..)
        .map(|(row, minutes)| {
            let at = iso(newest.to_utc() - TimeDelta::minutes(minutes));
            let from = if row.room["t"] == "d" { &MAYA } else { &TOMAS };
            let row = row.text(from, &at, "Nothing new here");
            if row.rid() == "demo-room-080" {
                row.sub(&json!({"alert": true, "unread": 1234}))
            } else {
                row
            }
        })
        .collect()
}
