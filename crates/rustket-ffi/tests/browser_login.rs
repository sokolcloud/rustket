//! Browser logins (OAuth, SAML, CAS, "sign in with browser"), the
//! `rocketchat://` links they return with (`Rustket.handle_url`) and the
//! confirmation of a link's account, against the mock server of
//! `support/mock_rc.rs` (its login services come from `settings_oauth.json`).

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustket_ffi::{
    Account, AccountConfirmation, AccountNotice, AccountObserver, AccountPhase, AccountSnapshot,
    BrowserCompletion, BrowserLoginRequest, Connection, FfiError, LinkOutcome, LoginOptions,
    LoginOutcome, RoomListSnapshot, Rustket,
};
use serde_json::{Value, json};
use support::account::*;
use support::mock_rc::{Gate, MockRc, Reply, TOKEN, UID, fixture};
use support::{block_on_foreign, dirs, proxied};

/// States and notices of an account in the order the observer got them.
#[derive(Debug)]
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

    /// Waits for the first notice after event `from` that satisfies `f`;
    /// returns it and the last state delivered between them.
    fn notice_and_state_before(
        &self,
        from: usize,
        f: impl Fn(&AccountNotice) -> bool,
    ) -> (AccountNotice, Option<AccountSnapshot>) {
        let at = || {
            self.0.lock().unwrap()[from..]
                .iter()
                .position(|e| matches!(e, Event::Notice(n) if f(n)))
        };
        wait_until("the notice", || at().is_some());
        let at = from + at().unwrap();
        let events = self.0.lock().unwrap();
        let Event::Notice(notice) = &events[at] else {
            unreachable!()
        };
        let state = events[from..at].iter().rev().find_map(|e| match e {
            Event::State(s) => Some((**s).clone()),
            Event::Notice(_) => None,
        });
        (notice.clone(), state)
    }
}

/// Polls `fut` from a foreign thread; fails instead of hanging.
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

fn begin(account: &Arc<Account>, service: Option<&str>) -> Result<BrowserLoginRequest, FfiError> {
    let (a, service) = (account.clone(), service.map(str::to_owned));
    on_foreign(async move { a.begin_browser_login(service).await })
}

fn handle(rk: &Arc<Rustket>, url: &str) -> Result<LinkOutcome, FfiError> {
    let (rk, url) = (rk.clone(), url.to_owned());
    on_foreign(async move { rk.handle_url(url).await })
}

fn confirm(account: &Arc<Account>, id: u64, accept: bool) -> Result<LoginOutcome, FfiError> {
    let a = account.clone();
    on_foreign(async move { a.confirm_account(id, accept).await })
}

fn submit(account: &Arc<Account>, code: &str) -> Result<LoginOutcome, FfiError> {
    let (a, code) = (account.clone(), code.to_owned());
    on_foreign(async move { a.submit_two_factor_code(code).await })
}

fn resend(account: &Arc<Account>) -> Result<(), FfiError> {
    let a = account.clone();
    on_foreign(async move { a.resend_email_code().await })
}

fn suspend(rk: &Arc<Rustket>) -> Result<(), FfiError> {
    let rk = rk.clone();
    on_foreign(async move { rk.suspend().await })
}

fn remove_server(rk: &Arc<Rustket>, sid: String) -> Result<(), FfiError> {
    let rk = rk.clone();
    block_on_foreign(async move { rk.remove_server(sid).await })
}

fn token_link(mock: &MockRc, uid: &str, token: &str) -> String {
    format!(
        "rocketchat://auth?host={}&userId={uid}&token={token}",
        mock.url()
    )
}

fn saml_link(mock: &MockRc, token: &str) -> String {
    format!(
        "rocketchat://auth?host={}&type=saml&credentialToken={token}",
        mock.url()
    )
}

fn oauth_link(mock: &MockRc, token: &str, secret: &str) -> String {
    format!(
        "rocketchat://auth?host={}&type=oauth&credentialToken={token}&credentialSecret={secret}",
        mock.url()
    )
}

/// The credential token of a SAML login URL (`/_saml/authorize/<p>/<token>`).
fn saml_token(req: &BrowserLoginRequest) -> String {
    let url = url::Url::parse(&req.url).unwrap();
    url.path_segments().unwrap().next_back().unwrap().to_owned()
}

/// The credential token in the `state` of a legacy OAuth URL.
fn oauth_token(req: &BrowserLoginRequest) -> String {
    let url = url::Url::parse(&req.url).unwrap();
    let state = url
        .query_pairs()
        .find(|(k, _)| k == "state")
        .map(|(_, v)| v.into_owned())
        .unwrap();
    rocketchat::auth::decode_oauth_state(&state).unwrap()["credentialToken"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// The SAML or CAS credential token a login request body carries (with or
/// without a code).
fn body_token(body: &Value) -> Option<String> {
    let login = body.get("totp").map_or(body, |t| &t["login"]);
    login
        .get("credentialToken")
        .or_else(|| login["cas"].get("credentialToken"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Logins succeed only with credential token `accepted` (`None`: never);
/// every other login, the polls of SAML and CAS logins included, is
/// refused. With `two_factor`, the accepted token first gets an e-mail
/// challenge, then succeeds with a code.
fn logins_accept(mock: &MockRc, accepted: Option<&str>, two_factor: bool) {
    let accepted = accepted.map(str::to_owned);
    mock.route_fn("POST", "/api/v1/login", move |r| {
        let body = r.json();
        if accepted.is_some() && body_token(&body) == accepted {
            if two_factor && body.get("totp").is_none() {
                return email_challenge();
            }
            return Reply::fixture(200, "login_success.json");
        }
        Reply::fixture(401, "login_unauthorized.json")
    });
}

fn email_challenge() -> Reply {
    Reply::json(
        401,
        json!({"success": false, "error": "totp-required", "status": "error",
               "details": {"method": "email", "codeGenerated": true,
                           "availableMethods": ["email"]},
               "message": "TOTP Required"}),
    )
}

fn confirmation(outcome: Result<LinkOutcome, FfiError>) -> AccountConfirmation {
    match outcome {
        Ok(LinkOutcome::ConfirmAccount { confirmation }) => confirmation,
        other => panic!("no confirmation: {other:?}"),
    }
}

fn ended_notices(rec: &Recorder) -> usize {
    rec.seen
        .lock()
        .unwrap()
        .notices
        .iter()
        .filter(|n| **n == AccountNotice::BrowserLoginEnded)
        .count()
}

fn shown_browser(account: &Account) -> Option<BrowserCompletion> {
    account.state().login.and_then(|l| l.browser)
}

/// The confirmation the login screen shows.
fn shown_confirmation(account: &Account) -> Option<AccountConfirmation> {
    account.state().login.and_then(|l| l.confirmation)
}

fn logouts(mock: &MockRc) -> usize {
    mock.requests_to("POST", "/api/v1/logout").len()
}

#[test]
fn modern_oauth_token_link_needs_confirmation() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    mock.set_setting("Accounts_OAuth_Use_Modern_Flow", json!(true));
    let store = Arc::new(HostStore::default());
    let (rk, account, _dirs) = account_with_store(&mock, "bl-modern", &store);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    let req = begin(&account, Some("keycloak")).unwrap();
    assert_eq!(req.callback_scheme, "rocketchat");
    assert_eq!(req.completion, BrowserCompletion::DeepLink);
    assert_eq!(
        req.url,
        format!("{}/oauth/keycloak?loginClient=desktop", mock.url())
    );

    let c = confirmation(handle(&rk, &token_link(&mock, UID, TOKEN)));
    // The state shows the same record when the answer comes.
    assert_eq!(shown_confirmation(&account), Some(c.clone()));
    assert_eq!(c.server_id, account.server_id());
    assert_eq!(c.username.as_deref(), Some("alice"));
    assert_eq!(c.name.as_deref(), Some("Alice"));
    let avatar = c.avatar_url.clone().unwrap();
    assert!(
        avatar.starts_with(&mock.url()) && !avatar.contains(TOKEN),
        "{avatar}"
    );
    // Looked up with the link's credentials, not signed in.
    let me = mock.wait_request(|r| r.is("GET", "/api/v1/me"));
    assert_eq!(me.header("x-auth-token"), Some(TOKEN));
    assert_eq!(
        account.state().phase,
        AccountPhase::SignedOut { reason: None }
    );
    assert!(mock.requests_to("POST", "/api/v1/login").is_empty());

    assert_eq!(confirm(&account, c.id, true), Ok(LoginOutcome::SignedIn));
    let state = account.state();
    assert_eq!(state.phase, AccountPhase::SignedIn);
    assert_eq!(state.login, None);
    rec.wait_state("online", online);
    wait_until("the stored token", || {
        store.entries().get(&token_entry(&account.server_id())) == Some(&TOKEN.as_bytes().to_vec())
    });
    rec.wait("BrowserLoginEnded", |s| {
        s.notices
            .contains(&AccountNotice::BrowserLoginEnded)
            .then_some(())
    });
    // Answered once.
    assert_eq!(
        confirm(&account, c.id, true),
        Err(FfiError::NoLoginInProgress)
    );
    assert_eq!(logouts(&mock), 0, "the accepted token was revoked");
}

/// A custom OAuth service in `popup` style on the modern flow starts in the
/// server's web app, and the web app's Token link finishes it.
#[test]
fn modern_popup_oauth_starts_in_the_web_app() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    mock.set_setting("Accounts_OAuth_Use_Modern_Flow", json!(true));
    let mut services: Value = serde_json::from_str(&fixture("settings_oauth.json")).unwrap();
    let keycloak = services["services"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|s| s["service"] == "keycloak")
        .unwrap();
    keycloak["loginStyle"] = json!("popup");
    mock.route("GET", "/api/v1/settings.oauth", Reply::json(200, services));
    let (rk, account, _dirs) = account_on(&mock, "bl-popup");
    let req = begin(&account, Some("keycloak")).unwrap();
    assert_eq!(req.url, format!("{}/home?loginClient=desktop", mock.url()));
    assert_eq!(req.completion, BrowserCompletion::DeepLink);
    assert_eq!(shown_browser(&account), Some(BrowserCompletion::DeepLink));

    let c = confirmation(handle(&rk, &token_link(&mock, UID, TOKEN)));
    assert_eq!(confirm(&account, c.id, true), Ok(LoginOutcome::SignedIn));
    assert_eq!(account.state().phase, AccountPhase::SignedIn);
}

#[test]
fn confirmation_declined_keeps_the_account_signed_out() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let store = Arc::new(HostStore::default());
    let (rk, account, _dirs) = account_with_store(&mock, "bl-decline", &store);
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    let req = begin(&account, None).unwrap();
    assert_eq!(req.url, format!("{}/home?loginClient=desktop", mock.url()));
    assert_eq!(req.completion, BrowserCompletion::DeepLink);
    let link = token_link(&mock, UID, TOKEN);
    let c = confirmation(handle(&rk, &link));
    assert_eq!(shown_confirmation(&account), Some(c.clone()));

    assert_eq!(confirm(&account, c.id, false), Err(FfiError::Cancelled));
    let state = account.state();
    assert_eq!(state.phase, AccountPhase::SignedOut { reason: None });
    let screen = state.login.unwrap();
    assert_eq!(screen.browser, None);
    assert_eq!(screen.confirmation, None);
    rec.wait("BrowserLoginEnded", |s| {
        s.notices
            .contains(&AccountNotice::BrowserLoginEnded)
            .then_some(())
    });
    // The browser login is over: the link does nothing now.
    assert_eq!(handle(&rk, &link), Ok(LinkOutcome::Ignored));
    assert_eq!(
        confirm(&account, c.id, true),
        Err(FfiError::NoLoginInProgress)
    );
    assert!(!account.info().signed_in);
    assert!(
        !store
            .entries()
            .contains_key(&token_entry(&account.server_id()))
    );
    assert_eq!(mock.ddp_connections(), 0, "a session started");
    // A Token link's token is not ours to revoke.
    assert_eq!(logouts(&mock), 0);
}

#[test]
fn token_link_without_pending_login_is_ignored() {
    if proxied() {
        return;
    }
    // Before `start`: not initialised.
    let early = Rustket::with_memory_secrets(dirs("bl-early")).unwrap();
    let mock = MockRc::start();
    assert!(matches!(
        handle(&early, &token_link(&mock, UID, TOKEN)),
        Err(FfiError::NotInitialized { .. })
    ));

    let (rk, account, _dirs) = account_on(&mock, "bl-unsolicited");
    for link in [
        token_link(&mock, UID, TOKEN),
        oauth_link(&mock, "T", "S"),
        saml_link(&mock, "T"),
        format!("rocketchat://auth?host={}&error=denied", mock.url()),
        "https://example.com/".to_owned(),
        format!(
            "https://go.rocket.chat/auth?host={}&userId={UID}&token={TOKEN}",
            mock.url()
        ),
        "rocketchat://auth".to_owned(),
        String::new(),
    ] {
        assert_eq!(handle(&rk, &link), Ok(LinkOutcome::Ignored), "{link}");
    }
    // A pending legacy OAuth login takes no Token link.
    begin(&account, Some("github")).unwrap();
    assert_eq!(
        handle(&rk, &token_link(&mock, UID, TOKEN)),
        Ok(LinkOutcome::Ignored)
    );
    assert!(mock.requests_to("GET", "/api/v1/me").is_empty());
    assert!(mock.requests_to("POST", "/api/v1/login").is_empty());
    assert_eq!(
        account.state().phase,
        AccountPhase::SignedOut { reason: None }
    );

    // A pending login takes no link of another configured server, nor one
    // of its own server under another scheme or port.
    let other = MockRc::start();
    let _second = rk
        .add_server(support::account::probe(&rk, other.url()).unwrap())
        .unwrap();
    let port = mock.port();
    let next = if port == u16::MAX { port - 1 } else { port + 1 };
    let hosts = [
        other.url(),
        format!("http://127.0.0.1:{next}"),
        format!("https://127.0.0.1:{port}"),
    ];
    begin(&account, None).unwrap();
    for host in &hosts {
        let link = format!("rocketchat://auth?host={host}&userId={UID}&token={TOKEN}");
        assert_eq!(handle(&rk, &link), Ok(LinkOutcome::Ignored), "{link}");
    }
    let saml = saml_token(&begin(&account, Some("saml")).unwrap());
    for host in &hosts {
        for token in [saml.as_str(), "server-made"] {
            let link = format!("rocketchat://auth?host={host}&type=saml&credentialToken={token}");
            assert_eq!(handle(&rk, &link), Ok(LinkOutcome::Ignored), "{link}");
        }
    }
    assert_eq!(
        shown_browser(&account),
        Some(BrowserCompletion::DeepLinkOrPolling)
    );
    account.cancel_login();
    assert!(mock.requests_to("GET", "/api/v1/me").is_empty());
    assert!(other.requests_to("GET", "/api/v1/me").is_empty());
    assert!(other.requests_to("POST", "/api/v1/login").is_empty());
}

#[test]
fn second_token_link_cancels_login() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (rk, account, _dirs) = account_on(&mock, "bl-second");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    begin(&account, None).unwrap();
    let first = confirmation(handle(&rk, &token_link(&mock, UID, TOKEN)));
    // The same link again is a harmless repeat.
    assert_eq!(
        handle(&rk, &token_link(&mock, UID, TOKEN)),
        Ok(LinkOutcome::Ignored)
    );
    assert_eq!(shown_confirmation(&account), Some(first.clone()));
    assert_eq!(
        handle(&rk, &token_link(&mock, "someone", "other-token")),
        Ok(LinkOutcome::LoginCancelled {
            server_id: account.server_id()
        })
    );
    assert_eq!(shown_browser(&account), None);
    assert_eq!(shown_confirmation(&account), None);
    rec.wait("BrowserLoginEnded", |s| {
        s.notices
            .contains(&AccountNotice::BrowserLoginEnded)
            .then_some(())
    });
    assert_eq!(
        confirm(&account, first.id, true),
        Err(FfiError::NoLoginInProgress)
    );
    assert_eq!(
        account.state().phase,
        AccountPhase::SignedOut { reason: None }
    );
    assert_eq!(mock.requests_to("GET", "/api/v1/me").len(), 1);
}

#[test]
fn legacy_oauth_link_logs_in() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (rk, account, _dirs) = account_on(&mock, "bl-legacy");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    let req = begin(&account, Some("keycloak")).unwrap();
    assert_eq!(req.completion, BrowserCompletion::DeepLink);
    let token = oauth_token(&req);
    // Another login's token does nothing.
    assert_eq!(
        handle(&rk, &oauth_link(&mock, "not-ours", "S")),
        Ok(LinkOutcome::Ignored)
    );
    let link = oauth_link(&mock, &token, "the-secret");
    assert_eq!(
        handle(&rk, &link),
        Ok(LinkOutcome::Login {
            server_id: account.server_id(),
            outcome: LoginOutcome::SignedIn
        })
    );
    assert_eq!(account.state().phase, AccountPhase::SignedIn);
    let sent = mock.requests_to("POST", "/api/v1/login");
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].json(),
        json!({"oauth": {"credentialToken": token, "credentialSecret": "the-secret"}})
    );
    rec.wait_state("online", online);
    rec.wait("BrowserLoginEnded", |s| {
        s.notices
            .contains(&AccountNotice::BrowserLoginEnded)
            .then_some(())
    });
    // Used once.
    assert_eq!(handle(&rk, &link), Ok(LinkOutcome::Ignored));
}

#[test]
fn link_login_with_two_factor() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (rk, account, _dirs) = account_on(&mock, "bl-legacy-2fa");
    let req = begin(&account, Some("github")).unwrap();
    let token = oauth_token(&req);
    mock.push_login(email_challenge());
    let Ok(LinkOutcome::Login {
        outcome: LoginOutcome::TwoFactorRequired { prompt },
        ..
    }) = handle(&rk, &oauth_link(&mock, &token, "S"))
    else {
        panic!("no two-factor prompt");
    };
    // No user name was typed.
    assert_eq!(prompt.email_or_username, None);
    assert!(prompt.code_sent);
    let screen = account.state().login.unwrap();
    assert_eq!(screen.two_factor, Some(prompt));
    assert_eq!(screen.browser, None, "the browser login is over");
    assert_eq!(submit(&account, "123456"), Ok(LoginOutcome::SignedIn));
    let sent = mock.requests_to("POST", "/api/v1/login");
    assert_eq!(sent.len(), 2);
    assert_eq!(
        sent[1].json(),
        json!({"totp": {"login": {"oauth": {"credentialToken": token, "credentialSecret": "S"}},
                        "code": "123456"}})
    );
    assert_eq!(account.state().phase, AccountPhase::SignedIn);
}

#[test]
fn saml_poll_signs_in_and_notifies() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "bl-saml-poll");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    let req = begin(&account, Some("saml")).unwrap();
    assert_eq!(req.completion, BrowserCompletion::DeepLinkOrPolling);
    assert!(
        req.url
            .starts_with(&format!("{}/_saml/authorize/rustket-saml/", mock.url())),
        "{req:?}"
    );
    let token = saml_token(&req);
    // The first poll (after two seconds) succeeds.
    let notices = rec.wait("the poll's notices", |s| {
        let ended = s
            .notices
            .iter()
            .position(|n| *n == AccountNotice::BrowserLoginEnded)?;
        Some(s.notices[..=ended].to_vec())
    });
    assert_eq!(
        notices,
        [
            AccountNotice::LoginProgress {
                outcome: LoginOutcome::SignedIn
            },
            AccountNotice::BrowserLoginEnded
        ]
    );
    assert_eq!(account.state().phase, AccountPhase::SignedIn);
    let poll = mock.wait_request(|r| r.is("POST", "/api/v1/login"));
    assert_eq!(poll.json(), json!({"saml": true, "credentialToken": token}));
    rec.wait_state("online", online);
}

/// `offer_browser_continue` of every login service, by name.
fn continue_flags(options: Option<LoginOptions>) -> Vec<(String, bool)> {
    options
        .expect("login options")
        .services
        .into_iter()
        .map(|s| (s.name, s.offer_browser_continue))
        .collect()
}

/// The flags of `settings_oauth.json`'s services when only SAML is flagged.
fn only_saml_flagged() -> Vec<(String, bool)> {
    ["cas", "gitlab", "google", "github", "keycloak", "saml"]
        .into_iter()
        .map(|n| (n.to_owned(), n == "saml"))
        .collect()
}

fn none_flagged() -> Vec<(String, bool)> {
    only_saml_flagged()
        .into_iter()
        .map(|(n, _)| (n, false))
        .collect()
}

fn reload_options(account: &Arc<Account>) -> Result<LoginOptions, FfiError> {
    let a = account.clone();
    on_foreign(async move { a.reload_login_options().await })
}

/// A SAML service is flagged exactly when the server does not hand its login back by a
/// link (`Accounts_OAuth_Use_Modern_Flow` off before 9.0); the flag follows each fetch of
/// the login options, and a flagged or unflagged SAML login starts and polls as before.
#[test]
fn saml_browser_continue_follows_the_modern_flow() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    // No poll succeeds: the login stays pending.
    logins_accept(&mock, None, false);
    let (_rk, account, _dirs) = account_on(&mock, "bl-saml-flag");
    // 8.9 with the setting unset: from the probe on.
    let shown = || continue_flags(account.state().login.and_then(|l| l.options));
    assert_eq!(shown(), only_saml_flagged());
    let req = begin(&account, Some("saml")).unwrap();
    assert_eq!(req.completion, BrowserCompletion::DeepLinkOrPolling);
    account.cancel_login();
    wait_until("the browser login ends", || {
        shown_browser(&account).is_none()
    });

    mock.set_setting("Accounts_OAuth_Use_Modern_Flow", json!(false));
    assert_eq!(
        continue_flags(reload_options(&account).ok()),
        only_saml_flagged()
    );

    mock.set_setting("Accounts_OAuth_Use_Modern_Flow", json!(true));
    assert_eq!(
        continue_flags(reload_options(&account).ok()),
        none_flagged()
    );
    assert_eq!(shown(), none_flagged());
    // With the modern flow SAML still polls.
    let token = saml_token(&begin(&account, Some("saml")).unwrap());
    assert_eq!(
        shown_browser(&account),
        Some(BrowserCompletion::DeepLinkOrPolling)
    );
    mock.wait_request(|r| {
        r.is("POST", "/api/v1/login") && r.json() == json!({"saml": true, "credentialToken": token})
    });
    account.cancel_login();
    wait_until("the browser login ends", || {
        shown_browser(&account).is_none()
    });

    // Switched off again: flagged again.
    mock.set_setting("Accounts_OAuth_Use_Modern_Flow", json!(false));
    assert_eq!(
        continue_flags(reload_options(&account).ok()),
        only_saml_flagged()
    );

    // 9.0 has the modern flow whatever the setting says.
    let mut info: Value = serde_json::from_str(&fixture("info.json")).unwrap();
    info["version"] = json!("9.0.0");
    mock.route("GET", "/api/info", Reply::json(200, info));
    assert_eq!(
        continue_flags(reload_options(&account).ok()),
        none_flagged()
    );
    assert_eq!(shown(), none_flagged());
}

/// The login options fetched after a sign-out show the server's setting at that time.
#[test]
fn offer_browser_continue_after_a_sign_out_follows_the_server() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (_rk, account, _dirs) = account_on(&mock, "bl-saml-flag-out");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    assert_eq!(
        continue_flags(account.state().login.and_then(|l| l.options)),
        only_saml_flagged()
    );
    sign_in(&account, &rec);
    mock.set_setting("Accounts_OAuth_Use_Modern_Flow", json!(true));
    let a = account.clone();
    block_on_foreign(async move { a.logout(false).await }).unwrap();
    rec.wait_state("the login options after the sign-out", |s| {
        s.login
            .as_ref()
            .and_then(|l| l.options.clone())
            .is_some_and(|o| continue_flags(Some(o)) == none_flagged())
    });
}

#[test]
fn saml_token_link_needs_confirmation() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    logins_accept(&mock, Some("server-made"), false);
    let (rk, account, _dirs) = account_on(&mock, "bl-saml-link");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    begin(&account, Some("saml")).unwrap();
    let c = confirmation(handle(&rk, &saml_link(&mock, "server-made")));
    assert_eq!(c.username.as_deref(), Some("alice"));
    assert_eq!(
        account.state().phase,
        AccountPhase::SignedOut { reason: None }
    );
    assert_eq!(shown_confirmation(&account), Some(c.clone()));
    // The same link again is a repeat.
    assert_eq!(
        handle(&rk, &saml_link(&mock, "server-made")),
        Ok(LinkOutcome::Ignored)
    );
    assert_eq!(confirm(&account, c.id, true), Ok(LoginOutcome::SignedIn));
    assert_eq!(account.state().phase, AccountPhase::SignedIn);
    // The login made for the confirmation is the one in use: no revoke,
    // not even a late one (the session's requests come after it would).
    rec.wait_state("online", online);
    rec.wait("BrowserLoginEnded", |s| {
        s.notices
            .contains(&AccountNotice::BrowserLoginEnded)
            .then_some(())
    });
    assert_eq!(logouts(&mock), 0);
}

#[test]
fn saml_token_link_with_two_factor_needs_confirmation() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    logins_accept(&mock, Some("server-made"), true);
    let (rk, account, _dirs) = account_on(&mock, "bl-saml-2fa");
    begin(&account, Some("saml")).unwrap();
    let Ok(LinkOutcome::Login {
        outcome: LoginOutcome::TwoFactorRequired { prompt },
        ..
    }) = handle(&rk, &saml_link(&mock, "server-made"))
    else {
        panic!("no two-factor prompt");
    };
    let screen = account.state().login.unwrap();
    assert_eq!(screen.two_factor, Some(prompt));
    assert_eq!(screen.browser, Some(BrowserCompletion::DeepLinkOrPolling));
    // The code's answer is a confirmation, not a sign-in.
    let Ok(LoginOutcome::ConfirmAccount { confirmation: c }) = submit(&account, "435-478") else {
        panic!("no confirmation");
    };
    let state = account.state();
    assert_eq!(state.phase, AccountPhase::SignedOut { reason: None });
    let screen = state.login.unwrap();
    assert_eq!(screen.two_factor, None);
    // Shown when the code's answer comes.
    assert_eq!(screen.confirmation, Some(c.clone()));
    let with_code = mock
        .requests_to("POST", "/api/v1/login")
        .into_iter()
        .map(|r| r.json())
        .find(|b| b.get("totp").is_some())
        .unwrap();
    assert_eq!(
        with_code,
        json!({"totp": {"login": {"saml": true, "credentialToken": "server-made"},
                        "code": "435478"}})
    );
    assert_eq!(confirm(&account, c.id, true), Ok(LoginOutcome::SignedIn));
    assert_eq!(account.state().phase, AccountPhase::SignedIn);
}

#[test]
fn auth_error_link_is_reported_and_keeps_the_pending_login() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (rk, account, _dirs) = account_on(&mock, "bl-error");
    begin(&account, None).unwrap();
    let link = format!(
        "rocketchat://auth?host={}&error=access%E2%80%AE%0Adenied",
        mock.url()
    );
    let Ok(LinkOutcome::AuthError { server_id, reason }) = handle(&rk, &link) else {
        panic!("no auth error");
    };
    assert_eq!(server_id, account.server_id());
    assert!(reason.starts_with("access"), "{reason}");
    assert!(reason.contains("denied"), "{reason}");
    assert!(
        !reason.chars().any(|c| c.is_control() || c == '\u{202E}'),
        "{reason:?}"
    );
    assert_eq!(shown_browser(&account), Some(BrowserCompletion::DeepLink));
    // The browser login still takes its link.
    confirmation(handle(&rk, &token_link(&mock, UID, TOKEN)));
}

#[test]
fn room_link_for_known_server() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (rk, account, _dirs) = account_on(&mock, "bl-room");
    let link = format!(
        "rocketchat://room?host={}&rid=R1&path=channel/general",
        mock.url()
    );
    assert_eq!(
        handle(&rk, &link),
        Ok(LinkOutcome::OpenRoom {
            server_id: account.server_id(),
            rid: Some("R1".into()),
            path: Some("channel/general".into()),
            message_id: None,
        })
    );
    // A path that names a message (`?msg=`, encoded in the link) gives it;
    // an id longer than 64 bytes is none.
    for (msg, expected) in [("abc", Some("abc".to_owned())), (&*"m".repeat(65), None)] {
        let link = format!(
            "rocketchat://room?host={}&rid=R1&path=channel%2Fgeneral%3Fmsg%3D{msg}",
            mock.url()
        );
        assert_eq!(
            handle(&rk, &link),
            Ok(LinkOutcome::OpenRoom {
                server_id: account.server_id(),
                rid: Some("R1".into()),
                path: Some(format!("channel/general?msg={msg}")),
                message_id: expected,
            })
        );
    }
}

#[test]
fn invite_link_is_unsupported() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (rk, _account, _dirs) = account_on(&mock, "bl-invite");
    let link = format!("rocketchat://invite?host={}&path=invite/ABC", mock.url());
    assert_eq!(handle(&rk, &link), Ok(LinkOutcome::Unsupported));
}

#[test]
fn unknown_server_link_offers_to_add_it() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (rk, _account, _dirs) = account_on(&mock, "bl-offer");
    assert_eq!(
        handle(
            &rk,
            "rocketchat://room?host=https://chat.example.com&rid=R1&path=channel/general"
        ),
        Ok(LinkOutcome::OfferAddServer {
            url: "https://chat.example.com".into()
        })
    );
}

#[test]
fn other_origin_is_reported() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (rk, account, _dirs) = account_on(&mock, "bl-origin");
    let port = mock.port();
    let other = if port == u16::MAX { port - 1 } else { port + 1 };
    for host in [
        format!("http://127.0.0.1:{other}"),
        format!("https://127.0.0.1:{port}"),
    ] {
        assert_eq!(
            handle(&rk, &format!("rocketchat://room?host={host}&rid=R1")),
            Ok(LinkOutcome::OtherOrigin {
                server_id: account.server_id(),
                url: host.clone(),
            }),
            "{host}"
        );
    }
}

/// The host shows the address of these two answers whole: a longer one is ignored.
#[test]
fn an_address_of_a_link_is_shown_only_up_to_a_limit() {
    if proxied() {
        return;
    }
    const LIMIT: usize = 8 * 1024;
    let mock = MockRc::start();
    let (rk, account, _dirs) = account_on(&mock, "bl-long");
    let port = mock.port();
    let other = if port == u16::MAX { port - 1 } else { port + 1 };
    let of_len = |origin: &str, len: usize| {
        let path = "a".repeat(len - origin.len() - 1);
        format!("{origin}/{path}")
    };
    let link = |host: &str| handle(&rk, &format!("rocketchat://room?host={host}&rid=R1"));

    let unknown = "https://chat.example.com";
    let fits = of_len(unknown, LIMIT);
    assert_eq!(
        link(&fits),
        Ok(LinkOutcome::OfferAddServer { url: fits.clone() })
    );
    assert_eq!(link(&of_len(unknown, LIMIT + 1)), Ok(LinkOutcome::Ignored));

    let elsewhere = format!("http://127.0.0.1:{other}");
    let fits = of_len(&elsewhere, LIMIT);
    assert_eq!(
        link(&fits),
        Ok(LinkOutcome::OtherOrigin {
            server_id: account.server_id(),
            url: fits.clone(),
        })
    );
    assert_eq!(
        link(&of_len(&elsewhere, LIMIT + 1)),
        Ok(LinkOutcome::Ignored)
    );
}

#[test]
fn begin_browser_login_replaces_the_previous_one_and_ends_a_password_login() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (rk, account, _dirs) = account_on(&mock, "bl-replace");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    let gate = Gate::new();
    mock.push_login(Reply::fixture(200, "login_success.json").held(&gate));
    let a = account.clone();
    let password = std::thread::spawn(move || login(&a, "alice", "pw"));
    mock.wait_request(|r| r.is("POST", "/api/v1/login"));
    wait_until("busy", || account.state().login.is_some_and(|l| l.busy));

    logins_accept(&mock, None, false);
    let saml = begin(&account, Some("saml")).unwrap();
    assert_eq!(join_within(password), Err(FfiError::Cancelled));
    let screen = account.state().login.unwrap();
    assert!(!screen.busy);
    assert_eq!(screen.browser, Some(BrowserCompletion::DeepLinkOrPolling));
    // The password login's late success is signed out again.
    gate.open();
    mock.wait_request(|r| r.is("POST", "/api/v1/logout"));

    let browser = begin(&account, None).unwrap();
    assert_eq!(browser.completion, BrowserCompletion::DeepLink);
    assert_eq!(shown_browser(&account), Some(BrowserCompletion::DeepLink));
    // The replaced SAML login takes no link.
    assert_eq!(
        handle(&rk, &saml_link(&mock, &saml_token(&saml))),
        Ok(LinkOutcome::Ignored)
    );
    // Replacing raised no `BrowserLoginEnded`: the only one is the cancel's.
    account.cancel_login();
    rec.wait("BrowserLoginEnded", |s| {
        s.notices
            .contains(&AccountNotice::BrowserLoginEnded)
            .then_some(())
    });
    assert_eq!(ended_notices(&rec), 1);
    assert_eq!(
        account.state().phase,
        AccountPhase::SignedOut { reason: None }
    );
}

#[test]
fn begin_browser_login_refuses_unknown_services_and_signed_in_accounts() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    logins_accept(&mock, None, false);
    let (rk, account, dirs) = account_on(&mock, "bl-refuse");
    let unknown = begin(&account, Some("nope"));
    assert!(
        matches!(&unknown, Err(FfiError::InvalidArgument { .. })),
        "{unknown:?}"
    );
    let cas = begin(&account, Some("cas")).unwrap();
    assert_eq!(cas.completion, BrowserCompletion::Polling);
    assert!(
        cas.url
            .starts_with("https://cas.example.com/cas/login?service="),
        "{cas:?}"
    );
    account.cancel_login();
    wait_until("the CAS login ends", || shown_browser(&account).is_none());

    // Without the login options a named service cannot start; "sign in
    // with browser" needs none.
    drop((rk, account));
    let gate = Gate::new();
    mock.route(
        "GET",
        "/api/info",
        Reply::fixture(200, "info.json").held(&gate),
    );
    let (rk, account) = restart(&dirs);
    assert_eq!(begin(&account, Some("saml")), Err(FfiError::NotConnected));
    assert_eq!(
        begin(&account, None).map(|r| r.completion),
        Ok(BrowserCompletion::DeepLink)
    );
    gate.open();
    account.cancel_login();
    wait_until("the login options", || {
        account.state().login.is_some_and(|l| l.options.is_some())
    });

    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    mock.route_fn("POST", "/api/v1/login", |_| {
        Reply::fixture(200, "login_success.json")
    });
    sign_in(&account, &rec);
    for service in [None, Some("saml")] {
        let r = begin(&account, service);
        assert!(matches!(&r, Err(FfiError::InvalidArgument { .. })), "{r:?}");
    }
    drop(rk);
}

#[test]
fn cancel_login_ends_the_browser_login_and_its_confirmation() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    logins_accept(&mock, Some("server-made"), false);
    let (rk, account, _dirs) = account_on(&mock, "bl-cancel");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    begin(&account, Some("saml")).unwrap();
    let c = confirmation(handle(&rk, &saml_link(&mock, "server-made")));
    assert_eq!(logouts(&mock), 0);
    assert_eq!(shown_confirmation(&account), Some(c.clone()));
    account.cancel_login();
    rec.wait("BrowserLoginEnded", |s| {
        s.notices
            .contains(&AccountNotice::BrowserLoginEnded)
            .then_some(())
    });
    assert_eq!(shown_browser(&account), None);
    assert_eq!(shown_confirmation(&account), None);
    // The login obtained for the confirmation is signed out again.
    let logout = mock.wait_request(|r| r.is("POST", "/api/v1/logout"));
    assert_eq!(logout.header("x-auth-token"), Some(TOKEN));
    assert_eq!(
        confirm(&account, c.id, true),
        Err(FfiError::NoLoginInProgress)
    );
    assert_eq!(
        account.state().phase,
        AccountPhase::SignedOut { reason: None }
    );
}

#[test]
fn remove_server_drops_its_pending_logins() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    logins_accept(&mock, Some("server-made"), false);
    let (rk, account, _dirs) = account_on(&mock, "bl-remove");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    let req = begin(&account, Some("saml")).unwrap();
    let c = confirmation(handle(&rk, &saml_link(&mock, "server-made")));
    assert_eq!(shown_confirmation(&account), Some(c));
    remove_server(&rk, account.server_id()).unwrap();
    assert_eq!(shown_confirmation(&account), None);
    // The confirmation's login is revoked, the browser login ended.
    let logout = mock.wait_request(|r| r.is("POST", "/api/v1/logout"));
    assert_eq!(logout.header("x-auth-token"), Some(TOKEN));
    rec.wait("BrowserLoginEnded", |s| {
        s.notices
            .contains(&AccountNotice::BrowserLoginEnded)
            .then_some(())
    });
    // Its links lead nowhere now.
    for link in [
        saml_link(&mock, &saml_token(&req)),
        token_link(&mock, UID, TOKEN),
    ] {
        assert_eq!(handle(&rk, &link), Ok(LinkOutcome::Ignored));
    }
}

#[test]
fn login_screen_shows_the_browser_login_while_it_is_pending() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    logins_accept(&mock, None, false);
    let (_rk, account, _dirs) = account_on(&mock, "bl-screen");
    assert_eq!(shown_browser(&account), None);
    for (service, completion) in [
        (None, BrowserCompletion::DeepLink),
        (Some("google"), BrowserCompletion::DeepLink),
        (Some("saml"), BrowserCompletion::DeepLinkOrPolling),
        (Some("cas"), BrowserCompletion::Polling),
    ] {
        assert_eq!(begin(&account, service).unwrap().completion, completion);
        // Published before the answer.
        assert_eq!(shown_browser(&account), Some(completion), "{service:?}");
    }
    account.cancel_login();
    wait_until("the browser login ends", || {
        shown_browser(&account).is_none()
    });
    assert_eq!(
        account.state().phase,
        AccountPhase::SignedOut { reason: None }
    );
}

#[test]
fn no_link_or_token_in_snapshots_errors_or_logs() {
    if proxied() {
        return;
    }
    const LINK_TOKEN: &str = "LinkTok-5c1e0a7f";
    const OAUTH_SECRET: &str = "OauthSecret-93b2d4";
    const SAML_TOKEN: &str = "SamlTok-7d41aa02";
    let logs = logs();
    let mock = MockRc::start();
    logins_accept(&mock, Some(SAML_TOKEN), false);
    let (rk, account, dirs) = account_on(&mock, "bl-secrets");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    let mut outputs = Vec::new();
    let mut secrets: Vec<String> = vec![
        TOKEN.into(),
        LINK_TOKEN.into(),
        OAUTH_SECRET.into(),
        SAML_TOKEN.into(),
    ];
    let mut links = Vec::new();

    // A Token link the server refuses.
    let req = begin(&account, None).unwrap();
    outputs.push(format!("{req:?}"));
    let link = token_link(&mock, UID, LINK_TOKEN);
    let refused = handle(&rk, &link);
    assert!(
        matches!(&refused, Err(FfiError::Unauthorized { .. })),
        "{refused:?}"
    );
    outputs.push(format!("{refused:?}"));
    links.push(link);
    // A legacy OAuth link.
    let req = begin(&account, Some("keycloak")).unwrap();
    outputs.push(format!("{req:?}"));
    secrets.push(oauth_token(&req));
    secrets.push(req.url.clone());
    logins_accept(&mock, None, false);
    let link = oauth_link(&mock, &oauth_token(&req), OAUTH_SECRET);
    let failed = handle(&rk, &link);
    assert!(
        matches!(&failed, Err(FfiError::Unauthorized { .. })),
        "{failed:?}"
    );
    outputs.push(format!("{failed:?}"));
    links.push(link);
    // A SAML link with a server token, confirmed; its error and room links.
    logins_accept(&mock, Some(SAML_TOKEN), false);
    let req = begin(&account, Some("saml")).unwrap();
    outputs.push(format!("{req:?}"));
    secrets.push(saml_token(&req));
    secrets.push(req.url.clone());
    for link in [
        format!("rocketchat://auth?host={}&error=denied", mock.url()),
        saml_link(&mock, SAML_TOKEN),
        format!(
            "rocketchat://room?host={}&rid=R1&path=channel/general",
            mock.url()
        ),
        format!("rocketchat://invite?host={}&path=invite/ABC", mock.url()),
    ] {
        let outcome = handle(&rk, &link);
        outputs.push(format!("{outcome:?}"));
        if let Ok(LinkOutcome::ConfirmAccount { confirmation }) = &outcome {
            outputs.push(format!("{confirmation:?}"));
            // The state that shows the confirmation.
            let state = account.state();
            assert!(
                state
                    .login
                    .as_ref()
                    .is_some_and(|l| l.confirmation.is_some()),
                "{state:?}"
            );
            outputs.push(format!("{state:?}"));
            let accepted = confirm(&account, confirmation.id, true);
            outputs.push(format!("{accepted:?}"));
        }
        links.push(link);
    }
    rec.wait_state("online", online);
    let config =
        std::fs::read_to_string(std::path::Path::new(&dirs.config_dir).join("config.toml"))
            .unwrap_or_default();
    outputs.push(config);
    outputs.push(format!("{:?}", account.state()));
    let seen = rec.seen.lock().unwrap();
    outputs.extend(seen.states.iter().map(|s| format!("{s:?}")));
    outputs.extend(seen.notices.iter().map(|s| format!("{s:?}")));
    drop(seen);
    let logged = logs.flushed();
    assert!(!logged.is_empty(), "nothing was logged");
    outputs.extend(logged);
    secrets.extend(links);
    for out in &outputs {
        for secret in &secrets {
            assert!(!out.contains(secret.as_str()), "{secret} in {out}");
        }
    }
}

/// A legacy SAML return that comes while a poll request of the same login
/// is at the server sends no login of its own: the poll's result answers
/// it. A second identical request would lose the sign-in when the server
/// answered it first (it drops the credential after the poll's login, and
/// refuses at once); here every later login is refused at once. One login,
/// used, nothing revoked.
#[test]
fn saml_return_link_racing_the_poll_signs_in_once() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let poll_gate = Gate::new();
    let logins = Arc::new(AtomicUsize::new(0));
    let (p, n) = (poll_gate.clone(), logins.clone());
    mock.route_fn("POST", "/api/v1/login", move |_| {
        match n.fetch_add(1, Ordering::SeqCst) {
            0 => Reply::fixture(200, "login_success.json").held(&p),
            _ => Reply::fixture(401, "login_unauthorized.json"),
        }
    });
    let (rk, account, _dirs) = account_on(&mock, "bl-saml-race");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    let token = saml_token(&begin(&account, Some("saml")).unwrap());
    // The first poll (after two seconds) is at the server.
    mock.wait_request(|r| r.is("POST", "/api/v1/login"));
    let (r, link) = (rk.clone(), saml_link(&mock, &token));
    let linked = std::thread::spawn(move || handle(&r, &link));
    // The actor took the link: the login screen shows it in flight.
    wait_until("the link's wait", || {
        account.state().login.is_some_and(|l| l.busy)
    });
    poll_gate.open();
    assert_eq!(
        join_within(linked),
        Ok(LinkOutcome::Login {
            server_id: account.server_id(),
            outcome: LoginOutcome::SignedIn
        })
    );
    assert_eq!(account.state().phase, AccountPhase::SignedIn);
    rec.wait_state("online", online);
    let sent = mock.requests_to("POST", "/api/v1/login");
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].json(),
        json!({"saml": true, "credentialToken": token})
    );
    assert_eq!(logins.load(Ordering::SeqCst), 1);
    assert_eq!(logouts(&mock), 0, "the login in use was revoked");
    assert_eq!(ended_notices(&rec), 1);
}

/// A SAML link whose login fails leaves the poll of the user's own login
/// running: a link someone else made does not stall it.
#[test]
fn failed_saml_link_keeps_the_poll() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    logins_accept(&mock, None, false);
    let (rk, account, _dirs) = account_on(&mock, "bl-saml-keep-poll");
    let token = saml_token(&begin(&account, Some("saml")).unwrap());
    let refused = handle(&rk, &saml_link(&mock, "made-by-someone"));
    assert!(
        matches!(&refused, Err(FfiError::Unauthorized { .. })),
        "{refused:?}"
    );
    // A poll with the user's own token comes after the link failed, however
    // long that took.
    let before = mock.requests_to("POST", "/api/v1/login").len();
    wait_until("a poll after the link", || {
        mock.requests_to("POST", "/api/v1/login")[before..]
            .iter()
            .any(|r| body_token(&r.json()).as_deref() == Some(token.as_str()))
    });
    assert_eq!(
        shown_browser(&account),
        Some(BrowserCompletion::DeepLinkOrPolling)
    );
    account.cancel_login();
}

/// The poll gets a two-factor challenge: a round that repeats the poll's
/// request, notified as `LoginProgress` and then `BrowserLoginEnded`.
#[test]
fn saml_poll_with_two_factor() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    logins_accept(&mock, None, false);
    let (_rk, account, _dirs) = account_on(&mock, "bl-saml-poll-2fa");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    let token = saml_token(&begin(&account, Some("saml")).unwrap());
    // Set before the first poll, two seconds after the start.
    logins_accept(&mock, Some(&token), true);
    let notices = rec.wait("the poll's notices", |s| {
        let ended = s
            .notices
            .iter()
            .position(|n| *n == AccountNotice::BrowserLoginEnded)?;
        Some(s.notices[..=ended].to_vec())
    });
    let [
        AccountNotice::LoginProgress {
            outcome: LoginOutcome::TwoFactorRequired { prompt },
        },
        AccountNotice::BrowserLoginEnded,
    ] = &notices[..]
    else {
        panic!("{notices:?}");
    };
    let screen = account.state().login.unwrap();
    assert_eq!(screen.two_factor.as_ref(), Some(prompt));
    assert_eq!(screen.browser, None);
    // The challenge names no address to send a new code to.
    assert_eq!(prompt.email_or_username, None);
    assert!(matches!(
        resend(&account),
        Err(FfiError::InvalidArgument { .. })
    ));
    assert_eq!(submit(&account, "123456"), Ok(LoginOutcome::SignedIn));
    let with_code = mock
        .requests_to("POST", "/api/v1/login")
        .into_iter()
        .map(|r| r.json())
        .find(|b| b.get("totp").is_some())
        .unwrap();
    assert_eq!(
        with_code,
        json!({"totp": {"login": {"saml": true, "credentialToken": token},
                        "code": "123456"}})
    );
    assert_eq!(account.state().phase, AccountPhase::SignedIn);
}

/// A password login during the two-factor prompt of a SAML link ends that
/// browser login: the link was used, nothing else can finish it.
#[test]
fn password_login_during_a_saml_link_prompt_ends_the_browser_login() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    logins_accept(&mock, Some("server-made"), true);
    let (rk, account, _dirs) = account_on(&mock, "bl-saml-password");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    begin(&account, Some("saml")).unwrap();
    let link = saml_link(&mock, "server-made");
    assert!(matches!(
        handle(&rk, &link),
        Ok(LinkOutcome::Login {
            outcome: LoginOutcome::TwoFactorRequired { .. },
            ..
        })
    ));
    assert!(matches!(
        login(&account, "alice", "wrong"),
        Err(FfiError::Unauthorized { .. })
    ));
    let screen = account.state().login.unwrap();
    assert_eq!(screen.browser, None);
    assert_eq!(screen.two_factor, None);
    rec.wait("BrowserLoginEnded", |s| {
        s.notices
            .contains(&AccountNotice::BrowserLoginEnded)
            .then_some(())
    });
    assert_eq!(handle(&rk, &link), Ok(LinkOutcome::Ignored));
    assert_eq!(ended_notices(&rec), 1);
}

/// A password sign-in while a SAML confirmation is pending ends the browser
/// login after the signed-in state, and signs the confirmation's login out
/// on the server.
#[test]
fn sign_in_by_password_ends_the_pending_browser_login() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    mock.route_fn("POST", "/api/v1/login", |r| {
        let body = r.json();
        if body.get("password").is_some() || body_token(&body).as_deref() == Some("server-made") {
            return Reply::fixture(200, "login_success.json");
        }
        Reply::fixture(401, "login_unauthorized.json")
    });
    let (rk, account, _dirs) = account_on(&mock, "bl-password-ends");
    let timeline = Arc::new(Timeline::default());
    account.set_observer(Some(timeline.clone()));
    begin(&account, Some("saml")).unwrap();
    let c = confirmation(handle(&rk, &saml_link(&mock, "server-made")));
    assert_eq!(shown_confirmation(&account), Some(c.clone()));
    assert_eq!(login(&account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
    let logout = mock.wait_request(|r| r.is("POST", "/api/v1/logout"));
    assert_eq!(logout.header("x-auth-token"), Some(TOKEN));
    wait_until("BrowserLoginEnded", || {
        timeline
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, Event::Notice(AccountNotice::BrowserLoginEnded)))
    });
    let events = timeline.0.lock().unwrap();
    let signed_in = events
        .iter()
        .position(|e| matches!(e, Event::State(s) if s.phase == AccountPhase::SignedIn))
        .unwrap();
    let ended = events
        .iter()
        .position(|e| matches!(e, Event::Notice(AccountNotice::BrowserLoginEnded)))
        .unwrap();
    assert!(signed_in < ended, "{events:?}");
    drop(events);
    assert_eq!(
        confirm(&account, c.id, true),
        Err(FfiError::NoLoginInProgress)
    );
    assert_eq!(account.state().phase, AccountPhase::SignedIn);
}

/// The actor ends (the `Rustket` is dropped) with a SAML confirmation
/// pending: the login obtained for it is signed out on the server. That the
/// closing app gets no `BrowserLoginEnded` cannot be seen from here (the
/// notices go with the `Rustket`); the unit test
/// `actor_panic_ends_the_browser_login_after_the_failed_state` guards the
/// silent end.
#[test]
fn actor_end_revokes_a_pending_saml_confirmation() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    logins_accept(&mock, Some("server-made"), false);
    let (rk, account, _dirs) = account_on(&mock, "bl-actor-end");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    begin(&account, Some("saml")).unwrap();
    confirmation(handle(&rk, &saml_link(&mock, "server-made")));
    assert_eq!(logouts(&mock), 0);
    drop(rk);
    let logout = mock.wait_request(|r| r.is("POST", "/api/v1/logout"));
    assert_eq!(logout.header("x-auth-token"), Some(TOKEN));
}

/// A SAML link whose login names another user than its `userId`: the
/// account is looked up (`me`) with the login's credentials. The right user
/// there becomes the confirmation; another one again is refused, and the
/// login is signed out.
#[test]
fn saml_link_login_naming_another_user_is_looked_up() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let mut success: Value =
        serde_json::from_str(&support::mock_rc::fixture("login_success.json")).unwrap();
    success["data"]["me"]["_id"] = json!("someone-else");
    success["data"]["me"]["username"] = json!("mallory");
    mock.route_fn("POST", "/api/v1/login", move |r| {
        if body_token(&r.json()).as_deref() == Some("server-made") {
            return Reply::json(200, success.clone());
        }
        Reply::fixture(401, "login_unauthorized.json")
    });
    let (rk, account, _dirs) = account_on(&mock, "bl-saml-other-user");
    begin(&account, Some("saml")).unwrap();
    let c = confirmation(handle(&rk, &saml_link(&mock, "server-made")));
    // Not the login's `me`: the lookup's.
    assert_eq!(c.username.as_deref(), Some("alice"));
    let me = mock.wait_request(|r| r.is("GET", "/api/v1/me"));
    assert_eq!(me.header("x-auth-token"), Some(TOKEN));
    assert_eq!(confirm(&account, c.id, false), Err(FfiError::Cancelled));
    mock.wait_request(|r| r.is("POST", "/api/v1/logout"));

    mock.route(
        "GET",
        "/api/v1/me",
        Reply::json(
            200,
            json!({"_id": "someone-else", "username": "mallory", "success": true}),
        ),
    );
    begin(&account, Some("saml")).unwrap();
    let refused = handle(&rk, &saml_link(&mock, "server-made"));
    assert!(
        matches!(&refused, Err(FfiError::Unauthorized { .. })),
        "{refused:?}"
    );
    wait_until("the login signed out", || logouts(&mock) == 2);
    assert_eq!(
        account.state().phase,
        AccountPhase::SignedOut { reason: None }
    );
}

fn suspended(s: &AccountSnapshot) -> bool {
    s.phase == AccountPhase::Suspended && s.connection == Connection::Offline
}

/// A SAML login pending while the app is suspended: its poll stops (no login
/// request while suspended) and the login stays; the resume starts the poll
/// again, and its success signs in.
#[test]
fn saml_poll_pauses_while_suspended_and_signs_in_after_resume() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    // The first poll (after two seconds) is refused once the suspension
    // took effect: until then no second poll can be on its way.
    let gate = Gate::new();
    let first = Reply::fixture(401, "login_unauthorized.json").held(&gate);
    let polled = AtomicUsize::new(0);
    mock.route_fn("POST", "/api/v1/login", move |_| {
        if polled.fetch_add(1, Ordering::SeqCst) == 0 {
            first.clone()
        } else {
            Reply::fixture(401, "login_unauthorized.json")
        }
    });
    let (rk, account, _dirs) = account_on(&mock, "bl-saml-suspend");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    let token = saml_token(&begin(&account, Some("saml")).unwrap());
    mock.wait_request(|r| r.is("POST", "/api/v1/login"));
    assert_eq!(suspend(&rk), Ok(()));
    // A barrier: the actor took the suspension before it answers this
    // (`suspend` may return at its deadline before that).
    let a = account.clone();
    assert_eq!(
        on_foreign(async move { a.resend_email_code().await }),
        Err(FfiError::NoLoginInProgress)
    );
    gate.open();
    let polls = mock.requests_to("POST", "/api/v1/login").len();
    assert_eq!(polls, 1);
    // Longer than the poll's next delay (3 s). A smoke check: correct code
    // passes whatever the machine's speed; the unit test
    // `suspension_pauses_the_poll_and_resume_restarts_it` is the guard.
    let quiet = Instant::now() + Duration::from_millis(3_500);
    while Instant::now() < quiet {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(
        mock.requests_to("POST", "/api/v1/login").len(),
        polls,
        "polled while suspended"
    );
    assert_eq!(
        shown_browser(&account),
        Some(BrowserCompletion::DeepLinkOrPolling)
    );
    logins_accept(&mock, Some(&token), false);
    rk.resume();
    let notices = rec.wait("the poll's notices", |s| {
        let ended = s
            .notices
            .iter()
            .position(|n| *n == AccountNotice::BrowserLoginEnded)?;
        Some(s.notices[..=ended].to_vec())
    });
    assert_eq!(
        notices,
        [
            AccountNotice::LoginProgress {
                outcome: LoginOutcome::SignedIn
            },
            AccountNotice::BrowserLoginEnded
        ]
    );
    let sent = mock.requests_to("POST", "/api/v1/login");
    assert!(sent.len() > polls, "{}", sent.len());
    assert_eq!(
        sent.last().unwrap().json(),
        json!({"saml": true, "credentialToken": token})
    );
    rec.wait_state("online", online);
    assert_eq!(logouts(&mock), 0);
}

/// A legacy SAML return handled while the app is suspended signs in as at
/// any time; the account shows `Suspended` and connects on resume. A login
/// begun while suspended does not poll before the resume.
#[test]
fn saml_return_while_suspended_signs_in_and_connects_on_resume() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (rk, account, _dirs) = account_on(&mock, "bl-saml-link-suspended");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    assert_eq!(suspend(&rk), Ok(()));
    let token = saml_token(&begin(&account, Some("saml")).unwrap());
    logins_accept(&mock, Some(&token), false);
    assert_eq!(
        handle(&rk, &saml_link(&mock, &token)),
        Ok(LinkOutcome::Login {
            server_id: account.server_id(),
            outcome: LoginOutcome::SignedIn
        })
    );
    let state = account.state();
    assert!(suspended(&state), "{state:?}");
    assert_eq!(mock.ddp_connections(), 0);
    rk.resume();
    rec.wait_state("online", online);
    assert_eq!(mock.ddp_connections(), 1);
    assert_eq!(mock.requests_to("POST", "/api/v1/login").len(), 1);
    assert_eq!(ended_notices(&rec), 1);
}

/// The answer of a link that made a confirmation went nowhere (the caller
/// stopped waiting and no observer was set for the notice): the state still
/// shows the confirmation, and answering it from there signs in.
#[test]
fn confirmation_whose_answer_was_lost_shows_in_the_state() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (rk, account, _dirs) = account_on(&mock, "bl-lost-answer");
    begin(&account, None).unwrap();
    // The lookup's answer is held until the caller has stopped waiting: on a
    // fast server the link is answered before the call's first poll.
    let gate = Gate::new();
    mock.route(
        "GET",
        "/api/v1/me",
        Reply::fixture(200, "me.json").held(&gate),
    );
    let (r, link) = (rk.clone(), token_link(&mock, UID, TOKEN));
    poll_once_and_drop(async move { r.handle_url(link).await });
    gate.open();
    wait_until("the confirmation", || {
        shown_confirmation(&account).is_some()
    });
    let c = shown_confirmation(&account).unwrap();
    assert_eq!(c.username.as_deref(), Some("alice"));
    assert_eq!(c.server_id, account.server_id());
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    assert_eq!(confirm(&account, c.id, true), Ok(LoginOutcome::SignedIn));
    assert_eq!(account.state().login, None);
    rec.wait_state("online", online);
}

/// A failed password login leaves the pending browser login and its
/// confirmation; a new browser login replaces both.
#[test]
fn new_browser_login_ends_a_pending_confirmation() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (rk, account, _dirs) = account_on(&mock, "bl-confirmation-replaced");
    begin(&account, None).unwrap();
    let c = confirmation(handle(&rk, &token_link(&mock, UID, TOKEN)));
    mock.push_login(Reply::fixture(401, "login_unauthorized.json"));
    assert!(matches!(
        login(&account, "alice", "wrong"),
        Err(FfiError::Unauthorized { .. })
    ));
    assert_eq!(shown_confirmation(&account), Some(c.clone()));
    begin(&account, None).unwrap();
    let screen = account.state().login.unwrap();
    assert_eq!(screen.browser, Some(BrowserCompletion::DeepLink));
    assert_eq!(screen.confirmation, None);
    assert_eq!(
        confirm(&account, c.id, true),
        Err(FfiError::NoLoginInProgress)
    );
    assert!(!account.info().signed_in);
    account.cancel_login();
}

/// A SAML link's two-factor code is answered with a login while its caller
/// has stopped waiting: the state that shows the confirmation reaches the
/// observer before the `LoginProgress { ConfirmAccount }` notice (states and
/// notices share one ordered queue; the answer is held until the observer
/// has the busy state, so no earlier delivery carries the confirmation).
#[test]
fn confirmation_state_precedes_its_notice() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let gate = Gate::new();
    let g = gate.clone();
    mock.route_fn("POST", "/api/v1/login", move |r| {
        let body = r.json();
        if body_token(&body).as_deref() != Some("server-made") {
            return Reply::fixture(401, "login_unauthorized.json");
        }
        if body.get("totp").is_none() {
            return email_challenge();
        }
        Reply::fixture(200, "login_success.json").held(&g)
    });
    let (rk, account, _dirs) = account_on(&mock, "bl-confirmation-order");
    begin(&account, Some("saml")).unwrap();
    let Ok(LinkOutcome::Login {
        outcome: LoginOutcome::TwoFactorRequired { .. },
        ..
    }) = handle(&rk, &saml_link(&mock, "server-made"))
    else {
        panic!("no two-factor prompt");
    };
    let tl = Arc::new(Timeline::default());
    account.set_observer(Some(tl.clone()));
    tl.wait_state(0, "the prompt", |s| {
        s.login
            .as_ref()
            .is_some_and(|l| l.two_factor.is_some() && !l.busy)
    });
    let from = tl.len();
    let a = account.clone();
    poll_once_and_drop(async move { a.submit_two_factor_code("435-478".into()).await });
    tl.wait_state(from, "busy", |s| s.login.as_ref().is_some_and(|l| l.busy));
    gate.open();
    let (notice, before) =
        tl.notice_and_state_before(from, |n| matches!(n, AccountNotice::LoginProgress { .. }));
    let AccountNotice::LoginProgress {
        outcome: LoginOutcome::ConfirmAccount { confirmation: c },
    } = notice
    else {
        panic!("{notice:?}");
    };
    assert_eq!(
        before.and_then(|s| s.login).and_then(|l| l.confirmation),
        Some(c.clone()),
        "the confirmation did not precede its notice"
    );
    assert_eq!(confirm(&account, c.id, true), Ok(LoginOutcome::SignedIn));
}

/// A confirmation stays through a suspension (its browser login does);
/// accepting it then signs in, and a later sign-out shows none.
#[test]
fn confirmation_survives_suspend_and_resume() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let (rk, account, _dirs) = account_on(&mock, "bl-confirmation-suspend");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    begin(&account, None).unwrap();
    let c = confirmation(handle(&rk, &token_link(&mock, UID, TOKEN)));
    assert_eq!(suspend(&rk), Ok(()));
    assert_eq!(shown_confirmation(&account), Some(c.clone()));
    rk.resume();
    assert_eq!(shown_confirmation(&account), Some(c.clone()));
    assert_eq!(confirm(&account, c.id, true), Ok(LoginOutcome::SignedIn));
    rec.wait_state("online", online);
    let a = account.clone();
    block_on_foreign(async move { a.logout(false).await }).unwrap();
    wait_until("signed out", || {
        matches!(account.state().phase, AccountPhase::SignedOut { .. })
    });
    let screen = account.state().login.unwrap();
    assert_eq!(screen.confirmation, None);
    assert_eq!(screen.browser, None);
}

/// While a server-made SAML link's confirmation waits, the user's own
/// legacy SAML return comes: the confirmation goes (its login is revoked)
/// and the own login runs; when that fails, the screen shows no
/// confirmation and the old id is not answered.
#[test]
fn own_saml_return_replaces_a_waiting_confirmation() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    logins_accept(&mock, Some("server-made"), false);
    let (rk, account, _dirs) = account_on(&mock, "bl-own-return");
    let own = saml_token(&begin(&account, Some("saml")).unwrap());
    let c = confirmation(handle(&rk, &saml_link(&mock, "server-made")));
    assert_eq!(shown_confirmation(&account), Some(c.clone()));
    let out = handle(&rk, &saml_link(&mock, &own));
    assert!(
        matches!(
            out,
            Ok(LinkOutcome::Login { .. }) | Err(FfiError::Unauthorized { .. })
        ),
        "{out:?}"
    );
    let screen = account.state().login.unwrap();
    assert_eq!(screen.browser, None);
    assert_eq!(screen.confirmation, None);
    assert_eq!(
        confirm(&account, c.id, true),
        Err(FfiError::NoLoginInProgress)
    );
    let logout = mock.wait_request(|r| r.is("POST", "/api/v1/logout"));
    assert_eq!(logout.header("x-auth-token"), Some(TOKEN));
}

/// A password sign-in ends a waiting confirmation; after a later sign-out
/// the login screen shows none and the old id is not answered.
#[test]
fn no_confirmation_after_sign_in_and_sign_out() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    mock.route_fn("POST", "/api/v1/login", |r| {
        let body = r.json();
        if body.get("password").is_some() || body_token(&body).as_deref() == Some("server-made") {
            return Reply::fixture(200, "login_success.json");
        }
        Reply::fixture(401, "login_unauthorized.json")
    });
    let (rk, account, _dirs) = account_on(&mock, "bl-confirmation-sign-out");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    begin(&account, Some("saml")).unwrap();
    let c = confirmation(handle(&rk, &saml_link(&mock, "server-made")));
    assert_eq!(shown_confirmation(&account), Some(c.clone()));
    assert_eq!(login(&account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
    rec.wait_state("online", online);
    let a = account.clone();
    block_on_foreign(async move { a.logout(false).await }).unwrap();
    wait_until("signed out", || {
        matches!(account.state().phase, AccountPhase::SignedOut { .. })
    });
    assert_eq!(account.state().login.unwrap().confirmation, None);
    assert_eq!(
        confirm(&account, c.id, true),
        Err(FfiError::NoLoginInProgress)
    );
}

// --- an account link whose lookup fails for good -----------------------------

/// The state the observer had when the browser login's `BrowserLoginEnded`
/// came (after event `from`): it shows no pending login.
fn ended_after_state(t: &Timeline, from: usize) {
    let (_, before) = t.notice_and_state_before(from, |n| *n == AccountNotice::BrowserLoginEnded);
    let before = before.expect("no state before BrowserLoginEnded");
    assert!(
        before.login.is_some_and(|l| l.browser.is_none()),
        "the state before BrowserLoginEnded still shows the browser login"
    );
}

/// A Token link whose account lookup the server refuses for good (401):
/// the caller gets the error once the state shows no pending login,
/// `BrowserLoginEnded` follows, and the same or another link for that
/// login is `Ignored` (before: the login stayed pending, the same link was
/// `Ignored` and another one `LoginCancelled`). Seen to catch: `user_done`
/// keeping the browser login on a final error.
#[test]
fn token_link_lookup_refused_ends_the_browser_login() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    mock.route(
        "GET",
        "/api/v1/me",
        Reply::fixture(401, "login_unauthorized.json"),
    );
    let (rk, account, _dirs) = account_on(&mock, "bl-lookup-401");
    let t = Arc::new(Timeline::default());
    account.set_observer(Some(t.clone()));
    begin(&account, None).unwrap();
    let from = t.len();
    let refused = handle(&rk, &token_link(&mock, UID, TOKEN));
    assert!(
        matches!(refused, Err(FfiError::Unauthorized { .. })),
        "{refused:?}"
    );
    assert_eq!(shown_browser(&account), None);
    ended_after_state(&t, from);
    for link in [
        token_link(&mock, UID, TOKEN),
        token_link(&mock, "u-genuine", "genuine-token"),
    ] {
        assert_eq!(handle(&rk, &link), Ok(LinkOutcome::Ignored), "{link}");
    }
    assert_eq!(mock.requests_to("GET", "/api/v1/me").len(), 1);
    assert_eq!(
        account.state().phase,
        AccountPhase::SignedOut { reason: None }
    );
}

/// A SAML link with a server token whose login names another user and
/// whose lookup names another user again: refused, the browser login ends
/// (state first, then `BrowserLoginEnded`), the login made for it is
/// signed out on the server and the link is `Ignored` afterwards. Seen to
/// catch: `user_done` keeping the browser login for another user.
#[test]
fn saml_link_lookup_of_another_user_ends_the_browser_login() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let mut success: Value = serde_json::from_str(&fixture("login_success.json")).unwrap();
    success["data"]["me"]["_id"] = json!("someone-else");
    mock.route_fn("POST", "/api/v1/login", move |r| {
        if body_token(&r.json()).as_deref() == Some("server-made") {
            return Reply::json(200, success.clone());
        }
        Reply::fixture(401, "login_unauthorized.json")
    });
    mock.route(
        "GET",
        "/api/v1/me",
        Reply::json(
            200,
            json!({"_id": "someone-else", "username": "mallory", "success": true}),
        ),
    );
    let (rk, account, _dirs) = account_on(&mock, "bl-lookup-other");
    let t = Arc::new(Timeline::default());
    account.set_observer(Some(t.clone()));
    let req = begin(&account, Some("saml")).unwrap();
    let from = t.len();
    let refused = handle(&rk, &saml_link(&mock, "server-made"));
    assert!(
        matches!(refused, Err(FfiError::Unauthorized { .. })),
        "{refused:?}"
    );
    assert_eq!(shown_browser(&account), None);
    ended_after_state(&t, from);
    // The login obtained with the link's token: signed out once.
    let logout = mock.wait_request(|r| r.is("POST", "/api/v1/logout"));
    assert_eq!(logout.header("x-auth-token"), Some(TOKEN));
    for link in [
        saml_link(&mock, "server-made"),
        saml_link(&mock, &saml_token(&req)),
    ] {
        assert_eq!(handle(&rk, &link), Ok(LinkOutcome::Ignored), "{link}");
    }
    assert_eq!(logouts(&mock), 1);
    assert_eq!(
        account.state().phase,
        AccountPhase::SignedOut { reason: None }
    );
}

/// A transient failure of the lookup (503) keeps today's behaviour: the
/// browser login stays pending, no `BrowserLoginEnded`, and the same link
/// works once the server answers. Seen to catch: a transient error taken
/// for a final one (the login ended, the link was `Ignored`).
#[test]
fn token_link_lookup_failing_for_now_keeps_the_link() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let failing = Arc::new(AtomicUsize::new(1));
    let f = failing.clone();
    mock.route_fn("GET", "/api/v1/me", move |_| {
        if f.load(Ordering::SeqCst) > 0 {
            f.fetch_sub(1, Ordering::SeqCst);
            return Reply::json(503, json!({"success": false, "error": "busy"}));
        }
        Reply::fixture(200, "me.json")
    });
    let (rk, account, _dirs) = account_on(&mock, "bl-lookup-503");
    let rec = Recorder::new();
    account.set_observer(Some(rec.clone()));
    begin(&account, None).unwrap();
    let failed = handle(&rk, &token_link(&mock, UID, TOKEN));
    assert!(failed.is_err(), "{failed:?}");
    assert_eq!(shown_browser(&account), Some(BrowserCompletion::DeepLink));
    let c = confirmation(handle(&rk, &token_link(&mock, UID, TOKEN)));
    assert_eq!(c.username.as_deref(), Some("alice"));
    assert_eq!(ended_notices(&rec), 0);
    assert_eq!(confirm(&account, c.id, true), Ok(LoginOutcome::SignedIn));
}
