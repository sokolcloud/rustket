//! The user's own record: the fields of the profile, the picture, the e-mail
//! address and the password with their second factor, in the records, on the
//! sockets, refused, on command, in the list and by another client, and the
//! same in the scene `manage` through the facade.

use rustket_ffi::{
    CredentialFactor, FieldState, OwnProfile, PasswordRule, ProfileEdits, Refusal, SignedOutReason,
};
use sha2::{Digest as _, Sha256};

use super::changes::{of_room, of_sub};
use super::files::Folder;
use super::inviting::{ALLOTMENT, kind_of};
use super::joining::{unfit, unknown};
use super::people::{bare, thrown};
use super::reading::Raw;
use super::sending::{Socket, names};
use super::*;

const SAVE: &str = "users.updateOwnBasicInfo";
const METHOD: &str = "saveUserProfile";
const CUP: &[u8] = include_bytes!("../../src/files/cup-red.jpg");
const PNG: &[u8] = include_bytes!("../../src/avatar.png");
const GOOD: &str = "Radish-and-Leek-7";
const ADDRESS: &str = "may@garden.example";
const CODE: &str = "123456";

pub fn digest(text: &str) -> String {
    let digest = Sha256::digest(text.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl Raw {
    /// A call with more headers, `Content-Type` among them.
    fn with(&self, name: &str, more: &[(&str, &str)], body: &str) -> Option<(u16, Value)> {
        let [id, token] = &self.who;
        let mut headers = vec![(id.0, id.1.as_str()), (token.0, token.1.as_str())];
        headers.extend(more);
        let path = format!("/api/v1/{name}");
        let (status, body) = http(&self.url, "POST", &path, &headers, body)?;
        Some((status, serde_json::from_str(&body).unwrap_or(Value::Null)))
    }

    /// Saves these fields, with a second factor.
    fn save(&self, data: &Value, factor: Option<(&str, &str)>) -> (u16, Value) {
        let (method, code) = factor.unwrap_or_default();
        let headers = [("x-2fa-method", method), ("x-2fa-code", code)];
        let body = json!({"data": data}).to_string();
        self.with(SAVE, &headers, &body).unwrap()
    }

    fn kind(&self, data: &Value, factor: Option<(&str, &str)>) -> Value {
        let (status, body) = self.save(data, factor);
        assert!(matches!(status, 200 | 400), "{status}");
        body["errorType"].clone()
    }

    /// A picture under this field's name.
    fn avatar(&self, field: &str, mime: &str, bytes: &str) -> (u16, Value) {
        let body = format!(
            "--b\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"me\"\r\n\
             Content-Type: {mime}\r\n\r\n{bytes}\r\n--b--\r\n"
        );
        let headers = [("Content-Type", "multipart/form-data; boundary=b")];
        self.with("users.setAvatar", &headers, &body).unwrap()
    }
}

#[test]
fn the_record_of_manage_has_every_field() {
    let p = Program::start();
    let (_, raw) = p.managed();
    let me = raw.ok("me");
    assert_eq!(
        (&me["name"], &me["username"], &me["nickname"]),
        (&json!("Maya Chen"), &json!("maya"), &json!("May"))
    );
    assert!(me["bio"].is_string() && me["statusText"].is_string());
    let all = super::reading::list(&me["emails"]);
    let verified: Vec<_> = all.iter().map(|one| one["verified"] == true).collect();
    assert_eq!(verified, [true, false]);
    assert_eq!(me["services"]["password"]["exists"], true);
}

#[test]
fn each_field_of_the_profile_is_saved() {
    let p = Program::start();
    let (id, raw) = p.managed();
    let mut socket = Socket::new(&p, id, &raw);
    socket.also("notify-user", "demo-maya/userData");
    socket.also("notify-logged", "Users:NameChanged");
    for (field, sent, value, renamed) in [
        ("nickname", " Mae ", json!("Mae"), false),
        ("bio", "", Value::Null, false),
        ("statusText", "Weeding", json!("Weeding"), false),
        ("name", " Maya Lin ", json!("Maya Lin"), true),
    ] {
        let (status, answer) = raw.save(&json!({field: sent}), None);
        assert_eq!(status, 200, "{field}");
        assert_eq!(answer["user"][field], value, "{field}");
        // The preferences are in the user's record, and not in this answer.
        assert!(answer["user"]["settings"].get("preferences").is_none());
        let me = raw.ok("me");
        assert!(me["settings"]["preferences"].is_object());
        assert_eq!(me[field], value, "{field}");
        let events = socket.heard();
        let mut own = events.iter().filter(|(name, _)| name.contains("userData"));
        let last = own.next_back().unwrap();
        assert_eq!(last.1[0]["diff"][field], value, "{field}");
        assert!(last.1[0]["diff"]["settings"]["preferences"].is_object());
        let hit = events.iter().any(|(name, _)| name.contains("NameChanged"));
        assert_eq!(hit, renamed, "{field}");
    }
    let (status, _) = raw.save(&json!({}), None);
    assert_eq!(status, 200);
    let body = json!({"data": {}, "customFields": {"bed": "12"}});
    let answer = raw.done(SAVE, &body);
    assert_eq!(answer["user"]["customFields"]["bed"], "12");
    let of = |fields: Value| json!({"fields": fields, "saved": fields, "factor": null});
    assert_eq!(
        p.writes(id)[..2],
        [
            json!(["updateOwnBasicInfo", null, of(json!(["nickname"])), true]),
            json!(["updateOwnBasicInfo", null, of(json!(["bio"])), true])
        ]
    );
}

/// The name stands in the rooms, the messages and the mentions.
#[test]
fn a_new_user_name_is_everywhere() {
    let p = Program::start();
    let (id, raw) = p.managed();
    p.room(
        id,
        &format!("do=message&rid={ALLOTMENT}&from=leo&text=hello&mention=me"),
    );
    let own = json!({"message": {"_id": "own-1", "rid": ALLOTMENT, "msg": "once"}});
    raw.done("chat.sendMessage", &own);
    let edit = json!({"roomId": ALLOTMENT, "msgId": "own-1", "text": "twice"});
    raw.done("chat.update", &edit);
    let mute = json!({"roomId": ALLOTMENT, "username": "maya"});
    raw.done("rooms.muteUser", &mute);
    let muted = || raw.info(ALLOTMENT)["muted"].clone();
    assert_eq!(muted(), json!(["tomas", "maya"]));
    let mut socket = Socket::new(&p, id, &raw);
    socket.also("notify-logged", "Users:NameChanged");
    assert_eq!(raw.save(&json!({"username": "may.chen"}), None).0, 200);
    let events = socket.heard();
    let all = names(&events);
    assert_eq!(all[0], "notify-logged Users:NameChanged ");
    let who = json!([{"_id": "demo-maya", "username": "may.chen", "name": "Maya Chen"}]);
    assert_eq!(events[0].1, who);
    assert!(all.contains(&&*of_sub(ALLOTMENT)));
    assert!(all.contains(&&*of_room(ALLOTMENT)));
    let me = raw.ok("me");
    assert_eq!(me["username"], "may.chen");
    assert!(me["avatarUrl"].as_str().unwrap().ends_with("/may.chen"));
    assert_eq!(raw.sub(ALLOTMENT)["u"]["username"], "may.chen");
    assert_eq!(raw.info(ALLOTMENT)["u"]["username"], "may.chen");
    assert_eq!(muted(), json!(["tomas", "may.chen"]));
    let edited = raw.message("own-1");
    for key in ["u", "editedBy"] {
        assert_eq!(edited[key]["username"], "may.chen", "{key}");
    }
    let all = raw.messages(ALLOTMENT);
    let hello = all.iter().find(|m| m["mentions"][0].is_object()).unwrap();
    assert_eq!(hello["msg"], "@may.chen hello");
    assert_eq!(hello["mentions"][0]["username"], "may.chen");
    assert!(
        raw.members(ALLOTMENT).contains(&"may.chen".to_owned()),
        "a member"
    );
    // Her own in another casing is free, and somebody else's is not.
    assert_eq!(raw.save(&json!({"username": "May.Chen"}), None).0, 200);
    let text = "Could not save user identity";
    let refused = thrown(text, "error-could-not-save-identity", METHOD);
    for name in ["Priya", "council", "two words", "admin"] {
        let answer = raw.refused(SAVE, &json!({"data": {"username": name}}));
        assert_eq!(answer, refused, "{name}");
    }
    let here = raw.kind(&json!({"username": "here"}), None);
    assert_eq!(here, "error-blocked-username");
}

#[test]
fn a_profile_is_refused_as_the_server_does() {
    let p = Program::start();
    let (id, raw) = p.managed();
    let refused = |data: Value| raw.refused(SAVE, &json!({"data": data}));
    let text = "must have required property 'data'";
    assert_eq!(raw.refused(SAVE, &json!({})), unfit(text));
    let text = "must NOT have additional properties";
    assert_eq!(refused(json!({"colour": "red"})), unfit(text));
    assert_eq!(refused(json!({"bio": 1})), unfit("must be string"));
    let text = "Name contains invalid characters";
    assert_eq!(refused(json!({"name": "M<a"})), bare(text));
    for (field, most, kind, text) in [
        (
            "bio",
            260,
            "error-bio-size-exceeded",
            "Bio size exceeds 260 characters",
        ),
        (
            "nickname",
            120,
            "error-nickname-size-exceeded",
            "Nickname size exceeds 120 characters",
        ),
    ] {
        assert_eq!(raw.save(&json!({field: "x".repeat(most)}), None).0, 200);
        // Two units each.
        let long = "\u{1f331}".repeat(most / 2) + "x";
        // What the server saves before it stays.
        let name = format!("With {field}");
        let answer = refused(json!({"name": name, field: long}));
        assert_eq!(answer, thrown(text, kind, METHOD));
        assert_eq!(raw.ok("me")["name"], name);
        let fields = json!({"fields": ["name", field], "saved": ["name"], "factor": null});
        let last = p.writes(id).pop().unwrap();
        assert_eq!(last, json!(["updateOwnBasicInfo", null, fields, false]));
    }
    // What the workspace does not allow; the same value is no change.
    let me = raw.ok("me");
    for (setting, field, text) in [
        (
            "Accounts_AllowUsernameChange",
            "username",
            "Edit username is not allowed",
        ),
        (
            "Accounts_AllowRealNameChange",
            "name",
            "Edit user real name is not allowed",
        ),
        (
            "Accounts_AllowUserStatusMessageChange",
            "statusText",
            "Edit user status is not allowed",
        ),
    ] {
        p.setting(id, setting, "false");
        let answer = refused(json!({field: "other"}));
        let [error, kind, mut details] =
            thrown(text, "error-action-not-allowed", "insertOrUpdateUser");
        details["action"] = json!("Update_user");
        assert_eq!(answer, [error, kind, details], "{field}");
        // That of the status text is looked at once more.
        let answer = raw.kind(&json!({field: me[field]}), None);
        let expected = match field {
            "statusText" => json!("error-not-allowed"),
            _ => Value::Null,
        };
        assert_eq!(answer, expected, "{field}");
    }
    for (setting, data) in [
        ("Accounts_AllowEmailChange", json!({"email": ADDRESS})),
        ("Accounts_AllowPasswordChange", json!({"newPassword": GOOD})),
    ] {
        p.setting(id, setting, "false");
        let proof = Some(("password", &*digest("any")));
        assert_eq!(raw.kind(&data, proof), "error-action-not-allowed");
    }
    p.setting(id, "Accounts_AllowUserProfileChange", "false");
    let answer = refused(json!({"bio": "x"}));
    assert_eq!(answer, thrown("Not allowed", "error-not-allowed", METHOD));
}

/// Signs in with this password.
fn status_of(url: &str, password: &str) -> u16 {
    let body = json!({"user": "any", "password": password}).to_string();
    http(url, "POST", "/api/v1/login", &[], &body).unwrap().0
}

#[test]
fn a_new_password_takes_a_factor_and_ends_the_other_logins() {
    let p = Program::start();
    let (id, raw) = p.managed();
    let mut socket = Socket::new(&p, id, &raw);
    let other = Raw::new(&raw.url);
    let data = json!({"newPassword": GOOD});
    let right = digest("any");
    for (proof, kind) in [
        (None, "totp-required"),
        (Some(("password", &*digest("other"))), "totp-invalid"),
        // Not in plain.
        (Some(("password", "any")), "totp-invalid"),
        (Some(("totp", CODE)), "totp-invalid"),
    ] {
        // Before any password was chosen the mock takes every one but this.
        let wrong = proof.map(|(m, c)| (m, if c == digest("other") { WRONG } else { c }));
        let (status, body) = raw.save(&data, wrong);
        assert_eq!((status, &body["errorType"]), (400, &json!(kind)));
    }
    let proof = Some(("password", &*right));
    for (password, kind) in [
        ("any", "error-password-same-as-current"),
        ("radish", "error-password-policy-not-met"),
    ] {
        let data = json!({"newPassword": password});
        assert_eq!(raw.kind(&data, proof), kind, "{password}");
    }
    assert_eq!(raw.save(&data, proof).0, 200);
    // The one that asked goes on, and no socket closes.
    assert_eq!(raw.get("me").0, 200);
    assert_eq!(other.get("me").0, 401);
    let events = socket.heard();
    assert_eq!(events.len(), 1);
    assert!(events[0].0.starts_with("notify-user userData updated "));
    assert_eq!(
        [status_of(&raw.url, "any"), status_of(&raw.url, GOOD)],
        [401, 200]
    );

    // The old ones are refused only where the server remembers them: that of
    // the sign-in, and five beside the one of now.
    p.setting(id, "Accounts_Password_History_Enabled", "true");
    p.setting(id, "Accounts_Password_Policy_Enabled", "false");
    let change = |now: &str, next: &str| {
        let now = digest(now);
        let data = json!({"newPassword": next});
        raw.kind(&data, Some(("password", &*now)))
    };
    let old = "error-password-in-history";
    assert_eq!(change(GOOD, "any"), old);
    let all = [GOOD, "No. 2", "No. 3", "No. 4", "No. 5", "No. 6"];
    for pair in all.windows(2) {
        assert_eq!(change(pair[0], pair[1]), Value::Null, "{pair:?}");
    }
    // Six are there by now, and the one of the sign-in is the seventh.
    assert_eq!(change("No. 6", GOOD), old);
    assert_eq!(change("No. 6", "No. 6"), "error-password-same-as-current");
    assert_eq!(change("No. 6", "any"), Value::Null);
    assert_eq!(change("any", "No. 2"), old);
    p.setting(id, "Accounts_Password_History_Enabled", "false");
    assert_eq!(change("any", "No. 2"), Value::Null);
}

/// The password of the form is the digest too, and a code says its method.
#[test]
fn a_factor_is_taken_as_the_server_does() {
    let p = Program::start();
    let (id, raw) = p.managed();
    let right = digest("any");
    let form = |typed: &str| json!({"email": ADDRESS, "currentPassword": typed});
    assert_eq!(raw.kind(&form("any"), None), "totp-invalid");
    assert_eq!(raw.save(&form(&right), None).0, 200);
    p.ok("POST", &format!("/__mock/own?id={id}&do=verified"));

    p.ok("POST", &format!("/__mock/factor?id={id}&value=app"));
    let data = json!({"email": "x@garden.example"});
    for lone in [("", CODE), ("totp", "")] {
        assert_eq!(raw.kind(&data, Some(lone)), "totp-required", "{lone:?}");
    }
    assert_eq!(raw.save(&data, Some(("totp", CODE))).0, 200);
}

/// A code by mail rests while no address is verified.
#[test]
fn a_code_by_mail_comes_back_with_a_verified_address() {
    use CredentialFactor as F;
    let p = Program::start();
    let (id, raw) = p.managed();
    let (app, _) = App::listed(&raw.url);
    let own = |query: &str| p.ok("POST", &format!("/__mock/own?id={id}&{query}"));
    p.ok("POST", &format!("/__mock/factor?id={id}&value=mail"));
    let factor = |factor| {
        wait("the factor", || profile(&app).credentials.factor == factor);
        let enabled = &raw.ok("me")["services"]["email2fa"]["enabled"];
        assert_eq!(*enabled, true);
    };
    let asked = || {
        let (_, body) = raw.save(&json!({"email": "x@garden.example"}), None);
        body["details"]["method"].clone()
    };
    factor(F::Email);
    assert_eq!(status_of(&raw.url, "any"), 401);
    own(&format!("do=email&value={ADDRESS}"));
    factor(F::Password);
    assert_eq!(
        (asked(), status_of(&raw.url, "any")),
        (json!("password"), 200)
    );
    own("do=verified");
    factor(F::Email);
    assert_eq!((asked(), status_of(&raw.url, "any")), (json!("email"), 401));
}

/// Nothing is right for who has no password, until there is one.
#[test]
fn without_a_password_none_is_right() {
    use CredentialFactor as F;
    let p = Program::start();
    let (id, raw) = p.managed();
    let (app, _) = App::listed(&raw.url);
    let own = |query: &str| p.ok("POST", &format!("/__mock/own?id={id}&{query}"));
    own("do=no-password");
    let me = raw.ok("me");
    assert_eq!(me["isOAuthUser"], true);
    assert_eq!(App::new(&raw.url).login("any"), REFUSED);
    let tried = email(&app, ADDRESS, F::Password, Some("any"));
    assert_eq!(kind_of(tried), "TwoFactorInvalid");
    assert_eq!(raw.ok("me")["emails"], me["emails"]);

    // With a code of the app the address is saved, and the server leaves out a
    // password for who has none.
    p.ok("POST", &format!("/__mock/factor?id={id}&value=app"));
    let data = json!({"email": ADDRESS, "newPassword": GOOD});
    let (status, answer) = raw.save(&data, Some(("totp", CODE)));
    assert_eq!(status, 200);
    assert_eq!(answer["user"]["services"]["password"]["exists"], false);
    let fields = json!({"fields": ["email", "newPassword"], "saved": ["email"],
                        "factor": "totp"});
    let writes = p.writes(id);
    assert_eq!(writes.last().unwrap()[2], fields);
    p.ok("POST", &format!("/__mock/factor?id={id}&value=none"));
    assert_eq!(status_of(&raw.url, GOOD), 401);

    own(&format!("do=password&value={GOOD}"));
    assert_eq!(status_of(&raw.url, GOOD), 200);
}

/// The digest that is never right.
const WRONG: &str = "8810ad581e59f2bc3928b261707a71308f7e139eb04820366dc4d5c18d980225";

#[test]
fn a_new_address_takes_the_users_own_factor() {
    for (factor, method) in [("app", "totp"), ("mail", "email"), ("password", "password")] {
        let p = Program::start();
        let (id, raw) = p.managed();
        p.ok("POST", &format!("/__mock/factor?id={id}&value={factor}"));
        let data = json!({"email": ADDRESS});
        let (_, body) = raw.save(&data, None);
        assert_eq!(body["errorType"], "totp-required");
        assert_eq!(body["details"]["method"], method, "{factor}");
        let any = digest("any");
        let code = if factor == "password" { &*any } else { CODE };
        for (address, kind) in [
            ("nowhere", "error-invalid-email"),
            ("leo@demo.rustket.local", "error-field-unavailable"),
        ] {
            let data = json!({"email": address});
            if factor != "mail" {
                assert_eq!(raw.kind(&data, Some((method, code))), kind);
            }
        }
        // The first address once more changes nothing.
        let (status, answer) = raw.save(&data, Some((method, code)));
        assert_eq!(status, 200, "{factor}");
        let own = json!([{"address": ADDRESS, "verified": false}]);
        assert_eq!(answer["user"]["emails"], own);
        assert!(answer["user"]["email"].is_null());
        assert_eq!(raw.ok("me")["emails"], own);
        // No code goes to an address that is not verified.
        if factor == "mail" {
            let (_, body) = raw.save(&json!({"email": "x@y.example"}), None);
            assert_eq!(body["details"]["method"], "password");
            let path = format!("/__mock/factor?id={id}&value=mail");
            assert_eq!(p.call("POST", &path).0, 400);
        }
        let value = json!({"fields": ["email"], "saved": ["email"], "factor": method});
        let hit = json!(["updateOwnBasicInfo", null, value, true]);
        assert!(p.writes(id).contains(&hit), "{factor}");
    }
    // Without second factors none is asked for.
    let p = Program::start();
    let (id, raw) = p.managed();
    p.ok("POST", &format!("/__mock/factor?id={id}&value=none"));
    assert_eq!(raw.save(&json!({"email": ADDRESS}), None).0, 200);
}

#[test]
fn the_policy_follows_its_settings() {
    let p = Program::start();
    let (id, raw) = p.managed();
    let path = "pw.getPolicy";
    let policy = || raw.ok(path);
    let rules = |policy: &Value| -> Vec<String> {
        let all = super::reading::list(&policy["policy"]);
        let name = |rule: &Value| {
            rule[0]
                .as_str()
                .unwrap()
                .replace("get-password-policy-", "")
        };
        all.iter().map(name).collect()
    };
    let all = policy();
    assert_eq!(all["policy"][0][1], json!({"minLength": 14}));
    let eight = [
        "minLength",
        "forbidRepeatingCharacters",
        "forbidRepeatingCharactersCount",
        "mustContainAtLeastOneLowercase",
        "mustContainAtLeastOneUppercase",
        "mustContainAtLeastOneNumber",
        "mustContainAtLeastOneSpecialCharacter",
    ];
    assert_eq!(rules(&all), eight);
    let any = digest("any");
    let proof = Some(("password", &*any));
    p.setting(id, "Accounts_Password_Policy_MaxLength", "20");
    for (password, unmet) in [
        ("Short-1", vec!["minLength"]),
        ("Radish-and-Leek-and-Dill-7", vec!["maxLength"]),
        ("Raaaadish-and-Leek-7", vec!["repeatingCharacters"]),
        ("RADISH-AND-LEEK-7", vec!["oneLowercase"]),
        ("radish-and-leek-7", vec!["oneUppercase"]),
        ("Radish-and-Leek-x", vec!["oneNumber"]),
        ("Radish and Leek 7", vec!["oneSpecial"]),
        (
            "radish",
            vec!["minLength", "oneUppercase", "oneNumber", "oneSpecial"],
        ),
    ] {
        let (status, body) = raw.save(&json!({"newPassword": password}), proof);
        assert_eq!(status, 400);
        let all = super::reading::list(&body["details"]);
        let name = |rule: &Value| rule["error"].as_str().unwrap().to_owned();
        let all: Vec<_> = all.iter().map(name).collect();
        let unmet: Vec<_> = unmet
            .iter()
            .map(|rule| format!("error-password-policy-not-met-{rule}"))
            .collect();
        assert_eq!(all, unmet, "{}", password.len());
    }
    p.setting(id, "Accounts_Password_Policy_AtLeastOneNumber", "false");
    assert!(!rules(&policy()).contains(&"mustContainAtLeastOneNumber".into()));
    p.setting(id, "Accounts_Password_Policy_Enabled", "false");
    let off = json!({"enabled": false, "policy": [], "success": true});
    assert_eq!(policy(), off);
    assert_eq!(raw.save(&json!({"newPassword": "x"}), proof).0, 200);
    for (how, status) in [("error", 500), ("not-found", 404)] {
        p.answer(id, "policy", how);
        assert_eq!(raw.get(path).0, status);
    }
}

#[test]
fn a_picture_is_refused_as_the_server_does() {
    let p = Program::start();
    let (id, raw) = p.managed();
    let error = |answer: (u16, Value)| {
        assert_eq!(answer.0, 400);
        answer.1["error"].as_str().unwrap().to_owned()
    };
    assert_eq!(
        error(raw.avatar("file", "image/png", "x")),
        "[invalid-field]"
    );
    let text = "Error: Input file contains unsupported image format [ufs: cannot upload file]";
    assert_eq!(error(raw.avatar("image", "image/png", "no picture")), text);
    p.setting(id, "FileUpload_MaxFileSize", "10");
    let refused = raw.avatar("image", "image/png", "more than ten");
    assert_eq!(error(refused), "[error-file-too-large]");
    let reset = |body: Value| raw.refused("users.resetAvatar", &body);
    let not = "Reset avatar is not allowed";
    let not = thrown(not, "error-not-allowed", "users.resetAvatar");
    assert_eq!(reset(json!({"username": "leo"})), not);
    assert_eq!(reset(json!({}))[1], "error-user-param-not-provided");
    p.setting(id, "Accounts_AllowUserAvatarChange", "false");
    assert_eq!(reset(json!({"userId": "demo-maya"})), not);
    let text = "Change avatar is not allowed [error-not-allowed]";
    assert_eq!(error(raw.avatar("image", "image/png", "x")), text);
    let writes = p.writes(id);
    assert_eq!(writes[1], json!(["setAvatar", null, {"bytes": 10}, false]));
    assert!(writes.iter().all(|w| w[3] == false));
}

fn profile(app: &App) -> OwnProfile {
    let a = app.account.clone();
    on_app(async move { a.profile().await }).unwrap()
}

fn save(app: &App, edits: ProfileEdits) -> Result<OwnProfile, FfiError> {
    let a = app.account.clone();
    on_app(async move { a.save_profile(edits).await })
}

fn password(
    app: &App,
    new: &str,
    factor: CredentialFactor,
    proof: Option<&str>,
) -> Result<OwnProfile, FfiError> {
    let (a, new) = (app.account.clone(), new.to_owned());
    let proof = proof.map(str::to_owned);
    on_app(async move { a.change_password(new, factor, proof).await })
}

fn email(
    app: &App,
    address: &str,
    factor: CredentialFactor,
    proof: Option<&str>,
) -> Result<OwnProfile, FfiError> {
    let (a, address) = (app.account.clone(), address.to_owned());
    let proof = proof.map(str::to_owned);
    on_app(async move { a.change_email(address, factor, proof).await })
}

fn bio(text: &str) -> ProfileEdits {
    ProfileEdits {
        bio: Some(text.into()),
        ..ProfileEdits::default()
    }
}

#[test]
fn the_app_saves_the_profile() {
    let p = Program::start();
    let (id, url) = p.server("manage");
    let (app, _) = App::listed(&url);
    let shown = profile(&app);
    assert_eq!(shown.nickname.value, "May");
    assert_eq!(shown.bio.value.lines().count(), 2);
    assert!(shown.avatar.change && shown.deletion.allowed);
    assert_eq!(shown.credentials.factor, CredentialFactor::Password);
    assert!(shown.email.unwrap().verified);
    let edits = ProfileEdits {
        name: Some("Maya Lin".into()),
        nickname: Some(String::new()),
        bio: Some("One line".into()),
    };
    let after = save(&app, edits).unwrap();
    let of = |p: &OwnProfile| {
        [
            p.name.value.clone(),
            p.nickname.value.clone(),
            p.bio.value.clone(),
        ]
    };
    assert_eq!(of(&after), ["Maya Lin", "", "One line"]);
    for (how, kind) in [
        ("cut", "Network"),
        ("error", "Server"),
        ("limit", "RateLimited"),
    ] {
        p.answer(id, "profile", how);
        assert_eq!(kind_of(save(&app, bio("never"))), kind);
        assert_eq!(profile(&app).bio.value, "One line");
    }
    p.answer(id, "profile", "lost");
    assert_eq!(kind_of(save(&app, bio("Lost"))), "Network");
    wait("the bio", || profile(&app).bio.value == "Lost");
    p.answer(id, "profile", "ok");
    // By another client.
    p.ok(
        "POST",
        &format!("/__mock/own?id={id}&do=bio&value=Elsewhere"),
    );
    wait("the bio of another", || {
        profile(&app).bio.value == "Elsewhere"
    });
    p.ok("POST", &format!("/__mock/own?id={id}&do=name&value=Maya"));
    wait("the name of another", || profile(&app).name.value == "Maya");
    p.setting(id, "Accounts_AllowRealNameChange", "false");
    wait("the lock", || {
        profile(&app).name.state == FieldState::Locked
    });
    assert_eq!(unknown(&p, id, &url), [""; 0]);
}

#[test]
fn the_app_sets_a_picture_and_takes_it_back() {
    let p = Program::start();
    let (id, url) = p.server("manage");
    let (app, _) = App::listed(&url);
    let raw = Raw::new(&url);
    let folder = Folder::new();
    let set = |bytes: &[u8]| {
        let file = folder.file("me.jpg", Some("image/jpeg"), bytes);
        let a = app.account.clone();
        on_app(async move { a.set_avatar(file).await })
    };
    // What a picture is, by what the server gives for its address.
    let served = || {
        let asset = app.asset(format!("{url}/avatar/maya?{}", now_ms()));
        asset.unwrap().bytes
    };
    let etag = || raw.ok("me")["avatarETag"].clone();
    let before = etag();
    set(CUP).unwrap();
    assert!(served() == CUP);
    let first = etag();
    assert!(first.is_string() && first != before);
    set(PNG_AS_JPEG).unwrap();
    assert_ne!(etag(), first);
    for (how, kind) in [("cut", "Network"), ("error", "Server")] {
        p.answer(id, "avatar", how);
        assert_eq!(kind_of(set(CUP)), kind);
        assert!(served() == PNG);
    }
    p.answer(id, "avatar", "lost");
    assert_eq!(kind_of(set(CUP)), "Network");
    assert!(served() == CUP);
    p.answer(id, "avatar", "ok");
    let a = app.account.clone();
    on_app(async move { a.reset_avatar().await }).unwrap();
    assert!(served() != CUP && etag().is_null());
    let writes = p.writes(id);
    let sent = json!({"bytes": CUP.len()});
    assert_eq!(writes[0], json!(["setAvatar", null, sent, true]));
    assert_eq!(
        writes.last().unwrap(),
        &json!(["resetAvatar", null, null, true])
    );
    // The app refuses what is too large by itself.
    p.setting(id, "FileUpload_MaxFileSize", "100");
    wait("the limit", || profile(&app).avatar.max_bytes == 100);
    assert!(set(CUP).is_err());
    assert_eq!(p.writes(id).len(), writes.len());
}

const PNG_AS_JPEG: &[u8] = PNG;

#[test]
fn the_app_changes_address_and_password_with_each_factor() {
    use CredentialFactor as F;
    for (name, factor, proof, wrong) in [
        ("none", F::None, None, None),
        ("password", F::Password, Some("any"), Some("wrong")),
        ("app", F::Totp, Some(CODE), Some("000000")),
        ("mail", F::Email, Some(CODE), Some("000000")),
    ] {
        let p = Program::start();
        let (id, url) = p.server("manage");
        let (app, _) = App::listed(&url);
        p.ok("POST", &format!("/__mock/factor?id={id}&value={name}"));
        wait("the factor", || profile(&app).credentials.factor == factor);
        if factor == F::Email {
            let a = app.account.clone();
            on_app(async move { a.request_profile_code().await }).unwrap();
        }
        if wrong.is_some() {
            assert_eq!(
                kind_of(password(&app, GOOD, factor, wrong)),
                "TwoFactorInvalid"
            );
        }
        password(&app, GOOD, factor, proof).unwrap();
        assert_eq!(status_of(&url, "any"), 401, "{name}");
        // A code by mail was used up, and the new password is asked for now.
        let proof = if factor == F::Password {
            Some(GOOD)
        } else {
            proof
        };
        if factor == F::Email {
            let a = app.account.clone();
            on_app(async move { a.request_profile_code().await }).unwrap();
        }
        let own = email(&app, ADDRESS, factor, proof).unwrap().email.unwrap();
        assert_eq!((&*own.address, own.verified), (ADDRESS, false), "{name}");
        if factor == F::Email {
            let now = || profile(&app).credentials.factor;
            wait("the factor after it", || now() == F::Password);
        }
        assert_eq!(app.account.state().connection, Connection::Online);
    }
}

#[test]
fn the_app_reads_the_policy_and_is_refused_by_it() {
    let p = Program::start();
    let (id, url) = p.server("manage");
    let (app, _) = App::listed(&url);
    let policy = || {
        let a = app.account.clone();
        on_app(async move { a.password_policy().await })
            .unwrap()
            .rules
    };
    let rules = policy();
    assert_eq!(rules[0], PasswordRule::MinLength { min: 14 });
    assert_eq!(rules.len(), 6);
    let check = app.account.check_password("radish".into(), "radish".into());
    assert_eq!(check.unmet.len(), 4);
    // One that the server alone refuses: it has another policy by now.
    p.setting(id, "Accounts_Password_Policy_MinLength", "40");
    let factor = CredentialFactor::Password;
    let error = password(&app, GOOD, factor, Some("any"));
    assert_eq!(kind_of(error), "Refused");
    p.setting(id, "Accounts_AllowPasswordChange", "false");
    wait("the lock", || {
        profile(&app).credentials.password == FieldState::Locked
    });
    let error = password(&app, GOOD, factor, Some("any")).map(|_| ());
    let refusal = Refusal::NotAllowed;
    assert_eq!(error, Err(FfiError::Refused { refusal }));
}

#[test]
fn another_client_ends_the_logins_with_a_new_password() {
    let p = Program::start();
    let (id, url) = p.server("manage");
    let (app, _) = App::listed(&url);
    let path = format!("/__mock/own?id={id}");
    for (query, status) in [
        ("do=username&value=leo", 400),
        ("do=username&value=two+words", 400),
        ("do=email&value=nowhere", 400),
        ("do=name&value=", 400),
        ("do=password&value=", 400),
        ("do=shoes&value=1", 400),
        ("do=username&value=may", 200),
        ("do=nickname&value=", 200),
        ("do=email&value=may@garden.example", 200),
    ] {
        assert_eq!(
            p.call("POST", &format!("{path}&{query}")).0,
            status,
            "{query}"
        );
    }
    wait("the address", || {
        profile(&app).email.is_some_and(|own| !own.verified)
    });
    p.ok("POST", &format!("{path}&do=verified"));
    wait("its verification", || {
        profile(&app).email.is_some_and(|own| own.verified)
    });
    assert_eq!(profile(&app).username.unwrap(), "may");
    p.ok(
        "POST",
        &format!("{path}&do=password&value=Celery-and-Dill-8"),
    );
    // No socket closes for it: the app finds out with its next request or
    // session.
    assert!(save(&app, bio("x")).is_err());
    p.ok("POST", &format!("/__mock/kill?id={id}"));
    app.wait_signed_out(SignedOutReason::SessionExpired);
    assert_eq!(
        [status_of(&url, "any"), status_of(&url, "Celery-and-Dill-8")],
        [401, 200]
    );
}

/// Of a password, its digest, a code, an address, a text and a picture nothing
/// is in any list of the program nor in what it prints.
#[test]
fn nothing_personal_is_listed_or_printed() {
    let p = Program::logged();
    let (id, raw) = p.managed();
    p.ok("POST", &format!("/__mock/factor?id={id}&value=app"));
    let texts = json!({"nickname": "Marrowfat", "bio": "Turniptop", "name": "Kohlrabi"});
    raw.save(&texts, None);
    raw.save(&json!({"bio": "Turniptop".repeat(40)}), None);
    let data = json!({"email": ADDRESS, "newPassword": GOOD});
    raw.save(&data, Some(("totp", "654321")));
    raw.save(&data, Some(("totp", CODE)));
    raw.save(
        &json!({"newPassword": "x", "currentPassword": "Beetroot"}),
        None,
    );
    raw.save(&json!({"username": "Salsify"}), None);
    raw.save(&json!({"Parsnip": "Parsnip"}), Some(("Parsnip", "Parsnip")));
    raw.avatar("image", "image/png", "Rutabaga");
    let form = json!({"rid": ALLOTMENT, "roomTopic": "Radicchio", "joinCode": "Artichoke",
                      "Parsnip": 1});
    raw.post("rooms.saveRoomSettings", &form);
    raw.done(
        "rooms.saveRoomSettings",
        &json!({"rid": ALLOTMENT, "roomTopic": "Radicchio", "joinCode": "Artichoke"}),
    );
    let secret = json!({"password": digest("Beetroot")});
    raw.post("users.deleteOwnAccount", &secret);
    p.ok(
        "POST",
        &format!("/__mock/own?id={id}&do=password&value=Beetroot"),
    );

    let mut all = std::fs::read_to_string(p.log()).unwrap();
    for name in [
        "requests",
        "sockets",
        "reads",
        "sent",
        "changes",
        "members",
        "reports",
        "uploads",
        "downloads",
        "plain",
        "joins",
        "made",
        "writes",
        "searches",
        "pushTokens",
    ] {
        all.push_str(&p.ok("GET", &format!("/__mock/{name}?id={id}")).to_string());
    }
    assert!(all.contains("updateOwnBasicInfo") && all.contains("newPassword"));
    let all = all.to_lowercase();
    for word in [
        "Marrowfat",
        "Turniptop",
        "Kohlrabi",
        ADDRESS,
        GOOD,
        "654321",
        CODE,
        "Beetroot",
        "Salsify",
        "Parsnip",
        "Rutabaga",
        "Radicchio",
        "Artichoke",
    ] {
        assert!(!all.contains(&word.to_lowercase()), "{word}");
        assert!(!all.contains(&digest(word)), "the digest of {word}");
    }
}
