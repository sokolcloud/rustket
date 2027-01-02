//! The end of the user's own account as Rocket.Chat 8.9.1 does it:
//! `users.deleteOwnAccount` (`api/v1/users.ts`,
//! `meteor-methods/users/deleteUserOwnAccount.ts`, `lib/users/deleteUser.ts`,
//! `lib/rooms/getRoomsWithSingleOwner.ts`, `relinquishRoomOwnerships.ts`) with
//! `Message_ErasureType` `Delete`. `writes` lists it, never with the secret.
//!
//! Afterwards every token of the user's is refused and no sign-in succeeds.
//! The server closes no socket for it: those that are there hear `userData`
//! with `removed` and stay until they end by themselves.
//!
//! Left out: the channels of a team whose main room goes, the discussions of a
//! room that goes, and the names of the group direct messages, which nobody is
//! left to see.

use rocketchat::e2e::sha256_hex;

use super::changes::{no, unfit};
use super::messages::refused;
use super::people::rank;
use super::profile::Told;
use super::*;

const METHOD: &str = "deleteUserOwnAccount";

/// What becomes of a room that the user is the last owner of, or alone in.
enum Fate {
    /// The member of this id owns it from then on.
    Owner(String),
    Removed,
}

impl World {
    pub(super) fn route_deletion(&self, mock: &MockRc) {
        let world = self.clone();
        mock.route_fn("POST", "/api/v1/users.deleteOwnAccount", move |r| {
            let mut state = world.lock();
            let told = match state.delete_account(&r.json()) {
                Ok(told) => told,
                Err(refusal) => return *refusal,
            };
            state.wrote(r, None);
            let reply = Reply::json(200, json!({"success": true}));
            world.echoed(&state, reply, move |state| state.tell_these(&told))
        });
    }
}

impl State {
    /// The checks in the server's order, then the end.
    fn delete_account(&mut self, sent: &Value) -> Result<Vec<Told>, Box<Reply>> {
        let misfits = |what: &str| Err(unfit("invalid-params", what));
        let Some(secret) = sent["password"].as_str() else {
            return misfits("must have required property 'password'");
        };
        let known = |key: &String| matches!(&**key, "password" | "confirmRelinquish");
        if !sent.as_object().is_some_and(|all| all.keys().all(known)) {
            return misfits("must NOT have additional properties");
        }
        let confirmed = &sent["confirmRelinquish"];
        if !confirmed.is_null() && !confirmed.is_boolean() {
            return misfits("must be boolean");
        }
        // Off where a server does not say so, unlike the other settings.
        if self.mock.setting("Accounts_AllowDeleteOwnAccount") != Some(json!(true)) {
            return Err(refused("error-not-allowed", "Not allowed").into());
        }
        if self.has_password() {
            let digest = secret.len() == 64 && secret.bytes().all(|b| b.is_ascii_hexdigit());
            if !digest || !self.guard.knows(secret) {
                return Err(no("error-invalid-password", "Invalid password", METHOD));
            }
        } else if secret.trim() != sha256_hex(self.people[0].user.username.as_bytes()) {
            return Err(no("error-invalid-username", "Invalid username", METHOD));
        }

        let fates: Vec<_> = (0..self.rows.len())
            .filter_map(|row| Some((row, self.fate(row)?)))
            .collect();
        if !fates.is_empty() && *confirmed != true {
            let names = |removed: bool| -> Vec<&Value> {
                let of = fates
                    .iter()
                    .filter(|(_, fate)| matches!(fate, Fate::Removed) == removed);
                let room = of.map(|(row, _)| &self.rows[*row].room);
                room.map(|room| match room["fname"].as_str() {
                    Some(name) if !name.is_empty() => &room["fname"],
                    _ => &room["name"],
                })
                .collect()
            };
            // The server's error has no text.
            let refusal = json!({"success": false, "error": "[user-last-owner]",
                                 "errorType": "user-last-owner",
                                 "details": {"shouldBeRemoved": names(true),
                                             "shouldChangeOwner": names(false)}});
            return Err(Reply::json(400, refusal).into());
        }
        Ok(self.end_account(&fates))
    }

    /// `getSubscribedRoomsForUserWithDetails`; `None`: the room stays as it
    /// is.
    fn fate(&self, row: usize) -> Option<Fate> {
        let Row {
            room, sub, others, ..
        } = &self.rows[row];
        let sub = sub.as_ref()?;
        if room["t"] == "d" {
            return None;
        }
        let public = room["t"] == "c";
        if rank(&sub["roles"]) != 0 {
            let alone = !public && others.is_empty();
            return alone.then_some(Fate::Removed);
        }
        if self.owners(row) != 1 {
            return None;
        }
        // The one who has been in the room for the longest: here the first.
        let there = |id: &str| {
            let mut all = self.people.iter();
            all.any(|p| p.user.id == *id && p.active && !p.missing)
        };
        let next = others.iter().find(|member| there(&member.user.id));
        match next {
            Some(member) => Some(Fate::Owner(member.user.id.to_string())),
            None => (!public).then_some(Fate::Removed),
        }
    }

    fn end_account(&mut self, fates: &[(usize, Fate)]) -> Vec<Told> {
        let mut told = vec![];
        for (row, fate) in fates {
            let Fate::Owner(id) = fate else {
                continue;
            };
            let mut others = self.rows[*row].others.iter_mut();
            if let Some(member) = others.find(|member| member.user.id == **id) {
                let mut roles = member.roles.as_array().cloned().unwrap_or_default();
                roles.push(json!("owner"));
                member.roles = json!(roles);
            }
        }
        // The rooms go without a word, their subscriptions with one.
        let me = self.people[0].user.clone();
        for (row, fate) in fates.iter().rev() {
            if matches!(fate, Fate::Removed) {
                told.extend(self.drop_row(*row));
            }
        }
        for row in (0..self.rows.len()).rev() {
            let room = &self.rows[row].room;
            let two = room["uids"].as_array().is_some_and(|all| all.len() <= 2);
            if room["t"] == "d" && two {
                told.extend(self.drop_row(row));
            }
        }
        for row in 0..self.rows.len() {
            self.rows[row].messages.retain(|m| m["u"]["_id"] != *me.id);
            self.rows[row].set_last();
            if self.rows[row].sub.is_some() {
                self.touch_room(row, &json!({}));
                let args = json!(["updated", in_event(&self.rows[row].room)]);
                told.push(self.to_me("rooms-changed", args));
                self.take_sub(row);
            }
        }
        let gone = json!([{"userId": me.id, "messageErasureType": "Delete"}]);
        told.push(("stream-notify-logged", "Users:Deleted".to_owned(), gone));
        let change = json!([{"type": "removed", "id": me.id}]);
        told.push(self.to_me("userData", change));

        self.mock.accept_token(false);
        self.tokens.clear();
        let refusal = Reply::fixture(401, "login_unauthorized.json");
        self.mock.route("POST", "/api/v1/login", refusal);
        told
    }

    fn drop_row(&mut self, row: usize) -> Option<Told> {
        let sub = self.rows.remove(row).sub?;
        let args = json!(["removed", in_event(&sub)]);
        Some(self.to_me("subscriptions-changed", args))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::rows::{INES, LEO, MAYA, What, message};

    fn world(rows: Vec<Row>) -> World {
        let start = Start {
            me: MAYA,
            record: json!({"roles": ["user"]}),
            others: vec![LEO, INES],
            rows,
            statuses: vec![],
            looks: vec![],
            special_names: false,
            clock: None,
        };
        World::install(&MockRc::start(), start)
    }

    fn fate(row: Row, (off, missing): (&[User], &[User])) -> Option<String> {
        let world = world(vec![row]);
        world.deactivate(off);
        world.vanish(missing);
        let fate = world.lock().fate(0);
        fate.map(|fate| match fate {
            Fate::Owner(id) => id,
            Fate::Removed => "removed".into(),
        })
    }

    /// In the scenes everybody who could be next can be.
    #[test]
    fn the_next_owner_is_there_and_active() {
        let owned = |t: &str| {
            let row = Row::new(t, "shelf", 3).sub(&json!({"roles": ["owner"]}));
            row.with(&[(LEO, &[]), (INES, &["moderator"])])
        };
        let of = |t: &str, off: &[User], missing: &[User]| fate(owned(t), (off, missing));
        assert_eq!(of("c", &[], &[]).unwrap(), LEO.id);
        assert_eq!(of("c", &[LEO], &[]).unwrap(), INES.id);
        assert_eq!(of("c", &[], &[LEO]).unwrap(), INES.id);
        assert_eq!(of("p", &[LEO], &[INES]).unwrap(), "removed");
        assert_eq!(of("c", &[LEO], &[INES]), None);
    }

    /// Alone in it, with a role or without.
    #[test]
    fn a_public_room_stays_without_anybody() {
        for roles in [json!(["owner"]), Value::Null] {
            let of = |t: &str| {
                let row = Row::new(t, "shelf", 1).sub(&json!({"roles": roles}));
                fate(row, (&[], &[]))
            };
            assert_eq!(of("p").unwrap(), "removed", "{roles}");
            assert_eq!(of("c"), None, "{roles}");
        }
    }

    /// Nobody is left to ask for them from outside.
    #[test]
    fn the_messages_go_with_the_account() {
        let of = |id: &str, from: &User| {
            let at = "2026-12-21T05:00:00.000Z";
            message(id, "demo-shelf", from, at, &What::Text("x"))
        };
        let all = vec![of("one", &LEO), of("two", &MAYA)];
        let world = world(vec![Row::channel("shelf").holds(all, None)]);
        let mut state = world.lock();
        state.end_account(&[]);
        let row = &state.rows[0];
        let left: Vec<_> = row.messages.iter().map(|m| &m["_id"]).collect();
        assert_eq!(left, ["one"]);
        assert_eq!(row.room["lastMessage"]["_id"], "one");
        assert!(row.sub.is_none());
    }
}
