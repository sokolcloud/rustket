//! Starts with a keyring that is locked, asks, or comes later. The keyring is
//! a store of the test's own.

#![allow(clippy::unwrap_used)]

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};

use futures::StreamExt as _;
use futures::future::BoxFuture;
use rustket_core::accounts::account_secret_keys;
use rustket_core::config::{AppConfig, ProxyMode, ProxyPrefs, ServerEntry, TokenKind};
use rustket_core::policy::{Policy, RawValue, Snapshot, SourceId, Trust, resolve};
use rustket_core::secrets::{
    BACKEND_FILE, FileStore, HostSecretError, HostSecrets, HostStore, KeyringStore, SECRETS_FILE,
    SecretError, SecretStore, SwitchableStore, open_report_with, secret_key,
};

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use super::*;
use crate::app::Flags;
use crate::app::session::tests::login_result;
use crate::proxy::Secret;
use crate::screens::login;

/// A keyring that outlives the app.
#[derive(Default)]
pub(in crate::app) struct Ring {
    pub(in crate::app) map: Mutex<HashMap<String, String>>,
    pub(in crate::app) locked: AtomicBool,
    /// Entries it does not give out.
    pub(in crate::app) refused: Mutex<HashSet<String>>,
    /// Reads, writes and deletes: each may bring a prompt up.
    pub(in crate::app) asked: AtomicUsize,
    /// Locked, and its dialog is cancelled each time: a search finds nothing.
    pub(in crate::app) cancelled: AtomicBool,
    /// It takes its time to store a token to revoke.
    pub(in crate::app) slow: AtomicBool,
    /// It takes no token to revoke.
    pub(in crate::app) no_records: AtomicBool,
}

impl Ring {
    fn ask(&self) -> Result<(), HostSecretError> {
        self.asked.fetch_add(1, SeqCst);
        if self.locked.load(SeqCst) {
            return Err(HostSecretError::Unavailable("locked".into()));
        }
        Ok(())
    }

    pub(in crate::app) fn put(&self, key: &str, value: &str) {
        self.map.lock().unwrap().insert(key.into(), value.into());
    }

    pub(in crate::app) fn has(&self, key: &str) -> Option<String> {
        self.map.lock().unwrap().get(key).cloned()
    }

    pub(in crate::app) fn store(self: &Arc<Self>) -> KeyringStore {
        let host: Arc<dyn HostSecrets> = self.clone();
        KeyringStore::with_store(HostStore::credential_store(host), HashMap::new())
    }
}

impl HostSecrets for Ring {
    fn get(&self, _: &str, key: &str) -> Result<Option<Vec<u8>>, HostSecretError> {
        self.ask()?;
        if self.cancelled.load(SeqCst) {
            return Ok(None);
        }
        if self.refused.lock().unwrap().contains(key) {
            return Err(HostSecretError::Unavailable("refused".into()));
        }
        Ok(self.has(key).map(String::into_bytes))
    }
    fn set(&self, _: &str, key: &str, value: &[u8]) -> Result<(), HostSecretError> {
        self.ask()?;
        if self.cancelled.load(SeqCst) {
            return Err(HostSecretError::Unavailable("dismissed".into()));
        }
        while self.slow.load(SeqCst) && key.starts_with("rustket-revoke:") {
            std::thread::sleep(Duration::from_millis(10));
        }
        if self.no_records.load(SeqCst) && key.starts_with("rustket-revoke:") {
            return Err(HostSecretError::Unavailable("dismissed".into()));
        }
        self.put(key, std::str::from_utf8(value).unwrap());
        Ok(())
    }
    fn delete(&self, _: &str, key: &str) -> Result<bool, HostSecretError> {
        self.ask()?;
        if self.cancelled.load(SeqCst) {
            return Ok(false);
        }
        Ok(self.map.lock().unwrap().remove(key).is_some())
    }
}

/// What a look says, and how often one was taken.
struct Door {
    ring: Arc<Ring>,
    says: Mutex<Look>,
    looks: AtomicUsize,
}

impl Access for Door {
    fn looks(&self) -> bool {
        *self.says.lock().unwrap() != Look::CannotTell
    }
    fn look(&self) -> BoxFuture<'static, Look> {
        self.looks.fetch_add(1, SeqCst);
        Box::pin(std::future::ready(*self.says.lock().unwrap()))
    }
    fn open(&self) -> Result<KeyringStore, SecretError> {
        Ok(self.ring.store())
    }
}

/// Runs the app's tasks beside the test, as the runtime does, and hands their
/// messages back; they end with it.
pub(in crate::app) struct Driver {
    tasks: tokio::task::JoinSet<()>,
    messages: (UnboundedSender<Message>, UnboundedReceiver<Message>),
}

impl Default for Driver {
    fn default() -> Self {
        Self {
            tasks: Default::default(),
            messages: unbounded_channel(),
        }
    }
}

impl Driver {
    pub(in crate::app) fn add(&mut self, task: Task<Message>) {
        let Some(mut actions) = iced_runtime::task::into_stream(task) else {
            return;
        };
        let messages = self.messages.0.clone();
        self.tasks.spawn(async move {
            while let Some(action) = actions.next().await {
                if let iced_runtime::Action::Output(m) = action {
                    let _ = messages.send(m);
                }
            }
        });
    }

    /// Runs the app until `end` has come.
    pub(in crate::app) async fn during<T>(
        &mut self,
        app: &mut App,
        end: impl Future<Output = T>,
    ) -> T {
        tokio::pin!(end);
        loop {
            let m = tokio::select! {
                r = &mut end => return r,
                m = self.messages.1.recv() => m.unwrap(),
            };
            let task = app.update(m);
            self.add(task);
        }
    }

    pub(in crate::app) async fn until(&mut self, app: &mut App, done: impl Fn(&App) -> bool) {
        let all = async {
            while !done(app) {
                let m = self.messages.1.recv().await.unwrap();
                let task = app.update(m);
                self.add(task);
            }
        };
        let limit = Duration::from_secs(60);
        tokio::time::timeout(limit, all).await.expect("too long");
    }

    /// Stops the tasks and waits until none runs: one in the middle of a step
    /// outlives a mere drop.
    pub(in crate::app) async fn end(mut self) {
        self.tasks.shutdown().await;
    }
}

/// The app's folder and the keyring, over several starts.
pub(in crate::app) struct Home {
    pub(in crate::app) dir: tempfile::TempDir,
    pub(in crate::app) ring: Arc<Ring>,
    pub(in crate::app) cfg: AppConfig,
}

pub(in crate::app) struct Run {
    pub(in crate::app) app: App,
    door: Arc<Door>,
    pub(in crate::app) tasks: Driver,
}

impl Home {
    /// The last run had the keyring; now it is locked.
    pub(in crate::app) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("data")).unwrap();
        std::fs::write(dir.path().join("data").join(BACKEND_FILE), "keyring").unwrap();
        let mut cfg = AppConfig::default();
        crate::legal::accept_terms(&mut cfg);
        let ring = Arc::new(Ring::default());
        ring.locked.store(true, SeqCst);
        Self { dir, ring, cfg }
    }

    pub(in crate::app) fn data(&self) -> std::path::PathBuf {
        self.dir.path().join("data")
    }

    /// A workspace, `uid` signed in to it last.
    fn server(&mut self, port: u16, uid: Option<&str>) -> ServerId {
        let mut entry = ServerEntry::new(format!("http://127.0.0.1:{port}"), format!("S{port}"));
        entry.user_id = uid.map(str::to_owned);
        entry.token_kind = Some(TokenKind::Login);
        self.cfg.add_server(entry)
    }

    /// ... with its token in the keyring.
    pub(in crate::app) fn saved(&mut self, port: u16, uid: &str, token: &str) -> ServerId {
        let sid = self.server(port, Some(uid));
        self.ring.put(&secret_key(&sid, uid), token);
        sid
    }

    pub(in crate::app) async fn start(&self, policy: Policy) -> Run {
        self.cfg.save(self.dir.path()).unwrap();
        let (mut app, _) = App::new(Flags {
            config_dir: Some(self.dir.path().to_owned()),
            cache_dir: Some(self.dir.path().join("cache")),
            secrets: SecretsMode::Memory,
            policy: Arc::new(policy),
            ..Flags::default()
        });
        let door = Arc::new(Door {
            ring: self.ring.clone(),
            says: Mutex::new(match self.ring.locked.load(SeqCst) {
                true => Look::Locked,
                false => Look::Unlocked,
            }),
            looks: AtomicUsize::new(0),
        });
        app.keyring.access = Some(door.clone());
        let (wanted, file) = (app.startup_token_reads(), app.secrets_file_policy());
        let proxy = app.wants_proxy_password();
        let (ring, data) = (self.ring.store(), self.data());
        let ready = tokio::task::spawn_blocking(move || {
            let (store, _) = SwitchableStore::opened(open_report_with(ring, Some(data), file));
            let notices = vec![t!("app.keyring_unreachable").into_owned()];
            crate::app::secrets::read_secrets(store, notices, wanted, proxy)
        });
        let task = app.update(Message::SecretsReady(ready.await.unwrap()));
        let mut tasks = Driver::default();
        tasks.add(task);
        Run { app, door, tasks }
    }

    pub(in crate::app) async fn plain_start(&self) -> Run {
        self.start(Policy::default()).await
    }

    /// The keyring locks itself; whoever is asked cancels its dialog or, not
    /// `cancelled`, gets an error.
    pub(in crate::app) fn lock(&self, run: &Run, cancelled: bool) {
        self.ring.locked.store(!cancelled, SeqCst);
        self.ring.cancelled.store(cancelled, SeqCst);
        run.says(Look::Locked);
    }

    pub(in crate::app) fn unlock(&self, run: &Run) {
        self.ring.cancelled.store(false, SeqCst);
        self.ring.locked.store(false, SeqCst);
        run.says(Look::Unlocked);
    }
}

impl Run {
    pub(in crate::app) fn says(&self, look: Look) {
        *self.door.says.lock().unwrap() = look;
    }

    pub(in crate::app) fn send(&mut self, m: Msg) {
        let task = self.app.update(Message::Keyring(m));
        self.tasks.add(task);
    }

    /// Lets the pause that runs end.
    fn pause_ends(&mut self) {
        let stamp = self.app.keyring.due.expect("a pause runs");
        self.send(Msg::Due(stamp));
    }

    pub(in crate::app) fn focus(&mut self) {
        self.app.keyring.looked = None;
        let task = self.app.update(Message::WindowFocused(true));
        self.tasks.add(task);
    }

    /// Until nothing looks, reads or writes any more.
    pub(in crate::app) async fn settle(&mut self) {
        let quiet = |a: &App| {
            !a.keyring.looking
                && !a.keyring.trying
                && a.secret_writes.idle()
                && !a.secrets_switching
                && a.servers.values().all(|s| !s.restoring)
        };
        self.tasks.until(&mut self.app, quiet).await;
    }

    pub(in crate::app) fn waits(&self, sid: &ServerId) -> bool {
        let s = &self.app.servers[sid];
        assert!(!s.keyring_wait || s.login.is_none() && s.credentials.is_none());
        s.keyring_wait
    }

    pub(in crate::app) fn token(&self, sid: &ServerId) -> Option<&str> {
        let creds = self.app.servers[sid].credentials.as_ref();
        creds.map(|c| c.auth_token.as_str())
    }

    pub(in crate::app) fn at_login(&self, sid: &ServerId) -> bool {
        self.app.servers[sid].login.is_some()
    }

    fn looks(&self) -> usize {
        self.door.looks.load(SeqCst)
    }

    /// The texts of the page of `sid`.
    fn page(&self, sid: &ServerId) -> Vec<String> {
        crate::tree_probe::texts(crate::screens::keyring_wait::view(
            "S",
            sid,
            self.app.keyring.shown(),
        ))
    }

    fn told(&self, text: &str) -> bool {
        self.app.toasts.iter().any(|t| t.body == text)
    }

    pub(in crate::app) fn sign_in(&mut self, sid: &ServerId, uid: &str, token: &str) {
        let done = login::Message::LoginDone(Ok(login_result(uid, token)));
        let task = self.app.update(Message::Login(sid.clone(), done));
        self.tasks.add(task);
    }
}

fn file_holds(data: &Path, text: &str) -> bool {
    std::fs::read_to_string(data.join(SECRETS_FILE)).is_ok_and(|s| s.contains(text))
}

/// The Mac App Store flavor keeps no secrets in a file.
pub(in crate::app) const FILE: bool = !cfg!(feature = "mas");

/// Per account what is shown and done: a sign-in in the keyring waits, one
/// that can be read starts, an account without one is at its login page. When
/// the keyring opens the first starts too, and what the file held moves over.
#[tokio::test]
async fn each_account_shows_and_does_its_own() {
    let mut home = Home::new();
    let locked = home.saved(1, "U1", "T1");
    let signed_out = home.saved(2, "U2", "T2");
    home.cfg.server_mut(&signed_out).unwrap().signed_out = true;
    let deleted = home.saved(3, "U3", "T3");
    home.cfg.mark_secret_deletion(&secret_key(&deleted, "U3"));
    let nobody = home.server(4, None);
    let readable = home.saved(5, "U5", if FILE { "old" } else { "T5" });
    let key = secret_key(&readable, "U5");
    if FILE {
        FileStore::new(&home.data()).set(&key, "T5").unwrap();
    }
    let gone = home.server(6, Some("U6"));

    let mut run = home.plain_start().await;
    assert_eq!(run.app.secret_backend == Some(SecretBackend::File), FILE);
    assert!(run.waits(&locked) && run.waits(&gone));
    assert_eq!(run.token(&readable), FILE.then_some("T5"));
    for sid in [&signed_out, &deleted, &nobody] {
        assert!(run.at_login(sid) && !run.waits(sid));
    }
    for text in ["wait", "wait_looks", "wait_again", "wait_anew"] {
        let key = format!("app.keyring_{text}");
        let text = t!(&key).into_owned();
        assert!(run.page(&locked).contains(&text), "{text}");
    }
    assert!(run.told(&t!("app.keyring_unreachable")));

    home.unlock(&run);
    run.focus();
    run.settle().await;
    assert_eq!(run.token(&locked), Some("T1"));
    assert!(run.at_login(&gone), "nothing of it was saved");
    assert_eq!(run.token(&readable), Some("T5"));
    for sid in [&signed_out, &deleted, &nobody] {
        assert!(run.at_login(sid), "nothing is brought back");
    }
    assert_eq!(run.app.secret_backend, Some(SecretBackend::Keyring));
    assert_eq!(home.ring.has(&key).as_deref(), Some("T5"), "the newer one");
    assert_eq!(home.ring.has(&secret_key(&deleted, "U3")), None);
    assert!(!home.data().join(SECRETS_FILE).exists());
    assert!(!run.told(&t!("app.keyring_unreachable")));
    assert_eq!(run.told(&t!("app.keyring_migrated", count = 1)), FILE);
    assert!(run.app.keyring.due.is_none(), "nothing waits any more");
}

/// A locked keyring is looked at and never asked by Rustket itself; the pauses
/// grow to their limit, and a window without the focus looks no more often.
#[tokio::test]
async fn a_locked_keyring_is_only_looked_at() {
    let mut home = Home::new();
    let sid = home.saved(1, "U1", "T1");
    let mut run = home.plain_start().await;
    run.settle().await;
    let asked = home.ring.asked.load(SeqCst);
    let mut pauses = Vec::new();
    for looks in 0..8 {
        assert_eq!(run.looks(), looks, "one look a pause");
        pauses.push(run.app.keyring.pause.as_secs());
        run.pause_ends();
        run.settle().await;
    }
    assert_eq!(pauses, [10, 20, 40, 80, 160, 300, 300, 300]);
    // An older pause ends nothing.
    run.send(Msg::Due(0));
    assert_eq!(run.looks(), 8);
    // The focus looks at once, but not over and over.
    run.focus();
    run.settle().await;
    let task = run.app.update(Message::WindowFocused(true));
    run.tasks.add(task);
    run.settle().await;
    assert_eq!(run.looks(), 9);
    assert_eq!(home.ring.asked.load(SeqCst), asked, "no prompt");
    assert!(run.waits(&sid));

    home.unlock(&run);
    run.pause_ends();
    run.settle().await;
    assert_eq!(run.token(&sid), Some("T1"));
}

/// Who says no in the keyring's own dialog is not asked again until the
/// keyring was locked in between, or on "Try again".
#[tokio::test]
async fn a_refusal_is_not_followed_by_the_next_prompt() {
    let mut home = Home::new();
    let sid = home.saved(1, "U1", "T1");
    let mut run = home.plain_start().await;
    let failed = t!("app.keyring_wait_refused").into_owned();
    assert!(!run.page(&sid).contains(&failed));
    // Unlocked by its own word, but it gives nothing out.
    *run.door.says.lock().unwrap() = Look::Unlocked;
    run.focus();
    run.settle().await;
    assert!(run.waits(&sid) && run.page(&sid).contains(&failed));
    let asked = home.ring.asked.load(SeqCst);
    for _ in 0..3 {
        run.focus();
        run.settle().await;
    }
    assert_eq!(home.ring.asked.load(SeqCst), asked);
    *run.door.says.lock().unwrap() = Look::Locked;
    run.focus();
    run.settle().await;
    *run.door.says.lock().unwrap() = Look::Unlocked;
    run.focus();
    run.settle().await;
    let again = home.ring.asked.load(SeqCst);
    assert!(again > asked, "locked in between");
    run.send(Msg::TryAgain);
    run.settle().await;
    assert!(home.ring.asked.load(SeqCst) > again, "the person asked");
}

/// The same after a refusal that no look came before: at the start's own read,
/// and on "Try again".
#[tokio::test]
async fn a_refusal_without_a_look_before_is_one_too() {
    for at_start in [true, false] {
        let mut home = Home::new();
        let sid = home.saved(1, "U1", "T1");
        let key = secret_key(&sid, "U1");
        home.ring.refused.lock().unwrap().insert(key);
        home.ring.locked.store(!at_start, SeqCst);
        let mut run = home.plain_start().await;
        run.settle().await;
        if !at_start {
            home.unlock(&run);
            run.send(Msg::TryAgain);
            run.settle().await;
        }
        assert!(run.waits(&sid));
        let asked = home.ring.asked.load(SeqCst);
        for _ in 0..3 {
            run.focus();
            run.settle().await;
        }
        assert_eq!(home.ring.asked.load(SeqCst), asked, "start {at_start}");
        home.ring.refused.lock().unwrap().clear();
        run.send(Msg::TryAgain);
        run.settle().await;
        assert_eq!(run.token(&sid), Some("T1"));
    }
}

/// A try that ended while the keyring was still locked, or by its time limit,
/// is no refusal: once the dialog is answered the account signs in.
#[tokio::test]
async fn a_dialog_answered_late_still_signs_in() {
    for look in [Look::Locked, Look::Unlocked] {
        let mut home = Home::new();
        let sid = home.saved(1, "U1", "T1");
        let mut run = home.plain_start().await;
        run.says(look);
        if look == Look::Locked {
            run.send(Msg::TryAgain);
        } else {
            run.app.keyring.unlocked = true;
            let failure = Failure {
                text: "time".into(),
                timed_out: true,
            };
            run.send(Msg::Tried(None, Box::new(Err(failure))));
        }
        run.settle().await;
        assert!(run.waits(&sid) && run.app.keyring.failed);
        home.unlock(&run);
        run.focus();
        run.settle().await;
        assert_eq!(run.token(&sid), Some("T1"), "{look:?}");
    }
}

/// A keyring whose dialog is cancelled says that there is no entry. That makes
/// no account one without a sign-in, and what Rustket reads by itself asks no
/// locked keyring.
#[tokio::test]
async fn a_cancelled_dialog_is_no_missing_token() {
    let mut home = Home::new();
    let sid = home.saved(1, "U1", "T1");
    let mut run = home.plain_start().await;
    home.lock(&run, true);
    let asked = home.ring.asked.load(SeqCst);
    run.send(Msg::TryAgain);
    run.settle().await;
    assert!(run.waits(&sid) && run.app.keyring.failed);
    assert_eq!(home.ring.asked.load(SeqCst), asked + 1, "one dialog");
    home.unlock(&run);
    run.focus();
    run.settle().await;
    assert_eq!(run.token(&sid), Some("T1"));
    drop(run);

    // Suspended at the start, allowed when the keyring has locked itself.
    let https = Snapshot::new(SourceId::Test("admin".into()), Trust::Full)
        .with("RequireHttps", RawValue::Bool(true));
    let https = resolve(&[https], &crate::policy::context());
    let mut run = home.start(https).await;
    run.settle().await;
    home.lock(&run, true);
    let asked = home.ring.asked.load(SeqCst);
    let task = run.app.set_policy(Arc::default());
    run.tasks.add(task);
    run.settle().await;
    assert!(run.waits(&sid));
    assert_eq!(home.ring.asked.load(SeqCst), asked, "no prompt");
    home.unlock(&run);
    run.focus();
    run.settle().await;
    assert_eq!(run.token(&sid), Some("T1"));
    assert!(run.app.config.pending_secret_deletions.is_empty());
}

/// Where Rustket cannot look without a prompt only the person asks.
#[tokio::test]
async fn try_again_asks_where_no_look_is_possible() {
    let mut home = Home::new();
    let sid = home.saved(1, "U1", "T1");
    let mut run = home.plain_start().await;
    run.settle().await;
    *run.door.says.lock().unwrap() = Look::CannotTell;
    run.app.keyring.due = None;
    home.ring.locked.store(false, SeqCst);
    run.focus();
    run.settle().await;
    assert_eq!(run.looks(), 0);
    assert!(run.app.keyring.due.is_none() && run.waits(&sid));
    let looks = t!("app.keyring_wait_looks").into_owned();
    assert!(!run.page(&sid).contains(&looks));
    run.send(Msg::TryAgain);
    let trying = t!("app.keyring_wait_trying").into_owned();
    assert!(run.page(&sid).contains(&trying));
    run.settle().await;
    assert_eq!(run.token(&sid), Some("T1"));
}

/// The keyring opens but keeps one of two tokens to itself.
#[tokio::test]
async fn one_token_of_two_is_given_out() {
    let mut home = Home::new();
    let (a, b) = (home.saved(1, "U1", "T1"), home.saved(2, "U2", "T2"));
    let key = secret_key(&b, "U2");
    home.ring.refused.lock().unwrap().insert(key.clone());
    // As well at a start with an unlocked keyring as after the wait.
    for locked in [false, true] {
        home.ring.locked.store(locked, SeqCst);
        let mut run = home.plain_start().await;
        assert_eq!((run.waits(&a), run.waits(&b)), (locked, true));
        home.unlock(&run);
        run.send(Msg::TryAgain);
        run.settle().await;
        assert_eq!(run.token(&a), Some("T1"));
        assert!(run.waits(&b));
        home.ring.refused.lock().unwrap().clear();
        run.send(Msg::TryAgain);
        run.settle().await;
        assert_eq!(run.token(&b), Some("T2"));
        home.ring.refused.lock().unwrap().insert(key.clone());
    }
}

/// What the person did during the wait stays: a new sign-in, a sign-out, a
/// removed workspace, a login page that is open.
#[tokio::test]
async fn what_the_person_did_meanwhile_wins() {
    let mut home = Home::new();
    let anew = home.saved(1, "U1", "old");
    let other = home.saved(2, "U2", "T2");
    let out = home.saved(3, "U3", "T3");
    let removed = home.saved(4, "U4", "T4");
    let open = home.saved(5, "U5", "T5");
    let waiting = home.saved(6, "U6", "T6");
    let key = account_secret_keys(&out, "U3");
    home.ring.put(&key[1], "private");

    let mut run = home.plain_start().await;
    for sid in [&anew, &other, &open] {
        run.send(Msg::SignIn(sid.clone()));
        assert!(run.at_login(sid) && !run.waits(sid));
    }
    run.sign_in(&anew, "U1", "new");
    run.sign_in(&other, "U9", "T9");
    let task = run.app.logout(&out, false);
    run.tasks.add(task);
    let task = run.app.remove_server(&removed);
    run.tasks.add(task);
    run.settle().await;
    assert_ne!(run.app.secret_backend, Some(SecretBackend::Keyring));

    home.unlock(&run);
    run.focus();
    run.settle().await;
    assert_eq!(run.token(&anew), Some("new"));
    assert_eq!(run.token(&other), Some("T9"));
    assert!(run.at_login(&out) && run.at_login(&open));
    assert!(!run.app.servers.contains_key(&removed));
    assert_eq!(run.token(&waiting), Some("T6"));
    let ring = |sid: &ServerId, uid: &str| home.ring.has(&secret_key(sid, uid));
    assert_eq!(ring(&anew, "U1").as_deref(), Some("new"));
    assert_eq!(ring(&other, "U9").as_deref(), Some("T9"));
    for (sid, uid) in [(&other, "U2"), (&out, "U3"), (&removed, "U4")] {
        assert_eq!(ring(sid, uid), None, "{uid}");
    }
    assert_eq!(home.ring.has(&key[1]), None);
    assert_eq!(ring(&open, "U5").as_deref(), Some("T5"), "still saved");
    assert!(run.app.config.pending_secret_deletions.is_empty());
}

/// The same while the keyring is being read.
#[tokio::test]
async fn what_the_person_did_during_a_try_wins() {
    let mut home = Home::new();
    let anew = home.saved(1, "U1", "old");
    let out = home.saved(2, "U2", "T2");
    let removed = home.saved(3, "U3", "T3");
    let waiting = home.saved(4, "U4", "T4");
    let mut run = home.plain_start().await;
    home.unlock(&run);
    run.send(Msg::TryAgain);
    assert!(run.app.keyring.trying);
    run.send(Msg::SignIn(anew.clone()));
    run.sign_in(&anew, "U1", "new");
    let task = run.app.logout(&out, false);
    run.tasks.add(task);
    let task = run.app.remove_server(&removed);
    run.tasks.add(task);
    run.settle().await;
    assert_eq!(run.token(&anew), Some("new"));
    assert!(run.at_login(&out) && !run.app.servers.contains_key(&removed));
    assert_eq!(run.token(&waiting), Some("T4"));
    let ring = |sid: &ServerId, uid: &str| home.ring.has(&secret_key(sid, uid));
    assert_eq!(ring(&anew, "U1").as_deref(), Some("new"));
    assert_eq!((ring(&out, "U2"), ring(&removed, "U3")), (None, None));
}

/// "Never store secrets in a file", by the person or the policy: the file goes
/// at once, and the keyring is used when it works, as at a start.
#[tokio::test]
async fn without_a_file_the_keyring_still_comes_back() {
    let admin = Snapshot::new(SourceId::Test("admin".into()), Trust::Full)
        .with("AllowSecretsFile", RawValue::Bool(false));
    let admin = resolve(&[admin], &crate::policy::context());
    for policy in [Policy::default(), admin] {
        let mut home = Home::new();
        let anew = home.saved(1, "U1", "old");
        let waiting = home.saved(2, "U2", "T2");
        let mut run = home.start(policy).await;
        run.send(Msg::SignIn(anew.clone()));
        run.sign_in(&anew, "U1", "new");
        run.settle().await;
        if run.app.secret_backend == Some(SecretBackend::File) {
            assert!(file_holds(&home.data(), "new"));
            let task = run.app.set_secrets_memory_only(true);
            run.tasks.add(task);
            // Not while the store moves.
            run.send(Msg::TryAgain);
            assert!(!run.app.keyring.trying);
            run.settle().await;
        }
        let backend = run.app.secret_backend;
        assert!(backend.is_some_and(SecretBackend::is_memory));
        assert!(!home.data().join(SECRETS_FILE).exists());
        assert!(run.waits(&waiting));

        home.unlock(&run);
        run.focus();
        run.settle().await;
        assert_eq!(run.token(&waiting), Some("T2"));
        let key = secret_key(&anew, "U1");
        assert_eq!(home.ring.has(&key).as_deref(), Some("new"));
        assert!(!home.data().join(SECRETS_FILE).exists());
    }
}

/// A workspace the policy suspends during the wait is left alone, and waits
/// again when it is allowed again.
#[tokio::test]
async fn a_suspended_workspace_does_not_wait() {
    let mut home = Home::new();
    let sid = home.saved(1, "U1", "T1");
    let mut run = home.plain_start().await;
    let https = Snapshot::new(SourceId::Test("admin".into()), Trust::Full)
        .with("RequireHttps", RawValue::Bool(true));
    let https = resolve(&[https], &crate::policy::context());
    let task = run.app.set_policy(Arc::new(https));
    run.tasks.add(task);
    assert!(!run.waits(&sid));
    run.send(Msg::TryAgain);
    assert!(!run.app.keyring.trying, "nothing to read");
    let task = run.app.set_policy(Arc::default());
    run.tasks.add(task);
    run.settle().await;
    assert!(run.waits(&sid));
    home.unlock(&run);
    run.focus();
    run.settle().await;
    assert_eq!(run.token(&sid), Some("T1"));
}

/// The proxy keeps standing without its password, which comes with the
/// keyring, before an account connects; one typed anew wins.
#[tokio::test]
async fn the_proxys_password_comes_with_the_keyring() {
    use rocketchat::proxy::{Choice, SignIn};
    let secret = |password: &str| Secret {
        address: "http://a.test:80".into(),
        user: "me".into(),
        password: password.into(),
    };
    let password = |app: &App| match app.proxy.last.as_ref().unwrap() {
        Choice::Manual { sign_in, .. } => match sign_in {
            SignIn::Basic { password, .. } => Some(password.clone()),
            _ => None,
        },
        _ => panic!("not past the proxy"),
    };
    for (typed, during) in [(false, false), (true, false), (true, true)] {
        let mut home = Home::new();
        home.cfg.proxy = ProxyPrefs {
            mode: ProxyMode::Manual,
            address: "http://a.test:80".into(),
            bypass: String::new(),
            user: "me".into(),
        };
        let saved = serde_json::to_string(&secret("saved")).unwrap();
        home.ring.put(crate::proxy::SECRET_KEY, &saved);
        let sid = home.server(1, None);
        let mut run = home.plain_start().await;
        run.settle().await;
        assert_eq!(password(&run.app), None);
        assert!(run.at_login(&sid));
        assert!(run.app.keyring.due.is_some(), "the password waits");
        if during {
            home.unlock(&run);
            run.send(Msg::TryAgain);
            assert!(run.app.keyring.trying);
        }
        if typed {
            // As "Save" does.
            run.app
                .config
                .mark_secret_deletion(crate::proxy::SECRET_KEY);
            run.app.proxy.saved = Saved::Password(secret("typed"));
            let task = run.app.store_proxy_password();
            run.tasks.add(task);
            run.app.apply_proxy();
            run.settle().await;
        }
        home.unlock(&run);
        run.focus();
        run.settle().await;
        let want = if typed { "typed" } else { "saved" };
        assert_eq!(password(&run.app).as_deref(), Some(want));
        assert!(!run.app.proxy_password_waits());
        // Entered anew nothing waits, and the next start moves it over.
        if FILE || !typed || during {
            let next = home.plain_start().await;
            assert_eq!(password(&next.app).as_deref(), Some(want));
        }
    }
}

/// The keyring opens but does not give the proxy's password out: it still
/// waits, and "Try again" asks for it.
#[tokio::test]
async fn a_proxy_password_refused_once_still_waits() {
    let mut home = Home::new();
    let secret = Secret {
        address: "http://a.test:80".into(),
        user: "me".into(),
        password: "saved".into(),
    };
    home.cfg.proxy = ProxyPrefs {
        mode: ProxyMode::Manual,
        address: secret.address.clone(),
        bypass: String::new(),
        user: secret.user.clone(),
    };
    let key = crate::proxy::SECRET_KEY;
    home.ring.put(key, &serde_json::to_string(&secret).unwrap());
    home.ring.refused.lock().unwrap().insert(key.into());
    let sid = home.saved(1, "U1", "T1");
    let mut run = home.plain_start().await;
    run.settle().await;
    home.unlock(&run);
    run.focus();
    run.settle().await;
    assert_eq!(run.token(&sid), Some("T1"));
    assert_eq!(run.app.proxy.saved, Saved::Unreadable);
    home.ring.refused.lock().unwrap().clear();
    run.send(Msg::TryAgain);
    run.settle().await;
    assert_eq!(run.app.proxy.saved.secret(), Some(&secret));
    assert!(!run.app.keyring_waits());
}
