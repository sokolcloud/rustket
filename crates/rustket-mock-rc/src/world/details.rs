//! What the user does to a room of theirs as Rocket.Chat 8.9.1 does it:
//! `rooms.favorite` (`api/v1/rooms.ts`, `toggleFavorite`), `rooms.leave`
//! (`meteor-methods/rooms/leaveRoom.ts`, `lib/rooms/removeUserFromRoom.ts`)
//! and `rooms.saveNotification`
//! (`meteor-methods/users/saveNotificationSettings.ts`), and the list of these,
//! of `users.setStatus`, which stands in `own`, and of what `inviting`,
//! `settings`, `profile`, `deletion` and `e2e.resetRoomKey` do.
//!
//! As on the server a favourite is taken also while `Favorite_Rooms` is off:
//! only the apps look at that setting. A mark that is so already is set again.
//!
//! The sockets hear of each setting of a `rooms.saveNotification` by itself, as
//! the server saves them: the first events have the others as they were.
//!
//! Left out: several complaints of a schema, as in `joining`; a number, a
//! boolean or a text for one of the others, which the server takes; the order
//! of the settings' events, which is not certain there; the preference
//! of a user's own behind a `default`, which nobody has here; a request of
//! `rooms.saveNotification` with a good and a bad key, of which the server
//! still saves the good one.

use super::changes::{Left, News, Noted, Outcome, no, unfit};
use super::messages::refused;
use super::people::{NOT_ALLOWED, done, no_room, rank, says};
use super::sending::{came, whole};
use super::*;

/// The settings with a word of [`ALERTS`], and who set it.
const WITH_ORIGIN: [(&str, &str); 3] = [
    ("desktopNotifications", "desktopPrefOrigin"),
    ("mobilePushNotifications", "mobilePrefOrigin"),
    ("emailNotifications", "emailPrefOrigin"),
];
const ALERTS: [&str; 4] = ["all", "mentions", "nothing", "default"];
/// Kept whether on or off.
const SWITCHES: [&str; 2] = ["disableNotifications", "muteGroupMentions"];
/// On, or not there.
const MARKS: [&str; 2] = ["hideUnreadStatus", "hideMentionStatus"];
const AUDIO: &str = "audioNotificationValue";
const UNREAD_ALERT: &str = "unreadAlert";

const LAST_OWNER: (&str, &str) = (
    "error-you-are-last-owner",
    "You are the last owner. Please set new owner before leaving the room.",
);

fn origin(key: &str) -> Option<&'static str> {
    let hit = WITH_ORIGIN.iter().find(|(of, _)| *of == key);
    hit.map(|(_, origin)| *origin)
}

fn is_setting(key: &str) -> bool {
    let other = [AUDIO, UNREAD_ALERT].contains(&key);
    origin(key).is_some() || SWITCHES.contains(&key) || MARKS.contains(&key) || other
}

/// What is wrong with the setting.
fn misfit(key: &str, value: &str) -> Option<&'static str> {
    if !is_setting(key) {
        return Some("Invalid settings field");
    }
    let bad = origin(key).is_some() && !ALERTS.contains(&value);
    bad.then_some("Invalid settings value")
}

/// Whether a body fits a schema that has one way for an id and one for a name,
/// never both. An empty one fits, and no room has it.
fn names_room(sent: &Value, more: &[&str]) -> bool {
    let mut keys = sent.as_object().into_iter().flatten().map(|(key, _)| key);
    let known = keys.all(|key| matches!(&**key, "roomId" | "roomName") || more.contains(&&**key));
    known && sent["roomId"].is_string() != sent["roomName"].is_string()
}

impl World {
    pub(super) fn route_details(&self, mock: &MockRc) {
        type Write = fn(&mut State, &Value) -> Outcome;
        let writes: [(&str, Write); 3] = [
            ("rooms.favorite", State::favorite),
            ("rooms.leave", State::leave),
            ("rooms.saveNotification", State::save_notification),
        ];
        for (name, write) in writes {
            let world = self.clone();
            mock.route_fn("POST", &format!("/api/v1/{name}"), move |r| {
                let noted: fn(&mut State) -> &mut Noted = |state| &mut state.writes;
                world.change(r, noted, |state| write(state, &r.json()))
            });
        }
    }

    /// `GET /__mock/writes`: every request of these and of the others that the
    /// module's head names that came in, in order.
    pub fn writes(&self) -> Value {
        let state = self.lock();
        let all = state.writes.iter().map(|(_, entry)| entry);
        json!({"writes": all.collect::<Vec<_>>()})
    }

    /// Notes one before anything answers it: of a status text its length, of a
    /// form the names of its fields, of a picture its size, and never a
    /// secret, an address or a name that somebody typed. One whose body did
    /// not come whole is left out.
    pub fn write_came(&self, r: &Request) {
        if !whole(r) {
            return;
        }
        let sent = r.json();
        let what = r.path.rsplit(['.', '/']).next().unwrap_or_default();
        let mut state = self.lock();
        let row = state.named_room(&sent).map(|row| state.rows[row].rid());
        let asked = if sent["rid"].is_string() {
            &sent["rid"]
        } else {
            &sent["roomId"]
        };
        let rid = row.map_or(asked.clone(), |rid| json!(rid));
        let named = |all: &[&str], sent: &Value| -> Vec<Value> {
            let has = all.iter().filter(|key| sent.get(**key).is_some());
            has.map(|key| json!(key)).collect()
        };
        let value = match what {
            "favorite" => json!(sent["favorite"].as_bool()),
            "saveNotification" => sent["notifications"].clone(),
            "setStatus" => own::noted(&sent),
            "invite" => {
                let one = named(&["userId", "username", "user"], &sent).len();
                let list = |key: &str| sent[key].as_array().map_or(0, Vec::len);
                json!({"people": one + list("userIds") + list("usernames")})
            }
            "findOrCreateInvite" => {
                json!({"days": sent["days"].as_i64(), "maxUses": sent["maxUses"].as_i64()})
            }
            "saveRoomSettings" => {
                json!({"fields": named(&settings::FIELDS, &sent), "saved": []})
            }
            "changeArchivationState" => {
                let known = ["archive", "unarchive"].into_iter();
                json!(known.into_iter().find(|action| sent["action"] == *action))
            }
            "updateOwnBasicInfo" => {
                let mut methods = ["totp", "email", "password"].into_iter();
                let method = r.header("x-2fa-method");
                let factor = methods.find(|known| method == Some(known));
                json!({"fields": named(&profile::FIELDS, &sent["data"]), "saved": [],
                       "factor": factor.filter(|_| r.header("x-2fa-code").is_some())})
            }
            "setAvatar" => {
                let parts = files::parts(r);
                json!({"bytes": files::part(&parts).map(|part| part.bytes.len())})
            }
            "deleteOwnAccount" => json!({"relinquish": sent["confirmRelinquish"] == true}),
            _ => Value::Null,
        };
        let entry = json!({"what": what, "rid": rid, "value": value, "done": false,
                           "atMs": came(r).timestamp_millis()});
        state.writes.push((r.at, entry));
    }
}

/// The writes, each with the server's checks in the server's order.
impl State {
    /// `findRoomByIdOrName`: the room that `sent` names, unless it is archived.
    pub(super) fn open_room(&self, sent: &Value) -> Result<usize, Box<Reply>> {
        let row = self.named_room(sent).ok_or_else(|| no_room(false))?;
        let room = &self.rows[row].room;
        if room["archived"] == true {
            let name = room["name"].as_str().unwrap_or_default();
            let text = format!("The channel, {name}, is archived");
            return Err(refused("error-room-archived", &text).into());
        }
        Ok(row)
    }

    fn favorite(&mut self, sent: &Value) -> Outcome {
        let on = sent["favorite"].as_bool();
        let Some(on) = on.filter(|_| names_room(sent, &["favorite"])) else {
            return Err(unfit("invalid-params", "must match a schema in anyOf"));
        };
        let row = self.open_room(sent)?;
        if self.rows[row].sub.is_none() {
            let text = "You must be part of a room to favorite it";
            return Err(no("error-invalid-subscription", text, "toggleFavorite"));
        }
        let news = self.set_favorite(row, on);
        done(json!({}), self.rows[row].rid(), news)
    }

    pub(super) fn set_favorite(&mut self, row: usize, on: bool) -> Vec<News> {
        self.update_sub(row, &json!({"f": on}));
        // A favourite is in no category of the user's.
        if on && let Some(sub) = &mut self.rows[row].sub {
            sub.as_object_mut().map(|sub| sub.remove("category"));
        }
        vec![News::Subscription]
    }

    fn leave(&mut self, sent: &Value) -> Outcome {
        const METHOD: &str = "leaveRoom";
        if !names_room(sent, &[]) {
            return Err(unfit("invalid-params", "must match a schema in anyOf"));
        }
        let row = self.open_room(sent)?;
        let Row { room, sub, .. } = &self.rows[row];
        let permission = match room["t"].as_str() {
            Some("c") => "leave-c",
            Some("p") => "leave-p",
            _ => return Err(says(NOT_ALLOWED, METHOD)),
        };
        if !self.may_as(permission, &self.record) {
            return Err(says(NOT_ALLOWED, METHOD));
        }
        if sub.is_none() {
            let text = "You are not in this room";
            return Err(no("error-user-not-in-room", text, METHOD));
        }
        let news = self.go(row).ok_or_else(|| says(LAST_OWNER, METHOD))?;
        done(json!({}), self.rows[row].rid(), news)
    }

    /// The user is in the room no more; `None`: its last owner.
    pub(super) fn go(&mut self, row: usize) -> Option<Vec<News>> {
        let Row { room, sub, .. } = &self.rows[row];
        let sub = sub.as_ref()?;
        if rank(&sub["roles"]) == 0 && self.owners(row) == 1 {
            return None;
        }
        let t = match () {
            () if sub["status"] == "INVITED" => "uir",
            () if room["teamMain"] == true => "ult",
            () => "ul",
        };
        let me = self.people[0].user.clone();
        self.line(row, t, &me, &json!({}));
        let Row { room, messages, .. } = &self.rows[row];
        let (room, line) = (room.clone(), messages.last().cloned()?);
        let parent = self.discussed(row);
        let sub = self.take_sub(row)?;
        Some(vec![News::Left(Box::new(Left {
            room,
            line,
            parent,
            sub,
        }))])
    }

    /// `incrementAndNotifyParentRoomWithParentMessage`: a line more in a
    /// discussion. Returns the message in the parent that stands for it.
    pub(super) fn discussed(&mut self, row: usize) -> Option<Value> {
        let room = &self.rows[row].room;
        room["prid"].as_str()?;
        let (drid, last) = (room["_id"].clone(), room["lm"].clone());
        let mut all = self.rows.iter_mut().flat_map(|row| &mut row.messages);
        let m = all.find(|m| m["drid"] == drid)?;
        m["dcount"] = json!(m["dcount"].as_u64().unwrap_or(0) + 1);
        if last.as_str() > m["dlm"].as_str() {
            m["dlm"] = last;
        }
        Some(m.clone())
    }

    fn save_notification(&mut self, sent: &Value) -> Outcome {
        const METHOD: &str = "saveNotificationSettings";
        let misfits = |what: &str| Err(unfit("invalid-params", what));
        let mut keys = sent.as_object().into_iter().flatten().map(|(key, _)| key);
        if !keys.all(|key| matches!(&**key, "roomId" | "notifications")) {
            return misfits("must NOT have additional properties");
        }
        let Some(rid) = sent["roomId"].as_str() else {
            return misfits("must have required property 'roomId'");
        };
        if rid.is_empty() {
            return misfits("must NOT have fewer than 1 characters");
        }
        let Some(all) = sent["notifications"].as_object() else {
            return misfits("must have required property 'notifications'");
        };
        if all.is_empty() {
            return misfits("must NOT have fewer than 1 properties");
        }
        let all: Option<Vec<_>> = all.iter().map(|(k, v)| Some((&**k, v.as_str()?))).collect();
        let Some(all) = all else {
            return misfits("must be string");
        };
        if let Some(text) = all.iter().find_map(|(key, value)| misfit(key, value)) {
            return Err(no("error-invalid-settings", text, METHOD));
        }
        let row = self.rows.iter().position(|row| row.rid() == rid);
        let Some(row) = row.filter(|row| self.rows[*row].sub.is_some()) else {
            let text = "Invalid subscription";
            return Err(no("error-invalid-subscription", text, METHOD));
        };
        let news = self.set_notifications(row, &all);
        done(json!({}), rid, news)
    }

    fn set_notifications(&mut self, row: usize, all: &[(&str, &str)]) -> Vec<News> {
        let mut news = vec![];
        for (key, value) in all {
            self.update_sub(row, &json!({}));
            let sub = self.rows[row].sub.as_mut().and_then(Value::as_object_mut);
            let Some(sub) = sub else {
                break;
            };
            let mut set = |key: &str, value: Option<Value>| match value {
                Some(value) => sub.insert(key.to_owned(), value),
                None => sub.remove(key),
            };
            let on = *value == "1";
            let chosen = (*value != "default").then(|| json!(value));
            if let Some(origin) = origin(key) {
                set(origin, chosen.is_some().then(|| json!("subscription")));
                set(key, chosen);
            } else if SWITCHES.contains(key) {
                set(key, Some(json!(on)));
            } else if MARKS.contains(key) {
                set(key, on.then_some(json!(true)));
            } else if *key == AUDIO {
                set(key, chosen);
            } else {
                set(key, Some(json!(value)));
            }
            news.push(News::Saved(json!(sub)));
        }
        news
    }

    /// What `rooms?do=notify` asks for: every setting that `r` names.
    pub(super) fn notify(&mut self, row: usize, r: &Request) -> Result<Vec<News>, Refused> {
        let query: Vec<_> = form_urlencoded::parse(r.query.as_bytes()).collect();
        let all = query.iter().map(|(key, value)| (&**key, &**value));
        let all: Vec<_> = all
            .filter(|(key, _)| !matches!(*key, "id" | "do" | "rid"))
            .collect();
        if all.is_empty() {
            return Err("notify needs a notification setting, as mobilePushNotifications=mentions");
        }
        if !all.iter().all(|(key, _)| is_setting(key)) {
            return Err("notify takes id, do, rid and the notification settings alone");
        }
        let switch = |key: &str| SWITCHES.contains(&key) || MARKS.contains(&key);
        if all
            .iter()
            .any(|(k, v)| switch(k) && !["1", "0"].contains(v))
        {
            return Err(
                "disableNotifications, muteGroupMentions, hideUnreadStatus and \
                        hideMentionStatus must be 1 or 0",
            );
        }
        if all.iter().any(|(key, value)| misfit(key, value).is_some()) {
            return Err("the value must be all, mentions, nothing or default");
        }
        Ok(self.set_notifications(row, &all))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// No scene has a category of the user's own.
    #[test]
    fn a_favourite_leaves_its_category() {
        let row = Row::channel("shelf").sub(&json!({"category": "later"}));
        let world = World::with(vec![row], false);
        let has = |on: bool| {
            let mut state = world.lock();
            let sent = json!({"roomId": "demo-shelf", "favorite": on});
            assert!(state.favorite(&sent).is_ok());
            state.rows[0]
                .sub
                .as_ref()
                .unwrap()
                .get("category")
                .is_some()
        };
        assert!(has(false));
        assert!(!has(true));
    }
}
