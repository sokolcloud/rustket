//! The user's own record as Rocket.Chat 8.9.1 changes it:
//! `users.updateOwnBasicInfo`, `users.setAvatar`, `users.resetAvatar`
//! (`api/v1/users.ts`, `meteor-methods/users/saveUserProfile.ts`,
//! `lib/users/saveUserIdentity.ts`, `setUsername.ts`, `setRealName.ts`,
//! `setEmail.ts`, `setUserAvatar.ts`) and `pw.getPolicy` (`api/v1/misc.ts`),
//! and the same done by another client (`/__mock/own`). `writes` lists the
//! first three, never with a value.
//!
//! The fields of a request are saved one after the other: what was saved
//! before one that is refused stays, and only a request that was taken whole is
//! told as `userData`. With a new password every other token of the user's is
//! refused; the server closes no socket for it and tells nobody.
//!
//! Left out: that the server tells its policy to anybody, signed in or not;
//! its limit of one request a minute, as all its limits (`/__mock/answer`
//! gives one); the mails about a new address; the size and the turning of a
//! picture, which is served as it came; the lists of domains.

use super::changes::{no, not, unfit};
use super::files::{MOST, coded, part, parts};
use super::keys::TWO_FACTOR;
use super::messages::{refused, thrown};
use super::*;
use crate::answers::failure;
use crate::login::Used;

const METHOD: &str = "saveUserProfile";
const MAX_BIO: usize = 260;
const MAX_NICKNAME: usize = 120;
/// The fields of a request, in the order in which the server saves them.
pub(super) const FIELDS: [&str; 9] = [
    "username",
    "name",
    "statusType",
    "statusText",
    "bio",
    "nickname",
    "email",
    "newPassword",
    "currentPassword",
];
const POLICY: &str = "Accounts_Password_Policy_";

/// An event for the sockets: the stream, its event and the arguments.
pub(super) type Told = (&'static str, String, Value);

/// What came of a request.
struct Saved {
    fields: Vec<&'static str>,
    told: Vec<Told>,
    end: Result<(), Box<Reply>>,
}

/// `validateNameChars`, but for what only a percent sign hides.
fn good_name(name: &str) -> bool {
    !name.contains(['<', '>', '\\', '/'])
}

fn good_address(address: &str) -> bool {
    let plain = |part: &str| !part.is_empty() && !part.contains(char::is_whitespace);
    let halves = address.split_once('@');
    halves.is_some_and(|(name, host)| plain(name) && plain(host) && !host.contains('@'))
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// `text` with every `@old` in it, whatever its case, as `@new`.
fn renamed(text: &str, old: &str, new: &str) -> String {
    let (mut all, mut rest) = (String::new(), text);
    while let Some(at) = rest.find('@') {
        let (before, after) = rest.split_at(at + 1);
        all.push_str(before);
        rest = match after.get(..old.len()) {
            Some(name) if name.eq_ignore_ascii_case(old) => {
                all.push_str(new);
                &after[old.len()..]
            }
            _ => after,
        };
    }
    all + rest
}

impl World {
    pub(super) fn route_profile(&self, mock: &MockRc) {
        let world = self.clone();
        mock.route_fn("POST", "/api/v1/users.updateOwnBasicInfo", move |r| {
            let mut state = world.lock();
            let Saved { fields, told, end } = match state.update_own(r) {
                Ok(saved) => saved,
                Err(refusal) => return *refusal,
            };
            state.saved(r, &fields, end.is_ok());
            let reply = match end {
                Ok(()) => {
                    let mut user = state.own();
                    // Only `me` and the event have them.
                    if let Some(settings) = user["settings"].as_object_mut() {
                        settings.remove("preferences");
                    }
                    Reply::json(200, json!({"user": user, "success": true}))
                }
                Err(refusal) => *refusal,
            };
            world.echoed(&state, reply, move |state| state.tell_these(&told))
        });
        type Write = fn(&mut State, &Request) -> Result<Told, Box<Reply>>;
        let writes: [(&str, Write); 2] = [
            ("users.setAvatar", State::set_avatar),
            ("users.resetAvatar", State::reset_avatar),
        ];
        for (name, write) in writes {
            let world = self.clone();
            mock.route_fn("POST", &format!("/api/v1/{name}"), move |r| {
                let mut state = world.lock();
                let told = match write(&mut state, r) {
                    Ok(told) => [told],
                    Err(refusal) => return *refusal,
                };
                state.wrote(r, None);
                let reply = Reply::json(200, json!({"success": true}));
                world.echoed(&state, reply, move |state| state.tell_these(&told))
            });
        }
        let world = self.clone();
        mock.route_fn("GET", "/api/v1/pw.getPolicy", move |_| {
            let mut policy = world.lock().policy();
            policy["success"] = json!(true);
            Reply::json(200, policy)
        });
    }

    /// Whether old passwords are refused. It is no public setting.
    pub fn set_history(&self, on: bool) {
        self.lock().history = on;
    }

    /// `POST /__mock/own`: another client changes the user's record.
    pub fn change_own(&self, r: &Request) -> Result<Value, Refused> {
        let mut state = self.lock();
        let mut told = vec![];
        let value = r.query_param("value").unwrap_or_default();
        match r.query_param("do").as_deref() {
            Some("name") if !value.trim().is_empty() && good_name(&value) => {
                told.extend(state.set_real_name(&value));
            }
            Some("username") => {
                let free = state.user_called(&value).is_none();
                if value.is_empty() || !value.chars().all(plain) || !free {
                    return Err("value must be a user name that nobody has");
                }
                told.extend(state.set_username(&value));
            }
            Some("nickname") => state.set_own("nickname", &value),
            Some("bio") => state.set_own("bio", &value),
            Some("email") if good_address(&value) => state.set_address(&value),
            Some("verified") => {
                if let Some(first) = state.record["emails"].get_mut(0) {
                    first["verified"] = json!(true);
                }
                state.guard.verify(state.has_verified_email());
            }
            Some("password") if !value.is_empty() => {
                state.guard.choose(&value);
                state.record["services"]["password"] = json!({"exists": true});
                state.end_tokens(None);
            }
            // Signed up through another service.
            Some("no-password") => {
                state.guard.lose_password();
                state.record["services"]["password"] = json!({"exists": false});
                state.record["isOAuthUser"] = json!(true);
            }
            Some("name") => return Err("value must be a name without <, >, / and \\"),
            Some("email") => return Err("value must be an address"),
            Some("password") => return Err("value must be the new password"),
            _ => {
                return Err(
                    "do must be name, username, nickname, bio, email, verified, password or \
                     no-password",
                );
            }
        }
        told.push(state.own_news());
        state.tell_these(&told);
        Ok(json!({}))
    }
}

impl State {
    pub(super) fn tell_these(&self, all: &[Told]) {
        for (stream, event, args) in all {
            self.mock.stream(stream, event, args.clone());
        }
    }

    pub(super) fn to_me(&self, event: &str, args: Value) -> Told {
        let event = format!("{}/{event}", self.people[0].user.id);
        ("stream-notify-user", event, args)
    }

    /// `getUserInfo`.
    fn own(&self) -> Value {
        let mut user = self.me();
        if let Some(user) = user.as_object_mut() {
            user.remove("success");
        }
        user
    }

    fn own_news(&self) -> Told {
        let id = &self.people[0].user.id;
        let diff = in_event(&self.own());
        let change = json!({"type": "updated", "id": id, "diff": diff, "unset": {}});
        self.to_me("userData", json!([change]))
    }

    /// Whether a code can go out by mail.
    pub(super) fn has_verified_email(&self) -> bool {
        let all = self.record["emails"].as_array();
        all.is_some_and(|all| all.iter().any(|one| one["verified"] == true))
    }

    pub(super) fn has_password(&self) -> bool {
        self.record["services"]["password"]["exists"] == true
    }

    /// A field of the user's record that is a text, without the white space
    /// around it; an empty one goes.
    fn set_own(&mut self, key: &str, text: &str) {
        let text = text.trim();
        if let Some(record) = self.record.as_object_mut() {
            if text.is_empty() {
                record.remove(key);
            } else {
                record.insert(key.to_owned(), json!(text));
            }
        }
        self.touch_me();
    }

    fn touch_me(&mut self) {
        let now = self.now();
        self.people[0].changed = Some(now);
        self.record["_updatedAt"] = json!(iso(now));
    }

    /// The other tokens of the user are good no more.
    fn end_tokens(&mut self, but: Option<&str>) {
        for token in self.tokens.iter().filter(|token| Some(&***token) != but) {
            self.mock.drop_token(token);
        }
        self.tokens.retain(|token| Some(&**token) == but);
    }

    /// The checks in the server's order, then one field after the other.
    fn update_own(&mut self, r: &Request) -> Result<Saved, Box<Reply>> {
        let misfits = |what: &str| Err(unfit("invalid-params", what));
        let sent = r.json();
        let Some(data) = sent["data"].as_object() else {
            return misfits("must have required property 'data'");
        };
        let mut outside = sent.as_object().into_iter().flatten().map(|(key, _)| key);
        if outside.any(|key| !matches!(&**key, "data" | "customFields"))
            || !data.keys().all(|key| FIELDS.contains(&&**key))
        {
            return misfits("must NOT have additional properties");
        }
        if !data.values().all(|v| v.is_string() || v.is_null()) {
            return misfits("must be string");
        }
        let text = |key: &str| data.get(key).and_then(Value::as_str);
        let some = |key: &str| text(key).filter(|text| !text.is_empty());
        if some("name").is_some_and(|name| !good_name(name)) {
            return Err(failure(400, "Name contains invalid characters").into());
        }

        let addressed = self.record["emails"].get(0).is_some();
        let services = self.record["services"].as_object();
        let served = services.is_some_and(|all| !all.is_empty());
        let proof =
            (some("email").is_some() && addressed) || (some("newPassword").is_some() && served);
        if proof && self.is_on(TWO_FACTOR) {
            let name = &self.people[0].user.username;
            let refusal = match some("currentPassword") {
                // As it came: the server wants the digest here too.
                Some(typed) => self.guard.of_code(name, Some("password"), Some(typed)),
                // Unlike a route that needs a factor by itself, this one looks
                // at the two headers only together.
                None => {
                    let header = |name| r.header(name).filter(|v| !v.is_empty());
                    let both = header("x-2fa-method").zip(header("x-2fa-code"));
                    let (method, code) = both.unzip();
                    self.guard.of_code(name, method, code)
                }
            };
            if let Some(refusal) = refusal {
                return Err(refusal.into());
            }
        }

        if !self.is_on("Accounts_AllowUserProfileChange") {
            return Err(no("error-not-allowed", "Not allowed", METHOD));
        }
        self.may_edit(&text)?;
        let mut saved = Saved {
            fields: vec![],
            told: vec![],
            end: Ok(()),
        };
        saved.end = self.save_own(r, &text, &mut saved.fields, &mut saved.told);
        if saved.end.is_ok() {
            if sent["customFields"].is_object() {
                self.record["customFields"] = sent["customFields"].clone();
            }
            saved.told.push(self.own_news());
        }
        Ok(saved)
    }

    /// `validateUserEditing`.
    fn may_edit<'a>(&self, text: &impl Fn(&str) -> Option<&'a str>) -> Result<(), Box<Reply>> {
        let me = &self.people[0].user;
        let status = self.record["statusText"].as_str();
        let first = self.record["emails"][0]["address"].as_str();
        let other = |key: &str, now: Option<&str>| text(key).is_some_and(|v| Some(v) != now);
        let edits = [
            (
                other("username", Some(&me.username)),
                "Accounts_AllowUsernameChange",
                "Edit username is not allowed",
            ),
            (
                other("statusText", status),
                "Accounts_AllowUserStatusMessageChange",
                "Edit user status is not allowed",
            ),
            (
                other("name", Some(&me.name)),
                "Accounts_AllowRealNameChange",
                "Edit user real name is not allowed",
            ),
            (
                first.is_some() && other("email", first),
                "Accounts_AllowEmailChange",
                "Edit user email is not allowed",
            ),
            (
                text("newPassword").is_some_and(|v| !v.is_empty()),
                "Accounts_AllowPasswordChange",
                "Edit user password is not allowed",
            ),
        ];
        let refused = edits
            .into_iter()
            .find(|(edits, setting, _)| *edits && !self.is_on(setting));
        refused.map_or(Ok(()), |(_, _, text)| {
            let method = "insertOrUpdateUser";
            Err(not("error-action-not-allowed", text, method, "Update_user"))
        })
    }

    fn save_own<'a>(
        &mut self,
        r: &Request,
        text: &impl Fn(&str) -> Option<&'a str>,
        fields: &mut Vec<&'static str>,
        told: &mut Vec<Told>,
    ) -> Result<(), Box<Reply>> {
        let some = |key: &str| text(key).filter(|text| !text.is_empty());
        let identity = || {
            let text = "Could not save user identity";
            no("error-could-not-save-identity", text, METHOD)
        };
        // Either of them makes the server look at both.
        let both = some("name").is_some() || some("username").is_some();
        if let Some(name) = text("username").filter(|_| both) {
            let name = name.trim();
            if *name != *self.people[0].user.username {
                if !self.may_be_called(name)? {
                    return Err(identity());
                }
                told.extend(self.set_username(name));
            }
            fields.push("username");
        }
        if let Some(name) = text("name").filter(|_| both) {
            if name.trim().is_empty() {
                return Err(identity());
            }
            told.extend(self.set_real_name(name));
            fields.push("name");
        }
        if some("statusType").is_some() || text("statusText").is_some() {
            told.extend(self.save_status(some("statusType"), text("statusText"))?);
            for key in ["statusType", "statusText"] {
                if text(key).is_some() {
                    fields.push(key);
                }
            }
        }
        if let Some(bio) = text("bio") {
            if units(bio) > MAX_BIO {
                let text = format!("Bio size exceeds {MAX_BIO} characters");
                return Err(no("error-bio-size-exceeded", &text, METHOD));
            }
            self.set_own("bio", bio);
            fields.push("bio");
        }
        if let Some(nickname) = text("nickname") {
            if units(nickname) > MAX_NICKNAME {
                let text = format!("Nickname size exceeds {MAX_NICKNAME} characters");
                return Err(no("error-nickname-size-exceeded", &text, METHOD));
            }
            self.set_own("nickname", nickname);
            fields.push("nickname");
        }
        if let Some(address) = some("email") {
            self.change_address(address.trim())?;
            fields.push("email");
        }
        if let Some(password) = some("newPassword").filter(|_| self.has_password()) {
            self.may_be_password(password)?;
            self.guard.choose(password);
            self.end_tokens(r.header("x-auth-token"));
            self.touch_me();
            fields.push("newPassword");
        }
        Ok(())
    }

    /// `setUserStatusMethod`, whose words are not those of `users.setStatus`.
    fn save_status(
        &mut self,
        status: Option<&str>,
        text: Option<&str>,
    ) -> Result<[Told; 2], Box<Reply>> {
        const METHOD: &str = "setUserStatus";
        if text.is_some() && !self.is_on("Accounts_AllowUserStatusMessageChange") {
            return Err(no("error-not-allowed", "Not allowed", METHOD));
        }
        let status = status.and_then(Status::named);
        let status = status.unwrap_or_else(|| self.chosen());
        if status == Status::Offline && !self.is_on("Accounts_AllowInvisibleStatusOption") {
            let text = "Invisible status is disabled";
            return Err(no("error-status-not-allowed", text, METHOD));
        }
        self.put_status(status, text, None);
        let [change, args] = self.status_news();
        let event = "user-status".to_owned();
        Ok([
            self.to_me("userData", change),
            ("stream-notify-logged", event, args),
        ])
    }

    /// `validateName`, `validateUsername` and, but for another casing of the
    /// user's own, `checkUsernameAvailability`.
    fn may_be_called(&self, name: &str) -> Result<bool, Box<Reply>> {
        const SYSTEM: [&str; 4] = ["admin", "administrator", "system", "user"];
        let lower = name.to_lowercase();
        if name.is_empty() || SYSTEM.contains(&&*lower) || !name.chars().all(plain) {
            return Ok(false);
        }
        if lower == self.people[0].user.username.to_lowercase() {
            return Ok(true);
        }
        self.handle_is_free(name)
    }

    fn set_username(&mut self, name: &str) -> Vec<Told> {
        let old = self.people[0].user.username.to_string();
        self.people[0].user.username = name.to_owned().into();
        self.touch_me();
        let me = self.people[0].user.clone();
        let url = format!("{}/avatar/{name}", self.mock.url());
        merge(
            &mut self.record,
            &json!({"username": name, "avatarUrl": url}),
        );
        let mut news = vec![("stream-notify-logged", "Users:NameChanged".to_owned(), {
            json!([me.json()])
        })];
        let (was, is) = (json!(old), json!(name));
        let swap = |all: &mut Value| {
            let mut all = all.as_array_mut().into_iter().flatten();
            all.find(|one| **one == was)
                .map(|one| *one = is.clone())
                .is_some()
        };
        let (mut subs, mut rooms) = (vec![], vec![]);
        for row in 0..self.rows.len() {
            let Row {
                room,
                sub,
                messages,
                ..
            } = &mut self.rows[row];
            for m in messages {
                for key in ["u", "editedBy"] {
                    if m[key]["_id"] == *me.id {
                        m[key]["username"] = is.clone();
                    }
                }
                let mentions = m["mentions"].as_array_mut().into_iter().flatten();
                let mut hit = false;
                for one in mentions.filter(|one| one["username"] == was) {
                    one["username"] = is.clone();
                    hit = true;
                }
                // The tree of the text stays as it was.
                if let Some(text) = m["msg"].as_str().filter(|_| hit) {
                    m["msg"] = json!(renamed(text, &old, name));
                }
            }
            let mut of_room = swap(&mut room["usernames"]);
            of_room |= swap(&mut room["muted"]);
            if room["u"]["_id"] == *me.id {
                room["u"]["username"] = is.clone();
                of_room = true;
            }
            // Reading a field that is not there has made it null.
            for key in ["usernames", "muted", "u"] {
                if room[key].is_null() {
                    room.as_object_mut().map(|room| room.remove(key));
                }
            }
            let there = sub.is_some();
            if let Some(sub) = sub {
                sub["u"]["username"] = is.clone();
                let (_, sub) = self.update_sub(row, &json!({}));
                subs.push(json!(["updated", in_event(&sub)]));
            }
            if of_room {
                self.touch_room(row, &json!({}));
                if there {
                    rooms.push(json!(["updated", in_event(&self.rows[row].room)]));
                }
            }
        }
        for (event, all) in [("subscriptions-changed", subs), ("rooms-changed", rooms)] {
            news.extend(all.into_iter().map(|args| self.to_me(event, args)));
        }
        news
    }

    fn set_real_name(&mut self, name: &str) -> Option<Told> {
        let name = name.trim();
        if *name == *self.people[0].user.name {
            return None;
        }
        self.people[0].user.name = name.to_owned().into();
        self.record["name"] = json!(name);
        self.touch_me();
        let real = self.mock.setting("UI_Use_Real_Name") == Some(json!(true));
        let me = json!([self.people[0].user.json()]);
        real.then(|| ("stream-notify-logged", "Users:NameChanged".to_owned(), me))
    }

    /// `setEmail`.
    fn change_address(&mut self, address: &str) -> Result<(), Box<Reply>> {
        if address.is_empty() {
            let details = json!({"function": "_setEmail"});
            return Err(thrown("error-invalid-email", "Invalid email", details).into());
        }
        if !good_address(address) {
            let text = format!("Invalid email {address}");
            let of = "RocketChat.validateEmailDomain";
            let details = json!({"function": of, "email": address});
            return Err(thrown("error-invalid-email", &text, details).into());
        }
        if self.record["emails"][0]["address"] == address {
            return Ok(());
        }
        // That of everybody else here, and the user's own second one too.
        let own = self.record["emails"].as_array().into_iter().flatten();
        let mut all: Vec<_> = own.filter_map(|one| one["address"].as_str()).collect();
        let others = self.people[1..].iter();
        let others: Vec<_> = others
            .map(|p| format!("{}@demo.rustket.local", p.user.username))
            .collect();
        all.extend(others.iter().map(|one| &**one));
        if all.iter().any(|one| one.eq_ignore_ascii_case(address)) {
            let text = format!("{address} is already in use :(");
            let kind = "error-field-unavailable";
            let details = json!({"function": "_setEmail", "field": address});
            return Err(thrown(kind, &text, details).into());
        }
        self.set_address(address);
        Ok(())
    }

    /// The one address of the user from now on, which nobody has verified.
    fn set_address(&mut self, address: &str) {
        self.record["emails"] = json!([{"address": address, "verified": false}]);
        if let Some(record) = self.record.as_object_mut() {
            record.remove("email");
        }
        // `email2fa` stays on, and works again once the address is verified.
        self.guard.verify(false);
        self.touch_me();
    }

    fn may_be_password(&self, password: &str) -> Result<(), Box<Reply>> {
        match self.guard.used(password, self.history) {
            Some(Used::Now) => {
                let text = "Entered password same as current password";
                return Err(no("error-password-same-as-current", text, METHOD));
            }
            Some(Used::Before) => {
                let text = "Entered password has been previously used";
                return Err(no("error-password-in-history", text, METHOD));
            }
            None => {}
        }
        let unmet = self.unmet(password);
        if unmet.is_empty() {
            return Ok(());
        }
        let details = unmet.iter().map(|rule| {
            json!({"error": format!("error-password-policy-not-met-{rule}"),
                   "message": "The password does not meet this rule of the server's policy."})
        });
        let error = "The password provided does not meet the server's password policy.";
        let refusal = json!({"success": false, "error": error,
                             "errorType": "error-password-policy-not-met",
                             "details": details.collect::<Vec<_>>()});
        Err(Reply::json(400, refusal).into())
    }

    /// A rule of the policy. None is on where a server does not say so.
    fn rule(&self, name: &str) -> bool {
        self.mock.setting(&format!("{POLICY}{name}")) == Some(json!(true))
    }

    /// The same of one with a number; `None`: no limit.
    fn limit(&self, name: &str) -> Option<usize> {
        let limit = self.mock.setting(&format!("{POLICY}{name}"))?.as_i64()?;
        usize::try_from(limit).ok().filter(|limit| *limit > 0)
    }

    /// The rules that `password` does not meet, by the ends of their codes.
    fn unmet(&self, password: &str) -> Vec<&'static str> {
        if !self.rule("Enabled") {
            return vec![];
        }
        let has = |f: fn(char) -> bool| password.chars().any(f);
        let length = units(password);
        let all: Vec<_> = password.chars().collect();
        let most = self.limit("ForbidRepeatingCharactersCount").unwrap_or(3);
        let runs = all
            .windows(most + 1)
            .any(|run| run.iter().all(|c| *c == run[0]));
        let rules = [
            (
                self.limit("MinLength").is_some_and(|least| length < least),
                "minLength",
            ),
            (
                self.limit("MaxLength").is_some_and(|most| length > most),
                "maxLength",
            ),
            (
                self.rule("ForbidRepeatingCharacters") && runs,
                "repeatingCharacters",
            ),
            (
                self.rule("AtLeastOneLowercase") && !has(|c| c.is_ascii_lowercase()),
                "oneLowercase",
            ),
            (
                self.rule("AtLeastOneUppercase") && !has(|c| c.is_ascii_uppercase()),
                "oneUppercase",
            ),
            (
                self.rule("AtLeastOneNumber") && !has(|c| c.is_ascii_digit()),
                "oneNumber",
            ),
            (
                self.rule("AtLeastOneSpecialCharacter")
                    && !has(|c| !c.is_ascii_alphanumeric() && c != ' '),
                "oneSpecial",
            ),
        ];
        let unmet = rules.into_iter().filter(|(unmet, _)| *unmet);
        unmet.map(|(_, rule)| rule).collect()
    }

    /// `getPasswordPolicy`.
    fn policy(&self) -> Value {
        if !self.rule("Enabled") {
            return json!({"enabled": false, "policy": []});
        }
        let mut all = vec![];
        let of = |name: &str| format!("get-password-policy-{name}");
        for (setting, name) in [("MinLength", "minLength"), ("MaxLength", "maxLength")] {
            if let Some(limit) = self.limit(setting) {
                all.push(json!([of(name), {name: limit}]));
            }
        }
        if self.rule("ForbidRepeatingCharacters") {
            let name = "forbidRepeatingCharactersCount";
            let most = self.limit("ForbidRepeatingCharactersCount").unwrap_or(3);
            all.push(json!([of("forbidRepeatingCharacters")]));
            all.push(json!([of(name), {name: most}]));
        }
        for what in ["Lowercase", "Uppercase", "Number", "SpecialCharacter"] {
            if self.rule(&format!("AtLeastOne{what}")) {
                all.push(json!([of(&format!("mustContainAtLeastOne{what}"))]));
            }
        }
        json!({"enabled": true, "policy": all})
    }

    fn set_avatar(&mut self, r: &Request) -> Result<Told, Box<Reply>> {
        if !self.is_on("Accounts_AllowUserAvatarChange") {
            let text = "Change avatar is not allowed";
            return Err(no("error-not-allowed", text, "users.setAvatar"));
        }
        let all = parts(r);
        let Some(part) = part(&all) else {
            return Err(coded(if all.is_empty() {
                "No file or fields were uploaded"
            } else {
                "No file uploaded"
            })
            .into());
        };
        if part.field != "image" {
            return Err(coded("invalid-field").into());
        }
        let most = self.mock.setting("FileUpload_MaxFileSize");
        let most = most.and_then(|v| v.as_i64()).unwrap_or(MOST);
        let most = usize::try_from(most).ok().filter(|most| *most > 0);
        if most.is_some_and(|most| part.bytes.len() > most) {
            return Err(coded("error-file-too-large").into());
        }
        let mime = match &*part.mime {
            "image/png" => "image/png",
            "image/jpeg" | "image/pjpeg" => "image/jpeg",
            "image/gif" => "image/gif",
            "image/webp" => "image/webp",
            _ => "",
        };
        if mime.is_empty() || crate::files::picture(part.bytes).is_none() {
            // As for a file: what reads pictures there throws.
            let text = "Error: Input file contains unsupported image format";
            return Err(refused("ufs: cannot upload file", text).into());
        }
        self.people[0].picture = Some((mime, part.bytes.to_vec()));
        let at = self.next();
        let etag = format!("{}-{at}", self.people[0].user.id);
        self.people[0].etag = Some(etag.clone());
        self.record["avatarETag"] = json!(etag);
        self.touch_me();
        let change = json!({"username": self.people[0].user.username, "etag": etag});
        Ok((
            "stream-notify-logged",
            "updateAvatar".into(),
            json!([change]),
        ))
    }

    fn reset_avatar(&mut self, r: &Request) -> Result<Told, Box<Reply>> {
        let sent = r.json();
        for (key, value) in sent.as_object().into_iter().flatten() {
            let what = match &**key {
                "userId" | "username" | "user" if value.is_string() => continue,
                "userId" | "username" | "user" => "must be string",
                _ => "must NOT have additional properties",
            };
            return Err(unfit("invalid-params", what));
        }
        let user = self.user_of(&sent)?;
        // For somebody else it takes a permission that nobody has here.
        let own = user.id == self.people[0].user.id;
        if !own || !self.is_on("Accounts_AllowUserAvatarChange") {
            let text = "Reset avatar is not allowed";
            return Err(no("error-not-allowed", text, "users.resetAvatar"));
        }
        let me = &mut self.people[0];
        (me.picture, me.look, me.etag) = (None, Look::Letter, None);
        if let Some(record) = self.record.as_object_mut() {
            record.remove("avatarETag");
        }
        self.touch_me();
        let change = json!({"username": user.username});
        Ok((
            "stream-notify-logged",
            "updateAvatar".into(),
            json!([change]),
        ))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// The user of the scene `manage` has an address from the start.
    #[test]
    fn a_first_address_takes_no_factor() {
        let world = World::with(vec![], false);
        let save = |address: &str| {
            let body = json!({"data": {"email": address}}).to_string();
            let r = Request {
                method: "POST".into(),
                path: String::new(),
                query: String::new(),
                headers: vec![],
                raw: body.clone().into_bytes(),
                body,
                at: std::time::Instant::now(),
            };
            world.lock().update_own(&r).err()
        };
        assert!(save("one@garden.example").is_none());
        let refusal = save("two@garden.example").unwrap();
        assert!(refusal.body.contains("totp-required"));
    }
}
