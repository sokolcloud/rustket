//! Rules of the user's own profile: the editable fields, which of them the
//! server allows to change, what a save sends (`users.updateOwnBasicInfo`
//! `data`), the field checks, the second factor a save needs, the update of
//! the own record after a save, and the password policy (`pw.getPolicy`).

use rocketchat::models::User;
use serde_json::{Map, Value};

use crate::Workspace;
use crate::permissions::ProfileEditLocks;

pub const MAX_BIO: usize = 260;
pub const MAX_NICKNAME: usize = 120;
pub const MAX_STATUS_TEXT: usize = 120;

/// The editable fields of the own profile.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Fields {
    pub name: String,
    pub username: String,
    pub nickname: String,
    pub bio: String,
    pub status_text: String,
    pub email: String,
}

impl Fields {
    pub fn from_user(u: &User) -> Self {
        Self {
            name: u.name.clone().unwrap_or_default(),
            username: u.username.clone().unwrap_or_default(),
            nickname: u.nickname.clone().unwrap_or_default(),
            bio: u.bio.clone().unwrap_or_default(),
            status_text: u.status_text.clone().unwrap_or_default(),
            email: primary_email(u).unwrap_or_default().to_owned(),
        }
    }
}

/// The first of `emails`, else `email`.
pub fn primary_email(u: &User) -> Option<&str> {
    u.emails
        .as_ref()
        .and_then(|e| e.first())
        .map(|e| e.address.as_str())
        .or(u.email.as_deref())
}

/// Second factor a profile save needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Factor {
    None,
    Password,
    Totp,
    Email,
}

/// Whether the user has a password on this server (the web client's
/// `hasLocalPassword`); a user who signs in only through another service has
/// none. `None` while the own record or its `services` is not known. `/me`
/// is the one source (`services.password.exists`, sent for every user with
/// services): the `userData` stream's payload only makes the session read
/// `/me` again.
pub fn has_local_password(ws: &Workspace) -> Option<bool> {
    let services = ws.me()?.services.as_ref()?;
    let exists = services.password.as_ref().and_then(|p| p.get("exists"));
    Some(exists.and_then(Value::as_bool) == Some(true))
}

/// Which profile changes the server allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Allowed {
    pub profile: bool,
    pub name: bool,
    pub username: bool,
    pub email: bool,
    pub status_text: bool,
    pub password: bool,
    pub avatar: bool,
    /// The user is known to have a password on this server
    /// ([`has_local_password`]).
    pub has_password: bool,
}

impl Allowed {
    pub fn from(ws: &Workspace) -> Self {
        let s = ws.settings();
        let profile = s.bool_or("Accounts_AllowUserProfileChange", true);
        Self {
            profile,
            name: profile && s.allow_real_name_change(),
            username: profile && s.allow_username_change(),
            email: profile && s.allow_email_change(),
            status_text: profile && s.allow_status_message_change(),
            password: profile && s.allow_password_change(),
            avatar: s.allow_avatar_change(),
            has_password: has_local_password(ws) == Some(true),
        }
    }
}

/// A plausible e-mail address (the server checks it again).
pub fn valid_email(e: &str) -> bool {
    let Some((local, domain)) = e.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !e.chars().any(char::is_whitespace)
}

/// The changed, allowed fields as `updateOwnBasicInfo` `data`, trimmed; a
/// field the gate cut (`locks`) is never sent back.
pub fn changes(
    form: &Fields,
    original: &Fields,
    allowed: Allowed,
    locks: &ProfileEditLocks,
    new_password: &str,
) -> Map<String, Value> {
    let mut m = Map::new();
    let (f, o, l) = (form, original, locks);
    let mut put = |k: &str, new: &str, old: &str, ok: bool| {
        if ok && new.trim() != old.trim() {
            m.insert(k.to_owned(), Value::String(new.trim().to_owned()));
        }
    };
    put("name", &f.name, &o.name, allowed.name && !l.name);
    put("username", &f.username, &o.username, allowed.username);
    put(
        "nickname",
        &f.nickname,
        &o.nickname,
        allowed.profile && !l.nickname,
    );
    put("bio", &f.bio, &o.bio, allowed.profile && !l.bio);
    put(
        "statusText",
        &f.status_text,
        &o.status_text,
        allowed.status_text && !l.status_text,
    );
    put("email", &f.email, &o.email, allowed.email);
    if allowed.password && !new_password.is_empty() {
        m.insert(
            "newPassword".to_owned(),
            Value::String(new_password.to_owned()),
        );
    }
    m
}

/// Why a field cannot be saved as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldError {
    Required,
    /// The name contains `<`, `>`, `\` or `/`.
    NameChars,
    Email,
    TooLong {
        max: usize,
    },
    /// The new password does not meet the password policy.
    PasswordPolicy,
    /// The confirmation differs from the new password.
    PasswordMismatch,
}

/// [`FieldError`]s of a form, per field. The username is checked by the
/// caller (its rules and the server's availability).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FieldErrors {
    pub name: Option<FieldError>,
    pub email: Option<FieldError>,
    pub nickname: Option<FieldError>,
    pub bio: Option<FieldError>,
    pub status_text: Option<FieldError>,
    pub password: Option<FieldError>,
    pub confirm: Option<FieldError>,
    /// A required field is still empty (no message shown).
    pub incomplete: bool,
}

/// The field checks of a form against `original`.
pub fn check_fields(
    form: &Fields,
    original: &Fields,
    locks: &ProfileEditLocks,
    new_password: &str,
    confirm_password: &str,
    policy: &PasswordPolicy,
) -> FieldErrors {
    let mut e = FieldErrors::default();
    let (f, o, l) = (form, original, locks);
    if !l.name && f.name.trim() != o.name.trim() {
        // The server keeps the old name when it gets an empty one.
        if f.name.trim().is_empty() {
            e.name = Some(FieldError::Required);
        } else if f.name.contains(['<', '>', '\\', '/']) {
            e.name = Some(FieldError::NameChars);
        }
    }
    if f.email.trim() != o.email.trim() && !valid_email(f.email.trim()) {
        e.email = Some(FieldError::Email);
    }
    // A locked (cut) text is not sent: its length is not the user's.
    let too_long = |s: &str, max: usize, locked: bool| {
        (!locked && s.chars().count() > max).then_some(FieldError::TooLong { max })
    };
    e.nickname = too_long(&f.nickname, MAX_NICKNAME, l.nickname);
    e.bio = too_long(&f.bio, MAX_BIO, l.bio);
    e.status_text = too_long(&f.status_text, MAX_STATUS_TEXT, l.status_text);
    if !new_password.is_empty() {
        if !policy.unmet(new_password).is_empty() {
            e.password = Some(FieldError::PasswordPolicy);
        }
        if confirm_password.is_empty() {
            // Not an error to show yet, but nothing to save either.
            e.incomplete = true;
        } else if confirm_password != new_password {
            e.confirm = Some(FieldError::PasswordMismatch);
        }
    }
    e
}

/// The second factor the server will ask for to save `changes` (as
/// [`changes`] makes them): an e-mail or password change needs one, none
/// when two-factor is off on the server. The server's first active method
/// (`getMethodByNameOrFirstActiveForUser` of `server/lib/2fa/code`): TOTP
/// when its setting is on and the user has it (`TOTPCheck.isEnabled`),
/// then e-mail codes when their setting is on, the user has them, has a
/// verified address and is no OAuth user unless the server allows e-mail
/// codes for them (`EmailCheck.isEnabled`; a record without
/// `isOAuthUser` counts as one), else the current password (the server's
/// fallback when a second factor is required). `users.updateOwnBasicInfo`
/// allows one call per minute, so the save is sent once, already carrying
/// it.
pub fn factor(ws: &Workspace, changes: &Map<String, Value>) -> Factor {
    let settings = ws.settings();
    if !settings.bool_or("Accounts_TwoFactorAuthentication_Enabled", true) {
        return Factor::None;
    }
    if !(changes.contains_key("email") || changes.contains_key("newPassword")) {
        return Factor::None;
    }
    let Some(me) = ws.me() else {
        return Factor::Password;
    };
    if settings.bool_or("Accounts_TwoFactorAuthentication_By_TOTP_Enabled", true)
        && me.totp_enabled()
    {
        return Factor::Totp;
    }
    let oauth_allowed = settings.bool_or(
        "Accounts_twoFactorAuthentication_email_available_for_OAuth_users",
        true,
    );
    if settings.bool_or("Accounts_TwoFactorAuthentication_By_Email_Enabled", true)
        && (oauth_allowed || me.is_oauth_user == Some(false))
        && me.email_2fa_enabled()
        && me.emails.iter().flatten().any(|e| e.verified)
    {
        return Factor::Email;
    }
    Factor::Password
}

/// `updateOwnBasicInfo` answered `user`: keeps the own record current (the
/// realtime `userData` diff may lag or miss fields). Each field copied from
/// the answer takes the answer's mark with it. Returns the record the form
/// is filled from again.
pub fn saved(ws: &mut Workspace, user: &User) -> User {
    let Some(mut me) = ws.me().cloned() else {
        return user.clone();
    };
    let (b, from) = (&mut me.bounded, &user.bounded);
    if user.name.is_some() {
        me.name = user.name.clone();
        b.name_cut = from.name_cut;
    }
    if from.username_over {
        // Never the old one: another user may take it.
        me.username = None;
        b.username_over = true;
    } else if user.username.is_some() {
        me.username = user.username.clone();
        b.username_over = false;
    }
    me.nickname = user.nickname.clone();
    b.nickname_cut = from.nickname_cut;
    me.bio = user.bio.clone();
    b.bio_cut = from.bio_cut;
    if user.status_text.is_some() {
        me.status_text = user.status_text.clone();
        b.status_text_cut = from.status_text_cut;
    }
    if user.emails.is_some() {
        me.emails = user.emails.clone();
    }
    ws.edit_me(me.clone());
    me
}

/// `pw.getPolicy`: `[["get-password-policy-minLength", {"minLength": 14}], …]`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PasswordPolicy {
    pub enabled: bool,
    pub rules: Vec<PolicyRule>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyRule {
    MinLength(usize),
    MaxLength(usize),
    /// No run of the same character longer than this.
    MaxRepeating(usize),
    Lowercase,
    Uppercase,
    Number,
    Special,
}

impl PasswordPolicy {
    pub fn parse(v: &Value) -> Self {
        let enabled = v.get("enabled").and_then(Value::as_bool).unwrap_or(false);
        let mut rules = Vec::new();
        let mut forbid_repeating = false;
        let mut repeat_count = None;
        for entry in v
            .get("policy")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(key) = entry.get(0).and_then(Value::as_str) else {
                continue;
            };
            let num = |k: &str| {
                entry
                    .get(1)
                    .and_then(|p| p.get(k))
                    .and_then(Value::as_u64)
                    .map(|n| n as usize)
            };
            match key.trim_start_matches("get-password-policy-") {
                "minLength" => rules.extend(num("minLength").map(PolicyRule::MinLength)),
                "maxLength" => rules.extend(num("maxLength").map(PolicyRule::MaxLength)),
                "forbidRepeatingCharacters" => forbid_repeating = true,
                "forbidRepeatingCharactersCount" => {
                    repeat_count = num("forbidRepeatingCharactersCount")
                }
                "mustContainAtLeastOneLowercase" => rules.push(PolicyRule::Lowercase),
                "mustContainAtLeastOneUppercase" => rules.push(PolicyRule::Uppercase),
                "mustContainAtLeastOneNumber" => rules.push(PolicyRule::Number),
                "mustContainAtLeastOneSpecialCharacter" => rules.push(PolicyRule::Special),
                _ => {}
            }
        }
        if forbid_repeating {
            rules.push(PolicyRule::MaxRepeating(repeat_count.unwrap_or(3)));
        }
        Self { enabled, rules }
    }

    /// Rules `password` does not satisfy (empty when the policy is off).
    pub fn unmet(&self, password: &str) -> Vec<PolicyRule> {
        if !self.enabled {
            return Vec::new();
        }
        self.rules
            .iter()
            .copied()
            .filter(|r| !r.satisfied(password))
            .collect()
    }
}

impl PolicyRule {
    pub fn satisfied(self, p: &str) -> bool {
        match self {
            Self::MinLength(n) => p.chars().count() >= n,
            Self::MaxLength(n) => p.chars().count() <= n,
            Self::MaxRepeating(n) => {
                let mut run = 0;
                let mut prev = None;
                for c in p.chars() {
                    run = if prev == Some(c) { run + 1 } else { 1 };
                    prev = Some(c);
                    if run > n {
                        return false;
                    }
                }
                true
            }
            Self::Lowercase => p.chars().any(|c| c.is_ascii_lowercase()),
            Self::Uppercase => p.chars().any(|c| c.is_ascii_uppercase()),
            Self::Number => p.chars().any(|c| c.is_ascii_digit()),
            Self::Special => p
                .chars()
                .any(|c| !c.is_ascii_alphanumeric() && !c.is_whitespace()),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::permissions::own_profile_locks;
    use crate::workspace::Change;
    use rocketchat::models::{Email, Setting};
    use serde_json::json;

    fn me() -> User {
        User {
            id: "u1".into(),
            username: Some("alice".into()),
            name: Some("Alice".into()),
            emails: Some(vec![Email {
                address: "alice@x.io".into(),
                verified: true,
            }]),
            ..Default::default()
        }
    }

    fn ws() -> Workspace {
        let mut ws = Workspace::new();
        ws.apply_me(me());
        ws
    }

    fn all() -> Allowed {
        Allowed::from(&Workspace::new())
    }

    fn set(ws: &mut Workspace, id: &str, value: bool) {
        ws.apply_setting(
            Change::Inserted,
            Setting {
                id: id.into(),
                value: json!(value),
                ..Default::default()
            },
        );
    }

    /// A form filled from the own record: (form, original, locks).
    fn form(ws: &Workspace) -> (Fields, Fields, ProfileEditLocks) {
        let me = ws.me().unwrap();
        let original = Fields::from_user(me);
        (original.clone(), original, own_profile_locks(me))
    }

    #[test]
    fn changes_only_contain_edited_allowed_fields() {
        let ws = ws();
        let (mut f, o, l) = form(&ws);
        assert_eq!(f.email, "alice@x.io");
        assert!(changes(&f, &o, all(), &l, "").is_empty());
        f.nickname = " nick ".into();
        f.name = "Alice".into();
        let c = changes(&f, &o, all(), &l, "Secret-pass-123!");
        assert_eq!(c.get("nickname"), Some(&json!("nick")));
        assert_eq!(c.get("newPassword"), Some(&json!("Secret-pass-123!")));
        assert!(!c.contains_key("name"));
        let mut locked = all();
        locked.password = false;
        assert!(!changes(&f, &o, locked, &l, "Secret-pass-123!").contains_key("newPassword"));
        // A password change without 2FA: the current password.
        assert_eq!(factor(&ws, &c), Factor::Password);
        assert_eq!(factor(&ws, &changes(&f, &o, all(), &l, "")), Factor::None);
    }

    #[test]
    fn settings_lock_fields() {
        let mut ws = ws();
        set(&mut ws, "Accounts_AllowUsernameChange", false);
        let a = Allowed::from(&ws);
        assert!(!a.username && a.name && a.email);
        let (mut f, o, l) = form(&ws);
        f.username = "bob".into();
        assert!(changes(&f, &o, a, &l, "").is_empty());
        set(&mut ws, "Accounts_AllowUserProfileChange", false);
        let a = Allowed::from(&ws);
        assert!(!a.name && !a.email && !a.password && !a.status_text);
    }

    #[test]
    fn validation_errors_per_field() {
        let ws = ws();
        let policy = PasswordPolicy {
            enabled: true,
            rules: vec![PolicyRule::MinLength(8)],
        };
        let (mut f, o, l) = form(&ws);
        assert_eq!(
            check_fields(&f, &o, &l, "", "", &policy),
            FieldErrors::default()
        );
        f.name = "a<b".into();
        f.email = "nope".into();
        f.nickname = "n".repeat(MAX_NICKNAME + 1);
        f.bio = "b".repeat(MAX_BIO + 1);
        f.status_text = "s".repeat(MAX_STATUS_TEXT + 1);
        assert!(check_fields(&f, &o, &l, "short", "", &policy).incomplete);
        assert_eq!(
            check_fields(&f, &o, &l, "short", "other", &policy),
            FieldErrors {
                name: Some(FieldError::NameChars),
                email: Some(FieldError::Email),
                nickname: Some(FieldError::TooLong { max: MAX_NICKNAME }),
                bio: Some(FieldError::TooLong { max: MAX_BIO }),
                status_text: Some(FieldError::TooLong {
                    max: MAX_STATUS_TEXT
                }),
                password: Some(FieldError::PasswordPolicy),
                confirm: Some(FieldError::PasswordMismatch),
                incomplete: false,
            }
        );
        f.name = "  ".into();
        assert_eq!(
            check_fields(&f, &o, &l, "", "", &policy).name,
            Some(FieldError::Required)
        );
        assert!(valid_email("a.b@c.de") && !valid_email("a@b") && !valid_email("a b@c.d"));
    }

    #[test]
    fn save_carries_its_second_factor() {
        let mut ws = ws();
        let (mut f, o, l) = form(&ws);
        f.nickname = "nick".into();
        assert_eq!(factor(&ws, &changes(&f, &o, all(), &l, "")), Factor::None);
        f.email = "new@x.io".into();
        let c = changes(&f, &o, all(), &l, "");
        assert_eq!(factor(&ws, &c), Factor::Password);
        let mut with = |totp: bool, email: bool| {
            let mut me = ws.me().cloned().unwrap();
            me.services = Some(
                serde_json::from_value(json!({
                    "totp": {"enabled": totp}, "email2fa": {"enabled": email}
                }))
                .unwrap(),
            );
            ws.apply_me(me);
            factor(&ws, &c)
        };
        assert_eq!(with(false, true), Factor::Email);
        assert_eq!(with(true, true), Factor::Totp);
        set(&mut ws, "Accounts_TwoFactorAuthentication_Enabled", false);
        assert_eq!(factor(&ws, &c), Factor::None);
    }

    /// The factor follows the server's first active method: a method whose
    /// setting is off, e-mail codes without a verified address and e-mail
    /// codes of an OAuth user the server refuses them to fall through to
    /// the next one, down to the current password.
    #[test]
    fn the_factor_follows_the_servers_methods() {
        let mut ws = ws();
        let (mut f, o, l) = form(&ws);
        f.email = "new@x.io".into();
        let c = changes(&f, &o, all(), &l, "");
        let p = changes(&o.clone(), &o, all(), &l, "pw");
        let mut me = ws.me().cloned().unwrap();
        me.services = Some(
            serde_json::from_value(json!({
                "totp": {"enabled": true}, "email2fa": {"enabled": true}
            }))
            .unwrap(),
        );
        ws.apply_me(me.clone());
        assert_eq!(factor(&ws, &c), Factor::Totp);
        assert_eq!(factor(&ws, &p), Factor::Totp);
        set(
            &mut ws,
            "Accounts_TwoFactorAuthentication_By_TOTP_Enabled",
            false,
        );
        assert_eq!(factor(&ws, &c), Factor::Email);
        set(
            &mut ws,
            "Accounts_TwoFactorAuthentication_By_Email_Enabled",
            false,
        );
        assert_eq!(factor(&ws, &c), Factor::Password);
        set(
            &mut ws,
            "Accounts_TwoFactorAuthentication_By_Email_Enabled",
            true,
        );
        // No verified address: the server mails no code.
        me.emails = Some(vec![Email {
            address: "alice@x.io".into(),
            verified: false,
        }]);
        ws.apply_me(me.clone());
        assert_eq!(factor(&ws, &c), Factor::Password);
        me.emails = None;
        ws.apply_me(me.clone());
        assert_eq!(factor(&ws, &p), Factor::Password);
        me.emails = Some(vec![
            Email {
                address: "old@x.io".into(),
                verified: false,
            },
            Email {
                address: "alice@x.io".into(),
                verified: true,
            },
        ]);
        ws.apply_me(me.clone());
        assert_eq!(factor(&ws, &c), Factor::Email);
        // OAuth users: e-mail codes only when the server allows them.
        set(
            &mut ws,
            "Accounts_twoFactorAuthentication_email_available_for_OAuth_users",
            false,
        );
        me.is_oauth_user = Some(true);
        ws.apply_me(me.clone());
        assert_eq!(factor(&ws, &c), Factor::Password);
        me.is_oauth_user = None;
        ws.apply_me(me.clone());
        assert_eq!(factor(&ws, &c), Factor::Password);
        me.is_oauth_user = Some(false);
        ws.apply_me(me.clone());
        assert_eq!(factor(&ws, &c), Factor::Email);
        set(
            &mut ws,
            "Accounts_twoFactorAuthentication_email_available_for_OAuth_users",
            true,
        );
        me.is_oauth_user = Some(true);
        ws.apply_me(me);
        assert_eq!(factor(&ws, &c), Factor::Email);
    }

    /// The answer of a save is not `/me`: a user that is not confirmed stays
    /// so, with what was saved; a confirmed one stays confirmed.
    #[test]
    fn a_save_confirms_no_user() {
        let mut ws = ws();
        let renamed = |name: &str| User {
            name: Some(name.into()),
            ..me()
        };
        saved(&mut ws, &renamed("One"));
        assert!(!ws.me_unconfirmed());
        ws.note_me_unconfirmed();
        saved(&mut ws, &renamed("Two"));
        assert!(ws.me_unconfirmed());
        assert_eq!(ws.me().and_then(|m| m.name.as_deref()), Some("Two"));
        ws.apply_me_read(renamed("Two"), std::time::Instant::now());
        assert!(!ws.me_unconfirmed());
    }

    /// The own record with `name` 400 characters, `nickname` and `bio`
    /// 70 KiB: cut and marked by the gate.
    fn cut_me() -> User {
        let long = "x".repeat(70 * 1024);
        let me: User = serde_json::from_value(json!({
            "_id": "u1", "username": "alice", "name": "n".repeat(400),
            "nickname": long, "bio": long, "statusText": "away",
            "emails": [{"address": "alice@x.io", "verified": true}]
        }))
        .unwrap();
        assert!(me.bounded.name_cut && me.bounded.nickname_cut && me.bounded.bio_cut);
        me
    }

    /// A cut name, nickname or bio is never sent back, and its length does
    /// not fail the checks.
    #[test]
    fn a_cut_name_is_never_sent() {
        let mut ws = Workspace::new();
        ws.apply_me(cut_me());
        let (mut f, o, l) = form(&ws);
        f.name = "Alice".into();
        f.nickname = "nick".into();
        f.bio.push('!');
        f.status_text = "busy".into();
        assert_eq!(
            Value::Object(changes(&f, &o, all(), &l, "")),
            json!({"statusText": "busy"})
        );
        assert_eq!(
            check_fields(&f, &o, &l, "", "", &PasswordPolicy::default()),
            FieldErrors::default()
        );
    }

    /// A save takes the marks of the fields it copies from the answer.
    #[test]
    fn saved_takes_the_answer_and_its_marks() {
        let mut ws = Workspace::new();
        ws.apply_me(cut_me());
        let mut answer = me();
        answer.name = Some("Alice".into());
        answer.nickname = Some("nick".into());
        answer.bio = Some("bio".into());
        let rec = saved(&mut ws, &answer);
        let m = ws.me().unwrap();
        assert_eq!(m.name.as_deref(), Some("Alice"));
        assert_eq!(m.status_text.as_deref(), Some("away"));
        assert!(!m.bounded.name_cut && !m.bounded.nickname_cut && !m.bounded.bio_cut);
        assert_eq!(Fields::from_user(&rec), Fields::from_user(m));
        assert!(!own_profile_locks(&rec).any());
        // An answer whose username is over its bound clears it.
        let over: User = serde_json::from_value(
            json!({"_id": "u1", "username": "u".repeat(300), "name": "Alice"}),
        )
        .unwrap();
        assert!(over.bounded.username_over);
        saved(&mut ws, &over);
        let m = ws.me().unwrap();
        assert_eq!(m.username, None);
        assert!(m.bounded.username_over);
        assert_eq!(m.bio, None);
        // Without an own record, the answer itself.
        let mut empty = Workspace::new();
        assert_eq!(saved(&mut empty, &answer), answer);
        assert!(empty.me().is_none());
    }

    #[test]
    fn an_ordinary_save_sends_todays_body() {
        let ws = ws();
        let (mut f, o, l) = form(&ws);
        f.name = " Alice B ".into();
        f.username = "alice2".into();
        f.nickname = "nick".into();
        f.bio = "bio".into();
        f.status_text = "busy".into();
        assert_eq!(
            Value::Object(changes(&f, &o, all(), &l, "")),
            json!({
                "name": "Alice B", "username": "alice2", "nickname": "nick",
                "bio": "bio", "statusText": "busy"
            })
        );
    }

    /// `pw.getPolicy` of the dev server (Rocket.Chat 8.9.1, as `alice`).
    #[test]
    fn password_policy_parses_the_dev_answer() {
        let v: Value =
            serde_json::from_str(include_str!("../tests/fixtures/pw_get_policy.json")).unwrap();
        let p = PasswordPolicy::parse(&v);
        assert!(p.enabled);
        assert_eq!(
            p.rules,
            vec![
                PolicyRule::MinLength(14),
                PolicyRule::Lowercase,
                PolicyRule::Uppercase,
                PolicyRule::Number,
                PolicyRule::Special,
                PolicyRule::MaxRepeating(3),
            ]
        );
        assert_eq!(
            p.unmet("short"),
            vec![
                PolicyRule::MinLength(14),
                PolicyRule::Uppercase,
                PolicyRule::Number,
                PolicyRule::Special
            ]
        );
        assert!(p.unmet("Another-pass-5678!").is_empty());
        assert_eq!(
            p.unmet("Aaaaa-pass-5678!"),
            vec![PolicyRule::MaxRepeating(3)]
        );
        let off = PasswordPolicy::parse(&json!({"enabled": false, "policy": []}));
        assert!(off.unmet("x").is_empty());
    }

    #[test]
    fn has_password_reads_the_services() {
        let mut ws = ws();
        let read = |ws: &Workspace| (has_local_password(ws), Allowed::from(ws).has_password);
        assert_eq!(read(&ws), (None, false), "no services");
        assert_eq!(read(&Workspace::new()), (None, false), "no record");
        for (services, has) in [
            (json!({}), false),
            (json!({"password": {}}), false),
            (json!({"password": {"exists": false}}), false),
            (json!({"password": {"exists": true}}), true),
        ] {
            let mut me = me();
            me.services = Some(serde_json::from_value(services.clone()).unwrap());
            ws.apply_me(me);
            assert_eq!(read(&ws), (Some(has), has), "{services}");
        }
    }
}
