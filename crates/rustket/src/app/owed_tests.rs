//! A sign-out the server has not confirmed outlives the program. The keyring
//! and the server are the test's own.

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::atomic::Ordering::SeqCst;

use rustket_core::accounts::account_secret_keys;
use rustket_core::config::AppConfig;
use rustket_core::installation::{FOREIGN_KEPT, owed_name};
use rustket_core::policy::{Policy, RawValue, Snapshot, SourceId, Trust, resolve};
use rustket_core::secrets::{SECRETS_FILE, SecretBackend, secret_key};

use super::*;
use crate::app::keyring::tests::{FILE, Home, Run};
use crate::login_mock::LoginMock;

/// As Rocket.Chat answers a token that is not valid any more.
const NOT_LOGGED_IN: (u16, &str) = (
    401,
    r#"{"status":"error","message":"You must be logged in to do this."}"#,
);
const AWAY: (u16, &str) = (502, "Bad gateway");

fn port(server: &LoginMock) -> u16 {
    let url = server.url.as_str().trim_end_matches('/');
    url.rsplit(':').next().unwrap().parse().unwrap()
}

/// `U1` signed in to `server` with the token `T1`, which is in the keyring.
fn signed_in(server: &LoginMock) -> (Home, ServerId) {
    let mut home = Home::new();
    home.ring.locked.store(false, SeqCst);
    let sid = home.saved(port(server), "U1", TOKEN);
    (home, sid)
}

const TOKEN: &str = "token-of-the-first-sign-in";

fn seen(token: &str) -> (String, String, String) {
    ("logout".into(), "U1".into(), token.into())
}

/// The files under `dir` that hold `text`; one just being replaced may be gone.
fn files_with(dir: &Path, text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(files_with(&path, text));
        } else if std::fs::read(&path).is_ok_and(|b| String::from_utf8_lossy(&b).contains(text)) {
            found.push(path.file_name().unwrap().to_string_lossy().into_owned());
        }
    }
    found
}

/// Until `done`, of which no message tells.
async fn wait_for(what: &str, done: impl Fn() -> bool) {
    let limit = tokio::time::Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(tokio::time::Instant::now() < limit, "{what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// `U1` signed out `days` ago and `server` was not told; the token is `late`.
fn owed_for(home: &mut Home, server: &LoginMock, days: i64) {
    let at = chrono::Utc::now().timestamp() - days * 24 * 3600;
    let key = format!(
        "{KEY_PREFIX}:{}:U1:{}",
        server.url.host(),
        home.owed_name(at)
    );
    let entry = Entry {
        url: server.url.as_str().into(),
        user_id: "U1".into(),
        token: "late".into(),
        pins: Vec::new(),
    };
    home.ring.put(&key, &serde_json::to_string(&entry).unwrap());
    home.cfg.owe_revocation(&key);
}

impl Home {
    /// The last part of a key that this installation wrote at `at`.
    fn owed_name(&self, at: i64) -> String {
        owed_name(at, &self.installation())
    }

    fn saved_config(&self) -> AppConfig {
        AppConfig::load(self.dir.path()).unwrap()
    }

    /// The next start, with what the last run left on the disk.
    async fn again(&mut self) -> Run {
        self.cfg = self.saved_config();
        self.plain_start().await
    }

    /// The keys of the keyring that hold `text`.
    fn holding(&self, text: &str) -> Vec<String> {
        let map = self.ring.map.lock().unwrap();
        let holds = map.iter().filter(|(_, v)| v.contains(text));
        holds.map(|(k, _)| k.clone()).collect()
    }
}

impl Run {
    /// The next request that reaches `server`; the app runs meanwhile.
    async fn next(&mut self, server: &mut LoginMock) -> (String, String, String) {
        self.tasks.during(&mut self.app, server.next()).await
    }

    /// The program ends in the middle of its work: the server's answer from now
    /// on reaches nothing of it.
    pub(in crate::app) async fn ends(self) {
        let Self { app, tasks, .. } = self;
        drop(app);
        tasks.end().await;
    }

    async fn owes_nothing(&mut self) {
        let done = |a: &App| a.config.owed_revocations.is_empty() && a.secret_writes.idle();
        self.tasks.until(&mut self.app, done).await;
    }

    /// Until nothing is left to delete.
    async fn clears_the_store(&mut self) {
        let done = |a: &App| a.config.pending_secret_deletions.is_empty() && a.secret_writes.idle();
        self.tasks.until(&mut self.app, done).await;
    }

    /// Until no server is being told, with `n` tokens left to revoke.
    async fn still_owes(&mut self, n: usize) {
        let done = move |a: &App| {
            a.owed.busy.is_empty()
                && a.owed.due.is_some()
                && a.config.owed_revocations.len() == n
                && a.secret_writes.idle()
        };
        self.tasks.until(&mut self.app, done).await;
    }

    pub(in crate::app) fn owed_pause_ends(&mut self) {
        let stamp = self.app.owed.due.expect("a pause runs");
        let task = self.app.update(Message::Owed(Msg::Due(stamp)));
        self.tasks.add(task);
    }

    fn log_out(&mut self, sid: &ServerId) {
        let task = self.app.logout(sid, false);
        self.tasks.add(task);
    }

    fn complains(&self) -> bool {
        let title = t!("app.revoke_failed");
        self.app.toasts.iter().any(|t| t.title == title)
    }
}

/// The program is quit, or ends without a word, while the server still thinks:
/// the next start ends the token, which meanwhile is in the store alone.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_out_cut_short_is_finished_at_the_next_start() {
    for (quit, file) in [(true, false), (false, false), (true, true), (false, true)] {
        if file && !FILE {
            continue;
        }
        let what = format!("quit {quit}, file {file}");
        let mut server = LoginMock::start().await;
        let (mut home, sid) = signed_in(&server);
        if file {
            home.ring.locked.store(true, SeqCst);
            home.ring.map.lock().unwrap().clear();
            let store = rustket_core::secrets::FileStore::new(&home.data());
            store.set(&secret_key(&sid, "U1"), TOKEN).unwrap();
        }
        let mut run = home.plain_start().await;
        assert_eq!(run.token(&sid), Some(TOKEN), "{what}");
        server.hold_logouts();
        run.log_out(&sid);
        assert_eq!(run.next(&mut server).await, seen(TOKEN), "{what}");
        // The server is told first where the store takes its time: the keyrings
        // of all tests share one thread.
        let written = || {
            let mut places = match file {
                true => files_with(&home.data(), KEY_PREFIX),
                false => home.holding(TOKEN),
            };
            places.retain(|p| p == SECRETS_FILE || p.starts_with(KEY_PREFIX));
            !places.is_empty()
        };
        wait_for(&what, written).await;
        if quit {
            run.app.revocations.limit = Duration::from_millis(200);
            let _ = run.app.quit_now();
        } else {
            let signed_out = || {
                let config = home.saved_config();
                !config.server(&sid).unwrap().signed_out.is_empty()
            };
            wait_for(&what, signed_out).await;
        }
        run.ends().await;
        // A write of the file may be on its way when the program ends.
        let keeps: &[&str] = if file { &[SECRETS_FILE] } else { &[] };
        wait_for(&what, || files_with(home.dir.path(), TOKEN) == keeps).await;
        assert!(written(), "{what}");

        server.logouts.add_permits(9);
        let mut run = home.again().await;
        assert_eq!(run.next(&mut server).await, seen(TOKEN), "{what}");
        run.owes_nothing().await;
        // The keyring alone is sure to have deleted what it deleted.
        if !file {
            run.clears_the_store().await;
        }
        run.settle().await;
        assert!(run.at_login(&sid) && !run.complains(), "{what}");
        drop(run);
        assert_eq!(files_with(home.dir.path(), TOKEN), [""; 0], "{what}");
        assert_eq!(home.holding(TOKEN), [""; 0], "{what}");
    }
}

/// Only the server's own word ends it: signed out, or not signed in any more.
/// A gateway's page does not, and nobody is told of a try that fails.
#[tokio::test(flavor = "multi_thread")]
async fn only_the_servers_word_ends_it() {
    for (answer, ends) in [
        (None, true),
        (Some(NOT_LOGGED_IN), true),
        (Some(AWAY), false),
        (Some((401, "Proxy login")), false),
    ] {
        let mut server = LoginMock::start().await;
        let (home, sid) = signed_in(&server);
        let mut run = home.plain_start().await;
        *server.refusal.lock().unwrap() = answer;
        run.log_out(&sid);
        assert_eq!(run.next(&mut server).await, seen(TOKEN));
        if !ends {
            for _ in 0..2 {
                run.still_owes(1).await;
                assert_eq!(home.holding(TOKEN).len(), 1, "{answer:?}");
                run.owed_pause_ends();
                assert_eq!(run.next(&mut server).await, seen(TOKEN));
            }
            run.still_owes(1).await;
            assert!(run.app.owed.pause > FIRST_PAUSE);
            // A server is reached again: at once, not at the pause's end.
            *server.refusal.lock().unwrap() = None;
            run.app.owed.tried = None;
            run.app.owed.soon();
            let task = run.app.owed_after_update();
            run.tasks.add(task);
            assert_eq!(run.next(&mut server).await, seen(TOKEN));
        }
        run.owes_nothing().await;
        run.clears_the_store().await;
        assert_eq!(home.holding(TOKEN), [""; 0], "{answer:?}");
        assert!(!run.complains());
        server.nothing_more().await;
    }
}

/// Neither removing the workspace nor a new sign-in of the same person
/// touches the token that is owed, and it ends that token alone.
#[tokio::test(flavor = "multi_thread")]
async fn it_ends_the_old_token_and_no_other() {
    for removed in [false, true] {
        let mut server = LoginMock::start().await;
        let (mut home, sid) = signed_in(&server);
        let mut run = home.plain_start().await;
        *server.refusal.lock().unwrap() = Some(AWAY);
        if removed {
            let task = run.app.remove_server(&sid);
            run.tasks.add(task);
        } else {
            run.log_out(&sid);
            run.sign_in(&sid, "U1", "T2");
        }
        assert_eq!(run.next(&mut server).await, seen(TOKEN));
        run.still_owes(1).await;
        let _ = run.app.quit_now();
        drop(run);
        let own = secret_key(&sid, "U1");
        let own = home.ring.has(&own);
        assert_eq!(own.as_deref(), (!removed).then_some("T2"));

        *server.refusal.lock().unwrap() = None;
        let mut run = home.again().await;
        assert_eq!(run.next(&mut server).await, seen(TOKEN));
        run.owes_nothing().await;
        run.clears_the_store().await;
        if removed {
            assert!(run.app.servers.is_empty());
        } else {
            assert_eq!(run.token(&sid), Some("T2"));
            assert_eq!(home.holding("T2").len(), 1);
        }
        assert_eq!(home.holding(TOKEN), [""; 0]);
        server.nothing_more().await;
    }
}

/// A token somebody signed in with again is not ended.
#[tokio::test(flavor = "multi_thread")]
async fn a_token_in_use_stays_valid() {
    let mut server = LoginMock::start().await;
    let (home, sid) = signed_in(&server);
    let mut run = home.plain_start().await;
    *server.refusal.lock().unwrap() = Some(AWAY);
    run.log_out(&sid);
    assert_eq!(run.next(&mut server).await, seen(TOKEN));
    run.still_owes(1).await;
    *server.refusal.lock().unwrap() = None;
    run.sign_in(&sid, "U1", TOKEN);
    run.owed_pause_ends();
    run.owes_nothing().await;
    run.clears_the_store().await;
    assert_eq!(run.token(&sid), Some(TOKEN));
    assert_eq!(home.holding(TOKEN), [secret_key(&sid, "U1")]);
    server.nothing_more().await;
}

/// With secrets in memory alone nothing is written, and a sign-out that fails
/// is told, as ever.
#[tokio::test(flavor = "multi_thread")]
async fn in_memory_nothing_waits() {
    let mut server = LoginMock::start().await;
    let (mut home, sid) = signed_in(&server);
    home.ring.locked.store(true, SeqCst);
    home.cfg.ui.secrets_memory_only = true;
    let mut run = home.plain_start().await;
    let memory = run.app.secret_backend.unwrap();
    assert!(memory.is_memory());
    run.send(crate::app::keyring::Msg::SignIn(sid.clone()));
    run.sign_in(&sid, "U1", "T2");
    *server.refusal.lock().unwrap() = Some(AWAY);
    run.log_out(&sid);
    assert_eq!(run.next(&mut server).await, seen("T2"));
    run.tasks
        .until(&mut run.app, |a| !a.toasts.is_empty())
        .await;
    let title = t!("app.revoke_failed").into_owned();
    let told = move |a: &App| a.toasts.iter().any(|t| t.title == title);
    run.tasks.until(&mut run.app, told).await;
    assert!(run.app.config.owed_revocations.is_empty());
    let _ = run.app.quit_now();
    drop(run);
    assert_eq!(files_with(home.dir.path(), "\"T2\""), [""; 0]);
    assert_eq!(home.holding("T2"), [""; 0]);
}

/// After thirty days the token goes without the server's word, and the person
/// is told; a day before it is still tried.
#[tokio::test(flavor = "multi_thread")]
async fn it_ends_after_thirty_days() {
    for (days, over) in [(29, false), (30, true)] {
        let mut server = LoginMock::start().await;
        let (mut home, _) = signed_in(&server);
        owed_for(&mut home, &server, days);
        let mut run = home.plain_start().await;
        run.owes_nothing().await;
        run.clears_the_store().await;
        assert_eq!(home.holding("late"), [""; 0]);
        assert_eq!(run.complains(), over);
        if !over {
            assert_eq!(run.next(&mut server).await, seen("late"));
        }
        server.nothing_more().await;
    }
}

/// A keyring that is locked at the start does not make the token forgotten.
#[tokio::test(flavor = "multi_thread")]
async fn a_locked_keyring_keeps_it() {
    let mut server = LoginMock::start().await;
    let (mut home, sid) = signed_in(&server);
    let waiting = home.saved(1, "U5", "T5");
    let mut run = home.plain_start().await;
    *server.refusal.lock().unwrap() = Some(AWAY);
    run.log_out(&sid);
    assert_eq!(run.next(&mut server).await, seen(TOKEN));
    run.still_owes(1).await;
    let _ = run.app.quit_now();
    drop(run);
    *server.refusal.lock().unwrap() = None;

    home.ring.locked.store(true, SeqCst);
    let mut run = home.again().await;
    let tried = |a: &App| a.owed.tried.is_some() && a.owed.busy.is_empty();
    run.tasks.until(&mut run.app, tried).await;
    run.still_owes(1).await;
    // The next pause is longer than this test waits.
    run.owed_pause_ends();
    run.still_owes(1).await;
    assert!(run.app.owed.pause > FIRST_PAUSE);
    assert!(run.waits(&waiting));
    server.nothing_more().await;
    home.unlock(&run);
    run.focus();
    run.owes_nothing().await;
    assert_eq!(run.next(&mut server).await, seen(TOKEN));
    assert_eq!(run.app.secret_backend, Some(SecretBackend::Keyring));
}

/// A keyring that locks itself while a sign-out waits is not asked again: the
/// server is told from memory, and the entry goes at the next start.
#[tokio::test(flavor = "multi_thread")]
async fn a_keyring_locked_later_is_not_asked() {
    for cancelled in [false, true] {
        let mut server = LoginMock::start().await;
        let (mut home, sid) = signed_in(&server);
        // The purge deletes it, and the sign-out beside that.
        let passphrase = rustket_core::accounts::account_e2e_pending_key(&sid, "U1");
        home.ring.put(&passphrase, "words");
        let mut run = home.plain_start().await;
        *server.refusal.lock().unwrap() = Some(AWAY);
        run.log_out(&sid);
        assert_eq!(run.next(&mut server).await, seen(TOKEN));
        run.still_owes(1).await;
        while home.ring.words_deleted.load(SeqCst) < 2 {
            let a_while = tokio::time::sleep(Duration::from_millis(10));
            run.tasks.during(&mut run.app, a_while).await;
        }
        home.lock(&run, cancelled);
        let asked = home.ring.asked.load(SeqCst);
        for _ in 0..3 {
            run.owed_pause_ends();
            assert_eq!(run.next(&mut server).await, seen(TOKEN));
            run.still_owes(1).await;
        }
        *server.refusal.lock().unwrap() = None;
        run.owed_pause_ends();
        assert_eq!(run.next(&mut server).await, seen(TOKEN));
        run.owes_nothing().await;
        let a_while = tokio::time::sleep(Duration::from_millis(300));
        run.tasks.during(&mut run.app, a_while).await;
        assert_eq!(home.ring.asked.load(SeqCst), asked, "no prompt");
        assert!(!run.complains());
        let _ = run.app.quit_now();
        assert_eq!(home.holding(TOKEN).len(), 1);
        home.unlock(&run);
        drop(run);
        let mut run = home.again().await;
        run.clears_the_store().await;
        assert_eq!(home.holding(TOKEN), [""; 0]);
        server.nothing_more().await;
    }
}

/// The keyring locks itself before the first round: what it does not say is
/// not taken for "there is none".
#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_dialog_forgets_nothing() {
    let mut server = LoginMock::start().await;
    let (mut home, _) = signed_in(&server);
    owed_for(&mut home, &server, 1);
    let mut run = home.plain_start().await;
    run.app.owed.due = Some(0);
    run.settle().await;
    home.lock(&run, true);
    let asked = home.ring.asked.load(SeqCst);
    for _ in 0..3 {
        run.owed_pause_ends();
        run.still_owes(1).await;
    }
    assert_eq!(home.ring.asked.load(SeqCst), asked, "no prompt");
    // A platform that cannot look is asked once, while it was just open.
    run.says(crate::desktop::keyring::Look::CannotTell);
    run.owed_pause_ends();
    run.still_owes(1).await;
    assert_eq!(home.ring.asked.load(SeqCst), asked);
    home.unlock(&run);
    run.owed_pause_ends();
    assert_eq!(run.next(&mut server).await, seen("late"));
    run.owes_nothing().await;
    assert!(!run.complains());
}

/// Whoever signed out behind a cancelled dialog is not signed in by the token
/// that stayed; it is deleted and ended.
#[tokio::test(flavor = "multi_thread")]
async fn a_token_left_by_a_sign_out_signs_nobody_in() {
    let mut server = LoginMock::start().await;
    let (mut home, sid) = signed_in(&server);
    let mut run = home.plain_start().await;
    *server.refusal.lock().unwrap() = Some(AWAY);
    home.lock(&run, true);
    run.log_out(&sid);
    assert_eq!(run.next(&mut server).await, seen(TOKEN));
    let idle = |a: &App| a.owed.busy.is_empty() && a.secret_writes.idle();
    run.tasks.until(&mut run.app, idle).await;
    // Else the store took its time to refuse, and it is tried until the end.
    if run.app.config.owed_revocations.is_empty() {
        assert!(run.complains(), "it could not be kept");
    }
    let _ = run.app.quit_now();
    home.unlock(&run);
    drop(run);
    assert_eq!(home.holding(TOKEN), [secret_key(&sid, "U1")]);

    *server.refusal.lock().unwrap() = None;
    let mut run = home.again().await;
    assert!(run.at_login(&sid));
    assert_eq!(run.next(&mut server).await, seen(TOKEN));
    run.owes_nothing().await;
    run.clears_the_store().await;
    assert_eq!(home.holding(TOKEN), [""; 0]);
    // The next sign-in counts again.
    run.sign_in(&sid, "U1", "T2");
    run.settle().await;
    let _ = run.app.quit_now();
    home.lock(&run, false);
    drop(run);
    assert!(home.again().await.waits(&sid));
}

/// The same for a workspace that was suspended at the start; a personal
/// access token is only deleted, as at the sign-out.
#[tokio::test(flavor = "multi_thread")]
async fn a_token_read_late_signs_nobody_in_either() {
    for personal in [false, true] {
        let mut server = LoginMock::start().await;
        let (mut home, sid) = signed_in(&server);
        home.signed_out(&sid, "U1");
        let entry = home.cfg.server_mut(&sid).unwrap();
        if personal {
            entry.token_kind = Some(rustket_core::config::TokenKind::Pat);
        }
        let https = Snapshot::new(SourceId::Test("admin".into()), Trust::Full)
            .with("RequireHttps", RawValue::Bool(true));
        let https = resolve(&[https], &crate::policy::context());
        let mut run = home.start(https).await;
        let task = run.app.set_policy(Arc::default());
        run.tasks.add(task);
        run.settle().await;
        assert!(run.at_login(&sid));
        if !personal {
            assert_eq!(run.next(&mut server).await, seen(TOKEN));
        }
        run.owes_nothing().await;
        run.clears_the_store().await;
        assert_eq!(home.holding(TOKEN), [""; 0]);
        server.nothing_more().await;
    }
}

/// A workspace removed, or signed in to anew, while its saved token could not
/// be read: the server is told once the keyring is back, also when it came
/// back while the login page was open.
#[tokio::test(flavor = "multi_thread")]
async fn a_token_replaced_while_it_waited_is_ended() {
    for (removed, early) in [(true, false), (false, false), (false, true)] {
        let what = format!("removed {removed}, early {early}");
        let mut server = LoginMock::start().await;
        let (mut home, sid) = signed_in(&server);
        home.ring.locked.store(true, SeqCst);
        let mut run = home.plain_start().await;
        run.settle().await;
        assert!(run.waits(&sid), "{what}");
        if removed {
            let task = run.app.remove_server(&sid);
            run.tasks.add(task);
        } else {
            run.send(crate::app::keyring::Msg::SignIn(sid.clone()));
            if early {
                // Something else has it opened.
                let other = home.saved(1, "U5", "T5");
                run.app.config.add_server(home.cfg.servers[1].clone());
                run.app.keyring.proxy_waits = true;
                run.app.proxy.saved = crate::proxy::Saved::Unreadable;
                home.unlock(&run);
                run.focus();
                run.settle().await;
                assert!(run.at_login(&sid) && !run.app.servers.contains_key(&other));
            }
            run.sign_in(&sid, "U1", "T2");
        }
        run.settle().await;
        home.unlock(&run);
        run.focus();
        assert_eq!(run.next(&mut server).await, seen(TOKEN), "{what}");
        run.owes_nothing().await;
        run.clears_the_store().await;
        assert_eq!(home.holding(TOKEN), [""; 0], "{what}");
        if !removed {
            assert_eq!(run.token(&sid), Some("T2"));
            assert_eq!(home.holding("T2"), [secret_key(&sid, "U1")]);
        }
        server.nothing_more().await;
    }
}

/// Quitting does not wait for another try of a token that is stored.
#[tokio::test(flavor = "multi_thread")]
async fn quitting_does_not_wait_for_a_retry() {
    let mut server = LoginMock::start().await;
    let (mut home, _) = signed_in(&server);
    owed_for(&mut home, &server, 1);
    server.hold_logouts();
    let mut run = home.plain_start().await;
    assert_eq!(run.next(&mut server).await, seen("late"));
    assert_eq!(run.app.revocations.running(), 0);
    let _ = run.app.quit_now();
    assert_eq!(home.saved_config().owed_revocations.len(), 1);
}

/// Whoever's token is given up is told, also when it could never be read.
#[tokio::test(flavor = "multi_thread")]
async fn it_is_told_when_the_store_stays_locked() {
    let server = LoginMock::start().await;
    let (mut home, _) = signed_in(&server);
    owed_for(&mut home, &server, 31);
    home.ring.locked.store(true, SeqCst);
    let mut run = home.plain_start().await;
    run.owes_nothing().await;
    assert!(run.complains());
    let host = server.url.host();
    assert!(run.app.toasts.iter().any(|t| t.body.contains(&host)));
}

/// Signed out while the clock was years ahead: the thirty days count from now.
#[tokio::test(flavor = "multi_thread")]
async fn a_moment_in_the_future_counts_as_now() {
    let mut server = LoginMock::start().await;
    let (mut home, _) = signed_in(&server);
    owed_for(&mut home, &server, -3650);
    *server.refusal.lock().unwrap() = Some(AWAY);
    let mut run = home.plain_start().await;
    assert_eq!(run.next(&mut server).await, seen("late"));
    run.still_owes(1).await;
    let key = run.app.config.owed_revocations[0].clone();
    assert!(owed_since(&key) <= chrono::Utc::now().timestamp());
    run.clears_the_store().await;
    assert_eq!(home.holding("late"), [key]);
}

/// The program ended after the config named the key and before the store had
/// it: the account's own copy is ended before it is deleted.
#[tokio::test(flavor = "multi_thread")]
async fn a_key_without_an_entry_takes_the_accounts_own_copy() {
    let mut server = LoginMock::start().await;
    let (mut home, sid) = signed_in(&server);
    let mut run = home.plain_start().await;
    let record = run.app.owe(&sid, &Credentials::new("U1", TOKEN));
    for key in account_secret_keys(&sid, "U1") {
        run.app.config.mark_secret_deletion(&key);
    }
    let _ = run.app.save_config();
    let _ = run.app.quit_now();
    drop((record, run));
    let mut run = home.again().await;
    assert_eq!(run.next(&mut server).await, seen(TOKEN));
    run.owes_nothing().await;
    run.clears_the_store().await;
    assert_eq!(home.holding(TOKEN), [""; 0]);
}

/// "Never store secrets in a file", switched on while a sign-out waits in the
/// file: tried at once, then until the program ends, without a word.
#[tokio::test(flavor = "multi_thread")]
async fn without_the_file_it_is_tried_until_the_end() {
    if !FILE {
        return;
    }
    let mut server = LoginMock::start().await;
    let (home, sid) = signed_in(&server);
    home.ring.locked.store(true, SeqCst);
    home.ring.map.lock().unwrap().clear();
    let store = rustket_core::secrets::FileStore::new(&home.data());
    store.set(&secret_key(&sid, "U1"), TOKEN).unwrap();
    let mut run = home.plain_start().await;
    *server.refusal.lock().unwrap() = Some(AWAY);
    run.log_out(&sid);
    assert_eq!(run.next(&mut server).await, seen(TOKEN));
    run.still_owes(1).await;
    let task = run.app.set_secrets_memory_only(true);
    run.tasks.add(task);
    assert_eq!(run.next(&mut server).await, seen(TOKEN), "at once");
    run.still_owes(1).await;
    assert_eq!(files_with(home.dir.path(), TOKEN), [""; 0]);
    assert!(!run.complains());
    server.hold_logouts();
    run.owed_pause_ends();
    assert_eq!(run.next(&mut server).await, seen(TOKEN));
    assert_eq!(run.app.revocations.running(), 1, "the last chance");
    *server.refusal.lock().unwrap() = None;
    server.logouts.add_permits(9);
    run.owes_nothing().await;
}

/// The purge of the account's token waits until the store has the other copy.
#[tokio::test(flavor = "multi_thread")]
async fn a_purge_waits_for_the_record() {
    let server = LoginMock::start().await;
    let (home, sid) = signed_in(&server);
    let mut run = home.plain_start().await;
    let record = run.app.owe(&sid, &Credentials::new("U1", TOKEN)).unwrap();
    let own = secret_key(&sid, "U1");
    run.app.config.mark_secret_deletion(&own);
    let purge = run.app.purge_pending_secrets();
    run.tasks.add(purge);
    let a_while = tokio::time::sleep(Duration::from_millis(500));
    run.tasks.during(&mut run.app, a_while).await;
    assert!(home.ring.has(&own).is_some());
    assert!(record.settle(async { Err("away".into()) }).await == End::Waits);
    let idle = |a: &App| a.secret_writes.idle();
    run.tasks.until(&mut run.app, idle).await;
    let holding = home.holding(TOKEN);
    assert!(holding.len() == 1 && holding[0] != own);
}

/// A slow store holds the request up for a moment only.
#[tokio::test(flavor = "multi_thread")]
async fn a_slow_store_does_not_hold_the_request() {
    let mut server = LoginMock::start().await;
    let (home, sid) = signed_in(&server);
    let mut run = home.plain_start().await;
    server.hold_logouts();
    home.ring.slow.store(true, SeqCst);
    run.log_out(&sid);
    assert_eq!(run.next(&mut server).await, seen(TOKEN));
    let own = account_secret_keys(&sid, "U1")[0].clone();
    assert_eq!(home.holding(TOKEN), std::slice::from_ref(&own));
    home.ring.slow.store(false, SeqCst);
    let idle = |a: &App| a.secret_writes.idle();
    run.tasks.until(&mut run.app, idle).await;
    let holding = home.holding(TOKEN);
    assert!(holding.len() == 1 && holding[0] != own);
}

/// An entry the store refused is not asked for again while the keyring only
/// stays open; it is once the keyring comes back.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_entry_is_not_asked_for_again() {
    let mut server = LoginMock::start().await;
    let (mut home, _) = signed_in(&server);
    owed_for(&mut home, &server, 1);
    let key = home.cfg.owed_revocations[0].clone();
    home.ring.refused.lock().unwrap().insert(key);
    let mut run = home.plain_start().await;
    let tried = |a: &App| a.owed.tried.is_some() && a.owed.busy.is_empty();
    run.tasks.until(&mut run.app, tried).await;
    run.still_owes(1).await;
    let asked = home.ring.asked.load(SeqCst);
    for _ in 0..3 {
        run.owed_pause_ends();
        run.still_owes(1).await;
    }
    assert_eq!(home.ring.asked.load(SeqCst), asked, "no prompt");
    home.ring.refused.lock().unwrap().clear();
    run.app.owed.store_is_back();
    let task = run.app.owed_after_update();
    run.tasks.add(task);
    assert_eq!(run.next(&mut server).await, seen("late"));
    run.owes_nothing().await;
}

/// ... and is given up in its time all the same.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_entry_still_ends_after_thirty_days() {
    let mut server = LoginMock::start().await;
    let (mut home, _) = signed_in(&server);
    let at = chrono::Utc::now().timestamp() - KEPT.as_secs() as i64 + 3;
    let key = format!(
        "{KEY_PREFIX}:{}:U1:{}",
        server.url.host(),
        home.owed_name(at)
    );
    home.ring.put(&key, "never read");
    home.ring.refused.lock().unwrap().insert(key.clone());
    home.cfg.owe_revocation(&key);
    let mut run = home.plain_start().await;
    let tried = |a: &App| a.owed.tried.is_some() && a.owed.busy.is_empty();
    run.tasks.until(&mut run.app, tried).await;
    while !is_over(&key, chrono::Utc::now().timestamp()) {
        let a_while = tokio::time::sleep(Duration::from_millis(50));
        run.tasks.during(&mut run.app, a_while).await;
    }
    if !run.app.config.owed_revocations.is_empty() {
        run.still_owes(1).await;
        run.owed_pause_ends();
    }
    run.owes_nothing().await;
    assert!(run.complains());
    server.nothing_more().await;
}

/// The token of an account that had signed out, not readable at the start, is
/// ended before it is deleted; a personal access token is only deleted.
#[tokio::test(flavor = "multi_thread")]
async fn a_signed_out_token_not_read_at_the_start_is_ended() {
    for (personal, refused) in [(false, false), (false, true), (true, false)] {
        let what = format!("personal {personal}, refused {refused}");
        let mut server = LoginMock::start().await;
        let (mut home, sid) = signed_in(&server);
        let waiting = home.saved(1, "U5", "T5");
        home.signed_out(&sid, "U1");
        let entry = home.cfg.server_mut(&sid).unwrap();
        if personal {
            entry.token_kind = Some(TokenKind::Pat);
        }
        for key in account_secret_keys(&sid, "U1") {
            home.cfg.mark_secret_deletion(&key);
        }
        let [own, private] = account_secret_keys(&sid, "U1");
        home.ring.put(&private, "private");
        if refused {
            home.ring.refused.lock().unwrap().insert(own.clone());
        } else {
            home.ring.locked.store(true, SeqCst);
        }
        let mut run = home.plain_start().await;
        run.settle().await;
        assert!(run.at_login(&sid), "{what}");
        assert_eq!(home.holding(TOKEN), [own], "{what}");
        // No server is told of it: it goes as soon as the keyring is open.
        assert_eq!(home.holding("private").is_empty(), refused, "{what}");
        assert_eq!(run.waits(&waiting), !refused, "{what}");
        home.ring.refused.lock().unwrap().clear();
        home.unlock(&run);
        run.send(crate::app::keyring::Msg::TryAgain);
        if !personal {
            assert_eq!(run.next(&mut server).await, seen(TOKEN), "{what}");
        }
        run.settle().await;
        run.owes_nothing().await;
        run.clears_the_store().await;
        assert_eq!(home.holding(TOKEN), [""; 0], "{what}");
        assert_eq!(home.holding("private"), [""; 0], "{what}");
        assert!(run.at_login(&sid), "{what}");
        assert_eq!(run.token(&waiting), Some("T5"), "{what}");
        server.nothing_more().await;
    }
}

/// While the keyring is locked the person signs in anew and out again: that
/// token goes from the file, and the one in the keyring is ended later, not
/// written over.
#[tokio::test(flavor = "multi_thread")]
async fn a_token_in_the_file_does_not_outlive_its_sign_out() {
    if !FILE {
        return;
    }
    for out_before in [false, true] {
        let mut server = LoginMock::start().await;
        let (mut home, sid) = signed_in(&server);
        let own = secret_key(&sid, "U1");
        home.ring.locked.store(true, SeqCst);
        if out_before {
            home.signed_out(&sid, "U1");
            for key in account_secret_keys(&sid, "U1") {
                home.cfg.mark_secret_deletion(&key);
            }
        }
        let in_file = |home: &Home| {
            let file = rustket_core::secrets::FileStore::new(&home.data());
            file.get(&own).unwrap()
        };
        let mut run = home.plain_start().await;
        run.settle().await;
        assert_eq!(run.waits(&sid), !out_before);
        if !out_before {
            run.send(crate::app::keyring::Msg::SignIn(sid.clone()));
        }
        run.sign_in(&sid, "U1", "T2");
        run.settle().await;
        assert_eq!(in_file(&home).as_deref(), Some("T2"));
        run.log_out(&sid);
        assert_eq!(run.next(&mut server).await, seen("T2"));
        run.owes_nothing().await;
        assert_eq!(in_file(&home), None, "signed out before: {out_before}");
        assert_eq!(home.holding(TOKEN), std::slice::from_ref(&own));
        let _ = run.app.quit_now();
        home.unlock(&run);
        drop(run);

        let mut run = home.again().await;
        assert_eq!(run.next(&mut server).await, seen(TOKEN));
        run.owes_nothing().await;
        run.clears_the_store().await;
        assert!(run.at_login(&sid));
        assert_eq!(home.holding(TOKEN), [""; 0]);
        server.nothing_more().await;
    }
}

/// Where the store does not take the record, at once or late, the account's
/// own token stays until the server's word, for the next start.
#[tokio::test(flavor = "multi_thread")]
async fn a_record_not_taken_leaves_the_accounts_own_token() {
    for (late, away) in [(false, true), (true, true), (false, false), (true, false)] {
        let what = format!("late {late}, away {away}");
        let mut server = LoginMock::start().await;
        let (mut home, sid) = signed_in(&server);
        let mut run = home.plain_start().await;
        *server.refusal.lock().unwrap() = away.then_some(AWAY);
        home.ring.no_records.store(true, SeqCst);
        home.ring.slow.store(late, SeqCst);
        run.log_out(&sid);
        assert_eq!(run.next(&mut server).await, seen(TOKEN), "{what}");
        let told = |a: &App| a.owed.busy.is_empty();
        run.tasks.until(&mut run.app, told).await;
        home.ring.slow.store(false, SeqCst);
        if !away {
            run.clears_the_store().await;
            assert_eq!(home.holding(TOKEN), [""; 0], "{what}");
            continue;
        }
        let idle = |a: &App| a.secret_writes.idle();
        run.tasks.until(&mut run.app, idle).await;
        // Nor does a later purge take it.
        let purge = run.app.purge_pending_secrets();
        run.tasks.add(purge);
        run.tasks.until(&mut run.app, idle).await;
        assert_eq!(home.holding(TOKEN), [secret_key(&sid, "U1")], "{what}");
        let _ = run.app.quit_now();
        drop(run);

        *server.refusal.lock().unwrap() = None;
        home.ring.no_records.store(false, SeqCst);
        let mut run = home.again().await;
        assert_eq!(run.next(&mut server).await, seen(TOKEN), "{what}");
        run.owes_nothing().await;
        run.clears_the_store().await;
        assert!(run.at_login(&sid), "{what}");
        assert_eq!(home.holding(TOKEN), [""; 0], "{what}");
    }
}

/// Nothing is kept for a later start that could not use it: of a removed
/// workspace, or of an account that signed in again and out.
#[tokio::test(flavor = "multi_thread")]
async fn a_record_not_taken_keeps_nothing_useless() {
    for (removed, late) in [(true, false), (true, true), (false, false)] {
        let mut server = LoginMock::start().await;
        let (home, sid) = signed_in(&server);
        let mut run = home.plain_start().await;
        *server.refusal.lock().unwrap() = Some(AWAY);
        home.ring.no_records.store(true, SeqCst);
        home.ring.slow.store(late, SeqCst);
        if removed {
            let task = run.app.remove_server(&sid);
            run.tasks.add(task);
            assert_eq!(run.next(&mut server).await, seen(TOKEN));
            let told = |a: &App| a.owed.busy.is_empty();
            run.tasks.until(&mut run.app, told).await;
            home.ring.slow.store(false, SeqCst);
        } else {
            run.log_out(&sid);
            assert_eq!(run.next(&mut server).await, seen(TOKEN));
            let idle = |a: &App| a.owed.busy.is_empty() && a.secret_writes.idle();
            run.tasks.until(&mut run.app, idle).await;
            home.ring.no_records.store(false, SeqCst);
            run.sign_in(&sid, "U1", "T2");
            run.settle().await;
            run.log_out(&sid);
            assert_eq!(run.next(&mut server).await, seen("T2"));
        }
        run.clears_the_store().await;
        assert_eq!(home.ring.has(&secret_key(&sid, "U1")), None);
    }
}

/// The policy of now decides: a server it suspends is told nothing, and the
/// exceptions of a removed workspace count only where it allows any.
#[tokio::test(flavor = "multi_thread")]
async fn the_policy_of_now_decides() {
    let admin = |key: &str, value: RawValue| -> Policy {
        let admin = Snapshot::new(SourceId::Test("admin".into()), Trust::Full).with(key, value);
        resolve(&[admin], &crate::policy::context())
    };
    let mut server = LoginMock::start().await;
    let (mut home, sid) = signed_in(&server);
    let mut run = home.plain_start().await;
    *server.refusal.lock().unwrap() = Some(AWAY);
    let task = run.app.remove_server(&sid);
    run.tasks.add(task);
    assert_eq!(run.next(&mut server).await, seen(TOKEN));
    run.still_owes(1).await;
    let _ = run.app.quit_now();
    drop(run);
    *server.refusal.lock().unwrap() = None;
    home.cfg = home.saved_config();
    let https = admin("RequireHttps", RawValue::Bool(true));
    let mut run = home.start(https).await;
    run.still_owes(1).await;
    server.nothing_more().await;
    let task = run.app.set_policy(Arc::default());
    run.tasks.add(task);
    run.owed_pause_ends();
    run.owes_nothing().await;
    assert_eq!(run.next(&mut server).await, seen(TOKEN));

    let url = ServerUrl::parse("https://gone.test").unwrap();
    let pins = [PinnedCertificate {
        host: "gone.test".into(),
        sha256: "11".repeat(32),
    }];
    assert_eq!(run.app.owed_pins(&url, &pins).len(), 1);
    let none = admin("AllowCertificateExceptions", RawValue::Bool(false));
    run.app.policy = Arc::new(none);
    assert!(run.app.owed_pins(&url, &pins).is_empty());
    run.app.policy = Arc::new(admin("RequireHttps", RawValue::Bool(true)));
    let plain = ServerUrl::parse("http://gone.test").unwrap();
    assert!(run.app.owed_tls(&plain, &[]).is_none());
}

/// Nothing of a token reaches a debug output.
#[test]
fn no_token_in_a_debug_output() {
    let entry = Entry {
        url: "http://a.test".into(),
        user_id: "U1".into(),
        token: "secret".into(),
        pins: Vec::new(),
    };
    let found = Found(vec![("key-U1".into(), Stored::Found(Box::new(entry)))]);
    for m in [
        Msg::Read(found),
        Msg::Ended("key-U1".into(), End::Waits, true),
    ] {
        let shown = format!("{:?}", Message::Owed(m));
        assert!(
            !shown.contains("secret") && !shown.contains("U1"),
            "{shown}"
        );
    }
}

/// Another computer signed out and shares `config.toml`: its purge is done, and
/// nothing is pending. This one's own sign-in is not touched.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_out_on_another_computer_ends_nothing_here() {
    let mut server = LoginMock::start().await;
    let (mut home, sid) = signed_in(&server);
    let [_, private] = account_secret_keys(&sid, "U1");
    home.ring.put(&private, "private key");
    home.cfg.installation = Some("theirs".into());
    home.cfg
        .mark_signed_out(&sid, "U1", chrono::Utc::now().timestamp());
    let theirs = home.cfg.server(&sid).unwrap().signed_out.clone();
    let mut run = home.plain_start().await;
    run.settle().await;
    let a_while = tokio::time::sleep(Duration::from_millis(500));
    run.tasks.during(&mut run.app, a_while).await;
    server.nothing_more().await;
    assert_eq!(run.token(&sid), Some(TOKEN));
    assert_eq!(home.holding(TOKEN), [secret_key(&sid, "U1")]);
    assert!(home.ring.has(&private).is_some());
    // Its own sign-out leaves the other mark alone, and signs only itself out.
    run.log_out(&sid);
    assert_eq!(run.next(&mut server).await, seen(TOKEN));
    run.settle().await;
    let marks = &run.app.config.server(&sid).unwrap().signed_out;
    assert_eq!((marks.len(), &marks[..1]), (2, &theirs[..]));
    run.sign_in(&sid, "U1", "T2");
    run.settle().await;
    assert_eq!(run.app.config.server(&sid).unwrap().signed_out, theirs);
    run.saves_and_ends().await;
    let run = home.again().await;
    assert_eq!(run.token(&sid), Some("T2"));
}

/// ... also while the other computer has still to delete what it has saved: that
/// is on its own list, and this one's unsaved E2E password stays too.
#[tokio::test(flavor = "multi_thread")]
async fn what_another_computer_deletes_stays_here() {
    let mut server = LoginMock::start().await;
    let (mut here, sid) = signed_in(&server);
    let words = rustket_core::accounts::account_e2e_pending_key(&sid, "U1");
    here.ring.put(&words, "twelve words");
    here.installation();
    // It signs out without its keyring.
    let mut there = Home::new();
    there.cfg = here.cfg.clone();
    there.ring.put(&secret_key(&sid, "U1"), "theirs");
    there.ring.put(&words, "other words");
    let mut run = there.plain_start().await;
    assert!(run.waits(&sid));
    run.send(crate::app::keyring::Msg::SignIn(sid.clone()));
    run.sign_in(&sid, "U1", "T2");
    run.settle().await;
    run.log_out(&sid);
    assert_eq!(run.next(&mut server).await, seen("T2"));
    run.settle().await;
    let deletes = run.app.config.pending_secret_deletions.clone();
    assert!(deletes.contains(&secret_key(&sid, "U1")) && deletes.contains(&words));
    run.saves_and_ends().await;

    here.cfg = there.saved_config();
    let mut run = here.plain_start().await;
    run.settle().await;
    let a_while = tokio::time::sleep(Duration::from_millis(500));
    run.tasks.during(&mut run.app, a_while).await;
    server.nothing_more().await;
    assert_eq!(run.token(&sid), Some(TOKEN));
    assert!(here.ring.has(&words).is_some());
    run.saves_and_ends().await;

    // The other one still does it once it can.
    there.cfg = here.saved_config();
    there.ring.locked.store(false, SeqCst);
    let mut run = there.plain_start().await;
    assert_eq!(run.next(&mut server).await, seen("theirs"));
    run.owes_nothing().await;
    run.clears_the_store().await;
    assert!(run.at_login(&sid));
    assert_eq!(
        (there.ring.has(&words), there.holding("theirs").len()),
        (None, 0)
    );
}

/// Without an id of its own no mark counts, and the file it lies in is kept.
#[tokio::test(flavor = "multi_thread")]
async fn an_installation_id_that_cannot_be_read_marks_nothing() {
    let mut server = LoginMock::start().await;
    let (mut home, sid) = signed_in(&server);
    home.signed_out(&sid, "U1");
    owed_for(&mut home, &server, 1);
    let marks = home.cfg.server(&sid).unwrap().signed_out.clone();
    let owed = home.cfg.owed_revocations.clone();
    let file = home.data().join(rustket_core::installation::FILE);
    std::fs::write(&file, "damaged").unwrap();
    let mut run = home.plain_start().await;
    run.settle().await;
    assert_eq!(run.token(&sid), Some(TOKEN));
    server.nothing_more().await;
    // A sign-out is told at once and leaves no note.
    run.log_out(&sid);
    assert_eq!(run.next(&mut server).await, seen(TOKEN));
    run.settle().await;
    assert!(run.at_login(&sid));
    assert_eq!(run.app.config.server(&sid).unwrap().signed_out, marks);
    assert_eq!(run.app.config.owed_revocations, owed);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "damaged");
}

/// ... and a token that the other computer still owes stays in the shared file.
#[tokio::test(flavor = "multi_thread")]
async fn what_another_computer_owes_is_not_forgotten_here() {
    let mut server = LoginMock::start().await;
    let (mut home, sid) = signed_in(&server);
    let at = chrono::Utc::now().timestamp();
    let key = format!(
        "{KEY_PREFIX}:{}:U1:{}",
        server.url.host(),
        owed_name(at, "theirs")
    );
    home.cfg.owe_revocation(&key);
    let mut run = home.plain_start().await;
    run.settle().await;
    let a_while = tokio::time::sleep(Duration::from_millis(500));
    run.tasks.during(&mut run.app, a_while).await;
    assert_eq!(run.token(&sid), Some(TOKEN));
    server.nothing_more().await;
    assert_eq!(run.app.config.owed_revocations, [key]);
    // It goes by its age, without a word and without a deletion here.
    drop(run);
    let old = format!(
        "{KEY_PREFIX}:h:U1:{}",
        owed_name(at - FOREIGN_KEPT, "theirs")
    );
    home.cfg.owed_revocations = vec![old];
    let mut run = home.plain_start().await;
    run.settle().await;
    assert_eq!(run.app.config.owed_revocations, [""; 0]);
    assert!(run.app.config.pending_secret_deletions.is_empty() && !run.complains());
}

/// Takes the shared settings from one computer to the other.
fn share(from: &Home, to: &Home) {
    let file = |home: &Home| home.dir.path().join(rustket_core::config::CONFIG_FILE);
    std::fs::copy(file(from), file(to)).unwrap();
}

/// The settings that both computers use as they run: `there` saves anything,
/// with the file as `here` left it.
async fn saves_last(mut other: Run, there: &Home, here: &Home) {
    share(here, there);
    let task = other.app.save_config();
    other.tasks.add(task);
    other.saves_and_ends().await;
    share(there, here);
}

/// Another computer started while this one was signed out, and saves after this
/// one signed in again: the sign-out does not come back.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_out_that_is_over_does_not_come_back_from_another_computer() {
    for locked in [false, true] {
        let mut server = LoginMock::start().await;
        let (home, sid) = signed_in(&server);
        let [_, private] = account_secret_keys(&sid, "U1");
        home.ring.locked.store(locked, SeqCst);
        let mut run = home.plain_start().await;
        run.settle().await;
        if locked {
            run.send(crate::app::keyring::Msg::SignIn(sid.clone()));
            run.sign_in(&sid, "U1", "T1b");
            run.settle().await;
        }
        run.log_out(&sid);
        let _ = run.next(&mut server).await;
        run.settle().await;
        run.app.writer.as_ref().unwrap().flush();
        assert!(!home.saved_config().servers[0].signed_out.is_empty());

        let there = Home::new();
        there.ring.locked.store(false, SeqCst);
        there.installation();
        share(&home, &there);
        let mut other = there.start_as_it_is(Policy::default()).await;
        other.settle().await;

        if locked {
            home.unlock(&run);
            run.focus();
            run.settle().await;
            run.clears_the_store().await;
            run.owes_nothing().await;
        }
        run.sign_in(&sid, "U1", "T2");
        run.settle().await;
        run.clears_the_store().await;
        home.ring.put(&private, "private key");
        run.saves_and_ends().await;
        saves_last(other, &there, &home).await;

        server.forget_seen();
        let mut run = home.start_as_it_is(Policy::default()).await;
        run.settle().await;
        let a_while = tokio::time::sleep(Duration::from_millis(500));
        run.tasks.during(&mut run.app, a_while).await;
        server.nothing_more().await;
        assert_eq!(run.token(&sid), Some("T2"), "locked {locked}");
        assert_eq!(home.holding("T2"), [secret_key(&sid, "U1")]);
        assert!(home.ring.has(&private).is_some(), "locked {locked}");
    }
}

/// ... and what this one noted after the other one's start is not lost: the
/// server is still told.
#[tokio::test(flavor = "multi_thread")]
async fn what_is_owed_here_outlives_a_save_of_another_computer() {
    let mut server = LoginMock::start().await;
    let (home, sid) = signed_in(&server);
    let mut run = home.plain_start().await;
    run.settle().await;
    let there = Home::new();
    there.ring.locked.store(false, SeqCst);
    there.installation();
    share(&home, &there);
    let mut other = there.start_as_it_is(Policy::default()).await;
    other.settle().await;

    *server.refusal.lock().unwrap() = Some(AWAY);
    run.log_out(&sid);
    assert_eq!(run.next(&mut server).await, seen(TOKEN));
    run.still_owes(1).await;
    run.saves_and_ends().await;
    saves_last(other, &there, &home).await;

    *server.refusal.lock().unwrap() = None;
    let mut run = home.start_as_it_is(Policy::default()).await;
    assert_eq!(run.next(&mut server).await, seen(TOKEN));
    run.owes_nothing().await;
    run.clears_the_store().await;
    assert!(run.at_login(&sid));
    assert_eq!(home.holding(TOKEN), [""; 0]);
}
