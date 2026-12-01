//! Helpers of the account tests: starting a `Rustket`, adding the mock
//! server, signing in, an observer that records what it gets, the log sink
//! and a host secret store.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rustket_core::ServerId;
use rustket_ffi::{
    Account, AccountNotice, AccountObserver, AccountPhase, AccountSnapshot, Connection, FfiError,
    HostDirs, HostSecretStore, HostSecretStoreError, LogLevel, LogSink, LoginOutcome,
    RoomListSnapshot, Rustket, ServerCandidate, SignedOutReason, SyncStatus, set_log_sink,
};

use super::mock_rc::{MockRc, UID, WAIT};
use super::{block_on_foreign, dirs};

pub fn start(dirs: &HostDirs) -> Arc<Rustket> {
    let rk = Rustket::with_memory_secrets(dirs.clone()).unwrap();
    let r = rk.clone();
    block_on_foreign(async move { r.start().await }).unwrap();
    rk
}

pub fn probe(rk: &Arc<Rustket>, url: String) -> Result<Arc<ServerCandidate>, FfiError> {
    let rk = rk.clone();
    block_on_foreign(async move { rk.probe_server(url).await })
}

/// What an observer received, in order.
#[derive(Default)]
pub struct Seen {
    pub states: Vec<AccountSnapshot>,
    pub lists: Vec<RoomListSnapshot>,
    pub notices: Vec<AccountNotice>,
}

/// Records every callback. `gate` makes the first `on_room_list` wait for the
/// test; `fail` makes every callback return an error after recording.
#[derive(Default)]
pub struct Recorder {
    pub seen: Mutex<Seen>,
    pub changed: Condvar,
    pub gate: Mutex<Option<(Sender<()>, Receiver<()>)>>,
    pub fail: bool,
}

impl Recorder {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn result(&self) -> Result<(), FfiError> {
        if self.fail {
            Err(FfiError::Internal {
                reason: "the observer failed".into(),
            })
        } else {
            Ok(())
        }
    }

    pub fn record(&self, f: impl FnOnce(&mut Seen)) {
        f(&mut self.seen.lock().unwrap());
        self.changed.notify_all();
    }

    /// Waits (at most [`WAIT`]) until `f` finds something in what was seen.
    pub fn wait<R>(&self, what: &str, f: impl Fn(&Seen) -> Option<R>) -> R {
        let deadline = Instant::now() + WAIT;
        let mut seen = self.seen.lock().unwrap();
        loop {
            if let Some(r) = f(&seen) {
                return r;
            }
            let left = deadline
                .checked_duration_since(Instant::now())
                .unwrap_or_else(|| panic!("timed out waiting for {what}"));
            seen = self.changed.wait_timeout(seen, left).unwrap().0;
        }
    }

    pub fn wait_state(
        &self,
        what: &str,
        pred: impl Fn(&AccountSnapshot) -> bool,
    ) -> AccountSnapshot {
        self.wait(what, |s| s.states.iter().rev().find(|x| pred(x)).cloned())
    }

    pub fn wait_list(
        &self,
        what: &str,
        pred: impl Fn(&RoomListSnapshot) -> bool,
    ) -> RoomListSnapshot {
        self.wait(what, |s| s.lists.iter().rev().find(|x| pred(x)).cloned())
    }
}

impl AccountObserver for Recorder {
    fn on_state(&self, state: AccountSnapshot) -> Result<(), FfiError> {
        self.record(|s| s.states.push(state));
        self.result()
    }

    fn on_room_list(&self, list: RoomListSnapshot) -> Result<(), FfiError> {
        let gate = self.gate.lock().unwrap().take();
        if let Some((entered, release)) = gate {
            entered.send(()).unwrap();
            release.recv().unwrap();
        }
        self.record(|s| s.lists.push(list));
        self.result()
    }

    fn on_notice(&self, notice: AccountNotice) -> Result<(), FfiError> {
        self.record(|s| s.notices.push(notice));
        self.result()
    }
}

/// A started `Rustket` with the mock server added; the account is signed out.
pub fn account_on(mock: &MockRc, name: &str) -> (Arc<Rustket>, Arc<Account>, HostDirs) {
    let dirs = dirs(name);
    let rk = start(&dirs);
    let candidate = probe(&rk, mock.url()).unwrap();
    let account = rk.add_server(candidate).unwrap();
    (rk, account, dirs)
}

pub fn login(account: &Arc<Account>, user: &str, password: &str) -> Result<LoginOutcome, FfiError> {
    let (a, user, password) = (account.clone(), user.to_owned(), password.to_owned());
    block_on_foreign(async move { a.login_password(user, password).await })
}

pub fn online(s: &AccountSnapshot) -> bool {
    s.phase == AccountPhase::SignedIn
        && s.connection == Connection::Online
        && s.sync == SyncStatus::Idle
}

/// Signs in and waits until the session is online, the initial load is in and
/// a room list with rooms was published (all after this call).
pub fn sign_in(account: &Arc<Account>, rec: &Recorder) {
    let (states, lists) = {
        let seen = rec.seen.lock().unwrap();
        (seen.states.len(), seen.lists.len())
    };
    assert_eq!(login(account, "alice", "pw"), Ok(LoginOutcome::SignedIn));
    rec.wait("online", |s| {
        s.states[states..].iter().find(|x| online(x)).cloned()
    });
    rec.wait("a room list", |s| {
        s.lists[lists..]
            .iter()
            .find(|l| !l.sections.is_empty())
            .cloned()
    });
}

/// The lines the sink got, and whether the facade reported dropped lines.
#[derive(Default)]
pub struct Logs(pub Mutex<Vec<String>>, AtomicBool);

impl LogSink for Logs {
    fn log(&self, level: LogLevel, target: String, message: String) -> Result<(), FfiError> {
        if target == "rustket_ffi::logging" && message.contains("log lines dropped") {
            self.1.store(true, Ordering::SeqCst);
        }
        self.0
            .lock()
            .unwrap()
            .push(format!("{level:?} {target} {message}"));
        Ok(())
    }
}

impl Logs {
    /// Runs `f` on every line logged before this call, and on no later one.
    /// The sink gets lines on its own thread in queue order: this logs a
    /// marker and waits until it is in. Fails when the facade dropped lines
    /// (the sink fell behind): a count or an absence could not be trusted.
    pub fn with_flushed<R>(&self, f: impl FnOnce(&[String]) -> R) -> R {
        static MARKERS: AtomicUsize = AtomicUsize::new(0);
        let marker = format!("flush marker {}", MARKERS.fetch_add(1, Ordering::SeqCst));
        let from = self.0.lock().unwrap().len();
        tracing::info!(target: "rustket_test::flush", "{marker}");
        let deadline = Instant::now() + WAIT;
        loop {
            let lines = self.0.lock().unwrap();
            if let Some(at) = lines[from..].iter().position(|l| l.ends_with(&marker)) {
                assert!(!self.1.load(Ordering::SeqCst), "the log sink dropped lines");
                return f(&lines[..from + at]);
            }
            drop(lines);
            assert!(
                Instant::now() < deadline,
                "timed out waiting for the log marker"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Every line logged before this call.
    pub fn flushed(&self) -> Vec<String> {
        self.with_flushed(<[String]>::to_vec)
    }
}

/// The process-wide log sink at trace level, installed once for this binary.
pub fn logs() -> Arc<Logs> {
    static LOGS: OnceLock<Arc<Logs>> = OnceLock::new();
    LOGS.get_or_init(|| {
        let logs = Arc::new(Logs::default());
        set_log_sink(logs.clone(), LogLevel::Trace).unwrap();
        logs
    })
    .clone()
}

/// Polls `cond` until it holds (at most [`WAIT`]).
pub fn wait_until(what: &str, cond: impl Fn() -> bool) {
    let deadline = Instant::now() + WAIT;
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Log lines of server `sid` that contain `needle`, among those logged
/// before this call (the sink is flushed first).
pub fn log_count(logs: &Logs, sid: &str, needle: &str) -> usize {
    let server = format!("server={sid}");
    logs.with_flushed(|lines| {
        lines
            .iter()
            .filter(|l| l.contains(needle) && l.contains(&server))
            .count()
    })
}

/// Joins a helper thread, failing (instead of hanging) after [`WAIT`].
pub fn join_within<T>(handle: std::thread::JoinHandle<T>) -> T {
    wait_until("the helper thread", || handle.is_finished());
    handle.join().unwrap()
}

/// Waits until a log line of server `sid` contains `needle` (the trace-level
/// sink of [`logs`] must be installed before the line is logged).
pub fn wait_log(logs: &Logs, sid: &str, needle: &str) {
    let server = format!("server={sid}");
    wait_until(needle, || {
        logs.0
            .lock()
            .unwrap()
            .iter()
            .any(|l| l.contains(needle) && l.contains(&server))
    });
}

/// Polls `fut` once from a foreign thread and drops it, as Kotlin does when
/// the calling coroutine is cancelled.
pub fn poll_once_and_drop<F: std::future::Future + Send + 'static>(fut: F) {
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(async move {
                let mut fut = Box::pin(fut);
                std::future::poll_fn(|cx| {
                    assert!(fut.as_mut().poll(cx).is_pending());
                    std::task::Poll::Ready(())
                })
                .await;
            });
    })
    .join()
    .unwrap();
}

pub fn signed_out(reason: SignedOutReason) -> impl Fn(&AccountSnapshot) -> bool {
    move |s| {
        s.phase
            == AccountPhase::SignedOut {
                reason: Some(reason),
            }
    }
}

/// A host secret store in memory. `fail_set` fails writes, `unavailable`
/// every call; `fail_token_get` fails reads of every entry but the store's
/// probe, `fail_delete` deletes of those entries; `get_gate` makes the next
/// such read wait for the test, `delete_gate` the next such delete,
/// `set_gate` the next write (of any entry, the probe's included).
///
/// A held `get_gate`, `delete_gate` or `set_gate` blocks the process-wide keyring thread
/// that runs every host store call, so every other test of the binary waits
/// for it too (a probe gives up after 20 s): keep a gated window to
/// "entered, assert, release", and never wait inside it for anything that
/// needs the store.
#[derive(Default)]
pub struct HostStore {
    pub map: Mutex<BTreeMap<(String, String), Vec<u8>>>,
    pub fail_set: AtomicBool,
    pub unavailable: AtomicBool,
    pub fail_token_get: AtomicBool,
    pub get_gate: Mutex<Option<(Sender<()>, Receiver<()>)>>,
    pub set_gate: Mutex<Option<(Sender<()>, Receiver<()>)>>,
    pub fail_delete: AtomicBool,
    pub delete_gate: Mutex<Option<(Sender<()>, Receiver<()>)>>,
    /// Reads of entries other than the probe.
    pub token_gets: AtomicUsize,
    /// Deletes of entries other than the probe, in order.
    pub deleted: Mutex<Vec<String>>,
    /// Deletes that failed (`fail_delete`).
    pub failed_deletes: AtomicUsize,
}

impl HostStore {
    fn check(&self) -> Result<(), HostSecretStoreError> {
        if self.unavailable.load(Ordering::SeqCst) {
            return Err(HostSecretStoreError::Unavailable {
                reason: "device locked".into(),
            });
        }
        Ok(())
    }

    pub fn entries(&self) -> BTreeMap<(String, String), Vec<u8>> {
        self.map.lock().unwrap().clone()
    }
}

impl HostSecretStore for HostStore {
    fn get(
        &self,
        service: String,
        account: String,
    ) -> Result<Option<Vec<u8>>, HostSecretStoreError> {
        self.check()?;
        if !account.starts_with("rustket:probe:") {
            self.token_gets.fetch_add(1, Ordering::SeqCst);
            let gate = self.get_gate.lock().unwrap().take();
            if let Some((entered, release)) = gate {
                entered.send(()).unwrap();
                release.recv().unwrap();
            }
            if self.fail_token_get.load(Ordering::SeqCst) {
                return Err(HostSecretStoreError::Failure {
                    reason: "keystore read failed".into(),
                });
            }
        }
        Ok(self.map.lock().unwrap().get(&(service, account)).cloned())
    }

    fn set(
        &self,
        service: String,
        account: String,
        value: Vec<u8>,
    ) -> Result<(), HostSecretStoreError> {
        self.check()?;
        let gate = self.set_gate.lock().unwrap().take();
        if let Some((entered, release)) = gate {
            entered.send(()).unwrap();
            release.recv().unwrap();
        }
        if self.fail_set.load(Ordering::SeqCst) {
            return Err(HostSecretStoreError::Failure {
                reason: "keystore write failed".into(),
            });
        }
        self.map.lock().unwrap().insert((service, account), value);
        Ok(())
    }

    fn delete(&self, service: String, account: String) -> Result<bool, HostSecretStoreError> {
        self.check()?;
        if !account.starts_with("rustket:probe:") {
            let gate = self.delete_gate.lock().unwrap().take();
            if let Some((entered, release)) = gate {
                entered.send(()).unwrap();
                release.recv().unwrap();
            }
            if self.fail_delete.load(Ordering::SeqCst) {
                self.failed_deletes.fetch_add(1, Ordering::SeqCst);
                return Err(HostSecretStoreError::Failure {
                    reason: "keystore delete failed".into(),
                });
            }
            self.deleted.lock().unwrap().push(account.clone());
        }
        Ok(self
            .map
            .lock()
            .unwrap()
            .remove(&(service, account))
            .is_some())
    }
}

/// Like [`account_on`], with secrets in `store` (opened by `start`).
pub fn account_with_store(
    mock: &MockRc,
    name: &str,
    store: &Arc<HostStore>,
) -> (Arc<Rustket>, Arc<Account>, HostDirs) {
    let dirs = dirs(name);
    let rk = Rustket::with_host_secrets(dirs.clone(), store.clone()).unwrap();
    let r = rk.clone();
    block_on_foreign(async move { r.start().await }).unwrap();
    let candidate = probe(&rk, mock.url()).unwrap();
    let account = rk.add_server(candidate).unwrap();
    (rk, account, dirs)
}

/// A started `Rustket` on `dirs` with secrets in `store`.
pub fn start_with_store(dirs: &HostDirs, store: &Arc<HostStore>) -> Arc<Rustket> {
    let rk = Rustket::with_host_secrets(dirs.clone(), store.clone()).unwrap();
    let r = rk.clone();
    block_on_foreign(async move { r.start().await }).unwrap();
    rk
}

/// The host store entry of the token of `sid`'s user [`UID`].
pub fn token_entry(sid: &str) -> (String, String) {
    (
        rustket_core::secrets::SERVICE.to_owned(),
        rustket_core::secrets::secret_key(&ServerId(sid.to_owned()), UID),
    )
}

/// A `Rustket` restarted on `dirs` (the account then fetches its options).
pub fn restart(dirs: &HostDirs) -> (Arc<Rustket>, Arc<Account>) {
    let rk = start(dirs);
    let sid = rk.accounts()[0].server_id.clone();
    let account = rk.account(sid).unwrap();
    (rk, account)
}
