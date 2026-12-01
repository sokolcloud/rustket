//! The iOS protected data store (Keychain) as a [`KeyringStore`].

use std::collections::HashMap;
use std::sync::Arc;

use apple_native_keyring_store::protected::Store;

use super::{KeyringStore, Result, kr_err};

/// The keyring over the protected data store, local to the device (not
/// iCloud-synchronized). The app and its notification extension must both use
/// this constructor with the same `access_group`, so that their items share one
/// policy: readable after the first unlock since boot (the extension reads the
/// token while the device is locked), never migrated to another device.
///
/// With `access_group` every item lives in that keychain access group (shared
/// with the extension); without one, or with an empty one, in the app's default
/// access group. The policy only applies when an item is created: an existing
/// item keeps the one it was created with, and an item in another group is not
/// found at all. Changing the policy or the group therefore needs a migration
/// (read every item, delete it, then set it again).
///
/// To check on a device: update an item created with the crate's default policy
/// (`when-unlocked`), then read it while the device is locked.
pub fn protected_keyring(access_group: Option<&str>) -> Result<KeyringStore> {
    let mut config = HashMap::new();
    if let Some(group) = access_group {
        config.insert("access-group", group);
    }
    let store: Arc<keyring_core::CredentialStore> =
        Store::new_with_configuration(&config).map_err(kr_err)?;
    let modifiers = HashMap::from([(
        "access-policy".to_owned(),
        "after-first-unlock-this-device-only".to_owned(),
    )]);
    Ok(KeyringStore::with_store(store, modifiers))
}
