//! Opening the secret store and the tokens read from it; the memory-only
//! preference (`UiPrefs::secrets_memory_only`) applied at runtime.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::i18n::t;
use iced::Task;
use rustket_core::ServerId;
use rustket_core::accounts::{
    Restore, account_secret_keys, drop_signed_out, is_signed_out, read_tokens, restore,
};
use rustket_core::config::TokenKind;
use rustket_core::e2e::E2E_SECRET_PREFIX;
use rustket_core::policy::LockedPref;
use rustket_core::secrets::{
    self, FilePolicy, MemoryStore, SecretBackend, SecretNotice, SecretStore, SwitchableStore,
};
use rustket_core::workspace::ConnectionState;
use rustket_ui::widget::BannerKind;

use super::{App, Modal, Screen, SecretsMode};
use crate::component::Nav;
use crate::message::{Go, Message, SecretsReady};

impl App {
    pub(super) fn secret_task(
        &self,
        op: impl FnOnce(&dyn SecretStore) -> Result<(), String> + Send + 'static,
    ) -> Task<Result<(), String>> {
        let Some(store) = self.secrets.clone() else {
            return Task::done(Err("secret store not ready".into()));
        };
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || op(store.as_ref()))
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()))
            },
            |r| r,
        )
    }

    pub(super) fn on_secrets_ready(&mut self, s: SecretsReady) -> Task<Message> {
        let backend = s.store.backend();
        self.secrets = Some(s.store.clone());
        self.secret_switch = Some(s.store);
        self.secret_backend = Some(backend);
        let mut tasks = Vec::new();
        let now = chrono::Utc::now().timestamp();
        if let Some((id, first)) = self.secret_switch.as_ref().and_then(|s| s.installation()) {
            self.config.set_installation(id, first, now);
            if first && !self.config.pending_secret_deletions.is_empty() {
                tasks.push(self.save_config_unasked());
            }
        }
        if self.config.drop_old_foreign(now) {
            tasks.push(self.save_config_unasked());
        }
        for n in &s.notices {
            tasks.push(self.toast(BannerKind::Warning, t!("app.secrets_notice"), n.clone()));
        }
        if backend == SecretBackend::MemoryForced {
            tasks.push(self.toast_with_action(
                BannerKind::Warning,
                t!("settings.secrets_keychain_title"),
                t!("settings.secrets_keychain_memory"),
                t!("app.keyring_file_action"),
                Message::Go(Go::Nav(Nav::SecretStoreSettings)),
            ));
        }
        // The preference changed while the store opened (a policy refresh):
        // the store follows it below.
        let moving = self.secrets_file_policy() != self.secrets_opened_with;
        // Memory by policy is the user's choice: the settings card shows it.
        // No warning for a file the store is about to leave.
        let leaving_file = moving && self.secrets_file_policy() != FilePolicy::Allowed;
        if backend == SecretBackend::File {
            if leaving_file {
                self.secrets_file_warning_deferred = true;
            } else {
                tasks.push(self.secrets_file_warning());
            }
        }
        // A token of a signed-out account (its delete did not reach this
        // store) is not a login. Decided now: the purge below may clear the
        // pending deletion before the accounts start. It is written down as
        // owed before that purge deletes it, which the start does not wait for.
        for (sid, token) in &s.tokens {
            let uid = self.config.server(sid).and_then(|e| e.user_id.clone());
            if let (Some(uid), Some(token)) = (uid, token)
                && is_signed_out(&self.config, sid, &uid)
            {
                tasks.push(self.end_signed_out(sid, &uid, token));
            }
        }
        for sid in &s.unreadable {
            if let Some(uid) = self.config.server(sid).and_then(|e| e.user_id.clone()) {
                self.leave_signed_out(sid, uid);
            }
        }
        tasks.push(crate::cache::sweep(self));
        self.keyring.refused_at_start(s.refused);
        let answered = s
            .tokens
            .iter()
            .filter(|(sid, _)| !s.unreadable.contains(sid));
        let answered = answered.map(|(sid, token)| (sid.clone(), token.is_some()));
        let answered = answered.collect();
        tasks.push(self.keyring_answered_at_start(answered));
        let tokens = drop_signed_out(&self.config, s.tokens);
        self.boot_tokens = Some(tokens);
        self.boot_unreadable = self.with_saved_sign_in(s.unreadable);
        if moving {
            tasks.push(self.apply_secrets_file_policy(self.config.ui.secrets_memory_only, false));
        }
        // Nobody asked for these now: they bring no question up.
        if backend == SecretBackend::Keyring {
            self.keyring
                .missed_deletions(self.config.pending_secret_deletions.clone());
        }
        tasks.push(self.purge_pending_secrets());
        // Before anything connects.
        tasks.push(self.on_proxy_password(s.proxy));
        self.keyring.proxy_waits = self.proxy.saved == crate::proxy::Saved::Unreadable;
        #[cfg(feature = "self-update")]
        tasks.push(crate::updater::app::boot(self));
        tasks.push(self.start_workspaces());
        Task::batch(tasks)
    }

    /// The saved `token` of `uid`, who signed out, was still found: it is to
    /// be deleted, and ended on its server unless signing out leaves it valid
    /// there (`App::logout`).
    pub(super) fn end_signed_out(
        &mut self,
        sid: &ServerId,
        uid: &str,
        token: &str,
    ) -> Task<Message> {
        for key in account_secret_keys(sid, uid) {
            self.config.mark_secret_deletion(&key);
        }
        let kind = self.config.server(sid).and_then(|e| e.token_kind);
        let owed = match kind {
            Some(TokenKind::Login) => self.owe_saved(sid, uid, token),
            _ => Task::none(),
        };
        Task::batch([owed, self.save_config_unasked()])
    }

    /// The warning that secrets are stored in an unencrypted file.
    fn secrets_file_warning(&mut self) -> Task<Message> {
        self.toast_with_action(
            BannerKind::Warning,
            t!("app.secrets_file_title"),
            t!("app.keyring_file"),
            t!("app.keyring_file_action"),
            Message::Go(Go::Nav(Nav::SecretStoreSettings)),
        )
    }

    /// Starts the saved accounts (sessions, login screens) and handles the
    /// queued links, once the secret store is open and the terms are
    /// accepted: from [`Self::on_secrets_ready`] or from accepting the
    /// terms, whichever comes last. The accounts start only once. Under a
    /// blocked policy every server is suspended, so none starts, and the
    /// links wait for the block to end.
    pub(super) fn start_workspaces(&mut self) -> Task<Message> {
        if !self.terms_accepted() {
            return Task::none();
        }
        let mut tasks = Vec::new();
        if let Some(tokens) = self.boot_tokens.take() {
            tasks.push(self.start_accounts(tokens));
        }
        tasks.push(self.handle_queued_links());
        tasks.push(self.apply_launch_at_login());
        Task::batch(tasks)
    }

    /// Handles the links that waited for the accounts to start, unless the
    /// accounts may not run yet ([`Self::accounts_live`]).
    pub(super) fn handle_queued_links(&mut self) -> Task<Message> {
        if !self.booted || !self.accounts_live() {
            return Task::none();
        }
        let links = std::mem::take(&mut self.queued_links);
        let tasks: Vec<_> = links.iter().map(|l| self.handle_link(l)).collect();
        Task::batch(tasks)
    }

    fn start_accounts(&mut self, tokens: BTreeMap<ServerId, Option<String>>) -> Task<Message> {
        let mut tasks = Vec::new();
        let unreadable = std::mem::take(&mut self.boot_unreadable);
        let sids: Vec<ServerId> = self.servers.keys().cloned().collect();
        for sid in sids {
            // Suspended by the policy: no session, no login, no token read.
            if self.is_suspended(&sid) {
                if let Some(st) = self.servers.get_mut(&sid) {
                    st.restoring = false;
                }
                continue;
            }
            let uid = self.config.server(&sid).and_then(|e| e.user_id.clone());
            match restore(uid, &tokens, &unreadable, &sid) {
                Restore::SignIn(credentials) => {
                    if let Some(st) = self.servers.get_mut(&sid) {
                        st.restoring = false;
                        st.credentials = Some(credentials);
                        st.workspace.apply_connection(ConnectionState::Connecting);
                    }
                }
                // Not read at start (suspended then): read it now.
                Restore::ReadToken(uid) => {
                    tasks.push(self.read_server_token(sid, uid));
                }
                Restore::Wait => self.wait_for_keyring(&sid),
                Restore::ShowLogin => tasks.push(self.show_login(&sid, None)),
            }
        }
        // Servers added before the accounts ran (a refresh over the terms
        // brought managed servers to an empty list) need an active one.
        if self.active.is_none() {
            self.active = self.initial_active(self.config.active_server.clone());
        }
        // A screen opened over the terms (a toast's settings link) stays.
        if matches!(self.screen, Screen::Loading) {
            self.screen = self.workspace_screen();
        }
        self.booted = true;
        Task::batch(tasks)
    }
}

impl App {
    /// The memory-only switch of the settings: turning it on asks first.
    /// Nothing happens while the policy forces the preference.
    pub(super) fn on_secrets_memory_only(&mut self, on: bool) -> Task<Message> {
        if self.policy.locks(LockedPref::SecretsMemoryOnly) {
            return Task::none();
        }
        if !on {
            return self.set_secrets_memory_only(false);
        }
        // A switch still running would drop the confirmation.
        if self.secrets_switching
            || self.config.ui.secrets_memory_only
            || self
                .modals
                .iter()
                .any(|m| matches!(m, Modal::SecretsMemoryOnly { .. }))
        {
            return Task::none();
        }
        // A generated E2E password not saved yet would be lost on quit unless
        // the keyring holds it.
        let at_risk = self.secret_backend != Some(SecretBackend::Keyring);
        let pending: Vec<ServerId> = if at_risk {
            self.servers
                .values()
                .filter(|s| {
                    s.e2e
                        .manager()
                        .and_then(rustket_core::e2e::E2eManager::pending_passphrase)
                        .is_some()
                })
                .map(|s| s.id.clone())
                .collect()
        } else {
            Vec::new()
        };
        self.modals.push(Modal::SecretsMemoryOnly { pending });
        if !at_risk {
            return Task::none();
        }
        // Accounts not running now may have one in the store.
        let Some(store) = self.secret_switch.clone() else {
            return Task::none();
        };
        let sids: Vec<ServerId> = self.servers.keys().cloned().collect();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || pending_in_store(store.as_ref(), &sids))
                    .await
                    .unwrap_or_default()
            },
            Message::SecretsPendingFound,
        )
    }

    /// Stores the preference and applies it to the secret store; nothing
    /// while the policy forces it.
    pub(super) fn set_secrets_memory_only(&mut self, on: bool) -> Task<Message> {
        if self.secrets_switching || self.policy.locks(LockedPref::SecretsMemoryOnly) {
            return Task::none();
        }
        self.config.ui.secrets_memory_only = on;
        let save = self.save_config();
        Task::batch([save, self.apply_secrets_file_policy(on, true)])
    }

    /// Moves the secret store to the file policy of the memory-only value
    /// `on` (`Message::SecretsPolicyApplied` reports the outcome).
    /// `by_user`: the user's switch, not a policy follow-up (section 7: only
    /// the user's failed switch rolls the preference back). While the policy
    /// cannot be read, what it says about the file is not known: nothing
    /// moves there until it can ([`Self::secrets_move_due`]).
    pub(super) fn apply_secrets_file_policy(&mut self, on: bool, by_user: bool) -> Task<Message> {
        let Some(store) = self.secret_switch.clone() else {
            return Task::none();
        };
        let policy = file_policy(on);
        self.secrets_move_due = self.policy.is_blocked() && policy == FilePolicy::Allowed;
        if self.secrets_move_due {
            return Task::none();
        }
        self.secrets_switching = true;
        self.secrets_switch_by_user = by_user;
        Task::perform(
            async move {
                let sw = store.clone();
                tokio::task::spawn_blocking(move || {
                    let r = sw.apply_policy(policy);
                    (r.backend, r.error.map(|e| e.to_string()))
                })
                .await
                .unwrap_or_else(|e| (store.backend(), Some(e.to_string())))
            },
            move |(backend, error)| Message::SecretsPolicyApplied(on, backend, error),
        )
    }

    pub(super) fn on_secrets_policy_applied(
        &mut self,
        on: bool,
        backend: SecretBackend,
        error: Option<String>,
    ) -> Task<Message> {
        self.secrets_switching = false;
        // The keyring came back while the store switched.
        let backend = match &self.secret_switch {
            Some(store) if store.backend() == SecretBackend::Keyring => SecretBackend::Keyring,
            _ => backend,
        };
        let by_user = std::mem::take(&mut self.secrets_switch_by_user);
        let moved = self.secret_backend.replace(backend) != Some(backend);
        let locked = self.policy.locks(LockedPref::SecretsMemoryOnly);
        let mut tasks = Vec::new();
        if moved {
            if backend.is_memory() {
                // The program's end is the end of what waits in memory.
                self.owed.at_once();
            }
            tasks.push(self.proxy_password_moved());
        }
        let mut rolled_back = false;
        if let Some(e) = error {
            tasks.push(self.toast(BannerKind::Error, t!("settings.secrets_switch_failed"), e));
            // Nothing moved: the preference follows the store again, unless
            // the policy forces it. A move the policy started never touches
            // the user's preference: the store keeps its backend until the
            // next start.
            let unchanged = match self.secret_backend {
                Some(SecretBackend::File) => on,
                Some(SecretBackend::MemoryByPolicy) => !on,
                _ => false,
            };
            if by_user && unchanged && !locked {
                self.config.ui.secrets_memory_only = !on;
                tasks.push(self.save_config());
                rolled_back = true;
            }
        }
        // The effective value changed while the store switched (a policy
        // replaced or removed meanwhile): follow it. A failed switch to the
        // forced value is not retried.
        let want = self.config.ui.secrets_memory_only;
        if !rolled_back && want != on {
            tasks.push(self.apply_secrets_file_policy(want, false));
        } else if std::mem::take(&mut self.secrets_file_warning_deferred)
            && backend == SecretBackend::File
        {
            // The switches settled and the store ended on the file it opened
            // with: the warning deferred at the opening is due now.
            tasks.push(self.secrets_file_warning());
        }
        Task::batch(tasks)
    }

    /// The secret file policy the store opens with: of the effective
    /// `secrets_memory_only`, so a policy that forbids the file applies
    /// from the start.
    pub fn secrets_file_policy(&self) -> FilePolicy {
        file_policy(self.config.ui.secrets_memory_only)
    }
}

/// The secret file policy of the `secrets_memory_only` preference: the Mac
/// App Store flavor never writes the plaintext file, whatever it says.
pub(super) fn file_policy(memory_only: bool) -> FilePolicy {
    if cfg!(feature = "mas") {
        FilePolicy::Forbidden
    } else {
        FilePolicy::memory_only(memory_only)
    }
}

/// Servers of `sids` with a generated E2E password in `store` that was not
/// confirmed as saved (blocking).
fn pending_in_store(store: &dyn SecretStore, sids: &[ServerId]) -> Vec<ServerId> {
    let Ok(Some(entries)) = store.list_entries() else {
        return Vec::new();
    };
    sids.iter()
        .filter(|sid| {
            let prefix = format!("{E2E_SECRET_PREFIX}:{sid}:");
            entries
                .keys()
                .any(|k| k.starts_with(&prefix) && k.ends_with(":pending_passphrase"))
        })
        .cloned()
        .collect()
}

/// What the user is told of `n`, the store being `backend`; none where the
/// backend has a notice of its own ([`App::on_secrets_ready`]).
fn notice_text(n: &SecretNotice, backend: SecretBackend) -> Option<String> {
    let text = match n {
        // Why is in the log only (`rustket_core::secrets`).
        SecretNotice::KeyringUnavailable(_) => {
            if backend != SecretBackend::Memory {
                return None;
            }
            t!("settings.secrets_memory").into_owned()
        }
        SecretNotice::KeyringTokensUnreachable => t!("app.keyring_unreachable").into_owned(),
        SecretNotice::MigratedToKeyring { count } => {
            t!("app.keyring_migrated", count = count).into_owned()
        }
        SecretNotice::PlaintextTokensLeft { count } => {
            t!("app.plaintext_left", count = count).into_owned()
        }
        SecretNotice::FileRemoved { count } => {
            t!("app.secrets_file_removed", count = count).into_owned()
        }
        SecretNotice::FileNotRemoved { path } => {
            t!("app.secret_file_left", path = path.display()).into_owned()
        }
        SecretNotice::FileRecovered { moved_to } => {
            t!("app.secret_file_recovered", path = moved_to.display()).into_owned()
        }
    };
    Some(text)
}

/// Opens the secret store and reads the tokens (blocking); `proxy`: the
/// proxy's password too.
pub(super) fn open_secrets(
    mode: SecretsMode,
    policy: FilePolicy,
    wanted: Vec<(ServerId, String)>,
    proxy: bool,
) -> SecretsReady {
    let (store, notices) = match mode {
        SecretsMode::Memory => (
            SwitchableStore::new(Box::new(MemoryStore::new()), SecretBackend::Memory, None),
            Vec::new(),
        ),
        SecretsMode::System => {
            let (store, notices) = SwitchableStore::opened(secrets::open_default_report(policy));
            let backend = store.backend();
            let texts = notices.iter().filter_map(|n| notice_text(n, backend));
            (store, texts.collect())
        }
    };
    read_secrets(store, notices, wanted, proxy)
}

/// What the start goes on with when the store could not be opened at all.
pub(super) fn not_opened() -> SecretsReady {
    SecretsReady {
        store: Arc::new(SwitchableStore::new(
            Box::new(MemoryStore::new()),
            SecretBackend::Memory,
            None,
        )),
        tokens: Vec::new(),
        unreadable: Vec::new(),
        refused: false,
        notices: Vec::new(),
        proxy: crate::proxy::Saved::Unreadable,
    }
}

/// What the start needs from the open store (blocking).
pub(super) fn read_secrets(
    store: SwitchableStore,
    notices: Vec<String>,
    wanted: Vec<(ServerId, String)>,
    proxy: bool,
) -> SecretsReady {
    let saved = read_tokens(&store, wanted);
    let proxy = if proxy {
        crate::proxy::Saved::read(&store)
    } else {
        crate::proxy::Saved::Nothing
    };
    let unread = !saved.unreadable.is_empty() || proxy == crate::proxy::Saved::Unreadable;
    SecretsReady {
        refused: unread && !saved.timed_out && !store.misses_keyring(),
        store: Arc::new(store),
        tokens: saved.tokens,
        unreadable: saved.unreadable,
        notices,
        proxy,
    }
}

#[cfg(test)]
mod policy_tests {
    use super::*;

    /// Without a keyring the user is told once, in the interface language,
    /// where the secrets are kept; the keyring's own error is not shown.
    #[tokio::test]
    async fn a_missing_keyring_is_told_by_what_it_means() {
        use crate::app::Flags;

        let why = "no secret service provider: org.freedesktop.DBus.Error";
        for (backend, says) in [
            (SecretBackend::File, t!("app.keyring_file")),
            (SecretBackend::Memory, t!("settings.secrets_memory")),
            (
                SecretBackend::MemoryForced,
                t!("settings.secrets_keychain_memory"),
            ),
        ] {
            let (mut app, _) = App::new(Flags {
                ephemeral: true,
                secrets: SecretsMode::Memory,
                open_urls: false,
                ..Flags::default()
            });
            let store = SwitchableStore::new(Box::new(MemoryStore::new()), backend, None);
            let notice = SecretNotice::KeyringUnavailable(why.into());
            let _ = app.on_secrets_ready(SecretsReady {
                store: Arc::new(store),
                tokens: Vec::new(),
                unreadable: vec![],
                refused: false,
                notices: notice_text(&notice, backend).into_iter().collect(),
                proxy: Default::default(),
            });
            let bodies: Vec<&str> = app.toasts.iter().map(|t| t.body.as_str()).collect();
            assert_eq!(bodies, [&*says], "{backend:?}");
        }
    }

    /// The store flavor never falls back to the plaintext file; the others
    /// follow the preference.
    #[test]
    fn file_policy_follows_the_flavor() {
        let got = [file_policy(false), file_policy(true)];
        if cfg!(feature = "mas") {
            assert_eq!(got, [FilePolicy::Forbidden; 2]);
        } else {
            assert_eq!(got, [FilePolicy::Allowed, FilePolicy::Never]);
        }
    }
}
