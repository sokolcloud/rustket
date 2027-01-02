//! The sign-in of the scenes with a form: `POST /api/v1/login` with its
//! second factor and `users.2fa.sendEmailCode`, in the order and the shapes of
//! Rocket.Chat 8.9.1 (`server/lib/2fa/code`).

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use rocketchat::e2e::sha256_hex;
use serde_json::{Value, json};

use crate::mock_rc::{MockRc, Reply, Request};
use crate::services::Credentials;

/// The password that is refused, and its SHA-256: clients send the digest.
const WRONG: &str = "wrong";
const WRONG_SHA256: &str = "8810ad581e59f2bc3928b261707a71308f7e139eb04820366dc4d5c18d980225";
const CODE: &str = "123456";
/// A backup code as it is shown and as the app sends it, without the dash.
const BACKUP_CODES: [&str; 2] = ["ABCD-1234", "ABCD1234"];

/// How long a mailed code is valid.
const VALID: TimeDelta = TimeDelta::minutes(10);
/// A code that expired less than this ago is still answered with its expiry,
/// once: the server mails no new one with that answer.
const STILL_HELD: TimeDelta = TimeDelta::minutes(5);
/// The wrong code of this number is refused as one too many (the server's
/// default).
const MAX_WRONG: u32 = 5;
/// `Accounts_Password_History_Amount`.
const HISTORY: usize = 5;

/// What a login asks for after the right password.
pub enum Factor {
    None,
    App,
    Mail(OldMail),
    Password,
}

/// The mail the server holds before the first sign-in.
#[derive(Clone, Copy)]
pub enum OldMail {
    None,
    Valid,
    Expired,
}

#[derive(Clone, Copy)]
struct Code {
    expires: DateTime<Utc>,
    wrong: u32,
}

/// The mailed code of the user.
struct Mailbox {
    old: OldMail,
    /// `None`: nothing was asked yet, `old` counts from the first request.
    code: Option<Option<Code>>,
}

/// The user's password, as SHA-256 digests in hex.
#[derive(Default)]
struct Passwords {
    /// Those the user chose, the newest last; while there is none any but
    /// [`WRONG`] is right.
    chosen: Vec<String>,
    /// That of the last sign-in.
    used: Option<String>,
    /// The user has none: nothing is right.
    none: bool,
}

/// Why the user cannot have a new password.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Used {
    Now,
    Before,
}

struct Held {
    factor: Factor,
    mailbox: Mailbox,
    passwords: Passwords,
    /// No address of the user's is verified: a code by mail rests until one
    /// is.
    unverified: bool,
}

/// What the server knows of the user to sign them in: the password, the second
/// factor and the mail with their code, which a login and a protected call
/// share.
#[derive(Clone)]
pub struct Guard(Arc<Mutex<Held>>);

impl Passwords {
    fn is_right(&self, digest: &str) -> bool {
        !self.none
            && match self.chosen.last() {
                Some(chosen) => digest.eq_ignore_ascii_case(chosen),
                None => !digest.eq_ignore_ascii_case(WRONG_SHA256),
            }
    }
}

impl Held {
    /// The factor that the user has now (`isEnabled` of each).
    fn active(&self) -> &Factor {
        match self.factor {
            Factor::Mail(_) if self.unverified => &Factor::None,
            _ => &self.factor,
        }
    }
}

impl Guard {
    pub fn new(factor: Factor) -> Self {
        let old = match factor {
            Factor::Mail(old) => old,
            _ => OldMail::None,
        };
        Self(Arc::new(Mutex::new(Held {
            factor,
            mailbox: Mailbox { old, code: None },
            passwords: Passwords::default(),
            unverified: false,
        })))
    }

    fn lock(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The user has a code of an app from now on, one by mail, or neither.
    pub fn set(&self, app: bool, mail: bool) {
        self.lock().factor = match (app, mail) {
            (true, _) => Factor::App,
            (_, true) => Factor::Mail(OldMail::None),
            _ => Factor::None,
        };
    }

    /// Whether the user has an address that is verified, which a code by mail
    /// needs.
    pub fn verify(&self, verified: bool) {
        self.lock().unverified = !verified;
    }

    /// The user has no password from now on.
    pub fn lose_password(&self) {
        self.lock().passwords.none = true;
    }

    /// Whether this is the digest of the user's password.
    pub fn knows(&self, digest: &str) -> bool {
        self.lock().passwords.is_right(digest)
    }

    /// Whether the user has this password or, by `history`, had it: one of the
    /// last [`HISTORY`]. Nobody knows the one of a user who never signed in.
    pub fn used(&self, password: &str, history: bool) -> Option<Used> {
        let digest = sha256_hex(password.as_bytes());
        let passwords = &self.lock().passwords;
        let now = passwords.chosen.last().or(passwords.used.as_ref());
        if now == Some(&digest) {
            return Some(Used::Now);
        }
        let mut before = passwords.chosen.iter().rev().skip(1).take(HISTORY);
        (history && before.any(|one| *one == digest)).then_some(Used::Before)
    }

    /// The user's password from now on.
    pub fn choose(&self, password: &str) {
        let passwords = &mut self.lock().passwords;
        if passwords.chosen.is_empty() {
            passwords.chosen.extend(passwords.used.take());
        }
        passwords.chosen.push(sha256_hex(password.as_bytes()));
        passwords.none = false;
    }

    /// Whether the password of `login` is right: plain or as a digest, from the
    /// form or (`ldapPass`) through LDAP.
    fn signs_in(&self, login: &Value) -> bool {
        let digest = match login["password"]["digest"].as_str() {
            Some(digest) => digest.to_owned(),
            None => {
                let plain = [&login["password"], &login["ldapPass"]];
                let Some(plain) = plain.into_iter().find_map(Value::as_str) else {
                    return false;
                };
                // A digest that stands where the password does.
                let digest = plain.len() == 64 && plain.bytes().all(|b| b.is_ascii_hexdigit());
                if digest {
                    plain.to_owned()
                } else {
                    sha256_hex(plain.as_bytes())
                }
            }
        };
        let passwords = &mut self.lock().passwords;
        let right = passwords.is_right(&digest);
        if right {
            passwords.used = Some(digest.to_lowercase());
        }
        right
    }

    /// Why a login with the right password is refused.
    fn of_login(&self, username: &str, code: Option<&str>) -> Option<Reply> {
        let held = &mut *self.lock();
        match held.active() {
            Factor::None => None,
            Factor::App => check("totp", code, |c| c == CODE || BACKUP_CODES.contains(&c)),
            // The server lists no available method here: the password is its
            // fallback for a user without one.
            Factor::Password => check("password", code, |c| c != WRONG_SHA256 && c != WRONG),
            Factor::Mail(_) => held.mailbox.check(username, code, Utc::now()),
        }
    }

    /// Why a route that needs a second factor (`twoFactorRequired`) refuses
    /// the call. Somebody with neither a factor nor a password is asked for
    /// none.
    pub fn of_call(&self, username: &str, r: &Request) -> Option<Reply> {
        let method = r.header("x-2fa-method").filter(|m| !m.is_empty());
        let code = r.header("x-2fa-code").filter(|c| !c.is_empty());
        {
            let held = self.lock();
            let bare = matches!(held.active(), Factor::None | Factor::Password);
            if method.is_none_or(|m| m == "password") && bare && held.passwords.none {
                return None;
            }
        }
        self.of_code(username, method, code)
    }

    /// Why a method and a code are refused (`checkCodeForUser`): without a
    /// factor of the user's own the password is asked for. A code without a
    /// method is checked with the user's first one, and a method that the user
    /// does not have is right with none.
    pub fn of_code(
        &self,
        username: &str,
        method: Option<&str>,
        code: Option<&str>,
    ) -> Option<Reply> {
        let refusal = {
            let held = &mut *self.lock();
            let own = match held.active() {
                Factor::App => "totp",
                Factor::Mail(_) => "email",
                Factor::None | Factor::Password => "password",
            };
            match method.filter(|m| matches!(*m, "totp" | "email")) {
                Some(other) if other != own => {
                    let methods = if own == "password" {
                        json!([])
                    } else {
                        json!([own])
                    };
                    let details = json!({"method": other, "codeGenerated": false,
                                         "availableMethods": methods});
                    Some(match code {
                        Some(_) => refusal("totp-invalid", "TOTP Invalid", &details),
                        None => refusal("totp-required", "TOTP Required", &details),
                    })
                }
                _ if own == "totp" => check(own, code, |c| c == CODE || BACKUP_CODES.contains(&c)),
                _ if own == "email" => held.mailbox.check(username, code, Utc::now()),
                // The server compares it as a digest, whatever it is.
                _ => check(own, code, |c| {
                    let digest = c.len() == 64 && c.bytes().all(|b| b.is_ascii_hexdigit());
                    digest && held.passwords.is_right(c)
                }),
            }
        }?;
        // The same error as a login's, in the shape of the other calls.
        let body: Value = serde_json::from_str(&refusal.body).unwrap_or_default();
        let kind = body["error"].as_str().unwrap_or_default();
        let text = body["message"].as_str().unwrap_or_default();
        let error = format!("{text} [{kind}]");
        Some(Reply::json(
            400,
            json!({"success": false, "error": error, "errorType": kind,
                   "details": body["details"]}),
        ))
    }
}

/// Routes the sign-in of the user `username`; `accept` makes the answer of a
/// login that succeeds. `browser` holds what the pages of a scene with login
/// services gave out: such a login needs no second factor here.
pub fn install(
    mock: &MockRc,
    username: &'static str,
    guard: Guard,
    browser: Option<Credentials>,
    accept: impl Fn() -> Reply + Send + Sync + 'static,
) {
    let mail = guard.clone();
    mock.route_fn("POST", "/api/v1/login", move |r| {
        let body = r.json();
        let (login, code) = parts(&body);
        if let Some(good) = browser.as_ref().and_then(|b| b.redeem(login)) {
            return if good { accept() } else { no_attempt() };
        }
        if !guard.signs_in(login) {
            return Reply::fixture(401, "login_unauthorized.json");
        }
        let refused = guard.of_login(username, code);
        refused.unwrap_or_else(&accept)
    });

    mock.route_fn("POST", "/api/v1/users.2fa.sendEmailCode", move |_| {
        mail.lock().mailbox.send(Utc::now());
        Reply::json(200, json!({"success": true}))
    });
}

/// Whether a `POST /api/v1/login` answers a challenge.
pub fn has_code(r: &Request) -> bool {
    parts(&r.json()).1.is_some()
}

/// The login itself and its code: beside each other for a password, wrapped
/// in `totp` for every other kind of login.
fn parts(body: &Value) -> (&Value, Option<&str>) {
    let wrapped = &body["totp"];
    if wrapped.is_object() {
        (&wrapped["login"], wrapped["code"].as_str())
    } else {
        (body, body["code"].as_str())
    }
}

/// The refusal of a login whose method mails nothing; `None`: go on.
fn check(method: &str, code: Option<&str>, right: impl Fn(&str) -> bool) -> Option<Reply> {
    let methods = if method == "password" {
        json!([])
    } else {
        json!([method])
    };
    let details = json!({"method": method, "codeGenerated": false, "availableMethods": methods});
    match code {
        None => Some(refusal("totp-required", "TOTP Required", &details)),
        Some(c) if right(c) => None,
        Some(_) => Some(refusal("totp-invalid", "TOTP Invalid", &details)),
    }
}

/// A SAML, CAS or OAuth login whose credential the server does not hold (yet):
/// also the answer to a poll.
fn no_attempt() -> Reply {
    let message = "No matching login attempt found";
    // `Accounts.LoginCancelledError.numericError`.
    let body = json!({"success": false, "error": 0x08ac_dc2f, "status": "error",
                      "message": message});
    Reply::json(401, body)
}

fn refusal(error: &str, message: &str, details: &Value) -> Reply {
    Reply::json(
        401,
        json!({"success": false, "error": error, "status": "error",
               "details": details, "message": message}),
    )
}

impl Mailbox {
    fn send(&mut self, now: DateTime<Utc>) {
        self.code = Some(Some(Code {
            expires: now + VALID,
            wrong: 0,
        }));
    }

    fn check(&mut self, username: &str, code: Option<&str>, now: DateTime<Utc>) -> Option<Reply> {
        let old = self.old;
        let held = *self.code.get_or_insert_with(|| {
            let expires = match old {
                OldMail::None => return None,
                OldMail::Valid => now + VALID,
                OldMail::Expired => now - TimeDelta::minutes(1),
            };
            Some(Code { expires, wrong: 0 })
        });
        // A mail goes out when no usable code is held, with a code to check
        // too; only the answer without a mail names an expiry.
        let mut details = json!({"method": "email", "emailOrUsername": username});
        let expired = held.is_some_and(|c| c.expires < now);
        // An expired code is deleted before its wrong ones are counted.
        let usable =
            held.filter(|c| c.expires > now - STILL_HELD && (expired || c.wrong < MAX_WRONG));
        if let Some(c) = usable {
            details["codeGenerated"] = json!(false);
            details["codeExpires"] = json!(c.expires.to_rfc3339_opts(SecondsFormat::Millis, true));
            if expired {
                // Deleted by the request that meets it, which still answers
                // from what it read before: the next one mails.
                self.code = Some(None);
            }
        } else {
            self.send(now);
            details["codeGenerated"] = json!(true);
        }
        details["availableMethods"] = json!(["email"]);

        let Some(code) = code else {
            return Some(refusal("totp-required", "TOTP Required", &details));
        };
        // The code is checked against the mail held before this request; an
        // expired one is refused without counting.
        if held.is_some() && !expired {
            let digits: String = code.chars().filter(char::is_ascii_digit).collect();
            if usable.is_some() && digits == CODE {
                // Used up. The next sign-in finds what the first one found.
                self.code = None;
                return None;
            }
            if let Some(Some(c)) = &mut self.code {
                c.wrong += 1;
                if c.wrong >= MAX_WRONG {
                    let message = "TOTP Maximun Failed Attempts Reached";
                    return Some(refusal("totp-max-attempts", message, &details));
                }
            }
        }
        Some(refusal("totp-invalid", "TOTP Invalid", &details))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn answer(m: &mut Mailbox, code: Option<&str>, now: DateTime<Utc>) -> Option<Value> {
        let reply = m.check("maya", code, now)?;
        assert_eq!(reply.status, 401);
        Some(serde_json::from_str(&reply.body).unwrap())
    }

    /// The server's rules over time, which no test from outside can wait for.
    #[test]
    fn an_expired_code_is_deleted_by_the_first_request_that_meets_it() {
        let start = Utc::now();
        let at = |minutes| start + TimeDelta::minutes(minutes);
        let mailed = |a: &Value| {
            assert_eq!(a["details"]["codeGenerated"], true);
            assert!(a["details"].get("codeExpires").is_none());
        };
        // `wrong` wrong codes first: five of them no longer count then.
        for wrong in [0, MAX_WRONG] {
            let mut m = Mailbox {
                old: OldMail::Valid,
                code: None,
            };
            let first = answer(&mut m, None, at(0)).unwrap();
            assert_eq!(first["details"]["codeGenerated"], false);
            for _ in 0..wrong {
                answer(&mut m, Some("000000"), at(1)).unwrap();
            }
            // Refused with its past expiry, and nothing is mailed.
            let late = answer(&mut m, Some(CODE), at(11)).unwrap();
            assert_eq!(late["error"], "totp-invalid");
            assert_eq!(late["details"], first["details"]);
            // The code sent with the request is not the new one.
            let renewed = answer(&mut m, Some(CODE), at(11)).unwrap();
            assert_eq!(renewed["error"], "totp-invalid");
            mailed(&renewed);
            // Long expired: the request that meets it mails.
            let renewed = answer(&mut m, Some(CODE), at(26)).unwrap();
            assert_eq!(renewed["error"], "totp-invalid");
            mailed(&renewed);
            assert_eq!(answer(&mut m, Some("123-456"), at(35)), None);
        }
    }
}
