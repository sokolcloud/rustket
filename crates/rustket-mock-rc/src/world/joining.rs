//! Rooms joined and made as Rocket.Chat 8.9.1 does it: `rooms.join`
//! (`api/v1/rooms.ts`, `services/room/service.ts`,
//! `lib/rooms/addUserToRoom.ts`), `channels.create` and `groups.create`
//! (`api/v1/channels.ts`, `api/v1/groups.ts`, `lib/rooms/createRoom.ts`,
//! `lib/utils/lib/getValidRoomName.ts`), and the lists of what came in. A
//! direct message is made in `people`.
//!
//! A room that was made has no line that says so, and its members are not told
//! of in it: the server writes none. `UTF8_Channel_Names_Validation` is the
//! default.
//!
//! Left out: several complaints of a schema, of which the mock has the last
//! alone; a number for a text, which the server takes; rooms of a team, `teams`, `excludeSelf` and rooms of other
//! servers, which the facade does not ask for; `rooms.createDiscussion`.

use super::changes::{News, Noted, Outcome, unfit};
use super::messages::{refused, thrown};
use super::people::{NOT_ALLOWED, done, no_room, says};
use super::sending::{came, whole};
use super::*;
use crate::answers::failure;

/// `Accounts_SystemBlockedUsernameList`, which rooms obey too.
const BLOCKED: [&str; 4] = ["admin", "administrator", "system", "user"];

/// What a new room may be asked to be.
const EXTRA: [&str; 3] = ["topic", "broadcast", "encrypted"];

fn escaped(text: &str) -> String {
    let text = text.replace('&', "&amp;").replace('<', "&lt;");
    let text = text.replace('>', "&gt;").replace('"', "&quot;");
    text.replace('\'', "&#39;")
}

/// Why a room cannot have the `name`.
fn bad_name(kind: &str, text: &str, name: &str) -> Box<Reply> {
    let of = "RocketChat.getValidRoomName";
    thrown(kind, text, json!({"function": of, "channel_name": name})).into()
}

fn taken(name: &str, archived: bool) -> Box<Reply> {
    if archived {
        let text = format!("There's an archived channel with name {name}");
        return bad_name("error-archived-duplicate-name", &text, name);
    }
    let text = format!("A channel with name '{name}' exists");
    bad_name("error-duplicate-channel-name", &text, name)
}

fn invalid(what: &str) -> Box<Reply> {
    unfit("invalid-params", what)
}

/// The names in `members`; `None`: not a list of names.
fn names(sent: &Value) -> Option<Vec<&str>> {
    match &sent["members"] {
        Value::Null => Some(vec![]),
        all => all.as_array()?.iter().map(Value::as_str).collect(),
    }
}

impl World {
    pub(super) fn route_joining(&self, mock: &MockRc) {
        let world = self.clone();
        mock.route_fn("POST", "/api/v1/rooms.join", move |r| {
            let noted: fn(&mut State) -> &mut Noted = |state| &mut state.joins;
            world.change(r, noted, |state| state.join(&r.json()))
        });
        for (name, group) in [("channels.create", false), ("groups.create", true)] {
            let world = self.clone();
            mock.route_fn("POST", &format!("/api/v1/{name}"), move |r| {
                let noted: fn(&mut State) -> &mut Noted = |state| &mut state.made_rooms;
                world.change(r, noted, |state| state.make(&r.json(), group))
            });
        }
    }

    /// `GET /__mock/joins`: every `rooms.join` that came in, in order.
    pub fn joins(&self) -> Value {
        let state = self.lock();
        let all = state.joins.iter().map(|(_, entry)| entry);
        json!({"joins": all.collect::<Vec<_>>()})
    }

    /// `GET /__mock/made`: every `channels.create` and `groups.create` that
    /// came in, in order.
    pub fn made_rooms(&self) -> Value {
        let state = self.lock();
        let all = state.made_rooms.iter().map(|(_, entry)| entry);
        json!({"made": all.collect::<Vec<_>>()})
    }

    /// Notes a `rooms.join` before anything answers it, never its code. One
    /// whose body did not come whole is left out.
    pub fn join_came(&self, r: &Request) {
        if !whole(r) {
            return;
        }
        let sent = r.json();
        let mut state = self.lock();
        let row = state.named_room(&sent).map(|row| &state.rows[row]);
        let asks = row.and_then(|row| row.code);
        let code = match (sent["joinCode"].as_str().filter(|c| !c.is_empty()), asks) {
            (None, _) => json!("none"),
            (Some(code), Some(right)) if code == right => json!("right"),
            (Some(_), Some(_)) => json!("wrong"),
            (Some(_), None) => Value::Null,
        };
        let rid = row.map_or(sent["roomId"].clone(), |row| json!(row.rid()));
        let entry = json!({"rid": rid, "code": code, "done": false,
                           "atMs": came(r).timestamp_millis()});
        state.joins.push((r.at, entry));
    }

    /// The same for a `channels.create` or `groups.create`, never its topic.
    pub fn new_room_came(&self, r: &Request) {
        if !whole(r) {
            return;
        }
        let sent = r.json();
        let what = if r.path.ends_with("/groups.create") {
            "group"
        } else {
            "channel"
        };
        let extra = &sent["extraData"];
        let topic = extra["topic"].as_str().unwrap_or_default();
        let entry = json!({"what": what, "rid": null, "name": sent["name"],
                           "members": names(&sent).unwrap_or_default(),
                           "readOnly": sent["readOnly"] == true,
                           "encrypted": extra["encrypted"] == true,
                           "topicLength": topic.chars().count(), "done": false,
                           "atMs": came(r).timestamp_millis()});
        self.lock().made_rooms.push((r.at, entry));
    }
}

/// The writes, each with the server's checks in the server's order.
impl State {
    /// The room that `roomId` or `roomName` names.
    fn named_room(&self, sent: &Value) -> Option<usize> {
        let (key, value) = match &sent["roomId"] {
            Value::Null => ("name", &sent["roomName"]),
            rid => ("_id", rid),
        };
        let mut all = self.rows.iter();
        all.position(|row| value.is_string() && row.room[key] == *value)
    }

    fn join(&mut self, sent: &Value) -> Outcome {
        const METHOD: &str = "joinRoom";
        let by = |key: &str| sent[key].as_str().is_some_and(|v| !v.is_empty());
        let mut keys = sent.as_object().into_iter().flatten().map(|(key, _)| key);
        let known = keys.all(|key| matches!(&**key, "roomId" | "roomName" | "joinCode"));
        let one = sent.get("roomId").is_some() != sent.get("roomName").is_some();
        let code = &sent["joinCode"];
        let code_fits = code.is_null() || code.is_string();
        if !known || !one || !(by("roomId") || by("roomName")) || !code_fits {
            return Err(invalid("must match exactly one schema in oneOf"));
        }
        let row = self.named_room(sent).ok_or_else(|| no_room(false))?;
        let Row { room, sub, .. } = &self.rows[row];
        if room["archived"] == true {
            let name = room["name"].as_str().unwrap_or_default();
            let text = format!("The channel, {name}, is archived");
            return Err(refused("error-room-archived", &text).into());
        }
        let open = room["t"] == "c" && self.may_as("view-c-room", &self.record);
        let seen = sub.is_some() || open;
        if room["t"] == "d" || !seen {
            return Err(says(NOT_ALLOWED, METHOD));
        }
        // Somebody who is in the room is asked for the code too.
        let skips = self.may_as("join-without-join-code", &self.record);
        if room["joinCodeRequired"] == true && !skips {
            let Some(code) = code.as_str().filter(|code| !code.is_empty()) else {
                return Err(says(("error-code-required", "Code required"), METHOD));
            };
            if self.rows[row].code != Some(code) {
                return Err(says(("error-code-invalid", "Invalid code"), METHOD));
            }
        }
        let rid = self.rows[row].rid().to_owned();
        if sub.is_some() {
            return done(json!({"room": room}), &rid, vec![]);
        }

        let line = if room["prid"].is_string() {
            "ut"
        } else if room["teamMain"] == true {
            "ujt"
        } else {
            "uj"
        };
        let members = room["usersCount"].as_u64().unwrap_or(0) + 1;
        let now = iso(self.now());
        let me = self.people[0].user.clone();
        // As for somebody who was added: one unread that mentions them.
        let new = json!({"ts": now, "_updatedAt": now, "alert": true, "unread": 1,
                         "userMentions": 1});
        self.rows[row].subscribe(&me, &new);
        // One that left has the id of the old subscription here.
        let id = json!(format!("{rid}-sub"));
        self.gone.retain(|(gone, _)| *gone != id);
        self.touch_room(row, &json!({"usersCount": members}));
        let line = self.line(row, line, &me, &json!({}));
        let room = &self.rows[row].room;
        done(
            json!({"room": room}),
            &rid,
            vec![News::Joined, line, News::Room],
        )
    }

    fn make(&mut self, sent: &Value, group: bool) -> Outcome {
        let Some(name) = sent["name"].as_str() else {
            return Err(invalid("must have required property 'name'"));
        };
        let Some(members) = names(sent) else {
            return Err(invalid("must be array"));
        };
        let extra = &sent["extraData"];
        let outside = |v: &Value, known: &[&str]| {
            let mut keys = v.as_object().into_iter().flatten().map(|(key, _)| key);
            keys.any(|key| !known.contains(&&**key))
        };
        let given = ["name", "members", "readOnly", "customFields", "extraData"];
        if outside(sent, &given) || outside(extra, &EXTRA) {
            let error = "this mock makes no room with other members than name, members, \
                         readOnly, customFields, topic, broadcast and encrypted";
            return Err(failure(400, error).into());
        }
        let flag = |v: &Value| v.is_null() || v.is_boolean();
        if ![&sent["readOnly"], &extra["broadcast"], &extra["encrypted"]]
            .into_iter()
            .all(flag)
        {
            return Err(invalid("must be boolean"));
        }
        if !extra["topic"].is_null() && !extra["topic"].is_string() {
            return Err(invalid("must be string"));
        }
        // The two check in different orders and words.
        if group {
            if name.is_empty() {
                return Err(failure(400, "Body param \"name\" is required").into());
            }
            if !self.may_as("create-p", &self.record) {
                return Err(says(NOT_ALLOWED, "createPrivateGroup"));
            }
        } else {
            if !self.may_as("create-c", &self.record) {
                return Err(failure(403, "unauthorized").into());
            }
            if name.is_empty() {
                return Err(failure(400, "Param \"name\" is required").into());
            }
        }
        if name.trim().is_empty() {
            let details = json!({"function": "RocketChat.createRoom"});
            return Err(thrown("error-invalid-name", "Invalid name", details).into());
        }
        let slug = self.valid_name(name.trim())?;

        let now = iso(self.now());
        let me = self.people[0].user.clone();
        let mut row = Row::new(if group { "p" } else { "c" }, &slug, 0);
        row.room["_id"] = json!(self.free_rid(row.rid()));
        // A broadcast is read-only.
        let ro = sent["readOnly"] == true || extra["broadcast"] == true;
        let made = json!({"fname": name, "u": me.json(), "ts": now, "_updatedAt": now, "ro": ro});
        let mut row = row.room(&made);
        for key in EXTRA {
            if !extra[key].is_null() {
                row.room[key] = extra[key].clone();
            }
        }
        if sent["customFields"].is_object() {
            row.room["customFields"] = sent["customFields"].clone();
        }
        row.subscribe(&me, &json!({"ls": now, "roles": ["owner"]}));
        // A name that nobody has is left out without a word.
        let mut others = self.users();
        others.retain(|user| user.id != me.id && members.contains(&&*user.username));
        let others: Vec<(User, &[&str])> = others.into_iter().map(|u| (u, &[] as _)).collect();
        let row = row.with(&others);
        let key = if group { "group" } else { "channel" };
        let (answer, rid) = (json!({key: row.room}), row.rid().to_owned());
        self.rows.push(row);
        done(answer, &rid, vec![News::Made])
    }

    /// `getValidRoomName`.
    fn valid_name(&mut self, name: &str) -> Result<String, Box<Reply>> {
        let mut slug = self.spelled(name);
        let special = self.special_names;
        let archived = |row: &Row| row.room["archived"] == true;
        let mut all = self.rows.iter();
        if special && let Some(row) = all.find(|row| row.room["fname"] == name) {
            return Err(taken(&slug, archived(row)));
        }
        let valid = !slug.is_empty() && slug.chars().all(plain);
        if !valid || BLOCKED.contains(&&*slug.to_lowercase()) {
            let name = escaped(&slug);
            let text = format!("{name} is not a valid room name.");
            return Err(bad_name("error-invalid-room-name", &text, &name));
        }
        let with = |name: &str| self.rows.iter().find(|row| row.room["name"] == name);
        if let Some(row) = with(&slug) {
            if !special {
                return Err(taken(&slug, archived(row)));
            }
            let mut free = (1..).map(|n| format!("{slug}-{n}"));
            slug = free.find(|name| with(name).is_none()).unwrap_or_default();
        }
        Ok(slug)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// The one scene with special characters in names gives nobody the
    /// permission to make a room, so this is not tested from outside.
    #[test]
    fn a_special_name_becomes_a_plain_one_with_a_number() {
        let world = World::with(vec![], true);
        world.allow(&[("create-c", &["user"])]);
        let make = |name: &str| {
            let made = world.lock().make(&json!({"name": name}), false);
            let room = made.map(|done| done.answer["channel"].clone());
            room.map(|room| [room["name"].clone(), room["fname"].clone()])
        };
        let made = |name: &str| make(name).ok().unwrap();
        assert_eq!(made("Tea, at four"), ["Tea-at-four", "Tea, at four"]);
        assert_eq!(made("Tea at four!"), ["Tea-at-four-1", "Tea at four!"]);
        assert_eq!(made("Tea at four?"), ["Tea-at-four-2", "Tea at four?"]);
        let refusal = make("Tea, at four").err().unwrap();
        assert!(refusal.body.contains("error-duplicate-channel-name"));
    }

    /// Nobody in the scenes has the permission.
    #[test]
    fn a_permission_spares_the_join_code() {
        let gated = Row::channel("gated").asks("x").left();
        let world = World::with(vec![gated], false);
        world.allow(&[("view-c-room", &["user"])]);
        let join = || world.lock().join(&json!({"roomId": "demo-gated"})).err();
        let refusal = join().unwrap();
        assert!(refusal.body.contains("error-code-required"));
        world.allow(&[("join-without-join-code", &["user"])]);
        assert!(join().is_none());
        assert!(world.lock().rows[0].sub.is_some());
    }
}
