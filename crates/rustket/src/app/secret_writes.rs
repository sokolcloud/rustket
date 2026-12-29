//! Token writes and purges of the secret store, one at a time and in the
//! order they were asked for.
//!
//! Run side by side, a purge that read its keys before a login could delete
//! the token that login just wrote, and a token write that lands after the
//! account signed out would leave a token nothing marks for deletion. So the
//! next operation starts only when the running one reported back
//! (`Message::TokenStored`, `Message::SecretsPurged`,
//! `Message::ProxyPasswordStored`); a purge reads the keys
//! when it starts; a token write is skipped when its server signed out or
//! logged in again after the login. The facade does the same with an async
//! lock (`rustket-ffi`, `AppShared::secret_writes`).
//!
//! Every task these functions return must run: until an operation reports
//! back, no other token write or purge starts.

use std::collections::{HashMap, VecDeque};

use iced::Task;
use rustket_core::ServerId;
use rustket_core::accounts::{SecretPurge, purge_secrets};
use rustket_core::secrets::{SecretBackend, SecretStore as _};

use super::App;
use crate::message::Message;
use crate::proxy::{Kept, SECRET_KEY};

#[derive(Default)]
pub(crate) struct SecretWrites {
    /// An operation runs: its message ends it.
    running: bool,
    queue: VecDeque<Op>,
    /// Sign-outs and logins per server so far.
    generations: HashMap<ServerId, u64>,
}

enum Op {
    /// Deletes `AppConfig::pending_secret_deletions` as they are when it
    /// starts.
    Purge,
    Token(TokenWrite),
    /// Stores the proxy's password as it is when this starts; one that went meanwhile is
    /// [`Op::Purge`]'s.
    Proxy,
}

/// The token of a login, to store. No `Debug`: it carries the token.
struct TokenWrite {
    sid: ServerId,
    key: String,
    token: String,
    /// The server's generation at the login.
    generation: u64,
}

impl SecretWrites {
    fn generation(&self, sid: &ServerId) -> u64 {
        self.generations.get(sid).copied().unwrap_or(0)
    }

    /// Whether the proxy's password is to be stored after the running operation.
    pub(super) fn proxy_waits(&self) -> bool {
        self.queue.iter().any(|op| matches!(op, Op::Proxy))
    }

    /// Whether an operation runs or waits.
    #[cfg(test)]
    pub(crate) fn idle(&self) -> bool {
        !self.running && self.queue.is_empty()
    }
}

impl App {
    /// Deletes the secrets of signed-out accounts
    /// (`AppConfig::pending_secret_deletions`) from the secret store, after
    /// the operations asked for before; one purge waiting is enough.
    pub(super) fn purge_pending_secrets(&mut self) -> Task<Message> {
        if !matches!(self.secret_writes.queue.back(), Some(Op::Purge)) {
            self.secret_writes.queue.push_back(Op::Purge);
        }
        self.next_secret_write()
    }

    /// Stores the token of a login of `sid` under `key`, after the
    /// operations asked for before; skipped if `sid` signs out or logs in
    /// again first ([`Self::supersede_token_writes`]).
    pub(super) fn store_token(
        &mut self,
        sid: &ServerId,
        key: String,
        token: String,
    ) -> Task<Message> {
        let generation = self.secret_writes.generation(sid);
        self.secret_writes.queue.push_back(Op::Token(TokenWrite {
            sid: sid.clone(),
            key,
            token,
            generation,
        }));
        self.next_secret_write()
    }

    /// Stores the proxy's password, once the store is open.
    pub(super) fn store_proxy_password(&mut self) -> Task<Message> {
        self.proxy.kept = Kept::Waiting;
        if self.secrets.is_none() {
            return Task::none();
        }
        self.secret_writes.queue.push_back(Op::Proxy);
        self.next_secret_write()
    }

    /// `sid` signed out or logged in again: a token write of an earlier
    /// login that has not started stores nothing.
    pub(super) fn supersede_token_writes(&mut self, sid: &ServerId) {
        *self
            .secret_writes
            .generations
            .entry(sid.clone())
            .or_default() += 1;
    }

    /// The running operation reported back: the next one starts.
    pub(super) fn secret_write_done(&mut self) -> Task<Message> {
        self.secret_writes.running = false;
        self.next_secret_write()
    }

    fn next_secret_write(&mut self) -> Task<Message> {
        while !self.secret_writes.running {
            let Some(op) = self.secret_writes.queue.pop_front() else {
                break;
            };
            let task = match op {
                Op::Purge => self.purge_task(),
                Op::Proxy => self.proxy.saved.secret().cloned().map(|secret| {
                    self.secret_task(move |st| secret.store(st))
                        .map(Message::ProxyPasswordStored)
                }),
                Op::Token(w) if self.secret_writes.generation(&w.sid) != w.generation => {
                    tracing::debug!(server = %w.sid, "token write superseded before it ran");
                    None
                }
                Op::Token(TokenWrite {
                    sid, key, token, ..
                }) => Some(
                    self.secret_task(move |st| st.set(&key, &token).map_err(|e| e.to_string()))
                        .map(move |r| Message::TokenStored(sid.clone(), r)),
                ),
            };
            if let Some(task) = task {
                self.secret_writes.running = true;
                return task;
            }
        }
        Task::none()
    }

    /// The purge of the keys pending now, but for a token whose server is
    /// still to be told of it; `None` when there is nothing to
    /// delete or no store yet. While the keyring is locked, not of those it
    /// missed before (`app::keyring`).
    fn purge_task(&mut self) -> Option<Task<Message>> {
        let mut keys = self.config.pending_secret_deletions.clone();
        let store = self.secrets.clone()?;
        let durable = self.secret_backend == Some(SecretBackend::Keyring);
        if durable {
            // Their tokens are still to be read, and their servers told. The
            // file has none of these: what it holds is of a newer sign-in.
            let unread: Vec<_> = self.keyring.left_keys().collect();
            keys.retain(|key| !unread.contains(key));
        }
        let reading: Vec<_> = self.keyring.reading_keys().collect();
        keys.retain(|key| !reading.contains(key));
        // In memory is the new password; the old one is where only the keyring can delete it.
        if self.secret_backend.is_some_and(SecretBackend::is_memory)
            && self.proxy.saved.secret().is_some()
        {
            keys.retain(|key| key != SECRET_KEY);
        }
        if keys.is_empty() {
            return None;
        }
        // A token to revoke is written down before the account's own copy goes.
        let own_copies = self.owed_copies();
        let (before, after) = (self.may_ask_store(true), self.may_ask_store(true));
        let missed_before = self.keyring.missed().to_vec();
        Some(Task::perform(
            async move {
                let own_copies = own_copies.await;
                keys.retain(|key| !own_copies.contains(key));
                let open = before.await;
                let (skipped, keys): (Vec<_>, Vec<_>) = keys
                    .into_iter()
                    .partition(|key| !open && missed_before.contains(key));
                if keys.is_empty() {
                    return (SecretPurge::default(), skipped);
                }
                let asked = keys.clone();
                let purge = move || {
                    let purge = purge_secrets(store.as_ref(), &keys, durable);
                    (purge, store.misses_keyring())
                };
                let (mut purge, misses) =
                    tokio::task::spawn_blocking(purge)
                        .await
                        .unwrap_or_else(|e| {
                            let error = Some(e.to_string());
                            let cleared = Vec::new();
                            (SecretPurge { cleared, error }, false)
                        });
                if misses {
                    // The keyring this store stands in for may have them.
                    return (purge, asked);
                }
                if open && after.await {
                    return (purge, Vec::new());
                }
                // A locked keyring whose dialog was closed says that there is
                // no entry.
                purge.cleared.clear();
                (purge, [skipped, asked].concat())
            },
            |(p, missed)| Message::SecretsPurged(p.cleared, p.error, missed),
        ))
    }

    /// After every update: what this installation has still to delete stays on
    /// its list, however long the program runs.
    pub(super) fn renew_deletions(&mut self) -> Task<Message> {
        if self.config.renew_deletions(chrono::Utc::now().timestamp()) {
            self.save_config_unasked()
        } else {
            Task::none()
        }
    }
}
