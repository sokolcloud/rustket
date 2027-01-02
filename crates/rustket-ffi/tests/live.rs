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

use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustket_ffi::{
    AccountNotice, AccountPhase, AccountSnapshot, AuthRejection, BrowserCompletion, Delivery,
    FfiError, LinkOutcome, LoginOutcome, LoginServiceKind, PresenceStatus, QuickNote, QuickRead,
    TwoFactorMethod, UserRef,
};
use support::account::{Seen, online};
use support::live::*;
use support::rooms::shown;

const SEEDED: [&str; 3] = ["general", "dev-public", "dev-private"];

/// The whole file of a download.
async fn file_of(d: rocketchat::rest::Download) -> rocketchat::Result<Vec<u8>> {
    futures::TryStreamExt::try_fold(d.stream(), Vec::new(), |mut all, chunk| async move {
        all.extend_from_slice(&chunk);
        Ok(all)
    })
    .await
}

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

/// Proves that a suspension tells the real server "away" before it closes
/// the session: Rocket.Chat keeps a connection closed without a DDP
/// `disconnect` for 15 s and meanwhile holds a push for 120 s while the
/// user's connections say online (`statusConnection`), but not while they
/// say away. The resumed session is online again by itself. A throwaway
/// user, so that no other device of the user keeps the status online. The
/// app waits only 0.7 s for the answer, so a suspension a slow server did
/// not answer is repeated.
#[test]
fn live_suspend_says_away() {
    let Some(server) = server() else { return };
    let password = format!("Away-{}-pw#7a", rocketchat::ids::random_id_len(6));
    let user = UserGuard::create(&server, &unique("away").to_lowercase(), &password);
    let admin = Rest::login(&server, "admin");
    let connection = || {
        let (c, id) = (admin.0.clone(), user.id.clone());
        block("users.info", async move {
            c.users_info(rocketchat::rest::UserLookup::Id(&id)).await
        })
        .unwrap()
        .status_connection
    };
    let device = Device::new(&server, "live-away");
    let (account, rec) = device.add();
    assert_eq!(
        login(&account, &user.username, &password),
        Ok(LoginOutcome::SignedIn)
    );
    // Said only by a session that knows itself online.
    let own_online = |s: &AccountSnapshot| {
        online(s)
            && s.me
                .as_ref()
                .is_some_and(|me| me.status == PresenceStatus::Online)
    };
    let mut away = false;
    for round in 0.. {
        wait_state(&rec, "online", own_online);
        poll_until("online on the server", || {
            connection().as_deref() == Some("online")
        });
        if away {
            break;
        }
        assert!(round < 5, "never away on the server");
        let rk = device.rk.clone();
        call("suspend", async move { rk.suspend().await }).unwrap();
        // Without the away the server says online here for 15 s, then
        // offline.
        poll_until("away or offline on the server", || {
            let now = connection();
            away = now.as_deref() == Some("away");
            away || now.as_deref() == Some("offline")
        });
        device.rk.resume();
    }
    assert_eq!(logout(&account), Ok(()));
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

/// The way to the dev server, which a test can cut.
struct Relay {
    url: String,
    /// The connections; `None` while it is cut.
    open: Arc<Mutex<Option<Vec<TcpStream>>>>,
}

impl Relay {
    fn start(server: &str) -> Self {
        let to = server
            .strip_prefix("http://")
            .expect("plain http")
            .to_owned();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let open = Arc::new(Mutex::new(Some(Vec::new())));
        let conns = open.clone();
        std::thread::spawn(move || {
            for from in listener.incoming().map_while(Result::ok) {
                let mut conns = conns.lock().unwrap();
                let Some(conns) = conns.as_mut() else {
                    continue;
                };
                let Ok(to) = TcpStream::connect(&to) else {
                    continue;
                };
                for (mut a, mut b) in [(&from, &to), (&to, &from)]
                    .map(|(a, b)| (a.try_clone().unwrap(), b.try_clone().unwrap()))
                {
                    std::thread::spawn(move || {
                        let _ = std::io::copy(&mut a, &mut b);
                        let _ = b.shutdown(Shutdown::Both);
                    });
                }
                conns.extend([from, to]);
            }
        });
        Self { url, open }
    }

    fn cut(&self) {
        for c in self.open.lock().unwrap().take().into_iter().flatten() {
            let _ = c.shutdown(Shutdown::Both);
        }
    }

    fn mend(&self) {
        *self.open.lock().unwrap() = Some(Vec::new());
    }
}

/// Proves on the real server that a message that goes out by itself leaves the
/// room unread: the server reads it for the sender and is asked to mark it
/// unread from the first message nobody saw. Another device of the user shows
/// the same.
#[test]
fn live_message_sent_by_itself_leaves_the_room_unread() {
    let Some(server) = server() else { return };
    let bob_rest = Rest::login(&server, "bob");
    let room = bob_rest.group("kept", &["alice"]);
    let relay = Relay::start(&server);
    let device = Device::new(&relay.url, "live-kept");
    let (alice, rec) = device.signed_in("alice");
    let witness = Device::new(&server, "live-kept-witness");
    let (alice2, rec2) = witness.signed_in("alice");
    for r in [&rec, &rec2] {
        wait_list(r, "the room read in the list", |l| {
            row_of(l, &room.rid).is_some_and(|r| !unread(r))
        });
    }
    let (r, obs) = open(&alice, &room.rid);
    wait_timeline(&obs, "the first page", |t| !t.loading_before);
    relay.cut();
    wait_state(&rec, "offline", |s| !online(s));
    let texts = [unique("one"), unique("two")];
    for text in &texts {
        support::rooms::send(&r, text).unwrap();
        wait_timeline(&obs, "it waits", |t| {
            row_with_text(t, text).is_some_and(|m| matches!(m.delivery, Delivery::Waiting { .. }))
        });
    }
    let first = bob_rest.post(&room.rid, &unique("first"));
    let last = bob_rest.post(&room.rid, &unique("second"));
    relay.mend();
    alice.reconnect();
    wait_timeline(&obs, "both messages sent", |t| {
        texts
            .iter()
            .all(|text| row_with_text(t, text).is_some_and(|m| m.delivery == Delivery::Sent))
    });
    let uid = alice.state().me.expect("me").user_id;
    let alice_rest = device.rest_as(&alice.server_id(), &uid);
    let subscription = || {
        block(
            "subscriptions.getOne",
            alice_rest.subscriptions_get_one(&room.rid),
        )
        .unwrap_or_else(|e| panic!("subscriptions.getOne: {e}"))
    };
    let history = block(
        "history",
        alice_rest.load_history(&room.rid, None, 20, None),
    )
    .unwrap_or_else(|e| panic!("history: {e}"));
    let first = history.messages.iter().find(|m| m.id == first).unwrap().ts;
    // Read by the sends, its last seen time would be later than bob's.
    poll_until("the server's subscription unread from the first", || {
        let sub = subscription();
        sub.alert && sub.ls < first
    });
    for r in [&rec, &rec2] {
        wait_list(r, "the room unread in the list", |l| {
            row_of(l, &room.rid).is_some_and(unread)
        });
    }
    // Nothing goes on by itself between the devices: the window bounds what
    // must not happen.
    let settled = subscription().updated_at;
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(subscription().updated_at, settled);
    // "Mark as read" of a notification: only the device that sent the request
    // can tell that the person did not mark the room unread.
    for (a, told) in [(&alice2, QuickRead::LeftUnread), (&alice, QuickRead::Read)] {
        let note = QuickNote {
            user_id: uid.clone(),
            room_id: room.rid.clone(),
            thread_id: None,
            message_id: last.clone(),
            sender_username: Some("bob".into()),
            room_kind: None,
            room_name: None,
        };
        let a = a.clone();
        let done = call("quick_read", async move { a.quick_read(note, 8_000).await });
        assert_eq!(done, Ok(told));
    }
    assert!(!subscription().alert);
    assert_eq!(logout(&alice), Ok(()));
    assert_eq!(logout(&alice2), Ok(()));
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
    shown(&r, first);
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
    shown(&r, earlier);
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
    shown(&r, new);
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
    shown(&r, earlier);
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

/// Proves the message menu's marks and the forward against the real server:
/// a pin and a star set and taken back are on the stored message (the calls
/// answer with the menu turned), a room marked unread stays so with its page
/// still open and visible, the server's subscription agrees, and a forwarded
/// message becomes a quote in the other room.
#[test]
fn live_message_menu() {
    use rustket_ffi::MessageAction::{Forward, MarkUnread, Pin, Star, Unpin, Unstar};
    let Some(server) = server() else { return };
    let alice_rest = Rest::login(&server, "alice");
    let bob_rest = Rest::login(&server, "bob");
    // Alice owns the room: a plain member may not pin.
    let room = f1_room(&alice_rest, &["bob"]);
    let other = f1_room(&alice_rest, &["bob"]);
    let id = bob_rest.post(&room.rid, "menu: bob's message");
    let device = Device::new(&server, "live-menu");
    let (alice, rec) = device.signed_in("alice");
    let (r, obs) = open(&alice, &room.rid);
    wait_timeline(&obs, "the message", |t| {
        t.first_page_loaded && t.rows.iter().any(|r| r.id == id)
    });
    let actions = |r: &std::sync::Arc<rustket_ffi::Room>| {
        let (r, id) = (r.clone(), id.clone());
        call(
            "message_actions",
            async move { r.message_actions(id).await },
        )
        .unwrap()
    };
    let has = |wanted: &[rustket_ffi::MessageAction], not: &[rustket_ffi::MessageAction]| {
        let list = actions(&r);
        assert!(
            wanted.iter().all(|a| list.contains(a)) && not.iter().all(|a| !list.contains(a)),
            "{list:?}"
        );
    };
    has(&[Forward, Pin, Star, MarkUnread], &[Unpin, Unstar]);
    let me = alice_rest.user_id();
    for on in [true, false] {
        let (rr, i) = (r.clone(), id.clone());
        assert_eq!(
            call("pin_message", async move { rr.pin_message(i, on).await }),
            Ok(())
        );
        let (rr, i) = (r.clone(), id.clone());
        assert_eq!(
            call("star_message", async move { rr.star_message(i, on).await }),
            Ok(())
        );
        if on {
            has(&[Unpin, Unstar], &[Pin, Star]);
        } else {
            has(&[Pin, Star], &[Unpin, Unstar]);
        }
        let stored = block("chat.getMessage", alice_rest.0.get_message(&id)).unwrap();
        assert_eq!(stored.pinned.unwrap_or(false), on);
        assert_eq!(stored.starred.iter().flatten().any(|s| s.id == me), on);
    }
    // Read, then marked unread from the message on, with the page still there.
    r.set_visible(true);
    shown(&r, id.clone());
    let rr = r.clone();
    assert_eq!(
        call("mark_read", async move { rr.mark_read(false).await }),
        Ok(())
    );
    wait_list(&rec, "the room read", |l| {
        row_of(l, &room.rid).is_some_and(|r| !unread(r))
    });
    let (rr, i) = (r.clone(), id.clone());
    assert_eq!(
        call("mark_unread", async move { rr.mark_unread(i).await }),
        Ok(())
    );
    assert!(row_of(&alice.room_list(), &room.rid).is_some_and(unread));
    r.set_visible(true);
    shown(&r, id.clone());
    let sub = || block("getOne", alice_rest.0.subscriptions_get_one(&room.rid)).unwrap();
    std::thread::sleep(Duration::from_secs(1));
    let now = sub();
    assert!(now.unread > 0 || now.alert, "read again on the server");
    assert!(row_of(&alice.room_list(), &room.rid).is_some_and(unread));
    // Forwarded: the other room is among the targets, the server makes the quote.
    let (rr, i) = (r.clone(), id.clone());
    assert_eq!(
        call(
            "forward_message",
            async move { rr.forward_message(i).await }
        ),
        Ok(())
    );
    let a = alice.clone();
    let found = call("forward_targets", async move {
        a.forward_targets(String::new(), rustket_ffi::TargetRooms::Forward)
            .await
    })
    .unwrap();
    assert!(found.people.is_empty());
    assert!(!found.rooms.is_empty());
    let (o, oobs) = open(&alice, &other.rid);
    let forwarding = vec![rustket_ffi::ForwardedMessage {
        rid: room.rid.clone(),
        id: id.clone(),
    }];
    let oo = o.clone();
    let sent = call("send", async move {
        let options = rustket_ffi::SendOptions {
            forwarding,
            ..Default::default()
        };
        oo.send(String::new(), options).await
    })
    .unwrap();
    wait_timeline(&oobs, "the forwarded message as a quote", |t| {
        t.rows.iter().any(|r| {
            r.id == sent
                && r.delivery == Delivery::Sent
                && r.attachments.iter().any(|a| {
                    matches!(&a.content, rustket_ffi::AttachmentContent::Quote { message_id, .. }
                    if message_id.as_deref() == Some(id.as_str()))
                })
        })
    });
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

/// Proves `Account.download` against the real server: a picture uploaded
/// over REST (`live_send_file_into_a_room_and_a_thread` sends one through the
/// facade) downloads by its thumbnail and its original address into the cache
/// directory, the original byte for byte, each with its type; the same call
/// again answers from the disk, and signing out leaves no file. Its room is
/// named `f3-`.
#[test]
fn live_download_of_a_picture() {
    let Some(server) = server() else { return };
    let alice_rest = Rest::login(&server, "alice");
    let room = alice_rest.group_named(
        format!("f3-{}", rocketchat::ids::random_id_len(10).to_lowercase()),
        &[],
    );
    let upload = rocketchat::rest::UploadRequest::new("red box.png", "image/png", PNG.to_vec());
    let sent = block("upload", alice_rest.0.upload_file(&room.rid, upload)).unwrap();
    let device = Device::new(&server, "live-download");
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
        name,
        ..
    } = &row.attachments[0].content
    else {
        panic!("{:?}", row.attachments)
    };
    let downloads = std::path::Path::new(&device.dirs.cache_dir).join("downloads");
    let mut paths = Vec::new();
    for (u, original) in [(url, false), (full_url, true)] {
        let fetch = || {
            let (a, u, n) = (alice.clone(), u.clone(), name.clone());
            call(
                "download",
                async move { a.download(u, n, None, None).await },
            )
        };
        let file = fetch().unwrap();
        assert!(file.path.starts_with(downloads.to_str().unwrap()));
        assert!(file.path.ends_with("red box.png"), "{file:?}");
        assert_eq!(file.content_type.as_deref(), Some("image/png"));
        let bytes = std::fs::read(&file.path).unwrap();
        assert_eq!(bytes.len() as u64, file.size);
        assert!(bytes.starts_with(b"\x89PNG"));
        if original {
            assert_eq!(bytes, PNG);
        }
        assert_eq!(fetch().unwrap(), file);
        paths.push(file.path);
    }
    // A picture this small has no thumbnail of its own: both addresses are
    // the original's, one file.
    assert_eq!(paths[0] == paths[1], url == full_url);
    assert_eq!(logout(&alice), Ok(()));
    for p in &paths {
        assert!(!std::path::Path::new(p).exists());
    }
}

/// Proves `Room.send_file` against the real server: a small PNG sent into a
/// private group (named `f3-`) shows as an `Image` attachment whose
/// original downloads to the same bytes, its row leaves the uploads; a text
/// file with a description goes into a thread. The header's limit is the
/// server's `FileUpload_MaxFileSize`; `FileUpload_Enabled_Direct` is only
/// read (the group is no direct message: `Allowed` whatever it says).
#[test]
fn live_send_file_into_a_room_and_a_thread() {
    let Some(server) = server() else { return };
    let alice_rest = Rest::login(&server, "alice");
    let room = alice_rest.group_named(
        format!("f3-{}", rocketchat::ids::random_id_len(10).to_lowercase()),
        &[],
    );
    let settings = block(
        "settings.public",
        alice_rest
            .0
            .settings_public_by_ids(&["FileUpload_MaxFileSize", "FileUpload_Enabled_Direct"]),
    )
    .unwrap();
    let value = |id: &str| {
        settings
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.value.clone())
    };
    assert!(value("FileUpload_Enabled_Direct").is_some_and(|v| v.is_boolean()));
    let max = value("FileUpload_MaxFileSize")
        .and_then(|v| v.as_i64())
        .and_then(|v| u64::try_from(v).ok());
    let device = Device::new(&server, "live-send-file");
    let (alice, _rec) = device.signed_in("alice");
    let (alice_room, obs) = open(&alice, &room.rid);
    let header = alice_room.snapshot().header;
    assert_eq!(header.upload, rustket_ffi::UploadAvailability::Allowed);
    assert_eq!(header.upload_max_bytes, max);
    let files = std::path::PathBuf::from(&device.dirs.data_dir);
    let png = files.join("host-copy.png");
    std::fs::write(&png, PNG).unwrap();
    let send = |room: &std::sync::Arc<rustket_ffi::Room>,
                path: &std::path::Path,
                name: &str,
                mime: Option<&str>,
                description: Option<&str>| {
        let file = rustket_ffi::FileToSend {
            path: path.to_string_lossy().into_owned(),
            name: name.to_owned(),
            mime: mime.map(str::to_owned),
            width: None,
            height: None,
        };
        let options = rustket_ffi::FileOptions {
            description: description.map(str::to_owned),
            ..Default::default()
        };
        let r = room.clone();
        call("send_file", async move { r.send_file(file, options).await })
    };
    let id = send(&alice_room, &png, "red box.png", Some("image/png"), None).unwrap();
    assert!(alice_room.uploads().iter().any(|u| u.id == id));
    let t = wait_timeline(&obs, "the picture", |t| {
        t.rows.iter().any(|r| {
            r.attachments.iter().any(|a| {
                matches!(&a.content, rustket_ffi::AttachmentContent::Image { name, .. }
                    if name.as_deref() == Some("red box.png"))
            })
        })
    });
    wait_room(&obs, "the row gone", |s| {
        s.uploads.last().filter(|u| u.is_empty()).map(|_| ())
    });
    let rows: Vec<_> = t
        .rows
        .iter()
        .filter(|r| !r.attachments.is_empty())
        .collect();
    assert_eq!(rows.len(), 1, "the picture shows once");
    let rustket_ffi::AttachmentContent::Image { full_url, name, .. } =
        &rows[0].attachments[0].content
    else {
        panic!("{:?}", rows[0].attachments)
    };
    let (a, u, n) = (alice.clone(), full_url.clone(), name.clone());
    let file = call(
        "download",
        async move { a.download(u, n, None, None).await },
    )
    .unwrap();
    assert_eq!(std::fs::read(&file.path).unwrap(), PNG);
    assert!(png.exists(), "the facade removed the host's copy");

    let parent = alice_rest.post(&room.rid, "a thread for a file");
    let (thread, thread_obs) = open_thread_live(&alice, &room.rid, &parent);
    let notes = files.join("notes.txt");
    std::fs::write(&notes, "plain notes\n").unwrap();
    send(&thread, &notes, "notes.txt", None, Some("the notes")).unwrap();
    wait_timeline(&thread_obs, "the file in the thread", |t| {
        t.rows.iter().any(|r| {
            r.id != parent
                && r.attachments.iter().any(|a| {
                    matches!(&a.content, rustket_ffi::AttachmentContent::File { name, .. }
                        if name.as_deref() == Some("notes.txt"))
                })
        })
    });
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
        call("edit", async move { r.edit(i, t, None).await })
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
    shown(&th, parent.clone());
    for row in &t.rows {
        shown(&th, row.id.clone());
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
    shown(&th, parent.clone());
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
        shown(&th, row.id.clone());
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

// --- finding people and rooms (F7) -----------------------------------------------

/// Proves the reads of the find slice against the real server: alice finds
/// bob (as a person, or as their direct room when one exists: it stays
/// between the dev users), finds a private group of hers by its name, pages
/// the directory's channels, people and teams with the server's own sort
/// and counts, checks room names, and has the abilities a `user` has.
#[test]
fn live_find_and_directory() {
    use rustket_ffi::{Abilities, DirectoryKind, DirectoryQuery, DirectoryRowKind, DirectorySort};
    let Some(server) = server() else { return };
    let alice_rest = Rest::login(&server, "alice");
    let room = alice_rest.group_named(
        format!("f7-{}", rocketchat::ids::random_id_len(10).to_lowercase()),
        &["bob"],
    );
    let device = Device::new(&server, "live-find");
    let (alice, rec) = device.signed_in("alice");
    wait_list(&rec, "the room in the list", |l| {
        row_of(l, &room.rid).is_some()
    });
    assert_eq!(
        alice.state().abilities,
        Abilities {
            create_channel: true,
            create_private: true,
            create_direct: true,
            directory_rooms: true,
            directory_people: true,
            create_encrypted: false,
            create_encrypted_default: false,
            create_encrypted_forced: false,
        }
    );
    let find = |text: &str| {
        let (a, text) = (alice.clone(), text.to_owned());
        call("find", async move { a.find(text).await }).unwrap()
    };

    let found = find("bob");
    assert!(found.complete);
    let as_person = found.people.iter().any(|p| p.user.username == "bob");
    let as_room = found
        .rooms
        .iter()
        .any(|r| r.kind == rustket_ffi::RoomKind::Direct && r.name == "bob");
    assert!(as_person || as_room, "{found:?}");
    assert!(!found.people.iter().any(|p| p.user.username == "alice"));

    let found = find(&room.name);
    let row = found
        .rooms
        .iter()
        .find(|r| r.rid == room.rid)
        .unwrap_or_else(|| panic!("{found:?}"));
    assert!(row.joined && !row.hidden && !row.archived);
    assert_eq!(row.kind, rustket_ffi::RoomKind::Private);
    assert_eq!(row.name, room.name);

    let page = |kind, text: &str, sort| {
        let a = alice.clone();
        let q = DirectoryQuery {
            kind,
            text: text.to_owned(),
            sort,
            ascending: true,
            offset: 0,
        };
        call("directory", async move { a.directory(q).await }).unwrap()
    };
    let channels = page(DirectoryKind::Channels, "", DirectorySort::Name);
    assert!(channels.rows.len() <= 25);
    assert!(channels.total >= channels.rows.len() as u64);
    assert!(
        channels
            .rows
            .iter()
            .any(|r| r.name == "general" && r.joined),
        "{channels:?}"
    );
    let people = page(DirectoryKind::People, "bob", DirectorySort::Username);
    let bob = people
        .rows
        .iter()
        .find(|r| r.username.as_deref() == Some("bob"))
        .unwrap_or_else(|| panic!("{people:?}"));
    assert_eq!(bob.kind, DirectoryRowKind::User);
    assert!(!format!("{people:?}").contains('@'), "an e-mail crossed");
    let teams = page(DirectoryKind::Teams, "", DirectorySort::Members);
    assert!(
        teams
            .rows
            .iter()
            .all(|r| matches!(r.kind, DirectoryRowKind::Team { .. }))
    );

    let check = |name: &str| {
        let (a, name) = (alice.clone(), name.to_owned());
        call(
            "check_room_name",
            async move { a.check_room_name(name).await },
        )
        .unwrap()
    };
    use rustket_ffi::NameCheck;
    assert_eq!(check("general"), NameCheck::Taken);
    assert_eq!(check(&room.name), NameCheck::Taken);
    assert_eq!(check(&format!("{}-free", room.name)), NameCheck::Ok);
    assert_eq!(check("bad name!"), NameCheck::Invalid);
    assert_eq!(check("  "), NameCheck::Empty);
    assert_eq!(logout(&alice), Ok(()));
}

/// The writes of the find slice on the real server: bob makes a public
/// channel through the facade; alice finds it, opens it as a preview, joins
/// and posts into it; alice makes a private group with bob and opens her
/// direct room with bob by user name. Everything made is deleted
/// afterwards, except the direct room between the two dev users (it exists
/// already on the dev server).
#[test]
fn live_open_create_join() {
    use rustket_ffi::{JoinOffer, NewRoom, RoomTarget, SendAvailability};
    let Some(server) = server() else { return };
    let suffix = rocketchat::ids::random_id_len(10).to_lowercase();
    let bob_rest = Rest::login(&server, "bob");
    let alice_rest = Rest::login(&server, "alice");
    let bob_device = Device::new(&server, "live-writes-bob");
    let (bob, _bob_rec) = bob_device.signed_in("bob");
    let channel_name = format!("f7-{suffix}");
    let (b, n) = (bob.clone(), channel_name.clone());
    let new = |name: String, private: bool, members: Vec<String>| NewRoom {
        private,
        name,
        topic: Some("f7 topic".into()),
        members,
        read_only: false,
        broadcast: false,
        encrypted: false,
    };
    let made = call("create_room", async move {
        b.create_room(new(n, false, Vec::new())).await
    });
    // Removed on every way out, also after an error once the server made it.
    let _channel_guard = bob_rest.guard_made(&made, &channel_name);
    let channel = made.unwrap();
    assert!(row_of(&bob.room_list(), &channel).is_some());

    let alice_device = Device::new(&server, "live-writes-alice");
    let (alice, alice_rec) = alice_device.signed_in("alice");
    let (a, n) = (alice.clone(), channel_name.clone());
    let found = call("find", async move { a.find(n).await }).unwrap();
    let row = found
        .rooms
        .iter()
        .find(|r| r.rid == channel)
        .unwrap_or_else(|| panic!("{found:?}"));
    assert!(!row.joined);

    let obs = support::rooms::RoomRec::new();
    let (a, o, rid) = (alice.clone(), obs.clone(), channel.clone());
    let room = call("open_target", async move {
        a.open_target(RoomTarget::Room { rid }, o).await
    })
    .unwrap();
    assert_eq!(room.rid(), channel);
    let header = room.snapshot().header;
    assert_eq!(header.send, SendAvailability::NotJoined);
    assert_eq!(
        header.join,
        Some(JoinOffer {
            code_required: false
        })
    );
    assert_eq!(header.topic.as_deref(), Some("f7 topic"));
    assert!(row_of(&alice.room_list(), &channel).is_none());

    let r = room.clone();
    call("join", async move { r.join(None).await }).unwrap();
    let header = room.snapshot().header;
    assert_eq!(header.send, SendAvailability::Allowed);
    assert_eq!(header.join, None);
    assert!(row_of(&alice.room_list(), &channel).is_some());
    let msg = unique("f7-hello");
    let (r, t) = (room.clone(), msg.clone());
    let id = call("send", async move { r.send(t, Default::default()).await }).unwrap();
    wait_timeline(&obs, "alice's message sent", |t| {
        t.rows
            .iter()
            .any(|r| r.id == id && r.delivery == Delivery::Sent)
    });
    room.detach();

    let group_name = format!("f7-{suffix}-p");
    let (a, n) = (alice.clone(), group_name.clone());
    let made = call("create_room", async move {
        a.create_room(new(n, true, vec!["bob".into()])).await
    });
    let _group_guard = alice_rest.guard_made(&made, &group_name);
    let group = made.unwrap();
    assert!(row_of(&alice.room_list(), &group).is_some());
    let (room, _obs) = open(&alice, &group);
    assert_eq!(room.snapshot().header.kind, rustket_ffi::RoomKind::Private);
    room.detach();
    // The name is taken now.
    let (a, n) = (alice.clone(), group_name.clone());
    assert_eq!(
        call("create_room", async move {
            a.create_room(new(n, true, Vec::new())).await
        }),
        Err(FfiError::Refused {
            refusal: rustket_ffi::Refusal::NameTaken
        })
    );

    let obs = support::rooms::RoomRec::new();
    let (a, o) = (alice.clone(), obs.clone());
    let dm = call("open_target", async move {
        a.open_target(
            RoomTarget::User {
                username: "@bob".into(),
            },
            o,
        )
        .await
    })
    .unwrap();
    assert_eq!(dm.snapshot().header.kind, rustket_ffi::RoomKind::Direct);
    wait_list(&alice_rec, "the direct room listed", |l| {
        row_of(l, &dm.rid()).is_some()
    });
    dm.detach();
    assert_eq!(logout(&alice), Ok(()));
    assert_eq!(logout(&bob), Ok(()));
}

// --- searching a room (f7) ---------------------------------------------------

/// `Room.search` until `found` holds on its page (the server's index may lag
/// behind a post), waiting out a rate limit; at most a minute.
fn search_until(
    room: &std::sync::Arc<rustket_ffi::Room>,
    text: &str,
    found: impl Fn(&rustket_ffi::SearchPage) -> bool,
) -> rustket_ffi::SearchPage {
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        let (r, t) = (room.clone(), text.to_owned());
        let pause = match call("search", async move { r.search(t, 0).await }) {
            Ok(page) if found(&page) => return page,
            Ok(_) => Duration::from_millis(500),
            Err(FfiError::RateLimited { retry_after_ms }) => {
                Duration::from_millis(retry_after_ms.unwrap_or(1000).min(10_000))
            }
            Err(e) => panic!("search: {e}"),
        };
        assert!(
            std::time::Instant::now() < deadline,
            "timed out searching for the message"
        );
        std::thread::sleep(pause);
    }
}

/// Proves `Room.search` against the real `chat.search`: a word alice posted
/// in a room of her own is found as a hit of hers, and a thread reply's hit
/// names its thread.
#[test]
fn live_search_finds_a_posted_message() {
    let Some(server) = server() else { return };
    let alice_rest = Rest::login(&server, "alice");
    let suffix = rocketchat::ids::random_id_len(10).to_lowercase();
    let room = alice_rest.group_named(format!("f7-{suffix}"), &[]);
    let word = format!("needle{suffix}");
    let parent = alice_rest.post(&room.rid, &format!("f7 **{word}** here"));
    let m = rocketchat::models::OutgoingMessage {
        tmid: Some(parent.clone()),
        ..rocketchat::models::OutgoingMessage::new(&room.rid, format!("f7 reply {word}"))
    };
    let reply = block("chat.sendMessage", alice_rest.0.send_message(&m))
        .unwrap_or_else(|e| panic!("chat.sendMessage: {e}"))
        .id;
    let device = Device::new(&server, "live-search");
    let (alice, rec) = device.signed_in("alice");
    wait_list(&rec, "the room in the list", |l| {
        row_of(l, &room.rid).is_some()
    });
    let (r, _obs) = open(&alice, &room.rid);
    let page = search_until(&r, &word, |p| p.hits.len() == 2);
    let hit = |id: &str| page.hits.iter().find(|h| h.message_id == id).unwrap();
    assert_eq!(hit(&parent).text, format!("f7 {word} here"));
    assert_eq!(hit(&parent).thread_id, None);
    assert!(hit(&parent).author.is_me);
    assert_eq!(hit(&reply).thread_id.as_deref(), Some(parent.as_str()));
    assert_eq!(page.next_offset, None);
    let (r2, w) = (r.clone(), "   ".to_owned());
    let blank = call("search", async move { r2.search(w, 0).await }).unwrap();
    assert!(blank.hits.is_empty());
    r.detach();
    assert_eq!(logout(&alice), Ok(()));
}

/// Proves `Account.link_target` and `Room.locate` against the real server:
/// the link `Room.message_link` makes (on `Site_Url`) and the same path on
/// the server's address name alice's room and message; `locate` answers the
/// message's time, a reply's thread, and `MessageGone` for a message of a
/// group alice is not in (the server's `error-not-allowed`) and for an id
/// the server does not know (its bare failure).
#[test]
fn live_link_target_and_locate() {
    let Some(server) = server() else { return };
    let alice_rest = Rest::login(&server, "alice");
    let suffix = rocketchat::ids::random_id_len(10).to_lowercase();
    let room = alice_rest.group_named(format!("f7-{suffix}"), &[]);
    let parent = alice_rest.post(&room.rid, "f7 linked message");
    let m = rocketchat::models::OutgoingMessage {
        tmid: Some(parent.clone()),
        ..rocketchat::models::OutgoingMessage::new(&room.rid, "f7 linked reply".to_owned())
    };
    let reply = block("chat.sendMessage", alice_rest.0.send_message(&m))
        .unwrap_or_else(|e| panic!("chat.sendMessage: {e}"))
        .id;
    let ts_of = |id: &str| {
        block("chat.getMessage", alice_rest.0.get_message(id))
            .unwrap_or_else(|e| panic!("chat.getMessage: {e}"))
            .ts
            .map(|d| d.timestamp_millis())
            .unwrap()
    };
    let admin = Rest::login(&server, "admin");
    let hidden_room = admin.group_named(format!("f7-{suffix}-h"), &[]);
    let hidden = admin.post(&hidden_room.rid, "f7 not for alice");
    let device = Device::new(&server, "live-links");
    let (alice, rec) = device.signed_in("alice");
    wait_list(&rec, "the room in the list", |l| {
        row_of(l, &room.rid).is_some()
    });
    let (r, obs) = open(&alice, &room.rid);
    wait_timeline(&obs, "the message as a row", |t| {
        t.rows.iter().any(|row| row.id == parent)
    });
    let (r2, i) = (r.clone(), parent.clone());
    let link = call("message_link", async move { r2.message_link(i).await }).unwrap();
    let on_address = format!(
        "{}/group/{}?msg={parent}",
        server.trim_end_matches('/'),
        room.name
    );
    for url in [link.clone(), on_address] {
        let (a, u) = (alice.clone(), url.clone());
        let target = call("link_target", async move { a.link_target(u).await });
        let Some(rustket_ffi::LinkTarget {
            target: rustket_ffi::RoomTarget::Room { rid },
            message_id,
        }) = target
        else {
            panic!("no room for {url}");
        };
        assert_eq!(
            (rid.as_str(), message_id.as_str()),
            (room.rid.as_str(), parent.as_str())
        );
    }
    let locate = |id: &str| {
        let (r, id) = (r.clone(), id.to_owned());
        call("locate", async move { r.locate(id).await })
    };
    assert_eq!(
        locate(&parent),
        Ok(rustket_ffi::MessagePlace {
            thread_id: None,
            ts_ms: ts_of(&parent)
        })
    );
    assert_eq!(
        locate(&reply),
        Ok(rustket_ffi::MessagePlace {
            thread_id: Some(parent.clone()),
            ts_ms: ts_of(&reply)
        })
    );
    let gone = Err(FfiError::Refused {
        refusal: rustket_ffi::Refusal::MessageGone,
    });
    assert_eq!(locate(&hidden), gone);
    assert_eq!(locate(&format!("f7nosuch{suffix}")), gone);
    r.detach();
    assert_eq!(logout(&alice), Ok(()));
}

/// Proves `Room.reveal` against the real history: in a room of its own with
/// 120 messages, the first one is shown from a fresh handle by paging back
/// (three pages), with and without its time. The messages are posted by
/// `admin`, whom the server's rate limit lets through (120 posts take a few
/// seconds); alice reveals.
#[test]
fn live_reveal_pages_back_to_the_first_message() {
    let Some(server) = server() else { return };
    let admin = Rest::login(&server, "admin");
    let suffix = rocketchat::ids::random_id_len(10).to_lowercase();
    let room = admin.group_named(format!("f7-{suffix}"), &["alice"]);
    let first = admin.post(&room.rid, "f7 message 0");
    for i in 1..120 {
        admin.post(&room.rid, &format!("f7 message {i}"));
    }
    let ts = block("chat.getMessage", admin.0.get_message(&first))
        .unwrap_or_else(|e| panic!("chat.getMessage: {e}"))
        .ts
        .map(|d| d.timestamp_millis());
    assert!(ts.is_some());
    let device = Device::new(&server, "live-reveal");
    let (alice, rec) = device.signed_in("alice");
    wait_list(&rec, "the room in the list", |l| {
        row_of(l, &room.rid).is_some()
    });
    let reveal = |r: &std::sync::Arc<rustket_ffi::Room>, ts: Option<i64>| {
        let (r, id) = (r.clone(), first.clone());
        call("reveal", async move { r.reveal(id, ts).await })
    };
    for ts in [ts, None] {
        let (r, _obs) = open(&alice, &room.rid);
        assert_eq!(reveal(&r, ts), Ok(rustket_ffi::Reveal::Shown));
        let t = r.snapshot();
        assert!(t.rows.iter().any(|row| row.id == first));
        assert!(t.rows.len() >= 120);
        r.detach();
    }
    assert_eq!(logout(&alice), Ok(()));
}

/// The details slice against the real server: a private group the test
/// made (named `f8-`, deleted at the end) with bob; its details from the
/// account's state, its members, a pinned message in its pinned list, a
/// file alice sent in its files (downloaded by the row's address), and a
/// member's card with the room's roles.
#[test]
fn live_room_details() {
    use rustket_ffi::{FileKind, FilesQuery, MembersQuery, MessageListKind, RoomKind};
    let Some(server) = server() else { return };
    let alice_rest = Rest::login(&server, "alice");
    let room = alice_rest.group_named(
        format!("f8-{}", rocketchat::ids::random_id_len(10).to_lowercase()),
        &["bob"],
    );
    let pinned = alice_rest.post(&room.rid, "f8 pinned");
    block("chat.pinMessage", alice_rest.0.pin_message(&pinned)).unwrap();
    let device = Device::new(&server, "live-details");
    let (alice, _rec) = device.signed_in("alice");
    let (alice_room, obs) = open(&alice, &room.rid);
    wait_timeline(&obs, "the room's state", |t| {
        t.header.kind == RoomKind::Private
    });

    let r = alice_room.clone();
    let d = call("details", async move { r.details().await }).unwrap();
    assert_eq!(d.rid, room.rid);
    assert_eq!(d.room_name, room.name);
    assert_eq!(d.kind, RoomKind::Private);
    assert!(d.joined && !d.favorite && !d.encrypted);
    assert_eq!(d.member_count, Some(2));
    assert!(d.actions.favorite && d.actions.hide);

    let r = alice_room.clone();
    let query = MembersQuery {
        text: String::new(),
        online_only: false,
        offset: 0,
    };
    let page = call("members", async move { r.members(query).await }).unwrap();
    assert_eq!(page.total, 2);
    let names: Vec<&str> = page.rows.iter().map(|m| m.username.as_str()).collect();
    assert_eq!(names, ["alice", "bob"]);
    assert_eq!(page.rows[0].roles, ["owner"]);

    let r = alice_room.clone();
    let list = call("message_list", async move {
        r.message_list(MessageListKind::Pinned, 0).await
    })
    .unwrap();
    assert!(list.hits.iter().any(|h| h.message_id == pinned), "{list:?}");

    let notes = std::path::PathBuf::from(&device.dirs.data_dir).join("f8-notes (1).txt");
    std::fs::write(&notes, "f8 notes\n").unwrap();
    let file = rustket_ffi::FileToSend {
        path: notes.to_string_lossy().into_owned(),
        name: "f8-notes (1).txt".into(),
        mime: Some("text/plain".into()),
        width: None,
        height: None,
    };
    let r = alice_room.clone();
    call("send_file", async move {
        r.send_file(file, rustket_ffi::FileOptions::default()).await
    })
    .unwrap();
    wait_timeline(&obs, "the file sent", |t| {
        t.rows.iter().any(|r| {
            r.attachments.iter().any(|a| {
                matches!(&a.content, rustket_ffi::AttachmentContent::File { name, .. }
                    if name.as_deref() == Some("f8-notes (1).txt"))
            })
        })
    });
    // The server lists the file a moment after it sent its message.
    let mut row = None;
    poll_until("the file in the room's files", || {
        let r = alice_room.clone();
        let query = FilesQuery {
            kind: FileKind::Texts,
            // The server takes it as a pattern.
            text: "NOTES (1).t".into(),
            offset: 0,
        };
        let files = call("files", async move { r.files(query).await }).unwrap();
        row = files
            .rows
            .into_iter()
            .find(|f| f.name == "f8-notes (1).txt");
        row.is_some()
    });
    let row = row.unwrap();
    assert_eq!(row.size, 9);
    assert!(row.url.starts_with(&server), "{}", row.url);
    assert!(row.uploader.as_ref().is_some_and(|u| u.is_me));
    let (a, u) = (alice.clone(), row.url.clone());
    let saved = call("download", async move {
        a.download(u, Some(row.name), None, None).await
    })
    .unwrap();
    assert_eq!(std::fs::read(&saved.path).unwrap(), b"f8 notes\n");

    let (a, rid) = (alice.clone(), room.rid.clone());
    let bob = call("user_card", async move {
        a.user_card(
            UserRef::Username {
                username: "bob".into(),
            },
            Some(rid),
        )
        .await
    })
    .unwrap();
    assert_eq!(bob.username, "bob");
    assert!(!bob.is_me);
    assert_eq!(bob.room_roles, Some(Vec::new()));
    let (a, rid) = (alice.clone(), room.rid.clone());
    let me = call("user_card", async move {
        a.user_card(
            UserRef::Username {
                username: "alice".into(),
            },
            Some(rid),
        )
        .await
    })
    .unwrap();
    assert!(me.is_me);
    assert_eq!(me.room_roles, Some(vec!["owner".to_owned()]));
    alice_room.detach();
    assert_eq!(logout(&alice), Ok(()));
}

/// Favouriting, hiding and leaving on the dev server: alice favourites and
/// unfavourites a private group she made (named `f8-`, deleted at the end),
/// cannot leave it as its last owner, and hides it (out of her room list,
/// her handle still open); she leaves a group admin made with her as a
/// member: it leaves her room list and her handle ends with `Gone`. Each
/// answer read against the published room list when the call returns.
#[test]
fn live_room_actions() {
    use rustket_ffi::{Refusal, RoomClosedReason, RoomKind};
    let Some(server) = server() else { return };
    let suffix = rocketchat::ids::random_id_len(10).to_lowercase();
    let alice_rest = Rest::login(&server, "alice");
    let admin_rest = Rest::login(&server, "admin");
    let own = alice_rest.group_named(format!("f8-{suffix}"), &[]);
    let theirs = admin_rest.group_named(format!("f8-{suffix}-l"), &["alice"]);
    let device = Device::new(&server, "live-room-actions");
    let (alice, _rec) = device.signed_in("alice");
    let (own_room, obs) = open(&alice, &own.rid);
    wait_timeline(&obs, "the room's state", |t| {
        t.header.kind == RoomKind::Private
    });
    let favourite = |on: bool| {
        let (r, a, rid) = (own_room.clone(), alice.clone(), own.rid.clone());
        call("set_favorite", async move {
            let result = r.set_favorite(on).await;
            let row = row_of(&a.room_list(), &rid).map(|x| x.favorite);
            let details = r.details().await.map(|d| d.favorite);
            (result, row, details)
        })
    };
    assert_eq!(favourite(true), (Ok(()), Some(true), Ok(true)));
    assert_eq!(favourite(false), (Ok(()), Some(false), Ok(false)));

    let r = own_room.clone();
    assert_eq!(
        call("leave", async move { r.leave().await }),
        Err(FfiError::Refused {
            refusal: Refusal::LastOwner
        })
    );
    assert!(row_of(&alice.room_list(), &own.rid).is_some());

    let (r, a, rid) = (own_room.clone(), alice.clone(), own.rid.clone());
    let (result, listed) = call("hide", async move {
        let result = r.hide().await;
        (result, row_of(&a.room_list(), &rid).is_some())
    });
    assert_eq!((result, listed), (Ok(()), false));
    let r = own_room.clone();
    assert!(call("details", async move { r.details().await }).is_ok());
    assert!(obs.closed().is_empty());

    let (their_room, their_obs) = open(&alice, &theirs.rid);
    wait_timeline(&their_obs, "the room's state", |t| {
        t.header.kind == RoomKind::Private
    });
    let (r, a, rid) = (their_room.clone(), alice.clone(), theirs.rid.clone());
    let (result, listed) = call("leave", async move {
        let result = r.leave().await;
        (result, row_of(&a.room_list(), &rid).is_some())
    });
    assert_eq!((result, listed), (Ok(()), false));
    poll_until("the handle ended", || {
        their_obs.closed() == vec![RoomClosedReason::Gone]
    });
    own_room.detach();
    assert_eq!(logout(&alice), Ok(()));
}

/// What the composer suggests, on the dev server: in a private group alice
/// made with bob (named `f9-`, deleted at the end), `@b` brings bob from the
/// room's members, `@car` brings carol (not in the room) only with
/// `ask_server`, `:smi` brings `:smile:` and `/` brings the server's
/// commands.
#[test]
fn live_suggest() {
    use rustket_ffi::{Room, SuggestKind, Suggestions};
    use std::sync::Arc;
    let Some(server) = server() else { return };
    let alice_rest = Rest::login(&server, "alice");
    let room = alice_rest.group_named(
        format!("f9-{}", rocketchat::ids::random_id_len(10).to_lowercase()),
        &["bob"],
    );
    let device = Device::new(&server, "live-suggest");
    let (alice, _rec) = device.signed_in("alice");
    let (alice_room, obs) = open(&alice, &room.rid);
    wait_timeline(&obs, "the room's state", |t| {
        t.header.send == rustket_ffi::SendAvailability::Allowed
    });
    let suggest = |r: &Arc<Room>, text: &str, ask: bool| -> Suggestions {
        let (r, t) = (r.clone(), text.to_owned());
        let cursor = u32::try_from(t.encode_utf16().count()).unwrap();
        call("suggest", async move { r.suggest(t, cursor, ask).await })
            .unwrap()
            .expect("a suggestion list")
    };
    let has = |s: &Suggestions, insert: &str| s.items.iter().any(|i| i.insert == insert);

    let first = suggest(&alice_room, "hi @b", false);
    assert_eq!(first.kind, SuggestKind::User);
    assert!(first.pending);
    let asked = suggest(&alice_room, "hi @b", true);
    assert!(!asked.pending);
    assert!(has(&asked, "@bob"), "{asked:?}");
    // The members are kept now: bob without asking the server.
    let local = suggest(&alice_room, "hi @b", false);
    assert!(has(&local, "@bob"), "{local:?}");

    let local = suggest(&alice_room, "@car", false);
    assert!(!has(&local, "@carol"), "{local:?}");
    let asked = suggest(&alice_room, "@car", true);
    assert!(has(&asked, "@carol"), "{asked:?}");

    let emoji = suggest(&alice_room, "nice :smi", false);
    assert_eq!(emoji.kind, SuggestKind::Emoji);
    assert!(has(&emoji, ":smile:"), "{emoji:?}");

    let commands = suggest(&alice_room, "/", true);
    assert_eq!(commands.kind, SuggestKind::Command);
    assert!(!commands.items.is_empty(), "{commands:?}");
    assert!(commands.items.iter().all(|i| i.insert.starts_with('/')));
    let leave = suggest(&alice_room, "/lea", false);
    assert!(has(&leave, "/leave"), "{leave:?}");
    alice_room.detach();
    assert_eq!(logout(&alice), Ok(()));
}

/// `Room.run_command` against the dev server, as alice in a private group of
/// her own (named `f9-`, deleted at the end): `/topic <text>` changes the
/// room's topic (seen in `details`), an unknown command is refused with
/// nothing run, `/shrug hello` posts a message that arrives in the timeline.
#[test]
fn live_run_command() {
    use rustket_ffi::{Refusal, Room};
    use std::sync::Arc;
    let Some(server) = server() else { return };
    let alice_rest = Rest::login(&server, "alice");
    let room = alice_rest.group_named(
        format!("f9-{}", rocketchat::ids::random_id_len(10).to_lowercase()),
        &[],
    );
    let device = Device::new(&server, "live-run-command");
    let (alice, _rec) = device.signed_in("alice");
    let (alice_room, obs) = open(&alice, &room.rid);
    wait_timeline(&obs, "the room's state", |t| {
        t.header.send == rustket_ffi::SendAvailability::Allowed
    });
    let run = |r: &Arc<Room>, text: &str| {
        let (r, t) = (r.clone(), text.to_owned());
        call("run_command", async move { r.run_command(t).await })
    };

    let topic = unique("f9 topic");
    assert_eq!(run(&alice_room, &format!("/topic {topic}")), Ok(()));
    poll_until("the new topic in details", || {
        let r = alice_room.clone();
        let d = call("details", async move { r.details().await }).unwrap();
        d.topic.as_deref() == Some(topic.as_str())
    });

    assert_eq!(
        run(&alice_room, "/f9-no-such-command x"),
        Err(rustket_ffi::FfiError::Refused {
            refusal: Refusal::UnknownCommand
        })
    );

    let word = unique("hello");
    assert_eq!(run(&alice_room, &format!("/shrug {word}")), Ok(()));
    wait_timeline(&obs, "the shrug", |t| {
        t.rows
            .iter()
            .any(|m| text(m).is_some_and(|s| s.starts_with(&word) && s.contains("(ツ)")))
    });
    alice_room.detach();
    assert_eq!(logout(&alice), Ok(()));
}

// --- searching every room (f10) ------------------------------------------------

/// Proves `Account.open_message_search` against the real server's search
/// provider: a word alice posted in two rooms of her own is found in both,
/// one group per room (an `in:` filter of the two keeps the run short). The
/// query is asked again while the server's index lags, at most a minute.
#[test]
fn live_message_search() {
    use rustket_ffi::SearchPhase;
    use support::search_all::{SearchRec, open_search, set_query, wait_over};
    let Some(server) = server() else { return };
    let alice_rest = Rest::login(&server, "alice");
    let suffix = rocketchat::ids::random_id_len(10).to_lowercase();
    let one = alice_rest.group_named(format!("f10-{suffix}-a"), &[]);
    let two = alice_rest.group_named(format!("f10-{suffix}-b"), &[]);
    let word = format!("kumquat{suffix}");
    let first = alice_rest.post(&one.rid, &format!("f10 {word} one"));
    let second = alice_rest.post(&two.rid, &format!("f10 {word} two"));
    let device = Device::new(&server, "live-search-all");
    let (alice, rec) = device.signed_in("alice");
    wait_list(&rec, "both rooms in the list", |l| {
        row_of(l, &one.rid).is_some() && row_of(l, &two.rid).is_some()
    });
    let obs = SearchRec::new();
    let search = open_search(&alice, &obs).unwrap();
    let query = format!("{word} in:{} in:{}", one.name, two.name);
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    let done = loop {
        let serial = set_query(&search, &query).unwrap();
        let done = wait_over(&obs, serial);
        if done.groups.len() == 2 {
            break done;
        }
        assert!(std::time::Instant::now() < deadline, "{done:?}");
        std::thread::sleep(Duration::from_secs(2));
    };
    assert_eq!(done.phase, SearchPhase::Done);
    assert_eq!((done.rooms_total, done.rooms_failed), (2, 0));
    let group = |rid: &str| done.groups.iter().find(|g| g.rid == rid).unwrap();
    assert_eq!(group(&one.rid).name, one.name);
    assert_eq!(group(&one.rid).hits[0].message_id, first);
    assert_eq!(group(&two.rid).hits[0].message_id, second);
    assert_eq!(group(&two.rid).hits[0].text, format!("f10 {word} two"));
    assert_eq!(search.room_hits(one.rid.clone(), done.serial).len(), 1);
    search.detach();
    assert_eq!(logout(&alice), Ok(()));
}

/// A room's people on the dev server, as alice in a channel of her own
/// (named `f11-`, deleted at the end; its invite link removed by an admin,
/// since the server keeps it and alice may not remove it): bob added
/// (a name the server does not know refused by itself), made moderator,
/// muted, unmuted, ignored and no longer ignored, removed, each seen on his
/// card or in the members; the room's invite link made.
#[test]
fn live_room_people() {
    use rustket_ffi::{
        IgnoreAction, MemberAction, MembersQuery, MuteAction, Refusal, RoleAction, RoomKind,
        UserCard,
    };
    let Some(server) = server() else { return };
    let suffix = rocketchat::ids::random_id_len(10).to_lowercase();
    let alice_rest = Rest::login(&server, "alice");
    let name = format!("f11-{suffix}");
    let created = block(
        "channels.create",
        alice_rest
            .0
            .channels_create(&rocketchat::rest::CreateRoom::new(name.clone())),
    )
    .unwrap_or_else(|e| panic!("channels.create: {e}"));
    let room = alice_rest.guard(created.id, name);
    let _links = InviteSweep {
        server: server.clone(),
        rid: room.rid.clone(),
    };
    let device = Device::new(&server, "live-room-people");
    let (alice, _rec) = device.signed_in("alice");
    let (alice_room, obs) = open(&alice, &room.rid);
    wait_timeline(&obs, "the room's state", |t| {
        t.header.kind == RoomKind::Channel
    });
    let r = alice_room.clone();
    let d = call("details", async move { r.details().await }).unwrap();
    assert!(d.actions.invite && d.actions.invite_link, "{:?}", d.actions);

    let (r, names) = (
        alice_room.clone(),
        vec!["bob".to_owned(), format!("nobody-f11-{suffix}")],
    );
    let out = call("invite", async move { r.invite(names).await }).unwrap();
    assert_eq!(out.added, ["bob"]);
    assert_eq!(out.failed.len(), 1);
    assert_eq!(out.failed[0].refusal, Refusal::UnknownUser);
    assert!(out.stopped.is_none());

    let card = |who: UserRef| -> UserCard {
        let (a, rid) = (alice.clone(), room.rid.clone());
        call(
            "user_card",
            async move { a.user_card(who, Some(rid)).await },
        )
        .unwrap()
    };
    let bob = card(UserRef::Username {
        username: "bob".into(),
    });
    let bob_card = || {
        card(UserRef::Id {
            user_id: bob.user_id.clone(),
        })
    };
    let member = bob.member.expect("bob's actions");
    assert_eq!(member.moderator, RoleAction::Set);
    assert_eq!(member.mute, MuteAction::Mute);
    assert!(member.remove);
    let act = |action: MemberAction| {
        let (r, id) = (alice_room.clone(), bob.user_id.clone());
        call("member_action", async move {
            r.member_action(id, "bob".into(), action).await
        })
    };

    assert_eq!(act(MemberAction::SetModerator), Ok(()));
    let after = bob_card();
    assert_eq!(after.room_roles, Some(vec!["moderator".to_owned()]));
    assert_eq!(after.member.unwrap().moderator, RoleAction::Remove);
    assert_eq!(
        act(MemberAction::SetModerator),
        Err(FfiError::Refused {
            refusal: Refusal::NoChange
        })
    );

    // Each answers once the account's copy shows it: the card read once.
    let mute = || bob_card().member.map(|m| (m.mute, m.ignore));
    assert_eq!(act(MemberAction::Mute), Ok(()));
    assert_eq!(mute(), Some((MuteAction::Unmute, IgnoreAction::Ignore)));
    assert_eq!(act(MemberAction::Unmute), Ok(()));
    assert_eq!(mute(), Some((MuteAction::Mute, IgnoreAction::Ignore)));
    assert_eq!(act(MemberAction::Ignore), Ok(()));
    assert_eq!(mute(), Some((MuteAction::Mute, IgnoreAction::Unignore)));
    assert_eq!(act(MemberAction::Unignore), Ok(()));
    assert_eq!(mute(), Some((MuteAction::Mute, IgnoreAction::Ignore)));

    assert_eq!(act(MemberAction::Remove), Ok(()));
    let r = alice_room.clone();
    let query = MembersQuery {
        text: String::new(),
        online_only: false,
        offset: 0,
    };
    let page = call("members", async move { r.members(query).await }).unwrap();
    let names: Vec<&str> = page.rows.iter().map(|m| m.username.as_str()).collect();
    assert_eq!(names, ["alice"]);
    assert_eq!(
        act(MemberAction::Mute),
        Err(FfiError::Refused {
            refusal: Refusal::NotInRoom
        })
    );

    let r = alice_room.clone();
    let link = call("invite_link", async move { r.invite_link().await }).unwrap();
    assert!(
        link.url.starts_with("https://") || link.url.starts_with(&server),
        "the link is no address this app passes on"
    );
    assert!(link.expires_ms.is_some());
    assert_eq!(link.uses_left, None);
    alice_room.detach();
    assert_eq!(logout(&alice), Ok(()));
}

/// Dismisses, when dropped (also when the test fails), the reports the
/// moderation test filed: those of its message and of its throwaway user.
/// Both are its own, so no one else's report is touched.
struct ReportSweep {
    admin: Rest,
    message: Option<String>,
    user: String,
}

impl Drop for ReportSweep {
    fn drop(&mut self) {
        use serde_json::json;
        if let Some(id) = &self.message {
            let (c, body) = (self.admin.0.clone(), json!({ "msgId": id }));
            let _ = support::live::quietly(async move {
                c.post_ok("moderation.dismissReports", &body).await
            });
        }
        let (c, body) = (self.admin.0.clone(), json!({ "userId": self.user }));
        let _ = support::live::quietly(async move {
            c.post_ok("moderation.dismissUserReports", &body).await
        });
    }
}

/// The administrator's view of the reports (GET as `admin`).
fn moderation_get(admin: &Rest, path: &str, query: rocketchat::rest::Query) -> serde_json::Value {
    let (c, p) = (admin.0.clone(), path.to_owned());
    block(
        path,
        async move { c.get::<serde_json::Value>(&p, &query).await },
    )
    .unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// Reports and blocks on the dev server, as alice against a throwaway user
/// (`rep-…`): a message of theirs in a group of alice's reported, then its
/// author and the user from the card; the administrator sees the message's
/// report and two user reports by alice, then dismisses them (the moderation
/// console as it was). Alice then blocks and unblocks the user in their
/// direct room, each seen in her subscription's `blocker` and the composer.
#[test]
fn live_report_and_block() {
    use rocketchat::rest::Query;
    use rustket_ffi::{BlockAction, MemberAction, MessageAction, SendAvailability};
    let Some(server) = server() else { return };
    let username = unique("rep").to_lowercase();
    let mut user = UserGuard::create(&server, &username, &format!("{username}pass"));
    let admin = Rest::login(&server, "admin");
    let alice_rest = Rest::login(&server, "alice");
    let their_rest = Rest::login(&server, &username);
    let room = alice_rest.group("rep", &[&username]);
    let message = their_rest.post(&room.rid, "a message to report");
    let sweep = ReportSweep {
        admin: Rest::login(&server, "admin"),
        message: Some(message.clone()),
        user: user.id.clone(),
    };
    let dm = block("im.create", alice_rest.0.im_create(&username))
        .unwrap_or_else(|e| panic!("im.create: {e}"));
    let dm_room = admin.guard(dm.id.clone(), format!("dm with {username}"));

    let device = Device::new(&server, "live-report-block");
    let (alice, _rec) = device.signed_in("alice");
    let (alice_room, obs) = open(&alice, &room.rid);
    wait_timeline(&obs, "the message", |t| {
        t.rows.iter().any(|r| r.id == message)
    });
    let (r, m) = (alice_room.clone(), message.clone());
    let actions = call("message_actions", async move { r.message_actions(m).await }).unwrap();
    assert!(
        actions.contains(&MessageAction::Report) && actions.contains(&MessageAction::ReportUser),
        "{actions:?}"
    );
    let (r, m) = (alice_room.clone(), message.clone());
    assert_eq!(
        call("report_message", async move {
            r.report_message(m, "  live report of a message ".into())
                .await
        }),
        Ok(())
    );
    let (r, m) = (alice_room.clone(), message.clone());
    assert_eq!(
        call("report_author", async move {
            r.report_author(m, "live report of its author".into()).await
        }),
        Ok(())
    );
    let (a, uid) = (alice.clone(), user.id.clone());
    let card = call("user_card", async move {
        a.user_card(UserRef::Id { user_id: uid }, None).await
    })
    .unwrap();
    assert!(card.can_report);
    assert_eq!(card.block, BlockAction::NotOffered);
    let (a, uid) = (alice.clone(), user.id.clone());
    assert_eq!(
        call("report_user", async move {
            a.report_user(uid, "live report from the card".into()).await
        }),
        Ok(())
    );

    // What the administrator sees: counts and ids only (the descriptions
    // stay out of the output).
    let alice_id = alice_rest.user_id();
    let by_message = moderation_get(
        &admin,
        "moderation.reports",
        Query::new().push("msgId", &message),
    );
    let reports = by_message["reports"].as_array().unwrap();
    assert_eq!(reports.len(), 1, "reports of the message");
    assert_eq!(reports[0]["reportedBy"]["_id"], alice_id.as_str());
    let trimmed = reports[0]["description"].as_str() == Some("live report of a message");
    assert!(
        trimmed,
        "the message's report has not the trimmed description"
    );
    let users = moderation_get(
        &admin,
        "moderation.userReports",
        Query::new().push("selector", &username),
    );
    let ours: Vec<&serde_json::Value> = users["reports"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["reportedUser"]["_id"] == user.id.as_str())
        .collect();
    assert_eq!(ours.len(), 1, "the user's entry");
    assert_eq!(ours[0]["count"], 2, "two user reports");

    if let Some(id) = sweep.message.clone() {
        let c = admin.0.clone();
        block("moderation.dismissReports", async move {
            c.post_ok(
                "moderation.dismissReports",
                &serde_json::json!({ "msgId": id }),
            )
            .await
        })
        .unwrap_or_else(|e| panic!("moderation.dismissReports: {e}"));
    }
    let c = admin.0.clone();
    let uid = user.id.clone();
    block("moderation.dismissUserReports", async move {
        c.post_ok(
            "moderation.dismissUserReports",
            &serde_json::json!({ "userId": uid }),
        )
        .await
    })
    .unwrap_or_else(|e| panic!("moderation.dismissUserReports: {e}"));
    let left = moderation_get(
        &admin,
        "moderation.reports",
        Query::new().push("msgId", &message),
    );
    assert_eq!(left["total"], 0, "the message's reports dismissed");
    let left = moderation_get(
        &admin,
        "moderation.userReports",
        Query::new().push("selector", &username),
    );
    let still = left["reports"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["reportedUser"]["_id"] == user.id.as_str())
        .count();
    assert_eq!(still, 0, "the user's reports dismissed");
    alice_room.detach();

    // Block and unblock in the direct room.
    let (dm_handle, dm_obs) = open(&alice, &dm.id);
    wait_timeline(&dm_obs, "the direct room", |t| {
        t.first_page_loaded && t.header.send == SendAvailability::Allowed
    });
    let blocker = || {
        let (c, rid) = (alice_rest.0.clone(), dm.id.clone());
        block("subscriptions.getOne", async move {
            c.subscriptions_get_one(&rid).await
        })
        .unwrap()
        .blocker
    };
    let card = || {
        let (a, uid, rid) = (alice.clone(), user.id.clone(), dm.id.clone());
        call("user_card", async move {
            a.user_card(UserRef::Id { user_id: uid }, Some(rid)).await
        })
        .unwrap()
        .block
    };
    assert_eq!(card(), BlockAction::Block);
    let act = |action: MemberAction| {
        let (r, id, name) = (dm_handle.clone(), user.id.clone(), username.clone());
        call("member_action", async move {
            r.member_action(id, name, action).await
        })
    };
    assert_eq!(act(MemberAction::Block), Ok(()));
    assert_eq!(
        dm_handle.snapshot().header.send,
        SendAvailability::YouBlocked
    );
    assert_eq!(card(), BlockAction::Unblock);
    assert_eq!(blocker(), Some(true));
    assert_eq!(act(MemberAction::Unblock), Ok(()));
    assert_eq!(dm_handle.snapshot().header.send, SendAvailability::Allowed);
    assert_eq!(card(), BlockAction::Block);
    assert_ne!(blocker(), Some(true));
    dm_handle.detach();
    assert_eq!(logout(&alice), Ok(()));
    drop(dm_room);
    drop(room);
    drop(sweep);
    assert!(user.delete(), "the throwaway user deleted");
}

/// Blocking a throwaway user (`blk-…`) from a group of alice's: she has no
/// direct room with them, so it is made, and hidden from her list; she
/// ignores them in the group and has them blocked in the room of the two, as
/// her subscriptions read back say. The unblock leaves the ignoring and the
/// room hidden, and a second block finds the room.
/// The group, the direct room and the user are deleted afterwards.
#[test]
fn live_block_from_a_room() {
    use rustket_ffi::{BlockAction, BlockIgnore, BlockOutcome};
    let Some(server) = server() else { return };
    let username = unique("blk").to_lowercase();
    let mut user = UserGuard::create(&server, &username, &format!("{username}pass"));
    let admin = Rest::login(&server, "admin");
    let alice_rest = Rest::login(&server, "alice");
    let room = alice_rest.group("blk", &[&username]);
    let device = Device::new(&server, "live-block-person");
    let (alice, _rec) = device.signed_in("alice");
    let (handle, obs) = open(&alice, &room.rid);
    wait_timeline(&obs, "the group", |t| t.first_page_loaded);
    let card = || {
        let (a, uid, rid) = (alice.clone(), user.id.clone(), room.rid.clone());
        call("user_card", async move {
            a.user_card(UserRef::Id { user_id: uid }, Some(rid)).await
        })
        .unwrap()
    };
    let act = |on: bool| {
        let (a, uid, name) = (alice.clone(), user.id.clone(), username.clone());
        let rid = room.rid.clone();
        call("block_person", async move {
            a.block_person(uid, name, Some(rid), on).await
        })
    };
    let done = |ignore: BlockIgnore| {
        Ok(BlockOutcome {
            ignore,
            failed: None,
        })
    };
    let sub = |rid: &str| {
        let (c, rid) = (alice_rest.0.clone(), rid.to_owned());
        block("subscriptions.getOne", async move {
            c.subscriptions_get_one(&rid).await
        })
        .unwrap()
    };
    let before = card();
    assert_eq!(before.direct_rid, None);
    assert_eq!(before.blocking.action, BlockAction::Block);
    assert!(before.blocking.ignores);

    let blocked = act(true);
    let after = card();
    // Whatever the call answered: a room it made is deleted.
    let dm = after
        .direct_rid
        .clone()
        .unwrap_or_else(|| panic!("no direct room was made: {blocked:?}"));
    let dm_room = admin.guard(dm.clone(), format!("dm with {username}"));
    assert_eq!(blocked, done(BlockIgnore::Ignored));
    assert_eq!(after.blocking.action, BlockAction::Unblock);
    assert_eq!(sub(&dm).blocker, Some(true));
    // The empty room is hidden, and an unblock does not bring it back.
    assert!(!sub(&dm).open, "the new room is hidden");
    let ignored = |s: &rocketchat::models::Subscription| {
        s.ignored.as_ref().is_some_and(|l| l.contains(&user.id))
    };
    assert!(ignored(&sub(&room.rid)));

    assert_eq!(act(false), done(BlockIgnore::NotAsked));
    assert_eq!(card().blocking.action, BlockAction::Block);
    assert_ne!(sub(&dm).blocker, Some(true));
    assert!(!sub(&dm).open, "still hidden");
    assert!(ignored(&sub(&room.rid)), "still ignored in the group");
    assert_eq!(act(true), done(BlockIgnore::NotAsked));
    assert_eq!(card().direct_rid.as_deref(), Some(dm.as_str()));
    assert_eq!(act(false), done(BlockIgnore::NotAsked));
    assert_ne!(sub(&dm).blocker, Some(true));

    handle.detach();
    assert_eq!(logout(&alice), Ok(()));
    drop(dm_room);
    drop(room);
    assert!(user.delete(), "the throwaway user deleted");
}

/// Video calls on a server without a call app (the dev server; that stays
/// so): the header offers one, the options and a start are refused by the
/// provider's code, and no message about it comes to the room (a hint only:
/// the mock's test counts the requests). A call's message as any member can
/// post it has a card, which the server does not know. A card of a real call
/// needs a provider and cannot be made here.
#[test]
fn live_video_call_without_provider() {
    use rustket_ffi::{FfiError, Refusal, VideoCallOffer, VideoCallState};
    let Some(server) = server() else { return };
    let rest = Rest::login(&server, "alice");
    let room = rest.group("vc", &[]);
    let device = Device::new(&server, "live-video-call");
    let (alice, _rec) = device.signed_in("alice");
    let (handle, obs) = open(&alice, &room.rid);
    assert_eq!(
        handle.snapshot().header.video_call,
        Some(VideoCallOffer::Available)
    );
    let none = FfiError::Refused {
        refusal: Refusal::CallsNoProvider,
    };
    let (a, rid) = (alice.clone(), room.rid.clone());
    let options = call("video_call_options", async move {
        a.video_call_options(rid).await
    });
    assert_eq!(options, Err(none.clone()));
    let (a, rid) = (alice.clone(), room.rid.clone());
    let started = call(
        "start_video_call",
        async move { a.start_video_call(rid).await },
    );
    assert_eq!(started, Err(none));

    let call_id = unique("no-such-call");
    let id = rocketchat::ids::random_id();
    let body = serde_json::json!({"message": {
        "_id": id, "rid": room.rid, "msg": "", "t": "videoconf",
        "blocks": [{"type": "video_conf", "blockId": call_id, "callId": call_id,
                    "appId": "videoconf-core"}],
    }});
    block(
        "chat.sendMessage",
        rest.0.post_ok("chat.sendMessage", &body),
    )
    .unwrap_or_else(|e| panic!("chat.sendMessage: {e}"));
    let card = |t: &rustket_ffi::TimelineSnapshot| {
        let row = t.rows.iter().find(|r| r.id == id)?;
        row.call.clone()
    };
    let t = wait_timeline(&obs, "the call's row", |t| card(t).is_some());
    let shown = card(&t).unwrap();
    assert_eq!(shown.call_id, call_id);
    assert_eq!(shown.state, VideoCallState::Loading);
    assert!(
        t.rows
            .iter()
            .all(|r| r.author.username.as_deref() != Some("rocket.cat")),
        "a message about the missing provider"
    );
    handle.set_visible(true);
    support::rooms::shown(&handle, id.clone());
    wait_timeline(&obs, "the card without its call", |t| {
        card(t).is_some_and(|c| c.state == VideoCallState::Unavailable && !c.can_join)
    });
    let a = alice.clone();
    let joined = call("join_video_call", async move {
        a.join_video_call(call_id, false, false).await
    });
    assert_eq!(
        joined,
        Err(FfiError::Refused {
            refusal: Refusal::CallOver
        })
    );
    handle.detach();
    assert_eq!(logout(&alice), Ok(()));
}

/// A room's settings on the dev server, as alice in a channel of her own
/// (named `f11-`): its topic and description changed, made private (its
/// handle goes on and gets a new message), made read-only, archived (not
/// unarchived: `unarchive-room` is an administrator's by default, so the
/// facade refuses it without a request), each seen in `settings` or
/// `details` when the call returns; then deleted, archived, through
/// `Room.delete`, which ends the handle once.
#[test]
fn live_room_settings() {
    use rustket_ffi::{ArchiveAction, RoomClosedReason, RoomKind, RoomSettingsChanges};
    let Some(server) = server() else { return };
    let suffix = rocketchat::ids::random_id_len(10).to_lowercase();
    let alice_rest = Rest::login(&server, "alice");
    let name = format!("f11-{suffix}");
    let created = block(
        "channels.create",
        alice_rest
            .0
            .channels_create(&rocketchat::rest::CreateRoom::new(name.clone())),
    )
    .unwrap_or_else(|e| panic!("channels.create: {e}"));
    // Deletes the room when the test fails before its own delete.
    let guard = alice_rest.guard(created.id, name.clone());
    let rid = guard.rid.clone();
    let device = Device::new(&server, "live-room-settings");
    let (alice, _rec) = device.signed_in("alice");
    let (room, obs) = open(&alice, &rid);
    wait_timeline(&obs, "the room's state", |t| {
        t.header.kind == RoomKind::Channel
    });
    let details = || {
        let r = room.clone();
        call("details", async move { r.details().await }).unwrap()
    };
    let settings = || {
        let r = room.clone();
        call("settings", async move { r.settings().await }).unwrap()
    };
    let save = |changes: RoomSettingsChanges| {
        let r = room.clone();
        call(
            "save_settings",
            async move { r.save_settings(changes).await },
        )
    };
    let archive = |on: bool| {
        let r = room.clone();
        call("set_archived", async move { r.set_archived(on).await })
    };
    let a = details().actions;
    assert!(a.edit && a.delete, "{a:?}");
    assert_eq!(a.archive, ArchiveAction::Archive);
    let s = settings();
    assert_eq!(s.name, name);
    assert!(!s.private && !s.read_only);
    assert!(
        !s.locks.topic && !s.locks.private && !s.locks.read_only,
        "{:?}",
        s.locks
    );

    assert_eq!(
        save(RoomSettingsChanges {
            topic: Some("f11 topic".into()),
            description: Some("f11 line one\nline two".into()),
            ..Default::default()
        }),
        Ok(())
    );
    let s = settings();
    assert_eq!(s.topic, "f11 topic");
    assert_eq!(s.description, "f11 line one\nline two");

    assert_eq!(
        save(RoomSettingsChanges {
            private: Some(true),
            ..Default::default()
        }),
        Ok(())
    );
    assert!(settings().private);
    assert_eq!(details().kind, RoomKind::Private);
    let word = unique("after-private");
    alice_rest.post(&rid, &word);
    wait_timeline(&obs, "a message after the type change", |t| {
        row_with_text(t, &word).is_some()
    });

    assert_eq!(
        save(RoomSettingsChanges {
            read_only: Some(true),
            ..Default::default()
        }),
        Ok(())
    );
    assert!(settings().read_only);
    assert!(details().read_only);

    assert_eq!(archive(true), Ok(()));
    let d = details();
    assert!(d.archived);
    // `unarchive-room` is an administrator's by default (8.9.1): alice may
    // not unarchive, and nothing is asked.
    assert_eq!(d.actions.archive, ArchiveAction::NotOffered);
    assert_eq!(
        archive(false),
        Err(FfiError::Refused {
            refusal: rustket_ffi::Refusal::NotAllowed
        })
    );
    assert!(obs.closed().is_empty());

    let r = room.clone();
    assert_eq!(call("delete", async move { r.delete().await }), Ok(()));
    wait_room(&obs, "the handle ended", |s| {
        (!s.closed.is_empty()).then_some(())
    });
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(obs.closed(), vec![RoomClosedReason::Gone]);
    let r = room.clone();
    assert_eq!(
        call("details", async move { r.details().await }),
        Err(FfiError::UnknownRoom)
    );
    // Deleted through the call it tests: nothing left for the guard.
    std::mem::forget(guard);
    assert_eq!(logout(&alice), Ok(()));
}

/// A room's notification settings on the dev server, as alice in a channel
/// of her own (named `notify-`): each changed, seen in `details` when the
/// call returns and in the server's own subscription, and set back; the
/// settings for computers and e-mail, set before, are as they were.
#[test]
fn live_room_notifications() {
    use rustket_ffi::{PhoneAlert, RoomNotificationsChanges};
    let Some(server) = server() else { return };
    let suffix = rocketchat::ids::random_id_len(10).to_lowercase();
    let alice_rest = Rest::login(&server, "alice");
    let name = format!("notify-{suffix}");
    let created = block(
        "channels.create",
        alice_rest
            .0
            .channels_create(&rocketchat::rest::CreateRoom::new(name.clone())),
    )
    .unwrap_or_else(|e| panic!("channels.create: {e}"));
    let guard = alice_rest.guard(created.id, name);
    let rid = guard.rid.clone();
    block(
        "rooms.saveNotification",
        alice_rest.0.post_ok(
            "rooms.saveNotification",
            &serde_json::json!({"roomId": rid, "notifications": {
                "desktopNotifications": "nothing", "emailNotifications": "mentions",
                "audioNotificationValue": "none"
            }}),
        ),
    )
    .unwrap_or_else(|e| panic!("rooms.saveNotification: {e}"));
    let device = Device::new(&server, "live-room-notifications");
    let (alice, _rec) = device.signed_in("alice");
    let (room, _obs) = open(&alice, &rid);
    let shown = || {
        let r = room.clone();
        call("details", async move { r.details().await })
            .unwrap()
            .notifications
            .expect("offered")
    };
    let save = |changes: RoomNotificationsChanges| {
        let r = room.clone();
        call("save_notifications", async move {
            r.save_notifications(changes).await
        })
    };
    let on_server = || {
        block(
            "subscriptions.getOne",
            alice_rest.0.get::<serde_json::Value>(
                "subscriptions.getOne",
                &rocketchat::rest::Query::new().push("roomId", &rid),
            ),
        )
        .unwrap()["subscription"]
            .clone()
    };
    let before = shown();
    assert!(
        before.on && before.show_counter && before.show_mentions,
        "{before:?}"
    );
    assert_eq!(before.phones, Some(PhoneAlert::Default));
    assert!(before.phones_default.is_some());
    let changed = RoomNotificationsChanges {
        on: Some(false),
        phones: Some(PhoneAlert::Mentions),
        mute_group_mentions: Some(true),
        show_counter: Some(false),
        show_mentions: Some(false),
    };
    assert_eq!(save(changed), Ok(()));
    let now = shown();
    assert!(!now.on && now.mute_group_mentions && !now.show_counter && !now.show_mentions);
    assert_eq!(now.phones, Some(PhoneAlert::Mentions));
    let sub = on_server();
    assert_eq!(sub["disableNotifications"], true, "{sub}");
    assert_eq!(sub["mobilePushNotifications"], "mentions");
    assert_eq!(sub["mobilePrefOrigin"], "subscription");
    let back = RoomNotificationsChanges {
        on: Some(true),
        phones: Some(PhoneAlert::Default),
        mute_group_mentions: Some(false),
        show_counter: Some(true),
        show_mentions: Some(true),
    };
    assert_eq!(save(back), Ok(()));
    assert_eq!(shown(), before);
    let sub = on_server();
    assert_ne!(sub["mobilePrefOrigin"], "subscription", "{sub}");
    assert_eq!(sub["desktopNotifications"], "nothing");
    assert_eq!(sub["emailNotifications"], "mentions");
    assert_eq!(sub["audioNotificationValue"], "none");
    room.detach();
    assert_eq!(logout(&alice), Ok(()));
}

/// Proves that the data a real account saves for offline reading (its rooms
/// and the messages of a room it read) is written while it is live and is
/// gone from the device when `logout` returns.
#[test]
fn live_sign_out_deletes_saved_data() {
    use rustket_core::ServerId;
    use rustket_core::cache::{CacheDb, FILE_NAME, TimelineKey, server_dir};

    let Some(server) = server() else { return };
    let alice_rest = Rest::login(&server, "alice");
    let room = alice_rest.group_named(
        format!("m4-{}", rocketchat::ids::random_id_len(10).to_lowercase()),
        &[],
    );
    let posted = alice_rest.post(&room.rid, "kept for offline reading");
    let device = Device::new(&server, "live-saved-data");
    let (alice, _rec) = device.signed_in("alice");
    let sid = alice.server_id();
    let uid = alice.state().me.expect("me").user_id;
    let (_alice_room, obs) = open(&alice, &room.rid);
    wait_timeline(&obs, "the posted message", |t| {
        t.first_page_loaded && t.rows.iter().any(|r| r.id == posted)
    });
    let dir = server_dir(
        &std::path::Path::new(&device.dirs.data_dir).join("offline"),
        &ServerId(sid),
    );
    let key = TimelineKey::room(room.rid.clone());
    // Opened anew for each look and closed at once.
    poll_until("the room's messages saved", || {
        dir.join(FILE_NAME).exists()
            && CacheDb::open(&dir, &uid)
                .ok()
                .and_then(|(mut db, _)| db.load_timeline(&key).ok().flatten())
                .is_some_and(|t| t.messages.iter().any(|m| m.id == posted))
    });
    assert_eq!(logout(&alice), Ok(()));
    assert!(!dir.exists(), "the saved data outlived the sign-out");
}

/// Proves the own status against the real server: Away with a unique text
/// that clears after 30 minutes, through `set_status` and then
/// `set_status_text` with `Current`, shown by `Me` and held by the server;
/// then alice's status, text and expiry are set back as they were (over
/// REST by the guard when the test fails). Four `users.setStatus` calls,
/// and the server takes five a minute from one address: a rate-limited
/// write or restore waits as the server says (at most 61 s) and is sent
/// once more.
#[test]
fn live_own_status_round_trip() {
    /// One status write; rate-limited (`users.setStatus` takes five calls a
    /// minute from one address), it waits as the server says, as a host
    /// would, and is sent once more.
    fn status_write<F, Fut>(what: &str, write: F) -> Result<(), rustket_ffi::FfiError>
    where
        F: Fn() -> Fut,
        Fut: std::future::Future<Output = Result<(), rustket_ffi::FfiError>> + Send + 'static,
    {
        match call(what, write()) {
            Err(rustket_ffi::FfiError::RateLimited { retry_after_ms }) => {
                std::thread::sleep(rate_limit_wait(retry_after_ms.map(Duration::from_millis)));
                call(what, write())
            }
            other => other,
        }
    }

    use rustket_ffi::{ClearAfter, PresenceStatus, StatusClear};

    let Some(server) = server() else { return };
    let mut before = StatusRestore::read(&server, "alice");
    let device = Device::new(&server, "live-own-status");
    let (account, rec) = device.signed_in("alice");
    let options = {
        let a = account.clone();
        call("status_options", async move { a.status_options().await }).unwrap()
    };
    assert!(options.can_send && options.clear_after && options.text_allowed);
    let text = unique("status");
    let started = chrono::Utc::now().timestamp_millis();
    let clear = StatusClear::After {
        after: ClearAfter::Min30,
        utc_offset_min: 0,
    };
    let a = account.clone();
    assert_eq!(
        status_write("set_status", || {
            let a = a.clone();
            async move { a.set_status(PresenceStatus::Away, clear).await }
        }),
        Ok(())
    );
    let a = account.clone();
    assert_eq!(
        status_write("set_status_text", || {
            let (a, t) = (a.clone(), text.clone());
            async move { a.set_status_text(t, StatusClear::Current).await }
        }),
        Ok(())
    );
    let me = account.state().me.unwrap();
    assert_eq!(me.status, PresenceStatus::Away);
    assert_eq!(me.status_text.as_deref(), Some(text.as_str()));
    let at = me.status_expires_at_ms.expect("an expiry");
    let ended = chrono::Utc::now().timestamp_millis();
    assert!(
        (started + 1_799_000..=ended + 1_800_000).contains(&at),
        "{at}"
    );
    // The server holds it, and its stream's echo leaves `Me` as it is.
    let rest = Rest::login(&server, "alice");
    let held = block("me", rest.0.me()).unwrap();
    assert_eq!(
        held.status_default,
        Some(rocketchat::models::UserStatus::Away)
    );
    assert_eq!(held.status_text.as_deref(), Some(text.as_str()));
    assert_eq!(
        held.status_expires_at.map(|e| e.timestamp_millis()),
        Some(at)
    );
    wait_state(&rec, "Me with the status", |s| {
        s.me.as_ref().is_some_and(|m| {
            m.status == PresenceStatus::Away
                && m.status_text.as_deref() == Some(text.as_str())
                && m.status_expires_at_ms == Some(at)
        })
    });

    // Back as it was, through the facade.
    let clear = before
        .future_expiry()
        .map_or(StatusClear::Never, |e| StatusClear::At {
            at_ms: e.timestamp_millis(),
        });
    let (a, status) = (account.clone(), PresenceStatus::from(before.status));
    assert_eq!(
        status_write("set_status", || {
            let a = a.clone();
            async move { a.set_status(status, clear).await }
        }),
        Ok(())
    );
    let (a, t) = (account.clone(), before.text.clone());
    assert_eq!(
        status_write("set_status_text", || {
            let (a, t) = (a.clone(), t.clone());
            async move { a.set_status_text(t, StatusClear::Current).await }
        }),
        Ok(())
    );
    let held = block("me", rest.0.me()).unwrap();
    assert_eq!(held.status_default, Some(before.status));
    assert_eq!(held.status_text.unwrap_or_default(), before.text.trim());
    assert_eq!(
        held.status_expires_at.map(|e| e.timestamp_millis()),
        before.future_expiry().map(|e| e.timestamp_millis())
    );
    before.restored = true;
    assert_eq!(logout(&account), Ok(()));
}

/// One own write through the facade; rate-limited (the server takes one
/// profile save a minute), it waits as the server says, as a host would, and
/// is sent once more.
fn own_write<T, F, Fut>(what: &str, write: F) -> Result<T, FfiError>
where
    T: Send + 'static,
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = Result<T, FfiError>> + Send + 'static,
{
    match call(what, write()) {
        Err(FfiError::RateLimited { retry_after_ms }) => {
            std::thread::sleep(rate_limit_wait(retry_after_ms.map(Duration::from_millis)));
            call(what, write())
        }
        other => other,
    }
}

/// Proves the own profile against the real server: `profile()` shows
/// alice's record, a unique nickname is saved (the answer and the server
/// hold it), then the nickname she had is saved back through the facade
/// (over REST by the guard when the test fails). Two
/// `users.updateOwnBasicInfo` calls, and the server takes one a minute per
/// client address and route: the second, and the first of a run right after another, wait as
/// the server says (at most 61 s) and are sent once more. The dev server's
/// rate limiter is off (`API_Enable_Rate_Limiter`), so there they pass at
/// once.
#[test]
fn live_profile_save_and_restore() {
    use rustket_ffi::{FieldState, ProfileEdits};

    let nickname = |n: &str| ProfileEdits {
        nickname: Some(n.to_owned()),
        ..ProfileEdits::default()
    };
    let Some(server) = server() else { return };
    let mut before = NicknameRestore::read(&server, "alice");
    let device = Device::new(&server, "live-own-profile");
    let (account, _rec) = device.signed_in("alice");
    let a = account.clone();
    let profile = call("profile", async move { a.profile().await }).unwrap();
    assert!(profile.can_send);
    assert_eq!(profile.username.as_deref(), Some("alice"));
    assert!(profile.email.is_some());
    if profile.nickname.state != FieldState::Editable {
        eprintln!("skipped: alice's nickname cannot be changed from here");
        before.restored = true;
        return;
    }
    // What it shows, passed back, is no change.
    let shown = account
        .check_profile(nickname(&profile.nickname.value))
        .unwrap();
    assert!(!shown.changes);

    let nick = unique("nick");
    let a = account.clone();
    let saved = own_write("save_profile", || {
        let (a, e) = (a.clone(), nickname(&nick));
        async move { a.save_profile(e).await }
    })
    .unwrap();
    assert_eq!(saved.nickname.value, nick);
    let rest = Rest::login(&server, "alice");
    let held = block("me", rest.0.me()).unwrap();
    assert_eq!(held.nickname.as_deref(), Some(nick.as_str()));
    assert!(!account.check_profile(nickname(&nick)).unwrap().changes);

    // Back as it was, through the facade.
    let a = account.clone();
    let back = own_write("save_profile", || {
        let (a, e) = (a.clone(), nickname(&before.nickname));
        async move { a.save_profile(e).await }
    })
    .unwrap();
    assert_eq!(back.nickname.value, profile.nickname.value);
    let held = block("me", rest.0.me()).unwrap();
    assert_eq!(
        held.nickname.unwrap_or_default().trim(),
        before.nickname.trim()
    );
    before.restored = true;
    assert_eq!(logout(&account), Ok(()));
}

/// Proves the own avatar against the real server: a small PNG through
/// `set_avatar` (the facade raises `AvatarChanged` for alice, the server
/// then has a custom avatar), then the default through `reset_avatar` (the
/// guard resets it over REST when the test fails). Skipped, with a printed
/// line, when alice has a custom avatar already: it could not be put back.
#[test]
fn live_avatar_set_and_reset() {
    let Some(server) = server() else { return };
    let Some(mut guard) = AvatarRestore::read(&server, "alice") else {
        return;
    };
    let device = Device::new(&server, "live-own-avatar");
    let (account, rec) = device.signed_in("alice");
    let a = account.clone();
    let profile = call("profile", async move { a.profile().await }).unwrap();
    assert!(profile.avatar.change);
    assert!(profile.avatar.max_bytes >= PNG.len() as u64);
    let path = std::env::temp_dir().join(format!("{}.png", unique("avatar")));
    std::fs::write(&path, PNG).unwrap();
    let file = rustket_ffi::FileToSend {
        path: path.to_string_lossy().into_owned(),
        name: "avatar.png".into(),
        mime: Some("image/png".into()),
        width: None,
        height: None,
    };
    let a = account.clone();
    let set = own_write("set_avatar", || {
        let (a, f) = (a.clone(), file.clone());
        async move { a.set_avatar(f).await }
    });
    let _ = std::fs::remove_file(&path);
    assert_eq!(set, Ok(()));
    wait_seen(&rec, "AvatarChanged for alice", |s| {
        s.notices
            .iter()
            .find(|n| {
                matches!(n, AccountNotice::AvatarChanged { username, .. }
                    if username.as_deref() == Some("alice"))
            })
            .cloned()
    });
    let rest = Rest::login(&server, "alice");
    let etag = || block("me", rest.0.me()).unwrap().avatar_etag;
    poll_until("a custom avatar", || etag().is_some());

    let a = account.clone();
    let reset = own_write("reset_avatar", || {
        let a = a.clone();
        async move { a.reset_avatar().await }
    });
    assert_eq!(reset, Ok(()));
    poll_until("the default avatar", || etag().is_none());
    guard.restored = true;
    assert_eq!(logout(&account), Ok(()));
}

/// Proves the change of the own password and e-mail address against the
/// real server, with a throwaway user that `admin` creates and deletes (no
/// shared user's password, address or factor changes): the factor the
/// facade reports for it (the current password: two-factor is on and the
/// user has no other factor), a wrong proof first (`TwoFactorInvalid`, the
/// old password still logs in), then the change with the current password.
/// Afterwards this session is still signed in (the server keeps the token
/// of the request that changed it) while a second login of the user made
/// before the change is signed out; the new password logs in and the old
/// does not. Then an e-mail change: the profile shows the new address, not
/// verified. Two calls, one field each (`change_password`, then
/// `change_email`). The server takes one change a minute where its rate
/// limiter is on (off on the dev server): a rate-limited change waits as
/// the server says and is sent once more by the test, as a host would.
#[test]
fn live_password_change_keeps_this_session() {
    use rustket_ffi::{CredentialFactor, FieldState};

    let Some(server) = server() else { return };
    let tag = rocketchat::ids::random_id_len(6);
    let old = format!("Old-{tag}-pw#7a");
    let new = format!("New-{tag}-pw#8b");
    let mut user = UserGuard::create(&server, &unique("cred").to_lowercase(), &old);
    let name = user.username.clone();
    let rest_login = |password: &str| {
        let c = client(&server);
        block("REST login", c.login_password(&name, password, None)).map(|r| (c, r))
    };
    // A second session of the user, made before the change.
    let (_second, second) = rest_login(&old).unwrap();

    let device = Device::new(&server, "live-own-credentials");
    let (account, rec) = device.add();
    assert_eq!(login(&account, &name, &old), Ok(LoginOutcome::SignedIn));
    wait_state(&rec, "online and loaded", online);
    let a = account.clone();
    let profile = call("profile", async move { a.profile().await }).unwrap();
    assert_eq!(profile.credentials.factor, CredentialFactor::Password);
    assert_eq!(profile.credentials.password, FieldState::Editable);
    assert_eq!(profile.credentials.email, FieldState::Editable);
    let a = account.clone();
    let policy = call("password_policy", async move { a.password_policy().await }).unwrap();
    assert!(!policy.rules.is_empty(), "the dev server has a policy");
    let checked = account.check_password(new.clone(), new.clone());
    assert!(checked.policy_known && checked.unmet.is_empty() && !checked.mismatch);

    let factor = profile.credentials.factor;
    let change_password = |password: &str, proof: &str| {
        let (a, password, proof) = (account.clone(), password.to_owned(), proof.to_owned());
        own_write("change_password", move || {
            let (a, n, p) = (a.clone(), password.clone(), Some(proof.clone()));
            async move { a.change_password(n, factor, p).await }
        })
    };
    let change_email = |address: &str, proof: &str| {
        let (a, address, proof) = (account.clone(), address.to_owned(), proof.to_owned());
        own_write("change_email", move || {
            let (a, e, p) = (a.clone(), address.clone(), Some(proof.clone()));
            async move { a.change_email(e, factor, p).await }
        })
    };

    // A wrong current password changes nothing.
    assert_eq!(
        change_password(&new, "Wrong-current-pw#1").map(|_| ()),
        Err(FfiError::TwoFactorInvalid)
    );
    let (c, r) = rest_login(&old).expect("the old password still logs in");
    revoke(&server, &r.user_id, &r.auth_token);
    drop(c);

    // The change.
    change_password(&new, &old).unwrap();
    let sid = account.server_id();
    let token = device.token(&sid, &user.id).expect("this session's token");
    let this_session = me_status(&server, &user.id, &token);
    let other_session = me_status(&server, &second.user_id, &second.auth_token);
    eprintln!("after the change: this session {this_session}, the other {other_session}");
    assert_eq!(this_session, 200, "this session was signed out");
    assert_eq!(other_session, 401, "the other session is still signed in");
    let a = account.clone();
    assert!(
        call("profile", async move { a.profile().await }).is_ok(),
        "the account no longer reads its profile"
    );
    assert!(matches!(
        account.state().phase,
        rustket_ffi::AccountPhase::SignedIn
    ));
    let (_, r) = rest_login(&new).expect("the new password logs in");
    revoke(&server, &r.user_id, &r.auth_token);
    assert!(rest_login(&old).is_err(), "the old password still logs in");

    // An e-mail change, with the new password as the proof.
    let address = format!("{}-new@example.com", user.username);
    let p = change_email(&address, &new).unwrap();
    let email = p.email.expect("an address");
    assert_eq!(
        (email.address.as_str(), email.verified),
        (address.as_str(), false)
    );
    let (c, _) = rest_login(&new).unwrap();
    let held = block("me", c.me()).unwrap();
    assert_eq!(
        held.emails
            .as_ref()
            .and_then(|e| e.first())
            .map(|e| e.address.as_str()),
        Some(address.as_str())
    );
    let _ = block("logout", c.logout());

    assert_eq!(logout(&account), Ok(()));
    assert!(user.delete(), "the test user is still there");
}

/// Proves the deletion of the own account against the real server: a fresh
/// user reads the right, is refused with a wrong password (nothing
/// changed), is told of the group it alone owns, and is deleted with the
/// right password once it gives the group up: signed out here without its
/// token, unknown to the server, which refuses the old token. The setting
/// `Accounts_AllowDeleteOwnAccount` is switched on meanwhile and set back to
/// off on every exit but a kill, which the next run repairs; it only adds a
/// right, so tests running beside this one do not notice it.
#[test]
fn live_delete_own_account() {
    use rustket_ffi::{AccountDeletion, DeletionConfirm, DeletionOutcome};

    let Some(server) = server() else { return };
    let mut setting = SettingSwitch::set(&server, "Accounts_AllowDeleteOwnAccount", true);
    let password = format!("Del-{}-pw#7a", rocketchat::ids::random_id_len(6));
    let user = UserGuard::create(&server, &unique("del").to_lowercase(), &password);
    let device = Device::new(&server, "live-delete-account");
    let (account, rec) = device.add();
    assert_eq!(
        login(&account, &user.username, &password),
        Ok(LoginOutcome::SignedIn)
    );
    wait_state(&rec, "online and loaded", online);
    let sid = account.server_id();
    let token = device.token(&sid, &user.id).expect("this session's token");

    // A group with another member and no other owner.
    let c = client(&server);
    block(
        "REST login",
        c.login_password(&user.username, &password, None),
    )
    .unwrap();
    let name = unique("del-owner");
    let group = rocketchat::rest::CreateRoom {
        name: name.clone(),
        members: vec!["alice".to_owned()],
        ..Default::default()
    };
    let group = block("groups.create", c.groups_create(&group)).unwrap();
    // alice becomes its owner with the user's deletion, also by the guard
    // when the test fails: the user goes first, then the group.
    let alice = Rest::login(&server, "alice");
    let mut made = (user, alice.guard(group.id.clone(), name.clone()));
    let user = &mut made.0;

    let a = account.clone();
    let profile = call("profile", async move { a.profile().await }).unwrap();
    assert_eq!(
        profile.deletion,
        AccountDeletion {
            allowed: true,
            confirm: DeletionConfirm::Password
        }
    );
    let delete = |secret: &str, relinquish: bool| {
        let (a, secret) = (account.clone(), secret.to_owned());
        call("delete_own_account", async move {
            a.delete_own_account(secret, relinquish).await
        })
    };
    assert_eq!(delete("not-it", false), Err(FfiError::TwoFactorInvalid));
    assert_eq!(account.state().phase, AccountPhase::SignedIn);
    assert_eq!(
        delete(&password, false),
        Ok(DeletionOutcome::LastOwner {
            new_owner: vec![name.clone()],
            more_new_owner: 0,
            removed: Vec::new(),
            more_removed: 0,
        })
    );
    assert_eq!(account.state().phase, AccountPhase::SignedIn);

    assert_eq!(delete(&password, true), Ok(DeletionOutcome::Deleted));
    let phase = account.state().phase;
    eprintln!("after the deletion: {phase:?}");
    assert!(matches!(phase, AccountPhase::SignedOut { .. }));
    poll_until("the token deleted", || {
        device.token(&sid, &user.id).is_none()
    });
    assert!(user.is_gone(), "the server still knows the user");
    assert_eq!(me_status(&server, &user.id, &token), 401);
    assert!(setting.restore(), "the setting was not set back");
}

// --- end-to-end encryption (opt-in: RUSTKET_TEST_E2E=1) ----------------------

/// Key generation and PBKDF2 run unoptimised in the test build.
const E2E_WAIT: Duration = Duration::from_secs(240);

/// What the encryption live test made and changed, undone when dropped (also
/// when the test fails): its rooms and users deleted, then `E2E_Enable` set
/// back to the value it had. Never panics in `drop`.
struct E2eLive {
    server: String,
    /// Signed out when dropped, after the clean-up (fields drop after
    /// `Drop::drop`).
    _rest: Rest,
    admin: rocketchat::RestClient,
    previous: serde_json::Value,
    users: Vec<String>,
    rooms: Vec<String>,
    done: bool,
}

async fn set_e2e_enable(
    admin: &rocketchat::RestClient,
    value: &serde_json::Value,
) -> rocketchat::Result<()> {
    let _: serde_json::Value = admin
        .post_with(
            "settings/E2E_Enable",
            &serde_json::json!({ "value": value }),
            Some(&rocketchat::auth::TwoFactorCode::password("adminpass")),
        )
        .await?;
    Ok(())
}

async fn read_e2e_enable(admin: &rocketchat::RestClient) -> rocketchat::Result<serde_json::Value> {
    let v: serde_json::Value = admin
        .get("settings/E2E_Enable", &Default::default())
        .await?;
    Ok(v["value"].clone())
}

impl E2eLive {
    fn start(server: &str) -> Self {
        let rest = Rest::login(server, "admin");
        let admin = rest.0.clone();
        let previous = block("read E2E_Enable", read_e2e_enable(&admin)).unwrap();
        let live = Self {
            server: server.to_owned(),
            _rest: rest,
            admin,
            previous,
            users: Vec::new(),
            rooms: Vec::new(),
            done: false,
        };
        block(
            "E2E_Enable on",
            set_e2e_enable(&live.admin, &serde_json::json!(true)),
        )
        .unwrap();
        live
    }

    /// A new user (deleted at the end); its id and password.
    fn user(&mut self, what: &str) -> (String, String, String) {
        let username = unique(what);
        let password = format!("{username}-pw");
        let r: serde_json::Value = block(
            "users.create",
            self.admin.post(
                "users.create",
                &serde_json::json!({
                    "username": username, "email": format!("{username}@rustket.local"),
                    "password": password, "name": format!("Name {username}"),
                    "verified": true, "requirePasswordChange": false,
                }),
            ),
        )
        .unwrap_or_else(|e| panic!("users.create: {e}"));
        let id = r["user"]["_id"].as_str().unwrap().to_owned();
        self.users.push(id.clone());
        (id, username, password)
    }

    async fn undo(
        admin: rocketchat::RestClient,
        rooms: Vec<String>,
        users: Vec<String>,
        previous: serde_json::Value,
    ) -> rocketchat::Result<serde_json::Value> {
        for rid in rooms {
            if let Err(e) = admin.rooms_delete(&rid).await {
                eprintln!("clean-up: deleting a room failed: {e}");
            }
        }
        for id in users {
            let r: rocketchat::Result<serde_json::Value> = admin
                .post(
                    "users.delete",
                    &serde_json::json!({ "userId": id, "confirmRelinquish": true }),
                )
                .await;
            if let Err(e) = r {
                eprintln!("clean-up: deleting a user failed: {e}");
            }
        }
        let mut last = Ok(());
        for _ in 0..5 {
            last = set_e2e_enable(&admin, &previous).await;
            if last.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        last?;
        read_e2e_enable(&admin).await
    }

    /// Undoes everything and answers `E2E_Enable` as read back.
    fn finish(mut self) -> serde_json::Value {
        self.done = true;
        let (rooms, users) = (
            std::mem::take(&mut self.rooms),
            std::mem::take(&mut self.users),
        );
        block_for(
            "clean-up",
            Duration::from_secs(60),
            Self::undo(self.admin.clone(), rooms, users, self.previous.clone()),
        )
        .unwrap_or_else(|e| panic!("restoring E2E_Enable: {e}"))
    }
}

impl Drop for E2eLive {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let (admin, rooms, users, previous) = (
            self.admin.clone(),
            std::mem::take(&mut self.rooms),
            std::mem::take(&mut self.users),
            self.previous.clone(),
        );
        let server = self.server.clone();
        // Its own thread and runtime: a panic may be unwinding here.
        let _ = std::thread::spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            match rt.block_on(Self::undo(admin, rooms, users, previous)) {
                Ok(v) => eprintln!("E2E_Enable on {server} set back to {v}"),
                Err(e) => eprintln!("E2E_Enable on {server} NOT set back: {e}"),
            }
        })
        .join();
    }
}

/// Opt-in (`RUSTKET_TEST_E2E=1`, it turns the server's `E2E_Enable` on for
/// about a minute and always sets it back): a fresh user signs in through
/// the facade, saves the generated passphrase, receives the key of an
/// encrypted group another fresh user made with the core's manager over
/// REST, and reads that user's encrypted message as text marked decrypted;
/// then sends an encrypted answer the other user decrypts, and shows that
/// user's encrypted edit decrypted; then downloads the other user's
/// encrypted file decrypted and uploads one the other user decrypts. Then
/// the reader's key calls: an encrypted group of its own (its first key made
/// here, the switch off and on), a new passphrase a second device unlocks
/// with (the old one refused), and the reset of its keys (signed out, no
/// keys left on the server).
#[test]
fn live_e2e_reads_an_encrypted_message() {
    use rocketchat::models::RoomType;
    use rustket_core::e2e::{E2eConfig, E2eManager, E2eSettings, RoomE2eState};
    use rustket_ffi::{EncryptedMark, Encryption};

    let Some(server) = server() else { return };
    if std::env::var("RUSTKET_TEST_E2E").as_deref() != Ok("1") {
        eprintln!(
            "\n*** SKIPPED: set RUSTKET_TEST_E2E=1 to toggle E2E_Enable on the test server ***\n"
        );
        return;
    }
    let url = rocketchat::ServerUrl::parse(&server).unwrap();
    let mut live = E2eLive::start(&server);
    let (a_id, a_name, a_pass) = live.user("e2e-sender");
    let (_, b_name, b_pass) = live.user("e2e-reader");

    // The reader: a fresh user on the facade, keys made on this device.
    let device = Device::new(&server, "live-e2e");
    let (account, rec) = device.add();
    assert_eq!(
        login(&account, &b_name, &b_pass),
        Ok(LoginOutcome::SignedIn)
    );
    wait_loaded(&rec);
    let deadline = std::time::Instant::now() + E2E_WAIT;
    while account.state().encryption != Encryption::PassphraseToSave {
        assert!(
            std::time::Instant::now() < deadline,
            "no new keys: {:?}",
            account.state().encryption
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    let a = account.clone();
    let words = call("encryption_passphrase", async move {
        a.encryption_passphrase().await
    })
    .unwrap();
    assert!(words.split(' ').count() >= 5);
    let a = account.clone();
    call("encryption_passphrase_saved", async move {
        a.encryption_passphrase_saved().await
    })
    .unwrap();
    assert_eq!(account.state().encryption, Encryption::Ready);

    // The sender: the core's manager over REST.
    let sender = client(&server);
    block(
        "sender login",
        sender.login_password(&a_name, &a_pass, None),
    )
    .unwrap();
    let mgr = E2eManager::new(
        sender.clone(),
        std::sync::Arc::new(rustket_core::secrets::MemoryStore::new()),
        &rustket_core::ServerId("live-e2e".into()),
        &a_id,
        E2eSettings {
            enabled: true,
            ..Default::default()
        },
        E2eConfig {
            auto_distribution: false,
            server_url: Some(url.clone()),
            ..Default::default()
        },
    );
    block_for("sender keys", E2E_WAIT, mgr.start()).unwrap();
    let room = block(
        "groups.create",
        sender.groups_create(&rocketchat::rest::CreateRoom {
            members: vec![b_name.clone()],
            extra_data: Some(serde_json::json!({ "encrypted": true })),
            ..rocketchat::rest::CreateRoom::new(unique("e2e"))
        }),
    )
    .unwrap();
    let rid = room.id.clone();
    live.rooms.push(rid.clone());
    assert_eq!(room.t, RoomType::Private);
    let refresh = |mgr: &E2eManager| {
        let info = block("rooms.info", sender.rooms_info(&rid)).unwrap();
        block("update_room", mgr.update_room(&info));
        let sub = block("subscriptions.getOne", sender.subscriptions_get_one(&rid)).unwrap();
        block("update_subscription", mgr.update_subscription(&sub));
    };
    // Either member may make the room's key (the reader's manager sees the
    // room as soon as it is made): the sender waits for it if so.
    let deadline = std::time::Instant::now() + E2E_WAIT;
    loop {
        refresh(&mgr);
        if mgr.room_state(&rid) == RoomE2eState::Ready {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the sender has no room key: {:?}",
            mgr.room_state(&rid)
        );
        std::thread::sleep(Duration::from_secs(1));
    }
    let out = mgr.encrypt_outgoing(&rid, "a live secret").unwrap();
    let sender_mid = rocketchat::ids::random_id();
    block(
        "e2e send",
        sender.e2e_send_message(
            &rid,
            &sender_mid,
            None,
            false,
            &out.content,
            out.mentions.as_ref(),
        ),
    )
    .unwrap();

    // The reader gets the room key (suggested at the room's creation, or
    // handed out by the sender's distribution) and shows the message.
    let (r, obs) = open(&account, &rid);
    let deadline = std::time::Instant::now() + E2E_WAIT;
    loop {
        let shown = obs.seen.lock().unwrap().timelines.last().is_some_and(|t| {
            row_with_text(t, "a live secret")
                .is_some_and(|row| row.encrypted == Some(EncryptedMark::Decrypted))
        });
        if shown {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the message was not decrypted"
        );
        refresh(&mgr);
        let _ = block("distribution", mgr.run_distribution_once());
        std::thread::sleep(Duration::from_secs(2));
    }

    // The facade writes: its message is stored encrypted (no text on the
    // server) and the sender's manager decrypts it.
    let rr = r.clone();
    let sent_id = call("send", async move {
        rr.send("a live answer".into(), Default::default()).await
    })
    .unwrap();
    let deadline = std::time::Instant::now() + E2E_WAIT;
    let stored = loop {
        let sent = obs.seen.lock().unwrap().timelines.last().is_some_and(|t| {
            t.rows.iter().any(|row| {
                row.id == sent_id
                    && row.delivery == rustket_ffi::Delivery::Sent
                    && row.encrypted == Some(EncryptedMark::Decrypted)
            })
        });
        if sent {
            break block("chat.getMessage", sender.get_message(&sent_id)).unwrap();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the answer was not sent"
        );
        std::thread::sleep(Duration::from_millis(200));
    };
    assert_eq!(stored.t.as_deref(), Some("e2e"));
    assert!(stored.msg.is_empty(), "plain text on the server");
    match mgr.decrypt_message(&stored) {
        rustket_core::e2e::DecryptResult::Decrypted(d) => {
            assert_eq!(d.message.msg.as_deref(), Some("a live answer"));
        }
        _ => panic!("the sender cannot decrypt the facade's message"),
    }

    // The sender edits its message; the facade shows the edit decrypted.
    let edited = mgr
        .encrypt_edit(&rid, "an edited live secret", None, &|_| false)
        .unwrap();
    block(
        "e2e update",
        sender.e2e_update_message(&rid, &sender_mid, &edited.content, edited.mentions.as_ref()),
    )
    .unwrap();
    let deadline = std::time::Instant::now() + E2E_WAIT;
    loop {
        let shown = obs.seen.lock().unwrap().timelines.last().is_some_and(|t| {
            row_with_text(t, "an edited live secret").is_some_and(|row| {
                row.id == sender_mid && row.encrypted == Some(EncryptedMark::Decrypted)
            })
        });
        if shown {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the edit was not decrypted"
        );
        std::thread::sleep(Duration::from_millis(200));
    }

    // Encrypted files: the sender uploads one with the core; the facade
    // shows it encrypted and downloads it decrypted.
    let sent_bytes: Vec<u8> = (0..70_000u32).map(|i| (i % 253) as u8).collect();
    let file_name = format!("{}.bin", unique("e2e-file"));
    let mut prepared = block_for(
        "prepare_upload",
        E2E_WAIT,
        mgr.prepare_upload_async(
            &rid,
            file_name.clone(),
            "application/octet-stream".into(),
            sent_bytes.clone(),
        ),
    )
    .unwrap();
    rustket_core::e2e::files::finish_upload(&mgr, &rid, &mut prepared, None, "", None)
        .unwrap_or_else(|_| panic!("finish_upload failed"));
    let source = rocketchat::rest::UploadSource::Bytes(prepared.encrypted.clone());
    let ws = rustket_core::Workspace::new();
    let confirming = rustket_core::posted_file::Confirming::new(&ws, &rid, None, None);
    block_for(
        "send_upload",
        E2E_WAIT,
        rustket_core::e2e::files::send_upload(
            &mgr,
            &sender,
            &rid,
            None,
            &prepared,
            source,
            "",
            None,
            None,
            &confirming,
        ),
    )
    .unwrap_or_else(|_| panic!("send_upload failed"));
    let t = wait_timeline(&obs, "the encrypted file", |t| {
        t.rows.iter().any(|row| {
            row.encrypted == Some(EncryptedMark::Decrypted)
                && row.attachments.iter().any(|a| a.encrypted)
        })
    });
    let url = t
        .rows
        .iter()
        .flat_map(|row| row.attachments.iter())
        .find_map(|a| match &a.content {
            rustket_ffi::AttachmentContent::File { url, name, .. }
                if a.encrypted && name.as_deref() == Some(file_name.as_str()) =>
            {
                Some(url.clone())
            }
            _ => None,
        })
        .expect("the file's row");
    let a = account.clone();
    let (u, n) = (url.clone(), file_name.clone());
    let got = call("download", async move {
        a.download(u, Some(n), None, None).await
    })
    .unwrap();
    assert_eq!(std::fs::read(&got.path).unwrap(), sent_bytes);

    // The facade uploads one; the sender decrypts its message and its file.
    let dir = std::env::temp_dir().join(unique("rustket-live-e2e-up"));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("answer.bin");
    let answer: Vec<u8> = (0..90_000u32).map(|i| (i % 241) as u8).collect();
    std::fs::write(&path, &answer).unwrap();
    let answer_name = format!("{}.bin", unique("e2e-answer"));
    let file = rustket_ffi::FileToSend {
        path: path.to_string_lossy().into_owned(),
        name: answer_name.clone(),
        mime: None,
        width: None,
        height: None,
    };
    let rr = r.clone();
    call("send_file", async move {
        rr.send_file(file, Default::default()).await
    })
    .unwrap();
    let t = wait_timeline(&obs, "the facade's file posted", |t| {
        t.rows.iter().any(|row| {
            row.encrypted == Some(EncryptedMark::Decrypted)
                && row.attachments.iter().any(|a| {
                    a.encrypted
                        && matches!(&a.content, rustket_ffi::AttachmentContent::File { name, .. }
                            if name.as_deref() == Some(answer_name.as_str()))
                })
        })
    });
    let posted_id = t
        .rows
        .iter()
        .find(|row| {
            row.attachments.iter().any(|a| {
                matches!(&a.content, rustket_ffi::AttachmentContent::File { name, .. }
                    if name.as_deref() == Some(answer_name.as_str()))
            })
        })
        .unwrap()
        .id
        .clone();
    let stored = block("chat.getMessage", sender.get_message(&posted_id)).unwrap();
    assert_eq!(stored.t.as_deref(), Some("e2e"));
    assert!(
        !serde_json::to_string(&stored)
            .unwrap()
            .contains(&answer_name),
        "the file's name in clear on the server"
    );
    let attachment = match mgr.decrypt_message(&stored) {
        rustket_core::e2e::DecryptResult::Decrypted(d) => d
            .message
            .attachments
            .as_ref()
            .and_then(|a| a.first().cloned())
            .expect("the decrypted attachment"),
        _ => panic!("the sender cannot decrypt the facade's file message"),
    };
    assert_eq!(attachment.title.as_deref(), Some(answer_name.as_str()));
    let link = attachment.title_link.clone().unwrap();
    let cipher = block("download", async {
        file_of(sender.download(&link).await?).await
    })
    .unwrap();
    assert_ne!(&cipher[..], &answer[..], "the file is plain on the server");
    let plain = rustket_core::e2e::files::decrypt_download(&attachment, &cipher).unwrap();
    assert_eq!(plain, answer);
    let _ = std::fs::remove_dir_all(&dir);

    r.detach();
    mgr.stop();

    // The reader makes an encrypted group of its own: this device makes its
    // first key; the switch turns it off and on again.
    assert!(account.state().abilities.create_encrypted);
    let a = account.clone();
    let group_name = unique("e2e-own");
    let own = call("create_room", async move {
        a.create_room(rustket_ffi::NewRoom {
            private: true,
            name: group_name,
            topic: None,
            members: Vec::new(),
            read_only: false,
            broadcast: false,
            encrypted: true,
        })
        .await
    })
    .unwrap();
    live.rooms.push(own.clone());
    let (g, gobs) = open(&account, &own);
    wait_timeline(&gobs, "the own group's key", |t| {
        t.header.encryption.encrypted
            && t.header.encryption.key == rustket_ffi::RoomKeyState::Ready
            && t.header.encryption.can_toggle
    });
    for on in [false, true] {
        let gg = g.clone();
        call("set_encrypted", async move { gg.set_encrypted(on).await }).unwrap();
        assert_eq!(g.snapshot().header.encryption.encrypted, on);
    }
    g.detach();

    // A new passphrase: a second device of the reader unlocks with it.
    let new_passphrase = "Live-Quillmore-Harbour-7731-Fig!x".to_owned();
    let a = account.clone();
    let p = new_passphrase.clone();
    call("encryption_change_passphrase", async move {
        a.encryption_change_passphrase(p).await
    })
    .unwrap();
    assert_eq!(account.state().encryption, Encryption::Ready);
    let device2 = Device::new(&server, "live-e2e-2");
    let (account2, rec2) = device2.add();
    assert_eq!(
        login(&account2, &b_name, &b_pass),
        Ok(LoginOutcome::SignedIn)
    );
    wait_loaded(&rec2);
    let deadline = std::time::Instant::now() + E2E_WAIT;
    while !matches!(
        account2.state().encryption,
        Encryption::PassphraseNeeded { .. }
    ) {
        assert!(
            std::time::Instant::now() < deadline,
            "no passphrase prompt: {:?}",
            account2.state().encryption
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    let a2 = account2.clone();
    let words2 = words.clone();
    assert_eq!(
        call("unlock with the old", async move {
            a2.encryption_unlock(words2).await
        }),
        Err(rustket_ffi::FfiError::Refused {
            refusal: rustket_ffi::Refusal::EncryptionPassphraseWrong
        })
    );
    let a2 = account2.clone();
    let p = new_passphrase.clone();
    call("unlock with the new", async move {
        a2.encryption_unlock(p).await
    })
    .unwrap();
    assert_eq!(logout(&account2), Ok(()));
    drop((account2, rec2, device2));

    // The reset of the own keys (a fresh user: the server asks no factor,
    // or the password where it does): signed out, no keys on the server.
    let a = account.clone();
    let mut reset = call("encryption_reset_keys", async move {
        a.encryption_reset_keys(rustket_ffi::CredentialFactor::None, None)
            .await
    });
    if reset
        == Err(rustket_ffi::FfiError::Refused {
            refusal: rustket_ffi::Refusal::SecondFactorRequired,
        })
    {
        let (a, pw) = (account.clone(), b_pass.clone());
        reset = call("encryption_reset_keys", async move {
            a.encryption_reset_keys(rustket_ffi::CredentialFactor::Password, Some(pw))
                .await
        });
    }
    assert_eq!(reset, Ok(()));
    assert!(matches!(
        account.state().phase,
        rustket_ffi::AccountPhase::SignedOut { .. }
    ));
    let again = client(&server);
    block("reader login", again.login_password(&b_name, &b_pass, None)).unwrap();
    let keys = block("fetchMyKeys", again.e2e_fetch_my_keys()).unwrap();
    assert!(keys.public_key.is_none() && keys.private_key.is_none());
    let _ = block("reader logout", again.logout());
    drop((account, rec, device));
    let previous = live.previous.clone();
    let after = live.finish();
    assert_eq!(after, previous, "E2E_Enable after the test");
}

/// The device's push token against the real server, with a throwaway user
/// (deleted at the end) and a made-up token: the server's gateway setting is
/// Rocket.Chat's own, so the facade registers nothing (`OfficialGateway`)
/// and removes a record that is there already; a second login of the user
/// that registers the same token takes the record over (the same record id);
/// a logout removes its login's record; `push.info` as a normal user. With
/// the dev server pushing through another gateway
/// (`dev/setup-push-gateway.sh`) the test fails: switch it off. No message
/// is sent to the user and nothing is registered for a shared user.
#[test]
fn live_push_token_registration() {
    use rocketchat::rest::{PushTokenKind as Kind, PushTokenRemoved};
    use rustket_ffi::{PushStatus, PushTokenKind};
    use serde_json::{Value, json};

    const APP: &str = "rustket-live-test";
    let Some(server) = server() else { return };
    let password = format!("Push-{}-pw#7a", rocketchat::ids::random_id_len(6));
    let mut user = UserGuard::create(&server, &unique("push").to_lowercase(), &password);
    let name = user.username.clone();
    let value = format!("fake-rustket-test-{}", rocketchat::ids::random_id_len(12));
    let rest_login = || {
        let c = client(&server);
        block("REST login", c.login_password(&name, &password, None)).unwrap();
        c
    };
    let remove = |c: &rocketchat::RestClient| {
        block("push.token DELETE", c.push_token_remove(&value)).unwrap()
    };
    let register = |c: &rocketchat::RestClient| -> String {
        let answer: Value = block(
            "push.token POST",
            c.post(
                "push.token",
                &json!({"type": "gcm", "value": value, "appName": APP}),
            ),
        )
        .unwrap();
        answer["result"]["_id"].as_str().unwrap().to_owned()
    };

    let logs = support::account::logs();
    let device = Device::new(&server, "live-push");
    let set_token = |v: String| {
        let rk = device.rk.clone();
        call("set_push_token", async move {
            rk.set_push_token(PushTokenKind::Fcm, v, APP.to_owned())
                .await
        })
        .unwrap();
    };
    let clear_token = || {
        let rk = device.rk.clone();
        call(
            "clear_push_token",
            async move { rk.clear_push_token().await },
        );
    };
    let (account, rec) = device.add();
    assert_eq!(
        login(&account, &name, &password),
        Ok(LoginOutcome::SignedIn)
    );
    wait_state(&rec, "online and loaded", online);
    let push = || account.state().push;

    // The dev server's gateway is Rocket.Chat's own.
    let other = rest_login();
    let info = block("push.info", other.push_info()).unwrap();
    eprintln!("push.info: {info:?}");
    assert_eq!(info.push_gateway_enabled, Some(true));
    assert_eq!(info.default_push_gateway, Some(true));

    // A record an earlier version of the app left under the account's login:
    // the facade removes it and registers nothing.
    let sid = account.server_id();
    let first = device.rest_as(&sid, &user.id);
    register(&first);
    set_token(value.clone());
    poll_until("the official gateway", || {
        push().status == PushStatus::OfficialGateway
    });
    assert_eq!(push().official_gateway, Some(true));
    support::account::wait_log(&logs, &sid, "push token removed");
    assert_eq!(remove(&other), PushTokenRemoved::NoneThere);
    assert_eq!(
        support::account::log_count(&logs, &sid, "push token registered"),
        0
    );
    clear_token();
    poll_until("no token", || push().status == PushStatus::NoToken);

    // The second login takes the record over: the same record, now its
    // login's.
    let first_id = register(&first);
    let second_id = register(&other);
    assert_eq!(
        first_id, second_id,
        "the second login made a record of its own"
    );
    // DELETE removes the user's records with the token, whichever login
    // holds them.
    assert_eq!(remove(&first), PushTokenRemoved::Removed);
    assert_eq!(remove(&other), PushTokenRemoved::NoneThere);

    // A logout removes its login's record.
    let third = rest_login();
    block(
        "push.token POST",
        third.push_token_register(Kind::Gcm, &value, APP),
    )
    .unwrap();
    block("logout", third.logout()).unwrap();
    assert_eq!(
        remove(&other),
        PushTokenRemoved::NoneThere,
        "the record outlived the logout"
    );

    let _ = block("logout", other.logout());
    assert_eq!(logout(&account), Ok(()));
    assert!(user.delete(), "the test user is still there");
}

/// Discussions on the dev server, as alice in a private group of her own:
/// one started from a message (its words the name), one of its own with a
/// first message and bob in it; the list, its search, the row that announces
/// one, and the discussion's details, which name the group.
#[test]
fn live_discussions() {
    use rustket_ffi::{MessageAction, NewDiscussion, RoomsQuery};
    let Some(server) = server() else { return };
    let rest = Rest::login(&server, "alice");
    let group = rest.group("discussions", &[]);
    let word = rocketchat::ids::random_id_len(10).to_lowercase();
    let message = rest.post(&group.rid, &format!("about {word}"));
    let device = Device::new(&server, "live-discussions");
    let (alice, rec) = device.signed_in("alice");
    let (room, obs) = open(&alice, &group.rid);
    wait_timeline(&obs, "the message", |t| {
        t.rows.iter().any(|r| r.id == message)
    });
    let details = |room: &std::sync::Arc<rustket_ffi::Room>| {
        let r = room.clone();
        call("details", async move { r.details().await }).unwrap()
    };
    let d = details(&room);
    assert!(d.discussions && d.start_discussion && !d.team_channels && d.parent.is_none());
    let r = room.clone();
    let id = message.clone();
    let actions = call("actions", async move { r.message_actions(id).await }).unwrap();
    assert!(actions.contains(&MessageAction::StartDiscussion));
    let r = room.clone();
    let id = message.clone();
    let draft = call("draft", async move { r.discussion_draft(Some(id)).await }).unwrap();
    assert_eq!(draft.name, format!("about {word}"));
    assert!(draft.first_message && !draft.encrypted);

    let start = |new: NewDiscussion| {
        let (r, name) = (room.clone(), new.name.clone());
        let made = call("create_discussion", async move {
            r.create_discussion(new).await.map(|d| d.rid)
        });
        let guard = rest.guard_made(&made, &name);
        (made.expect("started"), guard)
    };
    let (of_message, _guard1) = start(NewDiscussion {
        message_id: Some(message.clone()),
        name: draft.name.clone(),
        members: Vec::new(),
        first_message: None,
        again: false,
    });
    wait_list(&rec, "it in the list", |l| row_of(l, &of_message).is_some());
    let own_name = format!("own {word}");
    let (own, _guard2) = start(NewDiscussion {
        message_id: None,
        name: own_name.clone(),
        members: vec!["bob".to_owned()],
        first_message: Some("the first".to_owned()),
        again: false,
    });
    let list = |text: &str| {
        let (r, text) = (room.clone(), text.to_owned());
        call("discussions", async move {
            r.discussions(RoomsQuery { text, offset: 0 }).await
        })
        .unwrap()
    };
    let all = list("");
    assert_eq!(all.total, 2);
    assert_eq!(
        all.rows.iter().map(|r| r.rid.as_str()).collect::<Vec<_>>(),
        [own.as_str(), of_message.as_str()]
    );
    assert!(all.rows.iter().all(|r| r.joined));
    poll_until("the first message counted", || {
        list("").rows[0].messages >= 1
    });
    let found = list(&own_name[..own_name.len() - 1].to_uppercase());
    assert_eq!(found.rows.len(), 1);
    assert_eq!(found.rows[0].name, own_name);
    wait_timeline(&obs, "the rows that announce them", |t| {
        [&own, &of_message].iter().all(|rid| {
            t.rows
                .iter()
                .any(|r| r.discussion.as_ref().is_some_and(|d| d.rid == **rid))
        })
    });
    let (inside, seen) = open(&alice, &own);
    wait_timeline(&seen, "the first message in it", |t| {
        row_with_text(t, "the first").is_some()
    });
    let d = details(&inside);
    assert!(!d.discussions && !d.start_discussion);
    let parent = d.parent.expect("its room");
    assert_eq!(parent.rid, group.rid);
    assert_eq!(parent.name.as_deref(), Some(group.name.as_str()));
    inside.detach();
    room.detach();
    assert_eq!(logout(&alice), Ok(()));
}

/// The team of a test, deleted with its rooms when dropped.
struct TeamGuard(rocketchat::RestClient, String, Vec<String>);

impl Drop for TeamGuard {
    fn drop(&mut self) {
        let (c, name, rooms) = (self.0.clone(), self.1.clone(), self.2.clone());
        let _ = quietly(async move {
            c.post_ok(
                "teams.delete",
                &serde_json::json!({"teamName": name, "roomsToRemove": rooms}),
            )
            .await
        });
    }
}

/// A team's rooms on the dev server: bob, in the team, sees its public
/// channel he is not in and not the private one; alice, who owns it, both.
#[test]
fn live_team_channels() {
    use rustket_ffi::RoomsQuery;
    let Some(server) = server() else { return };
    let rest = Rest::login(&server, "alice");
    let post = |path: &'static str, body: serde_json::Value| {
        block(path, rest.0.post::<serde_json::Value, _>(path, &body))
            .unwrap_or_else(|e| panic!("{path}: {e}"))
    };
    let name = unique("team");
    let team = post(
        "teams.create",
        serde_json::json!({"name": name, "type": 1, "members": ["bob"]}),
    );
    let id = team["team"]["_id"].as_str().unwrap().to_owned();
    let main = team["team"]["roomId"].as_str().unwrap().to_owned();
    let mut guard = TeamGuard(rest.0.clone(), name.clone(), Vec::new());
    let mut rooms = Vec::new();
    for (path, key, kind) in [
        ("channels.create", "channel", "open"),
        ("groups.create", "group", "closed"),
    ] {
        let made = post(
            path,
            serde_json::json!({"name": format!("{name}-{kind}"), "extraData": {"teamId": id}}),
        );
        rooms.push(made[key]["_id"].as_str().unwrap().to_owned());
        guard.2.clone_from(&rooms);
    }
    for (user, expected) in [
        ("alice", vec![("open", true), ("closed", true)]),
        ("bob", vec![("open", false)]),
    ] {
        let device = Device::new(&server, &format!("live-team-{user}"));
        let (account, _rec) = device.signed_in(user);
        let (room, _obs) = open(&account, &main);
        let r = room.clone();
        let d = call("details", async move { r.details().await }).unwrap();
        assert!(d.team_channels, "{user}");
        let list = |text: &str| {
            let (r, text) = (room.clone(), text.to_owned());
            call("team_channels", async move {
                r.team_channels(RoomsQuery { text, offset: 0 }).await
            })
            .unwrap()
        };
        let mut seen: Vec<_> = list("")
            .rows
            .iter()
            .map(|r| (r.name.clone(), r.private, r.joined))
            .collect();
        seen.sort();
        let mut wanted: Vec<_> = expected
            .iter()
            .map(|(k, joined)| (format!("{name}-{k}"), *k == "closed", *joined))
            .collect();
        wanted.sort();
        assert_eq!(seen, wanted, "{user}");
        assert_eq!(list(&format!("{name}-op")).rows.len(), 1, "{user}");
        room.detach();
        assert_eq!(logout(&account), Ok(()));
    }
}
