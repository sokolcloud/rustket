//! What a room is, and its end, as Rocket.Chat 8.9.1 does it:
//! `rooms.saveRoomSettings` (`meteor-methods/rooms/saveRoomSettings.ts`,
//! `lib/rooms/settings`, `lib/users/checkUsernameAvailability.ts`),
//! `rooms.changeArchivationState` (`meteor-methods/rooms/archiveRoom.ts`,
//! `unarchiveRoom.ts`, `lib/rooms/archiveRoom.ts`, `unarchiveRoom.ts`) and
//! `rooms.delete` (`lib/eraseRoom.ts`, `lib/rooms/deleteRoom.ts`), and the same
//! done by another client (`/__mock/rooms`). `writes` lists them.
//!
//! The server checks every field of a form first and then saves one after the
//! other: a refusal of a name that is taken or of a list of hidden messages
//! comes after what was saved before it, and that stays. It saves them in the
//! order of the body, which is here that of their names, as the app sends them.
//!
//! As on the server a default channel can be made private: only the app keeps
//! it from that.
//!
//! Of each line the sockets hear after the room, and in a discussion its
//! message in the parent is told after that. With a room its discussions go.
//!
//! Left out: `roomAvatar`, which is refused in the mock's own words; ABAC,
//! federation and the apps of a server; that the server tells of the room
//! twice for a line, and as it was at each; that a line of a hidden type does
//! not count at the message of a discussion.

use super::changes::{Kind, News, Outcome, coerced, no, not, unfit};
use super::joining::escaped;
use super::messages::thrown;
use super::people::{INVALID_ROOM, NOT_ALLOWED, done, says};
use super::*;
use crate::answers::failure;

const METHOD: &str = "saveRoomSettings";

/// The fields of the form, in the order of their names.
pub(super) const FIELDS: [&str; 21] = [
    "default",
    "encrypted",
    "favorite",
    "featured",
    "joinCode",
    "reactWhenReadOnly",
    "readOnly",
    "retentionEnabled",
    "retentionExcludePinned",
    "retentionFilesOnly",
    "retentionIgnoreThreads",
    "retentionMaxAge",
    "retentionOverrideGlobal",
    "roomAnnouncement",
    "roomAvatar",
    "roomCustomFields",
    "roomDescription",
    "roomName",
    "roomTopic",
    "roomType",
    "systemMessages",
];

/// The types of lines that a room can hide (`MessageTypesValues`), by the list
/// of `rustket-core`'s `room_admin.rs`.
const HIDEABLE: &str = "uj ujt ul ult ru removed-user-from-team au ui uir added-user-to-team \
    mute_unmute user-banned user-unbanned r ut wm rm subscription-role-added \
    subscription-role-removed room-archived room-unarchived room_changed_privacy \
    room_changed_avatar room_changed_topic room_e2e_enabled room_e2e_disabled \
    room-removed-read-only room-set-read-only room-disallowed-reacting room-allowed-reacting \
    user-added-room-to-team user-converted-to-channel user-converted-to-team \
    user-deleted-room-from-team user-removed-room-from-team room_changed_announcement \
    room_changed_description";

/// What came of a form.
struct Saved {
    rid: String,
    /// The fields that are saved.
    fields: Vec<&'static str>,
    news: Vec<News>,
    /// The refusal that stopped it.
    end: Option<Box<Reply>>,
}

/// The value of a field as the schema makes it, or what the schema says.
fn field(key: &str, value: &Value) -> Result<Value, &'static str> {
    if key != "rid" && value.is_null() {
        return Ok(Value::Null);
    }
    match key {
        "rid" | "roomAvatar" | "roomName" | "roomTopic" | "roomAnnouncement"
        | "roomDescription" | "roomType" | "joinCode" => coerced(value, Kind::Text),
        "systemMessages" => {
            let all = value.as_array().ok_or("must be array")?;
            let all: Result<Vec<_>, _> = all.iter().map(|t| coerced(t, Kind::Text)).collect();
            Ok(json!(all?))
        }
        "roomCustomFields" if value.is_object() => Ok(value.clone()),
        "favorite" if value.is_object() => {
            if value.get("defaultValue").is_none() {
                return Err("must have required property 'defaultValue'");
            }
            if value.get("favorite").is_none() {
                return Err("must have required property 'favorite'");
            }
            let of = |key: &str| coerced(&value[key], Kind::Flag);
            Ok(json!({"defaultValue": of("defaultValue")?, "favorite": of("favorite")?}))
        }
        "roomCustomFields" | "favorite" => Err("must be object"),
        "retentionMaxAge" => coerced(value, Kind::Number),
        _ => coerced(value, Kind::Flag),
    }
}

fn no_action(text: &str, action: &str) -> Box<Reply> {
    not("error-action-not-allowed", text, METHOD, action)
}

/// The field of a room's `retention` that a field of the form sets.
fn retention(key: &str) -> Option<&'static str> {
    Some(match key {
        "retentionEnabled" => "enabled",
        "retentionMaxAge" => "maxAge",
        "retentionExcludePinned" => "excludePinned",
        "retentionFilesOnly" => "filesOnly",
        "retentionIgnoreThreads" => "ignoreThreads",
        "retentionOverrideGlobal" => "overrideGlobal",
        _ => return None,
    })
}

/// The three texts of a room that are saved alike: the field of the room and
/// the type of the line.
fn text_of(key: &str) -> Option<(&'static str, &'static str)> {
    Some(match key {
        "roomTopic" => ("topic", "room_changed_topic"),
        "roomAnnouncement" => ("announcement", "room_changed_announcement"),
        "roomDescription" => ("description", "room_changed_description"),
        _ => return None,
    })
}

impl World {
    pub(super) fn route_settings(&self, mock: &MockRc) {
        let world = self.clone();
        mock.route_fn("POST", "/api/v1/rooms.saveRoomSettings", move |r| {
            let mut state = world.lock();
            let Saved {
                rid,
                fields,
                news,
                end,
            } = match state.save_settings(&r.json()) {
                Ok(saved) => saved,
                Err(refusal) => return *refusal,
            };
            state.saved(r, &fields, end.is_none());
            let reply = match end {
                Some(refusal) => *refusal,
                None => Reply::json(200, json!({"rid": rid, "success": true})),
            };
            world.echoed(&state, reply, move |state| state.tell_news(&rid, &news))
        });
        type Write = fn(&mut State, &Value) -> Outcome;
        let writes: [(&str, Write); 2] = [
            ("rooms.changeArchivationState", State::change_archived),
            ("rooms.delete", State::delete_room),
        ];
        for (name, write) in writes {
            let world = self.clone();
            mock.route_fn("POST", &format!("/api/v1/{name}"), move |r| {
                let noted: fn(&mut State) -> &mut _ = |state| &mut state.writes;
                world.change(r, noted, |state| write(state, &r.json()))
            });
        }
    }
}

impl State {
    /// The user's place in `writes` is done: all of it, or these fields.
    pub(super) fn wrote(&mut self, r: &Request, fields: Option<&[&str]>) {
        let entry = self.writes.iter_mut().find(|(at, _)| *at == r.at);
        if let Some((_, entry)) = entry {
            entry["done"] = json!(true);
            if let Some(fields) = fields {
                entry["value"]["saved"] = json!(fields);
            }
        }
    }

    /// The same of a form, which can stop halfway.
    pub(super) fn saved(&mut self, r: &Request, fields: &[&str], all: bool) {
        self.wrote(r, Some(fields));
        let entry = self.writes.iter_mut().find(|(at, _)| *at == r.at);
        if let Some((_, entry)) = entry {
            entry["done"] = json!(all);
        }
    }

    fn save_settings(&mut self, sent: &Value) -> Result<Saved, Box<Reply>> {
        let misfits = |what: &str| unfit("invalid-params", what);
        let mut all = sent.as_object().cloned().unwrap_or_default();
        if !all.contains_key("rid") {
            return Err(misfits("must have required property 'rid'"));
        }
        let known = |key: &String| key == "rid" || FIELDS.contains(&&**key);
        if !all.keys().all(known) {
            return Err(misfits("must NOT have additional properties"));
        }
        for (key, value) in &mut all {
            *value = field(key, value).map_err(misfits)?;
        }
        let rid = all["rid"].as_str().unwrap_or_default();
        let Some(row) = self.rows.iter().position(|row| row.rid() == rid) else {
            return Err(says(INVALID_ROOM, METHOD));
        };
        let mut form: Vec<(&'static str, &Value)> = FIELDS
            .iter()
            .filter_map(|key| Some((*key, all.get(*key)?)))
            .collect();
        let room = &self.rows[row].room;
        if !self.may("edit-room", row) {
            if room["t"] != "d" || !all.contains_key("encrypted") {
                return Err(no_action("Editing room is not allowed", "Editing_room"));
            }
            form.retain(|(key, _)| *key == "encrypted");
        }
        let asks = |key: &str| form.iter().any(|(of, value)| *of == key && **value == true);
        if room["broadcast"] == true && (asks("readOnly") || asks("reactWhenReadOnly")) {
            let text = "Editing readOnly/reactWhenReadOnly are not allowed for broadcast rooms";
            return Err(no_action(text, "Editing_room"));
        }
        for (key, value) in &form {
            self.check_setting(row, key, value)?;
        }
        let whole =
            |(key, value): &(&str, &Value)| *key == "retentionOverrideGlobal" && **value == false;
        if form.iter().any(whole) {
            let kept = ["retentionEnabled", "retentionOverrideGlobal"];
            form.retain(|(key, _)| retention(key).is_none() || kept.contains(key));
        }

        let (mut fields, mut news, mut end) = (vec![], vec![], None);
        for (key, value) in form {
            match self.save_setting(row, key, value) {
                Ok(more) => news.extend(more),
                Err(refusal) => {
                    end = Some(refusal);
                    break;
                }
            }
            fields.push(key);
        }
        // Each line has told of the room already, as it is by then.
        if end.is_none() && !news.iter().any(|news| matches!(news, News::Room)) {
            self.touch_room(row, &json!({}));
            news.push(News::Room);
        }
        let rid = rid.to_owned();
        Ok(Saved {
            rid,
            fields,
            news,
            end,
        })
    }

    /// The validators.
    fn check_setting(&self, row: usize, key: &str, value: &Value) -> Result<(), Box<Reply>> {
        let room = &self.rows[row].room;
        let direct = room["t"] == "d";
        match key {
            "default" | "featured" if !self.may_as("view-room-administration", &self.record) => {
                let text = "Viewing room administration is not allowed";
                Err(no_action(text, "Viewing_room_administration"))
            }
            "roomType" if *value != room["t"] => self.check_type(row, value),
            "encrypted" if *value != room["encrypted"] => {
                let private = direct || room["t"] == "p";
                if !private || self.mock.setting("E2E_Enable") != Some(json!(true)) {
                    let text = "Only groups or direct channels can enable encryption";
                    return Err(no_action(text, "Change_Room_Encrypted"));
                }
                if !direct && !self.may("toggle-room-e2e-encryption", row) {
                    let text = "You do not have permission to toggle E2E encryption";
                    return Err(no_action(text, "Change_Room_Encrypted"));
                }
                Ok(())
            }
            // What overrides the server's policy is not asked about.
            "retentionOverrideGlobal" => Ok(()),
            "roomAvatar" => Err(failure(400, "this mock keeps no picture of a room").into()),
            key => {
                let same = |of: &str| room["retention"][of] == *value;
                let may = || self.may("edit-room-retention-policy", row);
                if retention(key).is_some_and(|of| !same(of) && !may()) {
                    let text = "Editing room retention policy is not allowed";
                    return Err(no_action(text, "Editing_room"));
                }
                Ok(())
            }
        }
    }

    fn check_type(&self, row: usize, value: &Value) -> Result<(), Box<Reply>> {
        let room = &self.rows[row].room;
        let of_team = room["teamId"].is_string() && room["teamMain"] != true;
        let main = self.team_room(row);
        let may = |permission: &str| match main {
            Some(main) if of_team => self.may(permission, main),
            _ => self.may_as(permission, &self.record),
        };
        let (permission, text) = match (value.as_str(), of_team) {
            (Some("c"), false) => (
                "create-c",
                "Changing a private group to a public channel is not allowed",
            ),
            (Some("p"), false) => (
                "create-p",
                "Changing a public channel to a private room is not allowed",
            ),
            (Some("c"), true) => (
                "create-team-channel",
                "Changing a team's private group to a public channel is not allowed",
            ),
            (Some("p"), true) => (
                "create-team-group",
                "Changing a team's public channel to a private room is not allowed",
            ),
            _ => return Ok(()),
        };
        if may(permission) {
            return Ok(());
        }
        Err(no_action(text, "Change_Room_Type"))
    }

    /// The main room of the team that the room is in.
    fn team_room(&self, row: usize) -> Option<usize> {
        let team = self.rows[row].room["teamId"].as_str()?;
        let mut all = self.rows.iter();
        all.position(|row| row.room["teamId"] == team && row.room["teamMain"] == true)
    }

    /// The savers: one field, and what the sockets hear of it.
    fn save_setting(
        &mut self,
        row: usize,
        key: &str,
        value: &Value,
    ) -> Result<Vec<News>, Box<Reply>> {
        let me = self.people[0].user.clone();
        let text = value.as_str().unwrap_or_default();
        if key == "roomName" {
            return self.set_name(row, text, &me);
        }
        if let Some((field, t)) = text_of(key) {
            return Ok(self.set_text(row, &me, (field, t), text));
        }
        let Row { room, sub, .. } = &self.rows[row];
        let on = *value == true;
        Ok(match key {
            "roomType" => {
                if *value == room["t"] {
                    return Ok(vec![]);
                }
                if text != "c" && text != "p" {
                    let kind = "error-invalid-room-type";
                    let details = json!({"function": "RocketChat.saveRoomType", "type": value});
                    return Err(thrown(kind, kind, details).into());
                }
                if room["t"] == "d" {
                    let details = json!({"function": "RocketChat.saveRoomType"});
                    let text = "Can't change type of direct rooms";
                    return Err(thrown("error-direct-room", text, details).into());
                }
                self.set_type(row, text, &me)
            }
            // Where the room has none yet, `false` is a change too.
            "readOnly" if *value != room["ro"] => {
                self.touch_room(row, &json!({"ro": value}));
                let t = if on {
                    "room-set-read-only"
                } else {
                    "room-removed-read-only"
                };
                self.room_line(row, &me, (t, ""))
            }
            "reactWhenReadOnly" if *value != room["reactWhenReadOnly"] => {
                self.touch_room(row, &json!({"reactWhenReadOnly": value}));
                let t = if on {
                    "room-allowed-reacting"
                } else {
                    "room-disallowed-reacting"
                };
                self.room_line(row, &me, (t, ""))
            }
            "systemMessages" if *value != room["sysMes"] => {
                let known = |t: &Value| {
                    let t = t.as_str().unwrap_or_default();
                    HIDEABLE.split(' ').any(|known| known == t)
                };
                let all = value.as_array();
                if !all.is_none_or(|all| all.iter().all(known)) {
                    let details = json!({"function": "RocketChat.saveRoomSystemMessages"});
                    return Err(thrown("invalid-room", "Invalid option", details).into());
                }
                let some = all.is_some_and(|all| !all.is_empty());
                self.put(row, "sysMes", some.then(|| value.clone()));
                vec![]
            }
            "joinCode" => {
                let some = !text.trim().is_empty();
                self.touch_room(row, &json!({"joinCodeRequired": some}));
                self.rows[row].code = some.then(|| text.to_owned().into());
                vec![]
            }
            "default" => {
                self.touch_room(row, &json!({"default": value}));
                vec![]
            }
            "featured" => {
                self.put(row, "featured", on.then_some(Value::Bool(true)));
                vec![]
            }
            "favorite" => {
                let both = value["favorite"] == true && value["defaultValue"] == true;
                self.put(row, "favorite", both.then_some(Value::Bool(true)));
                vec![]
            }
            "roomCustomFields" => {
                self.touch_room(row, &json!({"customFields": value}));
                vec![]
            }
            "encrypted" => {
                let (was, translated) = (
                    room["encrypted"] == true,
                    sub.as_ref().is_some_and(|sub| sub["autoTranslate"] == true),
                );
                self.touch_room(row, &json!({"encrypted": on}));
                let mut news = vec![];
                if was != on {
                    let t = if on {
                        "room_e2e_enabled"
                    } else {
                        "room_e2e_disabled"
                    };
                    news.extend(self.room_line(row, &me, (t, &me.username)));
                }
                if on && translated {
                    if let Some(sub) = self.rows[row].sub.as_mut().and_then(Value::as_object_mut) {
                        sub.remove("autoTranslate");
                    }
                    self.update_sub(row, &json!({}));
                    news.push(News::Subscription);
                }
                news
            }
            key => {
                if let Some(of) = retention(key) {
                    let mut all = room["retention"].clone();
                    if !all.is_object() {
                        all = json!({});
                    }
                    all[of] = value.clone();
                    self.touch_room(row, &json!({"retention": all}));
                }
                vec![]
            }
        })
    }

    /// A line of `by` about the room, and what the sockets hear of it.
    pub(super) fn room_line(&mut self, row: usize, by: &User, said: (&str, &str)) -> Vec<News> {
        let line = self.line_by(row, by, said, &json!({}));
        let mut news = vec![News::Room, line];
        news.extend(self.discussed(row).map(News::Parent));
        news
    }

    /// A field of the room, or none.
    fn put(&mut self, row: usize, key: &str, value: Option<Value>) {
        self.touch_room(row, &json!({}));
        if let Some(room) = self.rows[row].room.as_object_mut() {
            match value {
                Some(value) => room.insert(key.to_owned(), value),
                None => room.remove(key),
            };
        }
    }

    fn set_text(
        &mut self,
        row: usize,
        by: &User,
        (field, t): (&str, &str),
        text: &str,
    ) -> Vec<News> {
        if self.rows[row].room[field].as_str().unwrap_or_default() == text {
            return vec![];
        }
        self.touch_room(row, &json!({field: text}));
        self.room_line(row, by, (t, text))
    }

    fn set_type(&mut self, row: usize, t: &str, by: &User) -> Vec<News> {
        self.touch_room(row, &json!({"t": t}));
        let mut news = vec![];
        if self.rows[row].sub.is_some() {
            let (_, sub) = self.update_sub(row, &json!({"t": t}));
            news.push(News::Saved(sub));
        }
        let word = if t == "c" { "public" } else { "private" };
        news.extend(self.room_line(row, by, ("room_changed_privacy", word)));
        news
    }

    /// `saveRoomName`.
    fn set_name(&mut self, row: usize, name: &str, by: &User) -> Result<Vec<News>, Box<Reply>> {
        let room = &self.rows[row].room;
        if room["t"] == "d" {
            let details = json!({"function": "RocketChat.saveRoomdisplayName"});
            return Err(thrown("error-not-allowed", "Not allowed", details).into());
        }
        if room["name"] == name || name.trim().is_empty() {
            return Ok(vec![]);
        }
        let change = if room["prid"].is_string() {
            json!({"fname": name})
        } else {
            let rid = self.rows[row].rid().to_owned();
            let slug = self.valid_name(name, Some(&rid))?;
            if !self.handle_is_free(&slug)? {
                let text = format!("A room, team or user with name '{slug}' already exists");
                let of = "RocketChat.updateRoomName";
                let details = json!({"function": of, "handle": slug});
                return Err(thrown("error-duplicate-handle", &text, details).into());
            }
            json!({"name": slug, "fname": name})
        };
        Ok(self.put_name(row, &change, name, by))
    }

    /// The room has the name `name` from now on, by the fields of `change`. A
    /// discussion of it that has the old one for its topic gets the new one
    /// too, of which the server tells nobody.
    pub(super) fn put_name(
        &mut self,
        row: usize,
        change: &Value,
        name: &str,
        by: &User,
    ) -> Vec<News> {
        let Row { room, .. } = &self.rows[row];
        let (rid, old) = (room["_id"].clone(), room["name"].clone());
        for row in 0..self.rows.len() {
            let room = &self.rows[row].room;
            if room["prid"] == rid && room["topic"] == old {
                self.touch_room(row, &json!({"topic": name}));
            }
        }
        self.touch_room(row, change);
        let mut news = vec![];
        if self.rows[row].sub.is_some() {
            let mut of_sub = change.clone();
            if change.get("name").is_some() {
                of_sub["alert"] = json!(true);
            }
            let (_, sub) = self.update_sub(row, &of_sub);
            news.push(News::Saved(sub));
        }
        news.extend(self.room_line(row, by, ("r", name)));
        news
    }

    /// `checkUsernameAvailability`: nobody and no team has the name.
    pub(super) fn handle_is_free(&self, name: &str) -> Result<bool, Box<Reply>> {
        const BLOCKED: [&str; 6] = ["all", "here", "admin", "administrator", "system", "user"];
        let lower = name.to_lowercase();
        if BLOCKED.contains(&&*lower) {
            let text = format!("{} is blocked and can't be used!", escaped(name));
            let details = json!({"method": "checkUsernameAvailability", "field": name});
            return Err(thrown("error-blocked-username", &text, details).into());
        }
        let team = |row: &Row| {
            let name = row.room["name"].as_str().map(str::to_lowercase);
            row.room["teamMain"] == true && name.as_ref() == Some(&lower)
        };
        let used = self.user_called(name).is_some() || self.rows.iter().any(team);
        Ok(!used)
    }

    fn change_archived(&mut self, sent: &Value) -> Outcome {
        let misfits = |what: &str| unfit("invalid-params", what);
        if sent.get("rid").is_none() {
            return Err(misfits("must have required property 'rid'"));
        }
        let known = |key: &String| matches!(&**key, "rid" | "action");
        if !sent.as_object().is_some_and(|all| all.keys().all(known)) {
            return Err(misfits("must NOT have additional properties"));
        }
        let rid = coerced(&sent["rid"], Kind::Text).map_err(misfits)?;
        let rid = rid.as_str().unwrap_or_default();
        let action = coerced(&sent["action"], Kind::Text).map_err(misfits)?;
        // Any other action takes the room out of the archive.
        let on = action == "archive";
        let (method, permission) = if on {
            ("archiveRoom", "archive-room")
        } else {
            ("unarchiveRoom", "unarchive-room")
        };
        let Some(row) = self.rows.iter().position(|row| row.rid() == rid) else {
            return Err(says(INVALID_ROOM, method));
        };
        if on && self.rows[row].room["t"] == "d" {
            let text = "rooms type: d can not be archived";
            return Err(no("error-direct-message-room", text, method));
        }
        if !self.may(permission, row) {
            return Err(no("error-not-authorized", "Not authorized", method));
        }
        let me = self.people[0].user.clone();
        let news = self.set_archived(row, on, &me);
        done(json!({}), rid, news)
    }

    fn set_archived(&mut self, row: usize, on: bool, by: &User) -> Vec<News> {
        self.touch_room(row, &json!({"archived": on}));
        let mut news = vec![];
        let sub = self.rows[row].sub.as_ref();
        if sub.is_some_and(|sub| on || sub["archived"] == true) {
            let change = if on {
                json!({"archived": true, "open": false, "alert": false})
            } else {
                json!({"archived": false, "open": true, "alert": false})
            };
            let (_, sub) = self.update_sub(row, &change);
            news.push(News::Saved(sub));
        }
        let t = if on {
            "room-archived"
        } else {
            "room-unarchived"
        };
        news.extend(self.room_line(row, by, (t, "")));
        news
    }

    fn delete_room(&mut self, sent: &Value) -> Outcome {
        const METHOD: &str = "eraseRoom";
        let misfits = |what: &str| unfit("invalid-params", what);
        if sent.get("roomId").is_none() {
            return Err(misfits("must have required property 'roomId'"));
        }
        if sent.as_object().is_some_and(|all| all.len() > 1) {
            return Err(misfits("must NOT have additional properties"));
        }
        let rid = coerced(&sent["roomId"], Kind::Text).map_err(misfits)?;
        let rid = rid.as_str().unwrap_or_default();
        let Some(row) = self.rows.iter().position(|row| row.rid() == rid) else {
            return Err(says(INVALID_ROOM, METHOD));
        };
        let room = &self.rows[row].room;
        if room["teamMain"] == true {
            let text = "Cannot delete a team channel";
            return Err(no("error-cannot-delete-team-channel", text, METHOD));
        }
        let t = room["t"].as_str().unwrap_or_default();
        if !self.may(&format!("delete-{t}"), row) {
            return Err(says(NOT_ALLOWED, METHOD));
        }
        let kind = if t == "c" { "channel" } else { "group" };
        let main = self.team_room(row);
        if main.is_some_and(|main| !self.may(&format!("delete-team-{kind}"), main)) {
            return Err(says(NOT_ALLOWED, METHOD));
        }
        let me = self.people[0].user.clone();
        let news = self.erase_room(row, &me);
        done(json!({}), rid, news)
    }

    /// `deleteRoom` with its `afterDeleteRoom`: the room, its files, then its
    /// discussions, and the message that stood for it is one of none.
    fn drop_room(&mut self, row: usize) -> Vec<News> {
        let went = self.rows.remove(row);
        let (rid, now) = (went.rid().to_owned(), self.now());
        self.files.retain(|file| file.rid != rid);
        self.ended.push((rid.clone(), now));
        let mut news = vec![];
        if let Some(sub) = went.sub {
            self.gone.push((sub["_id"].clone(), now));
            news.push(News::Gone(sub));
        }
        let of = |row: &Row| row.room["prid"] == *rid;
        while let Some(row) = self.rows.iter().position(of) {
            news.extend(self.drop_room(row));
        }
        // The server tells nobody of it.
        let all = self.rows.iter_mut().flat_map(|row| &mut row.messages);
        for m in all.filter(|m| m["drid"] == *rid) {
            m["_updatedAt"] = json!(iso(now));
            for key in ["drid", "dcount", "dlm"] {
                m.as_object_mut().map(|m| m.remove(key));
            }
        }
        news
    }

    /// The same, and the line about it in the room of its team.
    pub(super) fn erase_room(&mut self, row: usize, by: &User) -> Vec<News> {
        let main = self
            .team_room(row)
            .map(|main| self.rows[main].rid().to_owned());
        let went = self.rows[row].room.clone();
        let mut news = self.drop_room(row);
        let main = main.filter(|main| went["_id"] != **main);
        let Some(rid) = main else {
            return news;
        };
        if let Some(main) = self.rows.iter().position(|row| row.rid() == rid) {
            let name = went["name"].as_str().unwrap_or_default();
            let t = "user-deleted-room-from-team";
            self.line_by(main, by, (t, name), &json!({}));
            news.push(News::Elsewhere(rid));
            news.extend(self.rows[main].messages.last().cloned().map(News::Parent));
        }
        news
    }

    /// `/__mock/rooms`: what Tomás does to the room.
    pub(super) fn by_another(
        &mut self,
        row: usize,
        what: &str,
        r: &Request,
    ) -> Result<Vec<News>, Refused> {
        let param = |name| r.query_param(name).filter(|v| !v.trim().is_empty());
        let on = || match param("on").as_deref() {
            Some("1") => Ok(true),
            Some("0") => Ok(false),
            _ => Err("on must be 1 or 0"),
        };
        if self.rows[row].room["t"] == "d" {
            return Err(
                "a direct message has no topic, no type and no roles, and nobody adds \
                        somebody to it or deletes it",
            );
        }
        Ok(match what {
            "topic" => {
                let text = r.query_param("text").ok_or("text must be the new topic")?;
                let of = ("topic", "room_changed_topic");
                let news = self.set_text(row, &TOMAS, of, &text);
                // The same topic again: of the room the server tells still.
                if news.is_empty() {
                    vec![News::Room]
                } else {
                    news
                }
            }
            "private" => {
                let t = if on()? { "p" } else { "c" };
                if self.rows[row].room["t"] == t {
                    return Err("the room is so already");
                }
                self.set_type(row, t, &TOMAS)
            }
            "invite" => {
                let user = self.to_add(row, r)?;
                self.add_member(row, &user, &TOMAS)
            }
            "role" => self.role_by_another(row, &param("role").unwrap_or_default(), on()?)?,
            _ => self.erase_room(row, &TOMAS),
        })
    }
}
