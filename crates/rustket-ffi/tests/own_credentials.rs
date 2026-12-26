//! The change of the own e-mail address and password
//! (`Account.password_policy`, `check_password`, `request_profile_code`,
//! `change_password`, `change_email`) against the mock server of `support/mock_rc.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustket_ffi::{
    Account, AuthRejection, CredentialFactor, FfiError, FieldState, OwnProfile, PasswordPolicy,
    PasswordRule, PresenceStatus, Refusal, Rustket, StatusClear,
};
use serde_json::{Value, json};
use support::account::*;
use support::block_on_foreign;
use support::mock_rc::{Gate, MockRc, Reply, fixture};

const UPDATE: &str = "/api/v1/users.updateOwnBasicInfo";
const POLICY: &str = "/api/v1/pw.getPolicy";
const SEND_CODE: &str = "/api/v1/users.2fa.sendEmailCode";
const SET_STATUS: &str = "/api/v1/users.setStatus";

/// Bounds a window in which something must not happen.
const QUIET_WINDOW: Duration = Duration::from_millis(300);

/// The id of the fixture's alice (`me.json`).
const UID: &str = "Er3h8XYKahaopbSA7";

const P: CredentialFactor = CredentialFactor::Password;
const TOTP: CredentialFactor = CredentialFactor::Totp;
const MAIL: CredentialFactor = CredentialFactor::Email;
const NONE: CredentialFactor = CredentialFactor::None;

/// A password that meets the dev server's policy.
const NEW_PASSWORD: &str = "N3w-Pass-word#x";
const CURRENT: &str = "Current-pw-7#k";

struct Setup {
    mock: MockRc,
    rk: Arc<Rustket>,
    account: Arc<Account>,
    rec: Arc<Recorder>,
    /// The own record `/me` answers, as the server holds it.
    me: Arc<Mutex<Value>>,
    /// The answers `users.updateOwnBasicInfo` gets in turn; after them the
    /// own record with the body's address over it.
    answers: Arc<Mutex<Vec<Reply>>>,
}

fn ok() -> Reply {
    Reply::json(200, json!({"success": true}))
}

/// The dev server's policy (`pw.getPolicy` as Rocket.Chat 8.9 answers it).
fn dev_policy() -> Value {
    json!({"enabled": true, "policy": [
        ["get-password-policy-minLength", {"minLength": 14}],
        ["get-password-policy-forbidRepeatingCharacters"],
        ["get-password-policy-forbidRepeatingCharactersCount", {"forbidRepeatingCharactersCount": 3}],
        ["get-password-policy-mustContainAtLeastOneLowercase"],
        ["get-password-policy-mustContainAtLeastOneUppercase"],
        ["get-password-policy-mustContainAtLeastOneNumber"],
        ["get-password-policy-mustContainAtLeastOneSpecialCharacter"]
    ], "success": true})
}

/// A signed-in account on a mock whose `/me` is the fixture's alice
/// (password, one verified address, two-factor on by default: the factor
/// is the password) with `extra` over it; `prepare` runs before the
/// sign-in. `None` when a proxy hides the mock.
fn setup(name: &str, extra: Value, prepare: impl FnOnce(&MockRc)) -> Option<Setup> {
    let mock = MockRc::start();
    let mut me: Value = serde_json::from_str(&fixture("me.json")).unwrap();
    for (k, v) in extra.as_object().unwrap() {
        me[k] = v.clone();
    }
    let me = Arc::new(Mutex::new(me));
    let m = me.clone();
    mock.route_fn("GET", "/api/v1/me", move |_| {
        Reply::json(200, m.lock().unwrap().clone())
    });
    let answers: Arc<Mutex<Vec<Reply>>> = Arc::default();
    let (a, m) = (answers.clone(), me.clone());
    mock.route_fn("POST", UPDATE, move |r| {
        let mut a = a.lock().unwrap();
        if !a.is_empty() {
            return a.remove(0);
        }
        let mut me = m.lock().unwrap();
        if let Some(e) = r.json()["data"]["email"].as_str() {
            me["emails"] = json!([{"address": e, "verified": false}]);
            me["email"] = json!(e);
        }
        Reply::json(200, json!({"user": me.clone(), "success": true}))
    });
    mock.route("GET", POLICY, Reply::json(200, dev_policy()));
    mock.route("POST", SEND_CODE, ok());
    mock.route("POST", SET_STATUS, ok());
    prepare(&mock);
    let (rk, account, _dirs) = account_on(&mock, name);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    Some(Setup {
        mock,
        rk,
        account,
        rec,
        me,
        answers,
    })
}

impl Setup {
    fn answer_next(&self, reply: Reply) {
        self.answers.lock().unwrap().push(reply);
    }

    fn profile(&self) -> OwnProfile {
        let a = self.account.clone();
        block_on_foreign(async move { a.profile().await }).unwrap()
    }

    fn password(
        &self,
        new: &str,
        factor: CredentialFactor,
        proof: Option<&str>,
    ) -> Result<OwnProfile, FfiError> {
        let a = self.account.clone();
        let (new, proof) = (new.to_owned(), proof.map(str::to_owned));
        block_on_foreign(async move { a.change_password(new, factor, proof).await })
    }

    fn email(
        &self,
        address: &str,
        factor: CredentialFactor,
        proof: Option<&str>,
    ) -> Result<OwnProfile, FfiError> {
        let a = self.account.clone();
        let (address, proof) = (address.to_owned(), proof.map(str::to_owned));
        block_on_foreign(async move { a.change_email(address, factor, proof).await })
    }

    fn me_reads(&self) -> usize {
        self.mock.requests_to("GET", "/api/v1/me").len()
    }

    /// The server's own record changes as `f` says; a `userData` hint makes
    /// the session read it again.
    fn change_me(&self, f: impl FnOnce(&mut Value)) {
        f(&mut self.me.lock().unwrap());
        self.mock.stream(
            "stream-notify-user",
            &format!("{UID}/userData"),
            json!([{"type": "updated", "diff": {}}]),
        );
    }

    fn policy(&self) -> Result<PasswordPolicy, FfiError> {
        let a = self.account.clone();
        block_on_foreign(async move { a.password_policy().await })
    }

    fn request_code(&self) -> Result<(), FfiError> {
        let a = self.account.clone();
        block_on_foreign(async move { a.request_profile_code().await })
    }

    fn updates(&self) -> Vec<support::mock_rc::Request> {
        self.mock.requests_to("POST", UPDATE)
    }

    fn policy_reads(&self) -> usize {
        self.mock.requests_to("GET", POLICY).len()
    }

    fn logout(&self) {
        let a = self.account.clone();
        block_on_foreign(async move { a.logout(false).await }).unwrap();
    }

    /// Holds the next status write on the server (`gate`) and starts one:
    /// the own-write queue is busy until the gate opens.
    fn busy_queue(&self, gate: &Gate) -> std::thread::JoinHandle<Result<(), FfiError>> {
        let held = ok().held(gate);
        self.mock.route("POST", SET_STATUS, held);
        let a = self.account.clone();
        let status =
            begun(async move { a.set_status(PresenceStatus::Away, StatusClear::Never).await });
        self.mock.wait_request(|r| r.is("POST", SET_STATUS));
        status
    }
}

fn refused(refusal: Refusal) -> FfiError {
    FfiError::Refused { refusal }
}

fn invalid(r: &Result<OwnProfile, FfiError>) -> bool {
    matches!(r, Err(FfiError::InvalidArgument { .. }))
}

fn api_error(code: &str) -> Reply {
    Reply::json(
        400,
        json!({"success": false, "error": format!("{code} [{code}]"), "errorType": code}),
    )
}

fn totp_invalid(method: &str) -> Reply {
    Reply::json(
        400,
        json!({"success": false, "error": "TOTP Invalid [totp-invalid]", "errorType": "totp-invalid",
               "details": {"method": method, "codeGenerated": false, "availableMethods": []}}),
    )
}

/// The new password with which a password change exactly `bytes` long
/// meets the dev policy (no character more than three times in a row).
fn password_of(bytes: usize) -> String {
    let mut p = NEW_PASSWORD.to_owned();
    let cycle = ['a', 'b', 'c'];
    let mut i = 0;
    while p.len() < bytes {
        p.push(cycle[i % 3]);
        i += 1;
    }
    assert_eq!(p.len(), bytes);
    p
}

/// Each factor: the one request's body and second-factor headers, byte
/// for byte. The password goes only as its SHA-256 with `password`; a code
/// trimmed with `totp` or `email`; with two-factor off no header and the
/// given proof nowhere. Each change carries one field.
#[test]
fn credential_change_carries_its_factor() {
    let headers = |r: &support::mock_rc::Request| {
        (
            r.header("x-2fa-code").map(str::to_owned),
            r.header("x-2fa-method").map(str::to_owned),
        )
    };
    // The current password.
    let Some(s) = setup("cred-factor-password", json!({}), |_| {}) else {
        return;
    };
    assert_eq!(s.profile().credentials.factor, P);
    s.password(NEW_PASSWORD, P, Some(CURRENT)).unwrap();
    let r = &s.updates()[0];
    assert_eq!(
        r.body,
        format!(r#"{{"data":{{"newPassword":"{NEW_PASSWORD}"}}}}"#)
    );
    assert_eq!(
        headers(r),
        (
            Some(rocketchat::auth::sha256_hex(CURRENT)),
            Some("password".into())
        )
    );
    s.email(" new@rustket.local ", P, Some(CURRENT)).unwrap();
    let r = &s.updates()[1];
    assert_eq!(r.body, r#"{"data":{"email":"new@rustket.local"}}"#);
    assert_eq!(
        headers(r),
        (
            Some(rocketchat::auth::sha256_hex(CURRENT)),
            Some("password".into())
        )
    );

    // An authenticator code.
    let Some(s) = setup(
        "cred-factor-totp",
        json!({"services": {"password": {"exists": true}, "totp": {"enabled": true}}}),
        |_| {},
    ) else {
        return;
    };
    assert_eq!(s.profile().credentials.factor, TOTP);
    s.email("t@rustket.local", TOTP, Some(" 123456 \n"))
        .unwrap();
    let r = &s.updates()[0];
    assert_eq!(r.body, r#"{"data":{"email":"t@rustket.local"}}"#);
    assert_eq!(headers(r), (Some("123456".into()), Some("totp".into())));

    // An e-mailed code.
    let Some(s) = setup(
        "cred-factor-email",
        json!({"services": {"password": {"exists": true}, "email2fa": {"enabled": true}}}),
        |_| {},
    ) else {
        return;
    };
    assert_eq!(s.profile().credentials.factor, MAIL);
    s.password(NEW_PASSWORD, MAIL, Some("\t654321 ")).unwrap();
    let r = &s.updates()[0];
    assert_eq!(
        r.body,
        format!(r#"{{"data":{{"newPassword":"{NEW_PASSWORD}"}}}}"#)
    );
    assert_eq!(headers(r), (Some("654321".into()), Some("email".into())));

    // Two-factor off: no proof needed, a given one is not sent.
    let Some(s) = setup("cred-factor-none", json!({}), |m| {
        m.set_setting("Accounts_TwoFactorAuthentication_Enabled", json!(false));
    }) else {
        return;
    };
    assert_eq!(s.profile().credentials.factor, NONE);
    s.email("n@rustket.local", NONE, None).unwrap();
    s.password(NEW_PASSWORD, NONE, Some("proofmark77e1"))
        .unwrap();
    let all = s.updates();
    assert_eq!(all[0].body, r#"{"data":{"email":"n@rustket.local"}}"#);
    for r in &all {
        assert_eq!(headers(r), (None, None));
    }
    for r in s.mock.requests() {
        assert!(!format!("{r:?}").contains("proofmark77e1"));
    }
}

/// The current password is in no byte the server received: only its
/// SHA-256 travels.
#[test]
fn password_proof_is_hashed() {
    // No dash or white space: a code would lose them, the password not.
    const PLAIN: &str = "plainCurrent9f3c";
    let Some(s) = setup("cred-hashed", json!({}), |_| {}) else {
        return;
    };
    s.password(NEW_PASSWORD, P, Some(PLAIN)).unwrap();
    s.email("h@rustket.local", P, Some(PLAIN)).unwrap();
    assert_eq!(s.updates().len(), 2);
    for r in s.mock.requests() {
        assert!(!r.body.contains(PLAIN), "in the body of {}", r.path);
        assert!(!r.path.contains(PLAIN) && !r.query.contains(PLAIN));
        for (k, v) in &r.headers {
            assert!(!v.contains(PLAIN), "in header {k}");
        }
    }
}

/// A wrong code (or current password) for the method sent is
/// `TwoFactorInvalid`: the host keeps its prompt; nothing was changed or
/// applied, the facade did not send it again, and the next try with the
/// right code goes out as a new change.
#[test]
fn wrong_code_keeps_the_prompt() {
    let Some(s) = setup("cred-wrong-code", json!({}), |_| {}) else {
        return;
    };
    let before = s.profile();
    s.answer_next(totp_invalid("password"));
    assert_eq!(
        s.email("w@rustket.local", P, Some("wrong")),
        Err(FfiError::TwoFactorInvalid)
    );
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(s.updates().len(), 1);
    assert_eq!(s.profile(), before);
    let p = s.email("w@rustket.local", P, Some(CURRENT)).unwrap();
    assert_eq!(p.email.unwrap().address, "w@rustket.local");
    assert_eq!(s.updates().len(), 2);
    // Too many wrong codes.
    s.answer_next(Reply::json(
        400,
        json!({"success": false, "error": "TOTP Maximun Failed Attempts Reached [totp-max-attempts]",
               "errorType": "totp-max-attempts", "details": {"method": "password"}}),
    ));
    assert_eq!(
        s.email("x@rustket.local", P, Some("wrong")),
        Err(FfiError::Unauthorized {
            rejection: AuthRejection::TwoFactorAttemptsExceeded
        })
    );

    // A wrong e-mailed code: the server names the method sent.
    let Some(t) = setup(
        "cred-wrong-mailed-code",
        json!({"services": {"password": {"exists": true}, "email2fa": {"enabled": true}}}),
        |_| {},
    ) else {
        return;
    };
    t.answer_next(totp_invalid("email"));
    assert_eq!(
        t.password(NEW_PASSWORD, MAIL, Some("123456")),
        Err(FfiError::TwoFactorInvalid)
    );
}

/// The server asks for another factor than the one sent (its wrong-code
/// answer names another method, or it challenges a change sent without
/// one): `Refused { SecondFactorRequired }`, and by then the own record was
/// read again, so `profile()` names the factor the server wants. One
/// update only.
#[test]
fn the_server_asking_for_another_factor() {
    let Some(s) = setup("cred-server-factor", json!({}), |_| {}) else {
        return;
    };
    // The user turned on an authenticator elsewhere; no event told us.
    s.me.lock().unwrap()["services"]["totp"] = json!({"enabled": true});
    assert_eq!(s.profile().credentials.factor, P);
    let reads = s.me_reads();
    s.answer_next(totp_invalid("totp"));
    assert_eq!(
        s.password(NEW_PASSWORD, P, Some(CURRENT)),
        Err(refused(Refusal::SecondFactorRequired))
    );
    assert!(s.me_reads() > reads);
    assert_eq!(s.profile().credentials.factor, TOTP);
    assert_eq!(s.updates().len(), 1);

    // Sent without a factor (two-factor off here), challenged by the server.
    let Some(t) = setup("cred-server-challenge", json!({}), |m| {
        m.set_setting("Accounts_TwoFactorAuthentication_Enabled", json!(false));
    }) else {
        return;
    };
    t.answer_next(Reply::json(
        400,
        json!({"success": false, "error": "TOTP Required [totp-required]", "errorType": "totp-required",
               "details": {"method": "password", "availableMethods": []}}),
    ));
    assert_eq!(
        t.email("c@rustket.local", NONE, None),
        Err(refused(Refusal::SecondFactorRequired))
    );
    assert_eq!(t.updates().len(), 1);
    // A failed read of the own record is ignored: the answer stays.
    t.mock.route(
        "GET",
        "/api/v1/me",
        Reply::json(500, json!({"success": false})),
    );
    t.answer_next(totp_invalid("totp"));
    assert_eq!(
        t.email("c@rustket.local", NONE, None),
        Err(refused(Refusal::SecondFactorRequired))
    );
    assert_eq!(t.updates().len(), 2);
}

/// The read of the own user after the server asked for another factor is
/// bounded: a `/me` that does not answer is given up at the bound, the
/// change answers `SecondFactorRequired` without it, the next queued write
/// runs, and the read's late answer is never applied.
#[test]
fn a_slow_own_read_is_given_up() {
    let Some(s) = setup("cred-slow-me", json!({}), |_| {}) else {
        return;
    };
    let bound = Duration::from_millis(300);
    s.account.set_own_read_bound_for_tests(bound);
    let gate = Gate::new();
    let mut late = s.me.lock().unwrap().clone();
    late["services"]["totp"] = json!({"enabled": true});
    s.mock
        .route("GET", "/api/v1/me", Reply::json(200, late).held(&gate));
    s.answer_next(totp_invalid("totp"));
    let started = std::time::Instant::now();
    let a = s.account.clone();
    let change = begun(async move {
        a.change_password(NEW_PASSWORD.into(), P, Some(CURRENT.into()))
            .await
    });
    s.mock.wait_request(|r| r.is("POST", UPDATE));
    let a = s.account.clone();
    let status = begun(async move { a.set_status(PresenceStatus::Away, StatusClear::Never).await });
    assert_eq!(
        join_within(change),
        Err(refused(Refusal::SecondFactorRequired))
    );
    let took = started.elapsed();
    assert!(took >= bound, "answered before the bound: {took:?}");
    assert!(took < Duration::from_secs(10), "{took:?}");
    assert_eq!(join_within(status), Ok(()));
    assert_eq!(s.mock.requests_to("POST", SET_STATUS).len(), 1);
    // The read's answer comes late: nothing of it is applied.
    gate.open();
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(s.profile().credentials.factor, P);
    assert_eq!(s.updates().len(), 1);
}

/// The host says which factor its proof answers. A different factor now,
/// at the call or at the change's turn in the queue, is `Refused
/// { SecondFactorRequired }` with nothing sent: the current password never
/// goes out as a code.
#[test]
fn a_factor_the_host_did_not_ask_for_is_refused() {
    const PLAIN: &str = "plainCurrent2c8d";
    let Some(s) = setup("cred-host-factor", json!({}), |_| {}) else {
        return;
    };
    let moved = Err(refused(Refusal::SecondFactorRequired));
    assert_eq!(s.password(NEW_PASSWORD, TOTP, Some("123456")), moved);
    assert_eq!(s.email("f@rustket.local", NONE, None), moved);
    assert_eq!(s.email("f@rustket.local", MAIL, Some("123456")), moved);
    // The factor turns `Totp` after the host built its prompt.
    s.change_me(|me| me["services"]["totp"] = json!({"enabled": true}));
    wait_until("the factor is totp", || {
        s.profile().credentials.factor == TOTP
    });
    assert_eq!(s.password(NEW_PASSWORD, P, Some(PLAIN)), moved);
    // And back, while a change waits behind another own write.
    let gate = Gate::new();
    let status = s.busy_queue(&gate);
    let a = s.account.clone();
    let queued = begun(async move {
        a.change_password(NEW_PASSWORD.into(), TOTP, Some("123456".into()))
            .await
    });
    s.change_me(|me| me["services"]["totp"] = json!({"enabled": false}));
    wait_until("the factor is the password", || {
        s.profile().credentials.factor == P
    });
    gate.open();
    assert_eq!(join_within(status), Ok(()));
    assert_eq!(join_within(queued), moved);
    std::thread::sleep(QUIET_WINDOW);
    assert!(s.updates().is_empty());
    for r in s.mock.requests() {
        assert!(!format!("{r:?}").contains(PLAIN));
    }
}

/// The policy is read once per sign-in and kept: a second call asks the
/// server nothing; `check_password` checks its rules from then on. A
/// sign-out and another user's sign-in drop it; a failed read is not kept.
#[test]
fn password_policy_is_cached_per_sign_in() {
    let failed = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let f = failed.clone();
    let Some(s) = setup("cred-policy", json!({}), move |m| {
        m.route_fn("GET", POLICY, move |_| {
            if f.swap(false, std::sync::atomic::Ordering::SeqCst) {
                Reply::json(500, json!({"success": false}))
            } else {
                Reply::json(200, dev_policy())
            }
        });
    }) else {
        return;
    };
    let unknown = s.account.check_password("short".into(), "short".into());
    assert!(!unknown.policy_known && unknown.unmet.is_empty());
    assert!(matches!(s.policy(), Err(FfiError::Server { .. })));
    assert!(
        !s.account
            .check_password("x".into(), "x".into())
            .policy_known
    );
    let p = s.policy().unwrap();
    assert_eq!(
        p.rules,
        vec![
            PasswordRule::MinLength { min: 14 },
            PasswordRule::Lowercase,
            PasswordRule::Uppercase,
            PasswordRule::Number,
            PasswordRule::Special,
            PasswordRule::MaxRepeating { max: 3 },
        ]
    );
    assert_eq!(s.policy().unwrap(), p);
    assert_eq!(s.policy_reads(), 2);
    let c = s.account.check_password("aaaab".into(), "aaaac".into());
    assert!(c.policy_known && c.mismatch && !c.empty && !c.too_long);
    assert_eq!(
        c.unmet,
        vec![
            PasswordRule::MinLength { min: 14 },
            PasswordRule::Uppercase,
            PasswordRule::Number,
            PasswordRule::Special,
            PasswordRule::MaxRepeating { max: 3 },
        ]
    );
    let good = s
        .account
        .check_password(NEW_PASSWORD.into(), NEW_PASSWORD.into());
    assert!(good.unmet.is_empty() && !good.mismatch);
    let empty = s.account.check_password(String::new(), String::new());
    assert!(empty.empty);
    let edge = s.account.check_password(password_of(1024), String::new());
    assert!(!edge.too_long && edge.unmet.is_empty());
    assert!(
        s.account
            .check_password(format!("{}é", password_of(1023)), String::new())
            .too_long
    );
    // The kept policy refuses before sending.
    assert!(invalid(&s.password("short", P, Some(CURRENT))));
    assert!(s.updates().is_empty());

    // A sign-out drops it; the next sign-in reads it again.
    s.logout();
    assert!(
        !s.account
            .check_password("x".into(), "x".into())
            .policy_known
    );
    assert_eq!(s.policy(), Err(FfiError::NotSignedIn));
    sign_in(&s.account, &s.rec);
    assert!(
        !s.account
            .check_password("x".into(), "x".into())
            .policy_known
    );
    s.policy().unwrap();
    assert_eq!(s.policy_reads(), 3);

    // Another user's sign-in drops it too.
    s.logout();
    s.mock.set_user("u-other");
    {
        let mut me = s.me.lock().unwrap();
        me["_id"] = json!("u-other");
        me["username"] = json!("other");
    }
    let a = s.account.clone();
    block_on_foreign(async move { a.reload_login_options().await }).unwrap();
    sign_in(&s.account, &s.rec);
    assert_eq!(s.account.state().me.unwrap().user_id, "u-other");
    assert!(
        !s.account
            .check_password("x".into(), "x".into())
            .policy_known
    );
    s.policy().unwrap();
    assert_eq!(s.policy_reads(), 4);
}

/// The server's refusals of a new password are `PasswordRejected`: the
/// current one, one used before, the server's policy. Each drops the kept
/// policy, so the next `password_policy()` reads it again.
#[test]
fn same_password_is_rejected() {
    let Some(s) = setup("cred-same", json!({}), |_| {}) else {
        return;
    };
    let policy = Reply::json(
        400,
        json!({"success": false, "error": "The password provided does not meet the server's password policy.",
               "errorType": "error-password-policy-not-met",
               "details": [{"error": "error-password-policy-not-met-minLength", "message": "…"}]}),
    );
    for (i, reply) in [
        api_error("error-password-same-as-current"),
        api_error("error-password-in-history"),
        policy,
    ]
    .into_iter()
    .enumerate()
    {
        s.policy().unwrap();
        assert_eq!(s.policy_reads(), i + 1);
        assert!(
            s.account
                .check_password("x".into(), "x".into())
                .policy_known
        );
        s.answer_next(reply);
        assert_eq!(
            s.password(NEW_PASSWORD, P, Some(CURRENT)),
            Err(refused(Refusal::PasswordRejected))
        );
        assert!(
            !s.account
                .check_password("x".into(), "x".into())
                .policy_known
        );
    }
    s.policy().unwrap();
    assert_eq!(s.policy_reads(), 4);
    // An address the server refuses has no kind of its own, and keeps the
    // policy.
    s.answer_next(api_error("error-field-unavailable"));
    assert_eq!(
        s.email("taken@rustket.local", P, Some(CURRENT)),
        Err(refused(Refusal::Other))
    );
    assert!(
        s.account
            .check_password("x".into(), "x".into())
            .policy_known
    );
    assert_eq!(s.updates().len(), 4);
}

/// A failure, an answer that broke off and a rate limit: each change went
/// out exactly once, and nothing was applied.
#[test]
fn nothing_is_sent_twice() {
    let Some(s) = setup("cred-once", json!({}), |_| {}) else {
        return;
    };
    let before = s.profile();
    s.answer_next(Reply::json(500, json!({"success": false})));
    assert!(matches!(
        s.email("a@rustket.local", P, Some(CURRENT)),
        Err(FfiError::Server { .. })
    ));
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(s.updates().len(), 1);
    s.answer_next(Reply::cut());
    assert!(matches!(
        s.email("b@rustket.local", P, Some(CURRENT)),
        Err(FfiError::Network { .. })
    ));
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(s.updates().len(), 2);
    s.answer_next(Reply::rate_limited(30_000));
    match s.password(NEW_PASSWORD, P, Some(CURRENT)) {
        Err(FfiError::RateLimited {
            retry_after_ms: Some(ms),
        }) => assert!((25_000..=31_000).contains(&ms), "{ms}"),
        other => panic!("{other:?}"),
    }
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(s.updates().len(), 3);
    assert_eq!(s.profile(), before);
}

/// A change waiting behind another own write is checked again at its turn:
/// the e-mail address was locked meanwhile, so it is refused and never
/// sent.
#[test]
fn a_queued_change_is_checked_at_its_turn() {
    let Some(s) = setup("cred-turn", json!({}), |_| {}) else {
        return;
    };
    let gate = Gate::new();
    let status = s.busy_queue(&gate);
    let a = s.account.clone();
    let queued = begun(async move {
        a.change_email("q@rustket.local".into(), P, Some(CURRENT.into()))
            .await
    });
    s.mock.stream(
        "stream-notify-all",
        "public-settings-changed",
        json!(["updated", {"_id": "Accounts_AllowEmailChange", "value": false}]),
    );
    wait_until("the address locked", || {
        s.profile().credentials.email == FieldState::Locked
    });
    std::thread::sleep(QUIET_WINDOW);
    assert!(s.updates().is_empty(), "a change went out early");
    gate.open();
    assert_eq!(join_within(status), Ok(()));
    assert_eq!(join_within(queued), Err(refused(Refusal::NotAllowed)));
    std::thread::sleep(QUIET_WINDOW);
    assert!(s.updates().is_empty());
}

/// A sign-out answers a waiting change `NotSignedIn` and it is never sent;
/// a running one is answered `NotSignedIn` too, and its request, sent
/// already, reaches the server once (as a running `save_profile`).
#[test]
fn a_sign_out_drops_a_waiting_change() {
    let Some(s) = setup("cred-signout", json!({}), |_| {}) else {
        return;
    };
    let gate = Gate::new();
    let status = s.busy_queue(&gate);
    let a = s.account.clone();
    let waiting = begun(async move {
        a.change_password(NEW_PASSWORD.into(), P, Some(CURRENT.into()))
            .await
    });
    s.logout();
    assert_eq!(join_within(waiting), Err(FfiError::NotSignedIn));
    assert_eq!(join_within(status), Err(FfiError::NotSignedIn));
    gate.open();
    std::thread::sleep(QUIET_WINDOW);
    assert!(s.updates().is_empty());

    // A running one.
    sign_in(&s.account, &s.rec);
    let gate = Gate::new();
    let me = s.me.lock().unwrap().clone();
    s.answer_next(Reply::json(200, json!({"user": me, "success": true})).held(&gate));
    let a = s.account.clone();
    let running = begun(async move {
        a.change_email("r@rustket.local".into(), P, Some(CURRENT.into()))
            .await
    });
    s.mock.wait_request(|r| r.is("POST", UPDATE));
    s.logout();
    assert_eq!(join_within(running), Err(FfiError::NotSignedIn));
    gate.open();
    std::thread::sleep(QUIET_WINDOW);
    assert_eq!(s.updates().len(), 1);
}

/// A caller that stops waiting (a Kotlin cancellation) does not stop the
/// change: it is sent and applied.
#[test]
fn a_cancelled_caller_does_not_stop_it() {
    let Some(s) = setup("cred-cancel", json!({}), |_| {}) else {
        return;
    };
    let a = s.account.clone();
    // Nothing holds the answer back: it may be there at the first poll.
    let _left = poll_once_and_drop_or_finish(async move {
        a.change_email("c@rustket.local".into(), P, Some(CURRENT.into()))
            .await
    });
    s.mock.wait_request(|r| r.is("POST", UPDATE));
    wait_until("the new address applied", || {
        s.profile()
            .email
            .is_some_and(|e| e.address == "c@rustket.local" && !e.verified)
    });
    assert_eq!(s.updates().len(), 1);
}

/// A field the server does not let change is `Refused { NotAllowed }` with
/// nothing sent: the address and the password by their settings, the
/// password also when the user has none on this server.
#[test]
fn locked_fields_are_refused() {
    let Some(s) = setup("cred-locked", json!({}), |m| {
        m.set_setting("Accounts_AllowEmailChange", json!(false));
        m.set_setting("Accounts_AllowPasswordChange", json!(false));
    }) else {
        return;
    };
    let c = s.profile().credentials;
    assert_eq!(
        (c.email, c.password),
        (FieldState::Locked, FieldState::Locked)
    );
    let not_allowed = Err(refused(Refusal::NotAllowed));
    assert_eq!(s.email("l@rustket.local", P, Some(CURRENT)), not_allowed);
    assert_eq!(s.password(NEW_PASSWORD, P, Some(CURRENT)), not_allowed);
    let Some(t) = setup("cred-no-password", json!({"services": {}}), |_| {}) else {
        return;
    };
    assert_eq!(t.profile().credentials.password, FieldState::Locked);
    assert_eq!(t.password(NEW_PASSWORD, P, Some(CURRENT)), not_allowed);
    std::thread::sleep(QUIET_WINDOW);
    assert!(s.updates().is_empty() && t.updates().is_empty());
}

/// When a change answers, the state already shows what the server's answer
/// carried (here a name it changed as well), and `profile()` the new address.
#[test]
fn the_state_is_published_before_the_answer() {
    let Some(s) = setup("cred-published", json!({}), |_| {}) else {
        return;
    };
    // The publish follows the answer within microseconds when the order is
    // broken: each check catches it only sometimes, so it runs 20 times.
    for i in 0..20 {
        let (name, address) = (format!("Alice {i}"), format!("a{i}@rustket.local"));
        let mut me = s.me.lock().unwrap().clone();
        me["name"] = json!(name);
        me["emails"] = json!([{"address": address, "verified": false}]);
        s.answer_next(Reply::json(200, json!({"user": me, "success": true})));
        let p = s.email(&address, P, Some(CURRENT)).unwrap();
        assert_eq!(
            s.account.state().me.unwrap().name.as_deref(),
            Some(name.as_str())
        );
        let email = p.email.unwrap();
        assert_eq!(
            (email.address.as_str(), email.verified),
            (address.as_str(), false)
        );
    }
    assert_eq!(s.updates().len(), 20);
}

/// Every check of a change refuses before anything is sent, in its order;
/// the byte bounds let through exactly what they name.
#[test]
fn every_check_refuses_with_nothing_sent() {
    let Some(s) = setup("cred-checks", json!({}), |_| {}) else {
        return;
    };
    s.policy().unwrap();
    let current = s.profile().email.unwrap().address;
    // Only the current address (as the core compares it).
    assert!(invalid(&s.email(&format!(" {current} "), P, Some(CURRENT))));
    // The address.
    for bad in [
        "",
        "   ",
        "no-at-sign",
        "a@b",
        "a b@rustket.local",
        "a@@rustket.local",
        "a\u{0}b@rustket.local",
        "a\u{1f}b@rustket.local",
        "a\u{7f}b@rustket.local",
        "a\u{2028}b@rustket.local",
        "a\u{2029}b@rustket.local",
        "ab@rustket.local\u{0}",
    ] {
        assert!(invalid(&s.email(bad, P, Some(CURRENT))), "{bad:?}");
    }
    let domain = "@rustket.local";
    let address = |bytes: usize| format!("{}{domain}", "a".repeat(bytes - domain.len()));
    assert!(invalid(&s.email(&address(256), P, Some(CURRENT))));
    // The new password: empty, over 1024 bytes, against the kept policy.
    assert!(invalid(&s.password("", P, Some(CURRENT))));
    let over = format!("{}é", password_of(1023));
    assert_eq!(over.len(), 1025);
    assert!(invalid(&s.password(&over, P, Some(CURRENT))));
    assert!(invalid(&s.password(
        "alllowercase-and-long",
        P,
        Some(CURRENT)
    )));
    // The proof the factor (`Password`) needs.
    assert!(invalid(&s.password(NEW_PASSWORD, P, None)));
    assert!(invalid(&s.password(NEW_PASSWORD, P, Some(""))));
    let proof_over = format!("{}é", "p".repeat(1023));
    assert!(invalid(&s.password(NEW_PASSWORD, P, Some(&proof_over))));
    std::thread::sleep(QUIET_WINDOW);
    assert!(s.updates().is_empty());

    // The bounds themselves go out.
    let edge = address(255);
    s.email(&edge, P, Some(CURRENT)).unwrap();
    assert_eq!(s.updates()[0].json(), json!({"data": {"email": edge}}));
    let longest = password_of(1024);
    s.password(&longest, P, Some(&"p".repeat(1024))).unwrap();
    let r = &s.updates()[1];
    assert_eq!(r.json(), json!({"data": {"newPassword": longest}}));
    assert_eq!(
        r.header("x-2fa-code"),
        Some(rocketchat::auth::sha256_hex(&"p".repeat(1024)).as_str())
    );

    // A code that is only white space.
    let Some(t) = setup(
        "cred-checks-totp",
        json!({"services": {"password": {"exists": true}, "totp": {"enabled": true}}}),
        |_| {},
    ) else {
        return;
    };
    assert!(invalid(&t.email("c@rustket.local", TOTP, Some(" \t "))));
    // Suspended: `NotConnected`; signed out: `NotSignedIn`.
    let rk = t.rk.clone();
    block_on_foreign(async move { rk.suspend().await }).unwrap();
    assert_eq!(
        t.email("c@rustket.local", TOTP, Some("123456")),
        Err(FfiError::NotConnected)
    );
    t.rk.resume();
    wait_until("can_send again", || t.profile().can_send);
    t.logout();
    assert_eq!(
        t.email("c@rustket.local", TOTP, Some("123456")),
        Err(FfiError::NotSignedIn)
    );
    std::thread::sleep(QUIET_WINDOW);
    assert!(t.updates().is_empty());
}

/// The e-mailed code is asked for only when the factor is `Email`: the
/// server gets the user's name; any other factor is `InvalidArgument`
/// with nothing sent. E-mail codes on but no verified address: the server
/// would mail nobody, so the factor is the password and no code is asked.
#[test]
fn profile_code_only_for_an_emailed_factor() {
    let Some(s) = setup("cred-code-password", json!({}), |_| {}) else {
        return;
    };
    assert!(matches!(
        s.request_code(),
        Err(FfiError::InvalidArgument { .. })
    ));
    std::thread::sleep(QUIET_WINDOW);
    assert!(s.mock.requests_to("POST", SEND_CODE).is_empty());
    let Some(t) = setup(
        "cred-code-email",
        json!({"services": {"password": {"exists": true}, "email2fa": {"enabled": true}}}),
        |_| {},
    ) else {
        return;
    };
    assert_eq!(t.request_code(), Ok(()));
    let sent = t.mock.requests_to("POST", SEND_CODE);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].json(), json!({"emailOrUsername": "alice"}));
    t.mock.route("POST", SEND_CODE, Reply::rate_limited(10_000));
    assert!(matches!(
        t.request_code(),
        Err(FfiError::RateLimited { .. })
    ));

    // The code that never arrives.
    let Some(u) = setup(
        "cred-code-unverified",
        json!({"services": {"password": {"exists": true}, "email2fa": {"enabled": true}},
               "emails": [{"address": "alice@rustket.local", "verified": false}]}),
        |_| {},
    ) else {
        return;
    };
    assert_eq!(u.profile().credentials.factor, P);
    assert!(matches!(
        u.request_code(),
        Err(FfiError::InvalidArgument { .. })
    ));
    std::thread::sleep(QUIET_WINDOW);
    assert!(u.mock.requests_to("POST", SEND_CODE).is_empty());
}

/// Marker strings as the new password, the proof, the code and the typed
/// address: no error text, no `Debug` output of a record and no state
/// reaches one, through failing and successful changes.
#[test]
fn no_secret_in_debug_or_errors() {
    const PASSWORD: &str = "PassMark41aZ#q9";
    const PROOF: &str = "proofmark0d9e";
    // No dash or white space: the protocol sends a code without them.
    const CODE: &str = "codemark5b2c";
    const EMAIL: &str = "mailmarkc7f1@rustket.local";
    let secrets = [PASSWORD, PROOF, CODE, EMAIL, "mailmarkc7f1"];
    let Some(s) = setup("cred-secrets", json!({}), |_| {}) else {
        return;
    };
    let mut texts = Vec::new();
    let mut errors = Vec::new();
    // The server echoes what it got in its texts.
    let echo = Reply::json(
        400,
        json!({"success": false, "error": format!("{PASSWORD} {EMAIL} {PROOF}"),
               "errorType": format!("{EMAIL}-{PASSWORD}"), "message": format!("{CODE} {EMAIL}"),
               "details": {"field": format!("{EMAIL} {PASSWORD}")}}),
    );
    s.answer_next(echo.clone());
    errors.push(s.password(PASSWORD, P, Some(PROOF)).unwrap_err());
    s.answer_next(echo.clone());
    errors.push(s.email(EMAIL, P, Some(PROOF)).unwrap_err());
    s.answer_next(Reply::json(
        500,
        json!({"success": false, "error": PASSWORD}),
    ));
    errors.push(s.email(EMAIL, P, Some(PROOF)).unwrap_err());
    errors.push(s.email(&format!("{EMAIL} x"), P, Some(PROOF)).unwrap_err());
    errors.push(
        s.password(&format!("{PASSWORD}{}", "x".repeat(1100)), P, Some(PROOF))
            .unwrap_err(),
    );
    errors.push(
        s.password(PASSWORD, P, Some(&format!("{PROOF}{}", "x".repeat(1100))))
            .unwrap_err(),
    );
    errors.push(s.password(PASSWORD, TOTP, Some(PROOF)).unwrap_err());
    let p = s.password(PASSWORD, P, Some(PROOF)).unwrap();
    texts.push(format!("{p:?}"));
    let p = s.email(EMAIL, P, Some(PROOF)).unwrap();
    texts.push(format!("{p:?}"));
    texts.push(format!("{:?}", s.account.state()));
    texts.push(format!(
        "{:?}",
        s.account.check_password(PASSWORD.into(), PROOF.into())
    ));
    // A code.
    let Some(t) = setup(
        "cred-secrets-code",
        json!({"services": {"password": {"exists": true}, "email2fa": {"enabled": true}}}),
        |_| {},
    ) else {
        return;
    };
    t.answer_next(echo);
    errors.push(t.email(EMAIL, MAIL, Some(CODE)).unwrap_err());
    for e in &errors {
        texts.push(format!("{e}"));
        texts.push(format!("{e:?}"));
        texts.push(format!("{:?}", rustket_ffi::ErrorInfo::from(e)));
    }
    for text in &texts {
        for secret in secrets {
            assert!(!text.contains(secret), "{secret} in {text}");
        }
    }
}

/// Through whole failing and successful changes, at trace level, no log
/// line carries the new password, the proof (plain or hashed), the code
/// (as typed or as sent) or the typed address, also when the server's
/// failing answer echoes them.
#[test]
fn no_secret_in_logs() {
    const PASSWORD: &str = "PassMark93kQ#w7";
    const PROOF: &str = "proofmarke61a";
    // No dash or white space: the protocol sends a code without them.
    const CODE: &str = "codemark2f7d";
    const EMAIL: &str = "mailmark4b0e@rustket.local";
    let hashed = rocketchat::auth::sha256_hex(PROOF);
    let secrets = [
        PASSWORD,
        PROOF,
        CODE,
        EMAIL,
        "mailmark4b0e",
        hashed.as_str(),
    ];
    let logs = logs();
    let Some(s) = setup("cred-logs", json!({}), |_| {}) else {
        return;
    };
    s.policy().unwrap();
    let _ = s.account.check_password(PASSWORD.into(), PROOF.into());
    s.answer_next(api_error("error-password-same-as-current"));
    assert!(s.password(PASSWORD, P, Some(PROOF)).is_err());
    // The server's raw error text quotes what it got.
    let echo = Reply::json(
        400,
        json!({"success": false, "error": format!("{EMAIL} is already in use :( {PASSWORD}"),
               "errorType": "error-field-unavailable", "message": format!("{EMAIL} {PASSWORD}"),
               "details": {"field": format!("{EMAIL} {PASSWORD}")}}),
    );
    s.answer_next(echo.clone());
    assert!(s.email(EMAIL, P, Some(PROOF)).is_err());
    s.answer_next(echo.clone());
    assert!(s.password(PASSWORD, P, Some(PROOF)).is_err());
    s.answer_next(Reply::json(500, json!({"success": false, "error": "x"})));
    assert!(s.email(EMAIL, P, Some(PROOF)).is_err());
    s.password(PASSWORD, P, Some(PROOF)).unwrap();
    s.email(EMAIL, P, Some(PROOF)).unwrap();
    let Some(t) = setup(
        "cred-logs-code",
        json!({"services": {"password": {"exists": true}, "email2fa": {"enabled": true}}}),
        |_| {},
    ) else {
        return;
    };
    t.request_code().unwrap();
    t.answer_next(totp_invalid("email"));
    assert_eq!(
        t.password(PASSWORD, MAIL, Some(CODE)),
        Err(FfiError::TwoFactorInvalid)
    );
    t.answer_next(echo);
    assert!(t.email(EMAIL, MAIL, Some(CODE)).is_err());
    t.password(PASSWORD, MAIL, Some(CODE)).unwrap();
    wait_log(&logs, &s.account.server_id(), "a credential change failed");
    wait_log(&logs, &t.account.server_id(), "a credential change failed");
    let lines = logs.flushed_since_start();
    // The sink takes trace lines, and the protocol's lines of these
    // requests (its failed answers) reached it.
    assert!(lines.iter().any(|l| l.starts_with("Trace ")));
    assert!(lines.iter().any(|l| l.contains("rocketchat::rest")));
    for line in lines {
        for secret in &secrets {
            assert!(!line.contains(secret), "{secret} in {line}");
        }
    }
}
