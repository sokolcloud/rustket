//! The clean first start: secrets that an earlier installation left in the
//! platform's secure storage (the iOS keychain outlives the app) are deleted.
//!
//! Only a host that calls `Rustket.clean_first_start` before `start` gets it,
//! and only when `start` finds no trace of a config
//! (`AppConfig::never_saved`). The load of the config records the duty in it
//! (`secret_leftovers_pending`), so it survives a platform store that cannot
//! be used yet and the end of the process. `secrets::Secrets` does it on its
//! blocking thread at each question for its status while it is pending:
//! before the opened store is handed out, before the entries kept in memory
//! move into a platform store that became usable, and, after a failure, before
//! the write of a login's token.
//!
//! The secrets of the servers in the config stay. An entry's key names its
//! server's random id, which no earlier installation knew, so a deletion that
//! comes late never takes a token of an account of now.

use std::sync::{Arc, Weak};

use rocketchat::session::log_safe;
use rustket_core::ServerId;
use rustket_core::secrets::KeyringStore;

use crate::{AppShared, Rustket};

#[uniffi::export]
impl Rustket {
    /// Call it before `start` where the platform's secure storage outlives
    /// the app (iOS: the keychain keeps the entries of a deleted app). When
    /// `start` then finds no config file at all, it deletes every secret an
    /// earlier installation left in the storage: tokens, encryption keys and
    /// unsaved encryption passwords. A config file that exists, cannot be
    /// read or was moved aside as broken is no first start: nothing goes.
    ///
    /// While the storage cannot be used (the device is locked) the deletion
    /// is remembered in the config, also across a restart, and done as soon
    /// as `secrets_status` finds the storage usable. The secrets of accounts
    /// added meanwhile stay. A failure is only logged and tried again; `start`
    /// neither fails nor waits more than a few seconds for it. Does nothing
    /// after `start` has loaded the config, and with a host store
    /// (`with_host_secrets`), which cannot list its entries.
    ///
    /// Not for a second core over the same storage with directories of its
    /// own (tests, previews): it would sign the app out. A host that calls
    /// this keeps one core at a time over its directories: while the deletion
    /// is pending each core, also one made later without the call, spares
    /// only the servers of the config it holds in memory. A host that changes `config_dir` moves
    /// `config.toml` there first, and does not call this while the old
    /// directory still has one: an empty new directory looks like a first
    /// start, and the secrets of every account would go.
    pub fn clean_first_start(&self) {
        self.shared.config.clean_if_first();
    }
}

/// The leftovers have still to be deleted.
pub(crate) fn is_pending(app: &AppShared) -> bool {
    app.config
        .read(|c| c.secret_leftovers_pending)
        .unwrap_or(false)
}

/// Deletes the leftovers from the usable platform store `keyring` (`None`:
/// secrets are kept in memory only, there is nothing to delete) and takes the
/// duty out of the config; after a failure it stays. Holds `secret_writes`
/// from before it reads the servers whose secrets stay until after the edit,
/// so nobody may wait for [`Secrets::status`](crate::secrets::Secrets::status),
/// whose job this is, with that lock held. Blocking.
pub(crate) fn delete_leftovers(app: &Weak<AppShared>, keyring: Option<&KeyringStore>) {
    let Some(writes) = app.upgrade().map(|a| a.secret_writes.clone()) else {
        return;
    };
    let _writing = writes.blocking_lock();
    let Some(keep) = app.upgrade().and_then(|a| servers_if_pending(&a)) else {
        return;
    };
    match keyring.map_or(Ok(None), |k| k.delete_leftovers(keep)) {
        Ok(Some(count)) => {
            tracing::info!(count, "deleted the secrets of an earlier installation");
        }
        Ok(None) => tracing::debug!("the secret store cannot list what is left in it"),
        Err(e) => {
            tracing::warn!(
                error = %log_safe(&e),
                "the secrets of an earlier installation were not deleted"
            );
            return;
        }
    }
    if let Some(app) = app.upgrade()
        && let Err(e) = app.config.edit(|c| c.secret_leftovers_pending = false)
    {
        tracing::warn!(error = %e, "the deletion was not recorded");
    }
}

/// The configured servers; `None` when nothing is pending any more or the
/// `Rustket` is going.
fn servers_if_pending(app: &Arc<AppShared>) -> Option<Vec<ServerId>> {
    if app.is_closed() {
        return None;
    }
    app.config
        .read(|c| {
            c.secret_leftovers_pending
                .then(|| c.servers.iter().map(|s| s.id.clone()).collect())
        })
        .ok()
        .flatten()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod tests {
    use std::any::Any;
    use std::collections::{BTreeMap, HashMap};
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    use keyring_core::api::{CredentialApi, CredentialStoreApi};
    use keyring_core::{Credential, Entry, Error};
    use rustket_core::config::{AppConfig, ServerEntry};
    use rustket_core::secrets::{SERVICE, SecretStore as _, secret_key};

    use super::*;
    use crate::secrets::{SecretsBackend, Source};
    use crate::{FfiError, HostDirs, runtime};

    /// What the device keeps when the app is deleted.
    #[derive(Default)]
    pub(crate) struct Keychain {
        map: Mutex<BTreeMap<(String, String), Vec<u8>>>,
        /// Every use fails, but a search lists nothing.
        locked: AtomicBool,
        fail_search: AtomicBool,
        searches: AtomicUsize,
        /// The keys written and deleted, the probes' left out.
        pub(crate) done: Mutex<Vec<String>>,
    }

    impl Keychain {
        fn check(&self) -> keyring_core::Result<()> {
            if self.locked.load(Ordering::SeqCst) {
                return Err(Error::NoStorageAccess("locked".into()));
            }
            Ok(())
        }

        fn note(&self, what: &str, key: &str) {
            if !key.starts_with("rustket:probe") {
                self.done.lock().unwrap().push(format!("{what} {key}"));
            }
        }

        fn put(&self, service: &str, key: &str) {
            let entry = (service.to_owned(), key.to_owned());
            self.map.lock().unwrap().insert(entry, b"x".to_vec());
        }

        /// The keys of the service.
        pub(crate) fn keys(&self) -> Vec<String> {
            let map = self.map.lock().unwrap();
            map.keys()
                .filter(|(service, _)| service == SERVICE)
                .map(|(_, key)| key.clone())
                .collect()
        }
    }

    struct Store(Arc<Keychain>);

    struct Cred(Arc<Keychain>, (String, String));

    impl CredentialStoreApi for Store {
        fn vendor(&self) -> String {
            "test".into()
        }
        fn id(&self) -> String {
            "test".into()
        }
        fn build(
            &self,
            service: &str,
            user: &str,
            _: Option<&HashMap<&str, &str>>,
        ) -> keyring_core::Result<Entry> {
            let cred = Cred(self.0.clone(), (service.to_owned(), user.to_owned()));
            Ok(Entry::new_with_credential(Arc::new(cred)))
        }
        fn search(&self, spec: &HashMap<&str, &str>) -> keyring_core::Result<Vec<Entry>> {
            self.0.searches.fetch_add(1, Ordering::SeqCst);
            if self.0.fail_search.load(Ordering::SeqCst) {
                return Err(Error::PlatformFailure("search failed".into()));
            }
            if self.0.check().is_err() {
                return Ok(Vec::new());
            }
            let map = self.0.map.lock().unwrap();
            map.keys()
                .filter(|(service, _)| spec.get("service") == Some(&service.as_str()))
                .map(|(service, user)| self.build(service, user, None))
                .collect()
        }
        fn as_any(&self) -> &dyn Any {
            self
        }
    }

    impl CredentialApi for Cred {
        fn set_secret(&self, secret: &[u8]) -> keyring_core::Result<()> {
            self.0.check()?;
            self.0.note("set", &self.1.1);
            let mut map = self.0.map.lock().unwrap();
            map.insert(self.1.clone(), secret.to_vec());
            Ok(())
        }
        fn get_secret(&self) -> keyring_core::Result<Vec<u8>> {
            self.0.check()?;
            let map = self.0.map.lock().unwrap();
            map.get(&self.1).cloned().ok_or(Error::NoEntry)
        }
        fn delete_credential(&self) -> keyring_core::Result<()> {
            self.0.check()?;
            self.0.note("delete", &self.1.1);
            let gone = self.0.map.lock().unwrap().remove(&self.1);
            gone.map(|_| ()).ok_or(Error::NoEntry)
        }
        fn get_credential(&self) -> keyring_core::Result<Option<Arc<Credential>>> {
            self.get_secret().map(|_| None)
        }
        fn get_specifiers(&self) -> Option<(String, String)> {
            Some(self.1.clone())
        }
        fn as_any(&self) -> &dyn Any {
            self
        }
    }

    pub(crate) const OLD: [&str; 3] = [
        "rustket-e2e:old:u:pending_passphrase",
        "rustket-e2e:old:u:private_key",
        "rustket:old:u",
    ];

    /// A device with the leftovers of an earlier installation and an entry of
    /// another service.
    pub(crate) struct Device {
        base: PathBuf,
        pub(crate) keychain: Arc<Keychain>,
    }

    impl Device {
        pub(crate) fn new() -> Self {
            let keychain = Arc::new(Keychain::default());
            for key in OLD {
                keychain.put(SERVICE, key);
            }
            keychain.put("rustket.other", "rustket:old:u");
            Self {
                base: crate::test_dirs::base("first-start"),
                keychain,
            }
        }

        fn config_dir(&self) -> PathBuf {
            self.base.join("config")
        }

        fn app_over(&self, source: Source) -> Arc<Rustket> {
            let dir = |name: &str| self.base.join(name).to_string_lossy().into_owned();
            let dirs = HostDirs {
                config_dir: dir("config"),
                data_dir: dir("data"),
                cache_dir: dir("cache"),
            };
            Rustket::build(dirs, source).unwrap()
        }

        pub(crate) fn app(&self) -> Arc<Rustket> {
            let store = Arc::new(Store(self.keychain.clone()));
            self.app_over(Source::Host(KeyringStore::with_store(
                store,
                HashMap::new(),
            )))
        }

        fn lock(&self, on: bool) {
            self.keychain.locked.store(on, Ordering::SeqCst);
        }

        fn assert_untouched(&self) {
            assert_eq!(self.keychain.keys(), OLD);
            assert!(self.keychain.done.lock().unwrap().is_empty());
        }

        /// The other service's entry is there whatever happened.
        fn assert_keys(&self, keys: &[&str]) {
            assert_eq!(self.keychain.keys(), keys);
            let other = ("rustket.other".to_owned(), "rustket:old:u".to_owned());
            assert!(self.keychain.map.lock().unwrap().contains_key(&other));
        }
    }

    const LIMIT: Duration = Duration::from_secs(30);

    fn start(rk: &Arc<Rustket>) -> Result<(), FfiError> {
        runtime::runtime().unwrap().block_on(rk.start()).map(|_| ())
    }

    fn status(rk: &Arc<Rustket>) -> SecretsBackend {
        let rt = runtime::runtime().unwrap();
        rt.block_on(rk.secrets_status()).unwrap().backend
    }

    /// The duty as a restart would find it.
    fn saved_duty(rk: &Arc<Rustket>, dir: &Path) -> bool {
        assert!(rk.shared.config.flush(Duration::from_secs(10)));
        AppConfig::load(dir).unwrap().secret_leftovers_pending
    }

    /// Adds a server and returns it with its token's key. No actor runs.
    fn add_account(rk: &Arc<Rustket>) -> (ServerId, String) {
        let entry = ServerEntry::new("http://127.0.0.1:1", "Chat");
        let sid = rk.shared.config.edit(|c| c.add_server(entry)).unwrap();
        let key = secret_key(&sid, "u");
        (sid, key)
    }

    /// Writes as a login does: asks for the status first.
    fn write_token(rk: &Arc<Rustket>, key: &str) {
        status(rk);
        let _writing = rk.shared.secret_writes.blocking_lock();
        let store = rk.shared.secrets.store().unwrap();
        store.set(key, "T").unwrap();
    }

    #[test]
    fn a_first_start_deletes_the_leftovers_and_a_second_nothing() {
        let device = Device::new();
        let rk = device.app();
        rk.clean_first_start();
        rk.clean_first_start();
        start(&rk).unwrap();
        device.assert_keys(&[]);
        assert!(!saved_duty(&rk, &device.config_dir()));
        let (_, key) = add_account(&rk);
        write_token(&rk, &key);
        start(&rk).unwrap();
        assert_eq!(status(&rk), SecretsBackend::Platform);
        assert_eq!(device.keychain.searches.load(Ordering::SeqCst), 1);
        assert!(rk.shared.config.flush(Duration::from_secs(10)));
        drop(rk);

        let rk = device.app();
        rk.clean_first_start();
        start(&rk).unwrap();
        device.assert_keys(&[&key]);
        assert_eq!(device.keychain.searches.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn without_the_call_nothing_goes() {
        let device = Device::new();
        let rk = device.app();
        start(&rk).unwrap();
        // Too late.
        rk.clean_first_start();
        start(&rk).unwrap();
        status(&rk);
        device.assert_untouched();
        assert!(!is_pending(&rk.shared));
        assert_eq!(device.keychain.searches.load(Ordering::SeqCst), 0);
        assert!(!device.config_dir().join("config.toml").exists());
    }

    #[test]
    fn a_config_that_is_broken_or_unreadable_is_no_first_start() {
        let file = |name: &str, text: &str| {
            let device = Device::new();
            std::fs::create_dir_all(device.config_dir()).unwrap();
            std::fs::write(device.config_dir().join(name), text).unwrap();
            device
        };
        for device in [
            file("config.toml", "not [toml"),
            file("config.toml", ""),
            file("config.toml.broken-1", "x"),
        ] {
            // The second start finds what the first left.
            for _ in 0..2 {
                let rk = device.app();
                rk.clean_first_start();
                start(&rk).unwrap();
                device.assert_untouched();
                assert!(!is_pending(&rk.shared));
            }
        }
        // It cannot be read: the start fails, as without the call.
        let device = Device::new();
        std::fs::create_dir_all(device.config_dir().join("config.toml")).unwrap();
        let rk = device.app();
        rk.clean_first_start();
        assert!(start(&rk).is_err());
        status(&rk);
        device.assert_untouched();
    }

    /// The device is locked at the start and an account signs in meanwhile:
    /// its secrets move into the keychain after the leftovers have gone.
    #[test]
    fn a_keychain_that_comes_late_is_cleaned_before_the_first_write() {
        let device = Device::new();
        device.lock(true);
        let rk = device.app();
        rk.clean_first_start();
        start(&rk).unwrap();
        assert_eq!(status(&rk), SecretsBackend::Memory);
        assert!(saved_duty(&rk, &device.config_dir()));
        let (_, key) = add_account(&rk);
        write_token(&rk, &key);
        assert_eq!(status(&rk), SecretsBackend::Memory);
        // The locked keychain's search would have said "nothing there".
        assert_eq!(device.keychain.searches.load(Ordering::SeqCst), 0);
        device.assert_untouched();

        device.lock(false);
        assert_eq!(status(&rk), SecretsBackend::Platform);
        device.assert_keys(&[&key]);
        let mut done = device.keychain.done.lock().unwrap().clone();
        assert_eq!(done.pop(), Some(format!("set {key}")));
        assert_eq!(done, OLD.map(|k| format!("delete {k}")));
        let store = rk.shared.secrets.store().unwrap();
        assert_eq!(store.get(&key).unwrap().as_deref(), Some("T"));
        assert!(!saved_duty(&rk, &device.config_dir()));
    }

    /// The process ends while the device is locked, with an account and the
    /// terms' acceptance in the config; the next one does it uncalled.
    #[test]
    fn the_duty_outlives_the_process() {
        let device = Device::new();
        device.lock(true);
        let rk = device.app();
        rk.clean_first_start();
        start(&rk).unwrap();
        let rt = runtime::runtime().unwrap();
        rt.block_on(rk.accept_terms()).unwrap();
        let (sid, key) = add_account(&rk);
        write_token(&rk, &key);
        assert!(rk.shared.config.flush(Duration::from_secs(10)));
        drop(rk);
        device.assert_untouched();
        // As if this account's token had reached the keychain before.
        device.keychain.put(SERVICE, &key);

        device.lock(false);
        let rk = device.app();
        start(&rk).unwrap();
        device.assert_keys(&[&key]);
        assert!(!rk.terms_pending());
        assert!(rk.account(sid.as_str().to_owned()).is_ok());
        assert!(!saved_duty(&rk, &device.config_dir()));
    }

    /// The keychain works but cannot be searched: the start goes on and the
    /// platform store is used; a later attempt spares the token written
    /// meanwhile.
    #[test]
    fn a_failed_deletion_is_tried_again_and_spares_a_new_token() {
        let device = Device::new();
        device.keychain.fail_search.store(true, Ordering::SeqCst);
        let rk = device.app();
        rk.clean_first_start();
        start(&rk).unwrap();
        assert!(saved_duty(&rk, &device.config_dir()));
        let (_, key) = add_account(&rk);
        write_token(&rk, &key);
        assert_eq!(status(&rk), SecretsBackend::Platform);
        assert_eq!(device.keychain.keys().len(), OLD.len() + 1);
        device.keychain.fail_search.store(false, Ordering::SeqCst);
        assert_eq!(status(&rk), SecretsBackend::Platform);
        device.assert_keys(&[&key]);
        assert!(!saved_duty(&rk, &device.config_dir()));
    }

    /// The deletion waits for a write in progress and reads the servers to
    /// spare after it.
    #[test]
    fn the_deletion_waits_for_a_write() {
        let device = Device::new();
        let rk = device.app();
        let rt = runtime::runtime().unwrap();
        rt.block_on(rk.shared.config.load()).unwrap();
        rt.block_on(rk.shared.secrets.status()).unwrap();
        let duty = |c: &mut AppConfig| c.secret_leftovers_pending = true;
        rk.shared.config.edit(duty).unwrap();
        let writing = rk.shared.secret_writes.clone().blocking_lock_owned();
        let app = rk.clone();
        let asked = rt.spawn(async move { app.secrets_status().await });
        // Time for the deletion to start wrongly.
        std::thread::sleep(Duration::from_millis(100));
        device.assert_untouched();
        let (_, key) = add_account(&rk);
        let store = rk.shared.secrets.store().unwrap();
        store.set(&key, "T").unwrap();
        drop(writing);
        rt.block_on(asked).unwrap().unwrap();
        device.assert_keys(&[&key]);
    }

    /// The `Rustket` goes while the deletion waits for the lock: another one
    /// over the same directories may have signed in since, so nothing goes.
    #[test]
    fn a_deletion_that_outlives_its_app_deletes_nothing() {
        let device = Device::new();
        let rk = device.app();
        let rt = runtime::runtime().unwrap();
        rk.clean_first_start();
        rt.block_on(rk.shared.config.load()).unwrap();
        // The state outlives the object, as while a task still holds it.
        let shared = rk.shared.clone();
        let writing = shared.secret_writes.clone().blocking_lock_owned();
        let secrets = shared.secrets.clone();
        let asked = rt.spawn(async move { secrets.status().await });
        drop(rk);
        drop(writing);
        let ended = rt.block_on(async { tokio::time::timeout(LIMIT, asked).await });
        ended.expect("the status job hangs").unwrap().unwrap();
        device.assert_untouched();
        assert!(is_pending(&shared));
    }

    /// A host store cannot list and memory has no platform store: nothing
    /// happens and nothing stays pending.
    #[test]
    fn a_store_that_cannot_list_is_left_alone() {
        let device = Device::new();
        let host = Arc::new(crate::secrets::tests::TestStore::default());
        let entry = (SERVICE.to_owned(), OLD[0].to_owned());
        host.map.lock().unwrap().insert(entry.clone(), Vec::new());
        let rk = device.app_over(Source::host(host.clone()));
        rk.clean_first_start();
        start(&rk).unwrap();
        assert_eq!(status(&rk), SecretsBackend::Platform);
        assert!(host.map.lock().unwrap().contains_key(&entry));
        assert!(!saved_duty(&rk, &device.config_dir()));

        let device = Device::new();
        let rk = device.app_over(Source::Memory);
        rk.clean_first_start();
        start(&rk).unwrap();
        assert_eq!(status(&rk), SecretsBackend::Memory);
        assert!(!saved_duty(&rk, &device.config_dir()));
    }
}
