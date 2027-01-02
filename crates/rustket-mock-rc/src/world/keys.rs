//! End-to-end encryption as Rocket.Chat 8.9.1 has it on the server: `e2e.*`
//! and `users.resetE2EKey` (`api/v1/e2e.ts`, `api/v1/users.ts`,
//! `lib/e2e/functions`, `lib/2fa/code`), what the mock says of a send, an edit
//! and a file that came sealed or readable, and the controls of the keys. Only
//! a scene with keys has any of it.
//!
//! The other members have clients that are always there: who is given a key
//! has it at once, and the user is offered the rooms' keys as soon as there is
//! a public key to seal them for. Left out: the lock and the limit of 50
//! waiting users, and other people's own resets.

use std::time::Duration;

use rocketchat::e2e::{AttachmentEncryption, FileKey, RoomKey, encrypt_v2, sha256_hex};

use super::files::Raw;
use super::messages::{param, readable, refused, thrown};
use super::*;
use crate::answers::failure;
use crate::keys::{self, Keyed, Pair, first_pair, second_pair};

/// The most keys that `oldRoomKeys` holds.
const OLD: usize = 10;
/// The fields of a subscription that go with the user's keys.
const OF_USER: [&str; 3] = ["E2EKey", "E2ESuggestedKey", "oldRoomKeys"];
/// How long the answer of a reset comes after the end of the sockets.
const CLOSING: Duration = Duration::from_millis(50);
const WAITING: &str = "usersWaitingForE2EKeys";
/// The parts of a sealed content.
const ENVELOPE: [&str; 4] = ["algorithm", "kid", "iv", "ciphertext"];
/// How a client names the type of a sealed file.
const HIDDEN_TYPE: &str = "application/octet-stream";
pub(super) const TWO_FACTOR: &str = "Accounts_TwoFactorAuthentication_Enabled";

/// The keys of one room.
struct Ring {
    rid: String,
    /// Those the mock has, the newest last.
    known: Vec<RoomKey>,
    /// Who else has the room's key, by id.
    has: Vec<String>,
    /// The user gets it at a command only.
    later: bool,
}

pub(super) struct Keys {
    /// `None`: the user has none.
    pair: Option<Pair>,
    /// The public keys of the others who have one.
    others: Vec<(User, String)>,
    rings: Vec<Ring>,
    /// The number of the last room key that the mock made.
    made: u8,
    /// What came readable into an encrypted room: sends, edits, files.
    plain: [u32; 3],
}

/// The places of [`Keys::plain`].
const SENDS: usize = 0;
const EDITS: usize = 1;
const FILES: usize = 2;

/// The answer of a request and the rooms to tell of.
type Done = Result<(Value, Vec<usize>), Box<Reply>>;
type Act = fn(&mut State, &Value) -> Done;
type Read = fn(&State, &Request) -> Reply;

const ACTS: [(&str, Act); 8] = [
    ("requestSubscriptionKeys", |_, _| Ok((json!({}), vec![]))),
    ("setUserPublicAndPrivateKeys", State::set_pair),
    ("setRoomKeyID", State::set_room_key_id),
    ("updateGroupKey", State::update_group_key),
    ("provideUsersSuggestedGroupKeys", State::provide_keys),
    ("acceptSuggestedGroupKey", |state, sent| {
        state.take_offer(sent, true)
    }),
    ("rejectSuggestedGroupKey", |state, sent| {
        state.take_offer(sent, false)
    }),
    ("resetRoomKey", State::reset_room_key),
];

/// How the user gets the key of a room.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    /// Another member's client offers it.
    Offer,
    Set,
}

fn asked<'a>(sent: &'a Value, name: &str) -> Result<&'a str, Box<Reply>> {
    super::changes::asked(sent, name)
}

fn no(kind: &str, text: &str, method: &str) -> Box<Reply> {
    thrown(kind, text, json!({"method": format!("e2e.{method}")})).into()
}

/// The modulus tells one public key from another, however it is written.
fn same_public(a: &str, b: &str) -> bool {
    let n = |jwk: &str| {
        let jwk: Value = serde_json::from_str(jwk).unwrap_or_default();
        jwk["n"].as_str().map(str::to_owned)
    };
    n(a).is_some() && n(a) == n(b)
}

/// The name a client gives an encrypted file: 64 hex digits.
fn is_hidden_name(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Whether `sent` is a message or an edit whose content is sealed.
fn sealed(sent: &Value) -> bool {
    sent["content"]["ciphertext"].is_string()
}

/// Whether `sent` has anything in a field that is not one of `names`.
fn beside(sent: &Value, names: &[&str]) -> bool {
    let empty = |v: &Value| match v {
        Value::Null => true,
        Value::String(text) => text.is_empty(),
        Value::Array(all) => all.is_empty(),
        Value::Object(all) => all.is_empty(),
        _ => false,
    };
    let mut all = sent.as_object().into_iter().flatten();
    all.any(|(name, v)| !names.contains(&name.as_str()) && !empty(v))
}

/// Takes the sealed parts out of `content`: a short word can stand in them by
/// chance.
fn without_sealed(content: &mut Value) {
    if let Some(content) = content.as_object_mut() {
        content.retain(|name, _| !ENVELOPE.contains(&name.as_str()));
    }
}

/// The strings in `v`, a line each.
fn strings(v: &Value, into: &mut String) {
    match v {
        Value::String(text) => {
            into.push_str(text);
            into.push('\n');
        }
        Value::Array(all) => all.iter().for_each(|v| strings(v, into)),
        Value::Object(all) => all.values().for_each(|v| strings(v, into)),
        _ => {}
    }
}

/// `text` as it can stand in a request: as it is, in a JSON string, in an
/// address.
fn stands(all: &str, text: &str) -> bool {
    let in_json = json!(text).to_string();
    let in_json = in_json.trim_matches('"');
    let in_url: String = form_urlencoded::byte_serialize(text.as_bytes()).collect();
    let in_path = in_url.replace('+', "%20");
    !text.is_empty()
        && [text, in_json, &in_url, &in_path]
            .iter()
            .any(|t| all.contains(*t))
}

/// Adds `what` to the list of what stood readable in an upload's requests.
fn add(readable: &mut Vec<&'static str>, what: &'static str, stood: bool) {
    if stood && !readable.contains(&what) {
        readable.push(what);
    }
}

/// The SHA-256 that the sender gives of a file's readable bytes.
fn hash_of(about: &Value) -> Option<&str> {
    about["hashes"]["sha256"].as_str()
}

/// The opened bytes of a file: their SHA-256, and whether it is the one that
/// the sender gave; without one nothing shows that they are right.
fn inspect(bytes: &[u8], about: &Value) -> Option<(String, bool)> {
    let encryption: AttachmentEncryption =
        serde_json::from_value(about["encryption"].clone()).ok()?;
    let mut bytes = bytes.to_vec();
    FileKey::from_attachment(&encryption)
        .ok()?
        .apply(&mut bytes);
    let sha256 = sha256_hex(&bytes);
    let same = hash_of(about).is_some_and(|said| said.eq_ignore_ascii_case(&sha256));
    Some((sha256, same))
}

impl World {
    /// Gives the scene its keys: `pair` is the user's, who has the keys of the
    /// rooms then.
    pub fn install_keys(&self, mock: &MockRc, pair: Option<Pair>, keyed: Vec<Keyed>) {
        let mut state = self.lock();
        let rings = keyed.into_iter().map(|one| {
            let others = state.room(&one.rid).map(|row| &row.others);
            let has = others.into_iter().flatten().map(|m| m.user.id.to_string());
            Ring {
                has: has.collect(),
                rid: one.rid,
                known: vec![one.key],
                later: one.later,
            }
        });
        let rings: Vec<_> = rings.collect();
        state.keys = Some(Keys {
            pair,
            others: keys::others(),
            made: rings.len() as u8,
            rings,
            plain: [0; 3],
        });
        for row in 0..state.rows.len() {
            if !state.ring(row).is_some_and(|ring| ring.later) {
                state.give(row, Way::Set);
            }
        }
        for row in 0..state.rows.len() {
            let has = state.has_key(row);
            state.wait(row, has);
        }
        drop(state);

        for (name, act) in ACTS {
            let world = self.clone();
            mock.route_fn("POST", &format!("/api/v1/e2e.{name}"), move |r| {
                let mut state = world.lock();
                let (mut answer, told) = match act(&mut state, &r.json()) {
                    Ok(done) => done,
                    Err(refusal) => return *refusal,
                };
                state.wrote(r, None);
                answer["success"] = json!(true);
                // By their ids: a room can go before the answer is out.
                let rids = told.iter().map(|row| state.rows[*row].rid().to_owned());
                let rids: Vec<_> = rids.collect();
                let world = world.clone();
                Reply::json(200, answer).then(move || {
                    let state = world.lock();
                    let row = |rid: &String| state.rows.iter().position(|row| row.rid() == rid);
                    let told: Vec<_> = rids.iter().filter_map(row).collect();
                    state.tell_keys(&told);
                })
            });
        }
        let reads: [(&str, Read); 3] = [
            ("fetchMyKeys", State::my_keys),
            ("getUsersOfRoomWithoutKey", State::without_key),
            ("fetchUsersWaitingForGroupKey", State::waiting),
        ];
        for (name, read) in reads {
            let world = self.clone();
            mock.route_fn("GET", &format!("/api/v1/e2e.{name}"), move |r| {
                read(&world.lock(), r)
            });
        }
        let world = self.clone();
        mock.route_fn("POST", "/api/v1/users.resetE2EKey", move |r| world.reset(r));
    }

    /// `users.resetE2EKey`. The sessions end before the answer is out.
    fn reset(&self, r: &Request) -> Reply {
        let mut state = self.lock();
        if state.keys.is_none() {
            return Reply::not_found();
        }
        if state.is_on(TWO_FACTOR)
            && let Some(refusal) = state.guard.of_call(&state.people[0].user.username, r)
        {
            return refusal;
        }
        let sent = r.json();
        if ["userId", "username", "user"]
            .iter()
            .any(|key| !sent[*key].is_null())
        {
            return refused("error-not-allowed", "Not allowed");
        }
        state.forget_keys();
        state.end_sessions();
        // The sockets are closed first on the server, too.
        Reply::json(200, json!({"success": true})).no_sooner(Instant::now() + CLOSING)
    }

    /// `POST /__mock/keys`: what the user does to their keys in another client.
    pub fn change_keys(&self, r: &Request) -> Result<Value, Refused> {
        match param(r, "do").as_deref() {
            Some("password") => {
                let password = param(r, "value").ok_or("value must be the new password")?;
                let (uid, pair) = {
                    let state = self.lock();
                    let pair = state.keys()?.pair.clone();
                    (state.people[0].user.id.clone(), pair)
                };
                let pair = pair.ok_or("the user has no keys")?;
                let private = pair.private.as_deref();
                let private = private.ok_or("the mock does not have this private key")?;
                let backup = encrypt_v2(private, &password, &uid)
                    .map_err(|_| "value must be printable ASCII")?;
                self.lock().keys_mut()?.pair = Some(Pair { backup, ..pair });
                Ok(json!({}))
            }
            Some("reset") => {
                let mut state = self.lock();
                state.keys()?;
                state.forget_keys();
                state.end_sessions();
                Ok(json!({}))
            }
            Some("pair") => {
                let mut state = self.lock();
                state.keys()?;
                state.forget_keys();
                let (pair, password) = second_pair();
                state.keys_mut()?.pair = Some(pair);
                state.offer_all();
                state.end_sessions();
                Ok(json!({"password": password}))
            }
            _ => Err("do must be password, reset or pair"),
        }
    }

    /// `POST /__mock/roomKey`: what another member's client does with the key
    /// of a room, or of every room that has one for the user.
    pub fn change_room_key(&self, r: &Request) -> Result<Value, Refused> {
        let mut state = self.lock();
        state.keys()?;
        let how = param(r, "how");
        let way = match how.as_deref() {
            Some("offer") => Some(Way::Offer),
            Some("set") => Some(Way::Set),
            Some("change") => None,
            _ => return Err("how must be offer, set or change"),
        };
        let one = match param(r, "rid") {
            Some(rid) => {
                let mut all = state.rows.iter();
                let row = all.position(|row| row.rid() == rid && row.sub.is_some());
                let row = row.filter(|row| state.key_of(*row).is_some());
                Some(row.ok_or("rid must be an encrypted room whose key the mock has")?)
            }
            None => None,
        };
        let Some(way) = way else {
            let row = one.ok_or("rid must be the room whose key is changed")?;
            let kid = state.renew(row)?;
            state.tell_keys(&[row]);
            return Ok(json!({"kid": kid}));
        };
        if state.keys()?.pair.is_none() {
            return Err("the user has no keys");
        }
        let rows = one.map_or(0..state.rows.len(), |row| row..row + 1);
        let given: Vec<_> = rows.filter(|row| state.give(*row, way)).collect();
        for row in &given {
            if let Some(ring) = state.ring_mut(*row) {
                ring.later = false;
            }
        }
        state.tell_keys(&given);
        let rids: Vec<_> = given.iter().map(|row| state.rows[*row].rid()).collect();
        Ok(json!({"rooms": rids}))
    }

    /// `POST /__mock/factor`: the second factor of the user from now on.
    pub fn set_factor(&self, r: &Request) -> Result<Value, Refused> {
        let mut state = self.lock();
        let value = param(r, "value").unwrap_or_default();
        let (app, mail) = match value.as_str() {
            "none" | "password" => (false, false),
            "app" => (true, false),
            "mail" => (false, true),
            _ => return Err("value must be none, password, app or mail"),
        };
        if mail && !state.has_verified_email() {
            return Err("a code by mail needs an address that is verified");
        }
        state.guard.set(app, mail);
        // Without a method of the user's own the server asks for the password,
        // unless second factors are off for all.
        let on = json!(value != "none");
        if state.mock.setting(TWO_FACTOR).as_ref() != Some(&on) {
            state.mock.set_setting(TWO_FACTOR, on.clone());
            let args = json!(["updated", {"_id": TWO_FACTOR, "value": on}]);
            state
                .mock
                .stream("stream-notify-all", "public-settings-changed", args);
        }
        let services = &mut state.record["services"];
        services["totp"] = json!({"enabled": app});
        services["email2fa"] = json!({"enabled": mail});
        let id = &state.people[0].user.id;
        let diff = json!({"services.totp.enabled": app, "services.email2fa.enabled": mail});
        let change = json!({"type": "updated", "id": id, "diff": diff, "unset": {}});
        state.tell("userData", json!([change]));
        Ok(json!({}))
    }

    /// `GET /__mock/plain`: how much came readable into a room that was
    /// encrypted then.
    pub fn plain(&self) -> Value {
        let state = self.lock();
        let [sends, edits, files] = state.keys.as_ref().map_or([0; 3], |keys| keys.plain);
        json!({"sends": sends, "edits": edits, "files": files})
    }
}

/// The keys.
impl State {
    fn keys(&self) -> Result<&Keys, Refused> {
        self.keys.as_ref().ok_or("this scene has no keys")
    }

    fn keys_mut(&mut self) -> Result<&mut Keys, Refused> {
        self.keys.as_mut().ok_or("this scene has no keys")
    }

    fn ring(&self, row: usize) -> Option<&Ring> {
        let rid = self.rows[row].rid();
        let mut all = self.keys.as_ref()?.rings.iter();
        all.find(|ring| ring.rid == rid)
    }

    fn ring_mut(&mut self, row: usize) -> Option<&mut Ring> {
        let rid = self.rows[row].rid();
        let mut all = self.keys.as_mut()?.rings.iter_mut();
        all.find(|ring| ring.rid == rid)
    }

    /// The room's key; `None`: the mock does not have it, or the room is not
    /// encrypted now.
    pub(super) fn key_of(&self, row: usize) -> Option<RoomKey> {
        let room = &self.rows[row].room;
        let kid = room["e2eKeyId"]
            .as_str()
            .filter(|_| room["encrypted"] == true)?;
        let known = &self.ring(row)?.known;
        known.iter().find(|key| key.kid == kid).cloned()
    }

    /// Every key of the room that the mock has.
    pub(super) fn known(&self, rid: &str) -> &[RoomKey] {
        let mut all = self.keys.iter().flat_map(|keys| &keys.rings);
        all.find(|ring| ring.rid == rid)
            .map_or(&[], |ring| &ring.known)
    }

    fn has_key(&self, row: usize) -> bool {
        let sub = self.rows[row].sub.as_ref();
        sub.is_some_and(|sub| sub["E2EKey"].is_string())
    }

    /// Gives the user the room's key and the ones before it; whether there was
    /// something to give.
    fn give(&mut self, row: usize, way: Way) -> bool {
        let (Some(key), Some(ring)) = (self.key_of(row), self.ring(row)) else {
            return false;
        };
        let pair = self.keys.as_ref().and_then(|keys| keys.pair.as_ref());
        let Some(pair) = pair.filter(|_| self.rows[row].sub.is_some() && !self.has_key(row)) else {
            return false;
        };
        let Some(wrapped) = pair.wrap(&key) else {
            return false;
        };
        let ts = &self.rows[row].room["ts"];
        let old = ring.known.iter().rev().filter(|old| old.kid != key.kid);
        let old = old.filter_map(|old| {
            Some(json!({"e2eKeyId": old.kid, "ts": ts, "E2EKey": pair.wrap(old)?}))
        });
        let old: Vec<_> = old.take(OLD).collect();
        let (name, before) = match way {
            Way::Offer => ("E2ESuggestedKey", "suggestedOldRoomKeys"),
            Way::Set => ("E2EKey", "oldRoomKeys"),
        };
        let mut change = json!({});
        change[name] = json!(wrapped);
        let sub = self.rows[row].sub.as_ref();
        if !old.is_empty() && sub.is_some_and(|sub| sub["oldRoomKeys"].is_null()) {
            change[before] = json!(old);
        }
        self.update_sub(row, &change);
        self.wait(row, true);
        true
    }

    /// The rooms whose keys others give to somebody new, but for the one that
    /// waits for its command.
    fn offer_all(&mut self) -> Vec<usize> {
        let rows = 0..self.rows.len();
        let offers = |state: &Self, row: usize| {
            state
                .ring(row)
                .is_some_and(|ring| !ring.later && !ring.has.is_empty())
        };
        rows.filter(|row| offers(self, *row) && self.give(*row, Way::Offer))
            .collect()
    }

    /// Whether the user waits for the key of an encrypted room; `has`: not any
    /// more. An empty list goes from the room then
    /// (`removeUsersFromE2EEQueueByRoomId`).
    fn wait(&mut self, row: usize, has: bool) {
        let me = self.people[0].user.id.clone();
        let there = self.keys.as_ref().is_some_and(|keys| keys.pair.is_some());
        let room = &self.rows[row].room;
        let mut all = room[WAITING].as_array().cloned().unwrap_or_default();
        let before = all.len();
        all.retain(|one| one["userId"] != *me);
        let waits = !has && there && room["e2eKeyId"].is_string() && self.ring(row).is_some();
        let ends = has && all.is_empty() && room[WAITING].is_array();
        if !waits && !ends && all.len() == before {
            return;
        }
        let now = iso(self.now());
        if ends {
            let room = &mut self.rows[row].room;
            room.as_object_mut().map(|room| room.remove(WAITING));
            room["_updatedAt"] = json!(now);
            return;
        }
        if waits {
            all.push(json!({"userId": me, "ts": now}));
        }
        merge(
            &mut self.rows[row].room,
            &json!({WAITING: all, "_updatedAt": now}),
        );
    }

    /// Takes these fields from the user's subscription.
    fn drop_of_sub(&mut self, row: usize, names: &[&str]) -> bool {
        let sub = self.rows[row].sub.as_mut().and_then(Value::as_object_mut);
        let had = sub.is_some_and(|sub| {
            names
                .iter()
                .filter(|name| sub.remove(**name).is_some())
                .count()
                > 0
        });
        if had {
            self.update_sub(row, &json!({}));
        }
        had
    }

    /// The user has no keys any more and waits for none; a list that is empty
    /// then stays (`removeUserFromE2EEQueue`).
    fn forget_keys(&mut self) {
        if let Some(keys) = &mut self.keys {
            keys.pair = None;
        }
        let me = self.people[0].user.id.clone();
        for row in 0..self.rows.len() {
            self.drop_of_sub(row, &OF_USER);
            if let Some(all) = self.rows[row].room[WAITING].as_array_mut() {
                all.retain(|one| one["userId"] != *me);
            }
        }
    }

    /// Every token goes, and the sockets close: no event reaches them, the
    /// clients find their token refused when they come back.
    fn end_sessions(&self) {
        self.mock.accept_token(false);
        self.mock.kill();
    }

    fn tell_keys(&self, told: &[usize]) {
        for row in told {
            let Row { room, sub, .. } = &self.rows[*row];
            if let Some(sub) = sub {
                self.tell_sub("updated", sub);
                self.tell_room("updated", room);
            }
        }
    }

    /// The room has a key of this id, which the mock has where `key` is given.
    /// The one before stays with who had it.
    fn change_key(&mut self, row: usize, kid: &str, key: Option<RoomKey>) {
        let now = iso(self.now());
        let before = self.rows[row].room["e2eKeyId"].clone();
        let sub = self.rows[row].sub.clone().unwrap_or_default();
        if sub["E2EKey"].is_string() && before.is_string() {
            let mut old = vec![json!({"e2eKeyId": before, "ts": now, "E2EKey": sub["E2EKey"]})];
            old.extend(sub["oldRoomKeys"].as_array().into_iter().flatten().cloned());
            old.truncate(OLD);
            self.update_sub(row, &json!({"oldRoomKeys": old}));
        }
        self.drop_of_sub(row, &["E2EKey", "E2ESuggestedKey", "suggestedOldRoomKeys"]);
        merge(
            &mut self.rows[row].room,
            &json!({"e2eKeyId": kid, "_updatedAt": now}),
        );
        self.learn(row, key);
        self.wait(row, false);
    }

    fn learn(&mut self, row: usize, key: Option<RoomKey>) {
        let rid = self.rows[row].rid().to_owned();
        let Some(keys) = &mut self.keys else {
            return;
        };
        let at = keys.rings.iter().position(|ring| ring.rid == rid);
        let at = at.unwrap_or_else(|| {
            keys.rings.push(Ring {
                rid,
                known: vec![],
                has: vec![],
                later: false,
            });
            keys.rings.len() - 1
        });
        if let Some(key) = key {
            let known = &mut keys.rings[at].known;
            known.retain(|old| old.kid != key.kid);
            known.push(key);
        }
    }

    /// Another member gives the room a new key; its id.
    fn renew(&mut self, row: usize) -> Result<String, Refused> {
        let keys = self.keys_mut()?;
        keys.made = keys.made.checked_add(1).ok_or("no more keys")?;
        let key = keys::room_key(keys.made).map_err(|_| "no more keys")?;
        let kid = key.kid.clone();
        self.change_key(row, &kid, Some(key));
        Ok(kid)
    }
}

/// The requests.
impl State {
    fn my_keys(&self, _: &Request) -> Reply {
        let pair = self.keys.as_ref().and_then(|keys| keys.pair.as_ref());
        Reply::json(
            200,
            match pair {
                Some(pair) => json!({"public_key": pair.public, "private_key": pair.backup,
                                     "success": true}),
                None => json!({"success": true}),
            },
        )
    }

    fn set_pair(&mut self, sent: &Value) -> Done {
        let (public, backup) = (asked(sent, "public_key")?, asked(sent, "private_key")?);
        let held = self.keys.as_ref().and_then(|keys| keys.pair.clone());
        if held.is_some() && sent["force"] != true {
            let method = "setUserPublicAndPrivateKeys";
            return Err(no("error-keys-already-set", "Keys already set", method));
        }
        let mut mine = held.into_iter().chain([first_pair(), second_pair().0]);
        let same = mine.find(|pair| same_public(&pair.public, public));
        let pair = Pair {
            public: public.to_owned(),
            backup: backup.to_owned(),
            private: same.and_then(|pair| pair.private),
        };
        if let Some(keys) = &mut self.keys {
            keys.pair = Some(pair);
        }
        let mut told = self.offer_all();
        for row in 0..self.rows.len() {
            let waits = self.ring(row).is_some() && self.rows[row].sub.is_some();
            if waits && !self.has_key(row) && !told.contains(&row) {
                self.wait(row, false);
                told.push(row);
            }
        }
        Ok((json!({}), told))
    }

    fn reach(&self, sent: &Value, method: &str) -> Result<usize, Box<Reply>> {
        let rid = asked(sent, "rid")?;
        let row = self.rows.iter().position(|row| row.rid() == rid);
        row.filter(|row| readable(&self.rows[*row]))
            .ok_or_else(|| no("error-invalid-room", "Invalid room", method))
    }

    fn set_room_key_id(&mut self, sent: &Value) -> Done {
        const METHOD: &str = "setRoomKeyID";
        let kid = asked(sent, "keyID")?;
        let row = self.reach(sent, METHOD)?;
        if self.rows[row].room["e2eKeyId"].is_string() {
            let text = "E2E Key ID already exists";
            return Err(no("error-room-e2e-key-already-exists", text, METHOD));
        }
        let change = json!({"e2eKeyId": kid, "_updatedAt": iso(self.now())});
        merge(&mut self.rows[row].room, &change);
        self.learn(row, None);
        Ok((json!({}), vec![row]))
    }

    fn update_group_key(&mut self, sent: &Value) -> Done {
        let (rid, uid) = (asked(sent, "rid")?, asked(sent, "uid")?);
        let wrapped = asked(sent, "key")?;
        let mut all = self.rows.iter();
        let row = all.position(|row| row.rid() == rid && row.sub.is_some());
        let Some(row) = row else {
            return Ok((json!({}), vec![]));
        };
        if uid == self.people[0].user.id {
            let pair = self.keys.as_ref().and_then(|keys| keys.pair.as_ref());
            let key = pair.and_then(|pair| pair.unwrap(wrapped));
            self.learn(row, key);
            self.update_sub(row, &json!({"E2EKey": wrapped}));
            self.wait(row, true);
        } else {
            self.has_now(row, uid);
        }
        Ok((json!({}), vec![row]))
    }

    /// Somebody else has the room's key.
    fn has_now(&mut self, row: usize, uid: &str) {
        let room = &mut self.rows[row].room;
        if let Some(all) = room[WAITING].as_array_mut() {
            all.retain(|one| one["userId"] != uid);
            if all.is_empty() {
                room.as_object_mut().map(|room| room.remove(WAITING));
            }
        }
        self.learn(row, None);
        if let Some(ring) = self.ring_mut(row)
            && !ring.has.iter().any(|id| id == uid)
        {
            ring.has.push(uid.to_owned());
        }
    }

    fn provide_keys(&mut self, sent: &Value) -> Done {
        let Some(by_room) = sent["usersSuggestedGroupKeys"].as_object() else {
            return Err(super::changes::invalid(
                "must have required property 'usersSuggestedGroupKeys'",
            ));
        };
        if self.mock.setting("E2E_Enable") != Some(json!(true)) {
            return Ok((json!({}), vec![]));
        }
        let me = self.people[0].user.id.clone();
        let mut told = vec![];
        for (rid, users) in by_room {
            let row = self.rows.iter().position(|row| row.rid() == rid);
            let Some(row) = row.filter(|row| readable(&self.rows[*row])) else {
                continue;
            };
            for one in users.as_array().into_iter().flatten() {
                let uid = one["_id"].as_str().unwrap_or_default();
                if uid != me {
                    self.has_now(row, uid);
                } else if self.rows[row].sub.is_some() {
                    self.update_sub(row, &json!({"E2ESuggestedKey": one["key"]}));
                    self.wait(row, true);
                }
            }
            told.push(row);
        }
        Ok((json!({}), told))
    }

    /// `handleSuggestedGroupKey`.
    fn take_offer(&mut self, sent: &Value, accepts: bool) -> Done {
        let method = if accepts {
            "acceptSuggestedGroupKey"
        } else {
            "rejectSuggestedGroupKey"
        };
        let rid = asked(sent, "rid")?;
        let mut all = self.rows.iter();
        let row = all.position(|row| row.rid() == rid && row.sub.is_some());
        let Some(row) = row else {
            let text = "Subscription not found";
            return Err(no("error-subscription-not-found", text, method));
        };
        let sub = self.rows[row].sub.clone().unwrap_or_default();
        if !sub["E2ESuggestedKey"].is_string() {
            let text = "No suggested key available";
            return Err(no("error-no-suggested-key-available", text, method));
        }
        self.drop_of_sub(row, &["E2ESuggestedKey", "suggestedOldRoomKeys"]);
        if accepts {
            let mut change = json!({"E2EKey": sub["E2ESuggestedKey"]});
            if sub["oldRoomKeys"].is_null() && sub["suggestedOldRoomKeys"].is_array() {
                change["oldRoomKeys"] = sub["suggestedOldRoomKeys"].clone();
            }
            self.update_sub(row, &change);
        }
        self.wait(row, accepts);
        Ok((json!({}), vec![row]))
    }

    fn reset_room_key(&mut self, sent: &Value) -> Done {
        let (rid, wrapped) = (asked(sent, "rid")?, asked(sent, "e2eKey")?);
        let kid = asked(sent, "e2eKeyId")?;
        let row = self.rows.iter().position(|row| row.rid() == rid);
        let may = |row: &usize| self.may("toggle-room-e2e-encryption", *row);
        let Some(row) = row.filter(may) else {
            return Err(failure(403, "error-not-allowed").into());
        };
        if !readable(&self.rows[row]) {
            return Err(failure(400, "error-not-allowed").into());
        }
        let has_keys = self.keys.as_ref().is_some_and(|keys| keys.pair.is_some());
        if !has_keys || !self.rows[row].room["e2eKeyId"].is_string() {
            return Err(failure(400, "error-e2e-key-reset-failed").into());
        }
        let pair = self.keys.as_ref().and_then(|keys| keys.pair.as_ref());
        let key = pair.and_then(|pair| pair.unwrap(wrapped));
        self.change_key(row, kid, key);
        let had = self.ring_mut(row).map(|ring| std::mem::take(&mut ring.has));
        let now = iso(self.now());
        let queue = had.into_iter().flatten();
        let queue: Vec<_> = queue.map(|id| json!({"userId": id, "ts": now})).collect();
        self.rows[row].room[WAITING] = json!(queue);
        self.update_sub(row, &json!({"E2EKey": wrapped}));
        Ok((json!({}), vec![row]))
    }

    /// A public key as these requests answer it.
    fn public_of(&self, uid: &str) -> Option<&str> {
        let keys = self.keys.as_ref()?;
        if uid == self.people[0].user.id {
            return Some(&keys.pair.as_ref()?.public);
        }
        let other = keys.others.iter().find(|(user, _)| user.id == uid);
        other.map(|(_, public)| public.as_str())
    }

    fn without_key(&self, r: &Request) -> Reply {
        let sent = json!({"rid": param(r, "rid")});
        let row = match self.reach(&sent, "getUsersOfRoomWithoutKey") {
            Ok(row) => row,
            Err(refusal) => return *refusal,
        };
        let me = &self.people[0].user.id;
        let mine = self.rows[row].sub.is_some() && !self.has_key(row);
        let has = self.ring(row).map_or(&[][..], |ring| &ring.has);
        let others = self.rows[row].others.iter().map(|m| &m.user.id);
        let others = others.filter(|id| !has.iter().any(|one| *one == ***id));
        let all = mine.then_some(me).into_iter().chain(others);
        let all = all
            .filter_map(|id| Some(json!({"_id": id, "e2e": {"public_key": self.public_of(id)?}})));
        let users: Vec<_> = all.collect();
        Reply::json(200, json!({"users": users, "success": true}))
    }

    fn waiting(&self, r: &Request) -> Reply {
        let mut by_room = json!({});
        if self.mock.setting("E2E_Enable") == Some(json!(true)) {
            let me = &self.people[0].user.id;
            for (_, rid) in form_urlencoded::parse(r.query.as_bytes())
                .filter(|(k, _)| k == "roomIds" || k == "roomIds[]")
            {
                let Some(row) = self.room(&rid).filter(|row| row.sub.is_some()) else {
                    continue;
                };
                let all = row.room[WAITING].as_array().into_iter().flatten();
                let all = all.filter_map(|one| one["userId"].as_str());
                let all = all.filter(|id| *id != me);
                let all = all
                    .filter_map(|id| Some(json!({"_id": id, "public_key": self.public_of(id)?})));
                let all: Vec<_> = all.collect();
                // The server lists the rooms where somebody waits.
                if !all.is_empty() {
                    by_room[&*rid] = json!(all);
                }
            }
        }
        Reply::json(200, json!({WAITING: by_room, "success": true}))
    }
}

/// What the lists say of what came.
impl State {
    fn is_encrypted(&self, rid: &str) -> bool {
        self.room(rid)
            .is_some_and(|row| row.room["encrypted"] == true)
    }

    fn count_plain(&mut self, what: usize) {
        if let Some(keys) = &mut self.keys {
            keys.plain[what] += 1;
        }
    }

    /// What `content` for the room says of itself, and what it holds;
    /// `current`: it is under the key that the room has now.
    fn opened(&self, rid: &str, content: &Value) -> (Value, Option<Value>) {
        let opened = keys::open(self.known(rid), content);
        let kid = &content["kid"];
        let room = self.room(rid).map(|row| &row.room["e2eKeyId"]);
        let current = kid.is_string() && room == Some(kid);
        let said = json!({"kid": kid, "current": current,
                          "opened": opened.as_ref().map(Result::is_ok)});
        (said, opened.and_then(Result::ok))
    }

    /// What `sent` lists of a message beside the rest, by the whole body of its
    /// `chat.sendMessage`; nothing in a scene without keys.
    pub(super) fn judge_send(&mut self, body: &Value) -> Value {
        if self.keys.is_none() {
            return json!({});
        }
        // What may stand beside a sealed content (`e2e_send_message`).
        const FREE: [&str; 7] = ["_id", "rid", "t", "tmid", "tshow", "content", "e2eMentions"];
        let m = &body["message"];
        let parent = m["tmid"].as_str().and_then(|id| self.find(id));
        let rid = parent.map_or(&m["rid"], |(_, parent)| &parent["rid"]);
        let rid = rid.as_str().unwrap_or_default().to_owned();
        let is_sealed = m["t"] == "e2e" && sealed(m);
        let open = !is_sealed
            || beside(body, &["message"])
            || beside(m, &FREE)
            || beside(&m["content"], &ENVELOPE);
        let plain = open && self.is_encrypted(&rid);
        if plain {
            self.count_plain(SENDS);
        }
        let mut said = json!({"encrypted": is_sealed, "plain": plain});
        if is_sealed {
            let (about, payload) = self.opened(&rid, &m["content"]);
            merge(&mut said, &about);
            if let Some(payload) = payload {
                said["text"] = payload["msg"].clone();
            }
        }
        said
    }

    /// The same for `changes` and a `chat.update`; its `text` is the opened
    /// one. The room is the message's own, whatever the request names.
    pub(super) fn judge_edit(&mut self, sent: &Value) -> Value {
        if self.keys.is_none() {
            return json!({});
        }
        const FREE: [&str; 4] = ["roomId", "msgId", "content", "e2eMentions"];
        let own = sent["msgId"].as_str().and_then(|id| self.find(id));
        let rid = match own {
            Some((row, _)) => row.rid(),
            None => sent["roomId"].as_str().unwrap_or_default(),
        };
        let rid = &rid.to_owned();
        let is_sealed = sealed(sent);
        let open = !is_sealed || beside(sent, &FREE) || beside(&sent["content"], &ENVELOPE);
        let plain = open && self.is_encrypted(rid);
        if plain {
            self.count_plain(EDITS);
        }
        let mut said = json!({"encrypted": is_sealed, "plain": plain});
        if is_sealed {
            let (about, payload) = self.opened(rid, &sent["content"]);
            merge(&mut said, &about);
            if let Some(payload) = payload {
                said["text"] = payload["msg"].clone();
            }
        }
        said
    }

    /// Whether a `rooms.media` is of an encrypted file (`isE2EEUpload`), in a
    /// scene with keys.
    pub(super) fn is_sealed_file(&self, parts: &[Raw]) -> bool {
        self.keys.is_some() && content_of(parts).is_some()
    }

    /// Counts a `rooms.media` that broke off before its end, by what came of
    /// it: a content that is not there may have been on its way.
    pub(super) fn judge_cut_media(&mut self, rid: &str, parts: &[Raw]) {
        if self.is_encrypted(rid) && !outside(parts).is_empty() {
            self.count_plain(FILES);
        }
    }

    /// The same for `uploads` and the parts of a `rooms.media`, whose file has
    /// the digest `sha256` as it came.
    pub(super) fn judge_media(&mut self, rid: &str, sha256: &str, parts: &[Raw]) -> Value {
        if self.keys.is_none() {
            return json!({});
        }
        let content = content_of(parts);
        let mut open = outside(parts);
        // Nothing says that the bytes are sealed.
        add(&mut open, "bytes", content.is_none());

        let mut said = json!({"encrypted": content.is_some()});
        if let Some(content) = content {
            let (about, inside) = self.opened(rid, &content);
            merge(&mut said, &about);
            said["inside"] = Value::Null;
            if let Some(inside) = inside {
                let all = unsealed(parts);
                let field = |name: &str| inside[name].as_str().unwrap_or_default();
                add(&mut open, "name", stands(&all, field("name")));
                let kind = field("type");
                add(&mut open, "type", kind != HIDDEN_TYPE && stands(&all, kind));
                let described = stands(&all, field("altText"));
                add(&mut open, "description", described);
                let file = parts.iter().find(|part| part.file.is_some());
                let bytes = file.map_or(&[][..], |file| file.bytes);
                // Without a hash nothing says so either.
                let clear = hash_of(&inside).is_none_or(|said| said.eq_ignore_ascii_case(sha256));
                add(&mut open, "bytes", clear);
                let seen = inspect(bytes, &inside);
                said["opened"] = json!(seen.as_ref().is_some_and(|(_, same)| *same));
                said["inside"] = json!({"name": inside["name"], "mime": inside["type"],
                                        "size": bytes.len(), "text": null,
                                        "description": inside["altText"],
                                        "sha256": seen.map(|(sha256, _)| sha256)});
            }
        }
        let plain = self.is_encrypted(rid) && !open.is_empty();
        if plain {
            self.count_plain(FILES);
        }
        merge(&mut said, &json!({"readable": open, "plain": plain}));
        said
    }

    /// The same for the `rooms.mediaConfirm` of the file `id`, whose entry was
    /// `before`: what goes over it.
    pub(super) fn judge_confirm(
        &mut self,
        rid: &str,
        id: &str,
        r: &Request,
        before: &Value,
    ) -> Value {
        if self.keys.is_none() {
            return json!({});
        }
        let sent = r.json();
        let is_sealed = sent["t"] == "e2e" && sealed(&sent);
        let given = |key: &str| sent[key].as_str().is_some_and(|text| !text.is_empty());
        let mut open = vec![];
        add(&mut open, "name", given("fileName"));
        add(
            &mut open,
            "description",
            given("msg") || given("description"),
        );

        let mut said = json!({"encrypted": is_sealed && before["encrypted"] != false});
        if is_sealed {
            let (about, payload) = self.opened(rid, &sent["content"]);
            merge(&mut said, &about);
            // Each of the two under the key of its time.
            if before["current"] == false {
                said["current"] = json!(false);
            }
            if let Some(payload) = payload {
                let a = &payload["attachments"][0];
                let file = &payload["file"];
                let held = self.files.iter().find(|file| file.id == id);
                let bytes = held.map_or(vec![], |file| file.content.bytes());
                let seen = inspect(&bytes, a);
                let size = file["size"].as_u64();
                let right = size.is_none_or(|size| size == bytes.len() as u64)
                    && seen.as_ref().is_some_and(|(_, same)| *same);
                // The entry's own is that of the first request.
                let both = if right {
                    before["opened"].clone()
                } else {
                    json!(false)
                };
                said["opened"] = if before.is_null() { json!(right) } else { both };
                // The key may have been unknown at the first request.
                let clear = hash_of(a).zip(before["sha256"].as_str());
                let clear = clear.is_some_and(|(said, came)| said.eq_ignore_ascii_case(came));
                add(&mut open, "bytes", clear);
                let mut rest = sent.clone();
                for key in ["t", "tmid", "e2eMentions"] {
                    rest.as_object_mut().map(|rest| rest.remove(key));
                }
                without_sealed(&mut rest["content"]);
                without_sealed(&mut rest["fileContent"]);
                let mut all = String::new();
                strings(&rest, &mut all);
                let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
                add(&mut open, "name", stands(&all, &text(&a["title"])));
                add(&mut open, "type", stands(&all, &text(&file["type"])));
                // A file's description goes with what is said of the file.
                let (_, about) = self.opened(rid, &sent["fileContent"]);
                let caption = about.map_or(Value::Null, |about| about["altText"].clone());
                let mut texts = [&payload["msg"], &caption].into_iter();
                let stood = texts.any(|one| stands(&all, &text(one)));
                add(&mut open, "description", stood);
                said["inside"] = json!({"name": a["title"], "mime": file["type"],
                                        "size": bytes.len(), "text": payload["msg"],
                                        "description": caption,
                                        "sha256": seen.map(|(sha256, _)| sha256)});
            }
        }
        let plain = self.is_encrypted(rid) && (!is_sealed || !open.is_empty());
        if plain && before["plain"] != true {
            self.count_plain(FILES);
        }
        let mut all = before["readable"].as_array().cloned().unwrap_or_default();
        for what in open {
            if !all.contains(&json!(what)) {
                all.push(json!(what));
            }
        }
        let plain = plain || before["plain"] == true;
        merge(&mut said, &json!({"readable": all, "plain": plain}));
        said
    }
}

/// What stands readable around the file of a `rooms.media`, whatever is in it.
fn outside(parts: &[Raw]) -> Vec<&'static str> {
    let mut open = vec![];
    if let Some((name, mime)) = parts.iter().find_map(|part| part.file.as_ref()) {
        add(&mut open, "name", !is_hidden_name(name));
        add(&mut open, "type", mime != HIDDEN_TYPE);
    }
    let described = parts.iter().any(|part| {
        part.file.is_none()
            && matches!(part.field.as_str(), "description" | "msg")
            && !part.bytes.is_empty()
    });
    add(&mut open, "description", described);
    open
}

/// The texts of a `rooms.media` that are not sealed.
fn unsealed(parts: &[Raw]) -> String {
    let mut all = String::new();
    for part in parts {
        if let Some((name, mime)) = &part.file {
            let name = Some(name).filter(|name| !is_hidden_name(name));
            let mime = Some(mime).filter(|mime| *mime != HIDDEN_TYPE);
            for text in [name, mime].into_iter().flatten() {
                all.push_str(text);
                all.push('\n');
            }
            continue;
        }
        match serde_json::from_slice::<Value>(part.bytes) {
            Ok(mut content) if part.field == "content" => {
                without_sealed(&mut content);
                strings(&content, &mut all);
            }
            _ => {
                all.push_str(&String::from_utf8_lossy(part.bytes));
                all.push('\n');
            }
        }
    }
    all
}

/// The sealed `content` beside the file of a `rooms.media`.
pub(super) fn content_of(parts: &[Raw]) -> Option<Value> {
    let part = parts.iter().find(|part| part.field == "content")?;
    let content: Value = serde_json::from_slice(part.bytes).ok()?;
    let sealed = content["ciphertext"].is_string() && content["algorithm"].is_string();
    sealed.then_some(content)
}

/// Seals the text of a message that somebody else writes, with the mentions
/// beside it as a client sends them.
pub(super) fn seal_text(m: &mut Value, key: &RoomKey) {
    let text = m["msg"].clone();
    let names = m["mentions"].as_array().into_iter().flatten();
    let names = names.filter_map(|one| Some(format!("@{}", one["username"].as_str()?)));
    let names: Vec<_> = names.collect();
    if !names.is_empty() {
        m["e2eMentions"] = json!({"e2eUserMentions": names, "e2eChannelMentions": []});
    }
    // A failure leaves a message without content, never a readable one.
    let _ = keys::seal(m, key, &json!({"msg": text}));
}

/// Gives the sealed message `m` another text under `key`; what else it held
/// under one of the `known` keys stays.
pub(super) fn reseal(m: &mut Value, known: &[RoomKey], key: &RoomKey, text: &str) {
    let held = keys::open(known, &m["content"]);
    let mut payload = held.and_then(Result::ok).unwrap_or_else(|| json!({}));
    payload["msg"] = json!(text);
    let _ = keys::seal(m, key, &payload);
}
