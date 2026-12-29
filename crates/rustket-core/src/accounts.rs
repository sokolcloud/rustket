//! Account secrets: the keys a sign-out deletes, purging them from the
//! secret store, reading the saved tokens at start, and what a saved account
//! starts with.

use std::collections::BTreeMap;

use rocketchat::Credentials;

use crate::ServerId;
use crate::config::AppConfig;
use crate::e2e::{pending_passphrase_secret, private_key_secret};
use crate::secrets::{SecretError, SecretStore, secret_key};

/// Deletes a store that gives no access failed in a row, after which a purge
/// stops: a blocked keyring makes every further call wait for its timeout.
/// An entry that fails by itself stops nothing.
pub const MAX_PURGE_FAILURES: usize = 3;

/// The secrets a sign-out of `user_id` on `sid` deletes: the auth token and
/// the E2E private key.
pub fn account_secret_keys(sid: &ServerId, user_id: &str) -> [String; 2] {
    [secret_key(sid, user_id), private_key_secret(sid, user_id)]
}

/// The stored generated E2E passphrase of `user_id` on `sid` that the user
/// has not saved yet. Not one of [`account_secret_keys`]: an explicit
/// sign-out deletes it with the E2E secrets, a sign-out the user did not
/// choose keeps it (it is the only copy).
pub fn account_e2e_pending_key(sid: &ServerId, user_id: &str) -> String {
    pending_passphrase_secret(sid, user_id)
}

/// Outcome of [`purge_secrets`].
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SecretPurge {
    /// Keys that need no further delete.
    pub cleared: Vec<String>,
    /// The first failure, and how many of the keys are left.
    pub error: Option<String>,
}

/// Deletes `keys` from `store` (blocking). `durable`: the store is the
/// keyring, so a deleted key is gone for good; with a fallback store the
/// keyring may still hold a copy that is unreachable now, and the key stays
/// pending.
pub fn purge_secrets(store: &dyn SecretStore, keys: &[String], durable: bool) -> SecretPurge {
    let mut out = SecretPurge::default();
    let (mut deleted, mut blocked) = (0, 0);
    for key in keys {
        match store.delete(key) {
            Ok(()) => {
                deleted += 1;
                blocked = 0;
                if durable {
                    out.cleared.push(key.clone());
                }
            }
            Err(e) => {
                tracing::warn!(error = %e, "cannot delete a secret of a signed-out account");
                out.error.get_or_insert_with(|| e.to_string());
                match e {
                    SecretError::Timeout | SecretError::NoStorageAccess(_) => blocked += 1,
                    _ => blocked = 0,
                }
                if blocked >= MAX_PURGE_FAILURES {
                    break;
                }
            }
        }
    }
    if let Some(e) = &mut out.error {
        e.push_str(&format!(
            " ({} of {} left)",
            keys.len() - deleted,
            keys.len()
        ));
    }
    out
}

/// What the store says about a saved token. No `Debug`: it carries the token.
#[derive(Clone)]
pub enum SavedToken {
    Found(String),
    Missing,
    /// The store did not answer, or the keyring that may hold it could not be
    /// opened.
    Unreadable {
        timed_out: bool,
    },
}

/// Reads the token of `uid` on `sid` (blocking).
pub fn read_token(store: &dyn SecretStore, sid: &ServerId, uid: &str) -> SavedToken {
    match store.get(&secret_key(sid, uid)) {
        Ok(Some(token)) => SavedToken::Found(token),
        Ok(None) if store.misses_keyring() => SavedToken::Unreadable { timed_out: false },
        Ok(None) => SavedToken::Missing,
        Err(e) => {
            tracing::warn!(error = %e, "cannot read token");
            SavedToken::Unreadable {
                timed_out: matches!(e, SecretError::Timeout),
            }
        }
    }
}

/// The tokens read by [`read_tokens`].
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SavedTokens {
    /// Every server asked for, in the order asked.
    pub tokens: Vec<(ServerId, Option<String>)>,
    /// Those of [`SavedToken::Unreadable`].
    pub unreadable: Vec<ServerId>,
    /// One of them took too long: it may wait for the person's answer.
    pub timed_out: bool,
}

/// Reads the token of every `(server, user id)` in `wanted` (blocking).
pub fn read_tokens(store: &dyn SecretStore, wanted: Vec<(ServerId, String)>) -> SavedTokens {
    let mut out = SavedTokens::default();
    for (sid, uid) in wanted {
        let token = match read_token(store, &sid, &uid) {
            SavedToken::Found(token) => Some(token),
            SavedToken::Missing => None,
            SavedToken::Unreadable { timed_out } => {
                out.timed_out |= timed_out;
                out.unreadable.push(sid.clone());
                None
            }
        };
        out.tokens.push((sid, token));
    }
    out
}

/// Whether the account `uid` of `sid` has a saved sign-in, as far as the
/// config knows: it did not sign out.
pub fn has_saved_sign_in(config: &AppConfig, sid: &ServerId, uid: &str) -> bool {
    config
        .server(sid)
        .is_some_and(|e| e.user_id.as_deref() == Some(uid))
        && !is_signed_out(config, sid, uid)
        && !config.is_noted_without_token(sid, uid)
}

/// Whether the account `uid` of `sid` signed out here: a token of it that is
/// still found is no login. An older Rustket leaves `signed_out` standing when it
/// signs in, so whoever used one in between signs in once more.
pub fn is_signed_out(config: &AppConfig, sid: &ServerId, uid: &str) -> bool {
    config.is_marked_signed_out(sid, uid)
        || config.is_secret_deletion_pending(&secret_key(sid, uid))
}

/// A token of a signed-out account (its delete did not reach this store) is
/// not a login: drops those of [`is_signed_out`].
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
                .is_some_and(|uid| is_signed_out(config, &sid, uid));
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
    /// Its token is saved where nothing can be read now: wait for the store.
    Wait,
    ShowLogin,
}

/// The token read for [`Restore::ReadToken`]: `creds` is a login only when
/// it belongs to `uid` and the account did not sign out
/// ([`is_signed_out`], as [`drop_signed_out`] checks at start).
pub fn late_token(
    config: &AppConfig,
    sid: &ServerId,
    uid: &str,
    creds: Option<Credentials>,
) -> Option<Credentials> {
    let signed_out = is_signed_out(config, sid, uid);
    creds.filter(|c| !signed_out && c.user_id == uid)
}

/// Decides how server `sid` with the saved user id `uid` starts, given the
/// `tokens` read at start and the accounts whose saved one was `unreadable`.
pub fn restore(
    uid: Option<String>,
    tokens: &BTreeMap<ServerId, Option<String>>,
    unreadable: &[ServerId],
    sid: &ServerId,
) -> Restore {
    let token = tokens.get(sid).cloned().flatten();
    match (uid, token) {
        (Some(uid), Some(token)) => Restore::SignIn(Credentials::new(uid, token)),
        (Some(_), None) if unreadable.contains(sid) => Restore::Wait,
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
    use crate::secrets::MemoryStore;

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
            Err(SecretError::Timeout)
        }
    }

    /// The pending passphrase's name is the one the manager writes, and the
    /// sign-out's keys stay the token and the private key.
    #[test]
    fn pending_passphrase_key_is_the_managers() {
        let sid = ServerId("srv".into());
        assert_eq!(
            account_e2e_pending_key(&sid, "u1"),
            "rustket-e2e:srv:u1:pending_passphrase"
        );
        let keys = account_secret_keys(&sid, "u1");
        assert!(!keys.contains(&account_e2e_pending_key(&sid, "u1")));
        assert_eq!(keys[1], "rustket-e2e:srv:u1:private_key");
    }

    #[test]
    fn failed_deletes_are_reported_and_clear_nothing() {
        let store = FailingStore {
            deletes: AtomicUsize::new(0),
        };
        let keys: Vec<String> = (0..10).map(|i| format!("k{i}")).collect();
        let p = purge_secrets(&store, &keys, true);
        assert!(p.cleared.is_empty());
        assert!(p.error.unwrap().ends_with("(10 of 10 left)"));
        assert_eq!(store.deletes.load(Ordering::SeqCst), MAX_PURGE_FAILURES);
    }

    /// The entries after one that cannot be deleted go all the same, and the
    /// error says how many stay.
    #[test]
    fn one_bad_entry_does_not_stop_the_purge() {
        struct BadEntries(MemoryStore);
        impl SecretStore for BadEntries {
            fn get(&self, key: &str) -> Result<Option<String>, SecretError> {
                self.0.get(key)
            }
            fn set(&self, key: &str, value: &str) -> Result<(), SecretError> {
                self.0.set(key, value)
            }
            fn delete(&self, key: &str) -> Result<(), SecretError> {
                if key.starts_with("bad") {
                    return Err(SecretError::Keyring("ambiguous".into()));
                }
                self.0.delete(key)
            }
        }
        let store = BadEntries(MemoryStore::new());
        let keys: Vec<String> = ["bad1", "bad2", "bad3", "bad4", "k1", "k2"]
            .map(String::from)
            .to_vec();
        for k in &keys {
            store.set(k, "v").unwrap();
        }
        let p = purge_secrets(&store, &keys, true);
        assert_eq!(p.cleared, ["k1", "k2"]);
        assert_eq!(store.get("k1").unwrap(), None);
        let error = p.error.unwrap();
        assert!(error.ends_with("(4 of 6 left)"), "{error}");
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

    /// A failed read is no missing token; the other servers keep theirs, in
    /// the order asked.
    #[test]
    fn read_tokens_tells_a_failed_read_from_a_missing_token() {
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
        assert_eq!(
            got.tokens,
            [(a, Some("T1".into())), (b.clone(), None), (c, None)]
        );
        assert_eq!(got.unreadable, [b]);
    }

    /// Behind a keyring that could not be opened every absent token may be
    /// there.
    #[test]
    fn an_absent_token_may_be_in_the_keyring_that_is_missed() {
        struct Fallback(MemoryStore);
        impl SecretStore for Fallback {
            fn get(&self, key: &str) -> Result<Option<String>, SecretError> {
                self.0.get(key)
            }
            fn set(&self, key: &str, value: &str) -> Result<(), SecretError> {
                self.0.set(key, value)
            }
            fn delete(&self, key: &str) -> Result<(), SecretError> {
                self.0.delete(key)
            }
            fn misses_keyring(&self) -> bool {
                true
            }
        }
        let (a, b) = (ServerId("a".into()), ServerId("b".into()));
        let store = Fallback(MemoryStore::new());
        store.set(&secret_key(&a, "U1"), "T1").unwrap();
        let wanted = vec![(a.clone(), "U1".into()), (b.clone(), "U2".into())];
        let got = read_tokens(&std::sync::Arc::new(store), wanted.clone());
        assert_eq!(got.tokens, [(a, Some("T1".into())), (b.clone(), None)]);
        assert_eq!(got.unreadable, [b]);
        assert!(
            read_tokens(&MemoryStore::new(), wanted)
                .unreadable
                .is_empty()
        );
    }

    #[test]
    fn a_signed_out_account_has_no_saved_sign_in() {
        let (mut config, sid) = config_with(Some("U1"));
        assert!(has_saved_sign_in(&config, &sid, "U1"));
        assert!(!has_saved_sign_in(&config, &sid, "U2"));
        config.mark_secret_deletion(&secret_key(&sid, "U1"));
        assert!(!has_saved_sign_in(&config, &sid, "U1"));
        config.clear_secret_deletions(&[secret_key(&sid, "U1")]);
        config.mark_signed_out(&sid, "U1", 1);
        assert!(has_saved_sign_in(&config, &sid, "U1"), "no id: no mark");
        config.installation = Some("here".into());
        config.mark_signed_out(&sid, "U1", 1);
        assert!(!has_saved_sign_in(&config, &sid, "U1"));
        config.signed_in(&sid);
        assert!(has_saved_sign_in(&config, &sid, "U1"));
        // The keyring has none: no login to wait for, and none that ended.
        assert!(config.note_no_token(&sid, "U1", 1) && !config.note_no_token(&sid, "U1", 2));
        assert!(!has_saved_sign_in(&config, &sid, "U1") && !is_signed_out(&config, &sid, "U1"));
        assert!(config.token_found(&sid) && has_saved_sign_in(&config, &sid, "U1"));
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
            restore(Some("U1".into()), &read, &[], &sid),
            Restore::SignIn(Credentials::new("U1", "T1"))
        );
        // Read at start, no token: the login screen.
        assert_eq!(
            restore(Some("U1".into()), &missing, &[], &sid),
            Restore::ShowLogin
        );
        // The token may be there, the store did not say.
        let locked = [sid.clone()];
        assert_eq!(
            restore(Some("U1".into()), &missing, &locked, &sid),
            Restore::Wait
        );
        assert_eq!(restore(None, &missing, &locked, &sid), Restore::ShowLogin);
        // Not read at start: read it now.
        assert_eq!(
            restore(Some("U1".into()), &unread, &[], &sid),
            Restore::ReadToken("U1".into())
        );
        // No saved account: the login screen, whatever was read.
        assert_eq!(restore(None, &read, &[], &sid), Restore::ShowLogin);
        assert_eq!(restore(None, &unread, &[], &sid), Restore::ShowLogin);
    }
}
