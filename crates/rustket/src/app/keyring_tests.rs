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
    /// Deletions of an unsaved E2E password that it answered.
    pub(in crate::app) words_deleted: AtomicUsize,
    /// Locked, and its dialog is cancelled each time: a search finds nothing.
    pub(in crate::app) cancelled: AtomicBool,
    /// It locked itself after the store was chosen: the dialog of a token's
    /// read is cancelled.
    cancels_tokens: AtomicBool,
    /// The dialog of the next read of an unsaved E2E password is closed.
    closes_next: AtomicBool,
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
        if key.ends_with("pending_passphrase") && self.closes_next.swap(false, SeqCst) {
            return Ok(None);
        }
        let token = key.ends_with(":U1");
        if self.cancelled.load(SeqCst) || (token && self.cancels_tokens.load(SeqCst)) {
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
        let had = self.map.lock().unwrap().remove(key).is_some();
        if key.ends_with("pending_passphrase") {
            self.words_deleted.fetch_add(1, SeqCst);
        }
        Ok(had)
    }
}

/// What a look says, and how often one was taken.
struct Door {
    ring: Arc<Ring>,
    says: Mutex<Look>,
    /// What the next look says before that.
    first: Mutex<Option<Look>>,
    looks: AtomicUsize,
}

impl Access for Door {
    fn looks(&self) -> bool {
        *self.says.lock().unwrap() != Look::CannotTell
    }
    fn look(&self) -> BoxFuture<'static, Look> {
        self.looks.fetch_add(1, SeqCst);
        let first = self.first.lock().unwrap().take();
        let look = first.unwrap_or_else(|| *self.says.lock().unwrap());
        Box::pin(std::future::ready(look))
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
    /// `Flags::sole_instance`.
    sole: bool,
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
        let sole = true;
        Self {
            dir,
            ring,
            cfg,
            sole,
        }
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

    pub(in crate::app) fn installation(&self) -> String {
        rustket_core::installation::read_or_make(&self.data()).unwrap()
    }

    /// `uid` signed out of `sid` on this installation.
    pub(in crate::app) fn signed_out(&mut self, sid: &ServerId, uid: &str) {
        self.cfg.installation = Some(self.installation());
        let now = chrono::Utc::now().timestamp();
        self.cfg.mark_signed_out(sid, uid, now);
    }

    fn offline(&self) -> std::path::PathBuf {
        self.dir.path().join("offline")
    }

    /// Saved data of `sid`.
    fn has_data(&self, sid: &ServerId) -> std::path::PathBuf {
        let dir = rustket_core::cache::server_dir(&self.offline(), sid);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(rustket_core::cache::FILE_NAME), "texts").unwrap();
        dir
    }

    pub(in crate::app) async fn start(&self, policy: Policy) -> Run {
        self.cfg.save(self.dir.path()).unwrap();
        self.start_as_it_is(policy).await
    }

    pub(in crate::app) async fn start_as_it_is(&self, policy: Policy) -> Run {
        let (mut app, _) = App::new(Flags {
            config_dir: Some(self.dir.path().to_owned()),
            cache_dir: Some(self.dir.path().join("cache")),
            secrets: SecretsMode::Memory,
            offline_cache: Some(self.offline()),
            sole_instance: self.sole,
            policy: Arc::new(policy),
            ..Flags::default()
        });
        let door = Arc::new(Door {
            ring: self.ring.clone(),
            says: Mutex::new(
                match self.ring.locked.load(SeqCst) || self.ring.cancels_tokens.load(SeqCst) {
                    true => Look::Locked,
                    false => Look::Unlocked,
                },
            ),
            first: Mutex::new(None),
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

    pub(in crate::app) fn send_e2e(&mut self, sid: &ServerId, m: crate::e2e::Message) {
        let epoch = self.app.servers[sid].generation;
        let task = self.app.update(Message::E2e(sid.clone(), epoch, m));
        self.tasks.add(task);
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
                && a.keyring.reading.is_empty()
                && !a.keyring.trying
                && a.secret_writes.idle()
                && !a.secrets_switching
                && a.servers.values().all(|s| !s.restoring)
        };
        self.tasks.until(&mut self.app, quiet).await;
    }

    /// Bounds a window in which something must not happen.
    pub(in crate::app) async fn a_while(&mut self) {
        let end = tokio::time::sleep(Duration::from_millis(300));
        self.tasks.during(&mut self.app, end).await;
    }

    /// The program ends, and what it saved is on the disk.
    pub(in crate::app) async fn saves_and_ends(self) {
        self.app.writer.as_ref().unwrap().flush();
        self.ends().await;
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
    home.signed_out(&signed_out, "U2");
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

    // The keyring was asked and had nothing: the next start with a locked one
    // has nothing to wait for there.
    run.saves_and_ends().await;
    home.ring.locked.store(true, SeqCst);
    home.cfg = AppConfig::load(home.dir.path()).unwrap();
    let mut run = home.plain_start().await;
    assert!(run.at_login(&gone) && !run.waits(&gone));
    assert!(run.waits(&locked));
    // Whoever signs in again is waited for as before.
    run.sign_in(&gone, "U6", "T6");
    run.settle().await;
    home.unlock(&run);
    run.focus();
    run.settle().await;
    run.saves_and_ends().await;
    home.ring.locked.store(true, SeqCst);
    home.cfg = AppConfig::load(home.dir.path()).unwrap();
    assert!(home.plain_start().await.waits(&gone));
}

/// The same for a keyring that was open at the start; one whose dialog was
/// cancelled says of nothing that it is not there.
#[tokio::test]
async fn only_an_open_keyring_says_that_nothing_is_saved() {
    for cancelled in [false, true] {
        let mut home = Home::new();
        home.ring.locked.store(false, SeqCst);
        let gone = home.server(1, Some("U1"));
        home.ring.cancels_tokens.store(cancelled, SeqCst);
        let mut run = home.plain_start().await;
        run.settle().await;
        assert_eq!(run.app.secret_backend, Some(SecretBackend::Keyring));
        let noted = |a: &App| !a.config.server(&gone).unwrap().no_saved_token.is_empty();
        if cancelled {
            run.a_while().await;
            assert!(!noted(&run.app));
        } else {
            run.tasks.until(&mut run.app, noted).await;
        }
        run.saves_and_ends().await;
        home.ring.cancels_tokens.store(false, SeqCst);
        home.ring.locked.store(true, SeqCst);
        home.cfg = AppConfig::load(home.dir.path()).unwrap();
        let run = home.plain_start().await;
        assert_eq!(run.waits(&gone), cancelled, "cancelled: {cancelled}");
    }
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
    let words = rustket_core::accounts::account_e2e_pending_key(&out, "U3");
    let replaced = account_secret_keys(&other, "U2");
    for key in [&key[1], &words, &replaced[1]] {
        home.ring.put(key, "private");
    }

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
    for key in [&key[1], &words, &replaced[1]] {
        assert_eq!(home.ring.has(key), None, "{key}");
    }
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

/// Whoever signed in anew without the keyring and signs out again keeps the
/// generated E2E password that lies there and was never shown to be saved. With
/// the workspace it goes, and the dialog says so: nothing would find it again.
#[tokio::test]
async fn a_sign_out_without_the_keyring_keeps_the_unsaved_e2e_password() {
    use crate::e2e::SignOut;
    for (action, says) in [
        (
            SignOut::Logout { everywhere: false },
            t!("e2e.sign_out_unread_body"),
        ),
        (SignOut::RemoveServer, t!("e2e.remove_unread_body")),
    ] {
        let mut home = Home::new();
        let sid = home.saved(1, "U1", "old");
        let words = rustket_core::accounts::account_e2e_pending_key(&sid, "U1");
        home.ring.put(&words, "twelve words");
        let mut run = home.plain_start().await;
        assert!(run.waits(&sid));
        run.send(Msg::SignIn(sid.clone()));
        run.sign_in(&sid, "U1", "new");
        assert_eq!(run.token(&sid), Some("new"));
        let task = run.app.sign_out(&sid, action);
        run.tasks.add(task);
        let id = sid.clone();
        let asked = move |a: &App| a.servers[&id].e2e.modal.is_some();
        run.tasks.until(&mut run.app, asked).await;
        // It says so, and "Cancel" leaves everything as it was.
        let texts = crate::e2e::view::modal(&run.app.servers[&sid]).unwrap();
        let texts = crate::tree_probe::texts(texts).join("|");
        assert!(texts.contains(&*says), "{texts}");
        run.send_e2e(&sid, crate::e2e::Message::CloseModal);
        run.settle().await;
        assert_eq!(run.token(&sid), Some("new"));
        let task = run.app.sign_out(&sid, action);
        run.tasks.add(task);
        let id = sid.clone();
        let asked = move |a: &App| a.servers[&id].e2e.modal.is_some();
        run.tasks.until(&mut run.app, asked).await;
        run.send_e2e(&sid, crate::e2e::Message::ConfirmSignOut);
        let id = sid.clone();
        let out = move |a: &App| a.servers.get(&id).is_none_or(|s| s.login.is_some());
        run.tasks.until(&mut run.app, out).await;
        run.settle().await;
        assert_eq!(home.ring.has(&words).as_deref(), Some("twelve words"));

        home.unlock(&run);
        run.focus();
        run.settle().await;
        assert_eq!(run.app.secret_backend, Some(SecretBackend::Keyring));
        // The sign-out deletes it beside the purge.
        let a_while = tokio::time::sleep(Duration::from_millis(300));
        run.tasks.during(&mut run.app, a_while).await;
        let stays = action != SignOut::RemoveServer;
        assert_eq!(home.ring.has(&words).is_some(), stays, "{action:?}");
        assert!(run.app.config.pending_secret_deletions.is_empty());
    }
}

/// A keyring that locked itself after the start, and whose dialog the person
/// closes, does not say that there is no unsaved password.
#[tokio::test]
async fn a_closed_dialog_does_not_say_that_no_password_is_there() {
    use crate::e2e::{Modal, SignOut};
    for locked in [true, false] {
        let mut home = Home::new();
        home.ring.locked.store(false, SeqCst);
        let sid = home.saved(1, "U1", "T1");
        let words = rustket_core::accounts::account_e2e_pending_key(&sid, "U1");
        home.ring.put(&words, "twelve words");
        let mut run = home.plain_start().await;
        run.settle().await;
        assert_eq!(run.token(&sid), Some("T1"));
        if locked {
            run.says(Look::Locked);
            home.ring.closes_next.store(true, SeqCst);
        } else {
            home.ring.map.lock().unwrap().remove(&words);
        }
        let action = SignOut::Logout { everywhere: false };
        let task = run.app.sign_out(&sid, action);
        run.tasks.add(task);
        let id = sid.clone();
        let next = move |a: &App| {
            let s = &a.servers[&id];
            s.e2e.modal.is_some() || s.login.is_some()
        };
        run.tasks.until(&mut run.app, next).await;
        let asked = matches!(
            run.app.servers[&sid].e2e.modal,
            Some(Modal::SignOutUnread { .. })
        );
        assert_eq!(asked, locked);
        if locked {
            run.send_e2e(&sid, crate::e2e::Message::ConfirmSignOut);
            run.settle().await;
            run.a_while().await;
            assert!(run.at_login(&sid));
            assert_eq!(home.ring.has(&words).as_deref(), Some("twelve words"));
        }
    }
}

/// The keyring locks itself after the start and every dialog is closed, or it
/// gives errors: the workspace is removed only after the question, and what it
/// had goes once the keyring is open again, in the same run or at a later start.
#[tokio::test]
async fn what_a_locked_keyring_did_not_delete_goes_when_it_opens() {
    use crate::e2e::{Modal, SignOut};
    for (cancelled, same_run) in [(true, true), (true, false), (false, true), (false, false)] {
        let what = format!("cancelled {cancelled}, same run {same_run}");
        let mut home = Home::new();
        home.ring.locked.store(false, SeqCst);
        let sid = home.saved(1, "U1", "T1");
        let words = rustket_core::accounts::account_e2e_pending_key(&sid, "U1");
        let [_, private] = account_secret_keys(&sid, "U1");
        home.ring.put(&words, "twelve words");
        home.ring.put(&private, "private");
        let all = home.ring.map.lock().unwrap().clone();
        assert_eq!(all.len(), 3);
        let mut run = home.plain_start().await;
        run.settle().await;
        home.lock(&run, cancelled);
        let asks = |run: &mut Run| {
            let task = run.app.sign_out(&sid, SignOut::RemoveServer);
            run.tasks.add(task);
        };
        let id = sid.clone();
        let asked = move |a: &App| {
            let s = a.servers.get(&id).expect("removed without a question");
            matches!(s.e2e.modal, Some(Modal::SignOutUnread { .. }))
        };
        asks(&mut run);
        run.tasks.until(&mut run.app, &asked).await;
        run.send_e2e(&sid, crate::e2e::Message::CloseModal);
        run.a_while().await;
        assert_eq!(run.token(&sid), Some("T1"), "{what}");
        assert!(run.app.config.pending_secret_deletions.is_empty());
        assert_eq!(*home.ring.map.lock().unwrap(), all, "{what}");

        asks(&mut run);
        run.tasks.until(&mut run.app, &asked).await;
        run.send_e2e(&sid, crate::e2e::Message::ConfirmSignOut);
        run.settle().await;
        run.a_while().await;
        assert!(run.app.servers.is_empty());
        for key in all.keys() {
            assert!(run.app.config.is_secret_deletion_pending(key), "{what}");
        }
        // Each was asked for, and none is again while the keyring stays locked.
        let mut quiet = 0;
        for _ in 0..2 {
            quiet = home.ring.asked.load(SeqCst);
            let task = run.app.purge_pending_secrets();
            run.tasks.add(task);
            run.settle().await;
        }
        run.pause_ends();
        run.settle().await;
        run.a_while().await;
        assert_eq!(home.ring.asked.load(SeqCst), quiet, "{what}");
        if !same_run {
            run.saves_and_ends().await;
            home.ring.cancelled.store(false, SeqCst);
            home.ring.locked.store(false, SeqCst);
            home.cfg = AppConfig::load(home.dir.path()).unwrap();
            run = home.plain_start().await;
        }
        home.unlock(&run);
        run.focus();
        run.settle().await;
        run.a_while().await;
        run.settle().await;
        assert!(home.ring.map.lock().unwrap().is_empty(), "{what}");
        assert!(run.app.config.pending_secret_deletions.is_empty());
        assert!(run.app.keyring.due.is_none(), "nothing waits any more");
    }
}

/// A start asks no locked keyring for a deletion, and an answer given before
/// the keyring opened is not believed.
#[tokio::test]
async fn deletions_wait_for_a_look_before_and_after() {
    let mut home = Home::new();
    home.ring.locked.store(false, SeqCst);
    let sid = home.saved(1, "U1", "T1");
    let key = secret_key(&sid, "U1");
    home.signed_out(&sid, "U1");
    home.cfg.mark_secret_deletion(&key);
    home.ring.cancels_tokens.store(true, SeqCst);
    let mut run = home.plain_start().await;
    assert_eq!(run.app.secret_backend, Some(SecretBackend::Keyring));
    run.settle().await;
    run.a_while().await;
    assert!(home.ring.has(&key).is_some());
    home.ring.cancels_tokens.store(false, SeqCst);
    home.unlock(&run);
    run.focus();
    run.settle().await;
    assert_eq!(home.ring.has(&key), None);
    assert!(run.app.config.pending_secret_deletions.is_empty());

    // The first dialog is closed, the next one opens the keyring.
    home.ring.put(&key, "T1");
    run.app.config.mark_secret_deletion(&key);
    home.lock(&run, true);
    *run.door.first.lock().unwrap() = Some(Look::Locked);
    run.says(Look::Unlocked);
    let task = run.app.purge_pending_secrets();
    run.tasks.add(task);
    run.settle().await;
    assert!(run.app.config.is_secret_deletion_pending(&key));
    home.unlock(&run);
    run.focus();
    run.settle().await;
    assert_eq!(home.ring.has(&key), None);
    assert!(run.app.config.pending_secret_deletions.is_empty());
}

/// Started without the keyring: what may lie there goes when it opens in the
/// same run, though nothing else waits for it.
#[tokio::test]
async fn a_deletion_beside_a_missed_keyring_waits_for_it() {
    let home = Home::new();
    let key = "rustket:gone:U1";
    home.ring.put(key, "T1");
    let mut run = home.plain_start().await;
    run.settle().await;
    assert!(
        run.app
            .secret_backend
            .is_some_and(|b| b != SecretBackend::Keyring)
    );
    run.app.config.mark_secret_deletion(key);
    let task = run.app.purge_pending_secrets();
    run.tasks.add(task);
    run.settle().await;
    run.a_while().await;
    assert!(run.app.config.is_secret_deletion_pending(key));
    home.unlock(&run);
    run.focus();
    run.settle().await;
    run.a_while().await;
    run.settle().await;
    assert_eq!(run.app.secret_backend, Some(SecretBackend::Keyring));
    assert_eq!(home.ring.has(key), None);
    assert!(run.app.config.pending_secret_deletions.is_empty());
    assert!(run.app.keyring.due.is_none(), "nothing waits any more");
}

/// A list that still waits gets a newer time, for the other computers, and only
/// when its own is old.
#[tokio::test]
async fn an_old_list_of_deletions_is_renewed() {
    let now = chrono::Utc::now().timestamp();
    for (days, renewed) in [(29, false), (31, true)] {
        let mut home = Home::new();
        let at = now - days * 24 * 3600;
        home.cfg.to_delete = vec![rustket_core::installation::ToDelete {
            installation: home.installation(),
            at,
            secrets: vec!["rustket:gone:U1".into()],
            servers: Vec::new(),
        }];
        let mut run = home.plain_start().await;
        run.settle().await;
        run.saves_and_ends().await;
        let saved = AppConfig::load(home.dir.path()).unwrap();
        let list = &saved.to_delete[0];
        assert_eq!(list.secrets, ["rustket:gone:U1"]);
        assert_eq!(list.at >= now, renewed, "{days} days");
        assert!(renewed || list.at == at);
    }
}

/// Saved data that a deletion left goes at a start: of who signed out on this
/// installation, and of a workspace that was removed on it.
#[tokio::test]
async fn data_that_a_deletion_left_goes_at_the_next_start() {
    let mut home = Home::new();
    let (out, elsewhere) = (home.server(1, Some("U1")), home.server(2, Some("U2")));
    let (locked, fresh) = (home.saved(3, "U3", "T3"), home.server(4, Some("U4")));
    home.cfg.installation = Some("theirs".into());
    home.cfg
        .mark_signed_out(&elsewhere, "U2", chrono::Utc::now().timestamp());
    home.signed_out(&out, "U1");
    let removed = home.saved(5, "U5", "T5");
    let gone = [home.has_data(&out), home.has_data(&removed)];
    // The settings lost one that nobody removed.
    let lost = ServerId("lost".into());
    let stay = [&elsewhere, &locked, &fresh, &lost].map(|sid| home.has_data(sid));
    // No cache of a server.
    let other = home.offline().join("themes");
    std::fs::create_dir(&other).unwrap();

    // Not while another process may use it.
    home.sole = false;
    let mut run = home.plain_start().await;
    // The program ends before the deletion.
    let _ = run.app.remove_server(&removed);
    run.a_while().await;
    assert!(gone.iter().chain(&stay).all(|d| d.exists()));
    run.saves_and_ends().await;
    home.cfg = AppConfig::load(home.dir.path()).unwrap();
    assert!(home.cfg.server(&removed).is_none());

    home.sole = true;
    let mut run = home.start_as_it_is(Policy::default()).await;
    run.settle().await;
    let left = || gone.iter().any(|d| d.exists());
    let end = tokio::time::Instant::now() + Duration::from_secs(20);
    while left() && tokio::time::Instant::now() < end {
        run.a_while().await;
    }
    assert!(!left());
    assert!(stay.iter().chain([&other]).all(|d| d.exists()));
    let done = |a: &App| a.config.removed_servers.is_empty();
    run.tasks.until(&mut run.app, done).await;
}

/// What was written long after the sign-out is of a later sign-in, whose older
/// Rustket left the mark standing.
#[tokio::test]
async fn data_written_after_the_sign_out_stays() {
    for (hours, stays) in [(0, false), (1, true)] {
        let mut home = Home::new();
        let sid = home.server(1, Some("U1"));
        home.cfg.installation = Some(home.installation());
        let at = chrono::Utc::now().timestamp() - hours * 3600;
        home.cfg.mark_signed_out(&sid, "U1", at);
        let dir = home.has_data(&sid);
        let mut run = home.plain_start().await;
        run.a_while().await;
        if !stays {
            let end = tokio::time::Instant::now() + Duration::from_secs(20);
            while dir.exists() && tokio::time::Instant::now() < end {
                run.a_while().await;
            }
        }
        assert_eq!(dir.exists(), stays, "{hours}");
    }
}

/// ... never of a workspace whose settings could not be read, at no start.
#[tokio::test]
async fn data_of_a_workspace_that_could_not_be_read_stays() {
    let whole = "[[servers]]\nid = \"a\"\nurl = \"http://127.0.0.1:1\"\n";
    let cut = format!("{whole}[[servers");
    for text in [
        Some(cut),
        Some("servers = [1]".into()),
        Some("servers = 1".into()),
        Some("[[servers]]\nid = 5\nurl = \"http://127.0.0.1:1\"\n".into()),
        Some(whole.into()),
        Some(String::new()),
        None,
    ] {
        let home = Home::new();
        let dir = home.has_data(&ServerId("removed".into()));
        let file = home.dir.path().join("config.toml");
        if let Some(text) = &text {
            std::fs::write(file, text).unwrap();
        }
        for start in 1..=2 {
            let mut run = home.start_as_it_is(Policy::default()).await;
            run.a_while().await;
            assert!(dir.exists(), "{text:?}, start {start}");
            // The settings are written anew.
            let task = run.app.save_config();
            run.tasks.add(task);
            run.saves_and_ends().await;
        }
    }
}

/// While a page waits for the keyring, nothing tells the person to sign in.
#[test]
fn a_locked_keyring_is_no_reason_to_sign_in_again() {
    for loc in crate::i18n::tests::BUNDLED_COMPLETE {
        let words = match *loc {
            "en" => "sign in",
            "ru" => "войдите",
            "es" => "iniciar sesión",
            "th" => "ลงชื่อเข้าใช้",
            _ => "重新登录",
        };
        let text = t!("app.keyring_unreachable", locale = loc).to_lowercase();
        assert!(!text.contains(words), "{loc}: {text}");
    }
}
