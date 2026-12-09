//! UniFFI facade over the shared core for the iOS and Android apps.
//!
//! Swift and Kotlin start from one object, [`Rustket`], created with the
//! secret store of the platform; it hands out the other objects
//! ([`ServerCandidate`], [`Account`]). Free functions cover logging and
//! diagnostics. Every async method runs on a process-wide tokio runtime. Calls that touch the
//! network first check [`platform_ready`]: on Android the host must call
//! `NativeBridge.initTls(context)` once before them.
//!
//! # Layout
//!
//! The methods of one exported object may be spread over several
//! `#[uniffi::export] impl` blocks in different modules (checked with UniFFI
//! 0.33.0: the bindings list the methods of every block). Each area keeps its
//! own block: `Rustket`'s constructors and diagnostics are here,
//! `probe_server`/`add_server` in `server.rs`, the room-list settings in
//! `account/view.rs`, `Account`'s methods in `account/` (one block per area
//! file). Two blocks must not define the same method name.
//!
//! Shared state lives in [`AppShared`]: the config ([`config::ConfigStore`]),
//! the secret store, the callback thread ([`notify::Notifier`]) and the
//! account handles.
//!
//! The records of the other areas are reached through the public `dto` and
//! `room` modules (`rustket_ffi::dto::timeline::…`), so they need no
//! re-export here.

mod account;
#[cfg(target_os = "android")]
mod android;
mod cleartext;
mod config;
pub mod dto;
mod error;
mod links;
mod logging;
mod notify;
pub mod room;
mod runtime;
mod secrets;
mod server;
#[cfg(test)]
mod test_dirs;
pub mod thread_list;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use rustket_core::ServerId;
use rustket_core::config::ServerEntry;
use rustket_core::login::ServerProbe;

pub use account::{Account, AccountObserver};
pub use dto::account::*;
pub use dto::actions::{MessageAction, ReactionUsers, Reactor, WhoReacted};
pub use dto::attachment::{Attachment, AttachmentContent, FileMedia};
pub use dto::rich::{BlockKind, EmojiRef, MentionKind, MentionRef, RichText, TextBlock, TextSpan};
pub use dto::room_list::{
    BadgeVariant, FoldedMark, Indicator, PreviewKind, RoomKind, RoomListPrefs, RoomListSnapshot,
    RoomPreview, RoomRow, RoomSection, RoomSort, SectionKind,
};
pub use dto::text::{LocalizedText, TextArg, TextLabel, TextValue};
pub use dto::thread_list::{ThreadFilter, ThreadListRow, ThreadListSnapshot};
pub use dto::timeline::{
    Asset, Author, Delivery, FollowState, MAX_UNREAD_THREADS, MessageBody, MessageRow, Participant,
    ReactionStub, RoomClosedReason, RoomHeader, RoomReading, SendAvailability, SendOptions,
    ThreadInfo, ThreadMark, ThreadSummary, TimelineSnapshot,
};
pub use error::{AuthRejection, ErrorInfo, ErrorKind, FfiError, Refusal};
pub use logging::{LogLevel, LogSink, set_log_sink};
pub use room::{Room, RoomObserver};
pub use secrets::{HostSecretStore, HostSecretStoreError, SecretsBackend, SecretsStatus};
pub use server::{ServerCandidate, ServerInfo};
pub use thread_list::{ThreadList, ThreadListObserver};

use account::restore::StartMode;
use config::ConfigStore;
use notify::Notifier;
use secrets::{Secrets, Source};

uniffi::setup_scaffolding!();

const MAX_PING_DELAY_MS: u64 = 10_000;

/// A greeting naming the library version, to check that the bindings load.
#[uniffi::export]
pub fn hello(name: String) -> String {
    format!("Hello, {name}, from Rustket {}", env!("CARGO_PKG_VERSION"))
}

/// The library version.
#[uniffi::export]
pub fn ffi_version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

/// Absolute directories owned by the host. Config and data may be shared with an
/// app extension; the cache is private to the app.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostDirs {
    pub config_dir: String,
    pub data_dir: String,
    pub cache_dir: String,
}

/// The state `Rustket.ping` reports to a [`ConnectionListener`] (a binding
/// check; an account's real connection is `Connection` in its snapshot).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ConnectionState {
    Offline,
    Connecting,
    Online,
}

/// Receives connection state changes. Implemented by the host app.
#[uniffi::export(foreign)]
pub trait ConnectionListener: Send + Sync {
    /// Returns a `Result` so that a throwing foreign implementation becomes an
    /// error: with a unit return the generated code panics instead.
    fn on_connection_state(&self, state: ConnectionState) -> Result<(), FfiError>;
}

type ListenerSlot = Arc<Mutex<Option<Arc<dyn ConnectionListener>>>>;

fn notify(slot: &ListenerSlot, state: ConnectionState) {
    let listener = slot.lock().unwrap_or_else(PoisonError::into_inner).clone();
    if let Some(listener) = listener
        && let Err(e) = listener.on_connection_state(state)
    {
        tracing::debug!(error = %e, "connection listener failed");
    }
}

/// Fails on Android until `NativeBridge.initTls` has succeeded; always passes
/// elsewhere.
pub(crate) fn platform_ready() -> Result<(), FfiError> {
    #[cfg(target_os = "android")]
    if !android::tls_ready() {
        return Err(FfiError::NotInitialized {
            reason: "NativeBridge.initTls has not been called".to_owned(),
        });
    }
    Ok(())
}

/// The core for one app process: owns the config, the secret store and the
/// accounts.
#[derive(uniffi::Object)]
pub struct Rustket {
    dirs: HostDirs,
    listener: ListenerSlot,
    shared: Arc<AppShared>,
}

/// State shared by `Rustket`, its accounts and their tasks. Locks guard only
/// short synchronous sections: no `.await` and no host callback inside them.
///
/// Lock order: `accounts`, then an account's actor link, then the config and
/// the snapshot slots. Nothing takes `accounts` while holding another of them.
/// `removing`, `purge` and `links` are leaves: nothing else is taken while one
/// is held.
pub(crate) struct AppShared {
    pub(crate) config: ConfigStore,
    pub(crate) secrets: Arc<Secrets>,
    pub(crate) notifier: Notifier,
    /// Held while an account is created, so that every actor started for the
    /// map is in it, and while `closed` is set.
    accounts: Mutex<BTreeMap<ServerId, Arc<Account>>>,
    /// Servers being removed (`remove_server`): taken out of `accounts`, entry
    /// still in the config. No account starts for them.
    removing: Mutex<BTreeSet<ServerId>>,
    /// Set by `Rustket`'s drop under the `accounts` lock: no account actor
    /// starts afterwards.
    closed: AtomicBool,
    /// The purge of pending secret deletions (`account::signout`).
    pub(crate) purge: Mutex<account::signout::PurgeState>,
    /// Held by a purge from reading the pending deletions until its deletes
    /// are done, and by a token write around its `set`, so that a purge never
    /// deletes a token written after it read its list. An async lock: it is
    /// held across the store calls on blocking threads.
    pub(crate) secret_writes: Arc<tokio::sync::Mutex<()>>,
    /// Actors started (the orphan tests).
    #[cfg(test)]
    pub(crate) actors_started: AtomicU64,
    /// Grows with every change of the room-list settings.
    pub(crate) prefs_rev: AtomicU64,
    /// The pending browser logins of every account (`links`): a leaf lock.
    pub(crate) links: links::LinkState,
    /// Whether the app is suspended, and the debounce of `network_changed`.
    pub(crate) net: account::lifecycle::NetState,
    /// `http://` servers other than this device are allowed (`cleartext`).
    allow_cleartext: AtomicBool,
}

impl Rustket {
    /// Checks that the directories are absolute and starts the runtime, the
    /// config writer and the callback thread. Creates nothing on disk and
    /// opens nothing.
    fn build(dirs: HostDirs, source: Source) -> Result<Arc<Self>, FfiError> {
        for (name, dir) in [
            ("config_dir", &dirs.config_dir),
            ("data_dir", &dirs.data_dir),
            ("cache_dir", &dirs.cache_dir),
        ] {
            if !Path::new(dir).is_absolute() {
                return Err(FfiError::invalid_argument(format!(
                    "{name} is not an absolute path"
                )));
            }
        }
        runtime::runtime()?;
        let shared = Arc::new(AppShared {
            config: ConfigStore::new(PathBuf::from(&dirs.config_dir))?,
            secrets: Secrets::new(source),
            notifier: Notifier::new()?,
            accounts: Mutex::default(),
            removing: Mutex::default(),
            closed: AtomicBool::new(false),
            purge: Mutex::default(),
            secret_writes: Arc::default(),
            #[cfg(test)]
            actors_started: AtomicU64::new(0),
            prefs_rev: AtomicU64::new(0),
            links: links::LinkState::default(),
            net: account::lifecycle::NetState::default(),
            allow_cleartext: AtomicBool::new(false),
        });
        Ok(Arc::new(Self {
            dirs,
            listener: Arc::default(),
            shared,
        }))
    }
}

impl AppShared {
    fn accounts_lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<ServerId, Arc<Account>>> {
        self.accounts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `start`: loads the config, opens the secret store, starts an account
    /// per configured server (`account::restore`), then purges the secrets
    /// of signed-out accounts. The purge starts after the accounts read their
    /// pending deletions, so a restore never races it.
    async fn start(self: &Arc<Self>) -> Result<Vec<AccountInfo>, FfiError> {
        self.config.load().await?;
        let status = self.secrets.status().await?;
        // Wakes only accounts of an earlier `start`: a new account reads its
        // token by itself.
        account::restore::secrets_checked(self, status);
        let accounts = account::restore::start_accounts(self);
        account::signout::request_purge(self, None);
        accounts
    }

    /// What follows a status of the secret store: once the platform store is
    /// usable, the accounts waiting for their token read it and the deletes
    /// that failed are retried.
    fn secrets_reported(self: &Arc<Self>, status: SecretsStatus) {
        account::restore::secrets_checked(self, status);
        if status.backend == SecretsBackend::Platform {
            account::signout::request_purge(self, None);
        }
    }

    /// Every question to the secret store for its status goes through here
    /// (`start` asks directly, to purge only after starting the accounts):
    /// awaits
    /// `Secrets::status` (which opens the store, or retries the platform
    /// store while secrets are in memory), then [`Self::secrets_reported`].
    /// Holds the shared state only for the synchronous parts, never across
    /// the await.
    pub(crate) async fn check_secrets(app: &Weak<Self>) -> Result<SecretsStatus, FfiError> {
        let closing = || FfiError::internal("the app is closing");
        let secrets = app.upgrade().ok_or_else(closing)?.secrets.clone();
        Self::check_secrets_of(&secrets, app).await
    }

    /// [`Self::check_secrets`] on `secrets`, which the caller keeps: the
    /// status call completes even when the `Rustket` goes meanwhile (only
    /// the wake-up needs it).
    pub(crate) async fn check_secrets_of(
        secrets: &Arc<Secrets>,
        app: &Weak<Self>,
    ) -> Result<SecretsStatus, FfiError> {
        let status = secrets.status().await?;
        if let Some(app) = app.upgrade() {
            app.secrets_reported(status);
        }
        Ok(status)
    }

    fn removing_lock(&self) -> std::sync::MutexGuard<'_, BTreeSet<ServerId>> {
        self.removing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The account of `sid`, started once with `mode`; `AccountStopped`
    /// once the `Rustket` is gone, `UnknownServer` while the server is being
    /// removed. Started under the map's lock, so that concurrent calls start
    /// one actor and none starts after [`Self::close`] or
    /// [`Self::take_account`].
    pub(crate) fn spawn_account(
        self: &Arc<Self>,
        sid: ServerId,
        mode: StartMode,
    ) -> Result<Arc<Account>, FfiError> {
        let mut accounts = self.accounts_lock();
        if self.is_closed() {
            return Err(FfiError::AccountStopped);
        }
        if self.removing_lock().contains(&sid) {
            return Err(FfiError::UnknownServer);
        }
        if let Some(a) = accounts.get(&sid) {
            return Ok(a.clone());
        }
        let account = Account::spawn(self, sid.clone(), mode)?;
        accounts.insert(sid, account.clone());
        Ok(account)
    }

    /// `remove_server`, first step: takes the account of `sid` out of the map
    /// and marks it removed, so that no actor of it starts again (neither
    /// here nor by `Account::reconnect`). `None` when no account runs for a
    /// configured `sid`; `UnknownServer` when `sid` is not configured or
    /// already being removed. [`Self::finish_removal`] ends the removal once
    /// the config entry is gone.
    pub(crate) fn take_account(&self, sid: &ServerId) -> Result<Option<Arc<Account>>, FfiError> {
        let mut accounts = self.accounts_lock();
        if self.removing_lock().contains(sid) {
            return Err(FfiError::UnknownServer);
        }
        let configured = self.config.read(|c| c.server(sid).is_some())?;
        if !configured && !accounts.contains_key(sid) {
            return Err(FfiError::UnknownServer);
        }
        self.removing_lock().insert(sid.clone());
        let account = accounts.remove(sid);
        if let Some(a) = &account {
            a.shared.mark_removed();
        }
        Ok(account)
    }

    /// The config entry of `sid` is gone: it is no longer being removed.
    pub(crate) fn finish_removal(&self, sid: &ServerId) {
        self.removing_lock().remove(sid);
    }

    /// The `Rustket` is going: no account starts from now on. Returns every
    /// account handle, for shutting them down.
    fn close(&self) -> Vec<Arc<Account>> {
        let accounts = self.accounts_lock();
        self.closed.store(true, Ordering::SeqCst);
        accounts.values().cloned().collect()
    }

    /// [`Self::close`] has run. Read under the `accounts` lock or under an
    /// account's link (`Account::reconnect`): `close` sets it before it shuts
    /// down any account, and the shutdown takes each link.
    pub(crate) fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Every account handle (cloned out of the map).
    pub(crate) fn account_handles(&self) -> Vec<Arc<Account>> {
        self.accounts_lock().values().cloned().collect()
    }

    /// The configured servers in display order; empty before `start`.
    pub(crate) fn accounts(&self) -> Vec<AccountInfo> {
        let known: BTreeMap<ServerId, (bool, Option<String>)> = self
            .accounts_lock()
            .iter()
            .map(|(sid, a)| {
                (
                    sid.clone(),
                    (a.shared.is_signed_in(), a.shared.server_version()),
                )
            })
            .collect();
        self.config
            .read(|c| {
                c.sorted_servers()
                    .into_iter()
                    .map(|e| {
                        let (signed_in, version) = known.get(&e.id).cloned().unwrap_or_default();
                        AccountInfo {
                            server_version: version,
                            ..AccountInfo::from_entry(e, signed_in)
                        }
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The configured server `sid`, with `signed_in` false.
    pub(crate) fn account_info(&self, sid: &ServerId) -> Option<AccountInfo> {
        self.config
            .read(|c| c.server(sid).map(|e| AccountInfo::from_entry(e, false)))
            .ok()
            .flatten()
    }

    /// `add_server`: refuses a configured URL, writes the entry, starts the
    /// account.
    fn add_server(self: &Arc<Self>, probe: &ServerProbe) -> Result<Arc<Account>, FfiError> {
        let url = probe.url.as_str();
        let sid = self.config.try_edit(|c| {
            if let Some(existing) = c.servers.iter().find(|s| s.url == url) {
                return Err(FfiError::ServerExists {
                    server_id: existing.id.as_str().to_owned(),
                });
            }
            Ok(c.add_server(ServerEntry::new(url, probe.meta.site_name.clone())))
        })?;
        self.spawn_account(
            sid,
            StartMode::SignedOut {
                meta: probe.meta.clone(),
                version: probe.info.best_version().map(str::to_owned),
            },
        )
    }
}

/// The accounts' actors end with the `Rustket`: each closes its session.
impl Drop for Rustket {
    fn drop(&mut self) {
        account::shutdown_all(self.shared.close());
    }
}

#[uniffi::export]
impl Rustket {
    /// Secrets in the host's secure storage (Android: the Keystore). The store
    /// is first used by `secrets_status`, never here.
    #[uniffi::constructor]
    pub fn with_host_secrets(
        dirs: HostDirs,
        secrets: Arc<dyn HostSecretStore>,
    ) -> Result<Arc<Self>, FfiError> {
        Self::build(dirs, Source::host(secrets))
    }

    /// Secrets in the iOS keychain (readable after the first unlock, never
    /// synchronised), in `access_group` when given, so that an app extension
    /// can share them. `Unsupported` on other platforms.
    #[uniffi::constructor]
    pub fn with_apple_keychain(
        dirs: HostDirs,
        access_group: Option<String>,
    ) -> Result<Arc<Self>, FfiError> {
        #[cfg(target_os = "ios")]
        return Self::build(dirs, Source::AppleKeychain(access_group));
        #[cfg(not(target_os = "ios"))]
        {
            let _ = (dirs, access_group);
            Err(FfiError::Unsupported {
                reason: "the Apple keychain is only available on iOS".to_owned(),
            })
        }
    }

    /// Secrets only in this process, lost when it ends: for tests and previews.
    #[uniffi::constructor]
    pub fn with_memory_secrets(dirs: HostDirs) -> Result<Arc<Self>, FfiError> {
        Self::build(dirs, Source::Memory)
    }

    /// The directories given to the constructor.
    pub fn dirs(&self) -> HostDirs {
        self.dirs.clone()
    }

    /// Replaces the connection listener; `None` removes it.
    pub fn set_connection_listener(&self, listener: Option<Arc<dyn ConnectionListener>>) {
        let old = {
            let mut slot = self.listener.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::replace(&mut *slot, listener)
        };
        // Dropped without the lock: freeing a foreign listener runs its
        // deinit/finalizer, which may call back into this method.
        drop(old);
    }

    /// Reports Connecting, sleeps `delay_ms` (at most 10000), reports Online and
    /// returns "pong".
    pub async fn ping(&self, delay_ms: u64) -> Result<String, FfiError> {
        let slot = self.listener.clone();
        runtime::run(async move {
            if delay_ms > MAX_PING_DELAY_MS {
                return Err(FfiError::invalid_argument(format!(
                    "delay_ms must be at most {MAX_PING_DELAY_MS}"
                )));
            }
            notify(&slot, ConnectionState::Connecting);
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            notify(&slot, ConnectionState::Online);
            Ok("pong".to_owned())
        })
        .await
    }

    /// Where secrets are kept. The first call opens the store (it probes the
    /// platform store with a temporary entry); while secrets are in memory
    /// because the platform store was unusable, each call tries it again. Call
    /// it at start, when the app returns to the foreground and when protected
    /// data becomes available: accounts waiting for their stored token
    /// (`WaitingForSecrets`) read it once the platform store is usable. Runs
    /// to completion even when the caller stops waiting, so a store that
    /// becomes usable always wakes those accounts. A usable platform store
    /// also retries, in the background, deleting the tokens of signed-out
    /// accounts that could not be deleted before.
    pub async fn secrets_status(&self) -> Result<SecretsStatus, FfiError> {
        let shared = Arc::downgrade(&self.shared);
        runtime::run_detached(async move { AppShared::check_secrets(&shared).await }).await
    }

    /// Loads the config, opens the secret store and sets up the configured
    /// accounts; returns them. A saved account signs in again with its stored
    /// token (`AccountPhase.Restoring`, then `SignedIn`; `WaitingForSecrets`
    /// while the store cannot be read). The restore runs on after this
    /// returns, so `AccountInfo.signed_in` is still false for those
    /// accounts: choose each account's screen from its `state().phase`
    /// (`Restoring`), not from `signed_in`. Call it once after the
    /// constructor, before the account calls; calling it again is harmless.
    /// Afterwards, in the background, deletes from the secret store the
    /// tokens of accounts that signed out while it could not delete them.
    /// Runs to completion even when the caller stops waiting.
    pub async fn start(&self) -> Result<Vec<AccountInfo>, FfiError> {
        let shared = self.shared.clone();
        runtime::run_detached(async move { shared.start().await }).await
    }

    /// The configured servers in display order; empty before `start`.
    pub fn accounts(&self) -> Vec<AccountInfo> {
        self.shared.accounts()
    }

    /// The account of a configured server; `UnknownServer` for any other id
    /// (and before `start`).
    pub fn account(&self, server_id: String) -> Result<Arc<Account>, FfiError> {
        self.shared
            .accounts_lock()
            .get(&ServerId(server_id))
            .cloned()
            .ok_or(FfiError::UnknownServer)
    }

    /// Checks the server at `url` (user input such as `chat.example.com`) with
    /// `/api/info`: returns its normalised URL and version.
    /// `CleartextNotAllowed` for an `http://` server that is not this device
    /// unless `set_allow_cleartext` allows it.
    pub async fn server_info(&self, url: String) -> Result<ServerInfo, FfiError> {
        let cleartext = self.shared.cleartext_allowed();
        runtime::run(async move {
            platform_ready()?;
            server::fetch(&url, cleartext).await
        })
        .await
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// The same directories for every call on one test's thread, removed
    /// when it ends (nothing is created in them here).
    fn dirs() -> HostDirs {
        thread_local! {
            static DIRS: HostDirs = {
                let base = crate::test_dirs::base("lib");
                let dir = |name: &str| base.join(name).to_string_lossy().into_owned();
                HostDirs {
                    config_dir: dir("config"),
                    data_dir: dir("data"),
                    cache_dir: dir("cache"),
                }
            };
        }
        DIRS.with(Clone::clone)
    }

    #[derive(Default)]
    struct Recorder(Mutex<Vec<ConnectionState>>);

    impl ConnectionListener for Recorder {
        fn on_connection_state(&self, state: ConnectionState) -> Result<(), FfiError> {
            self.0.lock().unwrap().push(state);
            Ok(())
        }
    }

    /// Polls `fut` the way a foreign executor would: from a plain thread with
    /// its own current-thread runtime, outside the facade runtime.
    fn block_on_foreign<F>(fut: F) -> F::Output
    where
        F: std::future::Future + Send + 'static,
        F::Output: Send + 'static,
    {
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap()
                .block_on(fut)
        })
        .join()
        .unwrap()
    }

    #[test]
    fn hello_and_version() {
        assert_eq!(
            hello("Ann".to_owned()),
            format!("Hello, Ann, from Rustket {}", env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(ffi_version(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn new_rejects_relative_path() {
        let mut d = dirs();
        d.data_dir = "relative/data".to_owned();
        assert!(matches!(
            Rustket::with_memory_secrets(d),
            Err(FfiError::InvalidArgument { .. })
        ));
        assert_eq!(Rustket::with_memory_secrets(dirs()).unwrap().dirs(), dirs());
    }

    #[test]
    fn ping_reports_states_and_pongs() {
        let rk = Rustket::with_memory_secrets(dirs()).unwrap();
        let recorder = Arc::new(Recorder::default());
        rk.set_connection_listener(Some(recorder.clone()));
        let reply = block_on_foreign(async move { rk.ping(20).await });
        assert_eq!(reply.unwrap(), "pong");
        assert_eq!(
            *recorder.0.lock().unwrap(),
            [ConnectionState::Connecting, ConnectionState::Online]
        );
    }

    #[test]
    fn ping_rejects_long_delay() {
        let rk = Rustket::with_memory_secrets(dirs()).unwrap();
        let reply = block_on_foreign(async move { rk.ping(MAX_PING_DELAY_MS + 1).await });
        assert!(matches!(reply, Err(FfiError::InvalidArgument { .. })));
    }

    #[test]
    fn removed_listener_is_not_called() {
        let rk = Rustket::with_memory_secrets(dirs()).unwrap();
        let recorder = Arc::new(Recorder::default());
        rk.set_connection_listener(Some(recorder.clone()));
        rk.set_connection_listener(None);
        let reply = block_on_foreign(async move { rk.ping(0).await });
        assert_eq!(reply.unwrap(), "pong");
        assert!(recorder.0.lock().unwrap().is_empty());
    }

    /// Unregisters itself when dropped, as a Swift `deinit` may do.
    struct SelfRemoving(std::sync::Weak<Rustket>);

    impl ConnectionListener for SelfRemoving {
        fn on_connection_state(&self, _: ConnectionState) -> Result<(), FfiError> {
            Ok(())
        }
    }

    impl Drop for SelfRemoving {
        fn drop(&mut self) {
            if let Some(rk) = self.0.upgrade() {
                rk.set_connection_listener(None);
            }
        }
    }

    #[test]
    fn replaced_listener_may_reenter_when_dropped() {
        let rk = Rustket::with_memory_secrets(dirs()).unwrap();
        rk.set_connection_listener(Some(Arc::new(SelfRemoving(Arc::downgrade(&rk)))));
        let (tx, rx) = std::sync::mpsc::channel();
        let rk2 = rk.clone();
        std::thread::spawn(move || {
            rk2.set_connection_listener(Some(Arc::new(Recorder::default())));
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_secs(5))
            .expect("replacing the listener deadlocked");
    }

    #[test]
    fn failing_listener_does_not_fail_ping() {
        struct Failing;
        impl ConnectionListener for Failing {
            fn on_connection_state(&self, _: ConnectionState) -> Result<(), FfiError> {
                Err(FfiError::internal("listener failed"))
            }
        }
        let rk = Rustket::with_memory_secrets(dirs()).unwrap();
        rk.set_connection_listener(Some(Arc::new(Failing)));
        let reply = block_on_foreign(async move { rk.ping(0).await });
        assert_eq!(reply.unwrap(), "pong");
    }

    // --- secrets -------------------------------------------------------------

    fn status(rk: &Arc<Rustket>) -> SecretsBackend {
        let rk = rk.clone();
        block_on_foreign(async move { rk.secrets_status().await })
            .unwrap()
            .backend
    }

    #[test]
    fn host_store_is_platform_and_probe_leaves_nothing() {
        let store = Arc::new(secrets::tests::TestStore::default());
        let rk = Rustket::with_host_secrets(dirs(), store.clone()).unwrap();
        assert_eq!(store.sets.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(status(&rk), SecretsBackend::Platform);
        assert_eq!(store.sets.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(store.map.lock().unwrap().is_empty());
        // Opened once: a second call does not probe again.
        assert_eq!(status(&rk), SecretsBackend::Platform);
        assert_eq!(store.sets.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn unavailable_host_store_is_memory_until_it_works() {
        let store = Arc::new(secrets::tests::TestStore::default());
        store
            .unavailable
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let rk = Rustket::with_host_secrets(dirs(), store.clone()).unwrap();
        assert_eq!(status(&rk), SecretsBackend::Memory);
        assert_eq!(status(&rk), SecretsBackend::Memory);
        store
            .unavailable
            .store(false, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(status(&rk), SecretsBackend::Platform);
        assert!(store.map.lock().unwrap().is_empty());
    }

    #[test]
    fn memory_secrets_are_memory() {
        let rk = Rustket::with_memory_secrets(dirs()).unwrap();
        assert_eq!(status(&rk), SecretsBackend::Memory);
        assert_eq!(status(&rk), SecretsBackend::Memory);
    }

    #[cfg(not(target_os = "ios"))]
    #[test]
    fn apple_keychain_is_unsupported_here() {
        assert!(matches!(
            Rustket::with_apple_keychain(dirs(), Some("group.x".into())),
            Err(FfiError::Unsupported { .. })
        ));
    }

    // --- server_info ----------------------------------------------------------

    /// Serves `response` (or closes the connection at once when `None`) to every
    /// connection on 127.0.0.1 until the test process ends. Returns the port and
    /// the count of accepted connections.
    fn serve(response: Option<&'static str>) -> (u16, Arc<AtomicUsize>) {
        let accepted = Arc::new(AtomicUsize::new(0));
        let counter = accepted.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_io()
                .build()
                .unwrap();
            rt.block_on(async move {
                use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                tx.send(listener.local_addr().unwrap().port()).unwrap();
                loop {
                    let Ok((mut socket, _)) = listener.accept().await else {
                        continue;
                    };
                    counter.fetch_add(1, Ordering::SeqCst);
                    let Some(response) = response else {
                        drop(socket);
                        continue;
                    };
                    tokio::spawn(async move {
                        let mut request = Vec::new();
                        let mut buf = [0u8; 1024];
                        while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                            match socket.read(&mut buf).await {
                                Ok(0) | Err(_) => return,
                                Ok(n) => request.extend_from_slice(&buf[..n]),
                            }
                        }
                        let _ = socket.write_all(response.as_bytes()).await;
                        let _ = socket.shutdown().await;
                    });
                }
            });
        });
        (rx.recv().unwrap(), accepted)
    }

    fn http_response(status: &str, content_type: &str, body: &str) -> &'static str {
        Box::leak(
            format!(
                "HTTP/1.1 {status}\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            )
            .into_boxed_str(),
        )
    }

    /// reqwest takes the proxy from the environment and does not bypass
    /// loopback by itself: with a proxy that `NO_PROXY` does not exclude for
    /// 127.0.0.1, the local test servers are unreachable.
    pub(crate) fn proxied() -> bool {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        let proxy = ["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]
            .into_iter()
            .find_map(var);
        let no_proxy = var("NO_PROXY")
            .or_else(|| var("no_proxy"))
            .unwrap_or_default();
        let bypassed = no_proxy
            .split(',')
            .map(str::trim)
            .any(|e| e == "*" || e == "127.0.0.1" || e.starts_with("127.0.0.1/"));
        if proxy.is_some() && !bypassed {
            eprintln!("skipped: a proxy is set in the environment and NO_PROXY lacks 127.0.0.1");
            return true;
        }
        false
    }

    fn server_info(url: String) -> Result<ServerInfo, FfiError> {
        let rk = Rustket::with_memory_secrets(dirs()).unwrap();
        block_on_foreign(async move { rk.server_info(url).await })
    }

    #[test]
    fn server_info_reads_the_version() {
        if proxied() {
            return;
        }
        let body = include_str!("../../rocketchat/tests/fixtures/info.json");
        let (port, accepted) = serve(Some(http_response("200 OK", "application/json", body)));
        let info = server_info(format!("  http://127.0.0.1:{port}/chat/?x=1#y ")).unwrap();
        assert_eq!(
            info,
            ServerInfo {
                url: format!("http://127.0.0.1:{port}/chat"),
                version: "8.9".to_owned(),
            }
        );
        let info = server_info(format!("http://127.0.0.1:{port}")).unwrap();
        assert_eq!(info.url, format!("http://127.0.0.1:{port}"));
        assert_eq!(accepted.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn server_info_prefers_the_full_version() {
        if proxied() {
            return;
        }
        let body = r#"{"version":"8.9","info":{"version":"8.9.1"},"success":true}"#;
        let (port, _) = serve(Some(http_response("200 OK", "application/json", body)));
        let info = server_info(format!("http://127.0.0.1:{port}")).unwrap();
        assert_eq!(info.version, "8.9.1");
    }

    #[test]
    fn server_info_404_is_not_rocketchat() {
        if proxied() {
            return;
        }
        for response in [
            http_response("404 Not Found", "text/html", "<h1>nope</h1>"),
            http_response("200 OK", "application/json", "{}"),
            // A web site whose fallback page answers every path.
            http_response("200 OK", "text/html", "<html><body>Welcome</body></html>"),
            http_response("200 OK", "application/json", r#"{"version":7}"#),
        ] {
            let (port, accepted) = serve(Some(response));
            assert_eq!(
                server_info(format!("http://127.0.0.1:{port}")),
                Err(FfiError::NotRocketChat),
                "{response}"
            );
            assert_eq!(accepted.load(Ordering::SeqCst), 1);
        }
    }

    #[test]
    fn server_info_closed_connection_is_network() {
        if proxied() {
            return;
        }
        let (port, accepted) = serve(None);
        let r = server_info(format!("http://127.0.0.1:{port}"));
        assert!(matches!(r, Err(FfiError::Network { .. })), "{r:?}");
        assert!(
            accepted.load(Ordering::SeqCst) >= 1,
            "the request never reached the test server"
        );
    }

    #[test]
    fn server_info_rejects_bad_urls() {
        for url in [
            "",
            "ftp://example.com",
            "http://",
            "https://user:pw@example.com",
            "https://user:pw@exa mple.com",
            "https://user:pw@",
        ] {
            let r = server_info(url.to_owned());
            assert!(
                matches!(&r, Err(FfiError::InvalidUrl { reason }) if !reason.contains("pw")),
                "{url}: {r:?}"
            );
        }
    }
}
