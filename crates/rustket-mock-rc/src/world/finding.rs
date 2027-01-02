//! People and rooms found as Rocket.Chat 8.9.1 finds them:
//! `users.autocomplete` (`api/lib/users.ts`),
//! `rooms.autocomplete.channelAndPrivate` (`api/lib/rooms.ts`), `spotlight`
//! (`lib/spotlight.js`, `publications/spotlight.ts`), `directory`
//! (`meteor-methods/rooms/browseChannels.ts`) and `rooms.nameExists`.
//!
//! As there, whatever a phone may expect: `spotlight` and the directory have
//! archived channels too, and `spotlight` gives somebody who is switched off
//! by their exact user name. Nobody here but Maya has a nickname, and nobody is
//! of another server.
//!
//! Left out: `usernames`, `type` and `rid` of `spotlight`, which the core does
//! not send; a `sort` that is no object, and fields of a query that the server
//! does not know, which it refuses.

use super::changes::unfit;
use super::messages::{MOST, param, thrown};
use super::threads::PAGE;
use super::*;
use crate::answers::failure;

/// `Number_of_users_autocomplete_suggestions`, and the rooms of `spotlight`.
const SPOTTED: usize = 5;
/// The rows of both autocompletes.
const SUGGESTED: usize = 10;

/// What `users.autocomplete` may be asked to compare (`defaultFields`) for
/// somebody without `view-full-other-user-info`.
const COMPARED: [&str; 17] = [
    "name",
    "username",
    "nickname",
    "status",
    "utcOffset",
    "type",
    "active",
    "bio",
    "reason",
    "statusText",
    "statusSource",
    "statusExpiresAt",
    "avatarETag",
    "federated",
    "statusLivechat",
    "abacAttributes",
    "freeSwitchExtension",
];

/// The fields of a room in the directory; a team has `teamMain` too.
const LISTED: [&str; 15] = [
    "_id",
    "t",
    "description",
    "topic",
    "name",
    "fname",
    "lastMessage",
    "ts",
    "archived",
    "default",
    "featured",
    "usersCount",
    "prid",
    "teamId",
    "federated",
];

fn pick(record: &Value, keys: &[&str]) -> Value {
    let there = keys.iter().filter_map(|key| Some((*key, record.get(key)?)));
    there.map(|(key, v)| (key.to_owned(), v.clone())).collect()
}

/// Whether `text` has `part` in it, in letters of any size.
fn has(text: &str, part: &str) -> bool {
    text.to_lowercase().contains(&part.to_lowercase())
}

/// Whether a name of the room has `part` in it.
fn called(room: &Value, part: &str) -> bool {
    let names = [&room["name"], &room["fname"]];
    names
        .iter()
        .any(|v| v.as_str().is_some_and(|v| has(v, part)))
}

/// The order of a field: nothing first, as in the database. Names go by their
/// bytes: capitals before small letters.
pub(super) fn order(a: &Value, b: &Value) -> std::cmp::Ordering {
    let text = a.as_str().cmp(&b.as_str());
    text.then(a.as_u64().cmp(&b.as_u64()))
}

fn sorted(mut all: Vec<Value>, by: &str, ascending: bool) -> Vec<Value> {
    all.sort_by(|a, b| {
        let order = order(&a[by], &b[by]);
        if ascending { order } else { order.reverse() }
    });
    all
}

fn invalid(what: &str) -> Box<Reply> {
    unfit("error-invalid-params", what)
}

/// `offset` as it was sent, and how many rows `count` asks for: one that is
/// not above 0 is the 10 of `browseChannelsMethod`.
fn paging(r: &Request) -> Result<(i64, usize), Box<Reply>> {
    let number = |name: &str| {
        let read = |v: String| v.parse::<f64>().ok().filter(|n| n.is_finite());
        let given = param(r, name).map(|v| read(v).ok_or_else(|| invalid("must be number")));
        Ok::<_, Box<Reply>>(given.transpose()?.map(|n| n as i64))
    };
    let count = match number("count")? {
        None => PAGE,
        Some(n) => usize::try_from(n).ok().filter(|n| *n > 0).unwrap_or(10),
    };
    Ok((number("offset")?.unwrap_or(0), count.min(MOST)))
}

/// The `selector` of an autocomplete and the text it has under `key`, none
/// where it has nothing.
fn selector(r: &Request, key: &str) -> Result<(Value, String), Box<Reply>> {
    let Some(given) = r.query_param("selector") else {
        return Err(invalid("must have required property 'selector'"));
    };
    let parsed: Value = serde_json::from_str(&given).unwrap_or_default();
    if parsed.is_null() {
        // There it is what the engine says of it.
        return Err(failure(400, "the selector is not what the server can read").into());
    }
    let text = match &parsed[key] {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    Ok((parsed, text))
}

/// `isValidQuery` with the operations that the endpoint allows.
fn comparable(conditions: &Value, inside: bool) -> bool {
    let all = conditions.as_object().into_iter().flatten();
    all.into_iter().all(|(key, value)| match key.as_str() {
        "$and" => {
            let all = value.as_array().into_iter().flatten();
            all.into_iter().all(|one| comparable(one, false))
        }
        "$ne" | "$exists" => inside,
        key => !inside && COMPARED.contains(&key) && comparable(value, true),
    })
}

fn meets(user: &Value, conditions: &Value) -> bool {
    let all = conditions.as_object().into_iter().flatten();
    all.into_iter().all(|(key, value)| {
        if key == "$and" {
            let all = value.as_array().into_iter().flatten();
            return all.into_iter().all(|one| meets(user, one));
        }
        let has = &user[key];
        match value.as_object() {
            None => has == value,
            Some(all) => all.iter().all(|(how, value)| match how.as_str() {
                "$exists" => json!(!has.is_null()) == *value,
                _ => has != value,
            }),
        }
    })
}

impl World {
    /// The accounts of these people are switched off.
    pub fn deactivate(&self, who: &[User]) {
        let mut state = self.lock();
        for person in &mut state.people {
            if who.iter().any(|user| user.id == person.user.id) {
                person.active = false;
            }
        }
    }

    /// These people's accounts were deleted after the lists of a search were
    /// made: a search finds them, and no other request knows them.
    pub fn vanish(&self, who: &[User]) {
        let mut state = self.lock();
        for person in &mut state.people {
            if who.iter().any(|user| user.id == person.user.id) {
                person.missing = true;
            }
        }
    }

    pub(super) fn route_finding(&self, mock: &MockRc) {
        type Read = fn(&State, &Request) -> Result<Value, Box<Reply>>;
        let reads: [(&str, Read); 5] = [
            ("users.autocomplete", State::suggest_people),
            ("rooms.autocomplete.channelAndPrivate", State::suggest_rooms),
            ("spotlight", State::spotlight),
            ("directory", State::directory),
            ("rooms.nameExists", State::name_exists),
        ];
        for (name, read) in reads {
            let world = self.clone();
            mock.route_fn("GET", &format!("/api/v1/{name}"), move |r| {
                match read(&world.lock(), r) {
                    Ok(mut answer) => {
                        answer["success"] = json!(true);
                        Reply::json(200, answer)
                    }
                    Err(refusal) => *refusal,
                }
            });
        }
    }
}

impl State {
    fn may_all(&self, permissions: &[&str]) -> bool {
        let mut all = permissions.iter();
        all.all(|permission| self.may_as(permission, &self.record))
    }

    /// The record of a person as a search reads it.
    fn found(&self, p: &Person) -> Value {
        let mut user = p.user.json();
        let about = p.user.about();
        merge(
            &mut user,
            &json!({"status": p.status.name(), "type": "user", "active": p.active}),
        );
        for (key, text) in [("statusText", self.status_text(p)), ("bio", about.bio)] {
            if !text.is_empty() {
                user[key] = json!(text);
            }
        }
        if let Some(offset) = about.offset {
            user["utcOffset"] = json!(offset);
        }
        if let Some(etag) = &p.etag {
            user["avatarETag"] = json!(etag);
        }
        user
    }

    /// The people whose account is on, by `Accounts_SearchFields`, in the
    /// order of the scene.
    fn people_with(&self, text: &str) -> Vec<Value> {
        let hit = |user: &Value| {
            let mut fields = ["username", "name", "bio"].iter();
            fields.any(|key| user[key].as_str().is_some_and(|v| has(v, text)))
        };
        let active = self.people.iter().filter(|p| p.active);
        active.map(|p| self.found(p)).filter(hit).collect()
    }

    /// `findConnectedUsersExcept`: who shares a room with the user, or a
    /// direct message, those with the most of them first.
    fn connected(
        &self,
        (text, direct, most): (&str, bool, usize),
        except: &[Value],
        conditions: &Value,
    ) -> Vec<Value> {
        let shared = |user: &Value| {
            let rows = self.rows.iter().filter(|row| row.sub.is_some());
            let rows = rows.filter(|row| !direct || row.room["t"] == "d");
            let with = |row: &&Row| row.others.iter().any(|m| user["_id"] == *m.user.id);
            rows.filter(with).count()
        };
        let mut all: Vec<_> = self
            .people_with(text)
            .into_iter()
            .filter(|user| !except.contains(&user["username"]) && meets(user, conditions))
            .filter(|user| user["_id"] != *self.people[0].user.id)
            .map(|user| (shared(&user), user))
            .filter(|(score, _)| *score > 0)
            .collect();
        all.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
        let of = |(score, user): (usize, Value)| {
            // The database writes what somebody does not have as null here.
            let mut found = json!({"_id": user["_id"], "score": score});
            for key in [
                "name",
                "username",
                "nickname",
                "status",
                "statusText",
                "avatarETag",
            ] {
                found[key] = user[key].clone();
            }
            found
        };
        all.into_iter().take(most).map(of).collect()
    }

    /// The partners of the user's direct messages first, then everybody by
    /// their user names; without `view-outside-room` only who shares a room.
    fn suggest_people(&self, r: &Request) -> Result<Value, Box<Reply>> {
        let (asked, text) = selector(r, "term")?;
        let conditions = &asked["conditions"];
        let known = conditions.is_object() && comparable(conditions, false);
        if !conditions.is_null() && !known {
            // The server loses the text of the error.
            return Err(Reply::json(400, json!({"success": false})).into());
        }
        let mut except = match &asked["exceptions"] {
            Value::Array(all) => all.clone(),
            _ => vec![],
        };
        let mut all = self.connected((&text, true, SUGGESTED), &except, conditions);
        except.extend(all.iter().map(|user| user["username"].clone()));
        if all.len() >= SUGGESTED {
            return Ok(json!({"items": all}));
        }
        if !self.may_all(&["view-outside-room"]) {
            all.extend(self.connected((&text, false, SUGGESTED), &except, conditions));
            return Ok(json!({"items": all}));
        }
        // By the names alone, not by what people say of themselves.
        let named = |user: &Value| {
            let mut names = ["username", "name"].iter();
            names.any(|key| user[key].as_str().is_some_and(|v| has(v, &text)))
        };
        let others = self.people_with(&text).into_iter().filter(named);
        let others = others.filter(|user| !except.contains(&user["username"]));
        let others = others.filter(|user| meets(user, conditions)).collect();
        let others = sorted(others, "username", true).into_iter();
        let fields = ["_id", "name", "username", "status", "avatarETag"];
        let left = SUGGESTED - all.len();
        all.extend(others.take(left).map(|user| pick(&user, &fields)));
        Ok(json!({"items": all}))
    }

    /// The user's own channels and groups, hidden ones too, whose name begins
    /// so; no discussion and nothing archived.
    fn suggest_rooms(&self, r: &Request) -> Result<Value, Box<Reply>> {
        let (_, text) = selector(r, "name")?;
        let text = text.trim().to_lowercase();
        let begins = |v: &Value| {
            let name = v.as_str().map(str::to_lowercase);
            name.is_some_and(|name| name.starts_with(&text))
        };
        let own = self.rows.iter().filter(|row| row.sub.is_some());
        let found = own.map(|row| &row.room).filter(|room| {
            (room["t"] == "c" || room["t"] == "p")
                && (begins(&room["name"]) || begins(&room["fname"]))
                && room["archived"] != true
                && room["prid"].is_null()
        });
        let fields = ["_id", "fname", "name", "t", "avatarETag", "encrypted"];
        let found = found.map(|room| pick(room, &fields)).collect();
        let mut found = sorted(found, "name", true);
        found.truncate(SUGGESTED);
        Ok(json!({"items": found}))
    }

    fn spotlight(&self, r: &Request) -> Result<Value, Box<Reply>> {
        let Some(given) = r.query_param("query") else {
            return Err(invalid("must have required property 'query'"));
        };
        let mut left_out = ["usernames", "type", "rid"].iter();
        if left_out.any(|name| r.query_param(name).is_some()) {
            let error = "this mock has no usernames, type and rid";
            return Err(failure(400, error).into());
        }
        let mut text = given.as_str();
        let (mut people, mut rooms) = (true, true);
        if let Some(rest) = text.strip_prefix('#') {
            (people, text) = (false, rest);
        }
        if let Some(rest) = text.strip_prefix('@') {
            (rooms, text) = (false, rest);
        }
        let people = people.then(|| self.spot_people(text));
        let rooms = rooms.then(|| self.spot_rooms(text));
        Ok(json!({"users": people.unwrap_or_default(), "rooms": rooms.unwrap_or_default()}))
    }

    /// Everybody, the user too, who has the exact user name first; who may
    /// not see them gets the partners of their direct messages.
    fn spot_people(&self, text: &str) -> Vec<Value> {
        let outside = |mut user: Value| {
            user["outside"] = json!(true);
            user
        };
        if !self.may_all(&["view-outside-room", "view-d-room"]) {
            let partners = self.connected((text, true, SPOTTED), &[], &Value::Null);
            return partners.into_iter().map(outside).collect();
        }
        let exact = self.user_called(text).map(|user| user.id.clone());
        let exact = self
            .people
            .iter()
            .find(|p| Some(&p.user.id) == exact.as_ref());
        let mut all: Vec<_> = exact.map(|p| self.found(p)).into_iter().collect();
        let real = self.mock.setting("UI_Use_Real_Name") == Some(json!(true));
        let others = sorted(
            self.people_with(text),
            if real { "name" } else { "username" },
            true,
        );
        let first = all.first().map(|user| user["_id"].clone());
        all.extend(
            others
                .into_iter()
                .filter(|u| Some(&u["_id"]) != first.as_ref()),
        );
        all.truncate(SPOTTED);
        let fields = [
            "_id",
            "username",
            "name",
            "status",
            "statusText",
            "avatarETag",
        ];
        let all = all.iter().map(|user| outside(pick(user, &fields)));
        all.collect()
    }

    /// The channels that the user is not in: discussions and the main rooms of
    /// teams too, but no other room of a team.
    fn spot_rooms(&self, text: &str) -> Vec<Value> {
        if !self.may_all(&["view-outside-room", "view-c-room"]) {
            return vec![];
        }
        let text = text.trim();
        let others = self.rows.iter().filter(|row| row.sub.is_none());
        let found = others.map(|row| &row.room).filter(|room| {
            room["t"] == "c"
                && (room["teamId"].is_null() || room["teamMain"] == true)
                && called(room, text)
        });
        let mut fields = vec![
            "_id",
            "t",
            "name",
            "fname",
            "teamMain",
            "joinCodeRequired",
            "prid",
        ];
        if self.may_all(&["preview-c-room"]) {
            fields.push("lastMessage");
        }
        let found = found.map(|room| pick(room, &fields)).collect();
        let mut found = sorted(found, "name", true);
        found.truncate(SPOTTED);
        found
    }

    fn directory(&self, r: &Request) -> Result<Value, Box<Reply>> {
        let (offset, count) = paging(r)?;
        let mut by = ("name".to_owned(), false);
        if let Some(sort) = r.query_param("sort") {
            let parsed: Option<serde_json::Map<String, Value>> = serde_json::from_str(&sort).ok();
            let whole = |v: &Value| matches!(v.as_i64(), Some(1 | -1));
            let Some(parsed) = parsed.filter(|all| all.values().all(whole)) else {
                let text = format!("Invalid sort parameter provided: \"{sort}\"");
                let details = json!({"helperMethod": "parseJsonQuery"});
                return Err(thrown("error-invalid-sort", &text, details).into());
            };
            if parsed.len() > 1 {
                let error = "This method support only one \"sort\" parameter";
                return Err(failure(400, error).into());
            }
            if let Some((key, way)) = parsed.into_iter().next() {
                by = (key, way == 1);
            }
        }
        let kind = param(r, "type").unwrap_or_else(|| "channels".into());
        let text = param(r, "text").unwrap_or_default();
        let sorts: &[&str] = match kind.as_str() {
            "users" => &[
                "name",
                "createdAt",
                "usersCount",
                "username",
                "email",
                "bio",
            ],
            _ => &[
                "name",
                "createdAt",
                "usersCount",
                "usernames",
                "lastMessage",
            ],
        };
        let all = match kind.as_str() {
            _ if !sorts.contains(&by.0.as_str()) => None,
            "channels" => self.listed_rooms(text.trim()),
            "teams" => Some(self.listed_teams(text.trim())),
            "users" => self.listed_people(&text, &param(r, "workspace").unwrap_or_default()),
            _ => None,
        };
        let Some(mut all) = all else {
            return Err(failure(400, "Please verify the parameters").into());
        };
        let (key, ascending) = (by.0.as_str(), by.1);
        all = match key {
            "createdAt" if kind != "users" => sorted(all, "ts", ascending),
            "lastMessage" => {
                all.sort_by(|a, b| {
                    let order = order(&a[key]["ts"], &b[key]["ts"]);
                    if ascending { order } else { order.reverse() }
                });
                all
            }
            _ => sorted(all, key, ascending),
        };
        let total = all.len();
        let skip = usize::try_from(offset).unwrap_or(0);
        let page: Vec<_> = all.into_iter().skip(skip).take(count).collect();
        Ok(json!({"result": page, "count": page.len(), "offset": offset, "total": total}))
    }

    /// The main room of a team.
    pub(super) fn team(&self, id: &Value) -> Option<&Row> {
        let mut all = self.rows.iter();
        all.find(|row| row.room["teamId"] == *id && row.room["teamMain"] == true)
    }

    /// Every channel, those of a team for its members or where the team is
    /// public, and the user's own groups; neither teams nor discussions.
    fn listed_rooms(&self, text: &str) -> Option<Vec<Value>> {
        if !self.may_all(&["view-c-room"]) {
            return None;
        }
        let seen = |row: &&Row| {
            let (room, there) = (&row.room, row.sub.is_some());
            let of_team = || {
                let team = self.team(&room["teamId"]);
                team.is_some_and(|team| team.sub.is_some() || team.room["t"] == "c")
            };
            let open = room["t"] == "c" && (room["teamId"].is_null() || of_team());
            (open || (there && room["t"] == "p"))
                && room["teamMain"].is_null()
                && room["prid"].is_null()
                && called(room, text)
        };
        let of = |row: &Row| {
            let mut listed = pick(&row.room, &LISTED);
            if let Some(team) = self.team(&listed["teamId"]) {
                listed["belongsTo"] = team.room["name"].clone();
            }
            listed
        };
        Some(self.rows.iter().filter(seen).map(of).collect())
    }

    /// The public teams and the user's own, with the number of their other
    /// rooms. No permission is asked for.
    fn listed_teams(&self, text: &str) -> Vec<Value> {
        let seen = |row: &&Row| {
            row.room["teamMain"] == true && readable_team(row) && called(&row.room, text)
        };
        let of = |row: &Row| {
            let mut listed = pick(&row.room, &LISTED);
            let mine = |other: &&Row| {
                other.room["teamId"] == row.room["teamId"] && other.room["teamMain"].is_null()
            };
            let rooms = self.rows.iter().filter(mine).count();
            merge(&mut listed, &json!({"teamMain": true, "roomsCount": rooms}));
            listed
        };
        self.rows.iter().filter(seen).map(of).collect()
    }

    /// Everybody whose account is on, the user too. They were made a minute
    /// apart, in the order of the scene.
    fn listed_people(&self, text: &str, workspace: &str) -> Option<Vec<Value>> {
        if !self.may_all(&["view-outside-room", "view-d-room"]) {
            return None;
        }
        if workspace == "external" {
            return Some(vec![]);
        }
        let first = time("2026-12-01T08:00:00Z").unwrap_or_default();
        let of = |mut user: Value| {
            let place = self.people.iter().position(|p| user["_id"] == *p.user.id);
            let minutes = i64::try_from(place.unwrap_or_default()).unwrap_or_default();
            user["createdAt"] = json!(iso(first + TimeDelta::minutes(minutes)));
            let fields = ["_id", "username", "name", "bio", "createdAt", "avatarETag"];
            pick(&user, &fields)
        };
        Some(self.people_with(text).into_iter().map(of).collect())
    }

    /// Whether any room has exactly this name, one that the user may not see
    /// and an archived one too.
    fn name_exists(&self, r: &Request) -> Result<Value, Box<Reply>> {
        let Some(name) = r.query_param("roomName") else {
            return Err(invalid("must have required property 'roomName'"));
        };
        let exists = self.rows.iter().any(|row| row.room["name"] == name);
        Ok(json!({"exists": exists}))
    }
}

fn readable_team(row: &Row) -> bool {
    row.room["t"] == "c" || row.sub.is_some()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn names(rows: &[Value]) -> Vec<&str> {
        rows.iter().filter_map(|v| v["name"].as_str()).collect()
    }

    /// In the scenes who may look for rooms may look into them too.
    #[test]
    fn a_last_message_is_found_with_the_permission_alone() {
        let last = json!({"lastMessage": {"msg": "Hello"}});
        let world = World::with(vec![Row::channel("tea").room(&last).left()], false);
        world.allow(&[("view-outside-room", &["user"]), ("view-c-room", &["user"])]);
        let found = || world.lock().spot_rooms("tea").remove(0);
        assert!(found().get("lastMessage").is_none());
        world.allow(&[("preview-c-room", &["user"])]);
        assert_eq!(found()["lastMessage"]["msg"], "Hello");
    }

    /// Only `search` has a private team that Maya is not in, without rooms.
    #[test]
    fn the_directory_hides_a_private_team_and_its_channels() {
        let directory = |team: Row| {
            let shelf = Row::channel("shelf").room(&json!({"teamId": "t"})).left();
            let main = team.room(&json!({"teamId": "t", "teamMain": true}));
            let world = World::with(vec![main, shelf], false);
            world.allow(&[("view-c-room", &["user"])]);
            let state = world.lock();
            (state.listed_rooms("").unwrap(), state.listed_teams(""))
        };
        let (rooms, teams) = directory(Row::new("p", "vault", 3).left());
        assert_eq!((names(&rooms), names(&teams)), (vec![], vec![]));
        let in_it = Row::new("p", "vault", 3);
        for team in [in_it, Row::channel("vault").left()] {
            let (rooms, teams) = directory(team);
            assert_eq!(
                (names(&rooms), names(&teams)),
                (vec!["shelf"], vec!["vault"])
            );
            assert_eq!(rooms[0]["belongsTo"], "vault");
        }
    }
}
