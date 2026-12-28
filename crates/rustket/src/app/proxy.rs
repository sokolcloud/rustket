//! The proxy setting in the app: put in force at the start and when it changes, its password
//! read and stored (`crate::proxy`).

use iced::Task;
use rustket_core::ServerId;
use rustket_core::config::ProxyMode;
use rustket_core::secrets::SecretBackend;
use rustket_ui::widget::BannerKind;

use super::{App, Modal, Screen};
use crate::i18n::t;
use crate::message::Message;
use crate::proxy::{self, Ask, Form, Kept, Order, Password, SECRET_KEY, Saved};

impl App {
    /// Tells the process the choice of the config, with the password as far as it is known;
    /// nothing when it is in force already.
    pub(super) fn apply_proxy(&mut self) {
        let choice = proxy::choice(&self.config.proxy, &self.proxy.saved);
        if self.proxy.last.as_ref() != Some(&choice) {
            self.set_proxy(choice);
        }
    }

    fn set_proxy(&mut self, choice: rocketchat::proxy::Choice) {
        if let Some(process) = &self.proxy.process {
            process(Order::Set(choice.clone()));
        }
        self.proxy.last = Some(choice);
    }

    /// Whether the secret store is asked for the password: only when there is a user name.
    pub(super) fn wants_proxy_password(&self) -> bool {
        !self.config.proxy.user.is_empty()
    }

    /// The secret store is open: before anything connects the proxy gets its password, unless
    /// that waits to be deleted. One entered meanwhile goes into the store instead.
    pub(super) fn on_proxy_password(&mut self, read: Saved) -> Task<Message> {
        let store = if self.proxy.saved == Saved::Unread {
            self.proxy.saved = if self.config.is_secret_deletion_pending(SECRET_KEY) {
                Saved::Nothing
            } else {
                read
            };
            self.proxy_password_in_memory()
        } else {
            self.store_proxy_password()
        };
        self.apply_proxy();
        store
    }

    /// The keyring gave the password out after the start (`app::keyring`). One entered or
    /// deleted meanwhile wins; what is signed in connects anew with it.
    pub(super) fn proxy_password_late(&mut self, read: Saved) {
        if self.proxy.saved != Saved::Unreadable {
            return;
        }
        self.proxy.saved = if self.config.is_secret_deletion_pending(SECRET_KEY) {
            Saved::Nothing
        } else {
            read
        };
        let before = self.proxy.last.clone();
        self.apply_proxy();
        if self.proxy.last != before {
            self.reconnect_signed_in();
        }
    }

    /// "Retry now": a sign-in the proxy refused is tried again too.
    pub(super) fn retry_connection(&mut self, sid: &ServerId) {
        if let Some(process) = &self.proxy.process {
            process(Order::RetrySignIn);
        }
        self.reconnect(sid);
    }

    /// The dialog of "Add a workspace".
    pub(super) fn open_proxy(&mut self) -> Task<Message> {
        if !self.policy.is_blocked() && !self.modals.iter().any(|m| matches!(m, Modal::Proxy(_))) {
            let form = Form::of(&self.config.proxy);
            self.modals.push(Modal::Proxy(Box::new(form)));
        }
        Task::none()
    }

    /// A message of the card or of the dialog, whichever is open.
    pub(super) fn on_proxy(&mut self, m: proxy::Message) -> Task<Message> {
        if self.policy.is_blocked() {
            return Task::none();
        }
        let prefs = &self.config.proxy;
        let form = match (self.modals.last_mut(), &mut self.screen) {
            (Some(Modal::Proxy(form)), _) => form,
            (_, Screen::Settings(s)) => s.proxy.get_or_insert_with(|| Box::new(Form::of(prefs))),
            _ => return Task::none(),
        };
        match form.update(m, prefs, &self.proxy.saved) {
            // Set by "Save" alone.
            None => match &form.problem {
                Some(problem) => proxy::view::show_field(problem.field()),
                None => Task::none(),
            },
            Some(Ask::Mode(mode)) => {
                self.config.proxy.mode = mode;
                self.proxy_changed()
            }
            Some(Ask::Save(prefs, password)) => {
                debug_assert_eq!(prefs.mode, ProxyMode::Manual);
                let stored = match password {
                    Password::Kept if self.proxy.kept == Kept::Refused => {
                        self.store_proxy_password()
                    }
                    Password::Kept => Task::none(),
                    Password::None => self.delete_proxy_password(),
                    Password::New(secret) => {
                        // Recorded with the setting: until a store that lasts has the new one,
                        // the one it still holds is not used again.
                        self.config.mark_secret_deletion(SECRET_KEY);
                        self.proxy.saved = Saved::Password(secret);
                        self.store_proxy_password()
                    }
                };
                self.config.proxy = prefs;
                self.modals.retain(|m| !matches!(m, Modal::Proxy(_)));
                if let Screen::Settings(s) = &mut self.screen {
                    s.proxy = None;
                }
                let changed = self.proxy_changed();
                let told = self.toast(
                    BannerKind::Success,
                    t!("settings.proxy_saved"),
                    String::new(),
                );
                Task::batch([stored, changed, told])
            }
            Some(Ask::DeletePassword) => {
                let deleted = self.delete_proxy_password();
                let save = self.save_config();
                // Only a manual proxy in force had it.
                self.apply_proxy();
                Task::batch([save, deleted])
            }
        }
    }

    /// Deletes the password as a sign-out deletes a token: recorded in the config first, so that
    /// it holds when the store cannot delete it now, or could not even read it. Called with the
    /// setting it was saved for still in the config.
    fn delete_proxy_password(&mut self) -> Task<Message> {
        if self.proxy.saved != Saved::Nothing || self.wants_proxy_password() {
            self.proxy.saved = Saved::Nothing;
            self.proxy.kept = Kept::Stored;
            self.config.mark_secret_deletion(SECRET_KEY);
        }
        if self.config.is_secret_deletion_pending(SECRET_KEY) {
            self.purge_pending_secrets()
        } else {
            Task::none()
        }
    }

    /// The setting was changed by the person: kept, put in force (also when it reads the same:
    /// a refused sign-in is tried again then), and every account connects anew.
    fn proxy_changed(&mut self) -> Task<Message> {
        let save = self.save_config();
        self.set_proxy(proxy::choice(&self.config.proxy, &self.proxy.saved));
        self.reconnect_signed_in();
        save
    }

    fn reconnect_signed_in(&mut self) {
        let signed_in: Vec<ServerId> = self
            .servers
            .iter()
            .filter(|(_, s)| s.is_logged_in())
            .map(|(sid, _)| sid.clone())
            .collect();
        for sid in signed_in {
            self.reconnect(&sid);
        }
    }

    pub(super) fn on_proxy_password_stored(&mut self, r: Result<(), String>) -> Task<Message> {
        // Cleared meanwhile: its deletion is on the way.
        if self.proxy.saved == Saved::Nothing {
            return self.secret_write_done();
        }
        // Another one is to follow: this one was replaced meanwhile.
        if self.secret_writes.proxy_waits() {
            return self.secret_write_done();
        }
        self.proxy.kept = if r.is_ok() {
            Kept::Stored
        } else {
            Kept::Refused
        };
        // An older one may be in the store still, or in the keyring behind it.
        let lasts = r.is_ok() && !self.secrets_in_memory();
        let changed = if lasts {
            self.config.clear_secret_deletions(&[SECRET_KEY.to_owned()])
        } else {
            self.config.mark_secret_deletion(SECRET_KEY)
        };
        let save = if changed {
            self.save_config_unasked()
        } else {
            Task::none()
        };
        // After that: a purge queued behind this one reads what is left.
        let next = self.secret_write_done();
        let Err(e) = r else {
            return Task::batch([save, next]);
        };
        tracing::warn!(error = %e, "proxy password not stored");
        let title = t!("settings.proxy_password_not_saved");
        Task::batch([save, next, self.toast(BannerKind::Warning, title, e)])
    }

    fn secrets_in_memory(&self) -> bool {
        self.secret_backend.is_some_and(SecretBackend::is_memory)
    }

    /// The password is in memory alone now: one the keyring may hold is not the last one that
    /// was saved, so it is not used at the next start.
    fn proxy_password_in_memory(&mut self) -> Task<Message> {
        if self.secrets_in_memory()
            && self.proxy.saved.secret().is_some()
            && self.config.mark_secret_deletion(SECRET_KEY)
        {
            return self.save_config_unasked();
        }
        Task::none()
    }

    /// The secret store moved to another place (`App::on_secrets_policy_applied`), and took the
    /// password along if it had it.
    pub(super) fn proxy_password_moved(&mut self) -> Task<Message> {
        if self.secrets_in_memory() {
            self.proxy_password_in_memory()
        } else if self.config.is_secret_deletion_pending(SECRET_KEY)
            && self.proxy.saved.secret().is_some()
        {
            self.store_proxy_password()
        } else {
            Task::none()
        }
    }

    pub(super) fn proxy_view_data(&self) -> proxy::view::Data<'_> {
        proxy::view::Data {
            prefs: &self.config.proxy,
            saved: &self.proxy.saved,
            store: self.secret_backend,
            kept: self.proxy.kept,
            installed: rocketchat::proxy::current(),
            unread: rocketchat::proxy::system_unread(),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use iced::futures::StreamExt as _;

    use rocketchat::proxy::{Choice, SignIn};
    use rustket_core::config::{AppConfig, ProxyPrefs, ServerEntry};
    use rustket_core::policy::{Policy, RawValue, Snapshot, SourceId, Trust, resolve};
    use rustket_core::secrets::{
        MemoryStore, SecretBackend, SecretError, SecretStore, SwitchableStore,
    };

    use super::*;
    use crate::app::{Flags, SecretsMode};
    use crate::message::SecretsReady;
    use crate::proxy::{Message as P, Secret};
    use crate::screens::add_server;

    mod keyring;

    type Orders = Arc<Mutex<Vec<Order>>>;

    /// A store that takes nothing.
    struct Broken;

    impl SecretStore for Broken {
        fn get(&self, _: &str) -> Result<Option<String>, SecretError> {
            Err(SecretError::Timeout)
        }
        fn set(&self, _: &str, _: &str) -> Result<(), SecretError> {
            Err(SecretError::Timeout)
        }
        fn delete(&self, _: &str) -> Result<(), SecretError> {
            Err(SecretError::Timeout)
        }
    }

    fn manual(user: &str) -> ProxyPrefs {
        ProxyPrefs {
            mode: ProxyMode::Manual,
            address: "http://a.test:80".into(),
            bypass: "b.test".into(),
            user: user.into(),
        }
    }

    fn secret(password: &str) -> Secret {
        Secret {
            address: "http://a.test:80".into(),
            user: "me".into(),
            password: password.into(),
        }
    }

    /// What the process is told for [`manual`], with this password.
    fn told(user: &str, password: Option<&str>) -> Order {
        Order::Set(Choice::Manual {
            address: "http://a.test:80".into(),
            bypass: "b.test".into(),
            sign_in: password.map_or(SignIn::None, |password| SignIn::Basic {
                user: user.into(),
                password: password.into(),
            }),
        })
    }

    /// An app from a config with `prefs`, a signed-in server and one without an account; what
    /// it tells the process is listed. The secret store is not open yet.
    fn app(dir: &Path, prefs: ProxyPrefs, policy: Policy) -> (App, [ServerId; 2], Orders) {
        let mut cfg = AppConfig::default();
        crate::legal::accept_terms(&mut cfg);
        cfg.proxy = prefs;
        let mut e = ServerEntry::new("http://127.0.0.1:9", "A");
        e.user_id = Some("U1".into());
        let signed = cfg.add_server(e);
        let other = cfg.add_server(ServerEntry::new("http://127.0.0.1:8", "B"));
        cfg.save(dir).unwrap();
        let (mut app, _) = App::new(Flags {
            config_dir: Some(dir.to_owned()),
            cache_dir: Some(dir.join("cache")),
            secrets: SecretsMode::Memory,
            policy: Arc::new(policy),
            ..Flags::default()
        });
        let orders = Orders::default();
        let list = Arc::clone(&orders);
        app.proxy.process = Some(Arc::new(move |o| list.lock().unwrap().push(o)));
        (app, [signed, other], orders)
    }

    fn open(app: &mut App, store: impl SecretStore + 'static, proxy: Saved) -> Task<Message> {
        let tokens = app.startup_token_reads().into_iter();
        let tokens = tokens.map(|(sid, _)| (sid, Some("T".into()))).collect();
        app.update(Message::SecretsReady(SecretsReady {
            store: Arc::new(SwitchableStore::new(
                Box::new(store),
                SecretBackend::Keyring,
                None,
            )),
            tokens,
            unreadable: vec![],
            refused: false,
            notices: vec![],
            proxy,
        }))
    }

    fn click(app: &mut App, m: P) -> Task<Message> {
        app.update(Message::Settings(crate::screens::settings::Message::Proxy(
            m,
        )))
    }

    fn settings(app: &mut App) {
        let _ = app.navigate(crate::component::Nav::Settings);
        assert!(matches!(app.screen, Screen::Settings(_)));
    }

    /// A store that deletes nothing, and takes nothing while `full`.
    #[derive(Default)]
    struct Stubborn {
        inner: MemoryStore,
        full: std::sync::atomic::AtomicBool,
    }

    impl Stubborn {
        fn full(&self, full: bool) {
            self.full.store(full, std::sync::atomic::Ordering::SeqCst);
        }
    }

    impl SecretStore for Stubborn {
        fn get(&self, key: &str) -> Result<Option<String>, SecretError> {
            self.inner.get(key)
        }
        fn set(&self, key: &str, value: &str) -> Result<(), SecretError> {
            if self.full.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(SecretError::Timeout);
            }
            self.inner.set(key, value)
        }
        fn delete(&self, _: &str) -> Result<(), SecretError> {
            Err(SecretError::Timeout)
        }
    }

    fn take(orders: &Orders) -> Vec<Order> {
        std::mem::take(&mut orders.lock().unwrap())
    }

    /// Runs `task` and what follows from it until the secret store has nothing left to do and is
    /// where it is to be.
    async fn written(app: &mut App, task: Task<Message>) {
        use iced::futures::stream::SelectAll;
        let mut pool = SelectAll::new();
        pool.extend(iced_runtime::task::into_stream(task));
        let all = async {
            while !app.secret_writes.idle() || app.secrets_switching {
                if let Some(iced_runtime::Action::Output(m)) = pool.next().await {
                    pool.extend(iced_runtime::task::into_stream(app.update(m)));
                }
            }
        };
        let limit = std::time::Duration::from_secs(60);
        tokio::time::timeout(limit, all).await.unwrap();
    }

    fn told_of(app: &App, key: &str) -> bool {
        let title = t!(key).into_owned();
        app.toasts.iter().any(|t| t.title == title)
    }

    /// Whether the card shows the text `key`.
    fn says(app: &App, key: &str) -> bool {
        let text = t!(key).into_owned();
        crate::tree_probe::texts(proxy::view::card(None, &app.proxy_view_data())).contains(&text)
    }

    fn deletion_waits(app: &App) -> bool {
        app.config.is_secret_deletion_pending(SECRET_KEY)
    }

    /// Clears the user name and saves.
    fn clear_user(app: &mut App) -> Task<Message> {
        let _ = click(app, P::User(String::new()));
        click(app, P::Save)
    }

    #[test]
    fn the_start_puts_the_setting_in_force_with_the_password() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, [signed, _], orders) = app(dir.path(), manual("me"), Policy::default());
        // Before the store is open: without a password, and nothing connects.
        let Order::Set(first) = told("me", None) else {
            unreachable!()
        };
        assert!(app.proxy.last == Some(first));
        assert!(!app.servers[&signed].is_logged_in());
        let _ = open(&mut app, MemoryStore::new(), Saved::Password(secret("pw")));
        assert!(app.servers[&signed].is_logged_in());
        assert!(take(&orders) == [told("me", Some("pw"))]);

        // Nothing new to tell: once is enough.
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _, orders) = self::app(dir.path(), ProxyPrefs::default(), Policy::default());
        assert!(app.proxy.last == Some(Choice::System));
        let _ = open(&mut app, MemoryStore::new(), Saved::Nothing);
        assert!(take(&orders).is_empty());
    }

    /// The password is read where a user name is set, and only there.
    #[test]
    fn the_password_is_read_with_the_tokens() {
        use crate::app::secrets::read_secrets;
        for (user, read) in [("me", Saved::Password(secret("pw"))), ("", Saved::Nothing)] {
            let dir = tempfile::tempdir().unwrap();
            let (app, ..) = app(dir.path(), manual(user), Policy::default());
            let store = MemoryStore::new();
            secret("pw").store(&store).unwrap();
            let store = SwitchableStore::new(Box::new(store), SecretBackend::Keyring, None);
            let ready = read_secrets(store, vec![], vec![], app.wants_proxy_password());
            assert!(ready.proxy == read, "{user}");
        }
        assert_eq!(Saved::read(&Broken), Saved::Unreadable);
    }

    /// An `App` without the real desktop does not change the rules of its process.
    #[test]
    fn an_app_of_a_test_leaves_the_process_alone() {
        let before = rocketchat::proxy::current().revision;
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = AppConfig::default();
        cfg.proxy = manual("");
        cfg.save(dir.path()).unwrap();
        let (app, _) = App::new(Flags {
            config_dir: Some(dir.path().to_owned()),
            secrets: SecretsMode::Memory,
            ..Flags::default()
        });
        assert!(app.proxy.process.is_none());
        assert_eq!(rocketchat::proxy::current().revision, before);
    }

    #[tokio::test]
    async fn saving_stores_sets_and_reconnects() {
        // Long enough not to stand in an id of the file by chance.
        let password = "a-password-of-a-proxy";
        let dir = tempfile::tempdir().unwrap();
        let (mut app, [signed, other], orders) =
            app(dir.path(), ProxyPrefs::default(), Policy::default());
        let store = Arc::new(MemoryStore::new());
        let _ = open(&mut app, store.clone(), Saved::Nothing);
        settings(&mut app);
        let generations = |app: &App| [&signed, &other].map(|sid| app.servers[sid].generation);
        let before = generations(&app);
        for m in [
            P::Mode(ProxyMode::Manual),
            P::Address(format!("me:{password}@a.test")),
            P::Bypass(" b.test ".into()),
        ] {
            let _ = click(&mut app, m);
        }
        // Typed, not saved; nor is what cannot be used.
        let _ = click(&mut app, P::Address(format!("http://me:{password}@a test")));
        let _ = click(&mut app, P::Save);
        assert!(take(&orders).is_empty());
        assert_eq!(app.config.proxy, ProxyPrefs::default());
        assert_eq!(generations(&app), before);

        let _ = click(&mut app, P::Address(format!("me:{password}@a.test")));
        let task = click(&mut app, P::Save);
        assert_eq!(app.config.proxy, manual("me"));
        assert!(take(&orders) == [told("me", Some(password))]);
        // The signed-in one connects anew; the login screen stays as it is.
        assert_eq!(generations(&app), [before[0] + 1, before[1]]);
        assert!(
            app.toasts
                .iter()
                .any(|t| t.title == t!("settings.proxy_saved"))
        );
        written(&mut app, task).await;
        assert!(Saved::read(&store) == Saved::Password(secret(password)));
        app.flush_config();
        let file = std::fs::read_to_string(dir.path().join("config.toml")).unwrap();
        assert!(
            file.contains("http://a.test:80") && !file.contains(password),
            "{file}"
        );

        // Again with nothing changed: a refused sign-in is tried again.
        let _ = click(&mut app, P::Save);
        assert!(take(&orders) == [told("me", Some(password))]);

        // Without the user name the password goes from the store.
        let task = clear_user(&mut app);
        assert!(take(&orders) == [told("", None)]);
        written(&mut app, task).await;
        assert_eq!(store.get(SECRET_KEY).unwrap(), None);
    }

    /// "No proxy" and "As in the system" are in force with the click; what was saved for
    /// Manual stays, what was only typed does not count.
    #[test]
    fn the_other_choices_are_in_force_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _, orders) = app(dir.path(), manual("me"), Policy::default());
        let _ = open(&mut app, MemoryStore::new(), Saved::Password(secret("pw")));
        take(&orders);
        settings(&mut app);
        let _ = click(&mut app, P::Address("c.test".into()));
        for (mode, choice) in [
            (ProxyMode::None, Choice::None),
            (ProxyMode::System, Choice::System),
        ] {
            let _ = click(&mut app, P::Mode(mode));
            assert!(take(&orders) == [Order::Set(choice)]);
            let is = ProxyPrefs {
                mode,
                ..manual("me")
            };
            assert_eq!(app.config.proxy, is);
            // The same once more changes nothing.
            let _ = click(&mut app, P::Mode(mode));
            assert!(take(&orders).is_empty());
        }
        app.flush_config();
        assert_eq!(
            AppConfig::load(dir.path()).unwrap().proxy.mode,
            ProxyMode::System
        );
    }

    #[tokio::test]
    async fn a_store_that_refuses_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _, orders) = app(dir.path(), manual("me"), Policy::default());
        let _ = open(&mut app, Broken, Saved::Unreadable);
        assert!(app.proxy.last.is_some() && take(&orders).is_empty());
        settings(&mut app);
        let _ = click(&mut app, P::Password("pw".into()));
        let task = click(&mut app, P::Save);
        // In force for this run.
        assert!(take(&orders) == [told("me", Some("pw"))]);
        written(&mut app, task).await;
        assert_eq!(app.proxy.kept, Kept::Refused);
        assert!(told_of(&app, "settings.proxy_password_not_saved"));
        assert!(says(&app, "settings.proxy_store_memory"));
    }

    /// The keyring was locked: "Save" stores the password once it is not, without typing it
    /// again.
    #[tokio::test]
    async fn saving_again_stores_what_the_store_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ..) = app(dir.path(), manual("me"), Policy::default());
        let store = Arc::new(Stubborn::default());
        secret("old").store(&store).unwrap();
        store.full(true);
        let _ = open(&mut app, store.clone(), Saved::Password(secret("old")));
        settings(&mut app);
        let _ = click(&mut app, P::Password("new".into()));
        let task = click(&mut app, P::Save);
        written(&mut app, task).await;
        assert_eq!(app.proxy.kept, Kept::Refused);
        // The one it still has was replaced: it does not come back.
        assert!(deletion_waits(&app));
        app.flush_config();
        assert!(
            AppConfig::load(dir.path())
                .unwrap()
                .is_secret_deletion_pending(SECRET_KEY)
        );

        store.full(false);
        let task = click(&mut app, P::Save);
        written(&mut app, task).await;
        assert!(Saved::read(&store) == Saved::Password(secret("new")));
        assert!(app.proxy.kept == Kept::Stored && !deletion_waits(&app));
        assert!(says(&app, "settings.proxy_store_keyring"));
        // It is there: nothing to write.
        let _ = click(&mut app, P::Save);
        assert!(app.secret_writes.idle());
    }

    /// A password the store does not delete now is deleted at a later start, although no user
    /// name asks for it any more; nobody is told that it is kept.
    #[tokio::test]
    async fn a_password_that_could_not_be_deleted_goes_later() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ..) = self::app(dir.path(), manual("me"), Policy::default());
        let store = Arc::new(Stubborn::default());
        secret("pw").store(&store).unwrap();
        let _ = open(&mut app, store.clone(), Saved::Password(secret("pw")));
        settings(&mut app);
        let task = clear_user(&mut app);
        written(&mut app, task).await;
        assert!(told_of(&app, "settings.proxy_password_not_deleted"));
        assert!(!told_of(&app, "settings.proxy_password_not_saved"));
        assert!(!told_of(&app, "app.secrets_not_deleted"));
        for key in ["store_memory", "store_keyring", "password_kept"] {
            assert!(!says(&app, &format!("settings.proxy_{key}")), "{key}");
        }
        assert!(deletion_waits(&app));
        // "Save" tries once more.
        app.toasts.clear();
        let task = click(&mut app, P::Save);
        written(&mut app, task).await;
        assert!(told_of(&app, "settings.proxy_password_not_deleted"));
        app.flush_config();
        drop(app);

        let (mut app, _) = App::new(Flags {
            config_dir: Some(dir.path().to_owned()),
            secrets: SecretsMode::Memory,
            ..Flags::default()
        });
        assert!(!app.wants_proxy_password() && deletion_waits(&app));
        let later = Arc::new(MemoryStore::new());
        secret("pw").store(&later).unwrap();
        let task = open(&mut app, later.clone(), Saved::Nothing);
        written(&mut app, task).await;
        assert_eq!(later.get(SECRET_KEY).unwrap(), None);
        assert!(!deletion_waits(&app) && app.toasts.is_empty());
    }

    /// After a refused password was cleared nothing says of the next one that it is in memory.
    #[tokio::test]
    async fn a_refusal_ends_with_its_password() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ..) = app(dir.path(), manual("me"), Policy::default());
        let _ = open(&mut app, Broken, Saved::Nothing);
        settings(&mut app);
        let _ = click(&mut app, P::Password("pw".into()));
        let task = click(&mut app, P::Save);
        written(&mut app, task).await;
        assert!(says(&app, "settings.proxy_store_memory"));
        let task = clear_user(&mut app);
        written(&mut app, task).await;
        let _ = click(&mut app, P::Password("next".into()));
        let shown = proxy::view::card(Some(form_of(&app)), &app.proxy_view_data());
        let shown = crate::tree_probe::texts(shown);
        assert!(shown.contains(&t!("settings.proxy_store_keyring").into_owned()));
    }

    /// What could not be deleted is told of by its kind: a token, the proxy's password.
    #[tokio::test]
    async fn what_could_not_be_deleted_is_told() {
        for (keys, token, password) in [
            (&["rustket:s:u"][..], true, false),
            (&[SECRET_KEY], false, true),
            (&[SECRET_KEY, "rustket:s:u"], true, true),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (mut app, ..) = app(dir.path(), manual("me"), Policy::default());
            let _ = open(&mut app, MemoryStore::new(), Saved::Nothing);
            for key in keys {
                app.config.mark_secret_deletion(key);
            }
            let _ = app.update(Message::SecretsPurged(
                vec![],
                Some("locked".into()),
                vec![],
            ));
            assert_eq!(told_of(&app, "app.secrets_not_deleted"), token, "{keys:?}");
            let of_proxy = told_of(&app, "settings.proxy_password_not_deleted");
            assert_eq!(of_proxy, password, "{keys:?}");
        }
    }

    /// The app quits before the store did anything.
    #[tokio::test]
    async fn a_deletion_is_on_disk_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ..) = self::app(dir.path(), manual("me"), Policy::default());
        let _ = open(&mut app, MemoryStore::new(), Saved::Password(secret("pw")));
        settings(&mut app);
        let _not_run = clear_user(&mut app);
        app.before_exit();
        let config = AppConfig::load(dir.path()).unwrap();
        assert!(config.is_secret_deletion_pending(SECRET_KEY));
        assert_eq!(config.proxy, manual(""));
        // Before it is gone it is not used again either.
        let (mut app, _, orders) = self::app(dir.path(), manual("me"), Policy::default());
        app.config.mark_secret_deletion(SECRET_KEY);
        let _ = open(&mut app, MemoryStore::new(), Saved::Password(secret("pw")));
        assert_eq!(app.proxy.saved, Saved::Nothing);
        assert!(take(&orders).is_empty());
    }

    /// A new password is not deleted in place of the old one, whatever runs when.
    #[tokio::test]
    async fn a_new_password_ends_the_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ..) = app(dir.path(), manual("me"), Policy::default());
        let store = Arc::new(MemoryStore::new());
        secret("old").store(&store).unwrap();
        let _ = open(&mut app, store.clone(), Saved::Password(secret("old")));
        settings(&mut app);
        let first = clear_user(&mut app);
        assert!(deletion_waits(&app));
        let _ = click(&mut app, P::User("me".into()));
        let _ = click(&mut app, P::Password("new".into()));
        let second = click(&mut app, P::Save);
        // Until the store has it.
        assert!(deletion_waits(&app));
        written(&mut app, Task::batch([first, second])).await;
        assert!(Saved::read(&store) == Saved::Password(secret("new")));
        assert!(!deletion_waits(&app));

        // The other way round: what is stored while it is cleared goes.
        let _ = click(&mut app, P::Password("newer".into()));
        let first = click(&mut app, P::Save);
        let second = clear_user(&mut app);
        written(&mut app, Task::batch([first, second])).await;
        assert_eq!(store.get(SECRET_KEY).unwrap(), None);
        assert!(app.proxy.kept == Kept::Stored && app.proxy.saved == Saved::Nothing);
    }

    /// Cleared while the password is not known: before the store is open, or when it could not
    /// be read.
    #[tokio::test]
    async fn an_unknown_password_is_deleted_too() {
        for before in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let (mut app, ..) = app(dir.path(), manual("me"), Policy::default());
            let store = Arc::new(MemoryStore::new());
            secret("pw").store(&store).unwrap();
            let task = if before {
                settings(&mut app);
                let _ = clear_user(&mut app);
                let read = Saved::read(&store);
                open(&mut app, store.clone(), read)
            } else {
                let _ = open(&mut app, store.clone(), Saved::Unreadable);
                settings(&mut app);
                assert!(says(&app, "settings.proxy_password_unreadable"));
                clear_user(&mut app)
            };
            assert!(app.proxy.saved == Saved::Nothing, "{before}");
            written(&mut app, task).await;
            assert_eq!(store.get(SECRET_KEY).unwrap(), None, "{before}");
        }
    }

    /// Nobody can say that there is no password when the store did not open.
    #[test]
    fn a_store_that_did_not_open_hides_no_password() {
        let ready = crate::app::secrets::not_opened();
        assert_eq!(ready.proxy, Saved::Unreadable);
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ..) = app(dir.path(), manual("me"), Policy::default());
        let _ = app.update(Message::SecretsReady(ready));
        assert!(says(&app, "settings.proxy_password_unreadable"));
    }

    /// What was drawn after `task` ran on the app's view: the focused input, and which texts
    /// are in sight.
    fn sight(app: &App, size: iced::Size, tasks: Vec<Task<Message>>) -> (Vec<String>, Vec<String>) {
        use iced::advanced::widget::operation::{Focusable, Outcome, Scrollable};
        use iced::advanced::widget::{Id, Operation};
        use iced::{Rectangle, Vector};
        use iced_runtime::user_interface::{Cache, UserInterface};

        #[derive(Default)]
        struct Sight {
            pending: Option<(Rectangle, Vector)>,
            /// What shows of each enclosing scrollable, and how far its content is moved.
            stack: Vec<(Rectangle, Vector)>,
            focused: Vec<String>,
            texts: Vec<String>,
        }
        impl Operation for Sight {
            fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
                let entered = self.pending.take();
                self.stack.extend(entered);
                operate(self);
                if entered.is_some() {
                    self.stack.pop();
                }
            }
            fn scrollable(
                &mut self,
                _: Option<&Id>,
                bounds: Rectangle,
                _: Rectangle,
                translation: Vector,
                _: &mut dyn Scrollable,
            ) {
                self.pending = Some((bounds, translation));
            }
            fn focusable(&mut self, id: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
                self.pending = None;
                if state.is_focused() {
                    self.focused.push(format!("{id:?}"));
                }
            }
            fn text(&mut self, _: Option<&Id>, bounds: Rectangle, text: &str) {
                self.pending = None;
                let shown = self
                    .stack
                    .last()
                    .is_none_or(|(clip, by)| (bounds - *by).is_within(clip));
                if shown {
                    self.texts.push(text.to_owned());
                }
            }
        }

        let mut renderer = crate::tree_probe::renderer();
        let mut ui = UserInterface::build(app.view(), size, Cache::default(), &mut renderer);
        for task in tasks {
            let Some(mut stream) = iced_runtime::task::into_stream(task) else {
                continue;
            };
            use iced::futures::FutureExt as _;
            while let Some(Some(action)) = stream.next().now_or_never() {
                let iced_runtime::Action::Widget(mut op) = action else {
                    continue;
                };
                ui.operate(&renderer, op.as_mut());
                while let Outcome::Chain(next) = op.finish() {
                    op = next;
                    ui.operate(&renderer, op.as_mut());
                }
            }
        }
        let mut sight = Sight::default();
        ui.operate(&renderer, &mut sight);
        (sight.focused, sight.texts)
    }

    /// Scrolls everything to its end.
    struct End;
    impl<T> iced::advanced::widget::Operation<T> for End {
        fn traverse(
            &mut self,
            operate: &mut dyn FnMut(&mut dyn iced::advanced::widget::Operation<T>),
        ) {
            operate(self);
        }
        fn scrollable(
            &mut self,
            _: Option<&iced::advanced::widget::Id>,
            _: iced::Rectangle,
            _: iced::Rectangle,
            _: iced::Vector,
            state: &mut dyn iced::advanced::widget::operation::Scrollable,
        ) {
            state.snap_to(iced::widget::scrollable::RelativeOffset {
                x: None,
                y: Some(1.0),
            });
        }
    }

    /// After "Save" the field with the error has the focus and shows, with its label and what
    /// is wrong, wherever the page or the dialog was scrolled.
    #[test]
    fn an_error_is_in_sight() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ..) = app(dir.path(), ProxyPrefs::default(), Policy::default());
        let _ = open(&mut app, MemoryStore::new(), Saved::Nothing);
        for (page, w, h) in [
            (true, 900.0, 420.0),
            (true, 900.0, 900.0),
            (false, 480.0, 480.0),
        ] {
            let send = |app: &mut App, m| {
                if page {
                    click(app, m)
                } else {
                    app.update(Message::Proxy(m))
                }
            };
            if page {
                settings(&mut app);
            } else {
                let _ = app.update(Message::ShowAddServer);
                let _ = app.update(Message::AddServer(add_server::Message::Proxy));
            }
            let _ = send(&mut app, P::Mode(ProxyMode::Manual));
            for (field, wrong, right) in [
                (
                    "address",
                    P::Address("socks4://a.test".into()),
                    P::Address("a.test".into()),
                ),
                (
                    "bypass",
                    P::Bypass("http://".into()),
                    P::Bypass(String::new()),
                ),
                ("user", P::Password("pw".into()), P::User("me".into())),
                (
                    "password",
                    P::Password(String::new()),
                    P::Password("pw".into()),
                ),
            ] {
                let _ = send(&mut app, wrong);
                for end in [false, true] {
                    let mut tasks = vec![];
                    if end {
                        tasks.push(iced::advanced::widget::operate(End));
                    }
                    tasks.push(send(&mut app, P::Save));
                    let problem = form_of(&app).problem.clone().unwrap().text();
                    let key = format!("settings.proxy_{field}");
                    let label = t!(&key).into_owned();
                    let (focused, texts) = sight(&app, iced::Size::new(w, h), tasks);
                    assert_eq!(focused.len(), 1, "{focused:?}");
                    assert!(
                        focused[0].contains(&format!("\"proxy-{field}\"")),
                        "{focused:?}"
                    );
                    for text in [problem, label] {
                        assert!(texts.contains(&text), "{page} {h} {end} {text} {texts:?}");
                    }
                }
                let _ = send(&mut app, right);
            }
        }
    }

    fn form_of(app: &App) -> &Form {
        match (app.modals.last(), &app.screen) {
            (Some(Modal::Proxy(form)), _) => form,
            (_, Screen::Settings(s)) => s.proxy.as_deref().unwrap(),
            _ => panic!("no form"),
        }
    }

    /// The dialog says what the system has set, like the card, while it can be seen.
    #[test]
    fn the_dialog_is_refreshed_while_it_is_shown() {
        use iced::advanced::subscription::into_recipes;
        let dir = tempfile::tempdir().unwrap();
        let (mut app, ..) = app(dir.path(), ProxyPrefs::default(), Policy::default());
        let _ = open(&mut app, MemoryStore::new(), Saved::Nothing);
        let _ = app.update(Message::ShowAddServer);
        let count = |app: &App| into_recipes(app.subscription()).len();
        let hidden = |app: &mut App, hidden| {
            app.desktop.hidden = hidden;
            count(app)
        };
        let closed = [hidden(&mut app, true), hidden(&mut app, false)];
        let _ = app.update(Message::AddServer(add_server::Message::Proxy));
        let shown = [hidden(&mut app, true), hidden(&mut app, false)];
        assert_eq!(shown, [closed[0], closed[1] + 1]);
        // Another dialog above it.
        app.modals.push(Modal::Shortcuts);
        assert_eq!(count(&app), closed[1]);
        app.modals.clear();
        assert_eq!(count(&app), closed[1]);
    }

    /// Entered while the store waited to be unlocked: it goes into the store, not the other way
    /// round.
    #[tokio::test]
    async fn a_password_entered_before_the_store_opens_is_stored() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _, orders) = app(dir.path(), manual("me"), Policy::default());
        settings(&mut app);
        let _ = click(&mut app, P::Password("new".into()));
        let _ = click(&mut app, P::Save);
        assert!(take(&orders) == [told("me", Some("new"))]);
        let store = Arc::new(MemoryStore::new());
        secret("old").store(&store).unwrap();
        let read = Saved::read(&store);
        let task = open(&mut app, store.clone(), read);
        assert!(take(&orders).is_empty(), "the new one stays in force");
        written(&mut app, task).await;
        assert!(Saved::read(&store) == Saved::Password(secret("new")));
    }

    #[test]
    fn a_retry_tries_a_refused_sign_in_again() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, [signed, _], orders) = app(dir.path(), manual("me"), Policy::default());
        let _ = open(&mut app, MemoryStore::new(), Saved::Nothing);
        take(&orders);
        let before = app.servers[&signed].generation;
        let _ = app.update(Message::RetryConnection(signed.clone()));
        assert!(take(&orders) == [Order::RetrySignIn]);
        assert_eq!(app.servers[&signed].generation, before + 1);
    }

    /// Without a workspace there is no way to the settings: the screen has its own.
    #[tokio::test]
    async fn the_proxy_can_be_set_before_the_first_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _, orders) = app(dir.path(), ProxyPrefs::default(), Policy::default());
        let _ = open(&mut app, MemoryStore::new(), Saved::Nothing);
        let _ = app.update(Message::ShowAddServer);
        let proxy = || Message::AddServer(add_server::Message::Proxy);
        let label = t!("add_server.proxy");
        assert!(
            crate::tree_probe::texts(app.view())
                .iter()
                .any(|t| *t == label)
        );
        let clicked = crate::tree_probe::click_text(app.view(), &label).unwrap();
        assert!(
            matches!(
                &clicked[..],
                [Message::AddServer(add_server::Message::Proxy)]
            ),
            "{clicked:?}"
        );
        let _ = app.update(proxy());
        let _ = app.update(proxy());
        assert_eq!(app.modals.len(), 1);
        let title = t!("settings.proxy_system");
        assert!(
            crate::tree_probe::texts(app.view())
                .iter()
                .any(|t| *t == title)
        );
        for m in [
            P::Mode(ProxyMode::Manual),
            P::Address("a.test".into()),
            P::Bypass("b.test".into()),
            P::Save,
        ] {
            let _ = app.update(Message::Proxy(m));
        }
        assert!(app.modals.is_empty());
        assert!(matches!(app.screen, Screen::AddServer(_)));
        assert_eq!(app.config.proxy, manual(""));
        assert!(take(&orders) == [told("", None)]);
    }

    /// "Add a workspace" with its button and with the dialog, in a small and a wide window, into
    /// `$RUSTKET_SHOT_DIR`. It switches the locale of the process: run it alone.
    #[tokio::test]
    #[ignore = "writes PNG files; run with RUSTKET_SHOT_DIR set"]
    async fn add_a_workspace_pictures() {
        let Some(to) = std::env::var_os("RUSTKET_SHOT_DIR").map(std::path::PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&to).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _, _) = app(dir.path(), manual("me"), Policy::default());
        let _ = open(&mut app, MemoryStore::new(), Saved::Nothing);
        let _ = app.update(Message::ShowAddServer);
        for dialog in [false, true] {
            if dialog {
                let _ = app.update(Message::AddServer(add_server::Message::Proxy));
            }
            for language in ["en", "ru", "es", "th", "zh"] {
                rust_i18n::set_locale(language);
                for (w, h) in [(420.0, 480.0), (900.0, 760.0)] {
                    let what = if dialog { "dialog" } else { "button" };
                    let file = format!("workspace-{what}-{language}-{w}.png");
                    crate::tree_probe::shoot(app.view(), w, h, &to, &file);
                }
            }
        }
        rust_i18n::set_locale("en");
    }

    #[test]
    fn a_blocked_policy_shows_no_proxy() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _, orders) = app(dir.path(), ProxyPrefs::default(), Policy::default());
        let _ = open(&mut app, MemoryStore::new(), Saved::Nothing);
        let _ = app.update(Message::ShowAddServer);
        let _ = app.update(Message::AddServer(add_server::Message::Proxy));
        let _ = app.set_policy(Arc::new(blocked()));
        assert!(app.policy.is_blocked() && app.modals.is_empty());
        let _ = app.open_proxy();
        assert!(app.modals.is_empty());
        let _ = app.update(Message::Proxy(P::Mode(ProxyMode::None)));
        assert!(take(&orders).is_empty());
    }

    /// A policy that asks for a newer version.
    fn blocked() -> Policy {
        let version = RawValue::String("999.0.0".into());
        let source = Snapshot::new(SourceId::Test("admin".into()), Trust::Full);
        resolve(
            &[source.with("MinimumVersion", version)],
            &crate::policy::context(),
        )
    }
}
