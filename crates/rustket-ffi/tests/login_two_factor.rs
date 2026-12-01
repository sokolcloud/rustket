//! The two-factor round of a password login (answering it, a wrong code, a
//! new challenge, resending an e-mailed code), cancelling a login and
//! reloading the login options, against the mock server of
//! `support/mock_rc.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};

use rustket_ffi::{
    Account, AccountNotice, AccountObserver, AccountPhase, AccountSnapshot, AuthRejection,
    ErrorInfo, ErrorKind, FfiError, LoginOptions, LoginOutcome, RoomListSnapshot, TwoFactorMethod,
    TwoFactorPrompt,
};
use serde_json::{Value, json};
use support::account::*;
use support::mock_rc::{Gate, MockRc, Reply, TOKEN, WAIT};
use support::proxied;

/// Polls `fut` from a foreign thread, like `support::block_on_foreign`, but
/// fails after [`WAIT`] instead of hanging when it never resolves.
fn on_foreign<F>(fut: F) -> F::Output
where
    F: std::future::Future + Send + 'static,
    F::Output: Send + 'static,
{
    join_within(std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(fut)
    }))
}

fn login(account: &Arc<Account>, user: &str, password: &str) -> Result<LoginOutcome, FfiError> {
    let (a, user, password) = (account.clone(), user.to_owned(), password.to_owned());
    on_foreign(async move { a.login_password(user, password).await })
}

fn submit(account: &Arc<Account>, code: &str) -> Result<LoginOutcome, FfiError> {
    let (a, code) = (account.clone(), code.to_owned());
    on_foreign(async move { a.submit_two_factor_code(code).await })
}

fn resend(account: &Arc<Account>) -> Result<(), FfiError> {
    let a = account.clone();
    on_foreign(async move { a.resend_email_code().await })
}

fn reload_options(account: &Arc<Account>) -> Result<LoginOptions, FfiError> {
    let a = account.clone();
    on_foreign(async move { a.reload_login_options().await })
}

/// Runs `fut` on a foreign thread and returns once it was polled for the
/// first time (an account call has sent its command then).
fn spawn_polled<F>(fut: F) -> std::thread::JoinHandle<F::Output>
where
    F: std::future::Future + Send + 'static,
    F::Output: Send + 'static,
{
    let (polled, rx) = channel();
    let handle = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(async move {
                let mut fut = Box::pin(fut);
                let mut polled = Some(polled);
                std::future::poll_fn(|cx| {
                    let r = fut.as_mut().poll(cx);
                    if let Some(p) = polled.take() {
                        p.send(()).unwrap();
                    }
                    r
                })
                .await
            })
    });
    rx.recv_timeout(WAIT).unwrap();
    handle
}

/// The prompt of the round in progress, as `state()` shows it.
fn shown_prompt(account: &Account) -> Option<TwoFactorPrompt> {
    account.state().login.and_then(|l| l.two_factor)
}

/// Signs in as carol up to the e-mail challenge of
/// `login_totp_required_email.json`.
fn email_round(mock: &MockRc, account: &Arc<Account>) -> TwoFactorPrompt {
    mock.push_login(Reply::fixture(401, "login_totp_required_email.json"));
    match login(account, "carol", "pw") {
        Ok(LoginOutcome::TwoFactorRequired { prompt }) => prompt,
        r => panic!("no two-factor prompt: {r:?}"),
    }
}

/// A `totp-required` answer asking for `method`.
fn challenge(method: &str, available: &[&str]) -> Reply {
    Reply::json(
        401,
        json!({"success": false, "error": "totp-required", "status": "error",
               "details": {"method": method, "availableMethods": available},
               "message": "TOTP Required"}),
    )
}

/// The `totp-invalid` answer of the error parser's unit test.
fn invalid_code() -> Reply {
    Reply::json(
        401,
        json!({"success": false, "error": "totp-invalid", "status": "error",
               "details": {"method": "totp"}, "message": "TOTP Invalid"}),
    )
}

/// A `totp-invalid` answer to an e-mailed code with these challenge
/// details, as Rocket.Chat 8.9.1 sends them (`codeGenerated`, `codeExpires`).
fn invalid_email_code(details: Value) -> Reply {
    let mut d = json!({"method": "email", "emailOrUsername": "carol",
                       "availableMethods": ["email"]});
    d.as_object_mut()
        .unwrap()
        .extend(details.as_object().unwrap().clone());
    Reply::json(
        401,
        json!({"success": false, "error": "totp-invalid", "status": "error",
               "details": d, "message": "TOTP Invalid"}),
    )
}

/// The answer to the wrong e-mailed code that reaches the server's limit
/// (a live probe of Rocket.Chat 8.9.1).
fn too_many_codes() -> Reply {
    Reply::json(
        401,
        json!({"success": false, "error": "totp-max-attempts", "status": "error",
               "details": {"method": "email", "emailOrUsername": "carol",
                           "codeGenerated": false,
                           "codeExpires": "2026-11-07T17:05:23.370Z",
                           "availableMethods": ["email"]},
               "message": "TOTP Maximun Failed Attempts Reached"}),
    )
}

/// `2026-11-07T17:09:00.000Z` in milliseconds since the epoch.
const LATER_EXPIRY_MS: i64 = 1_794_071_340_000;

/// States and notices of an account in the order the observer got them.
enum Event {
    State(Box<AccountSnapshot>),
    Notice(AccountNotice),
}

#[derive(Default)]
struct Timeline(Mutex<Vec<Event>>);

impl AccountObserver for Timeline {
    fn on_state(&self, state: AccountSnapshot) -> Result<(), FfiError> {
        self.0.lock().unwrap().push(Event::State(Box::new(state)));
        Ok(())
    }
    fn on_room_list(&self, _: RoomListSnapshot) -> Result<(), FfiError> {
        Ok(())
    }
    fn on_notice(&self, notice: AccountNotice) -> Result<(), FfiError> {
        self.0.lock().unwrap().push(Event::Notice(notice));
        Ok(())
    }
}

impl Timeline {
    fn len(&self) -> usize {
        self.0.lock().unwrap().len()
    }

    /// Waits for a state after event `from` that satisfies `f`.
    fn wait_state(&self, from: usize, what: &str, f: impl Fn(&AccountSnapshot) -> bool) {
        wait_until(what, || {
            self.0.lock().unwrap()[from..]
                .iter()
                .any(|e| matches!(e, Event::State(s) if f(s)))
        });
    }

    /// Waits for notice `n` after event `from` and returns the last state
    /// delivered between them.
    fn state_before_notice(&self, from: usize, n: &AccountNotice) -> Option<AccountSnapshot> {
        let at = || {
            self.0.lock().unwrap()[from..]
                .iter()
                .position(|e| matches!(e, Event::Notice(x) if x == n))
        };
        wait_until("the notice", || at().is_some());
        let at = from + at().unwrap();
        self.0.lock().unwrap()[from..at]
            .iter()
            .rev()
            .find_map(|e| match e {
                Event::State(s) => Some((**s).clone()),
                Event::Notice(_) => None,
            })
    }
}

fn logins(mock: &MockRc) -> Vec<Value> {
    mock.requests_to("POST", "/api/v1/login")
        .iter()
        .map(|r| r.json())
        .collect()
}

#[test]
fn email_code_round_signs_in() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (_rk, account, _dirs) = account_with_store(&mock, "2fa-email", &store);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    let prompt = email_round(&mock, &account);
    assert_eq!(prompt.method, TwoFactorMethod::Email);
    assert_eq!(shown_prompt(&account), Some(prompt));

    // An e-mailed code as the mail shows it.
    assert_eq!(submit(&account, " 435-478 "), Ok(LoginOutcome::SignedIn));
    let state = account.state();
    assert_eq!(state.phase, AccountPhase::SignedIn);
    assert_eq!(state.login, None);
    let sent = logins(&mock);
    assert_eq!(sent.len(), 2);
    // `LoginRequest::body_with_code`: the password body plus the code.
    assert_eq!(sent[1]["user"], "carol");
    assert_eq!(sent[1]["code"], "435478");
    assert_eq!(sent[1]["password"], sent[0]["password"]);
    assert!(sent[0].get("code").is_none());
    rec.wait_state("online", online);
    wait_until("the stored token", || {
        store.entries().get(&token_entry(&account.server_id())) == Some(&TOKEN.as_bytes().to_vec())
    });
}

#[test]
fn invalid_code_keeps_prompt() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "2fa-invalid");
    let prompt = email_round(&mock, &account);
    mock.push_login(invalid_code());
    assert_eq!(submit(&account, "111111"), Err(FfiError::TwoFactorInvalid));
    let screen = account.state().login.unwrap();
    assert_eq!(screen.two_factor, Some(prompt));
    assert!(!screen.busy);
    assert_eq!(submit(&account, "222222"), Ok(LoginOutcome::SignedIn));
    assert_eq!(logins(&mock)[2]["code"], "222222");
}

/// A refused code whose answer says the server mailed a new code updates
/// the prompt before the caller gets `TwoFactorInvalid`: `code_sent`, and
/// the new expiry (none when the answer names none).
#[test]
fn invalid_code_that_mailed_a_new_one_updates_the_prompt() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "2fa-invalid-new-code");
    let prompt = email_round(&mock, &account);
    assert!(!prompt.code_sent);
    assert!(prompt.expires_at_ms.is_some());
    mock.push_login(invalid_email_code(json!({"codeGenerated": true})));
    assert_eq!(submit(&account, "111111"), Err(FfiError::TwoFactorInvalid));
    // Shown when the answer comes, no wait.
    let mailed = TwoFactorPrompt {
        code_sent: true,
        expires_at_ms: None,
        ..prompt.clone()
    };
    assert_eq!(shown_prompt(&account), Some(mailed.clone()));
    // A new code with its expiry.
    mock.push_login(invalid_email_code(
        json!({"codeGenerated": true, "codeExpires": "2026-11-07T17:09:00.000Z"}),
    ));
    assert_eq!(submit(&account, "222222"), Err(FfiError::TwoFactorInvalid));
    assert_eq!(
        shown_prompt(&account),
        Some(TwoFactorPrompt {
            expires_at_ms: Some(LATER_EXPIRY_MS),
            ..mailed
        })
    );
    assert_eq!(submit(&account, "333333"), Ok(LoginOutcome::SignedIn));
}

/// The prompt a refusal refreshed is published before the answer: with the
/// caller gone the answer is a `LoginFailed` notice, and the observer gets
/// the refreshed state first (states and notices share one ordered queue).
/// The refusal is held until the observer has the busy state, so no
/// earlier delivery can carry the refreshed state in its place.
#[test]
fn refreshed_prompt_precedes_the_answer() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "2fa-refresh-order");
    let prompt = email_round(&mock, &account);
    let tl = Arc::new(Timeline::default());
    account.set_observer(Some(tl.clone()));
    tl.wait_state(0, "the prompt", |s| {
        s.login
            .as_ref()
            .is_some_and(|l| l.two_factor.is_some() && !l.busy)
    });
    let gate = Gate::new();
    mock.push_login(invalid_email_code(json!({"codeGenerated": true})).held(&gate));
    let from = tl.len();
    let a = account.clone();
    poll_once_and_drop(async move { a.submit_two_factor_code("111111".into()).await });
    tl.wait_state(from, "busy", |s| s.login.as_ref().is_some_and(|l| l.busy));
    gate.open();
    let failed = AccountNotice::LoginFailed {
        error: ErrorInfo {
            kind: ErrorKind::TwoFactorInvalid,
            reason: None,
        },
    };
    let before = tl
        .state_before_notice(from, &failed)
        .expect("no state before the notice");
    assert_eq!(
        before.login.and_then(|l| l.two_factor),
        Some(TwoFactorPrompt {
            code_sent: true,
            expires_at_ms: None,
            ..prompt
        }),
        "the refreshed prompt did not precede the answer's notice"
    );
}

/// A refused code whose answer carries only an expiry (no new mail) takes
/// the expiry and keeps `code_sent`; one with neither keeps the prompt.
#[test]
fn invalid_code_with_only_an_expiry_takes_the_expiry() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "2fa-invalid-expiry");
    let prompt = email_round(&mock, &account);
    mock.push_login(invalid_email_code(
        json!({"codeGenerated": false, "codeExpires": "2026-11-07T17:09:00.000Z"}),
    ));
    assert_eq!(submit(&account, "111111"), Err(FfiError::TwoFactorInvalid));
    let later = TwoFactorPrompt {
        expires_at_ms: Some(LATER_EXPIRY_MS),
        ..prompt.clone()
    };
    assert_eq!(shown_prompt(&account), Some(later.clone()));
    assert!(!later.code_sent);
    mock.push_login(invalid_email_code(json!({})));
    assert_eq!(submit(&account, "222222"), Err(FfiError::TwoFactorInvalid));
    assert_eq!(shown_prompt(&account), Some(later));
}

/// The refusal of a code whose round ended meanwhile (a new login replaced
/// it) changes nothing, even when it says a new code was mailed.
#[test]
fn late_refusal_leaves_a_newer_prompt_alone() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "2fa-invalid-late");
    email_round(&mock, &account);
    let gate = Gate::new();
    mock.push_login(invalid_email_code(json!({"codeGenerated": true})).held(&gate));
    let a = account.clone();
    let first = std::thread::spawn(move || submit(&a, "111111"));
    wait_until("the code request", || logins(&mock).len() == 2);
    let newer = email_round(&mock, &account);
    assert_eq!(join_within(first), Err(FfiError::Cancelled));
    gate.open();
    // A window, not a decision: correct code shows `newer` at any speed;
    // the late refusal reaches the actor within it on any usual machine.
    let quiet = std::time::Instant::now() + std::time::Duration::from_millis(500);
    while std::time::Instant::now() < quiet {
        assert_eq!(shown_prompt(&account), Some(newer.clone()));
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(submit(&account, "222222"), Ok(LoginOutcome::SignedIn));
}

/// Too many wrong codes (`totp-max-attempts`) is its own rejection and
/// keeps the prompt as it was; the next wrong code's answer, which mails a
/// new code, shows in the prompt, and the new code signs in.
#[test]
fn too_many_wrong_codes_keeps_the_prompt() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "2fa-max-attempts");
    let prompt = email_round(&mock, &account);
    mock.push_login(too_many_codes());
    assert_eq!(
        submit(&account, "111111"),
        Err(FfiError::Unauthorized {
            rejection: AuthRejection::TwoFactorAttemptsExceeded
        })
    );
    let screen = account.state().login.unwrap();
    assert_eq!(screen.two_factor, Some(prompt.clone()));
    assert!(!screen.busy);
    assert_eq!(
        account.state().phase,
        AccountPhase::SignedOut { reason: None }
    );
    mock.push_login(invalid_email_code(json!({"codeGenerated": true})));
    assert_eq!(submit(&account, "222222"), Err(FfiError::TwoFactorInvalid));
    assert_eq!(
        shown_prompt(&account),
        Some(TwoFactorPrompt {
            code_sent: true,
            expires_at_ms: None,
            ..prompt
        })
    );
    assert_eq!(submit(&account, "333333"), Ok(LoginOutcome::SignedIn));
    assert_eq!(logins(&mock)[3]["code"], "333333");
}

#[test]
fn second_challenge_replaces_prompt() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "2fa-second");
    let first = email_round(&mock, &account);
    mock.push_login(challenge("totp", &["totp", "email"]));
    let Ok(LoginOutcome::TwoFactorRequired { prompt }) = submit(&account, "111111") else {
        panic!("no second challenge");
    };
    assert_ne!(prompt, first);
    assert_eq!(prompt.method, TwoFactorMethod::Totp);
    assert_eq!(
        prompt.available,
        [TwoFactorMethod::Totp, TwoFactorMethod::Email]
    );
    // No address in the challenge: the user name typed.
    assert_eq!(prompt.email_or_username.as_deref(), Some("carol"));
    assert_eq!(shown_prompt(&account), Some(prompt));
    assert_eq!(submit(&account, "333333"), Ok(LoginOutcome::SignedIn));
    let sent = logins(&mock);
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[2]["user"], "carol");
    assert_eq!(sent[2]["code"], "333333");
}

#[test]
fn password_method_sends_the_password_digest() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "2fa-password");
    mock.push_login(challenge("password", &["password"]));
    let Ok(LoginOutcome::TwoFactorRequired { prompt }) = login(&account, "alice", "pw") else {
        panic!("no prompt");
    };
    assert_eq!(prompt.method, TwoFactorMethod::Password);
    // A password is not trimmed or stripped like a code.
    assert_eq!(submit(&account, "my pass-word"), Ok(LoginOutcome::SignedIn));
    assert_eq!(
        logins(&mock)[1]["code"],
        rocketchat::auth::sha256_hex("my pass-word")
    );
}

#[test]
fn resend_email_code() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "2fa-resend");
    assert_eq!(resend(&account), Err(FfiError::NoLoginInProgress));
    mock.route(
        "POST",
        "/api/v1/users.2fa.sendEmailCode",
        Reply::json(200, json!({"success": true})),
    );
    let prompt = email_round(&mock, &account);
    assert!(!prompt.code_sent);
    assert!(prompt.expires_at_ms.is_some());
    assert_eq!(resend(&account), Ok(()));
    let req = mock.wait_request(|r| r.is("POST", "/api/v1/users.2fa.sendEmailCode"));
    assert_eq!(req.json(), json!({"emailOrUsername": "carol"}));
    assert_eq!(req.header("x-auth-token"), None);
    // The state already shows the new code.
    let resent = shown_prompt(&account).unwrap();
    assert_eq!(
        resent,
        TwoFactorPrompt {
            code_sent: true,
            expires_at_ms: None,
            ..prompt
        }
    );

    // A server error is returned and keeps the round as it was.
    mock.route(
        "POST",
        "/api/v1/users.2fa.sendEmailCode",
        Reply::json(500, json!({"success": false, "error": "boom"})),
    );
    let r = resend(&account);
    assert!(matches!(r, Err(FfiError::Server { .. })), "{r:?}");
    assert_eq!(shown_prompt(&account), Some(resent));
    assert_eq!(submit(&account, "123456"), Ok(LoginOutcome::SignedIn));
}

/// A resend is allowed while a code submission is in flight, and marks the
/// round it was asked for.
#[test]
fn resend_while_a_submission_is_in_flight() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "2fa-resend-busy");
    mock.route(
        "POST",
        "/api/v1/users.2fa.sendEmailCode",
        Reply::json(200, json!({"success": true})),
    );
    let prompt = email_round(&mock, &account);
    let gate = Gate::new();
    mock.push_login(Reply::fixture(200, "login_success.json").held(&gate));
    let a = account.clone();
    let first = std::thread::spawn(move || submit(&a, "111111"));
    wait_until("the code request", || logins(&mock).len() == 2);
    assert_eq!(resend(&account), Ok(()));
    let screen = account.state().login.unwrap();
    assert!(screen.busy);
    assert_eq!(
        screen.two_factor,
        Some(TwoFactorPrompt {
            code_sent: true,
            expires_at_ms: None,
            ..prompt
        })
    );
    gate.open();
    assert_eq!(join_within(first), Ok(LoginOutcome::SignedIn));
}

/// A resend that fails while a code is checked does not replace the code:
/// the refusal's expiry is that code's and is taken.
#[test]
fn failed_resend_keeps_the_refusal_expiry() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "failed-resend");
    mock.route(
        "POST",
        "/api/v1/users.2fa.sendEmailCode",
        Reply::json(
            400,
            json!({"success": false, "error": "error-invalid-user"}),
        ),
    );
    let prompt = email_round(&mock, &account);
    let gate = Gate::new();
    mock.push_login(
        invalid_email_code(
            json!({"codeGenerated": false, "codeExpires": "2026-11-07T17:09:00.000Z"}),
        )
        .held(&gate),
    );
    let a = account.clone();
    let first = std::thread::spawn(move || submit(&a, "111111"));
    wait_until("the code request", || logins(&mock).len() == 2);
    assert!(resend(&account).is_err());
    assert_eq!(shown_prompt(&account), Some(prompt.clone()));
    gate.open();
    assert_eq!(join_within(first), Err(FfiError::TwoFactorInvalid));
    assert_eq!(
        shown_prompt(&account),
        Some(TwoFactorPrompt {
            expires_at_ms: Some(LATER_EXPIRY_MS),
            ..prompt
        })
    );
}

/// A code checked before a resend replaced it is refused after the resend
/// answered: the expiry that refusal names is the replaced code's, so the
/// prompt keeps the resent code's (unknown) expiry. A refusal of a code
/// sent after the resend takes its expiry and keeps `code_sent`.
#[test]
fn refusal_after_a_resend_keeps_the_resent_prompt() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "2fa-resend-refused");
    mock.route(
        "POST",
        "/api/v1/users.2fa.sendEmailCode",
        Reply::json(200, json!({"success": true})),
    );
    let prompt = email_round(&mock, &account);
    let gate = Gate::new();
    mock.push_login(
        invalid_email_code(
            json!({"codeGenerated": false, "codeExpires": "2026-11-07T17:05:23.370Z"}),
        )
        .held(&gate),
    );
    let a = account.clone();
    let first = std::thread::spawn(move || submit(&a, "111111"));
    wait_until("the code request", || logins(&mock).len() == 2);
    assert_eq!(resend(&account), Ok(()));
    let resent = TwoFactorPrompt {
        code_sent: true,
        expires_at_ms: None,
        ..prompt
    };
    assert_eq!(shown_prompt(&account), Some(resent.clone()));
    gate.open();
    assert_eq!(join_within(first), Err(FfiError::TwoFactorInvalid));
    assert_eq!(shown_prompt(&account), Some(resent.clone()));

    mock.push_login(invalid_email_code(
        json!({"codeGenerated": false, "codeExpires": "2026-11-07T17:09:00.000Z"}),
    ));
    assert_eq!(submit(&account, "222222"), Err(FfiError::TwoFactorInvalid));
    assert_eq!(
        shown_prompt(&account),
        Some(TwoFactorPrompt {
            expires_at_ms: Some(LATER_EXPIRY_MS),
            ..resent
        })
    );
    assert_eq!(submit(&account, "333333"), Ok(LoginOutcome::SignedIn));
}

/// A resend that answers after its round ended (a cancel, a new login, a new
/// challenge) returns `Ok` and leaves the prompt shown then alone.
#[test]
fn late_resend_leaves_a_newer_prompt_alone() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "2fa-resend-late");
    let resends = || {
        mock.requests_to("POST", "/api/v1/users.2fa.sendEmailCode")
            .len()
    };
    // Starts a resend held by a new gate and waits until it reached the server.
    let held_resend = || {
        let gate = Gate::new();
        mock.route(
            "POST",
            "/api/v1/users.2fa.sendEmailCode",
            Reply::json(200, json!({"success": true})).held(&gate),
        );
        let before = resends();
        let a = account.clone();
        let pending = spawn_polled(async move { a.resend_email_code().await });
        wait_until("the resend", || resends() == before + 1);
        (gate, pending)
    };

    // After a cancel.
    email_round(&mock, &account);
    let (gate, pending) = held_resend();
    account.cancel_login();
    wait_until("the round ends", || shown_prompt(&account).is_none());
    gate.open();
    assert_eq!(join_within(pending), Ok(()));
    assert_eq!(shown_prompt(&account), None);

    // After a new login.
    email_round(&mock, &account);
    let (gate, pending) = held_resend();
    let newer = email_round(&mock, &account);
    gate.open();
    assert_eq!(join_within(pending), Ok(()));
    assert_eq!(shown_prompt(&account), Some(newer));

    // After a new challenge answering a code.
    let (gate, pending) = held_resend();
    mock.push_login(challenge("totp", &["totp", "email"]));
    let Ok(LoginOutcome::TwoFactorRequired { prompt: newer }) = submit(&account, "111111") else {
        panic!("no second challenge");
    };
    gate.open();
    assert_eq!(join_within(pending), Ok(()));
    assert!(!newer.code_sent);
    assert_eq!(shown_prompt(&account), Some(newer));
}

#[test]
fn cancel_forgets_request_and_revokes_late_success() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "2fa-cancel");
    let gate = Gate::new();
    mock.push_login(Reply::fixture(200, "login_success.json").held(&gate));
    let a = account.clone();
    let first = std::thread::spawn(move || login(&a, "alice", "pw"));
    mock.wait_request(|r| r.is("POST", "/api/v1/login"));
    wait_until("busy", || account.state().login.is_some_and(|l| l.busy));
    account.cancel_login();
    assert_eq!(join_within(first), Err(FfiError::Cancelled));
    // Published before the answer: no wait.
    assert!(account.state().login.is_some_and(|l| !l.busy));
    assert_eq!(shown_prompt(&account), None);
    assert!(mock.requests_to("POST", "/api/v1/logout").is_empty());
    gate.open();
    let logout = mock.wait_request(|r| r.is("POST", "/api/v1/logout"));
    assert_eq!(logout.header("x-auth-token"), Some(TOKEN));
    let state = account.state();
    assert_eq!(state.phase, AccountPhase::SignedOut { reason: None });
    assert!(!account.info().signed_in);
    assert_eq!(mock.ddp_connections(), 0, "a session started");

    // A cancel during a round ends it.
    email_round(&mock, &account);
    account.cancel_login();
    assert_eq!(submit(&account, "123456"), Err(FfiError::NoLoginInProgress));
    wait_until("the round ends", || shown_prompt(&account).is_none());
}

/// A login that succeeds after its account ended (the `Rustket` dropped) is
/// signed out again on the server.
#[test]
fn login_succeeding_after_the_account_ended_is_revoked() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (rk, account, _dirs) = account_on(&mock, "2fa-ended");
    let gate = Gate::new();
    mock.push_login(Reply::fixture(200, "login_success.json").held(&gate));
    let a = account.clone();
    let first = std::thread::spawn(move || login(&a, "alice", "pw"));
    mock.wait_request(|r| r.is("POST", "/api/v1/login"));
    drop(rk);
    assert_eq!(join_within(first), Err(FfiError::AccountStopped));
    assert!(mock.requests_to("POST", "/api/v1/logout").is_empty());
    gate.open();
    let logout = mock.wait_request(|r| r.is("POST", "/api/v1/logout"));
    assert_eq!(logout.header("x-auth-token"), Some(TOKEN));
    assert_eq!(mock.ddp_connections(), 0, "a session started");
}

#[test]
fn rate_limited_carries_retry_after() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "2fa-rate");
    let prompt = email_round(&mock, &account);
    mock.push_login(Reply::rate_limited(30_000));
    let r = submit(&account, "123456");
    let Err(FfiError::RateLimited {
        retry_after_ms: Some(ms),
    }) = r
    else {
        panic!("{r:?}");
    };
    assert!(ms > 0 && ms <= 30_000, "{ms}");
    assert_eq!(shown_prompt(&account), Some(prompt));
    assert_eq!(submit(&account, "123456"), Ok(LoginOutcome::SignedIn));
}

#[test]
fn submit_is_refused_without_a_round_with_an_empty_code_and_while_in_flight() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "2fa-refused");
    assert_eq!(submit(&account, "123456"), Err(FfiError::NoLoginInProgress));
    let prompt = email_round(&mock, &account);
    assert_eq!(
        submit(&account, " \t"),
        Err(FfiError::InvalidArgument {
            reason: "a code is required".into()
        })
    );
    let gate = Gate::new();
    mock.push_login(Reply::fixture(200, "login_success.json").held(&gate));
    let a = account.clone();
    let first = std::thread::spawn(move || submit(&a, "111111"));
    wait_until("the code request", || logins(&mock).len() == 2);
    assert_eq!(
        submit(&account, "222222"),
        Err(FfiError::InvalidArgument {
            reason: "a login request is already in flight".into()
        })
    );
    let screen = account.state().login.unwrap();
    assert!(screen.busy);
    assert_eq!(screen.two_factor, Some(prompt));
    gate.open();
    assert_eq!(join_within(first), Ok(LoginOutcome::SignedIn));
    assert_eq!(logins(&mock).len(), 2);
}

#[test]
fn code_never_reaches_snapshots_errors_or_logs() {
    if proxied() {
        return;
    }
    const CODE: &str = "580341";
    const PASSWORD_CODE: &str = "Pa55-2fa-7c1d";
    let logs = logs();
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "2fa-secrets");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));

    // A wrong e-mailed code, then a cancel.
    email_round(&mock, &account);
    mock.push_login(invalid_code());
    let invalid = submit(&account, CODE).unwrap_err();
    mock.push_login(Reply::rate_limited(1_000));
    let limited = submit(&account, CODE).unwrap_err();
    mock.push_login(too_many_codes());
    let exceeded = submit(&account, CODE).unwrap_err();
    mock.push_login(invalid_email_code(json!({"codeGenerated": true})));
    let mailed = submit(&account, CODE).unwrap_err();
    let mailed_state = format!("{:?}", account.state());
    assert!(mailed_state.contains("code_sent: true"), "{mailed_state}");
    account.cancel_login();
    // The password method: the code is the password, sent as its digest.
    mock.push_login(challenge("password", &["password"]));
    let Ok(LoginOutcome::TwoFactorRequired { prompt }) = login(&account, "alice", "pw") else {
        panic!("no prompt");
    };
    mock.push_login(invalid_code());
    let invalid_pw = submit(&account, PASSWORD_CODE).unwrap_err();
    assert_eq!(submit(&account, PASSWORD_CODE), Ok(LoginOutcome::SignedIn));
    rec.wait_state("online", online);
    assert_eq!(
        logins(&mock).last().unwrap()["code"],
        rocketchat::auth::sha256_hex(PASSWORD_CODE)
    );

    let seen = rec.seen.lock().unwrap();
    let mut outputs = vec![
        format!("{invalid:?}"),
        invalid.to_string(),
        format!("{limited:?}"),
        limited.to_string(),
        format!("{exceeded:?}"),
        exceeded.to_string(),
        format!("{mailed:?}"),
        mailed.to_string(),
        mailed_state,
        format!("{invalid_pw:?}"),
        invalid_pw.to_string(),
        format!("{prompt:?}"),
        format!("{:?}", account.state()),
        format!("{:?}", account.info()),
        format!("{:?}", account.room_list()),
    ];
    outputs.extend(seen.states.iter().map(|s| format!("{s:?}")));
    outputs.extend(seen.lists.iter().map(|s| format!("{s:?}")));
    outputs.extend(seen.notices.iter().map(|s| format!("{s:?}")));
    drop(seen);
    let logged = logs.0.lock().unwrap().clone();
    assert!(!logged.is_empty(), "nothing was logged");
    outputs.extend(logged);
    let digest = rocketchat::auth::sha256_hex(PASSWORD_CODE);
    for out in &outputs {
        assert!(!out.contains(CODE), "code in {out}");
        assert!(!out.contains(PASSWORD_CODE), "password code in {out}");
        assert!(!out.contains(&digest), "password code digest in {out}");
        assert!(!out.contains(TOKEN), "token in {out}");
    }
}

// --- reloading the login options ---------------------------------------------

#[test]
fn reload_login_options_returns_the_options() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "options-reload");
    let held = account.state().login.unwrap().options.unwrap();
    assert!(!held.ldap);
    // Changed after the probe: only a fetch shows it.
    mock.set_setting("LDAP_Enable", json!(true));
    let before = mock.requests_to("GET", "/api/v1/settings.oauth").len();
    let options = reload_options(&account).unwrap();
    assert!(options.form);
    assert!(options.ldap);
    assert_eq!(options.services.len(), 6);
    assert_eq!(account.state().login.unwrap().options, Some(options));
    assert_eq!(
        mock.requests_to("GET", "/api/v1/settings.oauth").len(),
        before + 1
    );
}

/// Routes `/api/info` through `gate`, counting the calls.
fn held_info(mock: &MockRc, gate: &Gate) -> Arc<AtomicUsize> {
    let calls = Arc::new(AtomicUsize::new(0));
    let (c, g) = (calls.clone(), gate.clone());
    mock.route_fn("GET", "/api/info", move |_| {
        c.fetch_add(1, Ordering::SeqCst);
        Reply::fixture(200, "info.json").held(&g)
    });
    calls
}

#[test]
fn reload_login_options_shares_one_fetch() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "options-shared");
    // Changed after the probe: only the fetch shows it.
    mock.set_setting("LDAP_Enable", json!(true));
    let gate = Gate::new();
    let calls = held_info(&mock, &gate);
    let (public, oauth) = (
        mock.requests_to("GET", "/api/v1/settings.public").len(),
        mock.requests_to("GET", "/api/v1/settings.oauth").len(),
    );
    let a = account.clone();
    let first = spawn_polled(async move { a.reload_login_options().await });
    wait_until("the fetch", || calls.load(Ordering::SeqCst) == 1);
    let a = account.clone();
    let second = spawn_polled(async move { a.reload_login_options().await });
    gate.open();
    let (first, second) = (join_within(first), join_within(second));
    assert!(first.as_ref().is_ok_and(|o| o.form && o.ldap), "{first:?}");
    assert_eq!(first, second);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        mock.requests_to("GET", "/api/v1/settings.public").len(),
        public + 1
    );
    assert_eq!(
        mock.requests_to("GET", "/api/v1/settings.oauth").len(),
        oauth + 1
    );
}

#[test]
fn reload_login_options_returns_the_fetch_error() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "options-error");
    mock.route(
        "GET",
        "/api/info",
        Reply::json(500, json!({"success": false})),
    );
    let r = reload_options(&account);
    assert!(matches!(r, Err(FfiError::Server { .. })), "{r:?}");
    let screen = account.state().login.unwrap();
    assert!(screen.options_error.is_some());
    // The options of the probe stay.
    assert!(screen.options.is_some());
}

#[test]
fn reload_login_options_is_refused_when_signed_in() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "options-signed-in");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    sign_in(&account, &rec);
    assert_eq!(
        reload_options(&account),
        Err(FfiError::InvalidArgument {
            reason: "already signed in".into()
        })
    );
}

#[test]
fn reload_login_options_is_cancelled_by_a_sign_in() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "options-cancelled");
    let gate = Gate::new();
    let calls = held_info(&mock, &gate);
    let a = account.clone();
    let waiting = spawn_polled(async move { a.reload_login_options().await });
    wait_until("the fetch", || calls.load(Ordering::SeqCst) == 1);
    assert_eq!(login(&account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
    assert_eq!(join_within(waiting), Err(FfiError::Cancelled));
    gate.open();
}

/// The first fetch of the options succeeds after a retry started (which
/// then fails): its options are shown, and the retry's failure is dropped.
#[test]
fn success_of_an_older_options_fetch_is_applied_while_none_are_held() {
    if proxied() {
        return;
    }
    let logs = logs();
    let mock = MockRc::start();
    let (rk, account, dirs) = account_on(&mock, "options-older");
    drop((rk, account));
    let (first_gate, second_gate) = (Gate::new(), Gate::new());
    let calls = Arc::new(AtomicUsize::new(0));
    let (c, g1, g2) = (calls.clone(), first_gate.clone(), second_gate.clone());
    mock.route_fn("GET", "/api/info", move |_| {
        if c.fetch_add(1, Ordering::SeqCst) == 0 {
            Reply::fixture(200, "info.json").held(&g1)
        } else {
            Reply::json(500, json!({"success": false})).held(&g2)
        }
    });
    let (_rk, account) = restart(&dirs);
    let sid = account.server_id();
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    wait_until("the first fetch", || calls.load(Ordering::SeqCst) == 1);
    account.reconnect();
    wait_until("the second fetch", || calls.load(Ordering::SeqCst) == 2);
    // A caller waiting for the options is answered by the older fetch.
    let a = account.clone();
    let waiting = spawn_polled(async move { a.reload_login_options().await });
    first_gate.open();
    let options = join_within(waiting);
    assert!(options.as_ref().is_ok_and(|o| o.form), "{options:?}");
    rec.wait_state("the options", |s| {
        s.login.as_ref().is_some_and(|l| l.options.is_some())
    });
    second_gate.open();
    wait_log(&logs, &sid, "dropping the login options of an older fetch");
    let screen = account.state().login.unwrap();
    assert!(screen.options.is_some());
    assert_eq!(screen.options_error, None);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}
