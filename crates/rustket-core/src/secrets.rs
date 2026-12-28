//! Secret storage for auth tokens and E2E secrets (the decrypted private key and
//! a generated E2E password not confirmed yet, see `crate::e2e::store`).
//!
//! The keyring is preferred. [`KeyringStore`] takes its entries from one of two
//! sources, both through `keyring-core`:
//!
//! - Desktop: the platform store of the `keyring` crate (Secret Service on
//!   Linux, Keychain, Windows Credential Manager), opened by [`open_default`].
//! - Every platform: a credential store supplied by the host
//!   ([`KeyringStore::with_store`], opened by [`open_report_with`]): the iOS
//!   protected data store, or a [`HostStore`] over the host's [`HostSecrets`]
//!   (the Android Keystore). Mobile hosts pass no file directory and
//!   [`FilePolicy::Forbidden`]: there is no file fallback there.
//!
//! When the keyring is unavailable, [`FilePolicy`] decides:
//!
//! - [`FilePolicy::Allowed`] (the default): [`open_default`] falls back to an
//!   unencrypted JSON file in the XDG data directory (mode 0600 on Unix only) and
//!   reports [`SecretBackend::File`] so the UI can warn about it.
//! - [`FilePolicy::Never`] (the user opted out of the file): secrets are kept in
//!   memory for this session only ([`SecretBackend::MemoryByPolicy`]); no file is
//!   created. A `secrets.json` left by an earlier fallback is loaded into memory
//!   and deleted together with any `secrets.json.broken-*`.
//! - [`FilePolicy::Forbidden`] (the Mac App Store flavor, set by the app): as
//!   `Never`, but the keyring failure is reported and the backend is
//!   [`SecretBackend::MemoryForced`], so the UI warns instead of the plaintext
//!   file appearing silently. An unsigned build's keychain error -34018
//!   (`errSecMissingEntitlement`) takes this path like any other failure.
//!
//! The rest:
//!
//! - The keyring is probed with a real write/read/delete round trip, so a keyring
//!   without a usable default collection is detected at startup instead of
//!   silently losing every token.
//! - Keyring calls run on one dedicated worker thread and give up after a timeout
//!   ([`SecretError::Timeout`]): a hung Secret Service or an unanswered unlock
//!   prompt cannot block the caller (or other secret operations) forever.
//! - The chosen backend is recorded next to the file store. When the keyring works,
//!   tokens left in the file by an earlier fallback are moved into it and the
//!   plaintext file is deleted; reads fall back to the file until then.
//! - A corrupted `secrets.json` is moved aside as `secrets.json.broken-<ts>` and
//!   the store continues empty.
//!
//! - [`SwitchableStore`] is the one instance handed to every user of the store;
//!   it swaps the backend at runtime when the policy changes (file ⇄ memory).
//!
//! Token keys are built with [`secret_key`]: `rustket:<server_id>:<user_id>`; E2E
//! keys start with `rustket-e2e:`. Values are never logged.
//!
//! The backends do blocking I/O: call these methods from a blocking context
//! (`tokio::task::spawn_blocking`), not from an async task.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, LazyLock, Mutex, RwLock};
use std::time::Duration;

use crate::config::ServerId;

mod host;
#[cfg(target_os = "ios")]
mod ios;

pub use host::{HostSecretError, HostSecrets, HostStore};
#[cfg(target_os = "ios")]
pub use ios::protected_keyring;

/// Keyring service name.
pub const SERVICE: &str = "rustket";
/// File used by [`FileStore`] inside its directory.
pub const SECRETS_FILE: &str = "secrets.json";
/// Records the backend chosen last time (`keyring` / `file`), next to [`SECRETS_FILE`].
pub const BACKEND_FILE: &str = "secret-backend";
/// Default time limit of a keyring operation (it may wait for an unlock prompt).
pub const KEYRING_TIMEOUT: Duration = Duration::from_secs(60);
/// Time limit of the startup probe.
pub const KEYRING_PROBE_TIMEOUT: Duration = Duration::from_secs(20);
/// Time limit of [`KeyringStore::delete_leftovers`]: it runs inside the start.
pub const LEFTOVERS_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    #[error("keyring error: {0}")]
    Keyring(String),
    /// The keyring is locked (and the unlock was refused) or has no collection
    /// to store items in.
    #[error("keyring storage not accessible: {0}")]
    NoStorageAccess(String),
    /// The keyring did not answer in time.
    #[error("keyring did not answer in time")]
    Timeout,
    #[error("secret file error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("secret file {0} is corrupted")]
    Corrupted(PathBuf),
}

pub type Result<T, E = SecretError> = std::result::Result<T, E>;

/// Key under which the auth token of `user_id` on `server` is stored.
pub fn secret_key(server: &ServerId, user_id: &str) -> String {
    format!("{SERVICE}:{server}:{user_id}")
}

/// Whether `key` is a secret (token or E2E secret) of an account of `server`.
fn is_secret_of(key: &str, server: &ServerId) -> bool {
    [SERVICE, crate::e2e::E2E_SECRET_PREFIX]
        .into_iter()
        .filter_map(|prefix| key.strip_prefix(prefix)?.strip_prefix(':'))
        .filter_map(|rest| rest.strip_prefix(server.as_str()))
        .any(|rest| rest.starts_with(':'))
}

pub trait SecretStore: Send + Sync {
    fn get(&self, key: &str) -> Result<Option<String>>;
    fn set(&self, key: &str, value: &str) -> Result<()>;
    /// Deleting a missing key is not an error.
    fn delete(&self, key: &str) -> Result<()>;
    /// Every entry, for backends that can list them (file, memory); `None`
    /// otherwise (the keyring).
    fn list_entries(&self) -> Result<Option<BTreeMap<String, String>>> {
        Ok(None)
    }
    /// The keyring that holds what earlier runs saved could not be opened: a
    /// key this store does not have may be there.
    fn misses_keyring(&self) -> bool {
        false
    }
}

impl<T: SecretStore + ?Sized> SecretStore for Arc<T> {
    fn get(&self, key: &str) -> Result<Option<String>> {
        (**self).get(key)
    }
    fn set(&self, key: &str, value: &str) -> Result<()> {
        (**self).set(key, value)
    }
    fn delete(&self, key: &str) -> Result<()> {
        (**self).delete(key)
    }
    fn list_entries(&self) -> Result<Option<BTreeMap<String, String>>> {
        (**self).list_entries()
    }
    fn misses_keyring(&self) -> bool {
        (**self).misses_keyring()
    }
}

/// Whether secrets may be written to a file when the keyring is unusable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FilePolicy {
    /// Fall back to the unencrypted file (the default).
    #[default]
    Allowed,
    /// Never write secrets to a file: keep them in memory for this session.
    Never,
    /// This build may never write the file (the user cannot change it): as
    /// [`Self::Never`], and an unusable keyring is reported.
    Forbidden,
}

impl FilePolicy {
    /// From the `secrets_memory_only` preference.
    pub fn memory_only(on: bool) -> Self {
        if on { Self::Never } else { Self::Allowed }
    }
}

/// Which backend [`open_default`] selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretBackend {
    Keyring,
    /// Plain file fallback: the UI should warn the user.
    File,
    /// Neither the keyring nor the data directory is usable; secrets are kept in
    /// memory only and the user has to log in on every start.
    Memory,
    /// The keyring is unusable and [`FilePolicy::Never`] forbids the file:
    /// secrets are kept in memory for this session only.
    MemoryByPolicy,
    /// The keyring is unusable and [`FilePolicy::Forbidden`] rules the file
    /// out: secrets are kept in memory for this session only; the UI warns.
    MemoryForced,
}

impl SecretBackend {
    fn as_str(self) -> &'static str {
        match self {
            Self::Keyring => "keyring",
            Self::File => "file",
            Self::Memory | Self::MemoryByPolicy | Self::MemoryForced => "memory",
        }
    }

    /// Secrets are lost when the app quits.
    pub fn is_memory(self) -> bool {
        matches!(
            self,
            Self::Memory | Self::MemoryByPolicy | Self::MemoryForced
        )
    }
}

// --- keyring ----------------------------------------------------------------------

type Job = Box<dyn FnOnce() + Send>;

/// The single thread all keyring calls run on (the platform store is global and
/// serialises calls anyway).
static WORKER: LazyLock<Mutex<Option<mpsc::Sender<Job>>>> = LazyLock::new(|| {
    let (tx, rx) = mpsc::channel::<Job>();
    let spawned = std::thread::Builder::new()
        .name("rustket-keyring".into())
        .spawn(move || {
            while let Ok(job) = rx.recv() {
                // A panicking call must not take the worker down with it.
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).is_err() {
                    tracing::warn!("keyring call panicked");
                }
            }
        });
    match spawned {
        Ok(_) => Mutex::new(Some(tx)),
        Err(e) => {
            tracing::warn!(error = %e, "cannot start the keyring thread");
            Mutex::new(None)
        }
    }
});

/// Runs `f` on the keyring thread and waits at most `timeout` for its result.
fn on_worker<T: Send + 'static>(
    timeout: Duration,
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    let (tx, rx) = mpsc::sync_channel(1);
    let job: Job = Box::new(move || {
        let _ = tx.send(f());
    });
    {
        let guard = WORKER.lock().unwrap_or_else(|p| p.into_inner());
        let sender = guard
            .as_ref()
            .ok_or_else(|| SecretError::Keyring("keyring thread unavailable".into()))?;
        sender
            .send(job)
            .map_err(|_| SecretError::Keyring("keyring thread stopped".into()))?;
    }
    match rx.recv_timeout(timeout) {
        Ok(r) => r,
        Err(RecvTimeoutError::Timeout) => {
            tracing::warn!(?timeout, "keyring call timed out");
            Err(SecretError::Timeout)
        }
        Err(RecvTimeoutError::Disconnected) => {
            Err(SecretError::Keyring("keyring call aborted".into()))
        }
    }
}

fn kr_err(e: keyring_core::Error) -> SecretError {
    match e {
        keyring_core::Error::NoStorageAccess(_) => SecretError::NoStorageAccess(e.to_string()),
        e => SecretError::Keyring(e.to_string()),
    }
}

/// As [`kr_err`], without the texts that may quote an entry.
fn leftover_err(e: keyring_core::Error) -> SecretError {
    match e {
        e @ (keyring_core::Error::PlatformFailure(_)
        | keyring_core::Error::NoStorageAccess(_)
        | keyring_core::Error::NoEntry) => kr_err(e),
        _ => SecretError::Keyring("an entry cannot be listed or deleted".into()),
    }
}

/// Windows Credential Manager holds at most 2560 bytes per credential and the
/// password API stores UTF-16, which an E2E private key (JWK) exceeds: values
/// are stored as UTF-8 bytes there.
fn kr_set(entry: &keyring_core::Entry, value: &str) -> keyring_core::Result<()> {
    #[cfg(windows)]
    return entry.set_secret(value.as_bytes());
    #[cfg(not(windows))]
    entry.set_password(value)
}

fn kr_get(entry: &keyring_core::Entry) -> keyring_core::Result<String> {
    #[cfg(windows)]
    return entry.get_secret().and_then(|bytes| {
        String::from_utf8(bytes).map_err(|e| keyring_core::Error::BadEncoding(e.into_bytes()))
    });
    #[cfg(not(windows))]
    entry.get_password()
}

/// Where a [`KeyringStore`] takes its entries from.
#[derive(Debug, Clone)]
enum Source {
    /// The platform store of the `keyring` crate (`v1` API).
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    Platform,
    /// A credential store supplied by the caller, with the modifiers passed to
    /// every `build`.
    Supplied {
        store: Arc<keyring_core::CredentialStore>,
        modifiers: HashMap<String, String>,
    },
}

impl Source {
    fn entry(&self, key: &str) -> Result<keyring_core::Entry> {
        match self {
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            Self::Platform => keyring::Entry::new(SERVICE, key)
                .map(|e| e.inner)
                .map_err(kr_err),
            Self::Supplied { store, modifiers } => {
                let modifiers: HashMap<&str, &str> = modifiers
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                store
                    .build(SERVICE, key, (!modifiers.is_empty()).then_some(&modifiers))
                    .map_err(kr_err)
            }
        }
    }

    /// The probe entry's key. A supplied store may be shared with another
    /// process (the iOS app and its notification extension use one keychain
    /// access group), so each of its probes uses a key of its own; the platform
    /// store keeps the fixed `rustket:probe`.
    fn probe_key(&self, value: &str) -> String {
        match self {
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            Self::Platform => format!("{SERVICE}:probe"),
            Self::Supplied { .. } => format!("{SERVICE}:probe:{value}"),
        }
    }

    /// Writes, reads back and deletes a probe entry (on the keyring thread).
    fn probe(&self) -> Result<()> {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        if matches!(self, Self::Platform)
            && let Err(e) = keyring::Entry::store_status()
        {
            return Err(SecretError::Keyring(e.to_string()));
        }
        let value = rocketchat::ids::random_id();
        let probe = self.entry(&self.probe_key(&value))?;
        kr_set(&probe, &value).map_err(kr_err)?;
        let read = kr_get(&probe).map_err(kr_err);
        let _ = probe.delete_credential();
        if read? != value {
            return Err(SecretError::Keyring(
                "probe value did not round-trip".into(),
            ));
        }
        Ok(())
    }
}

/// Keyring entries through `keyring-core`, with a time limit per call: the
/// platform store of the `keyring` 4 crate on desktop, or a credential store
/// supplied by the caller ([`Self::with_store`], every platform).
#[derive(Debug, Clone)]
pub struct KeyringStore {
    timeout: Duration,
    source: Source,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl Default for KeyringStore {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl KeyringStore {
    pub fn new() -> Self {
        Self::with_timeout(KEYRING_TIMEOUT)
    }

    pub fn with_timeout(timeout: Duration) -> Self {
        Self {
            timeout,
            source: Source::Platform,
        }
    }

    /// The platform store over a new connection (blocking; asks for no
    /// unlock). The `keyring` crate connects once per process and keeps a
    /// failure, so a Secret Service that came up or was restarted later is
    /// reached only this way.
    pub fn reopened() -> Result<Self> {
        #[cfg(not(any(windows, target_os = "macos")))]
        return on_worker(KEYRING_PROBE_TIMEOUT, || {
            zbus_secret_service_keyring_store::Store::new().map_err(kr_err)
        })
        .map(|store| Self::with_store(store, HashMap::new()));
        #[cfg(any(windows, target_os = "macos"))]
        Ok(Self::new())
    }

    /// Whether the platform store can actually store a secret: writes, reads back
    /// and deletes a probe entry (this may show an unlock prompt).
    pub fn probe() -> Result<()> {
        Self::new().probe_store()
    }
}

impl KeyringStore {
    /// Entries built by `store`, with `modifiers` passed to every `build`
    /// (`None` when empty). Nothing process-global is set.
    pub fn with_store(
        store: Arc<keyring_core::CredentialStore>,
        modifiers: HashMap<String, String>,
    ) -> Self {
        Self {
            timeout: KEYRING_TIMEOUT,
            source: Source::Supplied { store, modifiers },
        }
    }

    /// Whether this store can actually store a secret: writes, reads back and
    /// deletes a probe entry (`rustket:probe:<random>` for a supplied store).
    /// One nobody waits for any more does not start: behind an unanswered
    /// unlock prompt it would only bring up the next.
    pub fn probe_store(&self) -> Result<()> {
        self.probe_within(KEYRING_PROBE_TIMEOUT)
    }

    fn probe_within(&self, timeout: Duration) -> Result<()> {
        let source = self.source.clone();
        let waiting = Arc::new(());
        let waited_for = Arc::downgrade(&waiting);
        on_worker(timeout, move || {
            if waited_for.strong_count() == 0 {
                return Err(SecretError::Timeout);
            }
            source.probe()
        })
    }

    /// Deletes every entry of the service [`SERVICE`] from a supplied store,
    /// except those of the accounts of `keep`. Returns how many; `None` when
    /// the store cannot list its entries (a [`HostStore`]; the platform store
    /// of the desktop is never asked). Every entry is tried, the first failure
    /// is returned; its text names no entry.
    ///
    /// Search and deletes are one job of the keyring thread. So also one that
    /// goes on after [`LEFTOVERS_TIMEOUT`] never deletes an entry whose `set`
    /// was called after this returned.
    pub fn delete_leftovers(&self, keep: Vec<ServerId>) -> Result<Option<usize>> {
        self.delete_leftovers_within(LEFTOVERS_TIMEOUT, keep)
    }

    fn delete_leftovers_within(
        &self,
        timeout: Duration,
        keep: Vec<ServerId>,
    ) -> Result<Option<usize>> {
        let store = match &self.source {
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            Source::Platform => return Ok(None),
            Source::Supplied { store, .. } => store.clone(),
        };
        on_worker(timeout, move || {
            let found = match store.search(&HashMap::from([("service", SERVICE)])) {
                Ok(found) => found,
                Err(keyring_core::Error::NotSupportedByStore(_)) => return Ok(None),
                Err(e) => return Err(leftover_err(e)),
            };
            let (mut deleted, mut first) = (0, None);
            for entry in found {
                // A store may match more loosely than by the whole name.
                let ours = entry.get_specifiers().is_some_and(|(service, key)| {
                    service == SERVICE && !keep.iter().any(|s| is_secret_of(&key, s))
                });
                if !ours {
                    continue;
                }
                match entry.delete_credential() {
                    Ok(()) => deleted += 1,
                    Err(keyring_core::Error::NoEntry) => {}
                    Err(e) => {
                        first.get_or_insert(leftover_err(e));
                    }
                }
            }
            first.map_or(Ok(Some(deleted)), Err)
        })
    }
}

impl SecretStore for KeyringStore {
    fn get(&self, key: &str) -> Result<Option<String>> {
        let (source, key) = (self.source.clone(), key.to_owned());
        on_worker(self.timeout, move || match kr_get(&source.entry(&key)?) {
            Ok(v) => Ok(Some(v)),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(e) => Err(kr_err(e)),
        })
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        let (source, key, value) = (self.source.clone(), key.to_owned(), value.to_owned());
        on_worker(self.timeout, move || {
            kr_set(&source.entry(&key)?, &value).map_err(kr_err)
        })
    }

    fn delete(&self, key: &str) -> Result<()> {
        let (source, key) = (self.source.clone(), key.to_owned());
        on_worker(self.timeout, move || {
            match source.entry(&key)?.delete_credential() {
                Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
                Err(e) => Err(kr_err(e)),
            }
        })
    }
}

// --- file -------------------------------------------------------------------------

/// Unencrypted JSON map `{key: value}` in a file with mode 0600.
#[derive(Debug)]
pub struct FileStore {
    path: PathBuf,
    lock: Mutex<()>,
    recovered: Mutex<Option<PathBuf>>,
}

impl FileStore {
    /// Store in `dir/secrets.json` (the directory is created on first write).
    pub fn new(dir: &Path) -> Self {
        Self {
            path: dir.join(SECRETS_FILE),
            lock: Mutex::new(()),
            recovered: Mutex::new(None),
        }
    }

    /// `$XDG_DATA_HOME/rustket` (platform equivalent elsewhere). Not on mobile.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub fn default_dir() -> Option<PathBuf> {
        directories::ProjectDirs::from("", "", "rustket").map(|d| d.data_dir().to_owned())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Where a corrupted file was moved to, if that happened (once).
    pub fn take_recovery(&self) -> Option<PathBuf> {
        self.recovered
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
    }

    fn io_err(&self) -> impl Fn(io::Error) -> SecretError + '_ {
        move |source| SecretError::Io {
            path: self.path.clone(),
            source,
        }
    }

    /// Reads the map; a file that is not a JSON string map is moved aside.
    fn read(&self) -> Result<BTreeMap<String, String>> {
        match fs::read(&self.path) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(map) => Ok(map),
                Err(_) => {
                    let ts = chrono::Utc::now().timestamp();
                    let mut broken = self.path.as_os_str().to_owned();
                    broken.push(format!(".broken-{ts}"));
                    let broken = PathBuf::from(broken);
                    tracing::warn!(path = %self.path.display(), moved_to = %broken.display(), "secret file is corrupted; starting empty");
                    fs::rename(&self.path, &broken).map_err(self.io_err())?;
                    *self.recovered.lock().unwrap_or_else(|p| p.into_inner()) = Some(broken);
                    Ok(BTreeMap::new())
                }
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(self.io_err()(e)),
        }
    }

    fn write(&self, map: &BTreeMap<String, String>) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir).map_err(self.io_err())?;
        }
        let data =
            serde_json::to_vec_pretty(map).map_err(|e| self.io_err()(io::Error::other(e)))?;
        crate::config::write_atomic(&self.path, &data).map_err(|e| match e {
            crate::config::ConfigError::Io { source, .. } => self.io_err()(source),
            other => self.io_err()(io::Error::other(other.to_string())),
        })
    }

    fn with_lock<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        let _g = self.lock.lock().unwrap_or_else(|p| p.into_inner());
        f()
    }

    /// Whether the directory is writable (creates it if needed).
    pub fn probe(&self) -> Result<()> {
        self.with_lock(|| {
            let map = self.read()?;
            self.write(&map)
        })
    }

    /// Every stored entry.
    pub fn entries(&self) -> Result<BTreeMap<String, String>> {
        self.with_lock(|| self.read())
    }

    /// Adds `entries` (replacing equal keys) in one write.
    pub fn merge(&self, entries: &BTreeMap<String, String>) -> Result<()> {
        self.with_lock(|| {
            let mut map = self.read()?;
            map.extend(entries.iter().map(|(k, v)| (k.clone(), v.clone())));
            self.write(&map)
        })
    }

    /// Deletes the file when it holds no entries.
    fn remove_if_empty(&self) -> Result<()> {
        self.with_lock(|| {
            if self.read()?.is_empty() {
                match fs::remove_file(&self.path) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(self.io_err()(e)),
                }
            }
            Ok(())
        })
    }
}

impl SecretStore for FileStore {
    fn get(&self, key: &str) -> Result<Option<String>> {
        self.with_lock(|| Ok(self.read()?.get(key).cloned()))
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        self.with_lock(|| {
            let mut map = self.read()?;
            map.insert(key.to_owned(), value.to_owned());
            self.write(&map)
        })
    }

    fn delete(&self, key: &str) -> Result<()> {
        self.with_lock(|| {
            let mut map = self.read()?;
            if map.remove(key).is_some() {
                self.write(&map)?;
            }
            Ok(())
        })
    }

    fn list_entries(&self) -> Result<Option<BTreeMap<String, String>>> {
        self.entries().map(Some)
    }
}

/// The `secrets.json.broken-*` copies in `dir`.
fn broken_files(dir: &Path) -> Vec<PathBuf> {
    files_with_prefix(dir, &format!("{SECRETS_FILE}.broken-"))
}

/// Deletes `paths`; missing files are not an error. Every file is tried, the
/// first error is returned.
fn remove_files(paths: impl IntoIterator<Item = PathBuf>) -> Result<()> {
    let mut first = None;
    for path in paths {
        match fs::remove_file(&path) {
            Ok(()) => tracing::info!(path = %path.display(), "deleted a secret file"),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                tracing::warn!(path = %path.display(), error = %source, "cannot delete a secret file");
                first.get_or_insert(SecretError::Io { path, source });
            }
        }
    }
    first.map_or(Ok(()), Err)
}

/// Files in `dir` whose name starts with `prefix`.
fn files_with_prefix(dir: &Path, prefix: &str) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .map(|list| {
            list.flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with(prefix))
                .map(|e| e.path())
                .collect()
        })
        .unwrap_or_default()
}

/// Temporary files of an interrupted atomic write of `path` (they hold a full
/// copy of the secrets).
fn temp_files(path: &Path) -> Vec<PathBuf> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Vec::new();
    };
    files_with_prefix(dir, &format!(".{}.tmp-", name.to_string_lossy()))
}

/// Deletes `dir/secrets.json` (and the file it links to, when it is a symlink:
/// writes go to the target), every `dir/secrets.json.broken-*` and leftover
/// temporary files of interrupted writes.
pub fn remove_secret_files(dir: &Path) -> Result<()> {
    let path = dir.join(SECRETS_FILE);
    let target = crate::config::write_target(&path);
    let mut paths = Vec::new();
    if target != path {
        paths.push(target.clone());
        paths.extend(temp_files(&target));
    }
    paths.push(path.clone());
    paths.extend(temp_files(&path));
    paths.extend(broken_files(dir));
    remove_files(paths)
}

// --- memory -----------------------------------------------------------------------

/// In-memory store (tests, last-resort fallback).
#[derive(Default)]
pub struct MemoryStore {
    map: Mutex<BTreeMap<String, String>>,
}

impl std::fmt::Debug for MemoryStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryStore")
            .field("entries", &self.map().len())
            .finish()
    }
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_entries(entries: BTreeMap<String, String>) -> Self {
        Self {
            map: Mutex::new(entries),
        }
    }

    fn map(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, String>> {
        self.map.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl SecretStore for MemoryStore {
    fn get(&self, key: &str) -> Result<Option<String>> {
        Ok(self.map().get(key).cloned())
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        self.map().insert(key.to_owned(), value.to_owned());
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<()> {
        self.map().remove(key);
        Ok(())
    }

    fn list_entries(&self) -> Result<Option<BTreeMap<String, String>>> {
        Ok(Some(self.map().clone()))
    }
}

// --- keyring with the file as legacy source ---------------------------------------

/// The keyring, plus the file store as a read-only legacy source: tokens written
/// there by an earlier fallback are still found; writing or deleting a key also
/// removes it from the file (deleted once empty).
pub struct KeyringWithLegacyFile {
    keyring: Box<dyn SecretStore>,
    file: FileStore,
}

impl KeyringWithLegacyFile {
    fn forget_legacy(&self, key: &str) {
        let r = self
            .file
            .delete(key)
            .and_then(|()| self.file.remove_if_empty());
        if let Err(e) = r {
            tracing::warn!(error = %e, "cannot remove a token from the secret file");
        }
    }
}

impl SecretStore for KeyringWithLegacyFile {
    fn get(&self, key: &str) -> Result<Option<String>> {
        match self.keyring.get(key)? {
            Some(v) => Ok(Some(v)),
            None => Ok(self.file.get(key).unwrap_or_else(|e| {
                tracing::warn!(error = %e, "cannot read the legacy secret file");
                None
            })),
        }
    }

    fn set(&self, key: &str, value: &str) -> Result<()> {
        self.keyring.set(key, value)?;
        self.forget_legacy(key);
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<()> {
        self.keyring.delete(key)?;
        self.forget_legacy(key);
        Ok(())
    }
}

// --- selection ----------------------------------------------------------------------

/// Something the UI may want to tell the user about the secret store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretNotice {
    /// The keyring failed; why.
    KeyringUnavailable(String),
    /// The keyring was used last time but is unavailable now: tokens stored there
    /// cannot be read in this session.
    KeyringTokensUnreachable,
    /// Tokens from an earlier file fallback were moved into the keyring.
    MigratedToKeyring { count: usize },
    /// Secrets are still in the plaintext file (moving or deleting them failed).
    PlaintextTokensLeft { count: usize },
    /// [`FilePolicy::Never`]: the file left by an earlier fallback was loaded
    /// into memory and deleted (only reported when it held entries).
    FileRemoved { count: usize },
    /// [`FilePolicy::Never`]: the secret file could not be read or deleted and
    /// is still on disk.
    FileNotRemoved { path: PathBuf },
    /// A corrupted secret file was moved aside.
    FileRecovered { moved_to: PathBuf },
}

/// Result of [`open_default_report`] and [`open_report_with`].
pub struct OpenedSecrets {
    pub store: Box<dyn SecretStore>,
    pub backend: SecretBackend,
    pub notices: Vec<SecretNotice>,
    /// The file store directory the selection was given.
    pub dir: Option<PathBuf>,
}

fn read_backend_record(dir: &Path) -> Option<String> {
    fs::read_to_string(dir.join(BACKEND_FILE))
        .ok()
        .map(|s| s.trim().to_owned())
}

fn write_backend_record(dir: &Path, backend: SecretBackend) {
    if read_backend_record(dir).as_deref() == Some(backend.as_str()) {
        return;
    }
    let r = fs::create_dir_all(dir)
        .map_err(|e| e.to_string())
        .and_then(|()| {
            crate::config::write_atomic(&dir.join(BACKEND_FILE), backend.as_str().as_bytes())
                .map_err(|e| e.to_string())
        });
    if let Err(e) = r {
        tracing::warn!(error = %e, "cannot record the secret backend");
    }
}

/// Moves every token from `file` into `keyring`. Returns (moved, left).
fn migrate(file: &FileStore, keyring: &dyn SecretStore) -> (usize, usize) {
    let entries = match file.entries() {
        Ok(e) => e,
        Err(e) => {
            tracing::warn!(error = %e, "cannot read the secret file for migration");
            return (0, 0);
        }
    };
    let mut moved = 0;
    for (k, v) in &entries {
        let ok = keyring
            .set(k, v)
            .and_then(|()| keyring.get(k))
            .is_ok_and(|read| read.as_deref() == Some(v.as_str()));
        if ok && file.delete(k).is_ok() {
            moved += 1;
        }
    }
    if let Err(e) = file.remove_if_empty() {
        tracing::warn!(error = %e, "cannot delete the emptied secret file");
    }
    (moved, entries.len() - moved)
}

/// Picks the backend given the keyring probe result, the file directory and
/// the file policy.
fn select(
    dir: Option<PathBuf>,
    keyring: Result<Box<dyn SecretStore>>,
    policy: FilePolicy,
) -> OpenedSecrets {
    let mut notices = Vec::new();
    let opened_dir = dir.clone();
    let previous = dir.as_deref().and_then(read_backend_record);
    match keyring {
        Ok(keyring) => {
            let Some(dir) = dir else {
                return OpenedSecrets {
                    store: keyring,
                    backend: SecretBackend::Keyring,
                    notices,
                    dir: opened_dir,
                };
            };
            let file = FileStore::new(&dir);
            let (moved, left) = migrate(&file, keyring.as_ref());
            if moved > 0 {
                tracing::info!(moved, "moved secrets from the secret file into the keyring");
                notices.push(SecretNotice::MigratedToKeyring { count: moved });
            }
            if left > 0 {
                notices.push(SecretNotice::PlaintextTokensLeft { count: left });
            }
            if let Some(moved_to) = file.take_recovery()
                && policy == FilePolicy::Allowed
            {
                notices.push(SecretNotice::FileRecovered { moved_to });
            }
            if policy != FilePolicy::Allowed {
                let _ = remove_files(leftover_files(&dir));
            }
            write_backend_record(&dir, SecretBackend::Keyring);
            OpenedSecrets {
                store: Box::new(KeyringWithLegacyFile { keyring, file }),
                backend: SecretBackend::Keyring,
                notices,
                dir: opened_dir,
            }
        }
        Err(e) if policy != FilePolicy::Allowed => {
            let backend = if policy == FilePolicy::Forbidden {
                tracing::warn!(error = %e, "OS keyring unavailable; keeping secrets in memory (no file in this build)");
                notices.push(SecretNotice::KeyringUnavailable(e.to_string()));
                SecretBackend::MemoryForced
            } else {
                tracing::warn!(error = %e, "OS keyring unavailable; keeping secrets in memory (no file by preference)");
                SecretBackend::MemoryByPolicy
            };
            if previous.as_deref() == Some(SecretBackend::Keyring.as_str()) {
                notices.push(SecretNotice::KeyringTokensUnreachable);
            }
            let memory = MemoryStore::new();
            if let Some(dir) = &dir {
                load_and_remove_file(dir, &memory, &mut notices);
            }
            OpenedSecrets {
                store: Box::new(memory),
                backend,
                notices,
                dir: opened_dir,
            }
        }
        Err(e) => {
            tracing::warn!(error = %e, "OS keyring unavailable; falling back to a file");
            notices.push(SecretNotice::KeyringUnavailable(e.to_string()));
            if previous.as_deref() == Some(SecretBackend::Keyring.as_str()) {
                notices.push(SecretNotice::KeyringTokensUnreachable);
            }
            if let Some(dir) = dir {
                let store = FileStore::new(&dir);
                let probed = store.probe();
                if let Some(moved_to) = store.take_recovery() {
                    notices.push(SecretNotice::FileRecovered { moved_to });
                }
                match probed {
                    Ok(()) => {
                        // Keep the "keyring" record while its tokens are unreachable,
                        // so the next start still reports it.
                        if previous.as_deref() != Some(SecretBackend::Keyring.as_str()) {
                            write_backend_record(&dir, SecretBackend::File);
                        }
                        return OpenedSecrets {
                            store: Box::new(store),
                            backend: SecretBackend::File,
                            notices,
                            dir: opened_dir,
                        };
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "secret file unusable; keeping tokens in memory");
                    }
                }
            }
            OpenedSecrets {
                store: Box::new(MemoryStore::new()),
                backend: SecretBackend::Memory,
                notices,
                dir: opened_dir,
            }
        }
    }
}

/// [`FilePolicy::Never`] without a keyring: the entries of a `secrets.json`
/// left by an earlier fallback go into `memory` (no forced logout), then the
/// file and its `.broken-*` copies are deleted. Nothing is created.
fn load_and_remove_file(dir: &Path, memory: &MemoryStore, notices: &mut Vec<SecretNotice>) {
    let path = dir.join(SECRETS_FILE);
    let mut count = 0;
    if fs::symlink_metadata(&path).is_ok() {
        // A corrupted file is moved aside by the read (and deleted below).
        match FileStore::new(dir).entries() {
            Ok(entries) => {
                count = entries.len();
                memory.map().extend(entries);
            }
            Err(e) => {
                // Unreadable: keep it, its secrets would be lost otherwise.
                tracing::warn!(error = %e, "cannot read the secret file; leaving it in place");
                let _ = remove_files(leftover_files(dir));
                notices.push(SecretNotice::FileNotRemoved { path });
                return;
            }
        }
    }
    match remove_secret_files(dir) {
        Ok(()) if count > 0 => notices.push(SecretNotice::FileRemoved { count }),
        Ok(()) => {}
        Err(_) if count > 0 => notices.push(SecretNotice::PlaintextTokensLeft { count }),
        Err(SecretError::Io { path, .. }) => notices.push(SecretNotice::FileNotRemoved { path }),
        Err(_) => {}
    }
}

/// The `.broken-*` copies and temporary files next to `dir/secrets.json`.
fn leftover_files(dir: &Path) -> Vec<PathBuf> {
    let mut paths = broken_files(dir);
    paths.extend(temp_files(&dir.join(SECRETS_FILE)));
    paths
}

/// Probes the OS keyring and, by `policy`, falls back to the file store or to
/// memory (then to memory when the directory is unusable), migrating file
/// secrets into a working keyring. Blocking: call from `spawn_blocking`.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn open_default_report(policy: FilePolicy) -> OpenedSecrets {
    let keyring =
        KeyringStore::probe().map(|()| Box::new(KeyringStore::new()) as Box<dyn SecretStore>);
    select(FileStore::default_dir(), keyring, policy)
}

/// [`open_default_report`] without the notices.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn open_default(policy: FilePolicy) -> (Box<dyn SecretStore>, SecretBackend) {
    let o = open_default_report(policy);
    (o.store, o.backend)
}

/// Probes `store` and, by `policy`, falls back to the file store in `dir` or to
/// memory, as [`open_default_report`] does with the platform store. Mobile hosts
/// pass `dir: None` and [`FilePolicy::Forbidden`], so a secret never lands in a
/// plaintext file. A failed probe keeps the process in memory until
/// [`SwitchableStore::retry_keyring`] succeeds. A consumer that only reads
/// (the notification extension) can skip the probe and wrap the store directly:
/// `SwitchableStore::new(Box::new(store), SecretBackend::Keyring, None)`.
/// Blocking: call from `spawn_blocking`.
pub fn open_report_with(
    store: KeyringStore,
    dir: Option<PathBuf>,
    policy: FilePolicy,
) -> OpenedSecrets {
    let keyring = store
        .probe_store()
        .map(|()| Box::new(store) as Box<dyn SecretStore>);
    select(dir, keyring, policy)
}

// --- switchable ---------------------------------------------------------------------

struct Current {
    store: Box<dyn SecretStore>,
    backend: SecretBackend,
}

/// The store handed to every user (sessions, E2E managers): delegates to the
/// backend in use, which [`Self::apply_policy`] can swap at runtime without
/// anyone holding a stale store.
pub struct SwitchableStore {
    current: RwLock<Current>,
    /// Directory of the file store; `None`: no file backend possible.
    dir: Option<PathBuf>,
    /// Held by the one [`Self::retry_keyring`] that may run at a time.
    retrying: Mutex<()>,
    /// Keys deleted (and not set again) while in memory or on the file: the
    /// keyring may still hold them, from before that phase or from an
    /// unfinished retry, so [`Self::retry_keyring`] and
    /// [`Self::return_to_keyring`] delete them there before they switch.
    /// Changed together with the store, under the read lock of `current`;
    /// [`Self::apply_policy`] replaces the store without touching it.
    /// Stale entries are harmless: every reader ignores recorded keys that
    /// the store holds.
    deleted: Mutex<BTreeSet<String>>,
    /// Opened with [`SecretNotice::KeyringTokensUnreachable`].
    unreachable: bool,
}

impl std::fmt::Debug for SwitchableStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SwitchableStore")
            .field("backend", &self.backend())
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
}

/// What [`SwitchableStore::return_to_keyring`] moved out of the plaintext file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Returned {
    pub moved: usize,
    /// Entries that are in the keyring now but could not be deleted from the
    /// file.
    pub left: usize,
}

/// Result of [`SwitchableStore::apply_policy`].
#[derive(Debug)]
pub struct PolicySwitch {
    /// The backend in use afterwards.
    pub backend: SecretBackend,
    /// What failed: before the swap (nothing changed) or after it (e.g. the
    /// old file could not be deleted).
    pub error: Option<SecretError>,
}

impl SwitchableStore {
    /// `store` is `backend`; `dir` is where the file store lives (or would).
    pub fn new(store: Box<dyn SecretStore>, backend: SecretBackend, dir: Option<PathBuf>) -> Self {
        Self {
            current: RwLock::new(Current { store, backend }),
            dir,
            retrying: Mutex::new(()),
            deleted: Mutex::new(BTreeSet::new()),
            unreachable: false,
        }
    }

    /// The result of [`open_default_report`] or [`open_report_with`], with the
    /// file directory the selection was given.
    pub fn opened(o: OpenedSecrets) -> (Self, Vec<SecretNotice>) {
        let unreachable = o.notices.contains(&SecretNotice::KeyringTokensUnreachable);
        let store = Self {
            unreachable,
            ..Self::new(o.store, o.backend, o.dir)
        };
        (store, o.notices)
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Current> {
        self.current.read().unwrap_or_else(|p| p.into_inner())
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Current> {
        self.current.write().unwrap_or_else(|p| p.into_inner())
    }

    pub fn backend(&self) -> SecretBackend {
        self.read().backend
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    /// The id of this installation (`crate::installation`) and whether it was
    /// made just now; `None` when there can be none (blocking, one small file).
    pub fn installation(&self) -> Option<(String, bool)> {
        use crate::installation::{read, read_or_make};
        let dir = self.dir.as_deref()?;
        let id = read(dir).and_then(|id| match id {
            Some(id) => Ok((id, false)),
            None => read_or_make(dir).map(|id| (id, true)),
        });
        id.inspect_err(|e| tracing::warn!(error = %e, "no installation id"))
            .ok()
    }

    /// Applies a changed [`FilePolicy`] (blocking).
    /// - `Never` while on the file: every entry moves into memory, then
    ///   `secrets.json` and its `.broken-*` copies are deleted.
    /// - `Never` with the keyring: entries a startup migration left in the file
    ///   are moved into the keyring again (the file goes once empty).
    /// - `Allowed` while in memory by policy: the entries are written to the
    ///   file store (probed first), which then takes over. A keyring that became
    ///   usable meanwhile is only picked up at the next start
    ///   ([`Self::retry_keyring`] acts only while the store is still in memory)
    ///   or by [`Self::return_to_keyring`].
    ///
    /// A failure before the swap leaves everything as it was.
    pub fn apply_policy(&self, policy: FilePolicy) -> PolicySwitch {
        let backend = self.backend();
        match (policy, backend) {
            (FilePolicy::Never | FilePolicy::Forbidden, SecretBackend::File)
            | (FilePolicy::Allowed, SecretBackend::MemoryByPolicy) => {}
            (FilePolicy::Never | FilePolicy::Forbidden, SecretBackend::Keyring) => {
                // Readers only: secret access goes on while the keyring is slow.
                let cur = self.read();
                let error = self
                    .dir
                    .as_deref()
                    .and_then(|dir| migrate_leftovers(dir, cur.store.as_ref()).err());
                return PolicySwitch {
                    backend: cur.backend,
                    error,
                };
            }
            _ => {
                return PolicySwitch {
                    backend,
                    error: None,
                };
            }
        }
        let mut cur = self.write();
        let error = match (policy, cur.backend) {
            (FilePolicy::Never | FilePolicy::Forbidden, SecretBackend::File) => {
                let entries = match cur.store.list_entries() {
                    Ok(Some(e)) => e,
                    Ok(None) => BTreeMap::new(),
                    Err(e) => {
                        return PolicySwitch {
                            backend: cur.backend,
                            error: Some(e),
                        };
                    }
                };
                cur.store = Box::new(MemoryStore::from_entries(entries));
                cur.backend = if policy == FilePolicy::Forbidden {
                    SecretBackend::MemoryForced
                } else {
                    SecretBackend::MemoryByPolicy
                };
                self.dir
                    .as_deref()
                    .and_then(|d| remove_secret_files(d).err())
            }
            (FilePolicy::Allowed, SecretBackend::MemoryByPolicy) => {
                let Some(dir) = &self.dir else {
                    cur.backend = SecretBackend::Memory;
                    return PolicySwitch {
                        backend: cur.backend,
                        error: None,
                    };
                };
                let file = FileStore::new(dir);
                let r = cur.store.list_entries().and_then(|entries| {
                    file.probe()?;
                    file.merge(&entries.unwrap_or_default())
                });
                if let Err(e) = r {
                    return PolicySwitch {
                        backend: cur.backend,
                        error: Some(e),
                    };
                }
                if read_backend_record(dir).as_deref() != Some(SecretBackend::Keyring.as_str()) {
                    write_backend_record(dir, SecretBackend::File);
                }
                cur.store = Box::new(file);
                cur.backend = SecretBackend::File;
                None
            }
            _ => None,
        };
        PolicySwitch {
            backend: cur.backend,
            error,
        }
    }

    /// Switches from memory (any backend for which
    /// [`SecretBackend::is_memory`] holds, after a keyring that failed its
    /// startup probe) to `store` once it passes the probe, writing the entries
    /// kept in memory meanwhile into it. For mobile hosts, whose keychain or
    /// keystore may be unreadable at a background launch: call it when the app
    /// comes to the foreground or protected data becomes available.
    /// `Ok(false)`: the store was not in memory (keyring or file) when the call
    /// started, or the backend left memory during the call (then copies of this
    /// call may remain in `store`).
    /// A failure (memory entries that kept changing for [`RETRY_ROUNDS`]
    /// rounds, or an error of `store`) leaves the memory store in use. A call
    /// that finds another one running fails and changes nothing itself; the
    /// running call may still switch.
    ///
    /// The `retrying` mutex is held for the whole call, which is harmless
    /// because it is only ever try-locked; no lock that another operation waits
    /// on is held across a call into `store` (on mobile it calls into the host,
    /// which may call back into this store). Each round brings `store` from
    /// what earlier rounds of this call wrote to the memory entries: it deletes
    /// what memory no longer holds and every key deleted while in memory (the
    /// keyring may still hold it from before the memory phase or from an
    /// earlier unfinished call), and writes what differs. Then it takes the
    /// write lock and switches only if the memory holds exactly what `store`
    /// got and every key deleted meanwhile is gone from `store`; otherwise it
    /// releases the lock and runs another round. So an entry set or deleted
    /// while this process stays in memory is neither lost nor brought back,
    /// also across failed calls; the contents comparison also covers a memory
    /// store replaced meanwhile. The record of deleted keys lives in this
    /// process only: a keyring entry deleted in memory comes back when the
    /// process ends before a retry succeeds. On failure other than
    /// [`SecretError::Timeout`], the copied or deleted keys memory does not
    /// hold are deleted from `store` at once (best effort, see
    /// [`Self::forget_copied`]).
    pub fn retry_keyring(&self, store: KeyringStore) -> Result<bool> {
        self.move_from(store, SecretBackend::is_memory)
            .map(|moved| moved.is_some())
    }

    /// The desktop's way back to a keyring that could not be used at the
    /// start: as [`Self::retry_keyring`], also from the plaintext file, whose
    /// entries are read back from the keyring before they leave the file. A
    /// store on the keyring already goes on over `store`, a new connection.
    pub fn return_to_keyring(&self, store: KeyringStore) -> Result<Returned> {
        if self.backend() == SecretBackend::Keyring {
            store.probe_store()?;
            self.switch_to_keyring(&mut self.write(), store);
            return Ok(Returned::default());
        }
        // `None`: another call switched meanwhile.
        self.move_from(store, |backend| backend != SecretBackend::Keyring)
            .map(Option::unwrap_or_default)
    }

    /// [`Self::retry_keyring`] while the backend is one that `leaves` takes.
    fn move_from(
        &self,
        store: KeyringStore,
        leaves: fn(SecretBackend) -> bool,
    ) -> Result<Option<Returned>> {
        if !leaves(self.backend()) {
            return Ok(None);
        }
        // Serialises retries: an older round of a second call could otherwise
        // overwrite a newer value in the keyring after the first call switched.
        let _retrying = match self.retrying.try_lock() {
            Ok(g) => g,
            Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                return Err(SecretError::Keyring(
                    "a keyring retry is already running".into(),
                ));
            }
        };
        store.probe_store()?;
        let mut copy = KeyringCopy::default();
        for _ in 0..RETRY_ROUNDS {
            let Some((entries, deleted)) = self.kept_entries(leaves)? else {
                return Ok(None);
            };
            if let Err(e) = copy.apply(&store, &entries, &deleted) {
                // A hung keyring would make every delete wait the full timeout.
                if !matches!(e, SecretError::Timeout) {
                    self.forget_copied(&store, &copy.written, leaves);
                }
                return Err(e);
            }
            let from_file = self.backend() == SecretBackend::File;
            if from_file {
                // The plaintext copy goes only for one that can be read.
                for (k, v) in &entries {
                    if store.get(k)?.as_deref() != Some(v.as_str()) {
                        return Err(SecretError::Keyring("an entry did not round-trip".into()));
                    }
                }
            }
            let mut cur = self.write();
            if !leaves(cur.backend) {
                return Ok(None);
            }
            // The policy moved it to the file meanwhile: read back first.
            if cur.backend == SecretBackend::File && !from_file {
                continue;
            }
            if !copy.matches(
                &cur.store.list_entries()?.unwrap_or_default(),
                &self.deleted_keys(),
            ) {
                continue;
            }
            let mut returned = Returned::default();
            if from_file && cur.backend == SecretBackend::File {
                returned.moved = entries.len();
                returned.left = self.empty_file(entries.keys());
            }
            self.switch_to_keyring(&mut cur, store);
            self.deleted_keys().clear();
            tracing::info!("the keyring became usable; the secrets kept meanwhile moved into it");
            return Ok(Some(returned));
        }
        self.forget_copied(&store, &copy.written, leaves);
        Err(SecretError::Keyring(
            "the entries kept changing while they were copied into the keyring".into(),
        ))
    }

    fn deleted_keys(&self) -> std::sync::MutexGuard<'_, BTreeSet<String>> {
        self.deleted.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Deletes `keys` from the plaintext file, and the file once it is empty;
    /// returns how many stay.
    fn empty_file<'a>(&self, keys: impl Iterator<Item = &'a String>) -> usize {
        let Some(dir) = &self.dir else {
            return 0;
        };
        let file = FileStore::new(dir);
        let left = keys.filter(|k| file.delete(k).is_err()).count();
        if let Err(e) = file.remove_if_empty() {
            tracing::warn!(error = %e, "cannot delete the emptied secret file");
        }
        left
    }

    /// The entries of the store and the keys deleted since the keyring was
    /// lost, `None` when `leaves` does not take the backend.
    fn kept_entries(&self, leaves: fn(SecretBackend) -> bool) -> Result<Option<KeptEntries>> {
        let cur = self.read();
        if !leaves(cur.backend) {
            return Ok(None);
        }
        let deleted = self.deleted_keys();
        let entries = cur.store.list_entries()?.unwrap_or_default();
        Ok(Some((entries, deleted.clone())))
    }

    /// After a failed [`Self::retry_keyring`]: deletes from `store` the keys
    /// memory does not hold that it got from `written` or that were deleted
    /// while in memory, so the keyring does not keep them should the process
    /// end before a retry succeeds. Stops at the first delete that fails, so a
    /// stuck keyring costs one timeout, not one per key; the error is only
    /// logged. Correctness does not depend on it: every key it targets is in
    /// the `deleted` record or is rewritten by the next successful retry.
    fn forget_copied(
        &self,
        store: &KeyringStore,
        written: &BTreeMap<String, String>,
        leaves: fn(SecretBackend) -> bool,
    ) {
        let Ok(Some((entries, deleted))) = self.kept_entries(leaves) else {
            return;
        };
        let gone: BTreeSet<&String> = written
            .keys()
            .chain(&deleted)
            .filter(|k| !entries.contains_key(*k))
            .collect();
        if let Some(e) = gone.into_iter().find_map(|k| store.delete(k).err()) {
            tracing::warn!(
                error = %e,
                "cannot delete entries from the keyring after a failed retry"
            );
        }
    }

    fn switch_to_keyring(&self, cur: &mut Current, store: KeyringStore) {
        cur.store = match &self.dir {
            Some(dir) => {
                write_backend_record(dir, SecretBackend::Keyring);
                Box::new(KeyringWithLegacyFile {
                    keyring: Box::new(store),
                    file: FileStore::new(dir),
                })
            }
            None => Box::new(store),
        };
        cur.backend = SecretBackend::Keyring;
    }
}

/// The entries kept without the keyring and the keys deleted meanwhile.
type KeptEntries = (BTreeMap<String, String>, BTreeSet<String>);

/// Rounds of [`SwitchableStore::retry_keyring`] before it gives up on memory
/// entries that keep changing.
const RETRY_ROUNDS: usize = 4;

/// What one [`SwitchableStore::retry_keyring`] call did to the keyring.
#[derive(Default)]
struct KeyringCopy {
    /// Entries written. A failed write or delete ends the call, so this is not
    /// corrected after a failure.
    written: BTreeMap<String, String>,
    /// Keys deleted, as far as no later write of the key was attempted.
    cleared: BTreeSet<String>,
}

impl KeyringCopy {
    /// Brings `store` from what earlier rounds did to `entries`, and deletes
    /// the `deleted` keys not yet cleared; the record follows every call that
    /// succeeded.
    fn apply(
        &mut self,
        store: &dyn SecretStore,
        entries: &BTreeMap<String, String>,
        deleted: &BTreeSet<String>,
    ) -> Result<()> {
        let gone: BTreeSet<String> = self
            .written
            .keys()
            .chain(deleted.iter().filter(|k| !self.cleared.contains(*k)))
            .filter(|k| !entries.contains_key(*k))
            .cloned()
            .collect();
        for k in gone {
            store.delete(&k)?;
            self.written.remove(&k);
            self.cleared.insert(k);
        }
        for (k, v) in entries {
            if self.written.get(k) != Some(v) {
                // A failed write may still have stored something.
                self.cleared.remove(k);
                store.set(k, v)?;
                self.written.insert(k.clone(), v.clone());
            }
        }
        Ok(())
    }

    /// Whether the keyring now holds exactly `entries` as far as this process
    /// knows: every entry written and every `deleted` key it lacks cleared.
    fn matches(&self, entries: &BTreeMap<String, String>, deleted: &BTreeSet<String>) -> bool {
        *entries == self.written
            && deleted
                .iter()
                .all(|k| entries.contains_key(k) || self.cleared.contains(k))
    }
}

/// [`FilePolicy::Never`] with the keyring: moves the entries still in
/// `dir/secrets.json` through `store` (a [`KeyringWithLegacyFile`], whose
/// writes drop the file copy only once the keyring took the value), then
/// deletes the `.broken-*` copies. The first failure is returned.
fn migrate_leftovers(dir: &Path, store: &dyn SecretStore) -> Result<()> {
    if fs::symlink_metadata(dir.join(SECRETS_FILE)).is_err() {
        let _ = remove_files(leftover_files(dir));
        return Ok(());
    }
    // A corrupted file is moved aside by the read (and deleted below).
    let entries = FileStore::new(dir).entries();
    let _ = remove_files(leftover_files(dir));
    let entries = entries?;
    let mut first = None;
    for (k, v) in &entries {
        if let Err(e) = store.set(k, v) {
            first.get_or_insert(e);
        }
    }
    if first.is_none() {
        tracing::info!(
            moved = entries.len(),
            "moved leftover file secrets into the keyring"
        );
    }
    first.map_or(Ok(()), Err)
}

impl SecretStore for SwitchableStore {
    fn get(&self, key: &str) -> Result<Option<String>> {
        self.read().store.get(key)
    }
    fn set(&self, key: &str, value: &str) -> Result<()> {
        let cur = self.read();
        if cur.backend == SecretBackend::Keyring {
            return cur.store.set(key, value);
        }
        // Held across the write to memory or the file (no host call) so that the two change
        // together for [`Self::retry_keyring`].
        let mut deleted = self.deleted_keys();
        cur.store.set(key, value)?;
        deleted.remove(key);
        Ok(())
    }
    fn delete(&self, key: &str) -> Result<()> {
        let cur = self.read();
        if cur.backend == SecretBackend::Keyring {
            return cur.store.delete(key);
        }
        let mut deleted = self.deleted_keys();
        cur.store.delete(key)?;
        deleted.insert(key.to_owned());
        Ok(())
    }
    fn list_entries(&self) -> Result<Option<BTreeMap<String, String>>> {
        self.read().store.list_entries()
    }
    fn misses_keyring(&self) -> bool {
        self.unreachable && self.backend() != SecretBackend::Keyring
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn exercise(store: &dyn SecretStore) {
        let k = secret_key(&ServerId("srv".into()), "uid");
        assert_eq!(k, "rustket:srv:uid");
        assert_eq!(store.get(&k).unwrap(), None);
        store.set(&k, "token-1").unwrap();
        assert_eq!(store.get(&k).unwrap().as_deref(), Some("token-1"));
        store.set(&k, "token-2").unwrap();
        assert_eq!(store.get(&k).unwrap().as_deref(), Some("token-2"));
        store.delete(&k).unwrap();
        assert_eq!(store.get(&k).unwrap(), None);
        store.delete(&k).unwrap();
    }

    #[test]
    fn memory_store() {
        let m = MemoryStore::new();
        exercise(&m);
        m.set("k", "secret-token").unwrap();
        assert!(!format!("{m:?}").contains("secret-token"));
    }

    #[test]
    fn file_store() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("nested");
        let store = FileStore::new(&sub);
        exercise(&store);
        store.set("a", "b").unwrap();
        // Persisted and readable by a new instance.
        assert_eq!(FileStore::new(&sub).get("a").unwrap().as_deref(), Some("b"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(store.path()).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn corrupted_file_is_moved_aside_and_store_recovers() {
        for content in ["{nope", "", "\0\0\0\0", "[]", "{\"a\": 1}"] {
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join(SECRETS_FILE), content).unwrap();
            let store = FileStore::new(dir.path());
            assert!(store.probe().is_ok(), "{content:?}");
            let moved = store.take_recovery().unwrap();
            assert!(moved.to_string_lossy().contains("secrets.json.broken-"));
            assert!(moved.exists());
            store.set("k", "v").unwrap();
            assert_eq!(
                FileStore::new(dir.path()).get("k").unwrap().as_deref(),
                Some("v")
            );
        }
    }

    #[test]
    fn corrupted_file_does_not_degrade_to_memory() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(SECRETS_FILE),
            "{\"rustket:srv:uid\": \"tok\"",
        )
        .unwrap();
        let o = select(
            Some(dir.path().to_owned()),
            Err(SecretError::Keyring("no bus".into())),
            FilePolicy::Allowed,
        );
        assert_eq!(o.backend, SecretBackend::File);
        assert!(
            o.notices
                .iter()
                .any(|n| matches!(n, SecretNotice::FileRecovered { .. }))
        );
        o.store.set("k", "v").unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_secret_file_is_written_through() {
        let dir = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let target = other.path().join("tokens.json");
        fs::write(&target, "{}").unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join(SECRETS_FILE)).unwrap();
        let store = FileStore::new(dir.path());
        store.set("a", "b").unwrap();
        assert!(
            fs::symlink_metadata(store.path())
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(fs::read_to_string(&target).unwrap().contains("\"a\""));
    }

    /// A stand-in keyring shared between "starts".
    fn keyring(m: &Arc<MemoryStore>) -> Result<Box<dyn SecretStore>> {
        Ok(Box::new(m.clone()))
    }

    #[test]
    fn file_tokens_move_into_a_working_keyring() {
        let dir = tempfile::tempdir().unwrap();
        let kr = Arc::new(MemoryStore::new());
        // Start 1: no keyring → file.
        let o = select(
            Some(dir.path().to_owned()),
            Err(SecretError::Timeout),
            FilePolicy::Allowed,
        );
        assert_eq!(o.backend, SecretBackend::File);
        o.store.set("rustket:a:u", "T-file").unwrap();
        assert_eq!(read_backend_record(dir.path()).as_deref(), Some("file"));
        // Start 2: the keyring works → the token moves, the plaintext file goes.
        let o = select(
            Some(dir.path().to_owned()),
            keyring(&kr),
            FilePolicy::Allowed,
        );
        assert_eq!(o.backend, SecretBackend::Keyring);
        assert_eq!(o.notices, [SecretNotice::MigratedToKeyring { count: 1 }]);
        assert_eq!(kr.get("rustket:a:u").unwrap().as_deref(), Some("T-file"));
        assert!(!dir.path().join(SECRETS_FILE).exists());
        assert_eq!(
            o.store.get("rustket:a:u").unwrap().as_deref(),
            Some("T-file")
        );
        assert_eq!(read_backend_record(dir.path()).as_deref(), Some("keyring"));
        // Start 3: keyring gone again → the user is told its tokens are unreachable.
        let o = select(
            Some(dir.path().to_owned()),
            Err(SecretError::Timeout),
            FilePolicy::Allowed,
        );
        assert_eq!(o.backend, SecretBackend::File);
        assert!(o.notices.contains(&SecretNotice::KeyringTokensUnreachable));
    }

    #[test]
    fn legacy_file_is_read_and_cleaned_through_the_keyring_store() {
        let dir = tempfile::tempdir().unwrap();
        FileStore::new(dir.path()).set("k", "old").unwrap();
        let store = KeyringWithLegacyFile {
            keyring: Box::new(MemoryStore::new()),
            file: FileStore::new(dir.path()),
        };
        assert_eq!(store.get("k").unwrap().as_deref(), Some("old"));
        store.set("k", "new").unwrap();
        assert!(!dir.path().join(SECRETS_FILE).exists(), "no plaintext left");
        assert_eq!(store.get("k").unwrap().as_deref(), Some("new"));
        FileStore::new(dir.path()).set("k2", "x").unwrap();
        store.delete("k2").unwrap();
        assert_eq!(store.get("k2").unwrap(), None);
    }

    fn no_keyring() -> Result<Box<dyn SecretStore>> {
        Err(SecretError::Keyring("no bus".into()))
    }

    fn files_in(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    /// The keychain error of an unsigned sandboxed build (-34018,
    /// `errSecMissingEntitlement`), as the keyring crate reports it.
    fn missing_entitlement() -> Result<Box<dyn SecretStore>> {
        Err(SecretError::Keyring(
            "Platform secure storage failure: A required entitlement isn't present. (-34018)"
                .into(),
        ))
    }

    #[test]
    fn forbidden_file_goes_to_memory_and_warns() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("data");
        let o = select(
            Some(sub.clone()),
            missing_entitlement(),
            FilePolicy::Forbidden,
        );
        assert_eq!(o.backend, SecretBackend::MemoryForced);
        assert!(o.backend.is_memory());
        assert!(
            matches!(o.notices.as_slice(), [SecretNotice::KeyringUnavailable(why)] if why.contains("-34018")),
            "{:?}",
            o.notices
        );
        o.store.set("rustket:a:u", "T").unwrap();
        assert_eq!(o.store.get("rustket:a:u").unwrap().as_deref(), Some("T"));
        assert!(!sub.exists(), "nothing written");
        // The same failure in the default policy still falls back to the file.
        let o = select(
            Some(sub.clone()),
            missing_entitlement(),
            FilePolicy::Allowed,
        );
        assert_eq!(o.backend, SecretBackend::File);
        // A left-over file is read into memory and deleted.
        FileStore::new(&sub).set("rustket:a:u", "T-file").unwrap();
        let o = select(
            Some(sub.clone()),
            missing_entitlement(),
            FilePolicy::Forbidden,
        );
        assert_eq!(o.backend, SecretBackend::MemoryForced);
        assert!(o.notices.contains(&SecretNotice::FileRemoved { count: 1 }));
        assert_eq!(
            o.store.get("rustket:a:u").unwrap().as_deref(),
            Some("T-file")
        );
        assert!(!sub.join(SECRETS_FILE).exists());
    }

    #[test]
    fn forbidden_policy_with_a_working_keyring() {
        let dir = tempfile::tempdir().unwrap();
        let kr = Arc::new(MemoryStore::new());
        let o = select(
            Some(dir.path().to_owned()),
            keyring(&kr),
            FilePolicy::Forbidden,
        );
        assert_eq!(o.backend, SecretBackend::Keyring);
        assert!(o.notices.is_empty(), "{:?}", o.notices);
        let sw = SwitchableStore::new(o.store, o.backend, Some(dir.path().to_owned()));
        assert_eq!(
            sw.apply_policy(FilePolicy::Forbidden).backend,
            SecretBackend::Keyring
        );
    }

    #[test]
    fn memory_only_policy_creates_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("data");
        let o = select(Some(sub.clone()), no_keyring(), FilePolicy::Never);
        assert_eq!(o.backend, SecretBackend::MemoryByPolicy);
        assert!(o.notices.is_empty(), "{:?}", o.notices);
        o.store.set("rustket:a:u", "T").unwrap();
        assert_eq!(o.store.get("rustket:a:u").unwrap().as_deref(), Some("T"));
        assert!(!sub.exists(), "nothing written");
        // An existing empty directory stays empty too.
        let o = select(Some(dir.path().to_owned()), no_keyring(), FilePolicy::Never);
        o.store.set("k", "v").unwrap();
        assert!(files_in(dir.path()).is_empty());
        // Without a directory the reason is different.
        let o = select(None, no_keyring(), FilePolicy::Allowed);
        assert_eq!(o.backend, SecretBackend::Memory);
        let o = select(None, no_keyring(), FilePolicy::Never);
        assert_eq!(o.backend, SecretBackend::MemoryByPolicy);
    }

    #[test]
    fn memory_only_policy_loads_and_deletes_a_legacy_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = FileStore::new(dir.path());
        file.set("rustket:a:u", "T-file").unwrap();
        file.set("rustket-e2e:a:u:private_key", "JWK").unwrap();
        fs::write(dir.path().join("secrets.json.broken-1"), "{old").unwrap();
        fs::write(dir.path().join("secrets.json.broken-2"), "{old").unwrap();
        fs::write(dir.path().join("config.toml"), "").unwrap();
        let o = select(Some(dir.path().to_owned()), no_keyring(), FilePolicy::Never);
        assert_eq!(o.backend, SecretBackend::MemoryByPolicy);
        assert_eq!(o.notices, [SecretNotice::FileRemoved { count: 2 }]);
        // Still signed in for this session.
        assert_eq!(
            o.store.get("rustket:a:u").unwrap().as_deref(),
            Some("T-file")
        );
        assert_eq!(
            o.store
                .get("rustket-e2e:a:u:private_key")
                .unwrap()
                .as_deref(),
            Some("JWK")
        );
        assert_eq!(files_in(dir.path()), ["config.toml"]);
        o.store.set("rustket:b:u", "T2").unwrap();
        assert!(!dir.path().join(SECRETS_FILE).exists());
    }

    #[test]
    fn memory_only_policy_deletes_a_corrupted_legacy_file() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(SECRETS_FILE), "{nope").unwrap();
        let o = select(Some(dir.path().to_owned()), no_keyring(), FilePolicy::Never);
        assert_eq!(o.backend, SecretBackend::MemoryByPolicy);
        // Nothing kept: no "0 entries kept in memory" notice.
        assert!(o.notices.is_empty(), "{:?}", o.notices);
        assert!(files_in(dir.path()).is_empty());
    }

    #[test]
    fn memory_only_policy_reports_an_unreadable_file() {
        let dir = tempfile::tempdir().unwrap();
        // A directory in place of the file: it cannot be read.
        fs::create_dir(dir.path().join(SECRETS_FILE)).unwrap();
        let o = select(Some(dir.path().to_owned()), no_keyring(), FilePolicy::Never);
        assert_eq!(o.backend, SecretBackend::MemoryByPolicy);
        assert_eq!(
            o.notices,
            [SecretNotice::FileNotRemoved {
                path: dir.path().join(SECRETS_FILE)
            }]
        );
        assert!(dir.path().join(SECRETS_FILE).exists());
    }

    #[cfg(unix)]
    #[test]
    fn removing_secret_files_follows_a_symlink_and_drops_temp_files() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let dotfiles = dir.path().join("dotfiles");
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(&dotfiles).unwrap();
        let target = dotfiles.join("secrets.json");
        std::os::unix::fs::symlink(&target, data.join(SECRETS_FILE)).unwrap();
        // Written through the link.
        FileStore::new(&data).set("rustket:a:u", "T").unwrap();
        assert!(target.exists());
        fs::write(data.join(".secrets.json.tmp-abc"), "{}").unwrap();
        fs::write(dotfiles.join(".secrets.json.tmp-def"), "{}").unwrap();
        fs::write(dotfiles.join("other"), "").unwrap();
        let o = select(Some(data.clone()), no_keyring(), FilePolicy::Never);
        assert_eq!(o.notices, [SecretNotice::FileRemoved { count: 1 }]);
        assert_eq!(o.store.get("rustket:a:u").unwrap().as_deref(), Some("T"));
        assert!(files_in(&data).is_empty());
        assert_eq!(files_in(&dotfiles), ["other"]);
    }

    #[test]
    fn memory_only_policy_keeps_the_keyring_migration() {
        let dir = tempfile::tempdir().unwrap();
        FileStore::new(dir.path()).set("rustket:a:u", "T").unwrap();
        fs::write(dir.path().join("secrets.json.broken-1"), "{old").unwrap();
        let kr = Arc::new(MemoryStore::new());
        let o = select(Some(dir.path().to_owned()), keyring(&kr), FilePolicy::Never);
        assert_eq!(o.backend, SecretBackend::Keyring);
        assert_eq!(o.notices, [SecretNotice::MigratedToKeyring { count: 1 }]);
        assert_eq!(kr.get("rustket:a:u").unwrap().as_deref(), Some("T"));
        assert_eq!(files_in(dir.path()), ["secret-backend"]);
    }

    #[test]
    fn switchable_store_moves_between_file_and_memory() {
        let dir = tempfile::tempdir().unwrap();
        let o = select(
            Some(dir.path().to_owned()),
            no_keyring(),
            FilePolicy::Allowed,
        );
        assert_eq!(o.backend, SecretBackend::File);
        let sw = Arc::new(SwitchableStore::new(
            o.store,
            o.backend,
            Some(dir.path().to_owned()),
        ));
        // E2E managers get the same instance.
        let e2e: Arc<dyn SecretStore> = sw.clone();
        e2e.set("rustket-e2e:a:u:pending_passphrase", "pass")
            .unwrap();
        sw.set("rustket:a:u", "T").unwrap();
        fs::write(dir.path().join("secrets.json.broken-9"), "{x").unwrap();
        // On: everything moves to memory, the files go.
        let r = sw.apply_policy(FilePolicy::Never);
        assert!(r.error.is_none());
        assert_eq!(r.backend, SecretBackend::MemoryByPolicy);
        assert_eq!(sw.backend(), SecretBackend::MemoryByPolicy);
        assert_eq!(files_in(dir.path()), ["secret-backend"]);
        assert_eq!(
            e2e.get("rustket-e2e:a:u:pending_passphrase")
                .unwrap()
                .as_deref(),
            Some("pass")
        );
        e2e.set("rustket-e2e:a:u:private_key", "JWK").unwrap();
        assert!(!dir.path().join(SECRETS_FILE).exists());
        // Off: persisted to the file.
        let r = sw.apply_policy(FilePolicy::Allowed);
        assert!(r.error.is_none());
        assert_eq!(r.backend, SecretBackend::File);
        let on_disk = FileStore::new(dir.path()).entries().unwrap();
        assert_eq!(on_disk.len(), 3);
        assert_eq!(on_disk["rustket-e2e:a:u:private_key"], "JWK");
        // On again: nothing lost.
        sw.apply_policy(FilePolicy::Never);
        assert_eq!(sw.list_entries().unwrap().unwrap(), on_disk);
        assert_eq!(e2e.get("rustket:a:u").unwrap().as_deref(), Some("T"));
        assert!(!dir.path().join(SECRETS_FILE).exists());
    }

    #[test]
    fn switchable_store_through_e2e_secrets() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let sw = Arc::new(SwitchableStore::new(
            Box::new(FileStore::new(dir.path())),
            SecretBackend::File,
            Some(dir.path().to_owned()),
        ));
        let secrets = crate::e2e::E2eSecrets::new(sw.clone(), &ServerId("srv".into()), "uid");
        rt.block_on(secrets.set_private_key("JWK")).unwrap();
        assert!(dir.path().join(SECRETS_FILE).exists());
        sw.apply_policy(FilePolicy::Never);
        assert!(!dir.path().join(SECRETS_FILE).exists());
        let key = rt.block_on(secrets.private_key()).unwrap();
        assert_eq!(key.as_deref().map(String::as_str), Some("JWK"));
    }

    #[test]
    fn switchable_store_keeps_memory_when_the_file_fails() {
        let dir = tempfile::tempdir().unwrap();
        // A regular file where the directory should be: the file store fails.
        let blocked = dir.path().join("blocked");
        fs::write(&blocked, "").unwrap();
        let sw = SwitchableStore::new(
            Box::new(MemoryStore::new()),
            SecretBackend::MemoryByPolicy,
            Some(blocked.join("sub")),
        );
        sw.set("k", "v").unwrap();
        let r = sw.apply_policy(FilePolicy::Allowed);
        assert!(r.error.is_some());
        assert_eq!(r.backend, SecretBackend::MemoryByPolicy);
        assert_eq!(sw.get("k").unwrap().as_deref(), Some("v"));
        // A keyring backend keeps its backend.
        let sw = SwitchableStore::new(
            Box::new(MemoryStore::new()),
            SecretBackend::Keyring,
            Some(dir.path().to_owned()),
        );
        assert_eq!(
            sw.apply_policy(FilePolicy::Never).backend,
            SecretBackend::Keyring
        );
        assert_eq!(
            sw.apply_policy(FilePolicy::Allowed).backend,
            SecretBackend::Keyring
        );
    }

    /// A keyring that refuses every write.
    struct BrokenKeyring;

    impl SecretStore for BrokenKeyring {
        fn get(&self, _: &str) -> Result<Option<String>> {
            Ok(None)
        }
        fn set(&self, _: &str, _: &str) -> Result<()> {
            Err(SecretError::Keyring("locked".into()))
        }
        fn delete(&self, _: &str) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn memory_only_policy_retries_leftovers_into_the_keyring() {
        let dir = tempfile::tempdir().unwrap();
        FileStore::new(dir.path()).set("rustket:a:u", "T").unwrap();
        // The keyring refuses the startup migration: the entry stays in the file.
        let o = select(
            Some(dir.path().to_owned()),
            Ok(Box::new(BrokenKeyring)),
            FilePolicy::Allowed,
        );
        assert_eq!(o.notices, [SecretNotice::PlaintextTokensLeft { count: 1 }]);
        let sw = SwitchableStore::new(o.store, o.backend, Some(dir.path().to_owned()));
        let r = sw.apply_policy(FilePolicy::Never);
        assert_eq!(r.backend, SecretBackend::Keyring);
        assert!(r.error.is_some(), "still refused: reported");
        assert!(dir.path().join(SECRETS_FILE).exists());
        // Later the keyring works: turning the switch on moves the entry.
        let kr = Arc::new(MemoryStore::new());
        let store = KeyringWithLegacyFile {
            keyring: Box::new(kr.clone()),
            file: FileStore::new(dir.path()),
        };
        fs::write(dir.path().join("secrets.json.broken-1"), "{x").unwrap();
        let sw = SwitchableStore::new(
            Box::new(store),
            SecretBackend::Keyring,
            Some(dir.path().to_owned()),
        );
        let r = sw.apply_policy(FilePolicy::Never);
        assert!(r.error.is_none(), "{:?}", r.error);
        assert_eq!(kr.get("rustket:a:u").unwrap().as_deref(), Some("T"));
        assert_eq!(files_in(dir.path()), ["secret-backend"]);
    }

    #[test]
    fn worker_calls_time_out() {
        let r: Result<()> = on_worker(Duration::from_millis(50), || {
            std::thread::sleep(Duration::from_millis(500));
            Ok(())
        });
        assert!(matches!(r, Err(SecretError::Timeout)));
        // Later calls wait behind the stuck one and time out too, without hanging.
        let r: Result<u8> = on_worker(Duration::from_millis(10), || Ok(1));
        assert!(matches!(r, Err(SecretError::Timeout)));
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(on_worker(Duration::from_secs(5), || Ok(7)).unwrap(), 7);
    }

    use host::tests::MemorySecrets;

    fn host_keyring(secrets: &Arc<MemorySecrets>) -> KeyringStore {
        KeyringStore::with_store(
            HostStore::credential_store(secrets.clone() as Arc<dyn HostSecrets>),
            HashMap::new(),
        )
    }

    #[test]
    fn keyring_store_over_a_host_store() {
        let secrets = Arc::new(MemorySecrets::default());
        let store = host_keyring(&secrets);
        exercise(&store);
        store.set("rustket:a:u", "T").unwrap();
        assert_eq!(store.get("rustket:a:u").unwrap().as_deref(), Some("T"));
        assert_eq!(
            secrets
                .map
                .lock()
                .unwrap()
                .get(&(SERVICE.to_owned(), "rustket:a:u".to_owned())),
            Some(&b"T".to_vec())
        );
        store.delete("rustket:a:u").unwrap();
        store.delete("rustket:a:u").unwrap();
        assert_eq!(store.get("rustket:a:u").unwrap(), None);
        store.probe_store().unwrap();
        assert!(secrets.map.lock().unwrap().is_empty(), "probe left nothing");
    }

    #[test]
    fn unavailable_host_store() {
        let secrets = Arc::new(MemorySecrets::failing(HostSecretError::Unavailable(
            "locked".into(),
        )));
        let store = host_keyring(&secrets);
        assert!(matches!(
            store.get("k"),
            Err(SecretError::NoStorageAccess(_))
        ));
        assert!(matches!(
            store.set("k", "v"),
            Err(SecretError::NoStorageAccess(_))
        ));
        assert!(store.probe_store().is_err());
    }

    /// Records the modifiers each `build` was given; entries come from a host store.
    struct RecordingStore {
        inner: Arc<keyring_core::CredentialStore>,
        seen: Mutex<Vec<Option<BTreeMap<String, String>>>>,
    }

    impl keyring_core::api::CredentialStoreApi for RecordingStore {
        fn vendor(&self) -> String {
            "recording".into()
        }
        fn id(&self) -> String {
            "recording".into()
        }
        fn build(
            &self,
            service: &str,
            user: &str,
            modifiers: Option<&HashMap<&str, &str>>,
        ) -> keyring_core::Result<keyring_core::Entry> {
            self.seen.lock().unwrap().push(modifiers.map(|m| {
                m.iter()
                    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                    .collect()
            }));
            self.inner.build(service, user, None)
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    #[test]
    fn modifiers_reach_build() {
        let recording = Arc::new(RecordingStore {
            inner: HostStore::credential_store(Arc::new(MemorySecrets::default())),
            seen: Mutex::new(Vec::new()),
        });
        let mods = HashMap::from([("access-policy".to_owned(), "p".to_owned())]);
        let store = KeyringStore::with_store(recording.clone(), mods);
        store.set("k", "v").unwrap();
        let empty = KeyringStore::with_store(recording.clone(), HashMap::new());
        assert_eq!(empty.get("k").unwrap().as_deref(), Some("v"));
        let seen = recording.seen.lock().unwrap();
        let expected = BTreeMap::from([("access-policy".to_owned(), "p".to_owned())]);
        assert_eq!(*seen, [Some(expected), None]);
    }

    #[test]
    fn open_report_with_a_supplied_store() {
        let secrets = Arc::new(MemorySecrets::default());
        let o = open_report_with(host_keyring(&secrets), None, FilePolicy::Forbidden);
        assert_eq!(o.backend, SecretBackend::Keyring);
        assert!(o.notices.is_empty(), "{:?}", o.notices);
        assert_eq!(o.dir, None);
        o.store.set("rustket:a:u", "T").unwrap();
        assert_eq!(secrets.map.lock().unwrap().len(), 1);
        // A failing store: memory, reported, nothing written.
        let broken = Arc::new(MemorySecrets::failing(HostSecretError::Failure(
            "no keystore".into(),
        )));
        let o = open_report_with(host_keyring(&broken), None, FilePolicy::Forbidden);
        assert_eq!(o.backend, SecretBackend::MemoryForced);
        assert!(
            matches!(o.notices.as_slice(), [SecretNotice::KeyringUnavailable(_)]),
            "{:?}",
            o.notices
        );
        assert_eq!(o.dir, None);
        // The directory given reaches the switchable store.
        let dir = tempfile::tempdir().unwrap();
        let o = open_report_with(
            host_keyring(&secrets),
            Some(dir.path().to_owned()),
            FilePolicy::Forbidden,
        );
        assert_eq!(o.dir.as_deref(), Some(dir.path()));
        let (sw, notices) = SwitchableStore::opened(o);
        assert!(notices.is_empty(), "{notices:?}");
        assert_eq!(sw.dir(), Some(dir.path()));
        assert_eq!(sw.backend(), SecretBackend::Keyring);
    }

    /// The directory `select` was given reaches the switchable store in the
    /// branches the desktop relies on for `apply_policy`.
    #[test]
    fn opened_store_keeps_the_directory_of_select() {
        let k = "rustket:a:u";
        // Keyring unavailable, file allowed: memory only must delete the file.
        let dir = tempfile::tempdir().unwrap();
        let o = select(
            Some(dir.path().to_owned()),
            no_keyring(),
            FilePolicy::Allowed,
        );
        assert_eq!(o.backend, SecretBackend::File);
        assert_eq!(o.dir.as_deref(), Some(dir.path()));
        let (sw, _) = SwitchableStore::opened(o);
        sw.set(k, "T").unwrap();
        assert!(dir.path().join(SECRETS_FILE).exists());
        let r = sw.apply_policy(FilePolicy::Never);
        assert!(r.error.is_none(), "{:?}", r.error);
        assert_eq!(r.backend, SecretBackend::MemoryByPolicy);
        assert!(!dir.path().join(SECRETS_FILE).exists());
        assert_eq!(sw.get(k).unwrap().as_deref(), Some("T"));
        // Keyring unavailable, memory only: allowing the file creates it.
        let dir = tempfile::tempdir().unwrap();
        let o = select(Some(dir.path().to_owned()), no_keyring(), FilePolicy::Never);
        assert_eq!(o.backend, SecretBackend::MemoryByPolicy);
        assert_eq!(o.dir.as_deref(), Some(dir.path()));
        let (sw, _) = SwitchableStore::opened(o);
        sw.set(k, "T").unwrap();
        let r = sw.apply_policy(FilePolicy::Allowed);
        assert!(r.error.is_none(), "{:?}", r.error);
        assert_eq!(sw.backend(), SecretBackend::File);
        assert!(dir.path().join(SECRETS_FILE).exists());
        assert_eq!(
            FileStore::new(dir.path()).get(k).unwrap().as_deref(),
            Some("T")
        );
        // Working keyring.
        let dir = tempfile::tempdir().unwrap();
        let kr = Arc::new(MemoryStore::new());
        let o = select(
            Some(dir.path().to_owned()),
            keyring(&kr),
            FilePolicy::Allowed,
        );
        assert_eq!(o.dir.as_deref(), Some(dir.path()));
        let (sw, _) = SwitchableStore::opened(o);
        assert_eq!(sw.dir(), Some(dir.path()));
    }

    /// Another process probing the same store with the fixed key between this
    /// probe's write and read (as the iOS app and its extension can).
    struct Interfering {
        inner: Arc<MemorySecrets>,
        probe_keys: Mutex<Vec<String>>,
    }

    impl HostSecrets for Interfering {
        fn get(&self, service: &str, user: &str) -> Result<Option<Vec<u8>>, HostSecretError> {
            if user.starts_with("rustket:probe") {
                self.probe_keys.lock().unwrap().push(user.to_owned());
                self.inner.set(service, "rustket:probe", b"other")?;
                self.inner.delete(service, "rustket:probe")?;
            }
            self.inner.get(service, user)
        }
        fn set(&self, service: &str, user: &str, value: &[u8]) -> Result<(), HostSecretError> {
            self.inner.set(service, user, value)
        }
        fn delete(&self, service: &str, user: &str) -> Result<bool, HostSecretError> {
            self.inner.delete(service, user)
        }
    }

    #[test]
    fn supplied_store_probe_survives_a_concurrent_probe() {
        let secrets = Arc::new(Interfering {
            inner: Arc::new(MemorySecrets::default()),
            probe_keys: Mutex::new(Vec::new()),
        });
        let store = KeyringStore::with_store(
            HostStore::credential_store(secrets.clone() as Arc<dyn HostSecrets>),
            HashMap::new(),
        );
        store.probe_store().unwrap();
        store.probe_store().unwrap();
        let keys = secrets.probe_keys.lock().unwrap();
        assert_eq!(keys.len(), 2);
        assert_ne!(keys[0], keys[1], "each probe uses a key of its own");
        assert!(keys[0].starts_with("rustket:probe:"), "{}", keys[0]);
        assert!(
            secrets.inner.map.lock().unwrap().is_empty(),
            "probe left nothing"
        );
    }

    /// Host storage that is unavailable until `up` is set (a locked device).
    #[derive(Default)]
    struct Locked {
        inner: MemorySecrets,
        up: std::sync::atomic::AtomicBool,
    }

    impl Locked {
        fn check(&self) -> Result<(), HostSecretError> {
            if self.up.load(std::sync::atomic::Ordering::SeqCst) {
                Ok(())
            } else {
                Err(HostSecretError::Unavailable("locked".into()))
            }
        }
    }

    impl HostSecrets for Locked {
        fn get(&self, service: &str, user: &str) -> Result<Option<Vec<u8>>, HostSecretError> {
            self.check()?;
            self.inner.get(service, user)
        }
        fn set(&self, service: &str, user: &str, value: &[u8]) -> Result<(), HostSecretError> {
            self.check()?;
            self.inner.set(service, user, value)
        }
        fn delete(&self, service: &str, user: &str) -> Result<bool, HostSecretError> {
            self.check()?;
            self.inner.delete(service, user)
        }
    }

    #[test]
    fn retry_keyring_leaves_memory_once_the_store_works() {
        let locked = Arc::new(Locked::default());
        let keyring = || {
            KeyringStore::with_store(
                HostStore::credential_store(locked.clone() as Arc<dyn HostSecrets>),
                HashMap::new(),
            )
        };
        let o = open_report_with(keyring(), None, FilePolicy::Forbidden);
        assert_eq!(o.backend, SecretBackend::MemoryForced);
        let (sw, _) = SwitchableStore::opened(o);
        sw.set("rustket:a:u", "T").unwrap();
        // Still locked: nothing changes.
        assert!(sw.retry_keyring(keyring()).is_err());
        assert_eq!(sw.backend(), SecretBackend::MemoryForced);
        // Unlocked: the memory entries move into the store, which takes over.
        locked.up.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(sw.retry_keyring(keyring()).unwrap());
        assert_eq!(sw.backend(), SecretBackend::Keyring);
        assert_eq!(
            locked
                .inner
                .map
                .lock()
                .unwrap()
                .get(&(SERVICE.to_owned(), "rustket:a:u".to_owned())),
            Some(&b"T".to_vec())
        );
        assert_eq!(sw.get("rustket:a:u").unwrap().as_deref(), Some("T"));
        // Already on the keyring: nothing to do.
        assert!(!sw.retry_keyring(keyring()).unwrap());
    }

    #[test]
    fn retry_keyring_leaves_plain_memory_once_the_store_works() {
        let locked = Arc::new(Locked::default());
        let keyring = || {
            KeyringStore::with_store(
                HostStore::credential_store(locked.clone() as Arc<dyn HostSecrets>),
                HashMap::new(),
            )
        };
        // No directory under `Allowed`: the fallback is plain memory.
        let o = open_report_with(keyring(), None, FilePolicy::Allowed);
        assert_eq!(o.backend, SecretBackend::Memory);
        let (sw, _) = SwitchableStore::opened(o);
        sw.set("rustket:a:u", "T").unwrap();
        assert!(sw.retry_keyring(keyring()).is_err());
        assert_eq!(sw.backend(), SecretBackend::Memory);
        assert!(locked.inner.map.lock().unwrap().is_empty());
        locked.up.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(sw.retry_keyring(keyring()).unwrap());
        assert_eq!(sw.backend(), SecretBackend::Keyring);
        assert_eq!(
            locked
                .inner
                .map
                .lock()
                .unwrap()
                .get(&(SERVICE.to_owned(), "rustket:a:u".to_owned())),
            Some(&b"T".to_vec())
        );
        assert_eq!(sw.get("rustket:a:u").unwrap().as_deref(), Some("T"));
    }

    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    type Hook = Box<dyn FnMut() -> bool + Send>;

    /// Host storage whose `set` of a non-probe key runs `hook` first, until the
    /// hook returns false (a host that calls back into the core), and then
    /// fails once for the key `fail_once`. Deletes of non-probe keys are
    /// counted in `deletes` and fail while `fail_deletes` is set.
    struct Hooked {
        inner: MemorySecrets,
        hook: Mutex<Option<Hook>>,
        fail_once: Mutex<Option<String>>,
        fail_deletes: AtomicBool,
        deletes: AtomicUsize,
    }

    impl Hooked {
        fn new(hook: impl FnMut() -> bool + Send + 'static) -> Arc<Self> {
            Arc::new(Self {
                inner: MemorySecrets::default(),
                hook: Mutex::new(Some(Box::new(hook))),
                fail_once: Mutex::new(None),
                fail_deletes: AtomicBool::new(false),
                deletes: AtomicUsize::new(0),
            })
        }

        fn failing_once(self: Arc<Self>, key: &str) -> Arc<Self> {
            *self.fail_once.lock().unwrap() = Some(key.to_owned());
            self
        }

        fn keyring(self: &Arc<Self>) -> KeyringStore {
            KeyringStore::with_store(
                HostStore::credential_store(self.clone() as Arc<dyn HostSecrets>),
                HashMap::new(),
            )
        }

        fn stored(&self) -> BTreeMap<String, String> {
            self.inner
                .map
                .lock()
                .unwrap()
                .iter()
                .map(|((_, k), v)| (k.clone(), String::from_utf8(v.clone()).unwrap()))
                .collect()
        }
    }

    impl HostSecrets for Hooked {
        fn get(&self, service: &str, user: &str) -> Result<Option<Vec<u8>>, HostSecretError> {
            self.inner.get(service, user)
        }
        fn set(&self, service: &str, user: &str, value: &[u8]) -> Result<(), HostSecretError> {
            if !user.starts_with("rustket:probe") {
                // Taken out while it runs: the hook may reach this store again.
                let hook = self.hook.lock().unwrap().take();
                if let Some(mut hook) = hook
                    && hook()
                {
                    *self.hook.lock().unwrap() = Some(hook);
                }
                let mut fail = self.fail_once.lock().unwrap();
                if fail.as_deref() == Some(user) {
                    *fail = None;
                    return Err(HostSecretError::Unavailable("transient".into()));
                }
            }
            self.inner.set(service, user, value)
        }
        fn delete(&self, service: &str, user: &str) -> Result<bool, HostSecretError> {
            if !user.starts_with("rustket:probe") {
                self.deletes.fetch_add(1, Ordering::SeqCst);
                if self.fail_deletes.load(Ordering::SeqCst) {
                    return Err(HostSecretError::Unavailable("stuck".into()));
                }
            }
            self.inner.delete(service, user)
        }
    }

    fn already_running(r: &Result<bool>) -> bool {
        matches!(r, Err(SecretError::Keyring(m)) if m.contains("already running"))
    }

    fn memory_switchable() -> Arc<SwitchableStore> {
        let sw = Arc::new(SwitchableStore::new(
            Box::new(MemoryStore::new()),
            SecretBackend::MemoryForced,
            None,
        ));
        sw.set("rustket:a:u", "A").unwrap();
        sw.set("rustket:b:u", "B").unwrap();
        sw
    }

    fn entries(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn retry_keyring_survives_a_host_calling_back() {
        let sw = memory_switchable();
        let back = Arc::downgrade(&sw);
        let host = Hooked::new(move || {
            let sw = back.upgrade().unwrap();
            assert_eq!(sw.get("rustket:a:u").unwrap().as_deref(), Some("A"));
            sw.set("rustket:a:u", "A2").unwrap();
            sw.set("rustket:c:u", "C").unwrap();
            sw.delete("rustket:b:u").unwrap();
            // A retry from inside the host fails instead of waiting.
            let r = sw.retry_keyring(KeyringStore::with_store(
                HostStore::credential_store(Arc::new(MemorySecrets::default())),
                HashMap::new(),
            ));
            assert!(already_running(&r), "{r:?}");
            false
        });
        assert!(sw.retry_keyring(host.keyring()).unwrap());
        assert_eq!(sw.backend(), SecretBackend::Keyring);
        let want = entries(&[("rustket:a:u", "A2"), ("rustket:c:u", "C")]);
        assert_eq!(host.stored(), want);
        assert_eq!(sw.get("rustket:a:u").unwrap().as_deref(), Some("A2"));
        assert_eq!(sw.get("rustket:b:u").unwrap(), None);
        assert_eq!(sw.get("rustket:c:u").unwrap().as_deref(), Some("C"));
    }

    #[test]
    fn retry_keyring_fails_at_once_for_a_call_from_another_thread() {
        let sw = memory_switchable();
        let other = sw.clone();
        let seen = Arc::new(Mutex::new(None));
        let seen_in_hook = seen.clone();
        let host = Hooked::new(move || {
            let sw = other.clone();
            let r = std::thread::spawn(move || {
                sw.retry_keyring(KeyringStore::with_store(
                    HostStore::credential_store(Arc::new(MemorySecrets::default())),
                    HashMap::new(),
                ))
            })
            .join()
            .unwrap();
            *seen_in_hook.lock().unwrap() = Some(r);
            false
        });
        assert!(sw.retry_keyring(host.keyring()).unwrap());
        let r = seen.lock().unwrap().take().unwrap();
        assert!(already_running(&r), "{r:?}");
        assert_eq!(sw.backend(), SecretBackend::Keyring);
        assert_eq!(
            host.stored(),
            entries(&[("rustket:a:u", "A"), ("rustket:b:u", "B")])
        );
    }

    #[test]
    fn retry_keyring_copies_an_entry_written_during_the_copy() {
        let sw = memory_switchable();
        let other = sw.clone();
        let host = Hooked::new(move || {
            let sw = other.clone();
            std::thread::spawn(move || sw.set("rustket:new:u", "N").unwrap())
                .join()
                .unwrap();
            false
        });
        assert!(sw.retry_keyring(host.keyring()).unwrap());
        assert_eq!(
            host.stored(),
            entries(&[
                ("rustket:a:u", "A"),
                ("rustket:b:u", "B"),
                ("rustket:new:u", "N")
            ])
        );
        assert_eq!(sw.get("rustket:new:u").unwrap().as_deref(), Some("N"));
    }

    #[test]
    fn retry_keyring_does_not_bring_back_an_entry_deleted_during_the_copy() {
        let sw = memory_switchable();
        let other = sw.clone();
        let mut calls = 0;
        let host = Hooked::new(move || {
            // The second set: "rustket:a:u" is already in the keyring.
            calls += 1;
            if calls < 2 {
                return true;
            }
            let sw = other.clone();
            std::thread::spawn(move || sw.delete("rustket:a:u").unwrap())
                .join()
                .unwrap();
            false
        });
        assert!(sw.retry_keyring(host.keyring()).unwrap());
        assert_eq!(host.stored(), entries(&[("rustket:b:u", "B")]));
        assert_eq!(sw.get("rustket:a:u").unwrap(), None);
    }

    #[test]
    fn retry_keyring_deletes_an_older_entry_deleted_during_the_copy() {
        let sw = memory_switchable();
        let back = Arc::downgrade(&sw);
        let host = Hooked::new(move || {
            // A key this call never wrote: only the record of deleted keys has it.
            back.upgrade().unwrap().delete("rustket:old:u").unwrap();
            false
        });
        // In the keyring from an earlier run, unreadable at this start.
        host.inner.set(SERVICE, "rustket:old:u", b"O").unwrap();
        assert!(sw.retry_keyring(host.keyring()).unwrap());
        assert_eq!(sw.backend(), SecretBackend::Keyring);
        assert_eq!(
            host.stored(),
            entries(&[("rustket:a:u", "A"), ("rustket:b:u", "B")])
        );
        assert_eq!(sw.get("rustket:old:u").unwrap(), None);
    }

    #[test]
    fn retry_keyring_gives_up_on_entries_that_keep_changing() {
        let sw = memory_switchable();
        let other = Arc::downgrade(&sw);
        let mut n = 0;
        let host = Hooked::new(move || {
            n += 1;
            let sw = other.upgrade().unwrap();
            sw.set("rustket:a:u", &format!("A{n}")).unwrap();
            sw.delete("rustket:b:u").unwrap();
            true
        });
        assert!(sw.retry_keyring(host.keyring()).is_err());
        assert_eq!(sw.backend(), SecretBackend::MemoryForced);
        // A later round's `KeyringCopy::apply` deleted what memory no longer holds.
        assert!(!host.stored().contains_key("rustket:b:u"));
        assert_eq!(sw.get("rustket:b:u").unwrap(), None);
    }

    #[test]
    fn retry_keyring_forgets_copies_after_a_failed_write() {
        let sw = memory_switchable();
        let other = Arc::downgrade(&sw);
        let mut calls = 0;
        // The set of "rustket:b:u" deletes "rustket:a:u" (already copied) from
        // memory, then fails.
        let host = Hooked::new(move || {
            calls += 1;
            if calls < 2 {
                return true;
            }
            other.upgrade().unwrap().delete("rustket:a:u").unwrap();
            false
        })
        .failing_once("rustket:b:u");
        assert!(sw.retry_keyring(host.keyring()).is_err());
        assert_eq!(sw.backend(), SecretBackend::MemoryForced);
        assert!(host.stored().is_empty(), "{:?}", host.stored().keys());
        assert!(sw.retry_keyring(host.keyring()).unwrap());
        assert_eq!(host.stored(), entries(&[("rustket:b:u", "B")]));
        assert_eq!(sw.get("rustket:a:u").unwrap(), None);
    }

    #[test]
    fn retry_keyring_stops_forgetting_copies_at_the_first_failed_delete() {
        let sw = memory_switchable();
        let other = Arc::downgrade(&sw);
        let mut calls = 0;
        // The set of "rustket:b:u" deletes "rustket:a:u" (already copied) and
        // "rustket:z:u" from memory, then fails; every delete fails too.
        let host = Hooked::new(move || {
            calls += 1;
            if calls < 2 {
                return true;
            }
            let sw = other.upgrade().unwrap();
            sw.delete("rustket:a:u").unwrap();
            sw.delete("rustket:z:u").unwrap();
            false
        })
        .failing_once("rustket:b:u");
        host.fail_deletes.store(true, Ordering::SeqCst);
        assert!(sw.retry_keyring(host.keyring()).is_err());
        assert_eq!(sw.backend(), SecretBackend::MemoryForced);
        // `forget_copied` had two keys to delete and gave up after the first.
        assert_eq!(host.deletes.load(Ordering::SeqCst), 1);
        assert_eq!(host.stored(), entries(&[("rustket:a:u", "A")]));
        host.fail_deletes.store(false, Ordering::SeqCst);
        assert!(sw.retry_keyring(host.keyring()).unwrap());
        assert_eq!(host.stored(), entries(&[("rustket:b:u", "B")]));
        assert_eq!(sw.get("rustket:a:u").unwrap(), None);
        assert_eq!(sw.get("rustket:z:u").unwrap(), None);
    }

    #[test]
    fn retry_keyring_does_not_bring_back_an_entry_deleted_after_a_failed_retry() {
        let sw = memory_switchable();
        let host = Hooked::new(|| false).failing_once("rustket:b:u");
        assert!(sw.retry_keyring(host.keyring()).is_err());
        // Memory still holds it, so the failed retry left it in the keyring.
        assert_eq!(host.stored(), entries(&[("rustket:a:u", "A")]));
        sw.delete("rustket:a:u").unwrap();
        assert!(sw.retry_keyring(host.keyring()).unwrap());
        assert_eq!(sw.backend(), SecretBackend::Keyring);
        assert_eq!(host.stored(), entries(&[("rustket:b:u", "B")]));
        assert_eq!(sw.get("rustket:a:u").unwrap(), None);
    }

    #[test]
    fn retry_keyring_deletes_an_older_entry_deleted_in_memory() {
        let host = Hooked::new(|| false);
        // In the keyring from an earlier run, unreadable at this start.
        host.keyring().set("rustket:old:u", "O").unwrap();
        host.keyring().set("rustket:kept:u", "K").unwrap();
        let sw = memory_switchable();
        sw.delete("rustket:old:u").unwrap();
        sw.set("rustket:b:u", "B2").unwrap();
        assert!(sw.retry_keyring(host.keyring()).unwrap());
        assert_eq!(
            host.stored(),
            entries(&[
                ("rustket:a:u", "A"),
                ("rustket:b:u", "B2"),
                ("rustket:kept:u", "K")
            ])
        );
        assert_eq!(sw.get("rustket:old:u").unwrap(), None);
        // The switch empties the record, and deletes now reach the keyring.
        assert!(sw.deleted_keys().is_empty());
        sw.delete("rustket:kept:u").unwrap();
        assert!(!host.stored().contains_key("rustket:kept:u"));
    }

    #[test]
    fn deleted_keys_set_again_are_copied() {
        let sw = memory_switchable();
        sw.delete("rustket:a:u").unwrap();
        sw.set("rustket:a:u", "A3").unwrap();
        let host = Hooked::new(|| false);
        assert!(sw.retry_keyring(host.keyring()).unwrap());
        assert_eq!(
            host.stored(),
            entries(&[("rustket:a:u", "A3"), ("rustket:b:u", "B")])
        );
    }

    /// A start whose keyring, used by the last one, cannot be opened.
    fn on_the_file(dir: &Path) -> Arc<SwitchableStore> {
        write_backend_record(dir, SecretBackend::Keyring);
        let o = select(
            Some(dir.to_owned()),
            Err(SecretError::Timeout),
            FilePolicy::Allowed,
        );
        let (sw, _) = SwitchableStore::opened(o);
        assert_eq!(sw.backend(), SecretBackend::File);
        assert!(sw.misses_keyring());
        Arc::new(sw)
    }

    /// What was written and deleted on the file wins over what the keyring
    /// holds; the file goes.
    #[test]
    fn the_file_goes_back_into_the_keyring() {
        let dir = tempfile::tempdir().unwrap();
        let host = Hooked::new(|| false);
        for key in ["anew", "gone", "kept"] {
            host.keyring().set(key, "old").unwrap();
        }
        let sw = on_the_file(dir.path());
        sw.set("anew", "new").unwrap();
        sw.set("gone", "short").unwrap();
        sw.delete("gone").unwrap();
        assert!(!sw.retry_keyring(host.keyring()).unwrap(), "memory only");
        let returned = sw.return_to_keyring(host.keyring()).unwrap();
        assert_eq!(returned, Returned { moved: 1, left: 0 });
        assert_eq!(host.stored(), entries(&[("anew", "new"), ("kept", "old")]));
        assert_eq!(sw.get("kept").unwrap().as_deref(), Some("old"));
        assert!(!dir.path().join(SECRETS_FILE).exists());
        assert!(!sw.misses_keyring());
        // On the keyring: another connection to it, nothing is moved.
        let other = Hooked::new(|| false);
        other.keyring().set("anew", "there").unwrap();
        let returned = sw.return_to_keyring(other.keyring()).unwrap();
        assert_eq!(returned, Returned::default());
        assert_eq!(sw.get("anew").unwrap().as_deref(), Some("there"));
    }

    /// An entry written while the others are copied comes along.
    #[test]
    fn a_write_during_the_way_back_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let sw = on_the_file(dir.path());
        sw.set("a", "1").unwrap();
        let writer = Arc::clone(&sw);
        let host = Hooked::new(move || {
            writer.set("a", "2").unwrap();
            writer.set("b", "3").unwrap();
            false
        });
        assert_eq!(sw.return_to_keyring(host.keyring()).unwrap().moved, 2);
        assert_eq!(host.stored(), entries(&[("a", "2"), ("b", "3")]));
    }

    /// The file keeps what the keyring does not give back.
    #[test]
    fn the_file_stays_until_its_entries_can_be_read() {
        /// Takes every value and gives a shorter one out.
        struct Cutting(MemorySecrets);
        impl HostSecrets for Cutting {
            fn get(&self, s: &str, user: &str) -> Result<Option<Vec<u8>>, HostSecretError> {
                let mut value = self.0.get(s, user)?;
                if let Some(v) = value.as_mut().filter(|_| !user.contains("probe")) {
                    v.pop();
                }
                Ok(value)
            }
            fn set(&self, s: &str, user: &str, value: &[u8]) -> Result<(), HostSecretError> {
                self.0.set(s, user, value)
            }
            fn delete(&self, s: &str, user: &str) -> Result<bool, HostSecretError> {
                self.0.delete(s, user)
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let sw = on_the_file(dir.path());
        sw.set("a", "12").unwrap();
        let host: Arc<dyn HostSecrets> = Arc::new(Cutting(MemorySecrets::default()));
        let store = KeyringStore::with_store(HostStore::credential_store(host), HashMap::new());
        assert!(sw.return_to_keyring(store).is_err());
        assert_eq!(sw.backend(), SecretBackend::File);
        assert_eq!(sw.get("a").unwrap().as_deref(), Some("12"));
    }

    /// Behind a prompt nobody answers, a probe that was given up asks nothing.
    #[test]
    fn a_probe_given_up_does_not_start() {
        let host = Arc::new(Interfering {
            inner: Arc::new(MemorySecrets::default()),
            probe_keys: Mutex::new(Vec::new()),
        });
        let store = KeyringStore::with_store(
            HostStore::credential_store(host.clone() as Arc<dyn HostSecrets>),
            HashMap::new(),
        );
        let (answer, prompt) = mpsc::channel::<()>();
        let r = on_worker(Duration::from_millis(1), move || {
            let _ = prompt.recv();
            Ok(())
        });
        assert!(matches!(r, Err(SecretError::Timeout)));
        let r = store.probe_within(Duration::from_millis(1));
        assert!(matches!(r, Err(SecretError::Timeout)));
        answer.send(()).unwrap();
        // Behind it on the same thread.
        store.probe_store().unwrap();
        assert_eq!(host.probe_keys.lock().unwrap().len(), 1);
    }

    #[test]
    fn secrets_belong_to_their_server() {
        let sid = ServerId("s1".into());
        assert!(is_secret_of(&secret_key(&sid, "u"), &sid));
        assert!(is_secret_of("rustket-e2e:s1:u:private_key", &sid));
        for key in ["rustket:s12:u", "rustket:s1", "rustket:probe:s1", "s1:u"] {
            assert!(!is_secret_of(key, &sid), "{key}");
        }
    }

    /// The mock store's search finds every service that contains the text.
    #[test]
    fn leftovers_go_and_nothing_else() {
        let store = keyring_core::mock::Store::new().unwrap();
        let entry = |service: &str, key: &str| {
            use keyring_core::api::CredentialStoreApi as _;
            store.build(service, key, None).unwrap()
        };
        let keyring = KeyringStore::with_store(store.clone(), HashMap::new());
        let old = [
            "rustket:old:u",
            "rustket-e2e:old:u:private_key",
            "rustket-e2e:old:u:pending_passphrase",
            "unknown",
        ];
        let kept = ["rustket:new:u", "rustket-e2e:new:u:private_key"];
        for key in old.iter().chain(&kept) {
            keyring.set(key, "x").unwrap();
        }
        entry("rustket.other", "rustket:old:u")
            .set_password("x")
            .unwrap();
        let keep = vec![ServerId("new".into())];
        assert_eq!(keyring.delete_leftovers(keep.clone()).unwrap(), Some(4));
        for key in old {
            assert_eq!(keyring.get(key).unwrap(), None, "{key}");
        }
        for key in kept {
            assert_eq!(keyring.get(key).unwrap().as_deref(), Some("x"), "{key}");
        }
        assert!(
            entry("rustket.other", "rustket:old:u")
                .get_password()
                .is_ok()
        );
        assert_eq!(keyring.delete_leftovers(keep).unwrap(), Some(0));
    }

    /// One entry that cannot be deleted does not keep the others.
    #[test]
    fn a_leftover_that_stays_is_reported_without_its_name() {
        let store = keyring_core::mock::Store::new().unwrap();
        let keyring = KeyringStore::with_store(store.clone(), HashMap::new());
        keyring.set("rustket:NAME-1:u", "x").unwrap();
        keyring.set("rustket:NAME-2:u", "x").unwrap();
        {
            use keyring_core::api::CredentialStoreApi as _;
            let entry = store.build(SERVICE, "rustket:NAME-1:u", None).unwrap();
            let cred: &keyring_core::mock::Cred = entry.as_any().downcast_ref().unwrap();
            cred.set_error(keyring_core::Error::Invalid("NAME-1".into(), "x".into()));
        }
        let e = keyring.delete_leftovers(Vec::new()).unwrap_err();
        assert!(!e.to_string().contains("NAME"), "{e}");
        assert!(keyring.get("rustket:NAME-1:u").unwrap().is_some());
        assert_eq!(keyring.get("rustket:NAME-2:u").unwrap(), None);
        assert_eq!(keyring.delete_leftovers(Vec::new()).unwrap(), Some(1));
    }

    /// A store whose search waits for the test.
    struct SlowSearch {
        inner: Arc<keyring_core::mock::Store>,
        release: Mutex<mpsc::Receiver<()>>,
    }

    impl keyring_core::api::CredentialStoreApi for SlowSearch {
        fn vendor(&self) -> String {
            "slow".into()
        }
        fn id(&self) -> String {
            "slow".into()
        }
        fn build(
            &self,
            service: &str,
            user: &str,
            modifiers: Option<&HashMap<&str, &str>>,
        ) -> keyring_core::Result<keyring_core::Entry> {
            self.inner.build(service, user, modifiers)
        }
        fn search(
            &self,
            spec: &HashMap<&str, &str>,
        ) -> keyring_core::Result<Vec<keyring_core::Entry>> {
            let _ = self.release.lock().unwrap().recv();
            self.inner.search(spec)
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    /// A deletion that goes on after its time limit spares what is written
    /// after the call returned.
    #[test]
    fn a_late_deletion_of_leftovers_spares_a_later_entry() {
        let (release, held) = mpsc::channel();
        let store = Arc::new(SlowSearch {
            inner: keyring_core::mock::Store::new().unwrap(),
            release: Mutex::new(held),
        });
        let keyring = KeyringStore::with_store(store, HashMap::new());
        keyring.set("rustket:old:u", "x").unwrap();
        let r = keyring.delete_leftovers_within(Duration::from_millis(20), Vec::new());
        assert!(matches!(r, Err(SecretError::Timeout)), "{r:?}");
        let later = keyring.clone();
        let write = std::thread::spawn(move || later.set("rustket:new:u", "T"));
        // Time for the write to queue up; correct code passes without it too.
        std::thread::sleep(Duration::from_millis(50));
        release.send(()).unwrap();
        write.join().unwrap().unwrap();
        assert_eq!(keyring.get("rustket:new:u").unwrap().as_deref(), Some("T"));
        assert_eq!(keyring.get("rustket:old:u").unwrap(), None);
    }

    #[test]
    fn a_store_that_cannot_list_keeps_its_entries() {
        let secrets = Arc::new(MemorySecrets::default());
        let keyring = host_keyring(&secrets);
        keyring.set("rustket:a:u", "T").unwrap();
        assert_eq!(keyring.delete_leftovers(Vec::new()).unwrap(), None);
        assert_eq!(keyring.get("rustket:a:u").unwrap().as_deref(), Some("T"));
    }

    /// Talks to the real Secret Service; opt-in because it may prompt to unlock.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    #[ignore]
    fn keyring_store() {
        KeyringStore::probe().unwrap();
        exercise(&KeyringStore::new());
    }
}
