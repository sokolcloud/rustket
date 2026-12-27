//! `Rustket.app_settings` and `set_app_settings`: the app's theme, language,
//! clock and notifications, kept in the shared config (`dto::app_settings`).
//!
//! Before `start` has loaded the config, the read answers from one bounded
//! read of `<config_dir>/config.toml` with the core's parser, made once and
//! cached; after it the loaded config answers. The early read creates
//! nothing, writes nothing and fails into the defaults. `Rustket.terms_pending`
//! (`legal`), `Rustket.push_note` and `push_expected` (`push`: whose push it
//! is) answer from the same read.

use std::io::Read;
use std::path::Path;
use std::sync::OnceLock;

use rustket_core::config::{AppConfig, CONFIG_FILE};

use crate::Rustket;
use crate::dto::app_settings::AppSettings;
use crate::push::{PushAccount, push_accounts};

/// Most bytes the early read takes; a longer file gives the defaults. The
/// core's loader has no bound; a config file is a few KiB.
pub(crate) const MAX_EARLY_READ: u64 = 4 * 1024 * 1024;

/// What the file says before `start`, read once per `Rustket`.
#[derive(Default)]
pub(crate) struct EarlySettings(OnceLock<Early>);

struct Early {
    settings: AppSettings,
    terms_pending: bool,
    accounts: Vec<PushAccount>,
}

impl Default for Early {
    fn default() -> Self {
        Self {
            settings: AppSettings::default(),
            terms_pending: true,
            accounts: Vec::new(),
        }
    }
}

impl EarlySettings {
    fn get(&self, config_dir: &str) -> &Early {
        self.0.get_or_init(|| read_early(Path::new(config_dir)))
    }

    /// Whether the terms are pending by the early read.
    pub(crate) fn terms_pending(&self, config_dir: &str) -> bool {
        self.get(config_dir).terms_pending
    }

    /// The configured servers by the early read, for the choice of a push's account.
    pub(crate) fn push_accounts(&self, config_dir: &str) -> Vec<PushAccount> {
        self.get(config_dir).accounts.clone()
    }
}

/// The settings of `dir/config.toml`, whether its terms are pending and its
/// accounts, or the defaults (pending, no account) when the file is missing, not a plain file, longer
/// than [`MAX_EARLY_READ`], not UTF-8 or not TOML. The parser's own warnings
/// are not logged: they may quote the file.
fn read_early(dir: &Path) -> Early {
    let path = dir.join(CONFIG_FILE);
    let text = (|| {
        if !std::fs::metadata(&path).ok()?.is_file() {
            return None;
        }
        let mut bytes = Vec::new();
        std::fs::File::open(&path)
            .ok()?
            .take(MAX_EARLY_READ + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() as u64 > MAX_EARLY_READ {
            return None;
        }
        String::from_utf8(bytes).ok()
    })();
    let Some(text) = text else {
        return Early::default();
    };
    tracing::subscriber::with_default(tracing::subscriber::NoSubscriber::default(), || {
        AppConfig::parse(&text)
    })
    .map(|c| Early {
        settings: AppSettings::from(&c.ui),
        terms_pending: rustket_core::legal::terms_pending(&c),
        accounts: push_accounts(&c),
    })
    .unwrap_or_default()
}

#[uniffi::export]
impl Rustket {
    /// The app's theme, language, clock and notifications. Also before `start`: then read
    /// once from the config file (a small synchronous file read; any failure
    /// gives the defaults) and kept until `start` has loaded the config.
    pub fn app_settings(&self) -> AppSettings {
        self.shared
            .config
            .read(|c| AppSettings::from(&c.ui))
            .unwrap_or_else(|_| self.early_settings.get(&self.dirs.config_dir).settings)
    }

    /// Saves the app's theme, language, clock and notifications; only those that differ
    /// from what `app_settings` reads are written, so a stored language this
    /// version does not know stays while the language is not changed.
    /// Changes no snapshot. Ignored before `start`.
    pub fn set_app_settings(&self, settings: AppSettings) {
        let config = &self.shared.config;
        if config
            .read(|c| AppSettings::from(&c.ui) == settings)
            .unwrap_or(true)
        {
            return;
        }
        if let Err(e) = config.edit(|c| settings.apply(&mut c.ui)) {
            tracing::debug!(error = %e, "app settings not saved");
        }
    }
}
