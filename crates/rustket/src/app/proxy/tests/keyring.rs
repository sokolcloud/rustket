//! The password over several starts, with a keyring that outlives the app, can be away and can
//! refuse to write.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

use rustket_core::secrets::{
    HostSecretError, HostSecrets, HostStore, KeyringStore, open_report_with,
};

use super::*;

#[derive(Default)]
struct Ring {
    map: Mutex<HashMap<String, Vec<u8>>>,
    away: AtomicBool,
    /// It opens and is read, and takes and deletes nothing.
    fixed: AtomicBool,
}

impl Ring {
    fn writes(&self, key: &str) -> Result<(), HostSecretError> {
        if self.away.load(SeqCst) || self.fixed.load(SeqCst) && key == SECRET_KEY {
            return Err(HostSecretError::Unavailable("locked".into()));
        }
        Ok(())
    }

    fn password(&self) -> Option<String> {
        let map = self.map.lock().unwrap();
        let secret: Secret = serde_json::from_slice(map.get(SECRET_KEY)?).unwrap();
        Some(secret.password)
    }
}

impl HostSecrets for Ring {
    fn get(&self, _: &str, key: &str) -> Result<Option<Vec<u8>>, HostSecretError> {
        if self.away.load(SeqCst) {
            return Err(HostSecretError::Unavailable("locked".into()));
        }
        Ok(self.map.lock().unwrap().get(key).cloned())
    }
    fn set(&self, _: &str, key: &str, value: &[u8]) -> Result<(), HostSecretError> {
        self.writes(key)?;
        self.map.lock().unwrap().insert(key.into(), value.into());
        Ok(())
    }
    fn delete(&self, _: &str, key: &str) -> Result<bool, HostSecretError> {
        self.writes(key)?;
        Ok(self.map.lock().unwrap().remove(key).is_some())
    }
}

fn admin(file: bool) -> Policy {
    let source = Snapshot::new(SourceId::Test("admin".into()), Trust::Full);
    resolve(
        &[source.with("AllowSecretsFile", RawValue::Bool(file))],
        &crate::policy::context(),
    )
}

struct Home {
    dir: tempfile::TempDir,
    ring: Arc<Ring>,
}

struct Run<'a> {
    app: App,
    home: &'a Home,
}

impl Home {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = AppConfig::default();
        crate::legal::accept_terms(&mut cfg);
        cfg.save(dir.path()).unwrap();
        Self {
            dir,
            ring: Arc::default(),
        }
    }

    /// The program starts; `file`: the policy lets passwords into a file.
    async fn start(&self, file: bool) -> Run<'_> {
        let (mut app, _) = App::new(Flags {
            config_dir: Some(self.dir.path().to_owned()),
            cache_dir: Some(self.dir.path().join("cache")),
            secrets: SecretsMode::Memory,
            policy: Arc::new(admin(file)),
            ..Flags::default()
        });
        let policy = app.secrets_file_policy();
        let asks = app.wants_proxy_password();
        let ring: Arc<dyn HostSecrets> = self.ring.clone();
        let data = self.dir.path().join("data");
        let ready = tokio::task::spawn_blocking(move || {
            let ring = KeyringStore::with_store(HostStore::credential_store(ring), HashMap::new());
            let (store, _) = SwitchableStore::opened(open_report_with(ring, Some(data), policy));
            crate::app::secrets::read_secrets(store, vec![], vec![], asks)
        });
        let ready = ready.await.unwrap();
        let task = app.update(Message::SecretsReady(ready));
        written(&mut app, task).await;
        settings(&mut app);
        Run { app, home: self }
    }

    /// The password in the file beside the keyring.
    fn in_file(&self) -> bool {
        std::fs::read_to_string(self.dir.path().join("data/secrets.json"))
            .is_ok_and(|text| text.contains(SECRET_KEY))
    }

    fn away(&self, away: bool) {
        self.ring.away.store(away, SeqCst);
    }
}

impl Run<'_> {
    /// Enters `user` and `password` for the proxy and saves.
    async fn save(&mut self, user: &str, password: &str) {
        let task = self.save_unanswered(user, password);
        written(&mut self.app, task).await;
    }

    fn save_unanswered(&mut self, user: &str, password: &str) -> Task<Message> {
        for m in [
            P::Mode(ProxyMode::Manual),
            P::Address("a.test".into()),
            P::User(user.into()),
            P::Password(password.into()),
        ] {
            let _ = click(&mut self.app, m);
        }
        click(&mut self.app, P::Save)
    }

    /// The password the process is told.
    fn in_force(&self) -> Option<&str> {
        match self.app.proxy.last.as_ref().unwrap() {
            Choice::Manual {
                sign_in: SignIn::Basic { password, .. },
                ..
            } => Some(password),
            _ => None,
        }
    }

    fn quit(mut self) {
        self.app.before_exit();
    }

    /// The deletion waits, here and in the settings file.
    fn marked(&mut self) -> bool {
        self.app.flush_config();
        let mut saved = AppConfig::load(self.home.dir.path()).unwrap();
        if let Some(id) = self.app.config.installation.clone() {
            saved.set_installation(id, false, 0);
        }
        let waits = saved.is_secret_deletion_pending(SECRET_KEY);
        assert_eq!(waits, deletion_waits(&self.app));
        waits
    }

    fn says_only(&self, key: &str) {
        for one in [
            "proxy_store_keyring",
            "proxy_store_file",
            "proxy_store_memory",
            "proxy_no_password",
            "proxy_password_unreadable",
            "secret_store_loading",
        ] {
            assert_eq!(
                says(&self.app, &format!("settings.{one}")),
                one == key,
                "{one}"
            );
        }
    }
}

#[tokio::test]
async fn with_a_keyring() {
    let home = Home::new();
    let mut run = home.start(true).await;
    run.save("me", "old").await;
    assert!(home.ring.password().as_deref() == Some("old") && !run.marked());
    run.says_only("proxy_store_keyring");
    run.quit();

    let mut run = home.start(true).await;
    assert_eq!(run.in_force(), Some("old"));
    run.says_only("proxy_store_keyring");
    run.save("me", "new").await;
    assert!(home.ring.password().as_deref() == Some("new") && !run.marked());
    run.save("", "").await;
    assert!(home.ring.password().is_none() && !run.marked());
    assert_eq!(run.in_force(), None);
    run.save("me", "third").await;

    // Back to the system: what was entered stays.
    let task = click(&mut run.app, P::Mode(ProxyMode::System));
    written(&mut run.app, task).await;
    assert_eq!(home.ring.password().as_deref(), Some("third"));
    run.quit();
    let mut run = home.start(true).await;
    assert!(run.app.proxy.last == Some(Choice::System));
    assert!(says(&run.app, "settings.proxy_password_unused"));
    let task = click(&mut run.app, P::Mode(ProxyMode::Manual));
    written(&mut run.app, task).await;
    let _ = click(&mut run.app, P::Save);
    assert_eq!(run.in_force(), Some("third"));
}

#[tokio::test]
async fn with_a_keyring_that_refuses() {
    let home = Home::new();
    let mut run = home.start(true).await;
    run.save("me", "old").await;
    home.ring.fixed.store(true, SeqCst);
    run.save("me", "new").await;
    assert_eq!(run.in_force(), Some("new"));
    run.says_only("proxy_store_memory");
    assert!(run.marked());
    // Once more, and it works: the deletion no longer waits.
    home.ring.fixed.store(false, SeqCst);
    let task = click(&mut run.app, P::Save);
    written(&mut run.app, task).await;
    assert!(home.ring.password().as_deref() == Some("new") && !run.marked());
    home.ring.fixed.store(true, SeqCst);
    run.save("me", "newer").await;
    run.quit();

    home.ring.fixed.store(false, SeqCst);
    let mut run = home.start(true).await;
    assert_eq!(run.in_force(), None);
    run.says_only("proxy_no_password");
    assert!(home.ring.password().is_none() && !run.marked());
}

/// One run without the keyring, with the file in its place or with memory alone. The Mac App
/// Store flavor has no file, whatever the policy allows.
#[tokio::test]
async fn with_a_keyring_that_is_away() {
    for allowed in [true, false] {
        let file = allowed && !cfg!(feature = "mas");
        for change in ["replace", "clear", "nothing"] {
            let what = format!("file allowed {allowed}, {change}");
            let home = Home::new();
            let mut run = home.start(allowed).await;
            run.save("me", "old").await;
            run.quit();

            home.away(true);
            let mut run = home.start(allowed).await;
            assert_eq!(run.in_force(), None, "{what}");
            run.says_only("proxy_password_unreadable");
            match change {
                "replace" => {
                    run.save("me", "new").await;
                    assert_eq!(run.in_force(), Some("new"));
                    let store = ["proxy_store_memory", "proxy_store_file"][usize::from(file)];
                    run.says_only(store);
                }
                "clear" => run.save("", "").await,
                _ => {}
            }
            assert_eq!(home.in_file(), file && change == "replace", "{what}");
            // A sign-out meanwhile.
            run.app.config.mark_secret_deletion("rustket:s:u");
            let task = run.app.purge_pending_secrets();
            written(&mut run.app, task).await;
            let left = Saved::read(run.app.secrets.as_ref().unwrap());
            assert_eq!(left.secret().is_some(), change == "replace", "{what}");
            // Only a store that lasts ends the deletion of the one in the keyring.
            let marked = change == "clear" || change == "replace" && !file;
            assert_eq!(run.marked(), marked, "{what}");
            run.quit();

            home.away(false);
            let mut run = home.start(allowed).await;
            let now = match change {
                "replace" if file => Some("new"),
                "nothing" => Some("old"),
                _ => None,
            };
            assert_eq!(run.in_force(), now, "{what}");
            assert_eq!(home.ring.password().as_deref(), now, "{what}");
            assert!(!run.marked() && !home.in_file(), "{what}");
            if change == "replace" && !file {
                run.says_only("proxy_no_password");
            }
        }
    }
}

/// The program ends while the keyring waits to be unlocked.
#[tokio::test]
async fn with_a_keyring_that_does_not_answer() {
    for (user, password) in [("me", "new"), ("", "")] {
        let home = Home::new();
        let mut run = home.start(true).await;
        run.save("me", "old").await;
        let _not_run = run.save_unanswered(user, password);
        if !user.is_empty() {
            run.says_only("secret_store_loading");
        }
        run.quit();
        let mut run = home.start(true).await;
        assert_eq!(run.in_force(), None);
        assert_eq!(
            says(&run.app, "settings.proxy_no_password"),
            !user.is_empty()
        );
        assert!(home.ring.password().is_none() && !run.marked());
    }
}

/// The one that is being stored is replaced: only the last one ends the deletion.
#[tokio::test]
async fn a_replaced_password_does_not_end_the_deletion() {
    let home = Home::new();
    let mut run = home.start(true).await;
    let first = run.save_unanswered("me", "new");
    let second = run.save_unanswered("me", "newer");
    let _ = run.app.update(Message::ProxyPasswordStored(Ok(())));
    assert!(run.marked());
    run.says_only("secret_store_loading");
    // The first has reported already; what it still does comes before.
    drop((first, second));
    run.quit();
}

/// The administrator forbids the file, and allows it again.
#[cfg(not(feature = "mas"))]
#[tokio::test]
async fn with_a_policy_that_changes() {
    let home = Home::new();
    let mut run = home.start(true).await;
    run.save("me", "old").await;
    run.quit();
    home.away(true);
    let mut run = home.start(true).await;
    run.save("me", "new").await;
    assert!(home.in_file() && !run.marked());

    let task = run.app.set_policy(Arc::new(admin(false)));
    written(&mut run.app, task).await;
    run.says_only("proxy_store_memory");
    // The keyring still has the old one.
    assert!(!home.in_file() && run.marked());

    let task = run.app.set_policy(Arc::new(admin(true)));
    written(&mut run.app, task).await;
    run.says_only("proxy_store_file");
    assert!(home.in_file() && !run.marked());

    // Entered while only memory is allowed: it goes into the file as soon as there is one.
    let task = run.app.set_policy(Arc::new(admin(false)));
    written(&mut run.app, task).await;
    run.save("me", "newer").await;
    let _not_run = run.app.set_policy(Arc::new(admin(true)));
    let _not_run = run.app.update(Message::SecretsPolicyApplied(
        false,
        SecretBackend::File,
        None,
    ));
    run.says_only("secret_store_loading");
    run.quit();

    home.away(false);
    let mut run = home.start(false).await;
    assert_eq!(run.in_force(), None);
    assert!(home.ring.password().is_none() && !run.marked());
}

/// A start that finds the password in the file and may only keep it in memory.
#[cfg(not(feature = "mas"))]
#[tokio::test]
async fn a_file_that_is_no_longer_allowed_at_the_start() {
    let home = Home::new();
    let mut run = home.start(true).await;
    run.save("me", "old").await;
    run.quit();
    home.away(true);
    let mut run = home.start(true).await;
    run.save("me", "new").await;
    run.quit();
    let mut run = home.start(false).await;
    assert_eq!(run.in_force(), Some("new"));
    assert!(!home.in_file() && run.marked());
    run.quit();
    home.away(false);
    let run = home.start(false).await;
    assert_eq!(run.in_force(), None);
    assert_eq!(home.ring.password(), None);
}

/// "Delete password" beside the two other choices: at once, and nothing else changes.
#[tokio::test]
async fn an_unused_password_can_be_deleted() {
    for mode in [ProxyMode::System, ProxyMode::None] {
        let home = Home::new();
        let mut run = home.start(true).await;
        run.save("me", "old").await;
        assert!(!says(&run.app, "settings.proxy_password_unused"));
        let _ = click(&mut run.app, P::Mode(mode));
        let label = t!("settings.proxy_password_delete");
        let card = proxy::view::card(None, &run.app.proxy_view_data());
        let clicked = crate::tree_probe::click_text(card, &label);
        assert!(clicked == Some(vec![P::DeletePassword]), "{clicked:?}");

        let orders = Orders::default();
        let list = Arc::clone(&orders);
        run.app.proxy.process = Some(Arc::new(move |o| list.lock().unwrap().push(o)));
        let task = click(&mut run.app, P::DeletePassword);
        assert!(run.marked(), "on disk before the store did anything");
        written(&mut run.app, task).await;
        assert!(home.ring.password().is_none() && !run.marked());
        assert!(take(&orders).is_empty());
        let is = ProxyPrefs {
            mode,
            bypass: String::new(),
            ..manual("me")
        };
        assert_eq!(run.app.config.proxy, is);
        assert!(!says(&run.app, "settings.proxy_password_unused"));
        let _ = click(&mut run.app, P::Mode(ProxyMode::Manual));
        let Screen::Settings(s) = &run.app.screen else {
            unreachable!()
        };
        let shown = proxy::view::card(s.proxy.as_deref(), &run.app.proxy_view_data());
        let text = t!("settings.proxy_no_password").into_owned();
        assert!(crate::tree_probe::texts(shown).contains(&text));
    }
}

/// A password that is cleared while only memory is used is gone from there, and comes to no file
/// later.
#[tokio::test]
async fn one_cleared_from_memory_is_gone() {
    let home = Home::new();
    home.away(true);
    let mut run = home.start(false).await;
    run.save("me", "new").await;
    let store = run.app.secrets.clone().unwrap();
    assert!(Saved::read(&store).secret().is_some());
    run.save("", "").await;
    assert!(Saved::read(&store) == Saved::Nothing);
    let task = run.app.set_policy(Arc::new(admin(true)));
    written(&mut run.app, task).await;
    assert!(!home.in_file());
}
