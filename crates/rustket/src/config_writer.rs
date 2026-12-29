//! Serialised config writes: one background thread writes the latest
//! snapshot of `AppConfig` + `UiState`, so concurrent saves can never land an
//! older snapshot after a newer one. A `config.toml` that was not read is never
//! overwritten: only what a person does saves over it, and it is moved aside
//! first. What other installations noted in it is written as the file has it.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use rustket_core::config::{AppConfig, CONFIG_FILE, ConfigError};

use crate::ui_state::UiState;

/// How long a quit waits for the disk; a test, beside others on a busy one,
/// for as long as it takes.
const FLUSH_WAIT: Duration = Duration::from_secs(if cfg!(test) { 120 } else { 5 });

/// The largest file whose notes are read before a save.
const MAX_READ: u64 = 4 * 1024 * 1024;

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
                // The deletions of this installation in the snapshots since the
                // last save, also of those that no save wrote.
                let mut followed: Vec<String> = Vec::new();
                while let Ok(cmd) = rx.recv() {
                    let mut latest = None;
                    let mut flushes = Vec::new();
                    let mut next = Some(cmd);
                    // Coalesce everything queued so far into the newest snapshot.
                    while let Some(c) = next {
                        match c {
                            Cmd::Save { snapshot, asked } => {
                                for key in snapshot.0.own_deletions() {
                                    if !followed.contains(key) {
                                        followed.push(key.clone());
                                    }
                                }
                                latest = Some(snapshot);
                                any_asked |= asked;
                            }
                            Cmd::Flush(ack) => flushes.push(ack),
                        }
                        next = rx.try_recv().ok();
                    }
                    if let Some(s) = latest.filter(|_| ours || any_asked) {
                        let (mut cfg, ui) = *s;
                        match save_config(&mut cfg, &dir, ours, &followed) {
                            Ok(()) => {
                                ours = true;
                                // Without an id its deletions lie among those
                                // of others, and are told from them only here.
                                if cfg.installation.is_some() {
                                    followed.clear();
                                }
                            }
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
            let _ = done.recv_timeout(FLUSH_WAIT);
        }
    }
}

/// A file that cannot be moved aside stays as it is, and nothing is written.
fn save_config(
    cfg: &mut AppConfig,
    dir: &Path,
    ours: bool,
    followed: &[String],
) -> Result<(), ConfigError> {
    if !ours {
        AppConfig::move_unread_aside(dir)?;
    } else if let Some(text) = present_text(dir) {
        cfg.take_foreign_notes(&text, followed, chrono::Utc::now().timestamp());
    }
    cfg.save(dir)
}

/// The file as it is now; `None` when it cannot be read or is too large. It is
/// only looked at, never repaired or moved.
fn present_text(dir: &Path) -> Option<String> {
    let file = std::fs::File::open(dir.join(CONFIG_FILE)).ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_READ + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_READ {
        return None;
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rustket_core::config::ServerEntry;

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

    /// A config as the installation `id` has it, and the workspace in it.
    fn of(id: &str, dir: &Path) -> (AppConfig, rustket_core::ServerId) {
        let mut cfg = AppConfig::load(dir).unwrap();
        cfg.set_installation(id.into(), false, 0);
        let sid = cfg.servers[0].id.clone();
        (cfg, sid)
    }

    /// Who noted a sign-out in the file.
    fn noted(dir: &Path) -> Vec<String> {
        let text = std::fs::read_to_string(dir.join(CONFIG_FILE)).unwrap();
        let cfg = AppConfig::parse(&text).unwrap();
        let marks = cfg.servers[0].signed_out.iter();
        marks.map(|m| m.installation.clone()).collect()
    }

    /// Two programs that share the folder write their whole config, and each
    /// leaves the other's notes as that one wrote them.
    #[test]
    fn two_programs_keep_each_others_notes() {
        let dir = tempfile::tempdir().unwrap();
        with_url("https://a.example").save(dir.path()).unwrap();
        let now = chrono::Utc::now().timestamp();
        let (mut a, sid) = of("a", dir.path());
        a.mark_signed_out(&sid, "U1", now);
        a.save(dir.path()).unwrap();
        let (mut b, _) = of("b", dir.path());
        let spawn = || ConfigWriter::spawn(dir.path().to_owned(), true).unwrap();
        let (wa, wb) = (spawn(), spawn());
        let save = |w: &ConfigWriter, cfg: &AppConfig| {
            w.save(cfg.clone(), UiState::default());
            w.flush();
        };
        a.signed_in(&sid);
        save(&wa, &a);
        save(&wb, &b);
        assert_eq!(noted(dir.path()), [""; 0], "it does not come back");
        a.mark_signed_out(&sid, "U1", now);
        save(&wa, &a);
        b.mark_signed_out(&sid, "U1", now);
        save(&wb, &b);
        save(&wa, &a);
        assert_eq!(noted(dir.path()), ["a", "b"], "nor is one lost");
    }

    /// A file that says nothing is written over from memory, as ever, and is
    /// neither moved nor repaired first.
    #[test]
    fn a_file_that_says_nothing_is_written_over() {
        let now = chrono::Utc::now().timestamp();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(CONFIG_FILE);
        with_url("https://a.example").save(dir.path()).unwrap();
        let (mut cfg, sid) = of("b", dir.path());
        cfg.mark_signed_out(&sid, "U1", now);
        cfg.owe_revocation(&format!("rustket-revoke:a:U1:{now}-b-x"));
        cfg.mark_secret_deletion("theirs");
        cfg.save(dir.path()).unwrap();
        let (cfg, _) = of("a", dir.path());
        assert_eq!((cfg.owed_revocations.len(), cfg.to_delete.len()), (1, 1));
        let whole = std::fs::read_to_string(&file).unwrap();
        // One without the notes, but too large: also its beginning alone is a
        // config that has none.
        let large = format!("version = 1\n#{}\n", " ".repeat(MAX_READ as usize));
        let large = large + "[[servers]]\nid = \"" + sid.as_str() + "\"\n";
        let damaged: [Option<&[u8]>; 5] = [
            None,
            Some(b""),
            Some(b"version = 1\n[[servers"),
            Some(b"version = 1 # \xff"),
            Some(large.as_bytes()),
        ];
        let w = ConfigWriter::spawn(dir.path().to_owned(), true).unwrap();
        for bytes in damaged {
            match bytes {
                Some(bytes) => std::fs::write(&file, bytes).unwrap(),
                None => std::fs::remove_file(&file).unwrap(),
            }
            w.save_unasked(cfg.clone(), UiState::default());
            w.flush();
            assert_eq!(std::fs::read_to_string(&file).unwrap(), whole);
            assert!(aside(dir.path()).is_empty());
        }
    }

    /// Without an id a deletion lies in the file as anybody's: once it is done
    /// here, it does not come back from there.
    #[test]
    fn a_deletion_done_without_an_id_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = with_url("https://a.example");
        cfg.save(dir.path()).unwrap();
        let w = ConfigWriter::spawn(dir.path().to_owned(), true).unwrap();
        let listed = |cfg: &AppConfig| {
            w.save(cfg.clone(), UiState::default());
            w.flush();
            AppConfig::load(dir.path())
                .unwrap()
                .pending_secret_deletions
        };
        cfg.mark_secret_deletion("key");
        assert_eq!(listed(&cfg), ["key"]);
        cfg.clear_secret_deletions(&["key".into()]);
        assert_eq!(listed(&cfg), [""; 0]);
        assert_eq!(listed(&cfg), [""; 0], "nor later");
    }

    /// An older version's deletion that was followed here before any save
    /// reached the disk does not stay in the file for others to follow.
    #[test]
    fn a_deletion_followed_before_the_save_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let mut older = with_url("https://a.example");
        older.mark_secret_deletion("key");
        older.save(dir.path()).unwrap();
        let mut cfg = AppConfig::load(dir.path()).unwrap();
        cfg.set_installation("a".into(), true, 0);
        let file = dir.path().join(CONFIG_FILE);
        let listed = || std::fs::read_to_string(&file).unwrap().contains("\"key\"");
        let w = ConfigWriter::spawn(dir.path().to_owned(), true).unwrap();
        // The first save fails.
        let away = dir.path().join("away");
        std::fs::rename(&file, &away).unwrap();
        std::fs::create_dir(&file).unwrap();
        w.save(cfg.clone(), UiState::default());
        w.flush();
        std::fs::remove_dir(&file).unwrap();
        std::fs::rename(&away, &file).unwrap();
        assert!(listed());
        cfg.clear_secret_deletions(&["key".into()]);
        w.save(cfg.clone(), UiState::default());
        w.flush();
        assert!(!listed());
        // An older version notes it again: that one is its own.
        older.save(dir.path()).unwrap();
        w.save(cfg, UiState::default());
        w.flush();
        assert!(listed());
    }
}
