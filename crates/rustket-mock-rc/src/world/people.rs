//! People as Rocket.Chat 8.9.1 has them: who somebody is and who is in a room
//! (`users.info`, `channels.roles`, `groups.roles`,
//! `rooms.membersOrderedByRole`, `im.members`: `api/v1/users.ts`,
//! `lib/users/getFullUserData.ts`, `lib/authorization/getRoomRoles.ts`,
//! `lib/findUsersOfRoomOrderedByRole.ts`), what is done to a member (roles,
//! `rooms.muteUser`, `rooms.unmuteUser`, `channels.kick`, `groups.kick`,
//! `teams.removeMember`: `meteor-methods/rooms`, `services/team/service.ts`),
//! `chat.ignoreUser`, `im.create`, `im.blockUser` and the methods `blockUser`
//! and `unblockUser` of before 8.6, `rooms.hide`, `rooms.open`,
//! `chat.reportMessage` and `moderation.reportUser`, and the lists of what
//! came in.
//!
//! Left out: what a user with `view-full-other-user-info` or
//! `kick-user-from-any-c-room` may do besides, which nobody has here; `sort`,
//! and `importId`, `email` and `includeUserRooms` of `users.info`; the user
//! who removes themselves; what a line of these in a discussion does to its
//! message in the parent. Where the server tells of a room twice for one
//! request, it is told once, and after the line; the server tells it before.

use super::changes::{News, Noted, Outcome, Taken, asked, invalid, no};
use super::messages::{param, readable, refused, thrown};
use super::sending::{came, whole};
use super::threads::page_of;
use super::*;
use crate::answers::failure;

/// The room roles, with the end of the names of their endpoints.
const ROLES: [(&str, &str); 3] = [
    ("owner", "Owner"),
    ("moderator", "Moderator"),
    ("leader", "Leader"),
];

pub(super) const NOT_ALLOWED: (&str, &str) = ("error-not-allowed", "Not allowed");
const NOT_IN_ROOM: (&str, &str) = ("error-user-not-in-room", "User is not in this room");
pub(super) const INVALID_ROOM: (&str, &str) = ("error-invalid-room", "Invalid room");

type Act = fn(&mut State, &Value) -> Outcome;

const ACTS: [(&str, Act); 9] = [
    ("rooms.muteUser", |state, sent| state.mute(sent, true)),
    ("rooms.unmuteUser", |state, sent| state.mute(sent, false)),
    ("channels.kick", |state, sent| state.kick(sent, false)),
    ("groups.kick", |state, sent| state.kick(sent, true)),
    ("teams.removeMember", State::remove_from_team),
    ("im.create", State::create_direct),
    ("im.blockUser", State::block_partner),
    ("rooms.hide", State::hide),
    ("rooms.open", State::show),
];

type Report = fn(&State, &Value) -> Result<(), Box<Reply>>;

pub(super) fn done(answer: Value, rid: &str, news: Vec<News>) -> Outcome {
    let rid = rid.to_owned();
    Ok(Taken { answer, rid, news })
}

pub(super) fn says((kind, text): (&str, &str), method: &str) -> Box<Reply> {
    no(kind, text, method)
}

/// The string `name` of a body, of one character at least.
fn some<'a>(sent: &'a Value, name: &str) -> Result<&'a str, Box<Reply>> {
    let text = asked(sent, name)?;
    if text.is_empty() {
        return Err(invalid("must NOT have fewer than 1 characters"));
    }
    Ok(text)
}

/// The rank of a member in the list of a room (`ROOM_ROLE_PRIORITY_MAP`).
pub(super) fn rank(roles: &Value) -> u32 {
    let has = |role: &str| {
        let all = roles.as_array();
        all.is_some_and(|all| all.iter().any(|one| one == role))
    };
    match () {
        () if has("owner") => 0,
        () if has("leader") => 250,
        () if has("moderator") => 500,
        () => 10_000,
    }
}

fn without(all: &Value, one: &str) -> Vec<Value> {
    let all = all.as_array().into_iter().flatten();
    all.filter(|v| *v != one).cloned().collect()
}

/// `all` with `one` in it or not.
fn set(all: &Value, one: &str, on: bool) -> Value {
    let has = all
        .as_array()
        .is_some_and(|all| all.iter().any(|v| v == one));
    match (on, has) {
        (true, false) => {
            let mut all = without(all, one);
            all.push(json!(one));
            json!(all)
        }
        (false, true) => json!(without(all, one)),
        _ => all.clone(),
    }
}

/// What a request about people asks for: its body, its query or the
/// parameters of its method.
fn sent(r: &Request) -> Value {
    if r.method == "GET" {
        let query = form_urlencoded::parse(r.query.as_bytes());
        return query.map(|(k, v)| (k.into_owned(), json!(v))).collect();
    }
    if r.path.contains("/method.call/") {
        return r.method_frame()["params"][0].clone();
    }
    r.json()
}

impl World {
    pub(super) fn route_people(&self, mock: &MockRc) {
        let read = |path: &str, f: fn(&State, &Request) -> Reply| {
            let world = self.clone();
            mock.route_fn("GET", path, move |r| f(&world.lock(), r));
        };
        read("/api/v1/users.info", State::users_info);
        read("/api/v1/channels.roles", |s, r| s.room_roles(r, false));
        read("/api/v1/groups.roles", |s, r| s.room_roles(r, true));
        read("/api/v1/rooms.membersOrderedByRole", State::room_members);
        read("/api/v1/im.members", State::direct_members);

        let noted: fn(&mut State) -> &mut Noted = |state| &mut state.members;
        for (name, act) in ACTS {
            let world = self.clone();
            mock.route_fn("POST", &format!("/api/v1/{name}"), move |r| {
                world.change(r, noted, |state| act(state, &sent(r)))
            });
        }
        for (role, name) in ROLES {
            for (kind, group) in [("channels", false), ("groups", true)] {
                for (verb, on) in [("add", true), ("remove", false)] {
                    let world = self.clone();
                    let path = format!("/api/v1/{kind}.{verb}{name}");
                    mock.route_fn("POST", &path, move |r| {
                        world.change(r, noted, |state| {
                            state.give_role(&sent(r), group, (role, name), on)
                        })
                    });
                }
            }
        }
        for (name, on) in [("blockUser", true), ("unblockUser", false)] {
            let world = self.clone();
            mock.route_fn("POST", &crate::mock_rc::method_path(name), move |r| {
                world.change(r, noted, |state| state.block_method(&sent(r), on))
            });
        }
        let world = self.clone();
        mock.route_fn("GET", "/api/v1/chat.ignoreUser", move |r| {
            world.change(r, noted, |state| state.ignore(&sent(r)))
        });

        let reports: [(&str, Report); 2] = [
            ("chat.reportMessage", State::report_message),
            ("moderation.reportUser", State::report_user),
        ];
        for (name, report) in reports {
            let world = self.clone();
            mock.route_fn("POST", &format!("/api/v1/{name}"), move |r| {
                let mut state = world.lock();
                if let Err(refusal) = report(&state, &r.json()) {
                    return *refusal;
                }
                let entry = state.reports.iter_mut().find(|(at, _)| *at == r.at);
                if let Some((_, entry)) = entry {
                    entry["done"] = json!(true);
                }
                Reply::json(200, json!({"success": true}))
            });
        }
    }

    /// `GET /__mock/members`: every request that does something to a person,
    /// in order.
    pub fn members(&self) -> Value {
        let state = self.lock();
        let all = state.members.iter().map(|(_, entry)| entry);
        json!({"members": all.collect::<Vec<_>>()})
    }

    /// `GET /__mock/reports`: every report that came in, in order.
    pub fn reports(&self) -> Value {
        let state = self.lock();
        let all = state.reports.iter().map(|(_, entry)| entry);
        json!({"reports": all.collect::<Vec<_>>()})
    }

    /// Notes a request for [`World::members`] before anything answers it. One
    /// whose body did not come whole is left out.
    pub fn member_came(&self, r: &Request) {
        if !whole(r) {
            return;
        }
        let sent = sent(r);
        let mut state = self.lock();
        let what = r.path.rsplit(['.', '/']).next().unwrap_or_default();
        let row = |key: &str, id: &Value| {
            let row = state.rows.iter().find(|row| row.room[key] == *id);
            row.filter(|_| id.is_string())
        };
        let rid = match (&sent["roomId"], &sent["rid"]) {
            (Value::Null, Value::Null) => {
                let team = row("teamId", &sent["teamId"]);
                team.map_or(Value::Null, |row| json!(row.rid()))
            }
            (Value::Null, rid) | (rid, _) => rid.clone(),
        };
        let user = [&sent["userId"], &sent["blocked"]];
        let user = user.into_iter().find(|id| id.is_string()).cloned();
        let user = user.unwrap_or_else(|| match sent["username"].as_str() {
            Some(name) => state.user_called(name).map_or(Value::Null, |u| json!(u.id)),
            None if what == "blockUser" => {
                let uids = row("_id", &rid).map(|row| row.room["uids"].clone());
                state.partner(&uids.unwrap_or_default())
            }
            None => Value::Null,
        });
        let mut entry = json!({"what": what, "rid": rid, "user": user, "done": false,
                               "atMs": came(r).timestamp_millis()});
        match what {
            "ignoreUser" => entry["on"] = json!(ignores(&sent)),
            "blockUser" => entry["on"] = json!(sent["block"] != false),
            "unblockUser" => entry["on"] = json!(false),
            "create" => entry["made"] = json!(false),
            _ => {}
        }
        state.members.push((r.at, entry));
    }

    /// The same for [`World::reports`].
    pub fn report_came(&self, r: &Request) {
        if !whole(r) {
            return;
        }
        let sent = r.json();
        let mut state = self.lock();
        let words = sent["description"].as_str().unwrap_or_default();
        let mut entry = json!({"length": words.chars().count(), "done": false,
                               "atMs": came(r).timestamp_millis()});
        if r.path.ends_with(".reportUser") {
            merge(&mut entry, &json!({"what": "user", "user": sent["userId"]}));
        } else {
            let id = &sent["messageId"];
            let row = id.as_str().and_then(|id| state.find(id));
            let rid = row.map(|(row, _)| row.rid());
            merge(
                &mut entry,
                &json!({"what": "message", "rid": rid, "id": id}),
            );
        }
        state.reports.push((r.at, entry));
    }

    /// `POST /__mock/version`: what `/api/info` says from now on.
    pub fn set_version(&self, r: &Request) -> Result<Value, Refused> {
        let value = r.query_param("value").unwrap_or_default();
        let number = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        if value.split('.').count() < 2 || !value.split('.').all(number) {
            return Err("value must be a version: 8.5.0");
        }
        let mut info: Value = serde_json::from_str(&fixture("info.json")).unwrap_or_default();
        info["version"] = json!(value);
        let mock = &self.lock().mock;
        mock.route("GET", "/api/info", Reply::json(200, info));
        Ok(json!({}))
    }
}

/// `ignore` as the server reads it: any text with a 1 or `true` in it.
fn ignores(sent: &Value) -> bool {
    let ignore = sent["ignore"].as_str().unwrap_or_default();
    ignore.contains("true") || ignore.contains('1')
}

/// The records.
impl State {
    pub(super) fn users(&self) -> Vec<User> {
        self.people.iter().map(|p| p.user.clone()).collect()
    }

    pub(super) fn user_called(&self, name: &str) -> Option<&User> {
        let name = name.to_lowercase();
        let mut all = self.people.iter().map(|p| &p.user);
        all.find(|user| user.username.to_lowercase() == name)
    }

    /// `getUserFromParams`.
    pub(super) fn user_of(&self, sent: &Value) -> Result<User, Box<Reply>> {
        let given = |key: &str| sent[key].as_str().filter(|v| !v.trim().is_empty());
        let found = match (given("userId"), given("username").or(given("user"))) {
            (Some(id), _) => {
                let mut all = self.people.iter().map(|p| &p.user);
                all.find(|user| user.id == id)
            }
            (_, Some(name)) => self.user_called(name),
            _ => {
                let text = "The required \"userId\" or \"username\" param was not provided";
                return Err(refused("error-user-param-not-provided", text).into());
            }
        };
        let text =
            "The required \"userId\" or \"username\" param provided does not match any users";
        let found = found.cloned();
        found.ok_or_else(|| refused("error-invalid-user", text).into())
    }

    /// The channel or group that `sent` names, as `findChannelByIdOrName` and
    /// `findPrivateGroupByIdOrName` give it.
    pub(super) fn room_of(&self, sent: &Value, group: bool) -> Result<usize, Box<Reply>> {
        let row = self.typed_room(sent, group)?;
        let of = &self.rows[row];
        if group && !readable(of) {
            return Err(no_room(true));
        }
        if of.room["archived"] == true {
            let what = if group { "private group" } else { "channel" };
            let name = of.room["name"].as_str().unwrap_or_default();
            let text = format!("The {what}, {name}, is archived");
            return Err(refused("error-room-archived", &text).into());
        }
        Ok(row)
    }

    pub(super) fn typed_room(&self, sent: &Value, group: bool) -> Result<usize, Box<Reply>> {
        let kind = if group { "p" } else { "c" };
        let found = self
            .rows
            .iter()
            .position(|row| sent["roomId"] == row.rid() && row.room["t"] == kind);
        if found.is_none() && group && sent["roomId"].is_null() {
            let text = "The parameter \"roomId\" or \"roomName\" is required";
            return Err(refused("error-room-param-not-provided", text).into());
        }
        found.ok_or_else(|| no_room(group))
    }

    /// The roles of somebody in the room, null for one who never had any;
    /// `None`: not in it.
    pub(super) fn roles(&self, row: usize, uid: &str) -> Option<Value> {
        let row = &self.rows[row];
        if self.people[0].user.id == uid {
            return row.sub.as_ref().map(|sub| sub["roles"].clone());
        }
        let member = row.others.iter().find(|m| m.user.id == uid)?;
        Some(member.roles.clone())
    }

    /// How many owners the room has.
    pub(super) fn owners(&self, row: usize) -> usize {
        let all = self.users();
        let of = all.iter().filter_map(|user| self.roles(row, &user.id));
        of.filter(|roles| rank(roles) == 0).count()
    }

    /// The other one of the two of a direct message.
    fn partner(&self, uids: &Value) -> Value {
        let mut all = uids.as_array().into_iter().flatten();
        let me = &self.people[0].user.id;
        all.find(|id| **id != **me).cloned().unwrap_or_default()
    }

    /// `rid`, or one made of it where a room has that.
    pub(super) fn free_rid(&mut self, rid: &str) -> String {
        let mut free = rid.to_owned();
        while self.room(&free).is_some() {
            free = format!("{rid}-{}", self.next());
        }
        free
    }

    /// Changes fields of the room.
    pub(super) fn touch_room(&mut self, row: usize, change: &Value) {
        let now = iso(self.now());
        let room = &mut self.rows[row].room;
        merge(room, change);
        room["_updatedAt"] = json!(now);
    }

    /// A line of the user's about `who` in the room.
    pub(super) fn line(&mut self, row: usize, t: &str, who: &User, more: &Value) -> News {
        let me = self.people[0].user.clone();
        self.line_by(row, &me, (t, &who.username), more)
    }

    /// A line of `by`, of a type and with its text: counted, but no last
    /// message (`saveSystemMessage`).
    pub(super) fn line_by(
        &mut self,
        row: usize,
        by: &User,
        (t, text): (&str, &str),
        more: &Value,
    ) -> News {
        let now = iso(self.now());
        let (n, rid) = (self.next(), self.rows[row].rid().to_owned());
        let id = format!("{rid}-m{n}");
        let mut m = message(&id, &rid, by, &now, &What::System(t, text));
        merge(&mut m, more);
        self.rows[row].messages.push(m);
        let msgs = self.rows[row].room["msgs"].as_u64().unwrap_or(0) + 1;
        self.touch_room(row, &json!({"msgs": msgs}));
        News::Message(json!(id))
    }
}

pub(super) fn no_room(group: bool) -> Box<Reply> {
    let what = if group { "group" } else { "channel" };
    let text =
        format!("The required \"roomId\" or \"roomName\" param provided does not match any {what}");
    refused("error-room-not-found", &text).into()
}

/// The reads.
impl State {
    fn users_info(&self, r: &Request) -> Reply {
        let asked = ["userId", "username"].map(|name| r.query_param(name));
        if asked.iter().all(Option::is_none) {
            return *invalid("must have required property 'userId'");
        }
        let mut asked = asked.into_iter().flatten().filter(|v| !v.is_empty());
        let Some(who) = asked.next() else {
            return failure(400, "Invalid search query.");
        };
        // By either, whichever was asked for.
        let mut all = self.people.iter().enumerate();
        let found = all.find(|(_, p)| !p.missing && (p.user.id == who || p.user.username == who));
        let Some((i, p)) = found else {
            return failure(400, "User not found.");
        };
        let mut user = p.user.json();
        let about = p.user.about();
        merge(
            &mut user,
            &json!({"type": "user", "active": p.active, "status": p.status.name(),
                    "statusText": about.status, "canViewAllInfo": i == 0}),
        );
        if !about.bio.is_empty() {
            user["bio"] = json!(about.bio);
        }
        if let Some(offset) = about.offset {
            user["utcOffset"] = json!(offset);
        }
        if let Some(etag) = &p.etag {
            user["avatarETag"] = json!(etag);
        }
        if i == 0 {
            for key in [
                "statusText",
                "statusSource",
                "statusExpiresAt",
                "utcOffset",
                "bio",
                "nickname",
                "emails",
                "roles",
                "services",
            ] {
                if let Some(v) = self.record.get(key) {
                    user[key] = v.clone();
                }
            }
        }
        Reply::json(200, json!({"user": user, "success": true}))
    }

    /// Who has a role in the room, by their user names.
    fn room_roles(&self, r: &Request, group: bool) -> Reply {
        let row = match self.room_of(&sent(r), group) {
            Ok(row) => row,
            Err(refusal) => return *refusal,
        };
        let mut all = self.users();
        all.sort_by(|a, b| a.username.cmp(&b.username));
        let of = |user: User| {
            let roles = self.roles(row, &user.id)?;
            let some = roles.as_array().is_some_and(|all| !all.is_empty());
            some.then(|| {
                json!({"_id": self.sub_id(row, &user), "rid": self.rows[row].rid(),
                       "u": user.json(), "roles": roles})
            })
        };
        let roles: Vec<_> = all.into_iter().filter_map(of).collect();
        Reply::json(200, json!({"roles": roles, "success": true}))
    }

    fn sub_id(&self, row: usize, user: &User) -> String {
        let rid = self.rows[row].rid();
        if user.id == self.people[0].user.id {
            format!("{rid}-sub")
        } else {
            format!("{rid}-{}-sub", user.username)
        }
    }

    /// By rank, then those who are not offline, then by name.
    fn room_members(&self, r: &Request) -> Reply {
        let Some(rid) = param(r, "roomId") else {
            return *invalid("must have required property 'roomId'");
        };
        let Some(row) = self.rows.iter().position(|row| row.rid() == rid) else {
            return *no_room(false);
        };
        if !readable(&self.rows[row]) {
            let text = "The required \"roomId\" or \"roomName\" param provided does not match \
                        any room";
            return failure(404, text);
        }
        if self.rows[row].room["t"] == "d" {
            return failure(400, "error-room-type-not-supported");
        }
        let mut all = self.members_of(row, r);
        all.sort_by_key(|(p, roles)| {
            let status = match p.status {
                Status::Offline => "",
                status => status.name(),
            };
            let name = p.user.name.clone();
            (rank(roles), std::cmp::Reverse(status), name)
        });
        let of = |(p, roles): (&Person, Value)| {
            let ts = &self.rows[row].room["ts"];
            let mut member = p.user.json();
            let mut sub = json!({"_id": self.sub_id(row, &p.user), "ts": ts});
            merge(
                &mut member,
                &json!({"status": p.status.name(), "_updatedAt": ts}),
            );
            if let Some(etag) = &p.etag {
                member["avatarETag"] = json!(etag);
            }
            if !roles.is_null() {
                sub["roles"] = roles.clone();
                member["roles"] = roles;
            }
            member["subscription"] = sub;
            member
        };
        members_page(r, all.into_iter().map(of).collect())
    }

    /// By their user names.
    fn direct_members(&self, r: &Request) -> Reply {
        let row = match self.direct_of(&sent(r)) {
            Ok(row) => row,
            Err(refusal) => return *refusal,
        };
        if !readable(&self.rows[row]) {
            return failure(403, "unauthorized");
        }
        let mut all = self.members_of(row, r);
        all.sort_by(|(a, _), (b, _)| a.user.username.cmp(&b.user.username));
        let of = |(p, _): (&Person, Value)| {
            let about = p.user.about();
            let mut member = p.user.json();
            let sub = json!({"_id": self.sub_id(row, &p.user), "ts": self.rows[row].room["ts"]});
            merge(
                &mut member,
                &json!({"status": p.status.name(), "statusText": self.status_text(p),
                        "subscription": sub}),
            );
            if let Some(offset) = about.offset {
                member["utcOffset"] = json!(offset);
            }
            member
        };
        members_page(r, all.into_iter().map(of).collect())
    }

    /// Those in the room that the `filter` and the `status[]` of `r` leave,
    /// without whose account is off; the room counts them all the same.
    fn members_of(&self, row: usize, r: &Request) -> Vec<(&Person, Value)> {
        let text = param(r, "filter").unwrap_or_default().to_lowercase();
        let query = form_urlencoded::parse(r.query.as_bytes());
        let status = query.filter(|(k, _)| k == "status" || k == "status[]");
        let status: Vec<_> = status.map(|(_, v)| v.into_owned()).collect();
        let found = |p: &Person| {
            // `Accounts_SearchFields`, without the nickname nobody has.
            let fields = [&*p.user.username, &*p.user.name, p.user.about().bio];
            let mut fields = fields.into_iter();
            p.active
                && fields.any(|field| field.to_lowercase().contains(&text))
                && (status.is_empty() || status.iter().any(|s| s == p.status.name()))
        };
        let all = self.people.iter().filter(|p| found(p));
        all.filter_map(|p| Some((p, self.roles(row, &p.user.id)?)))
            .collect()
    }
}

fn members_page(r: &Request, all: Vec<Value>) -> Reply {
    let (offset, count) = match page_of(r) {
        Ok(page) => page,
        Err(refusal) => return *refusal,
    };
    let total = all.len();
    let page: Vec<_> = all.into_iter().skip(offset).take(count).collect();
    Reply::json(
        200,
        json!({"count": page.len(), "offset": offset, "total": total, "members": page,
               "success": true}),
    )
}

/// The writes, each with the server's checks in the server's order.
impl State {
    /// `channels.addOwner` and its eleven like.
    fn give_role(
        &mut self,
        sent: &Value,
        group: bool,
        (role, name): (&str, &str),
        on: bool,
    ) -> Outcome {
        let verb = if on { "add" } else { "remove" };
        let method = format!("{verb}Room{name}");
        let row = self.room_of(sent, group)?;
        let user = self.user_of(sent)?;
        if !self.may(&format!("set-{role}"), row) {
            return Err(says(NOT_ALLOWED, &method));
        }
        let Some(roles) = self.roles(row, &user.id) else {
            let why = if on || role == "leader" {
                NOT_IN_ROOM
            } else {
                INVALID_ROOM
            };
            return Err(says(why, &method));
        };
        let has = roles.as_array().map(|all| all.contains(&json!(role)));
        let a = if role == "owner" { "an" } else { "a" };
        if on && has == Some(true) {
            let kind = format!("error-user-already-{role}");
            let text = format!("User is already {a} {role}");
            return Err(says((&kind, &text), &method));
        }
        // One who never had a role is asked about for an owner only.
        if !on && (has == Some(false) || (has.is_none() && role == "owner")) {
            let kind = format!("error-user-not-{role}");
            let text = format!("User is not {a} {role}");
            return Err(says((&kind, &text), &method));
        }
        if !on && role == "owner" && self.owners(row) == 1 {
            let text = "This is the last owner. Please set a new owner before removing this one.";
            return Err(says(("error-remove-last-owner", text), &method));
        }

        let mut news = vec![];
        let new = set(&roles, role, on);
        let me = self.people[0].user.clone();
        if user.id == me.id {
            if new != roles {
                self.update_sub(row, &json!({"roles": new}));
                news.push(News::Subscription);
            }
        } else {
            let mut others = self.rows[row].others.iter_mut();
            if let Some(member) = others.find(|m| m.user.id == user.id) {
                member.roles = new;
            }
        }
        let t = format!("subscription-role-{verb}{}", if on { "ed" } else { "d" });
        news.push(self.line(row, &t, &user, &json!({"role": role})));
        news.push(News::Room);
        if self.is_on("UI_DisplayRoles") {
            // As the server has it: the name of who made a moderator, none for
            // a new leader.
            let mut u = user.json();
            match (role, on) {
                ("moderator", true) => u["name"] = json!(me.name),
                ("leader", true) => {
                    u.as_object_mut().map(|u| u.remove("name"));
                }
                _ => {}
            }
            let kind = if on { "added" } else { "removed" };
            let rid = self.rows[row].rid();
            news.push(News::Role(
                json!({"type": kind, "_id": role, "u": u, "scope": rid}),
            ));
        }
        let rid = self.rows[row].rid();
        done(json!({}), rid, news)
    }

    /// Tomás gives the user a role in the room, or takes it.
    pub(super) fn role_by_another(
        &mut self,
        row: usize,
        role: &str,
        on: bool,
    ) -> Result<Vec<News>, Refused> {
        if !ROLES.iter().any(|(name, _)| *name == role) {
            return Err("role must be owner, moderator or leader");
        }
        let me = self.people[0].user.clone();
        let roles = self.roles(row, &me.id).unwrap_or_default();
        let new = if roles.is_null() && on {
            json!([role])
        } else {
            set(&roles, role, on)
        };
        if new == roles {
            return Err("the user has this role already, or never had it");
        }
        if !on && role == "owner" && self.owners(row) == 1 {
            return Err("the user is the room's last owner");
        }
        self.update_sub(row, &json!({"roles": new}));
        let (t, kind) = if on {
            ("subscription-role-added", "added")
        } else {
            ("subscription-role-removed", "removed")
        };
        let of = (t, &*me.username);
        let line = self.line_by(row, &TOMAS, of, &json!({"role": role}));
        let mut news = vec![News::Subscription, line, News::Room];
        if self.is_on("UI_DisplayRoles") {
            let rid = self.rows[row].rid();
            let change = json!({"type": kind, "_id": role, "u": me.json(), "scope": rid});
            news.push(News::Role(change));
        }
        Ok(news)
    }

    fn mute(&mut self, sent: &Value, on: bool) -> Outcome {
        let method = if on {
            "muteUserInRoom"
        } else {
            "unmuteUserInRoom"
        };
        let rid = asked(sent, "roomId")?;
        let user = self.user_of(sent)?;
        let row = self.rows.iter().position(|row| row.rid() == rid);
        // A role in an unknown room gives no permission.
        let may = match row {
            Some(row) => self.may("mute-user", row),
            None => self.may_as("mute-user", &self.record),
        };
        if !may {
            return Err(says(NOT_ALLOWED, method));
        }
        let Some(row) = row else {
            return Err(says(INVALID_ROOM, method));
        };
        let room = &self.rows[row].room;
        if room["t"] == "d" {
            let text = "d is not a valid room type";
            let details = json!({"method": method, "type": "d"});
            return Err(thrown("error-invalid-room-type", text, details).into());
        }
        if self.roles(row, &user.id).is_none() {
            return Err(says(NOT_IN_ROOM, method));
        }
        let room = &self.rows[row].room;
        let name = &*user.username;
        // In a read-only room only who is in `unmuted` may write, and a mute
        // takes them out of it.
        let ro = room["ro"] == true;
        let mut change = json!({});
        if !(on && ro) {
            change["muted"] = set(&room["muted"], name, on);
        }
        if on || ro {
            change["unmuted"] = set(&room["unmuted"], name, !on);
        }
        if let Some(change) = change.as_object_mut() {
            change.retain(|_, all| !all.is_null());
        }
        self.touch_room(row, &change);
        let t = if on { "user-muted" } else { "user-unmuted" };
        let line = self.line(row, t, &user, &json!({}));
        done(json!({}), rid, vec![line, News::Room])
    }

    fn kick(&mut self, sent: &Value, group: bool) -> Outcome {
        const METHOD: &str = "removeUserFromRoom";
        let row = if group {
            self.typed_room(sent, true)?
        } else {
            self.room_of(sent, false)?
        };
        let user = self.user_of(sent)?;
        if !self.may("remove-user", row) {
            return Err(says(NOT_ALLOWED, METHOD));
        }
        if !readable(&self.rows[row]) {
            return Err(no_room(true));
        }
        let Some(roles) = self.roles(row, &user.id) else {
            return Err(says(NOT_IN_ROOM, METHOD));
        };
        if rank(&roles) == 0 && self.owners(row) == 1 {
            let text = "You are the last owner. Please set new owner before leaving the room.";
            return Err(says(("error-you-are-last-owner", text), METHOD));
        }
        let news = self.drop_member(row, &user, "ru")?;
        let Row { room, .. } = &self.rows[row];
        let answer = if group {
            json!({})
        } else {
            json!({"channel": room})
        };
        done(answer, self.rows[row].rid(), news)
    }

    fn remove_from_team(&mut self, sent: &Value) -> Outcome {
        let (team, uid) = (asked(sent, "teamId")?, asked(sent, "userId")?);
        let main = |row: &Row| row.room["teamId"] == team && row.room["teamMain"] == true;
        let Some(row) = self.rows.iter().position(main) else {
            return Err(failure(400, "team-does-not-exist").into());
        };
        if !self.may("edit-team-member", row) {
            return Err(failure(403, "unauthorized").into());
        }
        let Some(user) = self.users().into_iter().find(|user| user.id == uid) else {
            return Err(failure(400, "invalid-user").into());
        };
        let Some(roles) = self.roles(row, uid) else {
            return Err(failure(400, "member-does-not-exist").into());
        };
        if rank(&roles) == 0 && self.owners(row) == 1 {
            return Err(failure(400, "last-owner-can-not-be-removed").into());
        }
        let news = self.drop_member(row, &user, "removed-user-from-team")?;
        done(json!({}), self.rows[row].rid(), news)
    }

    /// Somebody else is in the room no more; the line says so.
    fn drop_member(&mut self, row: usize, user: &User, t: &str) -> Result<Vec<News>, Box<Reply>> {
        if user.id == self.people[0].user.id {
            let error = "in this mock the user cannot remove themselves";
            return Err(failure(400, error).into());
        }
        let r = &mut self.rows[row];
        r.others.retain(|m| m.user.id != user.id);
        let count = r.room["usersCount"].as_u64().unwrap_or(1);
        self.touch_room(row, &json!({"usersCount": count.saturating_sub(1)}));
        Ok(vec![self.line(row, t, user, &json!({})), News::Room])
    }

    fn ignore(&mut self, sent: &Value) -> Outcome {
        let (rid, uid) = (some(sent, "rid")?, some(sent, "userId")?);
        some(sent, "ignore")?;
        let missing = |text: &str, kind: &str| {
            let text = format!("The required \"{text}\" param is missing.");
            Err(refused(kind, &text).into())
        };
        if rid.trim().is_empty() {
            return missing("rid", "error-room-id-param-not-provided");
        }
        if uid.trim().is_empty() {
            return missing("userId", "error-user-id-param-not-provided");
        }
        let row = self.rows.iter().position(|row| row.rid() == rid);
        let row = row.filter(|row| self.rows[*row].sub.is_some());
        let Some(row) = row.filter(|row| self.roles(*row, uid).is_some()) else {
            let why = ("error-invalid-subscription", "Invalid subscription");
            return Err(says(why, "ignoreUser"));
        };
        let all = self.rows[row].sub.as_ref().map(|sub| &sub["ignored"]);
        let all = all.cloned().unwrap_or_default();
        let new = set(&all, uid, ignores(sent));
        let mut news = vec![];
        if new != all {
            self.update_sub(row, &json!({"ignored": new}));
            news.push(News::Subscription);
        }
        done(json!({}), rid, news)
    }

    /// The direct message that is there, shown again, or a new one.
    fn create_direct(&mut self, sent: &Value) -> Outcome {
        const METHOD: &str = "createDirectMessage";
        let names = match (sent["username"].as_str(), sent["usernames"].as_str()) {
            (Some(name), None) => vec![name],
            (None, Some(names)) => names.split(',').map(str::trim).collect(),
            _ => return Err(invalid("must match exactly one schema in oneOf")),
        };
        // For others only an admin or a bot makes one.
        let for_others = sent["excludeSelf"] == true;
        if for_others || !self.may_as("create-d", &self.record) {
            return Err(says(NOT_ALLOWED, METHOD));
        }
        // A name that nobody has is left out without a word.
        let me = self.people[0].user.clone();
        let mut all = self.users();
        all.retain(|user| user.id == me.id || names.contains(&&*user.username));
        all.sort_by_key(|user| user.shown().to_lowercase());
        let mut uids: Vec<_> = all.iter().map(|user| json!(user.id)).collect();
        uids.sort_by(|a, b| a.as_str().cmp(&b.as_str()));
        let of = |row: &Row| {
            let there = row.room["uids"].as_array();
            row.room["t"] == "d"
                && there.is_some_and(|there| {
                    there.len() == uids.len() && uids.iter().all(|uid| there.contains(uid))
                })
        };
        let there = self.rows.iter().position(of);
        let (row, news) = if let Some(row) = there {
            let open = self.rows[row].sub.as_ref().map(|sub| &sub["open"]) == Some(&json!(true));
            let mut news = vec![News::Room];
            if !open {
                self.update_sub(row, &json!({"open": true}));
                news.push(News::Subscription);
            }
            (row, news)
        } else {
            let now = iso(self.now());
            let mut others = all.clone();
            others.retain(|user| user.id != me.id);
            if others.is_empty() {
                others.push(me.clone());
            }
            let names: Vec<_> = all.iter().map(|user| &user.username).collect();
            let made = json!({"ts": now, "_updatedAt": now});
            let of_room = json!({"uids": uids, "usernames": names, "usersCount": all.len()});
            let u = json!({"_id": me.id, "username": me.username});
            let mut row = Row::direct(&others)
                .room(&made)
                .room(&of_room)
                .sub(&made)
                .sub(&json!({"u": u}));
            let off = |p: &Person| !p.active && uids.contains(&json!(p.user.id));
            if uids.len() == 2 && self.people.iter().any(off) {
                row = row.room(&json!({"ro": true, "reactWhenReadOnly": false}));
            }
            let rid = self.free_rid(row.rid());
            row = row
                .room(&json!({"_id": rid}))
                .sub(&json!({"_id": format!("{rid}-sub"), "rid": rid}));
            row.fill(&self.users());
            self.rows.push(row);
            (self.rows.len() - 1, vec![News::Made])
        };
        let room = &self.rows[row].room;
        let room = json!({"_id": room["_id"], "rid": room["_id"], "t": "d",
                          "usernames": room["usernames"]});
        done(json!({"room": room}), self.rows[row].rid(), news)
    }

    /// The direct message that `sent` names.
    fn direct_of(&self, sent: &Value) -> Result<usize, Box<Reply>> {
        let rid = some(sent, "roomId")?;
        let row = self.rows.iter().position(|row| row.rid() == rid);
        let row = row.filter(|row| self.rows[*row].room["t"] == "d");
        // A `Meteor.Error` without a text.
        let refusal = json!({"success": false, "error": "[invalid-channel]",
                             "errorType": "invalid-channel"});
        row.ok_or_else(|| Reply::json(400, refusal).into())
    }

    fn block_partner(&mut self, sent: &Value) -> Outcome {
        some(sent, "roomId")?;
        let Some(on) = sent["block"].as_bool() else {
            return Err(invalid("must have required property 'block'"));
        };
        let row = self.direct_of(sent)?;
        let partner = self.partner(&self.rows[row].room["uids"]);
        if partner.is_null() {
            return Err(says(INVALID_ROOM, "im.blockUser"));
        }
        let rid = self.rows[row].rid().to_owned();
        let news = self.set_blocked(&rid, &partner, on);
        let method = if on { "blockUser" } else { "unblockUser" };
        let news = news.ok_or_else(|| says(INVALID_ROOM, method))?;
        done(json!({}), &rid, news)
    }

    /// The methods `blockUser` and `unblockUser`, over `method.call`.
    fn block_method(&mut self, sent: &Value, on: bool) -> Outcome {
        let rid = sent["rid"].as_str().unwrap_or_default();
        let Some(news) = self.set_blocked(rid, &sent["blocked"], on) else {
            let (kind, text) = INVALID_ROOM;
            let method = if on { "blockUser" } else { "unblockUser" };
            let error = json!({"isClientSafe": true, "error": kind, "reason": text,
                               "details": {"method": method},
                               "message": format!("{text} [{kind}]"),
                               "errorType": "Meteor.Error"});
            return Err(Reply::method_error(error).into());
        };
        // As [`Reply::method_result`].
        let frame = json!({"msg": "result", "id": "1", "result": true});
        done(json!({"message": frame.to_string()}), rid, news)
    }

    /// `None`: not a room of these two.
    fn set_blocked(&mut self, rid: &str, partner: &Value, on: bool) -> Option<Vec<News>> {
        let row = self.rows.iter().position(|row| row.rid() == rid)?;
        let uids = self.rows[row].room["uids"].as_array();
        if on && uids.is_none_or(|uids| uids.len() > 2) {
            return None;
        }
        self.roles(row, partner.as_str()?)?;
        let sub = self.rows[row].sub.as_ref()?;
        if (sub["blocker"] == true) == on {
            return Some(vec![]);
        }
        self.update_sub(row, &json!({"blocker": on}));
        if !on && let Some(sub) = self.rows[row].sub.as_mut() {
            sub.as_object_mut().map(|sub| sub.remove("blocker"));
        }
        Some(vec![News::Subscription])
    }

    fn hide(&mut self, sent: &Value) -> Outcome {
        let rid = some(sent, "roomId")?;
        let row = self.rows.iter().position(|row| row.rid() == rid);
        let Some(row) = row.filter(|row| readable(&self.rows[*row])) else {
            return Err(failure(401, "unauthorized").into());
        };
        let sub = self.rows[row].sub.as_ref();
        if sub.is_none_or(|sub| sub["open"] != true) {
            return Err(failure(400, "error-room-already-hidden").into());
        }
        self.update_sub(row, &json!({"open": false, "alert": false}));
        done(json!({}), rid, vec![News::Subscription])
    }

    fn show(&mut self, sent: &Value) -> Outcome {
        let rid = some(sent, "roomId")?;
        let row = self.rows.iter().position(|row| row.rid() == rid);
        let hidden = |row: &usize| {
            let sub = self.rows[*row].sub.as_ref();
            sub.is_some_and(|sub| sub["open"] != true)
        };
        let mut news = vec![];
        if let Some(row) = row.filter(hidden) {
            self.update_sub(row, &json!({"open": true}));
            news.push(News::Subscription);
        }
        done(json!({}), rid, news)
    }

    fn report_message(&self, sent: &Value) -> Result<(), Box<Reply>> {
        let (id, words) = (asked(sent, "messageId")?, asked(sent, "description")?);
        if words.trim().is_empty() {
            return Err(failure(400, "error-invalid-description").into());
        }
        let found = self.find(id).filter(|(row, _)| readable(row));
        let missing = || failure(400, "error-invalid-message_id").into();
        found.map(|_| ()).ok_or_else(missing)
    }

    fn report_user(&self, sent: &Value) -> Result<(), Box<Reply>> {
        let (id, _) = (asked(sent, "userId")?, some(sent, "description")?);
        let known = self.people.iter().any(|p| p.user.id == id);
        let missing = || failure(400, "Invalid user id provided.").into();
        known.then_some(()).ok_or_else(missing)
    }
}
