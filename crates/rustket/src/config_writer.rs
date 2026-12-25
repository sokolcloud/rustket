//! Serialised config writes: one background thread writes the latest
//! snapshot of `AppConfig` + `UiState`, so concurrent saves can never land an
//! older snapshot after a newer one. A `config.toml` that was not read is never
//! overwritten: only what a person does saves over it, and it is moved aside
//! first.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use rustket_core::config::{AppConfig, ConfigError};

use crate::ui_state::UiState;

enum Cmd {
    Save {
        snapshot: Box<(AppConfig, UiState)>,
        /// A person did something.
        asked: bool,
    },
    Flush(mpsc::Sender<()>),
}

pub struct ConfigWriter {
    tx: mpsc::Sender<Cmd>,
}

impl ConfigWriter {
    /// `ours`: the config in memory came from the file in `dir`; otherwise it
    /// could not be read, or there was none (its folder can come later).
    pub fn spawn(dir: PathBuf, mut ours: bool) -> Option<Self> {
        let (tx, rx) = mpsc::channel::<Cmd>();
        std::thread::Builder::new()
            .name("rustket-config".into())
            .spawn(move || {
                // Kept over a save that failed: the next one makes up for it.
                let mut any_asked = false;
                while let Ok(cmd) = rx.recv() {
                    let mut latest = None;
                    let mut flushes = Vec::new();
                    let mut next = Some(cmd);
                    // Coalesce everything queued so far into the newest snapshot.
                    while let Some(c) = next {
                        match c {
                            Cmd::Save { snapshot, asked } => {
                                latest = Some(snapshot);
                                any_asked |= asked;
                            }
                            Cmd::Flush(ack) => flushes.push(ack),
                        }
                        next = rx.try_recv().ok();
                    }
                    if let Some(s) = latest.filter(|_| ours || any_asked) {
                        let (cfg, ui) = *s;
                        match save_config(&cfg, &dir, ours) {
                            Ok(()) => ours = true,
                            Err(e) => tracing::error!(error = %e, "saving config failed"),
                        }
                        if let Err(e) = ui.save(&dir) {
                            tracing::warn!(error = %e, "saving ui state failed");
                        }
                    }
                    for ack in flushes {
                        let _ = ack.send(());
                    }
                }
            })
            .map_err(|e| tracing::error!(error = %e, "cannot start the config writer"))
            .ok()?;
        Some(Self { tx })
    }

    /// Saves what a person did.
    pub fn save(&self, cfg: AppConfig, ui: UiState) {
        self.send(cfg, ui, true);
    }

    /// A save nobody asked for: dropped while the file is not ours. The next
    /// [`Self::save`] writes the whole config, so what it held is in there.
    pub fn save_unasked(&self, cfg: AppConfig, ui: UiState) {
        self.send(cfg, ui, false);
    }

    fn send(&self, cfg: AppConfig, ui: UiState, asked: bool) {
        let snapshot = Box::new((cfg, ui));
        let _ = self.tx.send(Cmd::Save { snapshot, asked });
    }

    /// Waits until every queued save is on disk (tests, shutdown).
    pub fn flush(&self) {
        let (ack, done) = mpsc::channel();
        if self.tx.send(Cmd::Flush(ack)).is_ok() {
            let _ = done.recv_timeout(Duration::from_secs(5));
        }
    }
}

/// A file that cannot be moved aside stays as it is, and nothing is written.
fn save_config(cfg: &AppConfig, dir: &Path, ours: bool) -> Result<(), ConfigError> {
    if !ours {
        AppConfig::move_unread_aside(dir)?;
    }
    cfg.save(dir)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rustket_core::config::{CONFIG_FILE, ServerEntry};

    /// Review #17: the newest snapshot always wins.
    #[test]
    fn latest_snapshot_wins() {
        let dir = tempfile::tempdir().unwrap();
        let w = ConfigWriter::spawn(dir.path().to_owned(), false).unwrap();
        let mut cfg = AppConfig::default();
        for i in 0..50 {
            cfg.servers.clear();
            cfg.add_server(ServerEntry::new(format!("https://s{i}.example"), "x"));
            w.save(cfg.clone(), UiState::default());
        }
        w.flush();
        let disk = AppConfig::load(dir.path()).unwrap();
        assert_eq!(disk.servers[0].url, "https://s49.example");
    }

    fn with_url(url: &str) -> AppConfig {
        let mut cfg = AppConfig::default();
        cfg.add_server(ServerEntry::new(url, "x"));
        cfg
    }

    /// What is kept of files moved aside.
    fn aside(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap())
            .filter(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                name.starts_with("config.toml.broken-")
            })
            .map(|e| std::fs::read_to_string(e.path()).unwrap())
            .collect()
    }

    /// A file nobody read stays until a person does something, and is then
    /// kept under another name, once.
    #[test]
    fn a_file_that_was_not_read_is_never_overwritten() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("later");
        let file = dir.join(CONFIG_FILE);
        let w = ConfigWriter::spawn(dir.clone(), false).unwrap();
        w.save_unasked(with_url("https://a.example"), UiState::default());
        w.flush();
        assert!(!dir.exists());

        std::fs::create_dir(&dir).unwrap();
        std::fs::write(&file, "theirs").unwrap();
        w.save_unasked(with_url("https://b.example"), UiState::default());
        w.flush();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "theirs");
        assert!(!dir.join(crate::ui_state::FILE).exists());

        w.save(with_url("https://c.example"), UiState::default());
        w.flush();
        let url = || AppConfig::load(&dir).unwrap().servers[0].url.clone();
        assert_eq!(url(), "https://c.example");
        assert_eq!(aside(&dir), ["theirs"]);

        w.save_unasked(with_url("https://d.example"), UiState::default());
        w.flush();
        assert_eq!(url(), "https://d.example");
        w.save(with_url("https://e.example"), UiState::default());
        w.flush();
        assert_eq!(url(), "https://e.example");
        assert_eq!(aside(&dir), ["theirs"]);
        assert!(!AppConfig::never_saved(&dir));
    }

    /// A config that was read is saved by both.
    #[test]
    fn a_file_that_was_read_is_saved_without_a_person() {
        let dir = tempfile::tempdir().unwrap();
        with_url("https://a.example").save(dir.path()).unwrap();
        let w = ConfigWriter::spawn(dir.path().to_owned(), true).unwrap();
        w.save_unasked(with_url("https://b.example"), UiState::default());
        w.flush();
        let disk = AppConfig::load(dir.path()).unwrap();
        assert_eq!(disk.servers[0].url, "https://b.example");
        assert!(aside(dir.path()).is_empty());
    }

    /// A file that cannot be moved aside is not written over.
    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_moved_stays() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(CONFIG_FILE);
        std::fs::write(&file, "theirs").unwrap();
        let mode = |m| std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(m));
        mode(0o500).unwrap();
        // Root may write anywhere.
        if std::fs::write(dir.path().join("probe"), "").is_ok() {
            return;
        }
        let w = ConfigWriter::spawn(dir.path().to_owned(), false).unwrap();
        w.save(with_url("https://a.example"), UiState::default());
        w.flush();
        mode(0o700).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "theirs");
        // The next save makes up for the one that failed, whoever asked for it.
        w.save_unasked(with_url("https://b.example"), UiState::default());
        w.flush();
        assert_eq!(aside(dir.path()), ["theirs"]);
        let disk = AppConfig::load(dir.path()).unwrap();
        assert_eq!(disk.servers[0].url, "https://b.example");
    }
}
