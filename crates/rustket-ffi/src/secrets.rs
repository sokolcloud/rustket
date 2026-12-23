//! The secret store: a host-implemented store (the Android Keystore), the iOS
//! protected keychain or memory, behind the core's `SwitchableStore`.
//!
//! Nothing is opened until the first `secrets_status`, which probes the store
//! on a blocking thread. Without a usable platform store, secrets stay in
//! memory (never in a file) until a later `secrets_status` finds it usable.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

use rustket_core::secrets::{
    FilePolicy, HostSecretError, HostSecrets, HostStore, KeyringStore, MemoryStore, SecretBackend,
    SecretError, SwitchableStore, open_report_with,
};
use tokio::sync::watch;

use crate::{AppShared, FfiError, first_start};

/// Failure of a [`HostSecretStore`] call. A `reason` never holds a secret value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum HostSecretStoreError {
    /// The storage cannot be used right now (device locked, keystore missing).
    #[error("secure storage unavailable: {reason}")]
    Unavailable { reason: String },
    /// Any other failure.
    #[error("secure storage failure: {reason}")]
    Failure { reason: String },
}

/// A foreign implementation that throws another error becomes `Failure`.
impl From<uniffi::UnexpectedUniFFICallbackError> for HostSecretStoreError {
    fn from(e: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Failure {
            reason: format!(
                "host callback failed: {}",
                crate::error::callback_reason(&e)
            ),
        }
    }
}

impl From<HostSecretStoreError> for HostSecretError {
    fn from(e: HostSecretStoreError) -> Self {
        match e {
            HostSecretStoreError::Unavailable { reason } => Self::Unavailable(reason),
            HostSecretStoreError::Failure { reason } => Self::Failure(reason),
        }
    }
}

/// Byte secrets keyed by service and account, kept by the host in its secure
/// storage (the Android Keystore). Called on the facade's `rustket-keyring`
/// thread, never from the UI thread; a call may block. Errors must not
/// contain the value.
#[uniffi::export(foreign)]
pub trait HostSecretStore: Send + Sync {
    /// The stored value, or `None` when there is no entry.
    fn get(
        &self,
        service: String,
        account: String,
    ) -> Result<Option<Vec<u8>>, HostSecretStoreError>;
    /// Creates or replaces the entry.
    fn set(
        &self,
        service: String,
        account: String,
        value: Vec<u8>,
    ) -> Result<(), HostSecretStoreError>;
    /// Removes the entry; `false` when there was none.
    fn delete(&self, service: String, account: String) -> Result<bool, HostSecretStoreError>;
}

/// The core's [`HostSecrets`] over a foreign [`HostSecretStore`].
struct HostAdapter(Arc<dyn HostSecretStore>);

impl HostSecrets for HostAdapter {
    fn get(&self, service: &str, user: &str) -> Result<Option<Vec<u8>>, HostSecretError> {
        Ok(self.0.get(service.to_owned(), user.to_owned())?)
    }

    fn set(&self, service: &str, user: &str, value: &[u8]) -> Result<(), HostSecretError> {
        Ok(self
            .0
            .set(service.to_owned(), user.to_owned(), value.to_vec())?)
    }

    fn delete(&self, service: &str, user: &str) -> Result<bool, HostSecretError> {
        Ok(self.0.delete(service.to_owned(), user.to_owned())?)
    }
}

/// Where secrets are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SecretsBackend {
    /// The platform's secure storage: secrets survive a restart.
    Platform,
    /// Process memory: secrets are lost when the app quits.
    Memory,
}

/// State of the secret store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct SecretsStatus {
    pub backend: SecretsBackend,
}

impl From<SecretBackend> for SecretsStatus {
    fn from(backend: SecretBackend) -> Self {
        Self {
            backend: if backend == SecretBackend::Keyring {
                SecretsBackend::Platform
            } else {
                SecretsBackend::Memory
            },
        }
    }
}

/// How the store is opened.
#[derive(Debug, Clone)]
pub(crate) enum Source {
    /// A host store, wrapped once (building it does no I/O).
    Host(KeyringStore),
    /// The iOS protected data store in this keychain access group.
    #[cfg(target_os = "ios")]
    AppleKeychain(Option<String>),
    /// Memory only.
    Memory,
}

impl Source {
    pub(crate) fn host(store: Arc<dyn HostSecretStore>) -> Self {
        let credentials = HostStore::credential_store(Arc::new(HostAdapter(store)));
        Self::Host(KeyringStore::with_store(credentials, HashMap::new()))
    }

    /// The platform store, `None` for memory. Blocking.
    fn keyring(&self) -> Option<Result<KeyringStore, SecretError>> {
        match self {
            Self::Host(store) => Some(Ok(store.clone())),
            #[cfg(target_os = "ios")]
            Self::AppleKeychain(group) => {
                Some(rustket_core::secrets::protected_keyring(group.as_deref()))
            }
            Self::Memory => None,
        }
    }

    /// Probes the platform store and falls back to memory. Blocking.
    fn open(&self) -> SwitchableStore {
        match self.keyring() {
            None => SwitchableStore::new(Box::new(MemoryStore::new()), SecretBackend::Memory, None),
            Some(Ok(store)) => {
                SwitchableStore::opened(open_report_with(store, None, FilePolicy::Forbidden)).0
            }
            Some(Err(e)) => {
                tracing::warn!(error = %e, "platform secret store unavailable; keeping secrets in memory");
                SwitchableStore::new(
                    Box::new(MemoryStore::new()),
                    SecretBackend::MemoryForced,
                    None,
                )
            }
        }
    }

    /// Moves to the platform store when it became usable. Blocking.
    fn retry(&self, store: &SwitchableStore) {
        let Some(keyring) = self.keyring() else {
            return;
        };
        if let Err(e) = keyring.and_then(|k| store.retry_keyring(k)) {
            tracing::info!(error = %e, "platform secret store still unavailable");
        }
    }
}

type Outcome = Option<SecretsStatus>;

#[derive(Default)]
struct State {
    store: Option<Arc<SwitchableStore>>,
    /// The open or retry in progress; later callers wait for its outcome.
    pending: Option<watch::Receiver<Outcome>>,
}

/// The secret store of one `Rustket` object.
pub(crate) struct Secrets {
    source: Source,
    /// Whose config says what a first start has to delete ([`Self::attach`]).
    app: OnceLock<Weak<AppShared>>,
    state: Mutex<State>,
}

impl Secrets {
    pub(crate) fn new(source: Source) -> Arc<Self> {
        Arc::new(Self {
            source,
            app: OnceLock::new(),
            state: Mutex::default(),
        })
    }

    /// Names the app this store belongs to; once, before its first use.
    pub(crate) fn attach(&self, app: &Arc<AppShared>) {
        let _ = self.app.set(Arc::downgrade(app));
    }

    fn leftovers_pending(&self) -> bool {
        self.app
            .get()
            .and_then(Weak::upgrade)
            .is_some_and(|app| first_start::is_pending(&app))
    }

    /// Opens the store. The leftovers of an earlier installation go before
    /// anybody can write into it. Blocking.
    fn open(&self) -> SwitchableStore {
        let store = self.source.open();
        // The platform store that failed its probe is not asked again.
        if store.backend() != SecretBackend::MemoryForced && self.leftovers_pending() {
            self.delete_leftovers();
        }
        store
    }

    /// Asks an opened store again: leftovers still pending go first, then
    /// what memory holds moves into a platform store that became usable.
    /// Blocking.
    fn check(&self, store: &SwitchableStore) {
        let memory = store.backend().is_memory();
        if self.leftovers_pending() {
            // A locked keychain may list nothing without an error.
            if memory
                && let Some(probed) = self
                    .source
                    .keyring()
                    .map(|k| k.and_then(|k| k.probe_store()))
                && let Err(e) = probed
            {
                tracing::info!(error = %e, "platform secret store still unavailable");
                return;
            }
            self.delete_leftovers();
        }
        if memory {
            self.source.retry(store);
        }
    }

    /// The platform store has to be usable. Blocking.
    fn delete_leftovers(&self) {
        let Some(app) = self.app.get() else {
            return;
        };
        match self.source.keyring().transpose() {
            Ok(keyring) => first_start::delete_leftovers(app, keyring.as_ref()),
            Err(e) => tracing::info!(error = %e, "platform secret store unavailable"),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The opened store; `None` until the first [`Self::status`] has finished.
    /// Its calls block (the host store): use it on a blocking thread.
    pub(crate) fn store(&self) -> Option<Arc<SwitchableStore>> {
        self.lock().store.clone()
    }

    /// Opens the store on first use; afterwards retries the platform store
    /// while secrets are in memory, and deletes what an earlier installation
    /// left there while that is pending (`first_start`). Concurrent calls
    /// share one blocking job; the state lock is never held while the store is
    /// called. Never await it with `AppShared::secret_writes` held: while the
    /// deletion is pending the job takes that lock itself, and both would wait
    /// for ever. Needs a tokio runtime.
    pub(crate) async fn status(self: &Arc<Self>) -> Result<SecretsStatus, FfiError> {
        // Reads the config, so before the state's lock.
        let leftovers = self.leftovers_pending();
        let mut rx = {
            let mut state = self.lock();
            match (&state.pending, &state.store) {
                (Some(rx), _) => rx.clone(),
                (None, Some(store))
                    if !leftovers
                        && (!store.backend().is_memory()
                            || matches!(self.source, Source::Memory)) =>
                {
                    return Ok(store.backend().into());
                }
                (None, store) => {
                    let store = store.clone();
                    let (tx, rx) = watch::channel(None);
                    state.pending = Some(rx.clone());
                    // Clears `pending` even if the job panics or never runs.
                    let guard = PendingGuard(self.clone());
                    tokio::task::spawn_blocking(move || {
                        let secrets = &guard.0;
                        let store = match store {
                            Some(store) => {
                                secrets.check(&store);
                                store
                            }
                            None => Arc::new(secrets.open()),
                        };
                        let status = SecretsStatus::from(store.backend());
                        guard.finish(store);
                        tx.send_replace(Some(status));
                    });
                    rx
                }
            }
        };
        let failed = || FfiError::internal("opening the secret store failed");
        let outcome = rx.wait_for(Option::is_some).await.map_err(|_| failed())?;
        (*outcome).ok_or_else(failed)
    }
}

struct PendingGuard(Arc<Secrets>);

impl PendingGuard {
    fn finish(self, store: Arc<SwitchableStore>) {
        self.0.lock().store = Some(store);
    }
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        self.0.lock().pending = None;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc;

    use tracing_subscriber::layer::SubscriberExt as _;

    use crate::logging::{LogLevel, LogSink, SinkLayer};

    /// A host store in memory. `unavailable` fails every call; `fail_get` fails
    /// reads with that reason, `fail_delete` deletes; `gate` makes the next
    /// `set` wait for the test, `get_gate` the next `get`.
    #[derive(Default)]
    pub(crate) struct TestStore {
        pub map: Mutex<BTreeMap<(String, String), Vec<u8>>>,
        pub written: Mutex<Vec<Vec<u8>>>,
        pub sets: AtomicUsize,
        pub gets: AtomicUsize,
        pub unavailable: AtomicBool,
        pub fail_get: Option<String>,
        pub fail_delete: AtomicBool,
        pub gate: Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>,
        pub get_gate: Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>,
    }

    impl TestStore {
        fn check(&self) -> Result<(), HostSecretStoreError> {
            if self.unavailable.load(Ordering::SeqCst) {
                return Err(HostSecretStoreError::Unavailable {
                    reason: "device locked".into(),
                });
            }
            Ok(())
        }
    }

    impl HostSecretStore for TestStore {
        fn get(
            &self,
            service: String,
            account: String,
        ) -> Result<Option<Vec<u8>>, HostSecretStoreError> {
            self.check()?;
            self.gets.fetch_add(1, Ordering::SeqCst);
            let gate = self.get_gate.lock().unwrap().take();
            if let Some((entered, release)) = gate {
                entered.send(()).unwrap();
                release.recv().unwrap();
            }
            if let Some(reason) = &self.fail_get {
                return Err(HostSecretStoreError::Failure {
                    reason: reason.clone(),
                });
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
            self.sets.fetch_add(1, Ordering::SeqCst);
            let gate = self.gate.lock().unwrap().take();
            if let Some((entered, release)) = gate {
                entered.send(()).unwrap();
                release.recv().unwrap();
            }
            self.written.lock().unwrap().push(value.clone());
            self.map.lock().unwrap().insert((service, account), value);
            Ok(())
        }

        fn delete(&self, service: String, account: String) -> Result<bool, HostSecretStoreError> {
            self.check()?;
            if self.fail_delete.load(Ordering::SeqCst) {
                return Err(HostSecretStoreError::Failure {
                    reason: "keystore delete failed".into(),
                });
            }
            Ok(self
                .map
                .lock()
                .unwrap()
                .remove(&(service, account))
                .is_some())
        }
    }

    #[derive(Default)]
    struct Lines(Mutex<Vec<String>>);

    impl LogSink for Lines {
        fn log(&self, _: LogLevel, target: String, message: String) -> Result<(), FfiError> {
            self.0.lock().unwrap().push(format!("{target} {message}"));
            Ok(())
        }
    }

    fn current_thread() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
    }

    #[test]
    fn adapter_maps_errors_without_values() {
        let store = Arc::new(TestStore::default());
        store.unavailable.store(true, Ordering::SeqCst);
        let adapter = HostAdapter(store);
        let e = adapter.set("svc", "acct", b"value-7781").unwrap_err();
        assert_eq!(e, HostSecretError::Unavailable("device locked".into()));
        assert!(!e.to_string().contains("value-7781"));
        let failure: HostSecretError = HostSecretStoreError::Failure {
            reason: "keystore".into(),
        }
        .into();
        assert_eq!(failure, HostSecretError::Failure("keystore".into()));
    }

    /// Kotlin passes the whole stack trace of an unexpected exception.
    #[test]
    fn unexpected_callback_error_is_a_failure() {
        let e = HostSecretStoreError::from(uniffi::UnexpectedUniFFICallbackError {
            reason: "java.lang.IllegalStateException: x\n\tat a.b(C.kt:1)\nCaused by: y".into(),
        });
        let HostSecretStoreError::Failure { reason } = &e else {
            panic!("{e:?}");
        };
        assert!(reason.contains("IllegalStateException: x"), "{reason:?}");
        assert!(
            !reason.contains("\tat") && !reason.contains("at a.b"),
            "{reason:?}"
        );
        assert!(!reason.chars().any(char::is_control), "{reason:?}");
    }

    /// Opening logs the host's failure text, which the store wrote, and never a
    /// value it was given.
    #[test]
    fn failures_never_leak_values() {
        let store = Arc::new(TestStore {
            fail_get: Some("MARKER-keystore-broken".into()),
            ..TestStore::default()
        });
        let lines = Arc::new(Lines::default());
        let sink: Arc<dyn LogSink> = lines.clone();
        let (layer, log_thread) = SinkLayer::start(sink, LogLevel::Trace).unwrap();
        let subscriber = tracing_subscriber::registry().with(layer);
        let opened =
            tracing::subscriber::with_default(subscriber, || Source::host(store.clone()).open());
        // The sink thread ends once the subscriber is gone and its lines are in.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !log_thread.is_finished() {
            assert!(
                std::time::Instant::now() < deadline,
                "the sink thread did not end"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        log_thread.join().unwrap();
        assert_eq!(opened.backend(), SecretBackend::MemoryForced);
        let written = store.written.lock().unwrap().clone();
        assert_eq!(written.len(), 1, "the probe wrote once");
        let value = String::from_utf8(written[0].clone()).unwrap();
        let lines = lines.0.lock().unwrap();
        assert!(
            lines.iter().any(|l| l.contains("MARKER-keystore-broken")),
            "{lines:?}"
        );
        for line in lines.iter() {
            assert!(!line.contains(&value), "{line}");
        }
        assert!(
            store.map.lock().unwrap().is_empty(),
            "the probe left an entry"
        );
    }

    #[test]
    fn host_store_opens_once_while_busy() {
        let store = Arc::new(TestStore::default());
        let (entered_tx, entered) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        *store.gate.lock().unwrap() = Some((entered_tx, release_rx));
        let secrets = Secrets::new(Source::host(store.clone()));
        let first = std::thread::spawn({
            let secrets = secrets.clone();
            move || current_thread().block_on(async move { secrets.status().await })
        });
        // The probe is inside the host store now.
        entered.recv().unwrap();
        let (registered_tx, registered) = mpsc::channel();
        let second = std::thread::spawn({
            let secrets = secrets.clone();
            move || {
                current_thread().block_on(async move {
                    let mut fut = std::pin::pin!(secrets.status());
                    std::future::poll_fn(|cx| {
                        assert!(fut.as_mut().poll(cx).is_pending());
                        std::task::Poll::Ready(())
                    })
                    .await;
                    registered_tx.send(()).unwrap();
                    fut.await
                })
            }
        });
        registered.recv().unwrap();
        release.send(()).unwrap();
        let platform = SecretsStatus {
            backend: SecretsBackend::Platform,
        };
        assert_eq!(first.join().unwrap().unwrap(), platform);
        assert_eq!(second.join().unwrap().unwrap(), platform);
        assert_eq!(store.sets.load(Ordering::SeqCst), 1);
        assert!(store.map.lock().unwrap().is_empty());
    }
}
