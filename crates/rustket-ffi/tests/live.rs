//! Live tests of the facade against the dev server (see CLAUDE.md), e.g.
//! `RUSTKET_TEST_SERVER=http://localhost:3000 cargo test -p rustket-ffi --test live`.
//!
//! Without `RUSTKET_TEST_SERVER` every test prints a SKIPPED banner and
//! returns; with `RUSTKET_REQUIRE_LIVE` set as well a missing server fails.
//! The tests drive the facade only through its exported API, a `Rustket` per
//! simulated device. What the facade cannot do (make a room, post as another
//! user, read the server's view) is done over REST as set-up and check. Every
//! room is new, uniquely named and deleted when its test ends, also when it
//! fails. Mailpit: `RUSTKET_TEST_MAILPIT`; Keycloak: `RUSTKET_TEST_KEYCLOAK`.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Duration;

use rustket_ffi::{
    AccountNotice, AccountPhase, AuthRejection, BrowserCompletion, Delivery, FfiError, LinkOutcome,
    LoginOutcome, LoginServiceKind, TwoFactorMethod,
};
use support::account::{Seen, online};
use support::live::*;

const SEEDED: [&str; 3] = ["general", "dev-public", "dev-private"];

/// Proves that the facade's password login, session start and initial load
/// work with the real server's REST and DDP answers, and that its room list
/// is built from real subscriptions.
#[test]
fn live_alice_login_room_list() {
    let Some(server) = server() else { return };
    let device = Device::new(&server, "live-list");
    let (account, rec) = device.signed_in("alice");
    let state = account.state();
    assert!(online(&state), "{:?}", state.phase);
    assert_eq!(
        state.me.as_ref().and_then(|m| m.username.as_deref()),
        Some("alice")
    );
    let list = wait_list(&rec, "the seeded rooms", |l| {
        SEEDED.iter().all(|n| rows(l).any(|r| r.name == *n))
    });
    for row in rows(&list) {
        assert!(!row.rid.is_empty(), "a row without an id");
        assert!(!row.name.is_empty(), "room {} has no name", row.rid);
    }
    assert!(account.info().signed_in);
    assert_eq!(account.info().username.as_deref(), Some("alice"));
    assert_eq!(logout(&account), Ok(()));
}

/// Proves the e-mail two-factor round against the real server: its
/// `totp-required` answer, a real mailed code, the real rejection of a wrong
/// code, and that the facade keeps the prompt between the two.
///
/// The server keeps one e-mail code per user: a new login reuses it without
/// a mail (`code_sent` false), and its first successful use deletes it. The
/// wrong code that reaches the limit (five) is answered `totp-max-attempts`;
/// the next code submitted, in the same round, makes the server mail a new
/// code and answer `totp-invalid` with `codeGenerated: true`. Another sign-in
/// of carol at the same time (another run of this file, a person) can
/// therefore use up the code read from Mailpit, or mail a newer one.
///
/// A lock file serialises the runs of this test (waited for at most 60 s).
/// Every round is the whole sequence: a wrong code, which must keep the
/// prompt, then the mailed code; a refused mailed code starts a new round (a
/// new login), at most three. So a facade that mishandles the code after a
/// wrong one fails every round. Both wrong codes count against the server's
/// limit while the same code lives: a healthy run that is refused only
/// because another login used the code up starts each round on a new code,
/// and only a third round after two refused mailed codes of one server code
/// can meet `totp-max-attempts` (then the test fails).
#[test]
fn live_carol_email_two_factor() {
    let Some(server) = server() else { return };
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(std::env::temp_dir().join("rustket-live-carol-2fa.lock"))
        .expect("the carol lock file");
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(_) => {
                eprintln!("carol: going on without the lock (the retry keeps the test sound)");
                break;
            }
        }
    }
    let device = Device::new(&server, "live-2fa");
    let (account, rec) = device.add();
    const ROUNDS: usize = 3;
    for round in 1..=ROUNDS {
        let before = block("Mailpit", newest_mail("carol@rustket.local")).map(|m| m.0);
        let prompt = match login(&account, "carol", "carolpass") {
            Ok(LoginOutcome::TwoFactorRequired { prompt }) => prompt,
            other => panic!("expected TwoFactorRequired, got {other:?}"),
        };
        assert_eq!(prompt.method, TwoFactorMethod::Email);
        assert!(prompt.available.contains(&TwoFactorMethod::Email));
        let shown = account.state().login.expect("the login screen");
        assert_eq!(shown.two_factor.as_ref(), Some(&prompt));
        let code = wait_code("carol@rustket.local", before.as_deref(), prompt.code_sent);

        assert_eq!(submit(&account, "000000"), Err(FfiError::TwoFactorInvalid));
        let screen = account.state().login.expect("the login screen");
        assert_eq!(screen.two_factor.as_ref(), Some(&prompt), "the prompt went");
        assert!(!screen.busy);
        assert_eq!(
            account.state().phase,
            AccountPhase::SignedOut { reason: None }
        );

        match submit(&account, &code) {
            Ok(LoginOutcome::SignedIn) => break,
            // Used up by another login, or (`totp-max-attempts`, which the
            // facade reports as `Unauthorized(Other)`) the code that reached
            // the limit of wrong codes of several logins at once.
            Err(
                FfiError::TwoFactorInvalid
                | FfiError::Unauthorized {
                    rejection: AuthRejection::Other,
                },
            ) if round < ROUNDS => {
                eprintln!("carol: the mailed code was not accepted, round {round} again");
                account.cancel_login();
            }
            other => panic!(
                "the mailed code did not sign in (round {round}): {:?}",
                other.map(|_| ())
            ),
        }
    }
    let state = wait_loaded(&rec);
    assert_eq!(
        state.me.as_ref().and_then(|m| m.username.as_deref()),
        Some("carol")
    );
    assert_eq!(logout(&account), Ok(()));
    drop(lock);
}

/// Proves sending and live delivery between two real sessions: the server's
/// echo settles alice's pending row under the same id, the real
/// `stream-room-messages` reaches bob's open room, and the real subscription
/// change makes his list unread.
#[test]
fn live_alice_to_bob_message() {
    let Some(server) = server() else { return };
    let alice_rest = Rest::login(&server, "alice");
    let room = alice_rest.group("msg", &["bob"]);
    let a = Device::new(&server, "live-msg-a");
    let b = Device::new(&server, "live-msg-b");
    let (alice, alice_rec) = a.signed_in("alice");
    let (bob, bob_rec) = b.signed_in("bob");
    wait_list(&alice_rec, "the room in alice's list", |l| {
        row_of(l, &room.rid).is_some()
    });
    wait_list(&bob_rec, "the room read in bob's list", |l| {
        row_of(l, &room.rid).is_some_and(|r| !unread(r))
    });
    let (alice_room, alice_obs) = open(&alice, &room.rid);
    let (_bob_room, bob_obs) = open(&bob, &room.rid);
    wait_timeline(&bob_obs, "bob's first page", |t| !t.loading_before);

    let msg = unique("hello");
    let (r, t) = (alice_room.clone(), msg.clone());
    let id = call("send_text", async move { r.send_text(t).await }).unwrap();
    wait_timeline(&alice_obs, "alice's message sent", |t| {
        t.rows
            .iter()
            .any(|r| r.id == id && r.delivery == Delivery::Sent)
    });
    {
        let seen = alice_obs.seen.lock().unwrap();
        let first = seen
            .timelines
            .iter()
            .position(|t| t.rows.iter().any(|r| r.id == id))
            .expect("a timeline with the message");
        let row = seen.timelines[first]
            .rows
            .iter()
            .find(|r| r.id == id)
            .unwrap();
        // The callback thread coalesces snapshots, so this relies on the
        // pending one being delivered before the server's echo arrives: on a
        // local server it always was.
        assert_eq!(row.delivery, Delivery::Sending, "first shown as sending");
        assert_eq!(text(row), Some(msg.clone()));
        assert!(row.author.is_me);
    }

    let got = wait_timeline(&bob_obs, "the message in bob's room", |t| {
        row_with_text(t, &msg).is_some()
    });
    let row = row_with_text(&got, &msg).unwrap();
    assert_eq!(row.id, id, "the server kept the client's message id");
    assert_eq!(row.author.username.as_deref(), Some("alice"));
    assert!(!row.author.is_me);
    assert_eq!(row.delivery, Delivery::Sent);
    // Bob's room is open but not visible: it is not marked read.
    wait_list(&bob_rec, "the room unread for bob", |l| {
        row_of(l, &room.rid).is_some_and(unread)
    });
    assert_eq!(logout(&alice), Ok(()));
    assert_eq!(logout(&bob), Ok(()));
}

/// Proves history paging against the real `rooms.history` (or the method
/// the core uses): the real page size, timestamps and end of history give
/// every message once, in order.
#[test]
fn live_history_paging_60_messages() {
    let Some(server) = server() else { return };
    let alice_rest = Rest::login(&server, "alice");
    let room = alice_rest.group("hist", &[]);
    let texts: Vec<String> = (0..60).map(|i| format!("{} n{i:02}", room.name)).collect();
    for t in &texts {
        alice_rest.post(&room.rid, t);
    }
    let device = Device::new(&server, "live-hist");
    let (alice, rec) = device.signed_in("alice");
    wait_list(&rec, "the room in the list", |l| {
        row_of(l, &room.rid).is_some()
    });
    let (r, obs) = open(&alice, &room.rid);
    let first = wait_timeline(&obs, "the first page", |t| !t.loading_before);
    let ours = |t: &rustket_ffi::TimelineSnapshot| -> Vec<String> {
        t.rows
            .iter()
            .filter_map(text)
            .filter(|x| x.starts_with(&room.name))
            .collect()
    };
    let page = ours(&first);
    assert!(!page.is_empty(), "an empty first page");
    assert_eq!(
        page,
        texts[texts.len() - page.len()..],
        "the first page is not the newest part"
    );
    assert_eq!(first.has_more_before, page.len() < texts.len());
    let mut pages = 0;
    while older(&r).unwrap() {
        pages += 1;
        assert!(pages <= 60, "load_older never reached the start");
    }
    let all = r.snapshot();
    eprintln!(
        "history: first page {} of ours, {pages} older page(s)",
        page.len()
    );
    assert!(!all.has_more_before);
    assert_eq!(ours(&all), texts, "not every message once, in order");
    let rows = all.rows.len();
    assert_eq!(older(&r), Ok(false));
    assert_eq!(r.snapshot().rows.len(), rows);
    assert_eq!(logout(&alice), Ok(()));
}

/// Proves suspend and resume against the real server: the session really
/// closes (nothing arrives), and the real delta sync after resume brings the
/// open room's message and the other room's unread state without a login.
#[test]
fn live_suspend_post_resume_delta() {
    let Some(server) = server() else { return };
    let alice_rest = Rest::login(&server, "alice");
    let bob_rest = Rest::login(&server, "bob");
    let open_room = alice_rest.group("susp-open", &["bob"]);
    let other_room = alice_rest.group("susp-other", &["bob"]);
    let device = Device::new(&server, "live-susp");
    let (alice, rec) = device.signed_in("alice");
    // A second device of alice that stays in the foreground: the witness
    // that the server delivered while the first was suspended.
    let witness = Device::new(&server, "live-susp-witness");
    let (alice2, rec2) = witness.signed_in("alice");
    for r in [&rec, &rec2] {
        wait_list(r, "both rooms, read", |l| {
            row_of(l, &open_room.rid).is_some()
                && row_of(l, &other_room.rid).is_some_and(|r| !unread(r))
        });
    }
    let (_room, obs) = open(&alice, &open_room.rid);
    wait_timeline(&obs, "the first page", |t| !t.loading_before);
    let (_room2, obs2) = open(&alice2, &open_room.rid);
    wait_timeline(&obs2, "the witness's first page", |t| !t.loading_before);
    let entries = device.store.entries();

    let rk = device.rk.clone();
    call("suspend", async move { rk.suspend().await }).unwrap();
    let state = alice.state();
    assert_eq!(state.phase, AccountPhase::Suspended);
    let (lists, timelines) = (rec.seen.lock().unwrap().lists.len(), obs.timelines());

    let in_open = unique("while-suspended");
    let in_other = unique("other-while-suspended");
    bob_rest.post(&open_room.rid, &in_open);
    bob_rest.post(&other_room.rid, &in_other);
    // The server delivered both to a session that is open...
    wait_timeline(&obs2, "the message on the witness", |t| {
        row_with_text(t, &in_open).is_some()
    });
    wait_list(&rec2, "the other room unread on the witness", |l| {
        row_of(l, &other_room.rid).is_some_and(unread)
    });
    // ...and a short grace for the suspended device to (wrongly) get them
    // too: it only bounds a must-not-happen check.
    std::thread::sleep(Duration::from_millis(500));
    {
        let seen = obs.seen.lock().unwrap();
        assert!(
            seen.timelines[timelines..]
                .iter()
                .all(|t| row_with_text(t, &in_open).is_none()),
            "a message reached the open room while suspended"
        );
        let lists_seen = rec.seen.lock().unwrap();
        assert!(
            lists_seen.lists[lists..]
                .iter()
                .all(|l| !row_of(l, &other_room.rid).is_some_and(unread)),
            "the other room became unread while suspended"
        );
        assert_eq!(alice.state().phase, AccountPhase::Suspended);
    }

    device.rk.resume();
    wait_timeline(&obs, "bob's message after resume", |t| {
        row_with_text(t, &in_open).is_some()
    });
    wait_list(&rec, "the other room unread after resume", |l| {
        row_of(l, &other_room.rid).is_some_and(unread)
    });
    wait_state(&rec, "online again", online);
    assert!(
        device.store.entries() == entries,
        "the secret store changed: a new login"
    );
    assert_eq!(logout(&alice), Ok(()));
    assert_eq!(logout(&alice2), Ok(()));
}

/// Proves that `logout(false)` revokes the token on the real server and
/// deletes it from the host store, and that `remove_server` empties the
/// account list.
#[test]
fn live_logout_revokes_token() {
    let Some(server) = server() else { return };
    let device = Device::new(&server, "live-logout");
    let (account, _rec) = device.signed_in("alice");
    let sid = account.server_id();
    let uid = account.state().me.expect("me").user_id;
    let token = device.token(&sid, &uid).expect("the stored token");
    // Dead when the test ends, also when the facade failed to revoke it and
    // already deleted it from the store.
    let _revoked = Revoke {
        server: server.clone(),
        uid: uid.clone(),
        token: token.clone(),
    };
    assert_eq!(me_status(&server, &uid, &token), 200);
    assert_eq!(logout(&account), Ok(()));
    assert_eq!(me_status(&server, &uid, &token), 401);
    poll_until("the token deleted from the store", || {
        device.tokens(&sid).is_empty()
    });
    assert_eq!(
        account.state().phase,
        AccountPhase::SignedOut { reason: None }
    );
    assert!(!account.info().signed_in);
    let rk = device.rk.clone();
    call("remove_server", async move { rk.remove_server(sid).await }).unwrap();
    assert!(device.rk.accounts().is_empty());
}

/// Proves that a session restored from the stored token at `start` is
/// accepted by the real server (resume login over DDP and REST).
#[test]
fn live_restart_restores_session() {
    let Some(server) = server() else { return };
    let first = Device::new(&server, "live-restart");
    let (account, _rec) = first.signed_in("alice");
    let sid = account.server_id();
    let (dirs, store, log) = (
        first.dirs.clone(),
        first.store.clone(),
        first.tokens_given.clone(),
    );
    drop(account);
    // Only the `Rustket` goes: the token stays valid for the restart, whose
    // device revokes it in the end.
    let mut first = first;
    first.revoke_on_drop = false;
    drop(first);

    let second = Device::on(&server, dirs, store, log);
    assert_eq!(second.rk.accounts().len(), 1);
    let account = second.rk.account(sid).unwrap();
    let rec = support::account::Recorder::new();
    account.set_observer(Some(rec.clone()));
    let state = wait_loaded(&rec);
    assert_eq!(
        state.me.as_ref().and_then(|m| m.username.as_deref()),
        Some("alice")
    );
    wait_list(&rec, "the seeded rooms", |l| {
        SEEDED.iter().all(|n| rows(l).any(|r| r.name == *n))
    });
    assert_eq!(logout(&account), Ok(()));
}

/// Proves that the real server's answer to a wrong password maps to
/// `Unauthorized(InvalidCredentials)` and leaves the login form usable.
#[test]
fn live_wrong_password_is_unauthorized() {
    let Some(server) = server() else { return };
    let device = Device::new(&server, "live-wrong");
    let (account, rec) = device.add();
    assert_eq!(
        login(&account, "alice", "not-alices-password"),
        Err(FfiError::Unauthorized {
            rejection: AuthRejection::InvalidCredentials
        })
    );
    let state = account.state();
    assert_eq!(state.phase, AccountPhase::SignedOut { reason: None });
    let screen = state.login.expect("the login screen");
    assert!(!screen.busy);
    assert!(screen.two_factor.is_none());
    assert!(screen.options.is_some_and(|o| o.form));
    assert_eq!(
        login(&account, "alice", "alicepass"),
        Ok(LoginOutcome::SignedIn)
    );
    wait_loaded(&rec);
    assert_eq!(logout(&account), Ok(()));
}

/// Proves that a visible room is marked read on the real server
/// (`subscriptions.read`), and that the real subscription change clears the
/// list's unread state.
#[test]
fn live_visible_room_is_marked_read() {
    let Some(server) = server() else { return };
    let bob_rest = Rest::login(&server, "bob");
    let room = bob_rest.group("read", &["alice"]);
    let device = Device::new(&server, "live-read");
    let (alice, rec) = device.signed_in("alice");
    wait_list(&rec, "the room read in the list", |l| {
        row_of(l, &room.rid).is_some_and(|r| !unread(r))
    });
    bob_rest.post(&room.rid, &unique("unread"));
    wait_list(&rec, "the room unread", |l| {
        row_of(l, &room.rid).is_some_and(unread)
    });
    let (r, obs) = open(&alice, &room.rid);
    wait_timeline(&obs, "the first page", |t| !t.loading_before);
    r.set_visible(true);
    wait_list(&rec, "the room read", |l| {
        row_of(l, &room.rid).is_some_and(|r| !unread(r))
    });
    let uid = alice.state().me.expect("me").user_id;
    let alice_rest = device.rest_as(&alice.server_id(), &uid);
    poll_until("the server's subscription read", || {
        let sub = block(
            "subscriptions.getOne",
            alice_rest.subscriptions_get_one(&room.rid),
        )
        .unwrap_or_else(|e| panic!("subscriptions.getOne: {e}"));
        sub.unread == 0 && !sub.alert
    });
    assert_eq!(logout(&alice), Ok(()));
}

/// Proves the probe against the real `/api/info`, settings and services,
/// and that a real non-Rocket.Chat HTTP server is told apart.
#[test]
fn live_probe_reports_the_dev_server() {
    let Some(server) = server() else { return };
    let device = Device::new(&server, "live-probe");
    let candidate = device.probe(&format!("  {server}/  ")).unwrap();
    let info = candidate.info();
    assert_eq!(info.url, server);
    let version = info.version.expect("a version");
    assert!(version.starts_with("8.9"), "version {version}");
    eprintln!("probe: version {version}");
    assert!(info.login.form);
    assert!(info.existing_server_id.is_none());
    let keycloak_on = block("login services", client(&server).settings_oauth())
        .unwrap()
        .iter()
        .any(|s| s.service_name() == "keycloak");
    assert_eq!(
        info.login.services.iter().any(|s| s.name == "keycloak"),
        keycloak_on
    );
    assert!(matches!(
        device.probe(&mailpit()),
        Err(FfiError::NotRocketChat)
    ));
}

/// Whether the Keycloak login can run: `Err(why)` when the server lists no
/// `keycloak` service or Keycloak does not answer (an optional part of the
/// dev stack: those skip, also with `RUSTKET_REQUIRE_LIVE`). A server that
/// cannot be asked fails the test.
fn keycloak_ready(server: &str) -> Result<(), String> {
    let services = block("login services", client(server).settings_oauth())
        .unwrap_or_else(|e| panic!("the server's login services: {e}"));
    if !services.iter().any(|s| s.service_name() == "keycloak") {
        return Err("the server lists no keycloak service".into());
    }
    let up = block("Keycloak", async {
        plain_http()
            .get(format!("{}/realms/rustket", keycloak()))
            .send()
            .await
            .map(|r| r.status().is_success())
    });
    match up {
        Ok(true) => Ok(()),
        _ => Err("Keycloak does not answer".into()),
    }
}

/// Proves the whole browser login against the real server and Keycloak: the
/// facade's own authorize URL is accepted, the real `/_oauth` page's link
/// signs in through `handle_url`, and a link of another browser run is not
/// accepted.
#[test]
fn live_keycloak_browser_login() {
    let Some(server) = server() else { return };
    if let Err(why) = keycloak_ready(&server) {
        eprintln!("\n*** SKIPPED: live Keycloak login: {why} ***\n");
        return;
    }
    let device = Device::new(&server, "live-kc");
    let (account, rec) = device.add();
    wait_state(&rec, "the login options", |s| {
        s.login
            .as_ref()
            .and_then(|l| l.options.as_ref())
            .is_some_and(|o| o.services.iter().any(|s| s.name == "keycloak"))
    });
    let a = account.clone();
    let request = call("begin_browser_login", async move {
        a.begin_browser_login(Some("keycloak".into())).await
    })
    .unwrap();
    assert_eq!(request.callback_scheme, "rocketchat");
    let url = request.url.clone();
    let link = block("the browser", async move {
        Browser::default().keycloak_login(&url).await
    });

    let rk = device.rk.clone();
    let outcome = call("handle_url", async move { rk.handle_url(link).await }).unwrap();
    let sid = account.server_id();
    eprintln!("keycloak: the link gave {}", outcome_kind(&outcome));
    match outcome {
        LinkOutcome::Login {
            server_id,
            outcome: LoginOutcome::SignedIn,
        } => assert_eq!(server_id, sid),
        LinkOutcome::ConfirmAccount { confirmation } => {
            assert_eq!(confirmation.server_id, sid);
            assert_eq!(confirmation.username.as_deref(), Some("kcuser"));
            let a = account.clone();
            let accepted = call("confirm_account", async move {
                a.confirm_account(confirmation.id, true).await
            });
            assert_eq!(accepted, Ok(LoginOutcome::SignedIn));
        }
        other => panic!("unexpected outcome: {}", outcome_kind(&other)),
    }
    let state = wait_loaded(&rec);
    assert_eq!(
        state.me.as_ref().and_then(|m| m.username.as_deref()),
        Some("kcuser")
    );
    wait_seen(&rec, "BrowserLoginEnded", |s| {
        s.notices
            .contains(&AccountNotice::BrowserLoginEnded)
            .then_some(())
    });
    assert_eq!(logout(&account), Ok(()));

    // A link from a separate browser run nobody of this account asked for.
    let services = block("login services", client(&server).settings_oauth()).unwrap();
    let kc = services
        .iter()
        .find(|s| s.service_name() == "keycloak")
        .unwrap();
    let foreign = rocketchat::auth::oauth_login(
        kc,
        &rocketchat::ServerUrl::parse(&server).unwrap(),
        &rocketchat::auth::OAuthOptions::default(),
    )
    .unwrap();
    let foreign_url = foreign.url.clone();
    let foreign_link = block("the second browser", async move {
        Browser::default().keycloak_login(&foreign_url).await
    });
    let handle = |link: &str| {
        let (rk, link) = (device.rk.clone(), link.to_owned());
        call("handle_url", async move { rk.handle_url(link).await })
    };
    // Signed out, no browser login pending.
    assert_eq!(handle(&foreign_link), Ok(LinkOutcome::Ignored));
    // A browser login of this account is pending, for another run.
    let a = account.clone();
    call("begin_browser_login", async move {
        a.begin_browser_login(Some("keycloak".into())).await
    })
    .unwrap();
    assert_eq!(handle(&foreign_link), Ok(LinkOutcome::Ignored));
    let state = account.state();
    assert_eq!(state.phase, AccountPhase::SignedOut { reason: None });
    assert!(state.login.is_some_and(|l| l.browser.is_some()));
    account.cancel_login();
    // The foreign run's credentials are still unused: log them in and out
    // over REST so that no session of kcuser is left behind.
    if let Some(rocketchat::auth::DeepLink::Auth(rocketchat::auth::AuthDeepLink::OAuth {
        credential_token,
        credential_secret,
        ..
    })) = rocketchat::auth::parse_deep_link(&foreign_link)
    {
        let c = client(&server);
        if block(
            "REST oauth login",
            c.login_oauth(&credential_token, &credential_secret, None),
        )
        .is_ok()
        {
            let _ = block("REST logout", c.logout());
        }
    }
}

/// Whether the SAML login can run: `Err(why)` when the server lists no
/// `saml` service (`dev/setup-saml.sh` switches it on; SAML is off on the
/// shared dev server otherwise) or Keycloak does not answer.
fn saml_ready(server: &str) -> Result<(), String> {
    let services = block("login services", client(server).settings_oauth())
        .unwrap_or_else(|e| panic!("the server's login services: {e}"));
    if !services.iter().any(|s| s.service_name() == "saml") {
        return Err("the server lists no saml service (run dev/setup-saml.sh)".into());
    }
    let up = block("Keycloak", async {
        plain_http()
            .get(format!(
                "{}/realms/rustket/protocol/saml/descriptor",
                keycloak()
            ))
            .send()
            .await
            .map(|r| r.status().is_success())
    });
    match up {
        Ok(true) => Ok(()),
        _ => Err("Keycloak does not answer".into()),
    }
}

/// The server's `Accounts_OAuth_Use_Modern_Flow`.
fn modern_flow(server: &str) -> bool {
    block("settings.public", async {
        let v: serde_json::Value = plain_http()
            .get(format!(
                "{server}/api/v1/settings.public?_id=Accounts_OAuth_Use_Modern_Flow"
            ))
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()?;
        v["settings"][0]["value"].as_bool()
    })
    .expect("Accounts_OAuth_Use_Modern_Flow in settings.public")
}

/// A SAML browser run of `kcuser` from `start`; returns where it ended and
/// prints the steps' shapes.
fn saml_run(what: &str, start: &str) -> String {
    let start = start.to_owned();
    let (end, steps) = block("the SAML browser", async move {
        Browser::default().saml_login(&start).await
    });
    eprintln!("saml: {what}:");
    for step in steps {
        eprintln!("  {step}");
    }
    end
}

/// The link the server's web app opens on the `/saml/<token>` page a SAML
/// login ends on, with the modern flow and `loginClient`
/// (`buildSamlDeepLinkURL`). The HTTP browser runs no script: the test
/// builds it from the page's URL as the page would. The page carries
/// `loginClient` exactly when the server has the modern flow on; without it
/// the page signs the browser into the web app and opens no link.
fn saml_link(server: &str, page: &str, modern: bool) -> String {
    assert!(
        !page.starts_with("rocketchat:"),
        "the server sent a link itself"
    );
    let url = url::Url::parse(page).unwrap();
    assert!(
        page.starts_with(&format!("{server}/saml/")),
        "not the /saml page"
    );
    let token = url
        .query_pairs()
        .find(|(k, _)| k == "saml_idp_credentialToken")
        .map(|(_, v)| v.into_owned())
        .expect("saml_idp_credentialToken");
    assert!(
        url.path() == format!("/saml/{token}"),
        "the /saml page's path is not its token"
    );
    let login_client = url
        .query_pairs()
        .find(|(k, _)| k == "loginClient")
        .map(|(_, v)| v.into_owned());
    assert_eq!(
        login_client.as_deref(),
        modern.then_some("desktop"),
        "the /saml page's loginClient against Accounts_OAuth_Use_Modern_Flow"
    );
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("type", "saml")
        .append_pair("host", server)
        .append_pair("credentialToken", &token)
        .finish();
    format!("rocketchat://auth?{query}")
}

/// The server token of a SAML link.
fn saml_token(link: &str) -> String {
    match rocketchat::auth::parse_deep_link(link) {
        Some(rocketchat::auth::DeepLink::Auth(rocketchat::auth::AuthDeepLink::Saml {
            credential_token,
            ..
        })) => credential_token,
        _ => panic!("not a SAML link"),
    }
}

/// A REST login with a SAML credential token, as the facade's poll and the
/// SAML link's login send it: `Ok` (then signed out again) or the error.
fn saml_rest_login(server: &str, token: &str) -> Result<(), String> {
    let c = client(server);
    let request = rocketchat::rest::LoginRequest::Saml {
        credential_token: token.to_owned(),
    };
    match block("REST saml login", c.login(&request, None)) {
        Ok(_) => {
            let _ = block("REST logout", c.logout());
            Ok(())
        }
        Err(rocketchat::Error::Unauthorized { .. }) => Err("401 Unauthorized".into()),
        Err(rocketchat::Error::Status { status, .. }) => Err(format!("status {status}")),
        Err(_) => Err("another error".into()),
    }
}

/// Proves the SAML login against the real server and Keycloak
/// (`dev/setup-saml.sh`): the facade's authorize URL is accepted, the
/// server keeps the login under a token of its own (the facade's poll
/// never succeeds), and the server's token, handed over as the web app's
/// link, signs in after the confirmation. A link from another browser run
/// only reaches a confirmation, a refusal leaves the account signed out,
/// and a second link cancels the login.
///
/// With `Accounts_OAuth_Use_Modern_Flow` off (the dev server) the server
/// sends no link: the test then checks the facade's handling of a link this
/// server would not hand to an app. That a refusal or a cancel signs the
/// confirmation's login out on the server is the mock tests' job; REST does
/// not show login tokens, so this test checks only the secret store and the
/// server token's use. Every SAML login here (three per run) adds an entry
/// to kcuser's resume tokens; the server keeps the newest 50, so runs sign
/// out older kcuser sessions.
#[test]
fn live_saml_browser_login() {
    let Some(server) = server() else { return };
    if let Err(why) = saml_ready(&server) {
        eprintln!("\n*** SKIPPED: live SAML login: {why} ***\n");
        return;
    }
    let modern = modern_flow(&server);
    eprintln!("saml: Accounts_OAuth_Use_Modern_Flow is {modern}");
    let device = Device::new(&server, "live-saml");
    let info = device.probe(&server).unwrap().info();
    let listed = info
        .login
        .services
        .iter()
        .find(|s| s.kind == LoginServiceKind::Saml)
        .expect("the probe lists the SAML service");
    let name = listed.name.clone();
    eprintln!("saml: the probe lists {name:?} ({:?})", listed.label);
    let (account, rec) = device.add();
    let sid = account.server_id();
    wait_state(&rec, "the login options", |s| {
        s.login
            .as_ref()
            .and_then(|l| l.options.as_ref())
            .is_some_and(|o| o.services.iter().any(|s| s.name == name))
    });
    let begin = || {
        let (a, name) = (account.clone(), name.clone());
        call("begin_browser_login", async move {
            a.begin_browser_login(Some(name)).await
        })
        .unwrap()
    };
    let handle = |link: &str| {
        let (rk, link) = (device.rk.clone(), link.to_owned());
        call("handle_url", async move { rk.handle_url(link).await })
    };
    let confirm = |id: u64, accept: bool| {
        let a = account.clone();
        call("confirm_account", async move {
            a.confirm_account(id, accept).await
        })
    };
    let ended = |s: &Seen| {
        s.notices
            .iter()
            .filter(|n| **n == AccountNotice::BrowserLoginEnded)
            .count()
    };

    // The facade's request: the server's authorize URL with its own token.
    let started = std::time::Instant::now();
    let request = begin();
    assert_eq!(request.callback_scheme, "rocketchat");
    assert_eq!(request.completion, BrowserCompletion::DeepLinkOrPolling);
    eprintln!("saml: begin_browser_login: {}", url_shape(&request.url));
    let url = url::Url::parse(&request.url).unwrap();
    let segments: Vec<_> = url.path_segments().unwrap().collect();
    assert_eq!(segments[..2], ["_saml", "authorize"]);
    let provider = segments[2].to_owned();
    let ours = segments[3].to_owned();
    assert!(
        url.query_pairs()
            .any(|(k, v)| k == "loginClient" && v == "desktop")
    );

    // The poll's request before and after the browser: the server does not
    // know the facade's token.
    let before = saml_rest_login(&server, &ours);
    eprintln!("saml: the poll's request before the browser: {before:?}");
    assert!(before.is_err());
    let page = saml_run("the account's browser run", &request.url);
    let after = saml_rest_login(&server, &ours);
    eprintln!("saml: the poll's request after the browser: {after:?}");
    assert!(after.is_err());
    // The facade's own poll (2 s, then 3 s) got the same: still pending.
    std::thread::sleep(Duration::from_secs(7).saturating_sub(started.elapsed()));
    let state = account.state();
    assert_eq!(state.phase, AccountPhase::SignedOut { reason: None });
    assert_eq!(
        state.login.as_ref().and_then(|l| l.browser),
        Some(BrowserCompletion::DeepLinkOrPolling)
    );
    assert!(
        !rec.seen.lock().unwrap().notices.iter().any(|n| matches!(
            n,
            AccountNotice::LoginFailed { .. } | AccountNotice::LoginProgress { .. }
        )),
        "the poll reported something"
    );

    // The server's token, as the web app hands it over.
    let link = saml_link(&server, &page, modern);
    let outcome = handle(&link).unwrap();
    eprintln!("saml: the link gave {}", outcome_kind(&outcome));
    let LinkOutcome::ConfirmAccount { confirmation } = outcome else {
        panic!("unexpected outcome: {}", outcome_kind(&outcome));
    };
    assert_eq!(confirmation.server_id, sid);
    assert_eq!(confirmation.username.as_deref(), Some("kcuser"));
    let state = account.state();
    assert_eq!(state.phase, AccountPhase::SignedOut { reason: None });
    assert!(state.login.as_ref().is_some_and(|l| l.browser.is_some()));
    assert!(device.tokens(&sid).is_empty(), "a token is stored");
    assert_eq!(confirm(confirmation.id, true), Ok(LoginOutcome::SignedIn));
    let state = wait_loaded(&rec);
    assert_eq!(
        state.me.as_ref().and_then(|m| m.username.as_deref()),
        Some("kcuser")
    );
    wait_seen(&rec, "BrowserLoginEnded", |s| {
        s.notices
            .contains(&AccountNotice::BrowserLoginEnded)
            .then_some(())
    });
    assert_eq!(device.tokens(&sid).len(), 1);
    // The token is used: the link again does nothing.
    assert_eq!(handle(&link), Ok(LinkOutcome::Ignored));
    assert!(saml_rest_login(&server, &saml_token(&link)).is_err());
    assert_eq!(logout(&account), Ok(()));
    assert!(device.tokens(&sid).is_empty(), "a token is stored");

    // A link from a separate browser run nobody of this account asked for.
    let foreign = || {
        rocketchat::auth::saml_login(&rocketchat::ServerUrl::parse(&server).unwrap(), &provider).url
    };
    let foreign_link = saml_link(&server, &saml_run("a foreign run", &foreign()), modern);
    // Signed out, no browser login pending.
    assert_eq!(handle(&foreign_link), Ok(LinkOutcome::Ignored));
    // A SAML login of this account is pending: the server's token cannot be
    // matched to it, so the link gets as far as the confirmation, no further.
    let ended_before = ended(&rec.seen.lock().unwrap());
    begin();
    let outcome = handle(&foreign_link).unwrap();
    eprintln!(
        "saml: a foreign link while pending gave {}",
        outcome_kind(&outcome)
    );
    let LinkOutcome::ConfirmAccount { confirmation } = outcome else {
        panic!("unexpected outcome: {}", outcome_kind(&outcome));
    };
    let state = account.state();
    assert_eq!(state.phase, AccountPhase::SignedOut { reason: None });
    assert!(device.tokens(&sid).is_empty(), "a token is stored");
    // Refused: signed out, the browser login ends.
    assert_eq!(confirm(confirmation.id, false), Err(FfiError::Cancelled));
    let state = account.state();
    assert_eq!(state.phase, AccountPhase::SignedOut { reason: None });
    assert!(state.login.is_some_and(|l| l.browser.is_none()));
    wait_seen(&rec, "BrowserLoginEnded after the refusal", |s| {
        (ended(s) > ended_before).then_some(())
    });
    assert!(device.tokens(&sid).is_empty(), "a token is stored");
    assert!(saml_rest_login(&server, &saml_token(&foreign_link)).is_err());

    // Two links for one pending login: the second cancels it.
    let ended_before = ended(&rec.seen.lock().unwrap());
    let request = begin();
    let own = saml_link(
        &server,
        &saml_run("the account's second run", &request.url),
        modern,
    );
    let other = saml_link(
        &server,
        &saml_run("another foreign run", &foreign()),
        modern,
    );
    let LinkOutcome::ConfirmAccount { confirmation } = handle(&own).unwrap() else {
        panic!("the own link: no confirmation");
    };
    let outcome = handle(&other).unwrap();
    eprintln!("saml: a second link gave {}", outcome_kind(&outcome));
    assert_eq!(
        outcome,
        LinkOutcome::LoginCancelled {
            server_id: sid.clone()
        }
    );
    assert_eq!(
        confirm(confirmation.id, true),
        Err(FfiError::NoLoginInProgress)
    );
    wait_seen(&rec, "BrowserLoginEnded after the cancel", |s| {
        (ended(s) > ended_before).then_some(())
    });
    let state = account.state();
    assert_eq!(state.phase, AccountPhase::SignedOut { reason: None });
    assert!(device.tokens(&sid).is_empty(), "a token is stored");
    // The second link's server token stays unused; the server drops it after
    // 60 seconds. A login with it would only add a resume-token entry.
}

fn outcome_kind(o: &LinkOutcome) -> &'static str {
    match o {
        LinkOutcome::Login { .. } => "Login",
        LinkOutcome::ConfirmAccount { .. } => "ConfirmAccount",
        LinkOutcome::LoginCancelled { .. } => "LoginCancelled",
        LinkOutcome::AuthError { .. } => "AuthError",
        LinkOutcome::OpenRoom { .. } => "OpenRoom",
        LinkOutcome::OfferAddServer { .. } => "OfferAddServer",
        LinkOutcome::OtherOrigin { .. } => "OtherOrigin",
        LinkOutcome::Unsupported => "Unsupported",
        LinkOutcome::Ignored => "Ignored",
    }
}
