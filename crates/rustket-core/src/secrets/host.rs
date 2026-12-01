//! A `keyring-core` credential store over secret storage implemented by the
//! host application ([`HostSecrets`]), for platforms without a Rust store
//! (the Android Keystore, implemented in Kotlin).
//!
//! Each entry is its own credential: a missing entry is
//! [`keyring_core::Error::NoEntry`]; no modifiers are accepted.

use std::any::Any;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use keyring_core::api::{CredentialApi, CredentialStoreApi};
use keyring_core::{Credential, CredentialStore, Entry, Error};

/// Byte secrets keyed by service and user, stored by the host.
pub trait HostSecrets: Send + Sync + 'static {
    /// `None`: there is no entry.
    fn get(&self, service: &str, user: &str) -> Result<Option<Vec<u8>>, HostSecretError>;
    fn set(&self, service: &str, user: &str, value: &[u8]) -> Result<(), HostSecretError>;
    /// `false`: there was no entry.
    fn delete(&self, service: &str, user: &str) -> Result<bool, HostSecretError>;
}

/// Failure of a [`HostSecrets`] call. Messages never contain a secret value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HostSecretError {
    /// The storage cannot be used right now (locked device, keystore missing).
    #[error("secure storage unavailable: {0}")]
    Unavailable(String),
    #[error("secure storage failure: {0}")]
    Failure(String),
}

impl From<HostSecretError> for Error {
    fn from(e: HostSecretError) -> Self {
        match e {
            HostSecretError::Unavailable(_) => Error::NoStorageAccess(Box::new(e)),
            HostSecretError::Failure(_) => Error::PlatformFailure(Box::new(e)),
        }
    }
}

/// Distinguishes store instances in a process (see `CredentialStoreApi::id`).
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Credential store over a [`HostSecrets`].
pub struct HostStore {
    secrets: Arc<dyn HostSecrets>,
    id: u64,
}

impl std::fmt::Debug for HostStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostStore")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl HostStore {
    /// A store ready for [`super::KeyringStore::with_store`].
    pub fn credential_store(secrets: Arc<dyn HostSecrets>) -> Arc<CredentialStore> {
        Arc::new(Self {
            secrets,
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
        })
    }
}

impl CredentialStoreApi for HostStore {
    fn vendor(&self) -> String {
        "Rustket host store".into()
    }

    fn id(&self) -> String {
        format!("host-{}", self.id)
    }

    fn build(
        &self,
        service: &str,
        user: &str,
        modifiers: Option<&HashMap<&str, &str>>,
    ) -> keyring_core::Result<Entry> {
        if let Some(key) = modifiers.and_then(|m| m.keys().next()) {
            return Err(Error::Invalid(
                (*key).to_owned(),
                "the host store takes no modifiers".into(),
            ));
        }
        Ok(Entry::new_with_credential(Arc::new(HostCred {
            secrets: self.secrets.clone(),
            service: service.to_owned(),
            user: user.to_owned(),
        })))
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn debug_fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self, f)
    }
}

/// One `<service, user>` entry of a [`HostStore`].
struct HostCred {
    secrets: Arc<dyn HostSecrets>,
    service: String,
    user: String,
}

impl std::fmt::Debug for HostCred {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostCred")
            .field("service", &self.service)
            .field("user", &self.user)
            .finish_non_exhaustive()
    }
}

impl CredentialApi for HostCred {
    fn set_secret(&self, secret: &[u8]) -> keyring_core::Result<()> {
        Ok(self.secrets.set(&self.service, &self.user, secret)?)
    }

    fn get_secret(&self) -> keyring_core::Result<Vec<u8>> {
        self.secrets
            .get(&self.service, &self.user)?
            .ok_or(Error::NoEntry)
    }

    fn delete_credential(&self) -> keyring_core::Result<()> {
        if self.secrets.delete(&self.service, &self.user)? {
            Ok(())
        } else {
            Err(Error::NoEntry)
        }
    }

    fn get_credential(&self) -> keyring_core::Result<Option<Arc<Credential>>> {
        match self.secrets.get(&self.service, &self.user)? {
            Some(_) => Ok(None),
            None => Err(Error::NoEntry),
        }
    }

    fn get_specifiers(&self) -> Option<(String, String)> {
        Some((self.service.clone(), self.user.clone()))
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn debug_fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self, f)
    }
}

#[cfg(test)]
pub(super) mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    /// In-memory [`HostSecrets`]; `fail` makes every call return that error.
    #[derive(Default)]
    pub(in crate::secrets) struct MemorySecrets {
        pub map: Mutex<BTreeMap<(String, String), Vec<u8>>>,
        pub fail: Option<HostSecretError>,
    }

    impl MemorySecrets {
        pub fn failing(e: HostSecretError) -> Self {
            Self {
                fail: Some(e),
                ..Self::default()
            }
        }

        fn check(&self) -> Result<(), HostSecretError> {
            self.fail.clone().map_or(Ok(()), Err)
        }
    }

    impl HostSecrets for MemorySecrets {
        fn get(&self, service: &str, user: &str) -> Result<Option<Vec<u8>>, HostSecretError> {
            self.check()?;
            let map = self.map.lock().unwrap();
            Ok(map.get(&(service.to_owned(), user.to_owned())).cloned())
        }

        fn set(&self, service: &str, user: &str, value: &[u8]) -> Result<(), HostSecretError> {
            self.check()?;
            let mut map = self.map.lock().unwrap();
            map.insert((service.to_owned(), user.to_owned()), value.to_vec());
            Ok(())
        }

        fn delete(&self, service: &str, user: &str) -> Result<bool, HostSecretError> {
            self.check()?;
            let mut map = self.map.lock().unwrap();
            Ok(map.remove(&(service.to_owned(), user.to_owned())).is_some())
        }
    }

    fn store(secrets: MemorySecrets) -> Arc<CredentialStore> {
        HostStore::credential_store(Arc::new(secrets))
    }

    #[test]
    fn round_trip_and_missing_entries() {
        let store = store(MemorySecrets::default());
        let entry = store.build("svc", "user", None).unwrap();
        assert!(matches!(entry.get_secret(), Err(Error::NoEntry)));
        assert!(matches!(entry.get_credential(), Err(Error::NoEntry)));
        let bytes = [0u8, 255, 1, 128, 7];
        entry.set_secret(&bytes).unwrap();
        assert_eq!(entry.get_secret().unwrap(), bytes);
        // The entry is its own credential.
        let cred = entry.get_credential().unwrap();
        assert!(cred.get_specifiers().is_some());
        assert_eq!(
            entry.get_specifiers(),
            Some(("svc".to_owned(), "user".to_owned()))
        );
        // Another entry with the same specifiers sees the value.
        let again = store.build("svc", "user", Some(&HashMap::new())).unwrap();
        again.set_password("päss wörd").unwrap();
        assert_eq!(entry.get_password().unwrap(), "päss wörd");
        entry.delete_credential().unwrap();
        assert!(matches!(entry.delete_credential(), Err(Error::NoEntry)));
        assert!(matches!(again.get_password(), Err(Error::NoEntry)));
    }

    #[test]
    fn host_errors_map_to_keyring_errors() {
        let store_ = store(MemorySecrets::failing(HostSecretError::Unavailable(
            "device locked".into(),
        )));
        let entry = store_.build("svc", "user", None).unwrap();
        assert!(matches!(entry.get_secret(), Err(Error::NoStorageAccess(_))));
        assert!(matches!(
            entry.set_secret(b"x"),
            Err(Error::NoStorageAccess(_))
        ));
        assert!(matches!(
            entry.delete_credential(),
            Err(Error::NoStorageAccess(_))
        ));
        let store_ = store(MemorySecrets::failing(HostSecretError::Failure(
            "keystore error".into(),
        )));
        let entry = store_.build("svc", "user", None).unwrap();
        assert!(matches!(entry.get_secret(), Err(Error::PlatformFailure(_))));
        assert!(matches!(
            entry.get_credential(),
            Err(Error::PlatformFailure(_))
        ));
    }

    #[test]
    fn modifiers_are_rejected() {
        let store = store(MemorySecrets::default());
        let mods = HashMap::from([("access-policy", "after-first-unlock")]);
        assert!(matches!(
            store.build("svc", "user", Some(&mods)),
            Err(Error::Invalid(key, _)) if key == "access-policy"
        ));
    }

    #[test]
    fn debug_shows_no_value() {
        let store = store(MemorySecrets::default());
        let entry = store.build("svc", "user", None).unwrap();
        entry.set_password("secret-token-123").unwrap();
        let shown = format!("{entry:?}");
        assert!(shown.contains("svc") && shown.contains("user"), "{shown}");
        assert!(!shown.contains("secret-token-123"), "{shown}");
        assert!(!format!("{store:?}").contains("secret-token-123"));
    }
}
