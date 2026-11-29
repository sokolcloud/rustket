//! Account secrets: the keys a sign-out deletes, purging them from the
//! secret store, reading the saved tokens at start, and what a saved account
//! starts with.

use std::collections::BTreeMap;

use rocketchat::Credentials;

use crate::ServerId;
use crate::config::AppConfig;
use crate::e2e::private_key_secret;
use crate::secrets::{SecretStore, secret_key};

/// Failed deletes after which a purge stops (a blocked keyring makes every
/// further call wait for its timeout).
pub const MAX_PURGE_FAILURES: usize = 3;

/// The secrets a sign-out of `user_id` on `sid` deletes: the auth token and
/// the E2E private key.
pub fn account_secret_keys(sid: &ServerId, user_id: &str) -> [String; 2] {
    [secret_key(sid, user_id), private_key_secret(sid, user_id)]
}

/// Outcome of [`purge_secrets`].
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SecretPurge {
    /// Keys that need no further delete.
    pub cleared: Vec<String>,
    /// The first failure.
    pub error: Option<String>,
}

/// Deletes `keys` from `store` (blocking). `durable`: the store is the
/// keyring, so a deleted key is gone for good; with a fallback store the
/// keyring may still hold a copy that is unreachable now, and the key stays
/// pending.
pub fn purge_secrets(store: &dyn SecretStore, keys: &[String], durable: bool) -> SecretPurge {
    let mut out = SecretPurge::default();
    let mut failures = 0;
    for key in keys {
        match store.delete(key) {
            Ok(()) if durable => out.cleared.push(key.clone()),
            Ok(()) => {}
            Err(e) => {
                tracing::warn!(error = %e, "cannot delete a secret of a signed-out account");
                out.error.get_or_insert_with(|| e.to_string());
                failures += 1;
                if failures >= MAX_PURGE_FAILURES {
                    break;
                }
            }
        }
    }
    out
}

/// Reads the token of every `(server, user id)` in `wanted` (blocking). A
/// token that cannot be read counts as missing.
pub fn read_tokens(
    store: &dyn SecretStore,
    wanted: Vec<(ServerId, String)>,
) -> Vec<(ServerId, Option<String>)> {
    wanted
        .into_iter()
        .map(|(sid, uid)| {
            let token = store.get(&secret_key(&sid, &uid)).unwrap_or_else(|e| {
                tracing::warn!(error = %e, "cannot read token");
                None
            });
            (sid, token)
        })
        .collect()
}

/// A token of a signed-out account (its delete did not reach this store) is
/// not a login: drops the tokens whose secret deletion is pending in `config`.
pub fn drop_signed_out(
    config: &AppConfig,
    tokens: Vec<(ServerId, Option<String>)>,
) -> BTreeMap<ServerId, Option<String>> {
    tokens
        .into_iter()
        .map(|(sid, token)| {
            let signed_out = config
                .server(&sid)
                .and_then(|e| e.user_id.as_deref())
                .is_some_and(|uid| config.is_secret_deletion_pending(&secret_key(&sid, uid)));
            (sid, token.filter(|_| !signed_out))
        })
        .collect()
}

/// What a saved account starts with ([`restore`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Restore {
    /// A user id and its token: sign in.
    SignIn(Credentials),
    /// Not read at start (suspended then): read the token of this user id now
    /// and pass it through [`late_token`].
    ReadToken(String),
    ShowLogin,
}

/// The token read for [`Restore::ReadToken`]: `creds` is a login only when
/// it belongs to `uid` and the account did not sign out meanwhile (a pending
/// deletion of its token, as [`drop_signed_out`] checks at start).
pub fn late_token(
    config: &AppConfig,
    sid: &ServerId,
    uid: &str,
    creds: Option<Credentials>,
) -> Option<Credentials> {
    let signed_out = config.is_secret_deletion_pending(&secret_key(sid, uid));
    creds.filter(|c| !signed_out && c.user_id == uid)
}

/// Decides how server `sid` with the saved user id `uid` starts, given the
/// `tokens` read at start.
pub fn restore(
    uid: Option<String>,
    tokens: &BTreeMap<ServerId, Option<String>>,
    sid: &ServerId,
) -> Restore {
    let token = tokens.get(sid).cloned().flatten();
    match (uid, token) {
        (Some(uid), Some(token)) => Restore::SignIn(Credentials::new(uid, token)),
        (Some(uid), None) if !tokens.contains_key(sid) => Restore::ReadToken(uid),
        _ => Restore::ShowLogin,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::config::ServerEntry;
    use crate::secrets::{MemoryStore, SecretError};

    struct FailingStore {
        deletes: AtomicUsize,
    }

    impl SecretStore for FailingStore {
        fn get(&self, _: &str) -> Result<Option<String>, SecretError> {
            Ok(None)
        }
        fn set(&self, _: &str, _: &str) -> Result<(), SecretError> {
            Ok(())
        }
        fn delete(&self, _: &str) -> Result<(), SecretError> {
            self.deletes.fetch_add(1, Ordering::SeqCst);
            Err(SecretError::Keyring("locked".into()))
        }
    }

    #[test]
    fn failed_deletes_are_reported_and_clear_nothing() {
        let store = FailingStore {
            deletes: AtomicUsize::new(0),
        };
        let keys: Vec<String> = (0..10).map(|i| format!("k{i}")).collect();
        let p = purge_secrets(&store, &keys, true);
        assert!(p.cleared.is_empty());
        assert!(p.error.is_some());
        assert_eq!(store.deletes.load(Ordering::SeqCst), MAX_PURGE_FAILURES);
    }

    /// Reads fail for one key only.
    struct UnreadableStore {
        inner: MemoryStore,
        broken: String,
    }

    impl SecretStore for UnreadableStore {
        fn get(&self, key: &str) -> Result<Option<String>, SecretError> {
            if key == self.broken {
                return Err(SecretError::Keyring("locked".into()));
            }
            self.inner.get(key)
        }
        fn set(&self, key: &str, value: &str) -> Result<(), SecretError> {
            self.inner.set(key, value)
        }
        fn delete(&self, key: &str) -> Result<(), SecretError> {
            self.inner.delete(key)
        }
    }

    /// A failed read is a missing token; the other servers keep theirs, in
    /// the order asked.
    #[test]
    fn read_tokens_treats_a_failed_read_as_missing() {
        let (a, b, c) = (
            ServerId("a".into()),
            ServerId("b".into()),
            ServerId("c".into()),
        );
        let store = UnreadableStore {
            inner: MemoryStore::new(),
            broken: secret_key(&b, "U2"),
        };
        store.set(&secret_key(&a, "U1"), "T1").unwrap();
        store.set(&secret_key(&b, "U2"), "T2").unwrap();
        let got = read_tokens(
            &store,
            vec![
                (a.clone(), "U1".into()),
                (b.clone(), "U2".into()),
                (c.clone(), "U3".into()),
            ],
        );
        assert_eq!(got, [(a, Some("T1".into())), (b, None), (c, None)]);
    }

    fn config_with(user: Option<&str>) -> (AppConfig, ServerId) {
        let mut config = AppConfig::default();
        let mut entry = ServerEntry::new("https://chat.example.org", "x");
        entry.user_id = user.map(str::to_owned);
        let sid = config.add_server(entry);
        (config, sid)
    }

    /// Only the token of the saved account whose deletion is pending goes.
    #[test]
    fn drop_signed_out_drops_only_pending_deletions() {
        let (mut config, sid) = config_with(Some("U1"));
        let unknown = ServerId("unknown".into());
        let tokens = vec![
            (sid.clone(), Some("T1".into())),
            (unknown.clone(), Some("T9".into())),
        ];
        let kept = drop_signed_out(&config, tokens.clone());
        assert_eq!(kept[&sid].as_deref(), Some("T1"));
        assert_eq!(kept[&unknown].as_deref(), Some("T9"));

        // Another account's pending deletion does not matter.
        config.mark_secret_deletion(&secret_key(&sid, "U2"));
        assert_eq!(
            drop_signed_out(&config, tokens.clone())[&sid].as_deref(),
            Some("T1")
        );

        config.mark_secret_deletion(&secret_key(&sid, "U1"));
        let kept = drop_signed_out(&config, tokens);
        assert!(kept.contains_key(&sid));
        assert_eq!(kept[&sid], None);
        assert_eq!(kept[&unknown].as_deref(), Some("T9"));
    }

    /// A token read later is a login only for its user id and only while
    /// that account's deletion is not pending.
    #[test]
    fn late_token_drops_signed_out_and_foreign_tokens() {
        let (mut config, sid) = config_with(Some("U1"));
        let creds = || Some(Credentials::new("U1", "T1"));

        assert_eq!(late_token(&config, &sid, "U1", creds()), creds());
        assert_eq!(late_token(&config, &sid, "U1", None), None);
        assert_eq!(late_token(&config, &sid, "U2", creds()), None);

        // Another account's pending deletion does not matter.
        config.mark_secret_deletion(&secret_key(&sid, "U2"));
        assert_eq!(late_token(&config, &sid, "U1", creds()), creds());

        config.mark_secret_deletion(&secret_key(&sid, "U1"));
        assert_eq!(late_token(&config, &sid, "U1", creds()), None);
    }

    #[test]
    fn restore_decides_how_an_account_starts() {
        let sid = ServerId("s".into());
        let read: BTreeMap<_, _> = [(sid.clone(), Some("T1".to_owned()))].into();
        let missing: BTreeMap<_, _> = [(sid.clone(), None)].into();
        let unread = BTreeMap::new();

        assert_eq!(
            restore(Some("U1".into()), &read, &sid),
            Restore::SignIn(Credentials::new("U1", "T1"))
        );
        // Read at start, no token: the login screen.
        assert_eq!(
            restore(Some("U1".into()), &missing, &sid),
            Restore::ShowLogin
        );
        // Not read at start: read it now.
        assert_eq!(
            restore(Some("U1".into()), &unread, &sid),
            Restore::ReadToken("U1".into())
        );
        // No saved account: the login screen, whatever was read.
        assert_eq!(restore(None, &read, &sid), Restore::ShowLogin);
        assert_eq!(restore(None, &unread, &sid), Restore::ShowLogin);
    }
}
