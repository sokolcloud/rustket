//! `<config_dir>/config.toml`: the desktop's `AppConfig`, unchanged, owned by
//! one [`ConfigStore`] per `Rustket`.
//!
//! [`ConfigStore::edit`] changes the config under a short lock and hands a copy
//! to the writer thread `rustket-config`, which coalesces to the newest copy and
//! saves it atomically (`AppConfig::save`: temp file and rename). After
//! [`ConfigStore::load`] only that thread writes the file. Dropping the store
//! waits until the thread has saved what was queued.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError, mpsc};
use std::time::Duration;

use rocketchat::session::log_safe;
use rustket_core::config::AppConfig;
use tokio::sync::OnceCell;

use crate::FfiError;

const THREAD_NAME: &str = "rustket-config";

// `edit`, `flush` and `is_loaded` wait for the account actor and `suspend`.
#[allow(dead_code)]
enum Cmd {
    Save(Box<AppConfig>),
    /// Answered with whether the newest copy saved so far is on disk.
    Flush(mpsc::Sender<bool>),
    /// Stops the writer until the sender is dropped (the tests).
    #[cfg(test)]
    Hold(mpsc::Receiver<()>),
}

pub(crate) struct ConfigStore {
    dir: PathBuf,
    loaded: OnceCell<()>,
    /// Asked for by `Rustket.clean_first_start` (`first_start`).
    clean_first: AtomicBool,
    config: Mutex<Option<AppConfig>>,
    /// Held under `config`'s lock while sending, so copies queue in edit order.
    /// `None` only while dropping.
    tx: Option<mpsc::Sender<Cmd>>,
    writer: Option<std::thread::JoinHandle<()>>,
    /// How many times [`Self::flush`] was called.
    #[cfg(test)]
    pub(crate) flushes: std::sync::atomic::AtomicUsize,
}

#[allow(dead_code)]
impl ConfigStore {
    /// Starts the writer thread; reads nothing yet.
    pub(crate) fn new(dir: PathBuf) -> Result<Self, FfiError> {
        let (tx, rx) = mpsc::channel::<Cmd>();
        let writer_dir = dir.clone();
        let thread = std::thread::Builder::new()
            .name(THREAD_NAME.into())
            .spawn(move || writer(&writer_dir, &rx))
            .map_err(|e| FfiError::internal(format!("cannot start the config writer: {e}")))?;
        Ok(Self {
            dir,
            loaded: OnceCell::new(),
            clean_first: AtomicBool::new(false),
            config: Mutex::new(None),
            tx: Some(tx),
            writer: Some(thread),
            #[cfg(test)]
            flushes: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    /// Loads the file on a blocking thread on the first call; later calls
    /// return at once. A missing file gives the defaults; an unparsable one is
    /// moved aside by `AppConfig::load`. After [`Self::clean_if_first`] a
    /// first start (`AppConfig::never_saved`) also records, once and with the
    /// load itself, that the secrets left by an earlier installation have to
    /// go.
    pub(crate) async fn load(&self) -> Result<(), FfiError> {
        self.loaded
            .get_or_try_init(|| async {
                let dir = self.dir.clone();
                let clean = self.clean_first.load(Ordering::SeqCst);
                let read = move || {
                    let first = clean && AppConfig::never_saved(&dir);
                    AppConfig::load(&dir).map(|mut config| {
                        let first = first && config.servers.is_empty();
                        config.secret_leftovers_pending |= first;
                        (config, first)
                    })
                };
                let (config, first) = tokio::task::spawn_blocking(read)
                    .await
                    .map_err(|_| FfiError::internal("loading the config failed"))?
                    .map_err(|e| {
                        FfiError::internal(format!("cannot load the config: {}", log_safe(&e)))
                    })?;
                let mut guard = self.lock();
                if first {
                    self.send(Cmd::Save(Box::new(config.clone())));
                }
                *guard = Some(config);
                Ok(())
            })
            .await
            .map(|_| ())
    }

    /// Asks the first [`Self::load`] to look for a first start; does nothing
    /// after it.
    pub(crate) fn clean_if_first(&self) {
        self.clean_first.store(true, Ordering::SeqCst);
    }

    pub(crate) fn is_loaded(&self) -> bool {
        self.loaded.initialized()
    }

    /// Reads the config; `NotInitialized` before [`Self::load`].
    pub(crate) fn read<R>(&self, f: impl FnOnce(&AppConfig) -> R) -> Result<R, FfiError> {
        self.lock().as_ref().map(f).ok_or_else(not_loaded)
    }

    /// Changes the config and queues it for saving. `f` runs under the lock:
    /// keep it short, no I/O, no host calls. `NotInitialized` before
    /// [`Self::load`].
    pub(crate) fn edit<R>(&self, f: impl FnOnce(&mut AppConfig) -> R) -> Result<R, FfiError> {
        self.try_edit(|c| Ok(f(c)))
    }

    /// Like [`Self::edit`], but saves only when `f` returns `Ok`; `f` must
    /// leave the config unchanged when it fails.
    pub(crate) fn try_edit<R>(
        &self,
        f: impl FnOnce(&mut AppConfig) -> Result<R, FfiError>,
    ) -> Result<R, FfiError> {
        let mut guard = self.lock();
        let config = guard.as_mut().ok_or_else(not_loaded)?;
        let out = f(config)?;
        let queued = self.send(Cmd::Save(Box::new(config.clone())));
        // Logged without the lock: the log sink is host code.
        drop(guard);
        if !queued {
            tracing::error!("the config writer has stopped; the change is not saved");
        }
        Ok(out)
    }

    /// Waits up to `timeout` until every change queued so far is saved.
    /// Returns whether it is on disk: `false` after a timeout, or when the
    /// newest save failed.
    pub(crate) fn flush(&self, timeout: Duration) -> bool {
        #[cfg(test)]
        self.flushes
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let (ack, done) = mpsc::channel();
        self.send(Cmd::Flush(ack)) && done.recv_timeout(timeout).unwrap_or(false)
    }

    /// Stops the writer, before whatever is queued after this call, until
    /// the returned sender is dropped.
    #[cfg(test)]
    pub(crate) fn hold(&self) -> mpsc::Sender<()> {
        let (release, released) = mpsc::channel();
        assert!(self.send(Cmd::Hold(released)));
        release
    }

    fn send(&self, cmd: Cmd) -> bool {
        self.tx.as_ref().is_some_and(|tx| tx.send(cmd).is_ok())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<AppConfig>> {
        self.config.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Saves what is queued before the store goes: the writer never calls back
/// into the facade, so joining it cannot deadlock.
impl Drop for ConfigStore {
    fn drop(&mut self) {
        drop(self.tx.take());
        if let Some(thread) = self.writer.take()
            && thread.join().is_err()
        {
            tracing::error!("the config writer panicked");
        }
    }
}

fn not_loaded() -> FfiError {
    FfiError::not_initialized("call Rustket.start first")
}

/// Ends when the store (the only sender) is dropped, after the queued saves.
fn writer(dir: &std::path::Path, rx: &mpsc::Receiver<Cmd>) {
    // Whether the newest save succeeded (nothing to save counts as saved).
    let mut saved = true;
    while let Ok(cmd) = rx.recv() {
        let mut latest = None;
        let mut flushes = Vec::new();
        let mut next = Some(cmd);
        // Coalesce everything queued so far into the newest copy.
        while let Some(c) = next {
            match c {
                Cmd::Save(config) => latest = Some(config),
                Cmd::Flush(ack) => flushes.push(ack),
                #[cfg(test)]
                Cmd::Hold(released) => {
                    let _ = released.recv();
                }
            }
            next = rx.try_recv().ok();
        }
        if let Some(config) = latest {
            saved = match config.save(dir) {
                Ok(()) => true,
                Err(e) => {
                    tracing::error!(error = %log_safe(&e), "saving the config failed");
                    false
                }
            };
        }
        for ack in flushes {
            let _ = ack.send(saved);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rustket_core::config::ServerEntry;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = crate::test_dirs::base(&format!("config-{name}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(f)
    }

    #[test]
    fn edits_survive_a_reload() {
        let dir = temp_dir("reload");
        let store = ConfigStore::new(dir.clone()).unwrap();
        assert!(matches!(
            store.edit(|_| ()),
            Err(FfiError::NotInitialized { .. })
        ));
        block_on(store.load()).unwrap();
        assert!(store.is_loaded());
        let mut ids = Vec::new();
        for i in 0..20 {
            ids.push(
                store
                    .edit(|c| c.add_server(ServerEntry::new(format!("https://s{i}.example"), "S")))
                    .unwrap(),
            );
        }
        store
            .edit(|c| c.server_mut(&ids[3]).unwrap().username = Some("ann".into()))
            .unwrap();
        assert!(store.flush(Duration::from_secs(10)));
        drop(store);

        let again = ConfigStore::new(dir.clone()).unwrap();
        block_on(again.load()).unwrap();
        let (count, username, first) = again
            .read(|c| {
                (
                    c.servers.len(),
                    c.server(&ids[3]).and_then(|s| s.username.clone()),
                    c.active_server.clone(),
                )
            })
            .unwrap();
        assert_eq!(count, 20);
        assert_eq!(username.as_deref(), Some("ann"));
        assert_eq!(first, Some(ids[0].clone()));
        // A second load keeps what is in memory.
        again.edit(|c| c.servers.clear()).unwrap();
        block_on(again.load()).unwrap();
        assert_eq!(again.read(|c| c.servers.len()).unwrap(), 0);
        assert!(again.flush(Duration::from_secs(10)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn flush_without_changes_returns_and_missing_file_is_default() {
        let dir = temp_dir("flush");
        let store = ConfigStore::new(dir.join("not-yet")).unwrap();
        assert!(store.flush(Duration::from_secs(10)));
        block_on(store.load()).unwrap();
        assert_eq!(store.read(|c| c.servers.len()).unwrap(), 0);
        assert!(!dir.join("not-yet").join("config.toml").exists());
        store.edit(|c| c.recent_emoji.push(":x:".into())).unwrap();
        assert!(store.flush(Duration::from_secs(10)));
        assert!(dir.join("not-yet").join("config.toml").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn flush_reports_a_failed_save() {
        let dir = temp_dir("failed");
        let config_dir = dir.join("config");
        let store = ConfigStore::new(config_dir.clone()).unwrap();
        block_on(store.load()).unwrap();
        // A file where the directory should be: every save fails.
        std::fs::write(&config_dir, b"not a directory").unwrap();
        store.edit(|c| c.recent_emoji.push(":x:".into())).unwrap();
        assert!(!store.flush(Duration::from_secs(10)));
        // Nothing new queued: still not on disk.
        assert!(!store.flush(Duration::from_secs(10)));
        std::fs::remove_file(&config_dir).unwrap();
        store.edit(|c| c.recent_emoji.push(":y:".into())).unwrap();
        assert!(store.flush(Duration::from_secs(10)));
        assert!(config_dir.join("config.toml").exists());
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn dropping_the_store_saves_queued_edits() {
        let dir = temp_dir("drop");
        let store = ConfigStore::new(dir.clone()).unwrap();
        block_on(store.load()).unwrap();
        let sid = store
            .edit(|c| c.add_server(ServerEntry::new("https://chat.example.com", "Chat")))
            .unwrap();
        drop(store);
        let again = ConfigStore::new(dir.clone()).unwrap();
        block_on(again.load()).unwrap();
        assert!(again.read(|c| c.server(&sid).is_some()).unwrap());
        let _ = std::fs::remove_dir_all(dir);
    }
}
