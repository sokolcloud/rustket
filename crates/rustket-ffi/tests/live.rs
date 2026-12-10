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
        // The same prompt; the server's answer may add the code's expiry
        // (`expires_at_ms`) to it when the login mailed a new code.
        let shown = screen.two_factor.as_ref().expect("the prompt went");
        assert_eq!(
            (&shown.method, &shown.available, &shown.email_or_username),
            (&prompt.method, &prompt.available, &prompt.email_or_username),
            "the prompt changed"
        );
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
    let id = call("send", async move { r.send(t, Default::default()).await }).unwrap();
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

/// Proves the rule that waits for the first unread message
/// (`mark_read_on_open` off) on the real server: a visible unread room
/// stays unread until its first unread message is reported shown
/// (`Room.message_shown`), then the server's subscription is read.
#[test]
fn live_room_is_read_once_its_first_unread_was_shown() {
    let Some(server) = server() else { return };
    let bob_rest = Rest::login(&server, "bob");
    let room = bob_rest.group("read-b", &["alice"]);
    let device = Device::new(&server, "live-read-b");
    device.rk.set_mark_read_on_open(false);
    let (alice, rec) = device.signed_in("alice");
    wait_list(&rec, "the room read in the list", |l| {
        row_of(l, &room.rid).is_some_and(|r| !unread(r))
    });
    // A new room's subscription has no last seen time: read once first,
    // so that the next message has a place after it.
    bob_rest.post(&room.rid, &unique("earlier"));
    wait_list(&rec, "the room unread", |l| {
        row_of(l, &room.rid).is_some_and(unread)
    });
    let (earlier, _) = open(&alice, &room.rid);
    let e = earlier.clone();
    assert_eq!(
        call("mark_read", async move { e.mark_read(false).await }),
        Ok(())
    );
    wait_list(&rec, "the room read", |l| {
        row_of(l, &room.rid).is_some_and(|r| !unread(r))
    });
    earlier.detach();
    bob_rest.post(&room.rid, &unique("first unread"));
    wait_list(&rec, "the room unread again", |l| {
        row_of(l, &room.rid).is_some_and(unread)
    });
    let (r, obs) = open(&alice, &room.rid);
    let t = wait_timeline(&obs, "the divider", |t| {
        !t.loading_before && t.unread_divider_id.is_some()
    });
    let first = t.unread_divider_id.clone().unwrap();
    r.set_visible(true);
    // Shown is not seen: still unread a moment later.
    std::thread::sleep(Duration::from_secs(1));
    let list = alice.room_list();
    assert!(
        row_of(&list, &room.rid).is_some_and(unread),
        "marked on show"
    );
    r.message_shown(first);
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

/// Proves, against the order the real server sends things in (the
/// subscription change of a plain message before the message itself), that
/// under the rule that waits for the first unread message a visible room
/// that is read and caught up is not marked when another user posts, until
/// the facade is told the new message was shown.
#[test]
fn live_new_message_in_a_visible_room_waits_for_its_report() {
    let Some(server) = server() else { return };
    let bob_rest = Rest::login(&server, "bob");
    let room = bob_rest.group("read-b-new", &["alice"]);
    let device = Device::new(&server, "live-read-b-new");
    device.rk.set_mark_read_on_open(false);
    let (alice, rec) = device.signed_in("alice");
    wait_list(&rec, "the room read in the list", |l| {
        row_of(l, &room.rid).is_some_and(|r| !unread(r))
    });
    // A last seen time first, as in the test above.
    let earlier = bob_rest.post(&room.rid, &unique("earlier"));
    wait_list(&rec, "the room unread", |l| {
        row_of(l, &room.rid).is_some_and(unread)
    });
    let (r, obs) = open(&alice, &room.rid);
    wait_timeline(&obs, "the earlier message", |t| {
        !t.loading_before && t.rows.iter().any(|m| m.id == earlier)
    });
    let e = r.clone();
    assert_eq!(
        call("mark_read", async move { e.mark_read(false).await }),
        Ok(())
    );
    wait_list(&rec, "the room read", |l| {
        row_of(l, &room.rid).is_some_and(|r| !unread(r))
    });
    r.set_visible(true);
    r.message_shown(earlier);
    let new = bob_rest.post(&room.rid, &unique("plain"));
    wait_timeline(&obs, "the new message", |t| {
        t.rows.iter().any(|m| m.id == new)
    });
    wait_list(&rec, "the room unread again", |l| {
        row_of(l, &room.rid).is_some_and(unread)
    });
    // Not reported, not seen: still unread a moment later.
    std::thread::sleep(Duration::from_secs(1));
    let list = alice.room_list();
    assert!(
        row_of(&list, &room.rid).is_some_and(unread),
        "marked without a report"
    );
    r.message_shown(new);
    wait_list(&rec, "the room read after the report", |l| {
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

/// Row (e) of the rule that waits for the first unread message, against
/// the real server: a visible room that is read and caught up; another user
/// posts a message and deletes it at once. Rocket.Chat keeps the alert of a
/// deleted message, so the room turns unread with nothing behind it: the
/// facade asks the server, which has nothing, and marks the room without
/// any report (its last seen time on the server passes the message).
#[test]
fn live_message_deleted_at_once_leaves_the_room_read() {
    let Some(server) = server() else { return };
    let bob_rest = Rest::login(&server, "bob");
    let room = bob_rest.group("read-b-deleted", &["alice"]);
    let device = Device::new(&server, "live-read-b-deleted");
    device.rk.set_mark_read_on_open(false);
    let (alice, rec) = device.signed_in("alice");
    wait_list(&rec, "the room read in the list", |l| {
        row_of(l, &room.rid).is_some_and(|r| !unread(r))
    });
    // A last seen time first, as in the tests above.
    let earlier = bob_rest.post(&room.rid, &unique("earlier"));
    wait_list(&rec, "the room unread", |l| {
        row_of(l, &room.rid).is_some_and(unread)
    });
    let (r, obs) = open(&alice, &room.rid);
    wait_timeline(&obs, "the earlier message", |t| {
        !t.loading_before && t.rows.iter().any(|m| m.id == earlier)
    });
    let e = r.clone();
    assert_eq!(
        call("mark_read", async move { e.mark_read(false).await }),
        Ok(())
    );
    wait_list(&rec, "the room read", |l| {
        row_of(l, &room.rid).is_some_and(|r| !unread(r))
    });
    r.set_visible(true);
    r.message_shown(earlier);
    let gone = block(
        "chat.sendMessage",
        bob_rest
            .0
            .send_message(&rocketchat::models::OutgoingMessage::new(
                &room.rid,
                unique("deleted at once"),
            )),
    )
    .unwrap_or_else(|e| panic!("chat.sendMessage: {e}"));
    block(
        "chat.delete",
        bob_rest.0.delete_message(&room.rid, &gone.id),
    )
    .unwrap_or_else(|e| panic!("chat.delete: {e}"));
    let sent = gone.ts.expect("the message's time").timestamp_millis();
    let uid = alice.state().me.expect("me").user_id;
    let alice_rest = device.rest_as(&alice.server_id(), &uid);
    poll_until("the server's subscription read past the message", || {
        let sub = block(
            "subscriptions.getOne",
            alice_rest.subscriptions_get_one(&room.rid),
        )
        .unwrap_or_else(|e| panic!("subscriptions.getOne: {e}"));
        sub.unread == 0 && !sub.alert && sub.ls.is_some_and(|ls| ls.timestamp_millis() >= sent)
    });
    wait_list(&rec, "the room read in the list", |l| {
        row_of(l, &room.rid).is_some_and(|r| !unread(r))
    });
    let t = r.snapshot();
    assert!(
        t.rows.iter().all(|m| m.id != gone.id),
        "the deleted message shown"
    );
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

/// A Keycloak OAuth browser run of `kcuser` from `start`; prints the steps'
/// shapes and returns the link the app gets: in the legacy flow the one the
/// server hands back, in the modern flow the one the web app's script opens
/// on the page the login ends on ([`Browser::web_app_oauth_link`]).
fn oauth_link(server: &str, what: &str, start: &str, modern: bool) -> String {
    let (start, srv) = (start.to_owned(), server.to_owned());
    let (end, steps) = block("the OAuth browser", async move {
        let mut browser = Browser::for_server(&srv);
        match browser.keycloak_login(&start).await {
            (OAuthEnd::Link(link), steps) => (Ok(link), steps),
            // Redeemed (a login token made) only where the test goes on to
            // revoke it: in the modern flow, on its last page.
            (OAuthEnd::Page(page), steps) => {
                let link = if modern {
                    browser.web_app_oauth_link(&page).await
                } else {
                    None
                };
                (Err((page, link)), steps)
            }
        }
    });
    eprintln!("keycloak: {what}:");
    for step in steps {
        eprintln!("  {step}");
    }
    match end {
        Ok(link) => {
            assert!(
                !modern,
                "the server handed a link back itself in the modern flow"
            );
            link
        }
        Err((page, link)) => {
            assert!(modern, "the legacy flow ended on a page without a link");
            let url = url::Url::parse(&page).unwrap();
            assert_eq!(url.path(), "/home", "the modern flow's last page");
            let login_client = url
                .query_pairs()
                .find(|(k, _)| k == "loginClient")
                .map(|(_, v)| v.into_owned());
            assert_eq!(login_client.as_deref(), Some("desktop"), "its loginClient");
            link.expect("the web app's link (a loginCode on the page)")
        }
    }
}

/// The user id and token of a Token link.
fn token_of(link: &str) -> (String, String) {
    match rocketchat::auth::parse_deep_link(link) {
        Some(rocketchat::auth::DeepLink::Auth(rocketchat::auth::AuthDeepLink::Token {
            user_id,
            token,
            ..
        })) => (user_id, token),
        _ => panic!("not a Token link"),
    }
}

/// Proves the whole browser login against the real server and Keycloak, in
/// whichever OAuth flow the server runs (`Accounts_OAuth_Use_Modern_Flow`,
/// cross-checked with the URL the facade opens): the facade's own URL is
/// accepted and the browser's return signs in through `handle_url`.
///
/// Legacy flow: the real `/_oauth` page's link signs in, and a link of
/// another browser run is not accepted. Modern flow (`dev/setup-modern-flow.sh`;
/// always from Rocket.Chat 9.0): the login ends on the web app's page, whose
/// script redeems a one-time code for a login token and opens a Token link
/// (played here, see [`Browser::web_app_oauth_link`]); that link always
/// needs the confirmation, never signs in directly. A refusal leaves the
/// account signed out and the link's token valid; any Token link reaches the
/// confirmation while a modern login is pending (it carries no nonce), a
/// second one cancels the login, and a link naming another user shows that
/// user; a link whose lookup the server refuses ends the browser login, and
/// the login's own link is then `Ignored`. Every login token made here is
/// revoked at the end.
///
/// A modern run makes 10 requests to `/oauth` and `/_oauth` and 5
/// `loginCode.redeem`, each limited to 10 a minute per address while
/// `API_Enable_Rate_Limiter` is on (off on the dev server): against a server
/// with the limiter, a second run within a minute fails.
#[test]
fn live_keycloak_browser_login() {
    let Some(server) = server() else { return };
    if let Err(why) = keycloak_ready(&server) {
        eprintln!("\n*** SKIPPED: live Keycloak login: {why} ***\n");
        return;
    }
    let modern = modern_flow(&server);
    eprintln!("keycloak: Accounts_OAuth_Use_Modern_Flow is {modern}");
    let device = Device::new(&server, "live-kc");
    let info = device.probe(&server).unwrap().info();
    let listed = info
        .login
        .services
        .iter()
        .find(|s| s.name == "keycloak")
        .expect("the probe lists keycloak");
    eprintln!(
        "keycloak: the probe lists {:?} ({:?}, {:?})",
        listed.name, listed.kind, listed.label
    );
    let (account, rec) = device.add();
    let sid = account.server_id();
    wait_state(&rec, "the login options", |s| {
        s.login
            .as_ref()
            .and_then(|l| l.options.as_ref())
            .is_some_and(|o| o.services.iter().any(|s| s.name == "keycloak"))
    });
    let begin = || {
        let a = account.clone();
        call("begin_browser_login", async move {
            a.begin_browser_login(Some("keycloak".into())).await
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

    // "Sign in with browser": the server's web app, which opens the Token
    // link by script after its own sign-in (`useShareSessionWithOtherClients`);
    // over HTTP the run ends on that page.
    let a = account.clone();
    let web = call("begin_browser_login", async move {
        a.begin_browser_login(None).await
    })
    .unwrap();
    assert!(
        web.url == format!("{server}/home?loginClient=desktop"),
        "not the web app's URL: {}",
        url_shape(&web.url)
    );
    assert_eq!(web.completion, BrowserCompletion::DeepLink);
    let (end, steps) = block("the web app's browser", {
        let (url, srv) = (web.url.clone(), server.clone());
        async move {
            let (end, _, steps) = Browser::for_server(&srv).run(&url).await;
            (end, steps)
        }
    });
    eprintln!("keycloak: sign in with browser: {}", url_shape(&web.url));
    for step in steps {
        eprintln!("  {step}");
    }
    assert!(
        end == web.url,
        "the web app's page redirected to {}",
        url_shape(&end)
    );
    account.cancel_login();
    wait_seen(&rec, "BrowserLoginEnded after the cancel", |s| {
        (ended(s) == 1).then_some(())
    });

    let ended_before = ended(&rec.seen.lock().unwrap());
    let request = begin();
    assert_eq!(request.callback_scheme, "rocketchat");
    assert_eq!(request.completion, BrowserCompletion::DeepLink);
    eprintln!("keycloak: begin_browser_login: {}", url_shape(&request.url));
    if modern {
        // Shapes only: a legacy authorize URL carries the credential token.
        assert!(
            request.url == format!("{server}/oauth/keycloak?loginClient=desktop"),
            "not the modern OAuth URL: {}",
            url_shape(&request.url)
        );
    } else {
        assert!(
            request.url.starts_with(&keycloak()),
            "not Keycloak's authorize URL"
        );
    }
    let link = oauth_link(&server, "the account's browser run", &request.url, modern);
    let _own = modern.then(|| {
        let (uid, token) = token_of(&link);
        Revoke {
            server: server.clone(),
            uid,
            token,
        }
    });

    let outcome = handle(&link).unwrap();
    eprintln!("keycloak: the link gave {}", outcome_kind(&outcome));
    match outcome {
        LinkOutcome::Login {
            server_id,
            outcome: LoginOutcome::SignedIn,
        } if !modern => assert_eq!(server_id, sid),
        LinkOutcome::ConfirmAccount { confirmation } => {
            assert_eq!(confirmation.server_id, sid);
            assert_eq!(confirmation.username.as_deref(), Some("kcuser"));
            let state = account.state();
            assert_eq!(state.phase, AccountPhase::SignedOut { reason: None });
            assert!(state.login.as_ref().is_some_and(|l| l.browser.is_some()));
            assert_eq!(
                state.login.and_then(|l| l.confirmation).map(|c| c.id),
                Some(confirmation.id)
            );
            assert!(device.tokens(&sid).is_empty(), "a token is stored");
            // The same link while its confirmation waits.
            let again = handle(&link);
            eprintln!(
                "keycloak: the same link while its confirmation waits gave {:?}",
                again.as_ref().map(outcome_kind)
            );
            assert_eq!(again, Ok(LinkOutcome::Ignored));
            assert_eq!(confirm(confirmation.id, true), Ok(LoginOutcome::SignedIn));
        }
        other => panic!("unexpected outcome: {}", outcome_kind(&other)),
    }
    let state = wait_loaded(&rec);
    assert_eq!(
        state.me.as_ref().and_then(|m| m.username.as_deref()),
        Some("kcuser")
    );
    wait_seen(&rec, "BrowserLoginEnded after the sign-in", |s| {
        (ended(s) > ended_before).then_some(())
    });
    if modern {
        // Signed in with the link's own token.
        let (uid, token) = token_of(&link);
        assert!(
            device.token(&sid, &uid) == Some(token),
            "not the link's token"
        );
    }
    eprintln!(
        "keycloak: notices up to the sign-in: {:?}",
        rec.seen.lock().unwrap().notices
    );
    // The same link after the sign-in.
    assert_eq!(handle(&link), Ok(LinkOutcome::Ignored));
    assert_eq!(logout(&account), Ok(()));
    if modern {
        let (uid, token) = token_of(&link);
        assert_eq!(
            me_status(&server, &uid, &token),
            401,
            "the token outlived the logout"
        );
    }

    if modern {
        let modern_url = || {
            rocketchat::auth::modern_oauth_url(
                &rocketchat::ServerUrl::parse(&server).unwrap(),
                "keycloak",
            )
        };
        let revoke = |link: &str| {
            let (uid, token) = token_of(link);
            Revoke {
                server: server.clone(),
                uid,
                token,
            }
        };

        // Refused: signed out, the browser login ends, the link's token
        // stays valid on the server (the facade does not revoke it).
        let ended_before = ended(&rec.seen.lock().unwrap());
        let request = begin();
        let refused = oauth_link(&server, "a run to refuse", &request.url, true);
        let _refused = revoke(&refused);
        let LinkOutcome::ConfirmAccount { confirmation } = handle(&refused).unwrap() else {
            panic!("the link to refuse: no confirmation");
        };
        assert_eq!(confirm(confirmation.id, false), Err(FfiError::Cancelled));
        let state = account.state();
        assert_eq!(state.phase, AccountPhase::SignedOut { reason: None });
        assert!(
            state
                .login
                .is_some_and(|l| l.browser.is_none() && l.confirmation.is_none())
        );
        wait_seen(&rec, "BrowserLoginEnded after the refusal", |s| {
            (ended(s) > ended_before).then_some(())
        });
        assert!(device.tokens(&sid).is_empty(), "a token is stored");
        let (uid, token) = token_of(&refused);
        let status = me_status(&server, &uid, &token);
        eprintln!("keycloak: GET me with a refused link's token: {status}");
        assert_eq!(status, 200);
        assert_eq!(handle(&refused), Ok(LinkOutcome::Ignored));

        // A link from a separate browser run nobody of this account asked for.
        let foreign = oauth_link(&server, "a foreign run", &modern_url(), true);
        let _foreign = revoke(&foreign);
        // Signed out, no browser login pending.
        assert_eq!(handle(&foreign), Ok(LinkOutcome::Ignored));
        // A modern login of this account is pending: a Token link cannot be
        // matched to it, so it reaches the confirmation, and a second one
        // cancels the login.
        let ended_before = ended(&rec.seen.lock().unwrap());
        begin();
        let outcome = handle(&foreign).unwrap();
        eprintln!(
            "keycloak: a foreign link while pending gave {}",
            outcome_kind(&outcome)
        );
        let LinkOutcome::ConfirmAccount { confirmation } = outcome else {
            panic!("unexpected outcome: {}", outcome_kind(&outcome));
        };
        assert_eq!(confirmation.username.as_deref(), Some("kcuser"));
        assert_eq!(
            account.state().phase,
            AccountPhase::SignedOut { reason: None }
        );
        let second = oauth_link(&server, "another foreign run", &modern_url(), true);
        let _second = revoke(&second);
        let outcome = handle(&second).unwrap();
        eprintln!("keycloak: a second link gave {}", outcome_kind(&outcome));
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

        // A link naming another user: alice's own login token, as the web
        // app of a browser signed in as alice would hand it over. The
        // confirmation shows alice.
        let alice = Rest::login(&server, "alice");
        let alice_creds = alice.0.credentials().unwrap();
        let alice_link = format!(
            "rocketchat://auth?host={server}&token={}&userId={}",
            alice_creds.auth_token, alice_creds.user_id
        );
        begin();
        let outcome = handle(&alice_link).unwrap();
        eprintln!("keycloak: alice's link gave {}", outcome_kind(&outcome));
        let LinkOutcome::ConfirmAccount { confirmation } = outcome else {
            panic!("unexpected outcome: {}", outcome_kind(&outcome));
        };
        assert_eq!(confirmation.username.as_deref(), Some("alice"));
        assert_eq!(confirm(confirmation.id, false), Err(FfiError::Cancelled));
        // A link whose user id and token belong to different users: the
        // server refuses the lookup.
        let (kc_uid, _) = token_of(&second);
        let mixed = format!(
            "rocketchat://auth?host={server}&token={}&userId={kc_uid}",
            alice_creds.auth_token
        );
        let request = begin();
        let outcome = handle(&mixed);
        eprintln!(
            "keycloak: a link with kcuser's id and alice's token gave {:?}",
            outcome.as_ref().map(outcome_kind)
        );
        assert!(
            matches!(outcome, Err(FfiError::Unauthorized { .. })),
            "the mixed link was not refused"
        );
        // The refused lookup ended the browser login.
        let state = account.state();
        assert_eq!(state.phase, AccountPhase::SignedOut { reason: None });
        assert!(state.login.as_ref().is_some_and(|l| l.browser.is_none()));
        // The login's own link after the refused one: nothing waits for it.
        let own = oauth_link(&server, "the pending login's own run", &request.url, true);
        let _own_late = revoke(&own);
        let outcome = handle(&own);
        eprintln!(
            "keycloak: the login's own link after the mixed one gave {:?}",
            outcome.as_ref().map(outcome_kind)
        );
        assert_eq!(outcome, Ok(LinkOutcome::Ignored));
        let state = account.state();
        assert_eq!(state.phase, AccountPhase::SignedOut { reason: None });
        assert!(state.login.is_some_and(|l| l.browser.is_none()));
        assert!(device.tokens(&sid).is_empty(), "a token is stored");
        eprintln!(
            "keycloak: all notices: {:?}",
            rec.seen.lock().unwrap().notices
        );
        return;
    }

    // Legacy flow: a link from a separate browser run nobody of this
    // account asked for.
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
    let foreign_link = oauth_link(&server, "a foreign run", &foreign.url, false);
    // Signed out, no browser login pending.
    assert_eq!(handle(&foreign_link), Ok(LinkOutcome::Ignored));
    // A browser login of this account is pending, for another run.
    begin();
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
fn saml_run(server: &str, what: &str, start: &str) -> String {
    let (start, srv) = (start.to_owned(), server.to_owned());
    let (end, steps) = block("the SAML browser", async move {
        Browser::for_server(&srv).saml_login(&start).await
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
    let page = saml_run(&server, "the account's browser run", &request.url);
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
    let foreign_link = saml_link(
        &server,
        &saml_run(&server, "a foreign run", &foreign()),
        modern,
    );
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
        &saml_run(&server, "the account's second run", &request.url),
        modern,
    );
    let other = saml_link(
        &server,
        &saml_run(&server, "another foreign run", &foreign()),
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

/// A room named `f1-` and a random suffix (the F1 slice's rooms).
fn f1_room(rest: &Rest, members: &[&str]) -> RoomGuard {
    rest.group_named(
        format!("f1-{}", rocketchat::ids::random_id_len(10).to_lowercase()),
        members,
    )
}

/// Proves the quote reply against the real server: the facade's permalink
/// is one the server turns into a quote attachment of the quoted message,
/// whose id the row gives back, and the link line is not in the row's text.
#[test]
fn live_quote_reply() {
    let Some(server) = server() else { return };
    let alice_rest = Rest::login(&server, "alice");
    let bob_rest = Rest::login(&server, "bob");
    let room = f1_room(&alice_rest, &["bob"]);
    let quoted = bob_rest.post(&room.rid, "the plan is *ready*");
    let device = Device::new(&server, "live-quote");
    let (alice, _rec) = device.signed_in("alice");
    let (alice_room, obs) = open(&alice, &room.rid);
    wait_timeline(&obs, "the quoted message", |t| {
        t.first_page_loaded && t.rows.iter().any(|r| r.id == quoted)
    });
    let (r, q) = (alice_room.clone(), quoted.clone());
    let id = call("send", async move {
        r.send(
            "agreed".into(),
            rustket_ffi::SendOptions {
                quoting: vec![q],
                ..Default::default()
            },
        )
        .await
    })
    .unwrap();
    let t =
        wait_timeline(&obs, "the quote reply with its quote", |t| {
            t.rows.iter().any(|r| {
                r.id == id && r.delivery == Delivery::Sent && r.attachments.iter().any(|a| {
                    matches!(&a.content, rustket_ffi::AttachmentContent::Quote { message_id, .. }
                        if message_id.as_deref() == Some(quoted.as_str()))
                })
            })
        });
    let row = t.rows.iter().find(|r| r.id == id).unwrap();
    assert_eq!(text(row).as_deref(), Some("agreed"));
    let rustket_ffi::AttachmentContent::Quote { author, .. } = &row.attachments[0].content else {
        panic!("{:?}", row.attachments)
    };
    assert_eq!(author, "bob");
    // What the server stored: the link line, then the text.
    let stored = block("chat.getMessage", alice_rest.0.get_message(&id)).unwrap();
    assert!(
        stored.msg.starts_with("[ ](") && stored.msg.ends_with(&format!("?msg={quoted})\nagreed")),
        "{}",
        stored.msg
    );
    // A command is refused there too, and nothing is posted.
    let r = alice_room.clone();
    assert_eq!(
        call("send", async move {
            r.send("/leave".into(), Default::default()).await
        }),
        Err(FfiError::Refused {
            refusal: rustket_ffi::Refusal::CommandNotSent
        })
    );
    assert_eq!(logout(&alice), Ok(()));
}

/// A 40×30 red PNG.
const PNG: [u8; 100] = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x28, 0x00, 0x00, 0x00, 0x1e, 0x08, 0x02, 0x00, 0x00, 0x00, 0xd1, 0xbf, 0xcb,
    0x8a, 0x00, 0x00, 0x00, 0x2b, 0x49, 0x44, 0x41, 0x54, 0x78, 0xda, 0xed, 0xcd, 0x31, 0x0d, 0x00,
    0x00, 0x08, 0x03, 0xb0, 0x29, 0x99, 0x7f, 0x29, 0xc8, 0x42, 0x06, 0x1c, 0x4d, 0xfa, 0x37, 0xd3,
    0x9e, 0x88, 0x58, 0x2c, 0x16, 0x8b, 0xc5, 0x62, 0xb1, 0x58, 0x2c, 0x16, 0x8b, 0xff, 0xc6, 0x0b,
    0xe4, 0xd9, 0xc2, 0xfd, 0xbb, 0xfd, 0x12, 0x80, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44,
    0xae, 0x42, 0x60, 0x82,
];

/// Proves the image record against the real server: an upload (made over
/// REST, the facade cannot upload yet) reads back as an `Image` with the
/// server's thumbnail size, type, name and caption, and its addresses load
/// with `fetch_asset`.
#[test]
fn live_image_message_read_back() {
    let Some(server) = server() else { return };
    let alice_rest = Rest::login(&server, "alice");
    let room = f1_room(&alice_rest, &[]);
    let upload = rocketchat::rest::UploadRequest {
        description: Some("a red box".into()),
        ..rocketchat::rest::UploadRequest::new("red box.png", "image/png", PNG.to_vec())
    };
    let sent = block("upload", alice_rest.0.upload_file(&room.rid, upload)).unwrap();
    let device = Device::new(&server, "live-image");
    let (alice, _rec) = device.signed_in("alice");
    let (_room, obs) = open(&alice, &room.rid);
    let t = wait_timeline(&obs, "the picture", |t| {
        t.rows
            .iter()
            .any(|r| r.id == sent.id && !r.attachments.is_empty())
    });
    let row = t.rows.iter().find(|r| r.id == sent.id).unwrap();
    let rustket_ffi::AttachmentContent::Image {
        url,
        full_url,
        width,
        height,
        mime,
        size,
        name,
        caption,
    } = &row.attachments[0].content
    else {
        panic!("{:?}", row.attachments)
    };
    assert_eq!((*width, *height), (Some(40), Some(30)));
    assert_eq!(mime.as_deref(), Some("image/png"));
    assert!(size.is_some());
    assert_eq!(name.as_deref(), Some("red box.png"));
    let caption: String = caption
        .as_ref()
        .unwrap()
        .blocks
        .iter()
        .flat_map(|b| &b.spans)
        .map(|s| s.text.as_str())
        .collect();
    assert_eq!(caption, "a red box");
    for u in [url, full_url] {
        assert!(u.starts_with(&server), "{u}");
        let (a, u) = (alice.clone(), u.clone());
        let asset = call("fetch_asset", async move { a.fetch_asset(u).await }).unwrap();
        assert!(asset.bytes.starts_with(b"\x89PNG"), "{:?}", asset);
        assert_eq!(asset.content_type.as_deref(), Some("image/png"));
    }
    assert_eq!(logout(&alice), Ok(()));
}

/// A room named `f2-` and a random suffix (the F2 slice's rooms).
fn f2_room(rest: &Rest, members: &[&str]) -> RoomGuard {
    rest.group_named(
        format!("f2-{}", rocketchat::ids::random_id_len(10).to_lowercase()),
        members,
    )
}

/// Proves reactions against the real server: a reaction set from the facade
/// is the server's (`chat.getMessage` reads it back under the picker's key),
/// setting it again changes nothing, and removing it (twice) leaves none;
/// the row shows each state when the call answers, and who reacted lists the
/// user.
#[test]
fn live_reaction_set_and_removed() {
    let Some(server) = server() else { return };
    let alice_rest = Rest::login(&server, "alice");
    let bob_rest = Rest::login(&server, "bob");
    let room = f2_room(&alice_rest, &["bob"]);
    let id = bob_rest.post(&room.rid, "react to this");
    let device = Device::new(&server, "live-react");
    let (alice, _rec) = device.signed_in("alice");
    let (alice_room, obs) = open(&alice, &room.rid);
    wait_timeline(&obs, "bob's message", |t| t.rows.iter().any(|r| r.id == id));
    let react = |on: bool| {
        let (r, id) = (alice_room.clone(), id.clone());
        call("react", async move { r.react(id, "👍".into(), on).await })
    };
    let stored = || {
        block("chat.getMessage", alice_rest.0.get_message(&id))
            .unwrap()
            .reactions
            .unwrap_or_default()
    };
    let mine = |r: &rustket_ffi::TimelineSnapshot| {
        r.rows
            .iter()
            .find(|row| row.id == id)
            .map(|row| {
                row.reactions
                    .iter()
                    .map(|x| (x.key.clone(), x.count, x.mine))
                    .collect::<Vec<_>>()
            })
            .unwrap()
    };
    for _ in 0..2 {
        assert_eq!(react(true), Ok(()));
        assert_eq!(
            mine(&alice_room.snapshot()),
            [(":thumbsup:".to_owned(), 1, true)]
        );
        let s = stored();
        assert_eq!(s.len(), 1, "{s:?}");
        assert_eq!(s[":thumbsup:"].usernames, ["alice"]);
    }
    let (r, i) = (alice_room.clone(), id.clone());
    let who = call("who_reacted", async move { r.who_reacted(i).await }).unwrap();
    assert_eq!(who.reactions.len(), 1);
    assert_eq!(who.reactions[0].users[0].username, "alice");
    for _ in 0..2 {
        assert_eq!(react(false), Ok(()));
        assert!(mine(&alice_room.snapshot()).is_empty());
        assert!(stored().is_empty());
    }
    assert_eq!(logout(&alice), Ok(()));
}

/// Proves edit and delete against the real server: the edited text is what
/// the server stores and the row shows it, edited, when the call answers; a
/// command is not posted by way of an edit; a deleted message is gone from
/// the server and from the timeline when the call answers; the link is the
/// room's group link of the message.
#[test]
fn live_message_edited_and_deleted() {
    let Some(server) = server() else { return };
    let alice_rest = Rest::login(&server, "alice");
    let room = f2_room(&alice_rest, &[]);
    let id = alice_rest.post(&room.rid, "first words");
    let device = Device::new(&server, "live-edit");
    let (alice, _rec) = device.signed_in("alice");
    let (alice_room, obs) = open(&alice, &room.rid);
    wait_timeline(&obs, "alice's message", |t| {
        t.rows.iter().any(|r| r.id == id)
    });
    let (r, i) = (alice_room.clone(), id.clone());
    let actions = call("message_actions", async move { r.message_actions(i).await }).unwrap();
    assert!(
        actions.contains(&rustket_ffi::MessageAction::Edit),
        "{actions:?}"
    );
    assert!(
        actions.contains(&rustket_ffi::MessageAction::Delete),
        "{actions:?}"
    );
    let (r, i) = (alice_room.clone(), id.clone());
    let source = call("edit_source", async move { r.edit_source(i).await }).unwrap();
    assert_eq!(source, "first words");
    let edit = |text: &str| {
        let (r, i, t) = (alice_room.clone(), id.clone(), text.to_owned());
        call("edit", async move { r.edit(i, t).await })
    };
    assert_eq!(
        edit("/leave"),
        Err(FfiError::Refused {
            refusal: rustket_ffi::Refusal::CommandNotSent
        })
    );
    assert_eq!(edit("second words"), Ok(()));
    let t = alice_room.snapshot();
    let row = t.rows.iter().find(|r| r.id == id).unwrap();
    assert!(row.edited);
    assert_eq!(text(row).as_deref(), Some("second words"));
    let stored = block("chat.getMessage", alice_rest.0.get_message(&id)).unwrap();
    assert_eq!(stored.msg, "second words");
    assert!(stored.edited_at.is_some());
    let (r, i) = (alice_room.clone(), id.clone());
    let link = call("message_link", async move { r.message_link(i).await }).unwrap();
    assert!(
        link.ends_with(&format!("/group/{}?msg={id}", room.name)),
        "{link}"
    );
    let (r, i) = (alice_room.clone(), id.clone());
    assert_eq!(
        call("delete_message", async move { r.delete_message(i).await }),
        Ok(())
    );
    let t = alice_room.snapshot();
    assert!(
        t.rows
            .iter()
            .find(|r| r.id == id)
            .is_none_or(|r| matches!(r.body, rustket_ffi::MessageBody::Removed)),
        "the deleted row"
    );
    match block("chat.getMessage", alice_rest.0.get_message(&id)) {
        Err(_) => {}
        Ok(m) => assert!(
            m.t.as_deref() == Some("rm") || m.hidden == Some(true),
            "{:?}",
            m.t
        ),
    }
    assert_eq!(logout(&alice), Ok(()));
}

// --- threads (F4) ----------------------------------------------------------------

fn f4_room(rest: &Rest, members: &[&str]) -> RoomGuard {
    rest.group_named(
        format!("f4-{}", rocketchat::ids::random_id_len(10).to_lowercase()),
        members,
    )
}

/// Posts `text` as a reply to thread `tmid` of `rid`; returns its id.
fn post_reply(rest: &Rest, rid: &str, tmid: &str, text: &str) -> String {
    let m = rocketchat::models::OutgoingMessage {
        tmid: Some(tmid.to_owned()),
        ..rocketchat::models::OutgoingMessage::new(rid, text)
    };
    block("chat.sendMessage", rest.0.send_message(&m))
        .unwrap_or_else(|e| panic!("chat.sendMessage: {e}"))
        .id
}

fn open_thread_live(
    account: &std::sync::Arc<rustket_ffi::Account>,
    rid: &str,
    id: &str,
) -> (
    std::sync::Arc<rustket_ffi::Room>,
    std::sync::Arc<support::rooms::RoomRec>,
) {
    let obs = support::rooms::RoomRec::new();
    let (a, rid, id, o) = (account.clone(), rid.to_owned(), id.to_owned(), obs.clone());
    let room = call(
        "open_thread",
        async move { a.open_thread(rid, id, o).await },
    )
    .unwrap();
    (room, obs)
}

/// Proves opening, paging and replying in a thread against the real
/// server: 60 replies come in pages of 50 and the rest, oldest first; a
/// reply with `also_to_room` reaches the thread, the room (with `tmid`) and
/// the server's thread.
#[test]
fn live_thread_open_page_reply() {
    let Some(server) = server() else { return };
    let alice_rest = Rest::login(&server, "alice");
    let bob_rest = Rest::login(&server, "bob");
    let room = f4_room(&alice_rest, &["bob"]);
    let parent = bob_rest.post(&room.rid, "f4 parent");
    let replies: Vec<String> = (0..60)
        .map(|i| post_reply(&bob_rest, &room.rid, &parent, &format!("f4 reply {i:02}")))
        .collect();
    let device = Device::new(&server, "live-thread");
    let (alice, rec) = device.signed_in("alice");
    wait_list(&rec, "the room in the list", |l| {
        row_of(l, &room.rid).is_some()
    });
    let (th, obs) = open_thread_live(&alice, &room.rid, &parent);
    assert_eq!(th.tmid().as_deref(), Some(parent.as_str()));
    let t = wait_timeline(&obs, "the first page", |t| {
        t.first_page_loaded && !t.loading_before
    });
    assert_eq!(t.rows.len(), 50);
    assert!(t.has_more_before);
    assert_eq!(
        t.thread.as_ref().unwrap().parent.as_ref().unwrap().id,
        parent
    );
    while older(&th).unwrap() {}
    let t = th.snapshot();
    let ids: Vec<&str> = t.rows.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, replies.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(t.thread.as_ref().unwrap().replies, 60);
    let (r, room_obs) = open(&alice, &room.rid);
    wait_timeline(&room_obs, "the room's first page", |t| t.first_page_loaded);
    let t2 = th.clone();
    let mine = call("send", async move {
        t2.send(
            "f4 alice also to the room".into(),
            rustket_ffi::SendOptions {
                also_to_room: true,
                ..Default::default()
            },
        )
        .await
    })
    .unwrap();
    wait_timeline(&obs, "the reply sent", |t| {
        t.rows
            .iter()
            .any(|r| r.id == mine && r.delivery == Delivery::Sent)
    });
    let rt = wait_timeline(&room_obs, "the reply in the room", |t| {
        t.rows.iter().any(|r| r.id == mine)
    });
    let row = rt.rows.iter().find(|r| r.id == mine).unwrap();
    assert_eq!(row.tmid.as_deref(), Some(parent.as_str()));
    assert_eq!(row.in_thread.as_deref(), Some("f4 parent"));
    let page = block(
        "chat.getThreadMessages",
        bob_rest.0.thread_messages_latest(&parent, 0, 5),
    )
    .unwrap();
    assert!(page.items.iter().any(|m| m.id == mine));
    drop(r);
    assert_eq!(logout(&alice), Ok(()));
}

/// Proves opening a thread by a reply's id: the handle is the parent's
/// thread and the reply is among its rows after paging.
#[test]
fn live_thread_by_reply_id() {
    let Some(server) = server() else { return };
    let alice_rest = Rest::login(&server, "alice");
    let bob_rest = Rest::login(&server, "bob");
    let room = f4_room(&alice_rest, &["bob"]);
    let parent = bob_rest.post(&room.rid, "f4 parent by reply");
    let replies: Vec<String> = (0..55)
        .map(|i| post_reply(&bob_rest, &room.rid, &parent, &format!("f4 r{i:02}")))
        .collect();
    let device = Device::new(&server, "live-thread-reply");
    let (alice, rec) = device.signed_in("alice");
    wait_list(&rec, "the room in the list", |l| {
        row_of(l, &room.rid).is_some()
    });
    let (th, obs) = open_thread_live(&alice, &room.rid, &replies[2]);
    assert_eq!(th.tmid().as_deref(), Some(parent.as_str()));
    wait_timeline(&obs, "the parent and the first page", |t| {
        t.first_page_loaded
            && t.thread
                .as_ref()
                .is_some_and(|i| i.parent.as_ref().is_some_and(|p| p.id == parent))
    });
    while !th.snapshot().rows.iter().any(|r| r.id == replies[2]) {
        assert!(older(&th).unwrap(), "the reply was never paged in");
    }
    assert_eq!(logout(&alice), Ok(()));
}

/// Proves the mark by call: bob's reply lists alice's thread as unread in
/// her room header; `mark_read` on the thread handle unlists it.
#[test]
fn live_thread_mark_by_call() {
    let Some(server) = server() else { return };
    let alice_rest = Rest::login(&server, "alice");
    let bob_rest = Rest::login(&server, "bob");
    let room = f4_room(&alice_rest, &["bob"]);
    let parent = alice_rest.post(&room.rid, "f4 alice's parent");
    let device = Device::new(&server, "live-thread-mark");
    let (alice, rec) = device.signed_in("alice");
    wait_list(&rec, "the room in the list", |l| {
        row_of(l, &room.rid).is_some()
    });
    let (r, room_obs) = open(&alice, &room.rid);
    wait_timeline(&room_obs, "the room's first page", |t| t.first_page_loaded);
    post_reply(&bob_rest, &room.rid, &parent, "f4 bob's reply");
    wait_timeline(&room_obs, "the thread listed unread", |t| {
        t.header.unread_threads.contains(&parent)
    });
    let (th, obs) = open_thread_live(&alice, &room.rid, &parent);
    wait_timeline(&obs, "the thread's page", |t| t.first_page_loaded);
    let t2 = th.clone();
    assert_eq!(
        call("mark_read", async move { t2.mark_read(false).await }),
        Ok(())
    );
    wait_timeline(&room_obs, "the thread unlisted", |t| {
        !t.header.unread_threads.contains(&parent)
    });
    drop((r, th));
    assert_eq!(logout(&alice), Ok(()));
}

// --- the thread read rule (threads, part two) ----------------------------------

fn t2_room(rest: &Rest, members: &[&str]) -> RoomGuard {
    rest.group_named(
        format!("t2-{}", rocketchat::ids::random_id_len(10).to_lowercase()),
        members,
    )
}

/// The server's `API_Embed` (public, read only).
fn api_embed(server: &str) -> bool {
    block("settings.public", async {
        let v: serde_json::Value = plain_http()
            .get(format!("{server}/api/v1/settings.public?_id=API_Embed"))
            .send()
            .await
            .ok()?
            .json()
            .await
            .ok()?;
        v["settings"][0]["value"].as_bool()
    })
    .expect("API_Embed in settings.public")
}

/// Proves the read rule against the real server: bob's reply lists alice's
/// thread; she shows the thread and reports its rows, and the facade marks
/// it by itself (the room header's thread mark goes).
#[test]
fn live_thread_read_mark() {
    let Some(server) = server() else { return };
    let alice_rest = Rest::login(&server, "alice");
    let bob_rest = Rest::login(&server, "bob");
    let room = t2_room(&alice_rest, &["bob"]);
    let parent = alice_rest.post(&room.rid, "t2 alice's parent");
    let device = Device::new(&server, "live-thread-read");
    let (alice, rec) = device.signed_in("alice");
    wait_list(&rec, "the room in the list", |l| {
        row_of(l, &room.rid).is_some()
    });
    let (r, room_obs) = open(&alice, &room.rid);
    wait_timeline(&room_obs, "the room's first page", |t| t.first_page_loaded);
    let reply = post_reply(&bob_rest, &room.rid, &parent, "t2 bob's reply");
    wait_timeline(&room_obs, "the thread unread", |t| {
        t.header.threads_unread.is_some()
    });
    let (th, obs) = open_thread_live(&alice, &room.rid, &parent);
    th.set_visible(true);
    let t = wait_timeline(&obs, "the reply in the thread", |t| {
        t.first_page_loaded && t.rows.iter().any(|r| r.id == reply)
    });
    th.message_shown(parent.clone());
    for row in &t.rows {
        th.message_shown(row.id.clone());
    }
    wait_timeline(&room_obs, "the thread read", |t| {
        t.header.threads_unread.is_none() && !t.header.unread_threads.contains(&parent)
    });
    drop((r, th));
    assert_eq!(logout(&alice), Ok(()));
}

/// Proves that a reply the server announces before it sends it (a link
/// whose preview it fetches first; RFC 5737 TEST-NET-1, never routed) is
/// not marked unseen: alice's thread is shown with its newest row
/// reported, and until bob's reply is in her thread and reported, every
/// room snapshot she gets keeps the thread unread. Passes at any speed;
/// prints how long the reply took.
#[test]
fn live_thread_reply_with_a_link() {
    let Some(server) = server() else { return };
    if !api_embed(&server) {
        eprintln!("API_Embed is off on this server: the delay is not exercised, skipped");
        return;
    }
    let alice_rest = Rest::login(&server, "alice");
    let bob_rest = Rest::login(&server, "bob");
    let room = t2_room(&alice_rest, &["bob"]);
    let parent = alice_rest.post(&room.rid, "t2 alice's parent, a link follows");
    let device = Device::new(&server, "live-thread-link");
    let (alice, rec) = device.signed_in("alice");
    wait_list(&rec, "the room in the list", |l| {
        row_of(l, &room.rid).is_some()
    });
    let (r, room_obs) = open(&alice, &room.rid);
    wait_timeline(&room_obs, "the room's first page", |t| t.first_page_loaded);
    let (th, obs) = open_thread_live(&alice, &room.rid, &parent);
    th.set_visible(true);
    wait_timeline(&obs, "the thread's first page", |t| t.first_page_loaded);
    th.message_shown(parent.clone());
    let suffix = rocketchat::ids::random_id_len(10).to_lowercase();
    let started = std::time::Instant::now();
    let reply = post_reply(
        &bob_rest,
        &room.rid,
        &parent,
        &format!("t2 see http://192.0.2.1/t2-{suffix}"),
    );
    let sent = started.elapsed();
    wait_timeline(&room_obs, "the thread unread", |t| {
        t.header.threads_unread.is_some()
    });
    let first_unread = room_obs
        .seen
        .lock()
        .unwrap()
        .timelines
        .iter()
        .rposition(|t| t.header.threads_unread.is_none())
        .map_or(0, |i| i + 1);
    let t = wait_timeline(&obs, "the reply in the thread", |t| {
        t.rows.iter().any(|r| r.id == reply)
    });
    let arrived = started.elapsed();
    eprintln!("the reply was sent after {sent:?} and reached the thread after {arrived:?}");
    // Not reported yet: the thread stays unread.
    std::thread::sleep(std::time::Duration::from_millis(500));
    {
        let seen = room_obs.seen.lock().unwrap();
        assert!(
            seen.timelines[first_unread..]
                .iter()
                .all(|t| t.header.threads_unread.is_some()),
            "the thread was marked before its reply was reported"
        );
    }
    for row in &t.rows {
        th.message_shown(row.id.clone());
    }
    wait_timeline(&room_obs, "the thread read", |t| {
        t.header.threads_unread.is_none()
    });
    drop((r, th));
    assert_eq!(logout(&alice), Ok(()));
}

// --- following and the thread list (threads, part two) --------------------------

/// The ids of the threads the server lists for `rest`'s user in `rid`.
fn server_threads(rest: &Rest, rid: &str, kind: Option<&str>) -> Vec<String> {
    let mut ids: Vec<String> = block(
        "chat.getThreadsList",
        rest.0.threads_list(rid, kind, None, 0, 25),
    )
    .unwrap_or_else(|e| panic!("chat.getThreadsList: {e}"))
    .items
    .into_iter()
    .map(|m| m.id)
    .collect();
    ids.sort();
    ids
}

fn list_ids_sorted(l: &rustket_ffi::ThreadListSnapshot) -> Vec<String> {
    let mut ids: Vec<String> = l.rows.iter().map(|r| r.id.clone()).collect();
    ids.sort();
    ids
}

fn follow_live(
    room: &std::sync::Arc<rustket_ffi::Room>,
    id: &str,
    on: bool,
) -> Result<(), FfiError> {
    let (r, id) = (room.clone(), id.to_owned());
    call(
        "follow_thread",
        async move { r.follow_thread(id, on).await },
    )
}

fn summary_following(
    t: &rustket_ffi::TimelineSnapshot,
    id: &str,
) -> Option<rustket_ffi::FollowState> {
    t.rows
        .iter()
        .find(|r| r.id == id)
        .and_then(|r| r.thread.as_ref())
        .map(|s| s.following)
}

/// Proves following against the real server: alice follows and unfollows
/// bob's thread, from the room and from a thread list; each call returns
/// with her room row (and the list row) showing the server's new state, and
/// the server agrees.
#[test]
fn live_thread_follow() {
    use rustket_ffi::FollowState::{Following, NotFollowing};
    let Some(server) = server() else { return };
    let alice_rest = Rest::login(&server, "alice");
    let bob_rest = Rest::login(&server, "bob");
    let room = t2_room(&alice_rest, &["bob"]);
    let parent = bob_rest.post(&room.rid, "t2 bob's parent");
    post_reply(&bob_rest, &room.rid, &parent, "t2 bob's reply");
    let device = Device::new(&server, "live-thread-follow");
    let (alice, rec) = device.signed_in("alice");
    wait_list(&rec, "the room in the list", |l| {
        row_of(l, &room.rid).is_some()
    });
    let (r, room_obs) = open(&alice, &room.rid);
    wait_timeline(&room_obs, "the parent's summary", |t| {
        summary_following(t, &parent) == Some(NotFollowing)
    });
    assert_eq!(follow_live(&r, &parent, true), Ok(()));
    assert_eq!(summary_following(&r.snapshot(), &parent), Some(Following));
    assert_eq!(
        server_threads(&alice_rest, &room.rid, Some("following")),
        std::slice::from_ref(&parent)
    );
    assert_eq!(follow_live(&r, &parent, false), Ok(()));
    assert_eq!(
        summary_following(&r.snapshot(), &parent),
        Some(NotFollowing)
    );
    assert!(server_threads(&alice_rest, &room.rid, Some("following")).is_empty());
    // From a thread list.
    let obs = support::rooms::ListRec::new();
    let (rr, o) = (r.clone(), obs.clone());
    let list = call("thread_list", async move {
        rr.thread_list(rustket_ffi::ThreadFilter::All, String::new(), o)
            .await
    })
    .unwrap();
    obs.wait_list("the list", |l| l.rows.len() == 1);
    let (l, p) = (list.clone(), parent.clone());
    assert_eq!(
        call(
            "follow_thread",
            async move { l.follow_thread(p, true).await }
        ),
        Ok(())
    );
    let row = list.snapshot().unwrap().rows[0].clone();
    assert_eq!(row.following, Following);
    assert_eq!(row.follower_count, 2);
    assert_eq!(summary_following(&r.snapshot(), &parent), Some(Following));
    drop((list, r));
    assert_eq!(logout(&alice), Ok(()));
}

/// Proves the thread list's filters and search against the real server:
/// three threads of bob's, one followed by alice and one that mentions her
/// (which makes her a follower with an unread thread); All lists three,
/// Following and Unread what the server lists for her, a search for a word
/// of one parent lists that one.
#[test]
fn live_thread_list_filters() {
    use rustket_ffi::ThreadFilter::{All, Following, Unread};
    let Some(server) = server() else { return };
    let alice_rest = Rest::login(&server, "alice");
    let bob_rest = Rest::login(&server, "bob");
    let room = t2_room(&alice_rest, &["bob"]);
    let word = format!("w{}", rocketchat::ids::random_id_len(8).to_lowercase());
    let a = bob_rest.post(&room.rid, &format!("t2 first parent {word}"));
    let b = bob_rest.post(&room.rid, "t2 second parent");
    let c = bob_rest.post(&room.rid, "t2 third parent");
    for p in [&a, &b, &c] {
        post_reply(&bob_rest, &room.rid, p, "t2 a reply");
    }
    block("chat.followMessage", alice_rest.0.follow_message(&b))
        .unwrap_or_else(|e| panic!("chat.followMessage: {e}"));
    post_reply(&bob_rest, &room.rid, &c, "t2 @alice have a look");
    let following = server_threads(&alice_rest, &room.rid, Some("following"));
    let unread = server_threads(&alice_rest, &room.rid, Some("unread"));
    assert!(following.contains(&b), "{following:?}");
    assert!(unread.contains(&c), "{unread:?}");
    let device = Device::new(&server, "live-thread-list");
    let (alice, rec) = device.signed_in("alice");
    wait_list(&rec, "the room in the list", |l| {
        row_of(l, &room.rid).is_some()
    });
    let (r, _room_obs) = open(&alice, &room.rid);
    let list = |filter, text: &str| {
        let obs = support::rooms::ListRec::new();
        let (rr, o, text) = (r.clone(), obs.clone(), text.to_owned());
        let l = call("thread_list", async move {
            rr.thread_list(filter, text, o).await
        })
        .unwrap();
        let snap = obs.wait_list("the list", |l| !l.loading);
        assert_eq!(snap.error, None);
        (l, obs, snap)
    };
    let (_all, _, s) = list(All, "");
    let mut all = vec![a.clone(), b.clone(), c.clone()];
    all.sort();
    assert_eq!(list_ids_sorted(&s), all);
    assert_eq!(s.total, 3);
    let (_f, _, s) = list(Following, "");
    assert_eq!(list_ids_sorted(&s), following);
    let (_u, obs, s) = list(Unread, "");
    assert_eq!(list_ids_sorted(&s), unread);
    // The mark comes with alice's subscription.
    obs.wait_list("the mention's mark", |l| {
        l.rows.iter().any(|row| row.id == c && row.unread.is_some())
    });
    let (_s, _, s) = list(All, &word.to_uppercase());
    assert_eq!(list_ids_sorted(&s), std::slice::from_ref(&a));
    drop(r);
    assert_eq!(logout(&alice), Ok(()));
}
