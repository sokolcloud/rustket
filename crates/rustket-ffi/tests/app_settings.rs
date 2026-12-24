//! The app's theme, language, clock and notifications (`Rustket.app_settings`,
//! `set_app_settings`): the read before `start`, the write, a restart.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustket_ffi::{AppLanguage, AppSettings, ClockMode, HostDirs, Rustket, ThemeMode};
use support::{block_on_foreign, dirs};

const DEFAULTS: AppSettings = AppSettings {
    theme: ThemeMode::System,
    language: AppLanguage::System,
    clock: ClockMode::Device,
    notifications: true,
};

fn config_file(dirs: &HostDirs) -> PathBuf {
    Path::new(&dirs.config_dir).join("config.toml")
}

fn started(dirs: &HostDirs) -> Arc<Rustket> {
    let rk = Rustket::with_memory_secrets(dirs.clone()).unwrap();
    let r = rk.clone();
    block_on_foreign(async move { r.start().await }).unwrap();
    rk
}

/// `suspend` flushes the config writer; `resume` undoes the suspension.
fn flush(rk: &Arc<Rustket>) {
    let r = rk.clone();
    block_on_foreign(async move { r.suspend().await }).unwrap();
    rk.resume();
}

/// Waits until the config file satisfies `cond` and returns its text.
fn wait_file(path: &Path, cond: impl Fn(&str) -> bool) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let text = std::fs::read_to_string(path).unwrap_or_default();
        if cond(&text) {
            return text;
        }
        assert!(
            Instant::now() < deadline,
            "config file not as expected: {text}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn app_settings_without_a_file_are_the_defaults() {
    let dirs = dirs("app-settings-none");
    let rk = Rustket::with_memory_secrets(dirs.clone()).unwrap();
    assert_eq!(rk.app_settings(), DEFAULTS);
    let rk = started(&dirs);
    assert_eq!(rk.app_settings(), DEFAULTS);
}

#[test]
fn app_settings_before_start_read_the_file() {
    let dirs = dirs("app-settings-early");
    std::fs::write(
        config_file(&dirs),
        "[ui]\ntheme = \"dark\"\nlanguage = \"th\"\nclock_24h = false\nclock_follows_device = false\n",
    )
    .unwrap();
    let rk = Rustket::with_memory_secrets(dirs.clone()).unwrap();
    let early = AppSettings {
        theme: ThemeMode::Dark,
        language: AppLanguage::Thai,
        clock: ClockMode::H12,
        notifications: true,
    };
    assert_eq!(rk.app_settings(), early);
    // Read once: a change of the file before `start` is not seen.
    std::fs::write(config_file(&dirs), "[ui]\ntheme = \"light\"\n").unwrap();
    assert_eq!(rk.app_settings(), early);
    // After `start` the loaded config answers.
    let r = rk.clone();
    block_on_foreign(async move { r.start().await }).unwrap();
    assert_eq!(
        rk.app_settings(),
        AppSettings {
            theme: ThemeMode::Light,
            ..DEFAULTS
        }
    );
}

#[test]
fn a_broken_or_oversized_file_reads_as_the_defaults() {
    for (name, content) in [
        ("toml", b"[ui\ntheme = \"dark\"\n".to_vec()),
        (
            "utf8",
            b"[ui]\ntheme = \"dark\"\nlanguage = \"\xff\"\n".to_vec(),
        ),
        ("value", b"[ui]\ntheme = 7\nlanguage = [1]\n".to_vec()),
        (
            "long",
            [
                b"[ui]\ntheme = \"dark\"\n".as_slice(),
                &vec![b'#'; 4 * 1024 * 1024],
            ]
            .concat(),
        ),
    ] {
        let dirs = dirs(&format!("app-settings-broken-{name}"));
        std::fs::write(config_file(&dirs), &content).unwrap();
        let rk = Rustket::with_memory_secrets(dirs.clone()).unwrap();
        assert_eq!(rk.app_settings(), DEFAULTS, "{name}");
        // The early read leaves the file where it is.
        assert_eq!(
            std::fs::read(config_file(&dirs)).unwrap(),
            content,
            "{name}"
        );
    }
}

#[test]
fn the_early_read_creates_nothing() {
    let base = dirs("app-settings-nothing");
    let missing = |sub: &str| {
        Path::new(&base.config_dir)
            .parent()
            .unwrap()
            .join("absent")
            .join(sub)
            .to_string_lossy()
            .into_owned()
    };
    let dirs = HostDirs {
        config_dir: missing("config"),
        data_dir: missing("data"),
        cache_dir: missing("cache"),
    };
    let rk = Rustket::with_memory_secrets(dirs.clone()).unwrap();
    assert_eq!(rk.app_settings(), DEFAULTS);
    rk.set_app_settings(AppSettings {
        theme: ThemeMode::Dark,
        ..DEFAULTS
    });
    assert_eq!(rk.app_settings(), DEFAULTS);
    drop(rk);
    assert!(
        !Path::new(&base.config_dir)
            .parent()
            .unwrap()
            .join("absent")
            .exists()
    );
}

#[test]
fn set_before_start_is_ignored() {
    let dirs = dirs("app-settings-before");
    let rk = Rustket::with_memory_secrets(dirs.clone()).unwrap();
    rk.set_app_settings(AppSettings {
        theme: ThemeMode::Dark,
        language: AppLanguage::Russian,
        clock: ClockMode::H24,
        notifications: false,
    });
    assert_eq!(rk.app_settings(), DEFAULTS);
    let r = rk.clone();
    block_on_foreign(async move { r.start().await }).unwrap();
    assert_eq!(rk.app_settings(), DEFAULTS);
    drop(rk);
    assert!(!config_file(&dirs).exists());
}

#[test]
fn set_app_settings_survives_a_restart() {
    let dirs = dirs("app-settings-restart");
    let rk = started(&dirs);
    let chosen = AppSettings {
        theme: ThemeMode::Light,
        language: AppLanguage::Chinese,
        clock: ClockMode::H12,
        notifications: false,
    };
    rk.set_app_settings(chosen);
    assert_eq!(rk.app_settings(), chosen);
    flush(&rk);
    wait_file(&config_file(&dirs), |t| t.contains("theme = \"light\""));
    drop(rk);
    let again = Rustket::with_memory_secrets(dirs.clone()).unwrap();
    assert_eq!(again.app_settings(), chosen);
    let r = again.clone();
    block_on_foreign(async move { r.start().await }).unwrap();
    assert_eq!(again.app_settings(), chosen);
    let text = std::fs::read_to_string(config_file(&dirs)).unwrap();
    assert!(text.contains("theme = \"light\""), "{text}");
    assert!(text.contains("language = \"zh\""), "{text}");
    assert!(text.contains("desktop_notifications = false"), "{text}");
}

#[test]
fn notifications_before_start_read_the_file() {
    let dirs = dirs("app-settings-notifications");
    std::fs::write(config_file(&dirs), "[ui]\ndesktop_notifications = false\n").unwrap();
    let rk = Rustket::with_memory_secrets(dirs.clone()).unwrap();
    assert!(!rk.app_settings().notifications);
    let r = rk.clone();
    block_on_foreign(async move { r.start().await }).unwrap();
    assert!(!rk.app_settings().notifications);
    rk.set_app_settings(AppSettings {
        notifications: true,
        ..rk.app_settings()
    });
    assert!(rk.app_settings().notifications);
    flush(&rk);
    wait_file(&config_file(&dirs), |t| {
        t.contains("desktop_notifications = true")
    });
}

#[test]
fn an_unknown_language_reads_as_system() {
    let dirs = dirs("app-settings-unknown");
    std::fs::write(config_file(&dirs), "[ui]\nlanguage = \"de\"\n").unwrap();
    let rk = Rustket::with_memory_secrets(dirs.clone()).unwrap();
    assert_eq!(rk.app_settings().language, AppLanguage::System);
    let r = rk.clone();
    block_on_foreign(async move { r.start().await }).unwrap();
    assert_eq!(rk.app_settings().language, AppLanguage::System);
    // A write that changes only the theme leaves the stored language alone.
    rk.set_app_settings(AppSettings {
        theme: ThemeMode::Dark,
        ..rk.app_settings()
    });
    flush(&rk);
    let text = wait_file(&config_file(&dirs), |t| t.contains("theme = \"dark\""));
    assert!(text.contains("language = \"de\""), "{text}");
    // Choosing System writes it.
    rk.set_app_settings(AppSettings {
        language: AppLanguage::English,
        ..rk.app_settings()
    });
    rk.set_app_settings(AppSettings {
        language: AppLanguage::System,
        ..rk.app_settings()
    });
    flush(&rk);
    let text = wait_file(&config_file(&dirs), |t| t.contains("language = \"system\""));
    assert!(!text.contains("\"de\""), "{text}");
}

#[test]
fn a_write_that_changes_nothing_writes_nothing() {
    let dirs = dirs("app-settings-same");
    let rk = started(&dirs);
    rk.set_app_settings(rk.app_settings());
    flush(&rk);
    assert!(!config_file(&dirs).exists());
}

#[test]
fn clock_modes_map_to_the_two_fields() {
    let dirs = dirs("app-settings-clock");
    let rk = started(&dirs);
    // The value of `key` in the `[ui]` table (the file has no other with
    // these keys).
    let field = |text: &str, key: &str| {
        let prefix = format!("{key} = ");
        text.lines()
            .find_map(|l| l.strip_prefix(&prefix))
            .map(|v| v.trim() == "true")
    };
    let fields = |text: &str| {
        (
            field(text, "clock_follows_device"),
            field(text, "clock_24h"),
        )
    };
    // `suspend` waits a bounded time for the file: a slow disk ends its save
    // later.
    let check = |clock, expected: (Option<bool>, Option<bool>)| {
        rk.set_app_settings(AppSettings { clock, ..DEFAULTS });
        assert_eq!(rk.app_settings().clock, clock);
        flush(&rk);
        wait_file(&config_file(&dirs), |t| fields(t) == expected);
    };
    check(ClockMode::H12, (Some(false), Some(false)));
    check(ClockMode::H24, (Some(false), Some(true)));
    // Device keeps the 24-hour field as it was and drops the line of the
    // other (written only when false).
    check(ClockMode::H12, (Some(false), Some(false)));
    check(ClockMode::Device, (None, Some(false)));
    check(ClockMode::H24, (Some(false), Some(true)));
    check(ClockMode::Device, (None, Some(true)));
}

/// The early read does not log the parser's warnings, which quote the file:
/// a marker inside a value of the wrong type reaches no log line.
#[test]
fn the_early_read_logs_nothing_of_the_file() {
    const MARK: &str = "early-mark-5b2e";
    let logs = support::account::logs();
    let dirs = dirs("app-settings-quiet");
    std::fs::write(
        config_file(&dirs),
        format!("[ui]\ntheme = \"dark\"\nclock_24h = \"{MARK}\"\n"),
    )
    .unwrap();
    let rk = Rustket::with_memory_secrets(dirs).unwrap();
    assert_eq!(rk.app_settings().theme, ThemeMode::Dark);
    for line in logs.flushed_since_start() {
        assert!(!line.contains(MARK), "{line}");
    }
}
