//! People added to a room and links to it as Rocket.Chat 8.9.1 does it:
//! `channels.invite`, `groups.invite` (`api/v1/channels.ts`,
//! `api/v1/groups.ts`, `meteor-methods/rooms/addUsersToRoom.ts`,
//! `lib/rooms/addUserToRoom.ts`) and `findOrCreateInvite`
//! (`lib/rooms/invites/findOrCreateInvite.ts`). `writes` lists them.
//!
//! The address of a link is this server's own, as with
//! `Accounts_Registration_InviteUrlType` `direct`; no page stands there.
//!
//! Left out: the others of a list with somebody who is banned, whom the server
//! adds although it refuses the request; the event `updateInvites`; the use of
//! a link.

use super::changes::{Kind, News, Outcome, coerced, no, unfit};
use super::messages::{refused, thrown};
use super::people::{INVALID_ROOM, NOT_ALLOWED, done, says};
use super::*;

const METHOD: &str = "addUsersToRoom";
const DAYS: [i64; 5] = [0, 1, 7, 15, 30];
const USES: [i64; 7] = [0, 1, 5, 10, 25, 50, 100];

/// The body of an invitation as its schema makes it, by the one place for a
/// room that it may have, or what the schema says.
fn shaped(sent: &Value, rooms: &[&str], group: bool) -> Result<Value, &'static str> {
    let lists: &[&str] = if group {
        &["userIds", "usernames"]
    } else {
        &[]
    };
    let users = ["userId", "username", "user"];
    let known = |key: &str| rooms.contains(&key) || lists.contains(&key) || users.contains(&key);
    let mut all = sent.as_object().cloned().unwrap_or_default();
    if !all.keys().all(|key| known(key)) {
        return Err("must NOT have additional properties");
    }
    for (key, value) in &mut all {
        if value.is_null() && !rooms.contains(&&**key) {
            continue;
        }
        *value = if lists.contains(&&**key) {
            let all = value.as_array().ok_or("must be array")?;
            let all: Result<Vec<_>, _> = all.iter().map(|v| coerced(v, Kind::Text)).collect();
            json!(all?)
        } else {
            coerced(value, Kind::Text)?
        };
    }
    Ok(json!(all))
}

/// The body by the schema of the route: of a group by exactly one of its two,
/// whose complaints stand together.
fn schema(sent: &Value, group: bool) -> Result<Value, String> {
    const ROOMS: [&str; 2] = ["roomId", "roomName"];
    let missing = |key: &str| format!("must have required property '{key}'");
    if !group {
        if ROOMS.iter().all(|key| sent.get(*key).is_none()) {
            let both = ROOMS.map(missing).join("\n ");
            return Err(format!("{both}\n must match a schema in anyOf"));
        }
        return shaped(sent, &ROOMS, false).map_err(str::to_owned);
    }
    let mut said = vec![];
    for key in ROOMS {
        if sent.get(key).is_none() {
            said.push(missing(key));
            continue;
        }
        match shaped(sent, &[key], true) {
            Ok(body) => return Ok(body),
            Err(what) => said.push(what.to_owned()),
        }
    }
    let said = said.join("\n ");
    Err(format!("{said}\n must match exactly one schema in oneOf"))
}

impl World {
    pub(super) fn route_inviting(&self, mock: &MockRc) {
        for (name, group) in [("channels.invite", false), ("groups.invite", true)] {
            let world = self.clone();
            mock.route_fn("POST", &format!("/api/v1/{name}"), move |r| {
                let writes: fn(&mut State) -> &mut _ = |state| &mut state.writes;
                world.change(r, writes, |state| state.invite(&r.json(), group))
            });
        }
        let world = self.clone();
        mock.route_fn("POST", "/api/v1/findOrCreateInvite", move |r| {
            let mut state = world.lock();
            match state.invite_link(&r.json()) {
                Ok(mut invite) => {
                    state.wrote(r, None);
                    invite["success"] = json!(true);
                    Reply::json(200, invite)
                }
                Err(refusal) => *refusal,
            }
        });
    }
}

impl State {
    /// `getUserListFromParams`: a name that nobody has is left out without a
    /// word.
    fn invited(&self, sent: &Value) -> Result<Vec<User>, Box<Reply>> {
        let given = |key: &str| sent[key].as_str().filter(|v| !v.is_empty());
        let one = given("userId").or(given("username")).or(given("user"));
        let list = sent["userIds"].as_array().or(sent["usernames"].as_array());
        let all = list.into_iter().flatten().filter_map(Value::as_str);
        let all: Vec<&str> = all.filter(|v| !v.is_empty()).chain(one).collect();
        if all.is_empty() {
            let text = "Please provide \"userId\" or \"username\" or \"userIds\" or \"usernames\" \
                        as param";
            return Err(refused("error-users-params-not-provided", text).into());
        }
        // One kind for all: with an id anywhere the names count as ids too.
        let by_id = sent["userIds"].is_array() || given("userId").is_some();
        let asked = |user: &User| {
            let mut all = all.iter();
            if by_id {
                all.any(|id| user.id == **id)
            } else {
                all.any(|name| self.user_called(name).is_some_and(|u| u.id == user.id))
            }
        };
        let there = self.people.iter().filter(|p| !p.missing);
        let found = there.map(|p| &p.user).filter(|user| asked(user));
        Ok(found.cloned().collect())
    }

    /// Whether the user may add somebody to the room.
    fn may_invite(&self, row: usize) -> bool {
        let Row { room, sub, .. } = &self.rows[row];
        let any = match room["t"].as_str() {
            Some("c") => "add-user-to-any-c-room",
            _ => "add-user-to-any-p-room",
        };
        (sub.is_some() && self.may("add-user-to-joined-room", row))
            || self.may_as(any, &self.record)
    }

    fn invite(&mut self, sent: &Value, group: bool) -> Outcome {
        let sent = &schema(sent, group).map_err(|what| unfit("invalid-params", &what))?;
        let name = &sent["roomName"];
        let named = || self.rows.iter().find(|row| row.room["name"] == *name);
        let of = if name.is_string() && !sent["roomId"].is_string() {
            json!({"roomId": named().map_or("", Row::rid)})
        } else {
            sent.clone()
        };
        let row = if group {
            self.typed_room(&of, true)?
        } else {
            self.room_of(&of, false)?
        };
        let users = self.invited(sent)?;
        if users.is_empty() {
            if group {
                let text = "Cannot invite if no valid users are provided";
                return Err(refused("error-empty-invite-list", text).into());
            }
            // The text stands where the kind does.
            let refusal = json!({"success": false, "error": "invalid-user-invite-list",
                                 "errorType": "Cannot invite if no users are provided"});
            return Err(Reply::json(400, refusal).into());
        }
        if !self.may_invite(row) {
            return Err(says(NOT_ALLOWED, METHOD));
        }
        let banned = &self.rows[row].banned;
        if users
            .iter()
            .any(|user| banned.iter().any(|id| user.id == **id))
        {
            let text = "User is banned from this room";
            return Err(no("error-user-is-banned", text, METHOD));
        }
        let rid = self.rows[row].rid().to_owned();
        let me = self.people[0].user.clone();
        let mut news = vec![];
        for user in &users {
            if self.roles(row, &user.id).is_none() {
                news.extend(self.add_member(row, user, &me));
                continue;
            }
            let (name, rest) = (format!("@{}", user.username), " is already in here.");
            let plain = |text: &str| json!({"type": "PLAIN_TEXT", "value": text});
            let line = [
                json!({"type": "INLINE_CODE", "value": plain(&name)}),
                plain(rest),
            ];
            let md = json!([{"type": "PARAGRAPH", "value": line}]);
            self.notice(&rid, &format!("`{name}`{rest}"), md);
        }
        let key = if group { "group" } else { "channel" };
        done(json!({key: self.rows[row].room}), &rid, news)
    }

    /// `addUserToRoom`: somebody else is in the room from now on; `by` added
    /// them.
    pub(super) fn add_member(&mut self, row: usize, user: &User, by: &User) -> Vec<News> {
        let member = crate::rows::Member {
            user: user.clone(),
            roles: Value::Null,
        };
        let r = &mut self.rows[row];
        r.others.push(member);
        let count = r.room["usersCount"].as_u64().unwrap_or(0) + 1;
        let t = if r.room["teamMain"] == true {
            "added-user-to-team"
        } else {
            "au"
        };
        self.touch_room(row, &json!({"usersCount": count}));
        self.room_line(row, by, (t, &user.username))
    }

    /// The link, one that is there already for the same arguments.
    fn invite_link(&mut self, sent: &Value) -> Result<Value, Box<Reply>> {
        const METHOD: &str = "findOrCreateInvite";
        let misfits = |what: &str| unfit("invalid-params", what);
        for key in ["rid", "days", "maxUses"] {
            if sent.get(key).is_none() {
                return Err(misfits(&format!("must have required property '{key}'")));
            }
        }
        let known = |key: &String| matches!(&**key, "rid" | "days" | "maxUses");
        if !sent.as_object().is_some_and(|all| all.keys().all(known)) {
            return Err(misfits("must NOT have additional properties"));
        }
        let of = |key: &str, kind| coerced(&sent[key], kind).map_err(misfits);
        let rid = of("rid", Kind::Text)?;
        let rid = rid.as_str().unwrap_or_default();
        let (days, uses) = (of("days", Kind::Integer)?, of("maxUses", Kind::Integer)?);
        if rid.is_empty() {
            let details = json!({"method": METHOD, "field": "rid"});
            let text = "The field rid is required";
            return Err(thrown("error-the-field-is-required", text, details).into());
        }
        let row = self.rows.iter().position(|row| row.rid() == rid);
        let may = match row {
            Some(row) => self.may("create-invite-links", row),
            None => self.may_as("create-invite-links", &self.record),
        };
        if !may {
            let refusal = json!({"success": false, "error": "[not_authorized]",
                                 "errorType": "not_authorized"});
            return Err(Reply::json(400, refusal).into());
        }
        let Some(row) = row.filter(|row| self.rows[*row].sub.is_some()) else {
            let (kind, _) = INVALID_ROOM;
            let details = json!({"method": METHOD, "field": "rid"});
            let text = "The rid field is invalid";
            return Err(thrown(kind, text, details).into());
        };
        if self.rows[row].room["t"] == "d" {
            let text = "Cannot create invite links for this room type";
            return Err(no("error-room-type-not-allowed", text, METHOD));
        }
        if !DAYS.iter().any(|known| days == *known) {
            let text = "Invite should expire in 1, 7, 15 or 30 days, or send 0 to never expire.";
            return Err(refused("invalid-number-of-days", text).into());
        }
        if !USES.iter().any(|known| uses == *known) {
            let text = "Invite should be valid for 1, 5, 10, 25, 50, 100 or infinite (0) uses.";
            return Err(refused("invalid-number-of-uses", text).into());
        }
        // By the machine's clock, as the app's.
        let now = Utc::now();
        let good = |invite: &&Value| {
            let until = invite["expires"].as_str().and_then(time);
            invite["rid"] == rid
                && invite["days"] == days
                && invite["maxUses"] == uses
                && until.is_none_or(|until| until > now)
        };
        if let Some(invite) = self.invites.iter().find(good) {
            return Ok(invite.clone());
        }
        let id = format!("Dm{:04}", self.next());
        let until = days.as_i64().filter(|days| *days > 0);
        let until = until.map(|days| iso(now + TimeDelta::days(days)));
        let invite = json!({
            "_id": id, "days": days, "maxUses": uses, "rid": rid,
            "userId": self.people[0].user.id, "createdAt": iso(now), "expires": until,
            "url": format!("{}/invite/{id}", self.mock.url()), "uses": 0, "_updatedAt": iso(now),
        });
        self.invites.push(invite.clone());
        Ok(invite)
    }

    /// The person of a `user` whom another client adds to the room.
    pub(super) fn to_add(&self, row: usize, r: &Request) -> Result<User, Refused> {
        let user = &self.people[self.named(r)?].user;
        if self.roles(row, &user.id).is_some() {
            return Err("user is in the room already");
        }
        Ok(user.clone())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// The links expire by the machine's clock, which no test moves.
    #[test]
    fn an_expired_link_is_not_given_again() {
        let world = World::with(vec![Row::channel("shelf")], false);
        world.allow(&[("create-invite-links", &["user"])]);
        let mut state = world.lock();
        let mut link = || {
            let sent = json!({"rid": "demo-shelf", "days": 1, "maxUses": 0});
            state.invite_link(&sent).ok().unwrap()["_id"].clone()
        };
        let first = link();
        assert_eq!(link(), first);
        state.invites[0]["expires"] = json!(iso(Utc::now() - TimeDelta::seconds(1)));
        let sent = json!({"rid": "demo-shelf", "days": 1, "maxUses": 0});
        assert_ne!(state.invite_link(&sent).ok().unwrap()["_id"], first);
    }

    /// Nobody in the scenes has these permissions.
    #[test]
    fn a_permission_adds_to_any_room_of_its_type() {
        for (permission, expected) in [
            ("add-user-to-joined-room", [false; 2]),
            ("add-user-to-any-c-room", [true, false]),
            ("add-user-to-any-p-room", [false, true]),
        ] {
            let group = Row::new("p", "shed", 3).left();
            let world = World::with(vec![Row::channel("shelf").left(), group], false);
            // Those of the captured list come first.
            world.lock().permissions.clear();
            world.allow(&[(permission, &["user"])]);
            let may = [0, 1].map(|row| world.lock().may_invite(row));
            assert_eq!(may, expected, "{permission}");
        }
    }
}
