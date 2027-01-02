//! The one state of rooms, subscriptions and people behind a server whose
//! scene has rows of its own: what its requests answer, and the controls that
//! change it and tell the live sockets, as Rocket.Chat 8.9.1 does
//! (`publications/room`, `publications/subscription`, `users.presence`,
//! `hooks/messages/notifyUsersOnMessage.ts`, `lib/readMessages.ts`,
//! `messaging/unread/unreadMessages.ts`, `lib/rooms`). The requests and controls of single messages: `messages`;
//! what the user sends: `sending`; what the user changes: `changes`; people,
//! what is done to them and reports: `people`; threads:
//! `threads`; files: `files`; encryption: `keys`; what a phone is told of: `pushing`;
//! people and rooms found: `finding`; rooms joined and made: `joining`; what the
//! user does to a room of theirs: `details`; the user's own status: `own`; messages
//! searched for: `searching`; the lists behind a room's page: `lists`; people added to a
//! room and links to it: `inviting`; what a room is, and its end: `settings`; the user's own
//! record: `profile`; the end of their account: `deletion`.

mod changes;
mod deletion;
mod details;
mod files;
mod finding;
mod inviting;
mod joining;
mod keys;
mod lists;
mod messages;
mod own;
mod people;
mod profile;
mod pushing;
mod query;
mod searching;
mod sending;
mod settings;
mod threads;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use chrono::{DateTime, SubsecRound as _, TimeDelta, Utc};
use rocketchat::e2e::RoomKey;
use serde_json::{Value, json};
use url::form_urlencoded;

pub use self::changes::OWN_EMOJI;
pub use self::searching::searched_room;
use self::sending::Echo;
use self::threads::Said;
use crate::avatars::{self, Look};
use crate::files::File;
use crate::login::{Factor, Guard};
use crate::mock_rc::{MockRc, Reply, Request, fixture};
use crate::rows::{Mention, Row, TOMAS, User, What, iso, mention, merge, message, paragraphs};

/// A `from` of `users.presence` older than this is answered in full.
const PRESENCE_WINDOW: TimeDelta = TimeDelta::minutes(10);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Offline,
    Online,
    Away,
    Busy,
}

impl Status {
    const ALL: [(&'static str, Self); 4] = [
        ("offline", Self::Offline),
        ("online", Self::Online),
        ("away", Self::Away),
        ("busy", Self::Busy),
    ];

    fn named(name: &str) -> Option<Self> {
        let hit = Self::ALL.iter().find(|(n, _)| *n == name);
        hit.map(|(_, status)| *status)
    }

    fn name(self) -> &'static str {
        Self::ALL[self as usize].0
    }
}

struct Person {
    user: User,
    status: Status,
    look: Look,
    etag: Option<String>,
    /// A picture of their own, with its type; it goes before `look`.
    picture: Option<(&'static str, Vec<u8>)>,
    /// False: an administrator switched the account off.
    active: bool,
    /// The account was deleted a moment ago: only a search still finds it.
    missing: bool,
    /// The record's `_updatedAt`; `None`: long ago.
    changed: Option<DateTime<Utc>>,
}

/// What a scene starts with. The others are offline and have a letter.
pub struct Start {
    pub me: User,
    /// The answer of `/api/v1/me`, but for the status.
    pub record: Value,
    pub others: Vec<User>,
    pub rows: Vec<Row>,
    pub statuses: Vec<(User, Status)>,
    pub looks: Vec<(User, Look)>,
    /// `UI_Allow_room_names_with_special_chars`.
    pub special_names: bool,
    /// The scene's clock: the time it shows now. It runs on with the real
    /// one. `None`: the machine's time.
    pub clock: Option<DateTime<Utc>>,
}

struct State {
    mock: MockRc,
    record: Value,
    /// The signed-in user first.
    people: Vec<Person>,
    rows: Vec<Row>,
    /// The ids of the subscriptions that went, and when.
    gone: Vec<(Value, DateTime<Utc>)>,
    /// The ids of the rooms that were deleted, and when.
    ended: Vec<(String, DateTime<Utc>)>,
    /// The deleted messages: room, message, when.
    deleted: Vec<(String, Value, DateTime<Utc>)>,
    /// The answer of [`World::reads`].
    reads: Vec<Value>,
    /// The answer of [`World::sent`], each with its request's arrival.
    sent: Vec<(Instant, Value)>,
    /// The answer of [`World::changes`], each with its request's arrival.
    changes: Vec<(Instant, Value)>,
    /// The answer of [`World::members`], the same.
    members: Vec<(Instant, Value)>,
    /// The answer of [`World::reports`], the same.
    reports: Vec<(Instant, Value)>,
    /// The answer of [`World::joins`], the same.
    joins: Vec<(Instant, Value)>,
    /// The answer of [`World::made_rooms`], the same.
    made_rooms: Vec<(Instant, Value)>,
    /// The answer of [`World::writes`], the same.
    writes: Vec<(Instant, Value)>,
    /// The answer of [`World::searches`], the same.
    searches: Vec<(Instant, Value)>,
    search: searching::Settings,
    /// The files that have an address.
    files: Vec<File>,
    /// The answer of [`World::uploads`], each with its `rooms.media`'s arrival.
    uploads: Vec<(Instant, Value)>,
    /// What the sent files may hold together ([`files::KEPT`]).
    most_sent: usize,
    /// How often each file was asked for, by its id.
    downloads: Vec<(String, u32)>,
    /// Files come without their length ([`World::set_storage`]).
    grid: bool,
    /// What the user signs in with.
    guard: Guard,
    /// The tokens that were given out, those that are good no more too.
    tokens: Vec<String>,
    /// The answers of `findOrCreateInvite`.
    invites: Vec<Value>,
    /// `Accounts_Password_History_Enabled`, which is no public setting.
    history: bool,
    /// `None`: a scene without keys.
    keys: Option<keys::Keys>,
    /// Those of `permissions.listAll`.
    permissions: Vec<Value>,
    echo: Echo,
    /// How many sent messages were kept.
    kept: u32,
    special_names: bool,
    /// How far the scene's clock is from the machine's; `None`: it has none.
    shift: Option<TimeDelta>,
    /// The newest `_updatedAt` given out: no two changes share one.
    stamp: DateTime<Utc>,
    made: u32,
}

#[derive(Clone)]
pub struct World(Arc<Mutex<State>>);

type Refused = &'static str;

#[cfg(test)]
impl World {
    /// Maya, a plain user, alone with these rows.
    fn with(rows: Vec<Row>, special_names: bool) -> Self {
        let start = Start {
            me: crate::rows::MAYA,
            record: json!({"roles": ["user"]}),
            others: vec![],
            rows,
            statuses: vec![],
            looks: vec![],
            special_names,
            clock: None,
        };
        Self::install(&MockRc::start(), start)
    }
}

impl World {
    /// Routes the requests of the rows, the people and the pictures.
    pub fn install(mock: &MockRc, start: Start) -> Self {
        let statuses: HashMap<_, _> = start.statuses.iter().map(|(u, s)| (&u.id, *s)).collect();
        let looks: HashMap<_, _> = start.looks.iter().map(|(u, l)| (&u.id, *l)).collect();
        let me = start.me.id.clone();
        let people = [start.me].into_iter().chain(start.others);
        let people = people.map(|user| {
            let default = if user.id == me {
                Status::Online
            } else {
                Status::Offline
            };
            let look = looks.get(&user.id).copied().unwrap_or(Look::Letter);
            Person {
                status: statuses.get(&user.id).copied().unwrap_or(default),
                look,
                etag: (look == Look::Png).then(|| format!("{}-0", user.id)),
                picture: None,
                active: true,
                missing: false,
                changed: None,
                user,
            }
        });
        let people: Vec<Person> = people.collect();
        let all: Vec<User> = people.iter().map(|p| p.user.clone()).collect();
        let mut rows = start.rows;
        for row in &mut rows {
            row.fill(&all);
        }
        let permissions = fixture("permissions_list_all.json");
        let permissions: Value = serde_json::from_str(&permissions).unwrap_or_default();
        let world = Self(Arc::new(Mutex::new(State {
            mock: mock.clone(),
            record: start.record,
            people,
            rows,
            gone: vec![],
            ended: vec![],
            deleted: vec![],
            reads: vec![],
            sent: vec![],
            changes: vec![],
            members: vec![],
            reports: vec![],
            joins: vec![],
            made_rooms: vec![],
            writes: vec![],
            searches: vec![],
            search: searching::Settings::default(),
            files: vec![],
            uploads: vec![],
            most_sent: files::KEPT,
            downloads: vec![],
            grid: false,
            guard: Guard::new(Factor::None),
            tokens: vec![],
            invites: vec![],
            history: false,
            keys: None,
            permissions: permissions["update"]
                .as_array()
                .cloned()
                .unwrap_or_default(),
            echo: Echo::default(),
            kept: 0,
            special_names: start.special_names,
            shift: start.clock.map(|clock| clock - Utc::now()),
            stamp: start.clock.unwrap_or(DateTime::UNIX_EPOCH),
            made: 0,
        })));

        let route = |path: &str, f: fn(&State, &Request) -> Reply| {
            let world = world.clone();
            mock.route_fn("GET", path, move |r| f(&world.lock(), r));
        };
        route("/api/v1/me", |state, _| Reply::json(200, state.me()));
        route("/api/v1/rooms.get", State::rooms_get);
        route("/api/v1/subscriptions.get", State::subscriptions_get);
        route("/api/v1/users.presence", State::users_presence);
        route("/api/v1/rooms.history", State::rooms_history);
        route("/api/v1/chat.syncMessages", State::sync_messages);
        route("/api/v1/chat.getMessage", State::get_message);
        route("/api/v1/chat.getThreadMessages", State::thread_messages);
        route("/api/v1/chat.getThreadsList", State::threads_list);
        route("/api/v1/rooms.info", State::rooms_info);
        route("/api/v1/subscriptions.getOne", State::subscription);
        let reader = world.clone();
        mock.route_fn("POST", "/api/v1/subscriptions.read", move |r| {
            reader.lock().subscriptions_read(r)
        });
        let reader = world.clone();
        mock.route_fn("POST", "/api/v1/chat.readThread", move |r| {
            reader.lock().read_thread(r)
        });
        let sender = world.clone();
        mock.route_fn("POST", "/api/v1/chat.sendMessage", move |r| sender.send(r));
        world.route_changes(mock);
        world.route_people(mock);
        world.route_files(mock);
        world.route_finding(mock);
        world.route_joining(mock);
        world.route_details(mock);
        world.route_own(mock);
        world.route_searching(mock);
        world.route_lists(mock);
        world.route_inviting(mock);
        world.route_settings(mock);
        world.route_profile(mock);
        world.route_deletion(mock);
        let pictures = world.clone();
        mock.route_prefix("GET", "/avatar/", move |r| pictures.lock().avatar(r));
        world
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the user signs in with.
    pub fn set_guard(&self, guard: Guard) {
        self.lock().guard = guard;
    }

    /// A token of the user's, which a new password ends.
    pub fn new_token(&self) -> String {
        let mut state = self.lock();
        let token = state.mock.new_token();
        state.tokens.push(token.clone());
        token
    }

    /// These people are there.
    pub fn show(&self, who: &[(User, Status)]) {
        let mut state = self.lock();
        for person in &mut state.people {
            if let Some((_, status)) = who.iter().find(|(user, _)| user.id == person.user.id) {
                person.status = *status;
            }
        }
    }

    /// Fields that go over those of the user's record.
    pub fn describe(&self, more: &Value) {
        merge(&mut self.lock().record, more);
    }

    /// The signed-in user as they are now, for the answer of a login.
    pub fn me(&self) -> Value {
        self.lock().me()
    }

    /// `GET /__mock/reads`: the `subscriptions.read` and
    /// `chat.readThread` that came in, in order.
    pub fn reads(&self) -> Value {
        json!({"reads": self.lock().reads})
    }

    /// `POST /__mock/rooms`.
    pub fn change_room(&self, r: &Request) -> Result<Value, Refused> {
        let param = |name| r.query_param(name).filter(|v| !v.trim().is_empty());
        let mut state = self.lock();
        let name = || param("name").ok_or("name must be the room's new name");
        match param("do").as_deref() {
            Some("add") => {
                let rid = state.add(&name()?)?;
                return Ok(json!({"rid": rid}));
            }
            Some(
                "message" | "reply" | "edit" | "delete" | "typing" | "read" | "unread" | "state"
                | "remove" | "rename" | "react" | "favorite" | "leave" | "notify" | "topic"
                | "private" | "delete-room" | "invite" | "role",
            ) => {}
            _ => {
                return Err(
                    "do must be message, reply, edit, delete, react, typing, read, unread, state, remove, \
                     add, rename, favorite, leave, notify, topic, private, invite, role or \
                     delete-room",
                );
            }
        }
        let rid = param("rid").unwrap_or_default();
        let row = state
            .rows
            .iter()
            .position(|row| row.rid() == rid && row.sub.is_some())
            .ok_or("rid must be a room of the user's list")?;
        let text = || param("text").ok_or("text must be the message's text");
        let on = || match param("on").as_deref() {
            Some("1") => Ok(true),
            Some("0") => Ok(false),
            _ => Err("on must be 1 or 0"),
        };
        // The first `id` is the server's.
        let id = || {
            let all = form_urlencoded::parse(r.query.as_bytes());
            let mut ids = all.filter(|(k, _)| k == "id").skip(1);
            let id = ids
                .next()
                .ok_or("a second id must be a message of the room")?;
            Ok::<_, Refused>(id.1.into_owned())
        };
        // In a room whose key the mock has a text is sealed.
        let readable = || match param("plain").as_deref() {
            None | Some("0") => Ok(false),
            Some("1") => Ok(true),
            Some(_) => Err("plain must be 1 or 0"),
        };
        match param("do").as_deref() {
            Some("edit") => state.edit(row, &id()?, &text()?, readable()?)?,
            Some("delete") => state.delete(row, &id()?)?,
            Some("react") => {
                let from = state.author(row, param("from"))?;
                if from.id == state.people[0].user.id {
                    return Err("from must be somebody else");
                }
                let emoji = param("emoji").ok_or("emoji must be the name of an emoji")?;
                let on = param("on").is_none() || on()?;
                state.react_as(row, &id()?, &from, &emoji, on)?;
            }
            Some("typing") => {
                let from = state.author(row, param("from"))?;
                let on = on()?;
                state.typing(row, &from, on);
            }
            Some("read") => state.read(row, true),
            Some("unread") => state.unread(row, &id()?)?,
            Some("state") => state.set(row, r)?,
            Some("remove") => state.remove(row)?,
            Some("rename") => {
                let news = state.rename(row, &name()?)?;
                state.tell_news(&rid, &news);
            }
            Some("favorite") => {
                let news = state.set_favorite(row, on()?);
                state.tell_news(&rid, &news);
            }
            Some("leave") => {
                if state.rows[row].room["t"] == "d" {
                    return Err("nobody can leave a direct message");
                }
                let news = state.go(row).ok_or("the user is the room's last owner")?;
                state.tell_news(&rid, &news);
            }
            Some("notify") => {
                let news = state.notify(row, r)?;
                state.tell_news(&rid, &news);
            }
            Some(what @ ("topic" | "private" | "delete-room" | "invite" | "role")) => {
                let news = state.by_another(row, what, r)?;
                state.tell_news(&rid, &news);
            }
            _ => {
                let from = state.author(row, param("from"))?;
                let text = text()?;
                let who = match param("mention").as_deref() {
                    None => None,
                    Some("me") => Some(Mention::Me),
                    Some("all") => Some(Mention::All),
                    Some(_) => return Err("mention must be me or all"),
                };
                let key = if readable()? { None } else { state.key_of(row) };
                if param("do").as_deref() == Some("reply") {
                    let said = Said {
                        text: &text,
                        who,
                        tmid: &param("tmid").ok_or("tmid must be a message of the room")?,
                        shown: match param("shown").as_deref() {
                            None | Some("0") => false,
                            Some("1") => true,
                            Some(_) => return Err("shown must be 1 or 0"),
                        },
                        follows: false,
                        key: key.as_ref(),
                    };
                    return Ok(json!({"id": state.reply(row, &from, &said)?}));
                }
                let at = match param("at") {
                    None => None,
                    Some(_) if state.shift.is_some() => {
                        return Err("at is refused: this scene has a clock of its own");
                    }
                    Some(at) => Some(time(&at).ok_or("at must be a time: 2026-12-21T11:59:00Z")?),
                };
                let id = state.post(row, &from, &What::Text(&text), (who, at), key.as_ref());
                return Ok(json!({"id": id}));
            }
        }
        Ok(json!({}))
    }

    /// `POST /__mock/avatar`.
    pub fn change_avatar(&self, r: &Request) -> Result<Value, Refused> {
        let mut state = self.lock();
        let person = state.named(r)?;
        let look = r.query_param("how").and_then(|h| Look::named(&h));
        let look = look.ok_or("how must be letter, png or not-found")?;
        let (now, made) = (state.now(), state.next());
        let p = &mut state.people[person];
        p.look = look;
        p.picture = None;
        p.changed = Some(now);
        p.etag = (look == Look::Png).then(|| format!("{}-{made}", p.user.id));
        let mut change = json!({"username": p.user.username});
        if let Some(etag) = &p.etag {
            change["etag"] = json!(etag);
        }
        let args = json!([change]);
        state
            .mock
            .stream("stream-notify-logged", "updateAvatar", args);
        Ok(json!({}))
    }
}

/// The requests.
impl State {
    fn me(&self) -> Value {
        let mut me = self.record.clone();
        me["status"] = json!(self.people[0].status.name());
        me
    }

    fn rooms_get(&self, r: &Request) -> Reply {
        let since = match since(r) {
            Ok(since) => since,
            Err(()) => return bad_since("error-updatedSince-param-invalid", "updatedSince"),
        };
        let joined = self.rows.iter().filter(|row| row.sub.is_some());
        let update = joined.map(|row| &row.room).filter(|r| newer(r, since));
        let update: Vec<_> = update.collect();
        // The rooms that were deleted. One the user was removed from is not:
        // it is only missing above.
        let ended = self.ended.iter();
        let ended = ended.filter(|(_, at)| since.is_some_and(|since| *at > since));
        let remove: Vec<_> = ended
            .map(|(id, at)| json!({"_id": id, "_deletedAt": iso(*at)}))
            .collect();
        Reply::json(
            200,
            json!({"update": update, "remove": remove, "success": true}),
        )
    }

    fn subscriptions_get(&self, r: &Request) -> Reply {
        let since = match since(r) {
            Ok(since) => since,
            Err(()) => return bad_since("error-roomId-param-invalid", "lastUpdate"),
        };
        let subs = self.rows.iter().filter_map(|row| row.sub.as_ref());
        let update: Vec<_> = subs.filter(|s| newer(s, since)).collect();
        // The id of the subscription, not of its room.
        let gone = self.gone.iter();
        let gone = gone.filter(|(_, at)| since.is_some_and(|since| *at > since));
        let remove: Vec<_> = gone
            .map(|(id, at)| json!({"_id": id, "_deletedAt": iso(*at)}))
            .collect();
        Reply::json(
            200,
            json!({"update": update, "remove": remove, "success": true}),
        )
    }

    /// In this order: `ids`, a recent `from`, everybody.
    fn users_presence(&self, r: &Request) -> Reply {
        let query = form_urlencoded::parse(r.query.as_bytes());
        let ids: Vec<String> = query
            .filter(|(k, _)| k == "ids" || k == "ids[]")
            .flat_map(|(_, v)| v.split(',').map(str::to_owned).collect::<Vec<_>>())
            .collect();
        let from = r.query_param("from").and_then(|from| time(&from));
        // By the scene's clock: the app's `from` is the newest `_updatedAt`
        // of its last sync, less 30 seconds.
        let now = Utc::now() + self.shift.unwrap_or_default();
        let from = from.filter(|from| now - from < PRESENCE_WINDOW);
        let there = |p: &Person| p.status != Status::Offline;
        let people = self.people.iter().enumerate();
        let people = people.filter(|(i, p)| {
            if !ids.is_empty() {
                there(p) && ids.iter().any(|id| *id == p.user.id)
            } else if let Some(from) = from {
                *i != 0 && p.changed.is_some_and(|at| at >= from)
            } else {
                there(p)
            }
        });
        let users: Vec<Value> = people
            .map(|(_, p)| {
                let mut user = p.user.json();
                user["status"] = json!(p.status.name());
                if let Some(etag) = &p.etag {
                    user["avatarETag"] = json!(etag);
                }
                let text = self.status_text(p);
                if !text.is_empty() {
                    user["statusText"] = json!(text);
                }
                if p.user.id == self.people[0].user.id {
                    for key in ["statusSource", "statusExpiresAt"] {
                        if let Some(v) = self.record.get(key) {
                            user[key] = v.clone();
                        }
                    }
                }
                user
            })
            .collect();
        let full = ids.is_empty() && from.is_none();
        Reply::json(200, json!({"users": users, "full": full, "success": true}))
    }

    fn avatar(&self, r: &Request) -> Reply {
        let path = r.path.strip_prefix("/avatar/").unwrap_or_default();
        let whose = |s: &str| {
            // As a query without `+` and `&`: percent-decoded.
            let s = s.replace('+', "%2B").replace('&', "%26");
            let mut pairs = form_urlencoded::parse(s.as_bytes());
            pairs
                .next()
                .map(|(k, _)| k.into_owned())
                .unwrap_or_default()
        };
        if let Some(rid) = path.strip_prefix("room/") {
            return self.room_avatar(&whose(rid), r);
        }
        let person = if let Some(id) = path.strip_prefix("uid/") {
            let id = whose(id);
            let Some(p) = self.people.iter().find(|p| p.user.id == id) else {
                return Look::NotFound.reply("", r);
            };
            Ok(p)
        } else {
            let name = whose(path);
            if name.is_empty() {
                return Look::NotFound.reply("", r);
            }
            // A name nobody has gets a letter too.
            self.person(&name).map(|i| &self.people[i]).ok_or(name)
        };
        match person {
            Ok(p) => match &p.picture {
                Some((mime, bytes)) => avatars::stored(mime, bytes),
                None => p.look.reply(&p.user.username, r),
            },
            Err(name) => Look::Letter.reply(&name, r),
        }
    }

    fn room_avatar(&self, rid: &str, r: &Request) -> Reply {
        let find = |rid: &str| self.rows.iter().find(|row| row.rid() == rid);
        // A discussion has its parent's.
        let parent = |row: &Row| row.room["prid"].as_str().map(str::to_owned);
        let row = match find(rid) {
            Some(row) => parent(row).map_or(Some(row), |prid| find(&prid)),
            None => None,
        };
        let Some(row) = row else {
            return Look::NotFound.reply("", r);
        };
        let name = avatars::room_name(&row.room, row.sub.as_ref(), self.special_names);
        Look::Letter.reply(name, r)
    }
}

/// The changes.
impl State {
    fn person(&self, username: &str) -> Option<usize> {
        self.people.iter().position(|p| p.user.username == username)
    }

    fn named(&self, r: &Request) -> Result<usize, Refused> {
        let user = r.query_param("user").unwrap_or_default();
        self.person(&user).ok_or("user must be a user name")
    }

    /// The person of a `from`, who can write into the room.
    fn author(&self, row: usize, from: Option<String>) -> Result<User, Refused> {
        let from = from.and_then(|from| self.person(&from));
        let from = &self.people[from.ok_or("from must be a user name")?].user;
        let room = &self.rows[row].room;
        if room["t"] == "d" {
            let members = room["uids"].as_array();
            if !members.is_some_and(|m| m.iter().any(|id| *id == json!(from.id))) {
                return Err("from must be a member of the direct message");
            }
        }
        Ok(from.clone())
    }

    /// The time of a change by the scene's clock, later than every earlier
    /// one and than the clock's start.
    fn now(&mut self) -> DateTime<Utc> {
        let next = self.stamp + TimeDelta::milliseconds(1);
        // Whole milliseconds, as the records have them.
        let now = Utc::now() + self.shift.unwrap_or_default();
        self.stamp = now.trunc_subsecs(3).max(next);
        self.stamp
    }

    fn next(&mut self) -> u32 {
        self.made += 1;
        self.made
    }

    /// An event of the signed-in user.
    fn tell(&self, event: &str, args: Value) {
        let event = format!("{}/{event}", self.people[0].user.id);
        self.mock.stream("stream-notify-user", &event, args);
    }

    fn tell_sub(&self, action: &str, sub: &Value) {
        self.tell("subscriptions-changed", json!([action, in_event(sub)]));
    }

    fn tell_room(&self, action: &str, room: &Value) {
        self.tell("rooms-changed", json!([action, in_event(room)]));
    }

    fn tell_message(&self, row: usize, m: &Value) {
        self.tell_message_to(row, m, self.rows[row].sub.is_some());
    }

    /// `there`: as to somebody who is in the room.
    fn tell_message_to(&self, row: usize, m: &Value, there: bool) {
        let room = &self.rows[row].room;
        let about = json!({"roomParticipant": there, "roomType": room["t"],
                           "roomName": room["name"]});
        let args = json!([in_event(m), about]);
        self.mock
            .stream("stream-room-messages", "__my_messages__", args);
    }

    /// Changes the subscription of `row` and returns it as it was and is.
    fn update_sub(&mut self, row: usize, change: &Value) -> (Value, Value) {
        let now = iso(self.now());
        let sub = self.rows[row].sub.get_or_insert_with(|| json!({}));
        let old = sub.clone();
        merge(sub, change);
        sub["_updatedAt"] = json!(now);
        (old, sub.clone())
    }

    fn message(
        &mut self,
        row: usize,
        from: &User,
        text: &str,
        who: Option<Mention>,
        at: Option<DateTime<Utc>>,
    ) -> String {
        self.post(row, from, &What::Text(text), (who, at), None)
    }

    /// `key`: the text is sealed with it.
    fn post(
        &mut self,
        row: usize,
        from: &User,
        what: &What,
        (who, at): (Option<Mention>, Option<DateTime<Utc>>),
        key: Option<&RoomKey>,
    ) -> String {
        let me = self.people[0].user.clone();
        let own = from.id == me.id;
        let direct = self.rows[row].room["t"] == "d";
        let now = self.now();
        let (n, rid) = (self.next(), self.rows[row].rid().to_owned());
        let id = format!("{rid}-m{n}");
        let mut m = message(&id, &rid, from, &iso(at.unwrap_or(now)), what);
        m["_updatedAt"] = json!(iso(now));
        if let Some(who) = who {
            mention(&mut m, who, &me);
        }
        if let Some(key) = key {
            keys::seal_text(&mut m, key);
        }

        let sub = self.rows[row].sub.clone().unwrap_or_default();
        if own {
            // The other devices of the sender read it too.
            let (_, sub) = self.update_sub(row, &as_read(now));
            self.tell_sub("updated", &sub);
        } else if direct || who.is_some() || sub["alert"] != true || sub["open"] != true {
            // `Unread_Count` and `Unread_Count_DM` at their defaults: a direct
            // message counts, elsewhere only a mention does.
            let more = |key: &str, by: bool| json!(sub[key].as_u64().unwrap_or(0) + u64::from(by));
            let change = json!({
                "alert": true, "open": true,
                "unread": more("unread", direct || who.is_some()),
                "userMentions": more("userMentions", who == Some(Mention::Me)),
                "groupMentions": more("groupMentions", who == Some(Mention::All)),
            });
            // The event has the new numbers on the old record, its old
            // `_updatedAt` included.
            let (mut told, _) = self.update_sub(row, &change);
            merge(&mut told, &change);
            self.tell_sub("updated", &told);
        }

        self.keep(row, m.clone());
        self.tell_message(row, &m);
        self.tell_room("updated", &self.rows[row].room);
        id
    }

    /// `m` is the room's newest message from now on.
    fn keep(&mut self, row: usize, m: Value) {
        let now = iso(self.now());
        let r = &mut self.rows[row];
        let msgs = r.room["msgs"].as_u64().unwrap_or(0) + 1;
        merge(
            &mut r.room,
            &json!({"lastMessage": m, "lm": m["ts"], "msgs": msgs, "_updatedAt": now}),
        );
        r.messages.push(m);
    }

    /// Read to its end. Without `threads` its unread ones stay, and with them
    /// the alert.
    fn read(&mut self, row: usize, threads: bool) {
        let mut alert = false;
        if let Some(sub) = self.rows[row].sub.as_mut().and_then(Value::as_object_mut) {
            if threads {
                for key in ["tunread", "tunreadUser", "tunreadGroup"] {
                    sub.remove(key);
                }
            }
            let unread = sub.get("tunread").and_then(Value::as_array);
            let unread = unread.is_some_and(|ids| !ids.is_empty());
            alert = unread && sub.get("alert") == Some(&json!(true));
        }
        let now = self.now();
        let mut change = as_read(now);
        change["alert"] = json!(alert);
        let (_, sub) = self.update_sub(row, &change);
        self.tell_sub("updated", &sub);
    }

    /// The subscription goes, the room lives on.
    fn remove(&mut self, row: usize) -> Result<(), Refused> {
        if self.rows[row].room["t"] == "d" {
            return Err("nobody can be removed from a direct message");
        }
        if let Some(sub) = self.take_sub(row) {
            self.tell_sub("removed", &sub);
        }
        Ok(())
    }

    /// The user is in the room no more. Returns the subscription that went.
    fn take_sub(&mut self, row: usize) -> Option<Value> {
        let sub = self.rows[row].sub.take()?;
        let now = self.now();
        let room = &mut self.rows[row].room;
        let members = room["usersCount"].as_u64().unwrap_or(1);
        room["usersCount"] = json!(members.saturating_sub(1));
        room["_updatedAt"] = json!(iso(now));
        self.gone.push((sub["_id"].clone(), now));
        Some(sub)
    }

    /// A channel that Tomás made with the user in it, and his message.
    fn add(&mut self, name: &str) -> Result<String, Refused> {
        let slug = self.slug(name, None)?;
        let now = iso(self.now());
        let made = json!({"ts": now, "_updatedAt": now});
        let mut row = Row::new("c", &slug, 6).sub(&made);
        merge(&mut row.room, &made);
        row.room["fname"] = json!(name);
        if let Some(sub) = &mut row.sub {
            sub["fname"] = json!(name);
            sub["u"] = self.people[0].user.json();
            self.tell_sub("inserted", sub);
        }
        self.tell_room("inserted", &row.room);
        row.fill(&self.users());
        let rid = row.rid().to_owned();
        self.rows.push(row);
        let text = format!("Welcome to {name}");
        self.message(self.rows.len() - 1, &TOMAS, &text, None, None);
        Ok(rid)
    }

    /// Tomás gives the room another name. That marks it unread, but for a
    /// discussion; his system message is no last message.
    fn rename(&mut self, row: usize, name: &str) -> Result<Vec<changes::News>, Refused> {
        let room = &self.rows[row].room;
        if room["t"] == "d" {
            return Err("a direct message has no name of its own");
        }
        let change = if room["prid"].is_string() {
            json!({"fname": name})
        } else {
            json!({"name": self.slug(name, Some(row))?, "fname": name})
        };
        Ok(self.put_name(row, &change, name, &TOMAS))
    }

    /// The `name` of a room shown as `name` (`getValidRoomName.ts`). Where
    /// special characters are allowed the server spells them out in Latin
    /// letters; here they are left out.
    fn slug(&mut self, name: &str, of: Option<usize>) -> Result<String, Refused> {
        let slug = self.spelled(name);
        if !slug.chars().all(plain) {
            return Err("name must be of the letters a to z, digits, -, _ and .");
        }
        let rid = format!("demo-{slug}");
        let taken = |(i, row): (usize, &Row)| {
            Some(i) != of && (row.room["name"] == slug || (of.is_none() && row.rid() == rid))
        };
        if self.rows.iter().enumerate().any(taken) {
            return Err("another room has this name");
        }
        Ok(slug)
    }

    /// `name` in the letters that a room's `name` may have, where the server
    /// makes them of any.
    fn spelled(&mut self, name: &str) -> String {
        if !self.special_names {
            return name.to_owned();
        }
        let words = name.split(|c| !plain(c)).filter(|w| !w.is_empty());
        let slug = words.collect::<Vec<_>>().join("-");
        if slug.is_empty() {
            return format!("named-{}", self.next());
        }
        slug
    }
}

/// What `UTF8_Channel_Names_Validation` lets through by default.
fn plain(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')
}

fn as_read(now: DateTime<Utc>) -> Value {
    json!({"alert": false, "open": true, "unread": 0, "userMentions": 0, "groupMentions": 0,
           "ls": iso(now)})
}

fn time(s: &str) -> Option<DateTime<Utc>> {
    let at = DateTime::parse_from_rfc3339(s).ok()?;
    Some(at.to_utc())
}

/// `updatedSince`; an empty one counts as none, as on the server.
fn since(r: &Request) -> Result<Option<DateTime<Utc>>, ()> {
    match r.query_param("updatedSince").filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(s) => time(&s).map(Some).ok_or(()),
    }
}

fn bad_since(kind: &str, name: &str) -> Reply {
    let error = format!("The \"{name}\" query parameter must be a valid date. [{kind}]");
    Reply::json(
        400,
        json!({"success": false, "error": error, "errorType": kind}),
    )
}

/// Whether `record` is part of an answer: strictly newer than `since`.
fn newer(record: &Value, since: Option<DateTime<Utc>>) -> bool {
    let at = record["_updatedAt"].as_str().and_then(time);
    since.is_none_or(|since| at.is_some_and(|at| at > since))
}

/// `record` as an event has it: its dates as `{"$date": ms}`.
fn in_event(record: &Value) -> Value {
    match record {
        Value::Array(all) => all.iter().map(in_event).collect(),
        Value::Object(all) => {
            let field = |(k, v): (&String, &Value)| {
                let date = matches!(
                    k.as_str(),
                    "ts" | "ls"
                        | "lm"
                        | "lr"
                        | "tlm"
                        | "dlm"
                        | "editedAt"
                        | "pinnedAt"
                        | "_updatedAt"
                );
                let at = v.as_str().filter(|_| date).and_then(time);
                let v = at.map(|at| json!({"$date": at.timestamp_millis()}));
                (k.clone(), v.unwrap_or_else(|| in_event(&all[k])))
            };
            Value::Object(all.iter().map(field).collect())
        }
        other => other.clone(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::rows::{LEO, MAYA};

    /// No answer tells the moment of a change, so this is not tested from
    /// outside.
    #[test]
    fn a_from_names_who_changed_at_that_very_moment() {
        let mock = MockRc::start();
        let start = Start {
            me: MAYA,
            record: json!({}),
            others: vec![LEO],
            rows: vec![],
            statuses: vec![],
            looks: vec![],
            special_names: false,
            clock: time("2026-12-21T12:00:00Z"),
        };
        let world = World::install(&mock, start);
        let request = |query: String| Request {
            method: "GET".into(),
            path: String::new(),
            query,
            headers: vec![],
            body: String::new(),
            raw: vec![],
            at: std::time::Instant::now(),
        };
        type Change = fn(&World, &Request) -> Result<Value, Refused>;
        let changes: [(Change, &str); 2] = [
            (World::change_presence, "user=leo&status=busy"),
            (World::change_avatar, "user=leo&how=png"),
        ];
        for (change, query) in changes {
            let before = world.lock().people[1].changed;
            assert!(change(&world, &request(query.into())).is_ok());
            let state = world.lock();
            let at = state.people[1].changed.unwrap();
            assert!(Some(at) != before, "{query}");
            assert_eq!(at, at.trunc_subsecs(3), "{query}");
            let count = |from| {
                let answer = state.users_presence(&request(format!("from={}", iso(from))));
                let answer: Value = serde_json::from_str(&answer.body).unwrap();
                answer["users"].as_array().unwrap().len()
            };
            assert_eq!(count(at), 1, "{query}");
            assert_eq!(count(at + TimeDelta::milliseconds(1)), 0, "{query}");
        }
    }
}
