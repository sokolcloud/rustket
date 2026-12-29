//! Application configuration persisted as TOML in the XDG config directory
//! (`~/.config/rustket/config.toml` on Linux).
//!
//! Loading is tolerant field by field: a missing or invalid value (wrong type,
//! unknown enum variant from a newer version, hand-edit mistake) takes its
//! default with a warning while everything else — in particular the server list —
//! is kept; out-of-range values are sanitised. Only a file that is not TOML at
//! all is moved aside as `config.toml.broken-<unix-ts>`; one with a server that
//! cannot be read is copied there. Keys this version does
//! not know (written by a newer one) are preserved on save, and `version` is
//! never lowered. Saving writes a temporary file (mode 0600) next to the real
//! file (through a symlink), renames it over the old one and syncs the
//! directory. Secrets are never stored here (see [`crate::secrets`]).

use std::borrow::Cow;
use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use std::collections::{BTreeMap, HashMap, HashSet};

use rocketchat::bound::text::{ELLIPSIS, cut_owned, floor_char_boundary, label_cut_chars};
use serde::{Deserialize, Serialize};

use crate::installation::{self, AccountMark, ToDelete};

pub use crate::sidebar_layout::{
    GroupType, KeptThread, SectionId, SectionPrefs, SidebarGroup, ThreadsMode,
};

pub use crate::indicators::IndicatorScheme;

/// Name of the configuration file inside the config directory.
pub const CONFIG_FILE: &str = "config.toml";
/// Current schema version written by [`AppConfig::save`].
pub const CONFIG_VERSION: u32 = 1;
/// Maximum length of [`AppConfig::recent_emoji`].
pub const MAX_RECENT_EMOJI: usize = 36;
/// Maximum number of one installation's [`AppConfig::owed_revocations`].
pub const MAX_OWED_REVOCATIONS: usize = 32;
/// Maximum length of [`AppConfig::pending_secret_deletions`].
const MAX_PENDING_SECRET_DELETIONS: usize = 256;
/// Maximum length of [`AppConfig::removed_servers`].
const MAX_REMOVED_SERVERS: usize = 256;
/// Maximum length of [`AppConfig::recent_status_texts`].
pub const MAX_RECENT_STATUS_TEXTS: usize = 5;
/// Accepted range of [`UiPrefs::zoom`].
pub const ZOOM_RANGE: std::ops::RangeInclusive<f32> = 0.5..=3.0;
/// Accepted range of [`UiPrefs::image_cache_mb`].
pub const IMAGE_CACHE_MB_RANGE: std::ops::RangeInclusive<u32> = 50..=20_000;
/// Default of [`UiPrefs::image_cache_mb`].
pub const DEFAULT_IMAGE_CACHE_MB: u32 = 500;
/// Default of [`UiPrefs::sidebar_threads_limit`].
pub const DEFAULT_SIDEBAR_THREADS_LIMIT: u32 = 20;
/// Largest accepted [`UiPrefs::sidebar_threads_limit`] (0, no limit, is accepted too).
pub const MAX_SIDEBAR_THREADS_LIMIT: u32 = 500;
/// Largest accepted window width/height.
const MAX_WINDOW_SIDE: u32 = 32_768;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("config I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot serialize config: {0}")]
    Serialize(#[from] toml::ser::Error),
    #[error("no home directory to place the config in")]
    NoConfigDir,
}

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> ConfigError + '_ {
    move |source| ConfigError::Io {
        path: path.to_owned(),
        source,
    }
}

/// Stable, random, local identifier of a configured server. It never changes when
/// the URL or display name changes and is used in secret-store keys.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ServerId(pub String);

impl ServerId {
    pub fn new_random() -> Self {
        Self(rocketchat::ids::random_id())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ServerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A user-approved certificate pin: host and SHA-256 fingerprint (hex).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PinnedCertificate {
    pub host: String,
    pub sha256: String,
}

/// How the stored token of a server was obtained.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TokenKind {
    /// A login token: logging out may revoke it on the server.
    Login,
    /// A personal access token: logging out only forgets it locally (revoking
    /// it would break every other place the user configured it).
    Pat,
}

/// Characters of a server's name ([`server_name`]).
const MAX_SERVER_NAME: usize = 100;

/// A server's name as one line of at most 100 characters, without control
/// characters. Every server name is stored and loaded so.
pub fn server_name(name: &str) -> String {
    let clean = |c: char| if c.is_control() { ' ' } else { c };
    // Not more is read than a name of the longest characters can need.
    let head = &name[..floor_char_boundary(name, 16 * MAX_SERVER_NAME)];
    let mut out: String = head.chars().map(clean).collect();
    if let Some(at) = label_cut_chars(&out, MAX_SERVER_NAME) {
        cut_owned(&mut out, at, Some(ELLIPSIS));
    }
    out.trim().to_owned()
}

fn stored_name<S: serde::Serializer>(name: &str, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&server_name(name))
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerEntry {
    pub id: ServerId,
    /// Normalised server URL (as produced by `rocketchat::ServerUrl`).
    pub url: String,
    /// Shown in the server switcher; usually `Site_Name` ([`server_name`]).
    #[serde(serialize_with = "stored_name")]
    pub display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// Kind of the stored token; `None` (unknown, older configs) means: never
    /// revoke it on the server without asking.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_token_kind"
    )]
    pub token_kind: Option<TokenKind>,
    /// Who signed out, or whose sign-in the server ended, on which
    /// installation: nothing of it is saved there. Kept by the desktop, which
    /// leaves `user_id` in place ([`AppConfig::mark_signed_out`]).
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "lenient_vec"
    )]
    pub signed_out: Vec<AccountMark>,
    /// Whose token the open keyring of an installation did not have
    /// ([`AppConfig::note_no_token`]).
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "lenient_vec"
    )]
    pub no_saved_token: Vec<AccountMark>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_room: Option<String>,
    pub pinned_certificates: Vec<PinnedCertificate>,
    /// Threads the user keeps in the sidebar's Threads section, oldest first.
    /// Entries of every account that signed in here; read them through
    /// [`Self::kept_threads()`] (signed-in account only).
    #[serde(
        rename = "kept_threads",
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "lenient_vec"
    )]
    pub kept_threads_all_accounts: Vec<KeptThread>,
    /// Flag edits not known to be stored on the server yet (see
    /// [`crate::flags`]), per account; read them through
    /// [`Self::pending_flags()`].
    #[serde(
        rename = "pending_flags",
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "lenient_vec"
    )]
    pub pending_flags_all_accounts: Vec<PendingFlags>,
    /// Edits of the other synced blobs (`crate::service_sync`) not known to
    /// be stored yet, per account and key; read them through
    /// [`Self::pending_blob()`]. Flags keep `pending_flags`, which older
    /// versions read.
    #[serde(
        rename = "pending_service",
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "lenient_vec"
    )]
    pub pending_service_all_accounts: Vec<PendingBlob>,
    /// The status a notification pause set to busy, with the one to restore
    /// (`crate::quiet`).
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_opt"
    )]
    pub status_hold: Option<crate::quiet::StatusHold>,
    /// A custom status that clears itself (`crate::quiet`).
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_opt"
    )]
    pub status_expiry: Option<crate::quiet::StatusExpiry>,
    /// Users of this server whose generated E2E passphrase (not saved yet)
    /// stays in the secret store after the server ended their session or
    /// another user signed in here, each once: the removal of the server
    /// deletes those entries too. A purge takes out the users the store
    /// holds no such entry of. Read and written only by the mobile facade.
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "lenient_vec"
    )]
    pub e2e_kept_passphrases: Vec<String>,
    /// The plain `http` address the user agreed to sign in to; read it
    /// through [`Self::http_confirmed()`].
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_opt"
    )]
    pub http_confirmed_url: Option<String>,
    /// The address the server names itself by in its pushes
    /// ([`crate::deeplink::push_host`]), as its settings said at the last
    /// sync. It may be out of date, and it is the server's own claim.
    /// Written and read only by the mobile facade.
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_opt"
    )]
    pub site_url: Option<String>,
    /// Encrypted rooms of this server were written down
    /// (`crate::e2e::memory::Store`): a file that is not there then was lost.
    #[serde(skip_serializing_if = "is_false")]
    pub encrypted_rooms_kept: bool,
    /// Unix seconds.
    pub added_at: i64,
    pub sort_order: i32,
}

/// An account's pending flag edits: a [`crate::flags::FlagBlob`] as JSON
/// (TOML has no `null` for its tombstones).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingFlags {
    pub user_id: String,
    pub blob: String,
}

/// An account's pending edits of one synced blob: its `customFields` key
/// and the blob as JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingBlob {
    pub user_id: String,
    pub key: String,
    pub blob: String,
}

/// A pending-edits list entry (`PendingFlags`, `PendingBlob`).
trait PendingSlot {
    fn blob_mut(&mut self) -> &mut String;
}

impl PendingSlot for PendingFlags {
    fn blob_mut(&mut self) -> &mut String {
        &mut self.blob
    }
}

impl PendingSlot for PendingBlob {
    fn blob_mut(&mut self) -> &mut String {
        &mut self.blob
    }
}

/// Puts `json` into the entry at `pos` (a new one from `new` when there is
/// none), or removes the entry when `json` is `None`. Returns whether the
/// list changed.
fn set_pending<T: PendingSlot>(
    list: &mut Vec<T>,
    pos: Option<usize>,
    json: Option<String>,
    new: impl FnOnce() -> T,
) -> bool {
    match (pos, json) {
        (Some(i), None) => {
            list.remove(i);
            true
        }
        (None, None) => false,
        (Some(i), Some(json)) => {
            let slot = list[i].blob_mut();
            if *slot == json {
                return false;
            }
            *slot = json;
            true
        }
        (None, Some(json)) => {
            let mut entry = new();
            *entry.blob_mut() = json;
            list.push(entry);
            true
        }
    }
}

impl Default for ServerId {
    fn default() -> Self {
        Self::new_random()
    }
}

/// An unknown or invalid `token_kind` reads as `None` instead of failing the
/// whole config.
fn lenient_token_kind<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<TokenKind>, D::Error> {
    lenient_opt(d)
}

/// An unknown or invalid optional value reads as `None`.
pub(crate) fn lenient_opt<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let v = Option::<toml::Value>::deserialize(d)?;
    Ok(v.and_then(|v| v.try_into().ok()))
}

/// A list whose invalid elements are skipped (with a warning) instead of
/// failing the whole list. A value that is not a list fails as usual.
pub(crate) fn lenient_vec<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let list = Vec::<toml::Value>::deserialize(d)?;
    Ok(list
        .into_iter()
        .filter_map(|v| {
            v.try_into()
                .map_err(|e| tracing::warn!(error = %e, "config: invalid list element ignored"))
                .ok()
        })
        .collect())
}

/// A table whose invalid values are skipped (with a warning) instead of
/// failing the whole table.
pub(crate) fn lenient_map<'de, D, T>(d: D) -> Result<BTreeMap<String, T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let table = toml::Table::deserialize(d)?;
    Ok(table
        .into_iter()
        .filter_map(|(k, v)| match v.try_into() {
            Ok(v) => Some((k, v)),
            Err(e) => {
                tracing::warn!(key = %k, error = %e, "config: invalid table entry ignored");
                None
            }
        })
        .collect())
}

impl ServerEntry {
    /// Kept threads of the signed-in account (none while signed out).
    pub fn kept_threads(&self) -> impl Iterator<Item = &KeptThread> {
        let uid = self.user_id.as_deref();
        self.kept_threads_all_accounts
            .iter()
            .filter(move |k| uid.is_some_and(|u| k.user_id == u))
    }

    /// Keeps or un-keeps a thread for the signed-in account. Returns whether
    /// the list changed. Bounded by [`crate::sidebar_layout::MAX_KEPT_THREADS`]
    /// (oldest dropped first).
    pub fn set_thread_kept(&mut self, rid: &str, tmid: &str, keep: bool) -> bool {
        let Some(uid) = self.user_id.clone() else {
            return false;
        };
        let pos = self
            .kept_threads_all_accounts
            .iter()
            .position(|k| k.tmid == tmid && k.user_id == uid);
        match (pos, keep) {
            (Some(_), true) | (None, false) => false,
            (Some(i), false) => {
                self.kept_threads_all_accounts.remove(i);
                true
            }
            (None, true) => {
                self.kept_threads_all_accounts.push(KeptThread {
                    rid: rid.to_owned(),
                    tmid: tmid.to_owned(),
                    user_id: uid,
                });
                crate::sidebar_layout::sanitize_kept_threads(&mut self.kept_threads_all_accounts);
                true
            }
        }
    }

    /// Pending edits of `uid` of the synced blob `B` (empty when there are
    /// none or they do not parse).
    pub fn pending_blob<B: crate::service_sync::SyncBlob>(&self, uid: &str) -> B {
        let json = if B::KEY == rocketchat::models::FLAGS_KEY {
            self.pending_flags_all_accounts
                .iter()
                .find(|p| p.user_id == uid)
                .map(|p| p.blob.as_str())
        } else {
            self.pending_service_all_accounts
                .iter()
                .find(|p| p.user_id == uid && p.key == B::KEY)
                .map(|p| p.blob.as_str())
        };
        json.and_then(|j| serde_json::from_str::<serde_json::Value>(j).ok())
            .map(|v| B::from_value_at(Some(&v), chrono::Utc::now().timestamp_millis()))
            .unwrap_or_default()
    }

    /// Stores the pending edits of `uid` of the synced blob `B` (an empty
    /// blob removes them). Returns whether the entry changed.
    pub fn set_pending_blob<B: crate::service_sync::SyncBlob>(
        &mut self,
        uid: &str,
        blob: &B,
    ) -> bool {
        let json = (!blob.is_empty()).then(|| {
            blob.to_value_at(chrono::Utc::now().timestamp_millis())
                .to_string()
        });
        if B::KEY == rocketchat::models::FLAGS_KEY {
            let pos = self
                .pending_flags_all_accounts
                .iter()
                .position(|p| p.user_id == uid);
            return set_pending(&mut self.pending_flags_all_accounts, pos, json, || {
                PendingFlags {
                    user_id: uid.to_owned(),
                    blob: String::new(),
                }
            });
        }
        let pos = self
            .pending_service_all_accounts
            .iter()
            .position(|p| p.user_id == uid && p.key == B::KEY);
        set_pending(&mut self.pending_service_all_accounts, pos, json, || {
            PendingBlob {
                user_id: uid.to_owned(),
                key: B::KEY.to_owned(),
                blob: String::new(),
            }
        })
    }

    /// Pending flag edits of `uid` (empty when there are none or they do
    /// not parse).
    pub fn pending_flags(&self, uid: &str) -> crate::flags::FlagBlob {
        self.pending_blob(uid)
    }

    /// Stores the pending flag edits of `uid` (an empty blob removes them).
    /// Returns whether the entry changed.
    pub fn set_pending_flags(&mut self, uid: &str, blob: &crate::flags::FlagBlob) -> bool {
        self.set_pending_blob(uid, blob)
    }

    /// Whether the user agreed to sign in to `server` over plain `http`: the
    /// answer holds for the address it was given for.
    pub fn http_confirmed(&self, server: &rocketchat::ServerUrl) -> bool {
        self.http_confirmed_url.as_deref() == Some(server.as_str())
    }

    pub fn new(url: impl Into<String>, display_name: impl Into<String>) -> Self {
        Self {
            id: ServerId::new_random(),
            url: url.into(),
            display_name: server_name(&display_name.into()),
            added_at: chrono::Utc::now().timestamp(),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

/// UI language: `"system"` (follow the environment) or a locale code — a
/// bundled one (`en`, `ru`, …) or the file stem of an external locale
/// (`de`, `pt_BR`). A code that is not available at runtime falls back to
/// the system language; a value that is not a plausible code reads as
/// `"system"`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Language(String);

impl Language {
    pub const SYSTEM: &'static str = "system";
    /// Longest accepted code.
    pub const MAX_LEN: usize = 32;

    /// Follow the environment.
    pub fn system() -> Self {
        Self(Self::SYSTEM.to_owned())
    }

    /// `code` if it is `"system"` or a plausible locale code: 1..=32 ASCII
    /// letters, digits, `_` or `-`.
    pub fn new(code: &str) -> Option<Self> {
        Self::valid_code(code).then(|| Self(code.to_owned()))
    }

    pub fn valid_code(code: &str) -> bool {
        !code.is_empty()
            && code.len() <= Self::MAX_LEN
            && code
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    }

    pub fn is_system(&self) -> bool {
        self.0 == Self::SYSTEM
    }

    /// The stored value (`"system"` or a locale code).
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for Language {
    fn default() -> Self {
        Self::system()
    }
}

impl TryFrom<String> for Language {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        Self::new(&s).ok_or_else(|| format!("invalid language code {s:?}"))
    }
}

impl From<Language> for String {
    fn from(l: Language) -> Self {
        l.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SidebarSort {
    /// Newest activity first.
    #[default]
    Activity,
    /// Oldest activity first; rooms without activity last.
    #[serde(rename = "activity_asc")]
    ActivityAsc,
    Alphabetical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    #[default]
    Extended,
    Condensed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiPrefs {
    /// Light/dark mode (or follow the system).
    pub theme: Theme,
    /// External colour theme: file stem in `<config dir>/themes/`; `None`
    /// is the built-in Rustket theme.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme_name: Option<String>,
    pub language: Language,
    pub sidebar_sort: SidebarSort,
    pub group_by_type: bool,
    pub unread_on_top: bool,
    pub density: Density,
    /// Unread indicators: Rustket's own look or Rocket.Chat's. A missing or
    /// unknown value gives Rocket.Chat (the default for everyone).
    pub indicator_scheme: IndicatorScheme,
    /// Overrides the server's `UI_Use_Real_Name` when set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub use_real_names: Option<bool>,
    pub clock_24h: bool,
    /// The phone's clock follows the device's 12/24-hour switch; `false`
    /// uses [`Self::clock_24h`]. Read only by the mobile facade; written
    /// only when `false`, so the desktop's file gets no such line.
    #[serde(skip_serializing_if = "is_true")]
    pub clock_follows_device: bool,
    /// Show message text in desktop notifications.
    pub notification_preview: bool,
    pub desktop_notifications: bool,
    pub sound: bool,
    pub minimize_to_tray: bool,
    /// Closing the window hides it to the tray (when a tray is available).
    pub close_to_tray: bool,
    pub start_minimized: bool,
    pub zoom: f32,
    /// Render with the GPU (wgpu); `false` restarts with the CPU renderer.
    pub hardware_acceleration: bool,
    /// Use the window manager's title bar; `false` draws Rustket's own title
    /// bar with the workspace switcher in it. On macOS the window always
    /// keeps the native frame and traffic lights: `false` puts the
    /// workspace switcher in the title row next to them, `true` keeps the
    /// workspaces in the left rail under a plain title strip.
    pub system_title_bar: bool,
    /// Size cap of the image disk cache in MiB (oldest files are evicted).
    pub image_cache_mb: u32,
    /// Stored sidebar section order; empty means the default order. Missing
    /// built-ins are filled in when resolved (`sidebar_layout::effective_order`).
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "lenient_vec"
    )]
    pub sidebar_order: Vec<SectionId>,
    /// User-defined sidebar groups (supergroups of room types).
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "lenient_vec"
    )]
    pub sidebar_groups: Vec<SidebarGroup>,
    /// Per-section overrides, keyed by the `SectionId` config string.
    #[serde(
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "lenient_map"
    )]
    pub sidebar_section_prefs: BTreeMap<String, SectionPrefs>,
    pub sidebar_threads: ThreadsMode,
    /// Most threads the sidebar's Threads section shows (and loads); 0 means
    /// no limit. Clamped to [`MAX_SIDEBAR_THREADS_LIMIT`].
    pub sidebar_threads_limit: u32,
    /// Threads whose parent message the user starred show in Favorites
    /// (whatever the Threads mode is).
    pub sidebar_starred_threads: bool,
    /// Look for new releases automatically (builds with the updater only).
    pub check_updates: bool,
    /// Offer pre-releases as updates.
    pub update_prereleases: bool,
    /// Never write secrets (tokens, E2E keys) to a file: without a usable
    /// keyring they are kept in memory for the session only
    /// (`crate::secrets::FilePolicy::Never`).
    pub secrets_memory_only: bool,
    /// Also write the log to a rotating file (read once at start-up, before
    /// the logger exists).
    pub log_file: bool,
    /// Escape with nothing else to close marks the open room as read (with
    /// its threads), like Slack.
    pub escape_marks_read: bool,
    /// Opening an unread room marks it read once its newest messages are
    /// shown (Rustket's earlier behaviour). Off: like Rocket.Chat, the room stays
    /// unread until its first unread message was on screen (or the unread
    /// bar's "Mark as read", Esc).
    pub mark_read_on_open: bool,
    /// Ask before sending `@all` / `@here` to a room with several members
    /// (also an upload's message).
    pub confirm_broad_mentions: bool,
    /// Publish the local UTC offset to the server after sign-in (as the web
    /// client does), so others see the user's local time.
    pub share_utc_offset: bool,
    /// The pinned rows at the top of the sidebar (All unreads, Activity,
    /// Later; the views' shortcuts work either way).
    pub sidebar_pinned_views: bool,
    /// All unreads lists rooms with notifications disabled too.
    pub inbox_include_muted: bool,
    /// Desktop notifications for message reminders (independent of the
    /// message notifications).
    pub reminder_notifications: bool,
    /// Reminder notifications play a sound (independent of `sound`, which
    /// it starts from when not set).
    pub reminder_sound: bool,
    /// Hour the "Tomorrow" and "Next week" reminder presets use
    /// ([`Self::morning_hour`] clamps it).
    pub reminder_morning_hour: u8,
    /// Set the status to busy while notifications are paused (by hand or
    /// outside working hours), and back afterwards.
    pub pause_sets_busy: bool,
    /// Outside these hours notifications are paused (when enabled).
    pub working_hours: crate::quiet::WorkingHours,
    /// The row of links from the topic, announcement and description under
    /// the room header (`crate::bookmarks`).
    pub room_bookmarks: bool,
    /// Messages containing these phrases are collapsed (`crate::word_filter`).
    pub hidden_words: crate::word_filter::HiddenWords,
}

/// Hours the reminder presets may start at.
pub const REMINDER_MORNING_HOURS: std::ops::RangeInclusive<u8> = 5..=12;

impl UiPrefs {
    /// The reminder presets' morning hour, within [`REMINDER_MORNING_HOURS`].
    pub fn morning_hour(&self) -> u32 {
        u32::from(self.reminder_morning_hour.clamp(
            *REMINDER_MORNING_HOURS.start(),
            *REMINDER_MORNING_HOURS.end(),
        ))
    }
}

impl Default for UiPrefs {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            theme_name: None,
            language: Language::system(),
            sidebar_sort: SidebarSort::Activity,
            group_by_type: true,
            unread_on_top: false,
            density: Density::Extended,
            indicator_scheme: IndicatorScheme::RocketChat,
            use_real_names: None,
            clock_24h: true,
            clock_follows_device: true,
            notification_preview: true,
            desktop_notifications: true,
            sound: true,
            minimize_to_tray: false,
            close_to_tray: true,
            start_minimized: false,
            zoom: 1.0,
            hardware_acceleration: true,
            system_title_bar: false,
            image_cache_mb: DEFAULT_IMAGE_CACHE_MB,
            sidebar_order: Vec::new(),
            sidebar_groups: Vec::new(),
            sidebar_section_prefs: BTreeMap::new(),
            sidebar_threads: ThreadsMode::Off,
            sidebar_threads_limit: DEFAULT_SIDEBAR_THREADS_LIMIT,
            sidebar_starred_threads: true,
            check_updates: true,
            update_prereleases: false,
            secrets_memory_only: false,
            log_file: false,
            escape_marks_read: true,
            mark_read_on_open: false,
            confirm_broad_mentions: true,
            share_utc_offset: true,
            sidebar_pinned_views: true,
            inbox_include_muted: false,
            reminder_notifications: true,
            reminder_sound: true,
            reminder_morning_hour: 9,
            pause_sets_busy: true,
            working_hours: crate::quiet::WorkingHours::default(),
            room_bookmarks: true,
            hidden_words: crate::word_filter::HiddenWords::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowGeometry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<i32>,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

/// Which proxy the desktop app uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProxyMode {
    /// The one of the environment or of the system's settings.
    #[default]
    System,
    /// None.
    None,
    /// [`ProxyPrefs::address`].
    Manual,
}

/// Most exceptions of a proxy that count, and most text of them (`rocketchat::proxy::Bypass`).
pub const MAX_PROXY_EXCEPTIONS: usize = 1000;
pub const MAX_PROXY_EXCEPTIONS_TEXT: usize = 64 * 1024;
/// Longest user name and password for a proxy. Percent-encoded they fit into an address, which
/// takes 64 KiB.
pub const MAX_PROXY_USER: usize = 1024;
pub const MAX_PROXY_PASSWORD: usize = 8 * 1024;
/// Longest address of a proxy that is kept although it cannot be read; one that can is shorter.
const MAX_PROXY_ADDRESS: usize = 1024;

/// The proxy setting. The password is only in the secret store. Address, exceptions and user
/// name stay when another mode is chosen.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ProxyPrefs {
    pub mode: ProxyMode,
    /// `scheme://host:port`, never with a sign-in in it (`rocketchat::proxy::parse_address`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub address: String,
    /// Servers reached without it (`rocketchat::proxy::Bypass::parse`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub bypass: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub user: String,
}

/// The mode alone: an address written by hand can hold a sign-in.
impl fmt::Debug for ProxyPrefs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProxyPrefs")
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

impl ProxyPrefs {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// The exceptions with the separators of a Chinese or Japanese keyboard as commas.
    pub fn separated(exceptions: &str) -> String {
        exceptions.replace(['，', '、', '；'], ",")
    }

    /// Brings what was written by hand into the form it is saved in: the address as
    /// `rocketchat::proxy` shows it, without a sign-in (its user name goes into its field, the
    /// password is dropped), and nothing longer than can be used. An address that cannot be read
    /// loses all that may be a sign-in. Returns whether the address or the user name changed.
    fn repair(&mut self) -> bool {
        use rocketchat::proxy::{SignIn, parse_address};
        let mut changed = false;
        if parse_address(&self.address).is_err()
            && let Some(rest) = without_sign_in(&self.address)
        {
            tracing::warn!(
                "config: the proxy address cannot be read; what stood before its @ was removed, enter user name and password in the settings"
            );
            self.address = rest;
            changed = true;
        }
        if let Ok(mut proxy) = parse_address(&self.address) {
            let sign_in = std::mem::replace(&mut proxy.sign_in, SignIn::None);
            let address = proxy.to_string();
            changed |= address != self.address;
            self.address = address;
            if let SignIn::Basic { user, .. } = sign_in {
                tracing::warn!(
                    "config: the proxy address had a sign-in in it; its password was removed, enter it in the settings"
                );
                changed = true;
                if self.user.is_empty() {
                    self.user = user;
                }
            }
        } else if self.address.len() > MAX_PROXY_ADDRESS {
            tracing::warn!("config: the proxy address is too long; ignored");
            self.address.clear();
            changed = true;
        }
        if self.user.len() > MAX_PROXY_USER {
            tracing::warn!("config: the user name for the proxy is too long; ignored");
            self.user.clear();
            changed = true;
        }
        self.bypass = Self::separated(&self.bypass);
        if self.bypass.len() > MAX_PROXY_EXCEPTIONS_TEXT {
            tracing::warn!("config: the list of proxy exceptions is too long; its end is ignored");
            let mut end = MAX_PROXY_EXCEPTIONS_TEXT;
            while !self.bypass.is_char_boundary(end) {
                end -= 1;
            }
            // The last one may be cut in two.
            let separates = |c: char| matches!(c, ',' | ';') || c.is_whitespace();
            let end = self.bypass[..end].rfind(separates).unwrap_or(0);
            self.bypass.truncate(end);
        }
        changed
    }
}

/// `address` without what stands before its last `@`, but for the scheme; `None` without an `@`.
fn without_sign_in(address: &str) -> Option<String> {
    const SCHEMES: [&str; 7] = [
        "http", "https", "socks", "socks4", "socks4a", "socks5", "socks5h",
    ];
    let address = address.trim();
    // Also as other keyboards write it, and as addresses encode it.
    let end = ["@", "\u{ff20}", "\u{fe6b}", "%40"]
        .iter()
        .filter_map(|at| Some(address.rfind(at)? + at.len()))
        .max()?;
    let (before, rest) = address.split_at(end);
    let name = before.split(['/', ':', '\\']).next().unwrap_or_default();
    let marks = before[name.len()..]
        .chars()
        .take_while(|c| matches!(c, '/' | ':' | '\\'))
        .collect::<String>();
    // "me:/pw@" and "me:pw@" begin with a user name; "http:/" is a scheme written wrong.
    let is_scheme = match &*marks {
        "://" => name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')),
        _ => marks.len() > 1 && SCHEMES.iter().any(|s| name.eq_ignore_ascii_case(s)),
    };
    Some(if is_scheme {
        format!("{name}{marks}{rest}")
    } else {
        rest.to_owned()
    })
}

/// Parts of the loaded document this version does not understand, written back
/// on save. Not part of equality.
#[derive(Clone, Default)]
struct Unknown(Option<toml::Table>);

/// Not what it holds: it can be anything written by hand.
impl fmt::Debug for Unknown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Unknown(..)")
    }
}

impl PartialEq for Unknown {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// What is to be done about a file that was read.
struct Repair {
    /// Something changed that must be written back.
    dirty: bool,
    /// It names a workspace that could not be read.
    servers_unread: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// Schema version; a file from a newer version keeps its number.
    pub version: u32,
    pub servers: Vec<ServerEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_server: Option<ServerId>,
    pub ui: UiPrefs,
    /// Reaction/emoji keys (`:shortcode:`), most recent first.
    pub recent_emoji: Vec<String>,
    /// Custom status texts used recently (status menu), most recent first.
    pub recent_status_texts: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowGeometry>,
    /// This installation's id, set on first use ([`Self::ensure_device_id`]):
    /// tells its synced flag edits from other devices' (`crate::flags::Stamp`).
    #[serde(
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_opt"
    )]
    pub device_id: Option<String>,
    /// Secret-store keys (names, not values) of signed-out accounts that are
    /// still to be deleted from the store: it was unreachable, the delete
    /// failed, or another backend may hold a copy. A listed key is never
    /// read back as a login ([`Self::mark_secret_deletion`]). Of this
    /// installation alone: once its id is known they lie in the file as its
    /// [`Self::to_delete`] ([`Self::set_installation`]). Mobile has no id.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub pending_secret_deletions: Vec<String>,
    /// Workspaces removed on this installation whose data may still lie on the
    /// disk; in the file as its [`Self::to_delete`].
    #[serde(skip)]
    pub removed_servers: Vec<ServerId>,
    /// What installations have still to delete, each on its computer. In
    /// memory those of the others, once this one's id is known.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub to_delete: Vec<ToDelete>,
    /// `pending_secret_deletions` as read from the file; those that are not of
    /// this installation go back there.
    #[serde(skip)]
    read_deletions: Vec<String>,
    /// Secret-store keys (names, not values) of tokens whose sign-out the
    /// server has not confirmed ([`Self::owe_revocation`]). Of the desktop
    /// alone.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub owed_revocations: Vec<String>,
    /// The platform secret store still holds what an earlier installation left
    /// there: delete it, except the secrets of the servers in this config
    /// (`KeyringStore::delete_leftovers`). Set by the mobile facade alone.
    #[serde(skip_serializing_if = "is_false")]
    pub secret_leftovers_pending: bool,
    /// Notifications paused by hand (`crate::quiet`).
    pub pause: crate::quiet::PauseState,
    /// Version of the in-app terms of use the user accepted (0: none).
    #[serde(skip_serializing_if = "is_zero")]
    pub accepted_terms: u32,
    /// The proxy of the desktop app; not used on mobile.
    #[serde(skip_serializing_if = "ProxyPrefs::is_default")]
    pub proxy: ProxyPrefs,
    /// The id of this installation (`crate::installation`), once read or made.
    /// Never in the file: the settings may be another installation's too.
    #[serde(skip)]
    pub installation: Option<String>,
    /// [`ToDelete::at`] of this installation's own.
    #[serde(skip)]
    deletions_at: i64,
    #[serde(skip)]
    unknown: Unknown,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            servers: Vec::new(),
            active_server: None,
            ui: UiPrefs::default(),
            recent_emoji: Vec::new(),
            recent_status_texts: Vec::new(),
            window: None,
            device_id: None,
            pending_secret_deletions: Vec::new(),
            removed_servers: Vec::new(),
            to_delete: Vec::new(),
            read_deletions: Vec::new(),
            owed_revocations: Vec::new(),
            secret_leftovers_pending: false,
            pause: crate::quiet::PauseState::default(),
            accepted_terms: 0,
            proxy: ProxyPrefs::default(),
            installation: None,
            deletions_at: 0,
            unknown: Unknown::default(),
        }
    }
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}

fn is_true(v: &bool) -> bool {
    *v
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// Keys of each table this version understands (the rest is preserved).
const APP_KEYS: &[&str] = &[
    "version",
    "servers",
    "active_server",
    "ui",
    "recent_emoji",
    "recent_status_texts",
    "window",
    "device_id",
    "pending_secret_deletions",
    "to_delete",
    "owed_revocations",
    "secret_leftovers_pending",
    "pause",
    "accepted_terms",
    "proxy",
];
/// `ui` keys earlier versions wrote that no version reads any more: dropped on
/// save rather than kept like a newer version's keys.
const RETIRED_UI_KEYS: &[&str] = &["show_avatars"];
const UI_KEYS: &[&str] = &[
    "theme",
    "theme_name",
    "language",
    "sidebar_sort",
    "group_by_type",
    "unread_on_top",
    "density",
    "indicator_scheme",
    "use_real_names",
    "clock_24h",
    "clock_follows_device",
    "notification_preview",
    "desktop_notifications",
    "sound",
    "minimize_to_tray",
    "close_to_tray",
    "start_minimized",
    "zoom",
    "hardware_acceleration",
    "system_title_bar",
    "image_cache_mb",
    "sidebar_order",
    "sidebar_groups",
    "sidebar_section_prefs",
    "sidebar_threads",
    "sidebar_threads_limit",
    "sidebar_starred_threads",
    "check_updates",
    "update_prereleases",
    "secrets_memory_only",
    "log_file",
    "escape_marks_read",
    "mark_read_on_open",
    "confirm_broad_mentions",
    "share_utc_offset",
    "sidebar_pinned_views",
    "inbox_include_muted",
    "reminder_notifications",
    "reminder_sound",
    "reminder_morning_hour",
    "pause_sets_busy",
    "working_hours",
    "room_bookmarks",
    "hidden_words",
];
const SERVER_KEYS: &[&str] = &[
    "id",
    "url",
    "display_name",
    "user_id",
    "username",
    "token_kind",
    "signed_out",
    "no_saved_token",
    "last_room",
    "pinned_certificates",
    "kept_threads",
    "pending_flags",
    "pending_service",
    "status_hold",
    "status_expiry",
    "e2e_kept_passphrases",
    "http_confirmed_url",
    "site_url",
    "encrypted_rooms_kept",
    "added_at",
    "sort_order",
];
const WINDOW_KEYS: &[&str] = &["x", "y", "width", "height", "maximized"];
const PROXY_KEYS: &[&str] = &["mode", "address", "bypass", "user"];

/// Deserializes a `#[serde(default)]` struct key by key: a key whose value does
/// not fit keeps the default (with a warning) instead of failing the whole table. The warning
/// names the key only: the error's text quotes the value.
fn lenient<T: serde::de::DeserializeOwned + Default>(t: &toml::Table, what: &str) -> T {
    if let Ok(v) = t.clone().try_into() {
        return v;
    }
    let mut good = toml::Table::new();
    for (k, v) in t {
        let mut probe = good.clone();
        probe.insert(k.clone(), v.clone());
        match probe.try_into::<T>() {
            Ok(_) => {
                good.insert(k.clone(), v.clone());
            }
            Err(_) => {
                tracing::warn!(key = %format!("{what}.{k}"), "config: invalid value ignored")
            }
        }
    }
    good.try_into().unwrap_or_default()
}

/// Copies keys of `raw` that are not in `known` (and not already present) into `out`.
fn merge_unknown(out: &mut toml::Table, raw: &toml::Table, known: &[&str]) {
    for (k, v) in raw {
        if !known.contains(&k.as_str()) && !out.contains_key(k) {
            out.insert(k.clone(), v.clone());
        }
    }
}

/// Why `text` is not TOML, without any of it: `Display` of the error quotes the whole line.
fn syntax_error(text: &str, e: &toml::de::Error) -> String {
    let message = e.message();
    let Some(before) = e.span().and_then(|s| text.get(..s.start)) else {
        return message.to_owned();
    };
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    format!("line {line}, column {column}: {message}")
}

fn read_to_delete(list: &[toml::Value]) -> Vec<ToDelete> {
    list.iter()
        .filter_map(toml::Value::as_table)
        .map(|t| lenient::<ToDelete>(t, "to_delete"))
        .filter(|d| !d.installation.is_empty())
        .collect()
}

/// The elements of the list `key` that can be read; none when there is no such
/// key, `None` when it is something else.
fn list_of<T: serde::de::DeserializeOwned>(t: &toml::Table, key: &str) -> Option<Vec<T>> {
    let Some(value) = t.get(key) else {
        return Some(Vec::new());
    };
    let list = value.as_array()?.iter();
    Some(list.filter_map(|v| v.clone().try_into().ok()).collect())
}

/// Upgrades an older document in place. Each step bumps `version` by one.
/// Version 0 (no `version` key) has the same layout as version 1.
fn migrate(doc: &mut toml::Table) {
    let mut v = doc
        .get("version")
        .and_then(toml::Value::as_integer)
        .unwrap_or(0);
    while v < i64::from(CONFIG_VERSION) {
        // Future steps: `if v == 1 { rename fields ... }`
        v += 1;
    }
    doc.insert("version".into(), toml::Value::Integer(v));
}

impl AppConfig {
    /// `$XDG_CONFIG_HOME/rustket` (platform equivalent elsewhere). Not on
    /// mobile, where the host passes its directories.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub fn default_dir() -> Result<PathBuf, ConfigError> {
        directories::ProjectDirs::from("", "", "rustket")
            .map(|d| d.config_dir().to_owned())
            .ok_or(ConfigError::NoConfigDir)
    }

    /// Whether no config was ever kept in `dir`: there is neither a
    /// `config.toml` nor a `config.toml.broken-*`. `false` when that cannot be
    /// told. Ask before [`Self::load`], which moves a broken file aside.
    pub fn never_saved(dir: &Path) -> bool {
        match fs::symlink_metadata(dir.join(CONFIG_FILE)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            _ => return false,
        }
        let broken = format!("{CONFIG_FILE}.broken-");
        match fs::read_dir(dir) {
            Ok(mut entries) => entries
                .all(|e| e.is_ok_and(|e| !e.file_name().to_string_lossy().starts_with(&broken))),
            Err(e) => e.kind() == io::ErrorKind::NotFound,
        }
    }

    /// Loads `dir/config.toml`. A missing file yields defaults; an unparsable one
    /// is renamed to `config.toml.broken-<ts>` and defaults are returned.
    pub fn load(dir: &Path) -> Result<Self, ConfigError> {
        Ok(Self::load_existing(dir)?.unwrap_or_default())
    }

    /// Like [`Self::load`], `None` when there is no file.
    pub fn load_existing(dir: &Path) -> Result<Option<Self>, ConfigError> {
        let path = dir.join(CONFIG_FILE);
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                Self::move_aside(&path, "corrupted: not UTF-8")?;
                return Ok(Some(Self::default()));
            }
            Err(e) => return Err(io_err(&path)(e)),
        };
        match Self::parse_inner(&text) {
            Ok((c, repair)) => {
                if repair.servers_unread {
                    c.copy_aside(&path);
                }
                if repair.dirty
                    && let Err(e) = c.save(dir)
                {
                    tracing::warn!(error = %e, "config: cannot write back what was repaired");
                }
                Ok(Some(c))
            }
            Err(reason) => {
                Self::move_aside(&path, &format!("corrupted: {reason}"))?;
                Ok(Some(Self::default()))
            }
        }
    }

    /// Parses a TOML document, running migrations first. Fails only when the
    /// text is not TOML, and the error has nothing of the text; invalid values fall back to
    /// their defaults.
    pub fn parse(text: &str) -> Result<Self, String> {
        Self::parse_inner(text).map(|(cfg, _)| cfg)
    }

    /// Like [`Self::parse`]; also reports whether sanitising changed something
    /// that must be written back (generated server ids, a proxy's password taken out).
    fn parse_inner(text: &str) -> Result<(Self, Repair), String> {
        let mut doc: toml::Table = toml::from_str(text).map_err(|e| syntax_error(text, &e))?;
        if doc
            .get("version")
            .and_then(toml::Value::as_integer)
            .is_some_and(|v| v > i64::from(CONFIG_VERSION))
        {
            tracing::warn!(
                "config was written by a newer Rustket; unknown fields are kept but not used"
            );
        }
        migrate(&mut doc);
        Ok(Self::from_table(doc))
    }

    fn from_table(mut doc: toml::Table) -> (Self, Repair) {
        let mut cfg = Self::default();
        let mut dirty = false;
        let mut servers_unread = false;
        cfg.version = doc
            .get("version")
            .and_then(toml::Value::as_integer)
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(CONFIG_VERSION)
            .max(CONFIG_VERSION);
        match doc.get("servers") {
            Some(toml::Value::Array(list)) => {
                for v in list {
                    let Some(t) = v.as_table() else {
                        tracing::warn!("config: ignoring a server entry that is not a table");
                        servers_unread = true;
                        continue;
                    };
                    let mut entry: ServerEntry = lenient(t, "servers");
                    let has_id = t
                        .get("id")
                        .and_then(toml::Value::as_str)
                        .is_some_and(|id| !id.trim().is_empty());
                    if !has_id {
                        entry.id = ServerId::new_random();
                        // One written by hand need not have any.
                        servers_unread |= t.contains_key("id");
                        dirty = true;
                    }
                    cfg.servers.push(entry);
                }
            }
            Some(_) => {
                tracing::warn!("config: `servers` is not a list; ignored");
                servers_unread = true;
            }
            None => {}
        }
        cfg.active_server = doc
            .get("active_server")
            .and_then(toml::Value::as_str)
            .map(|s| ServerId(s.to_owned()));
        cfg.device_id = doc
            .get("device_id")
            .and_then(toml::Value::as_str)
            .filter(|d| crate::flags::valid_id(d))
            .map(str::to_owned);
        if let Some(t) = doc.get("ui").and_then(toml::Value::as_table) {
            cfg.ui = lenient(t, "ui");
            // Not set yet (a config from before reminders): follow the
            // message sound, so a client kept silent stays silent.
            if !t.contains_key("reminder_sound") {
                cfg.ui.reminder_sound = cfg.ui.sound;
            }
        }
        if let Some(list) = doc.get("recent_emoji").and_then(toml::Value::as_array) {
            cfg.recent_emoji = list
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
        }
        if let Some(list) = doc
            .get("recent_status_texts")
            .and_then(toml::Value::as_array)
        {
            cfg.recent_status_texts = list
                .iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect();
        }
        if let Some(t) = doc.get("window").and_then(toml::Value::as_table) {
            cfg.window = Some(lenient(t, "window"));
        }
        if let Some(t) = doc.get("pause").and_then(toml::Value::as_table) {
            cfg.pause = lenient(t, "pause");
        }
        cfg.accepted_terms = doc
            .get("accepted_terms")
            .and_then(toml::Value::as_integer)
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(0);
        if let Some(list) = doc
            .get("pending_secret_deletions")
            .and_then(toml::Value::as_array)
        {
            for key in list.iter().filter_map(toml::Value::as_str) {
                cfg.mark_secret_deletion(key);
            }
            cfg.read_deletions = cfg.pending_secret_deletions.clone();
        }
        if let Some(list) = doc.get("to_delete").and_then(toml::Value::as_array) {
            cfg.to_delete = read_to_delete(list);
        }
        if let Some(list) = doc.get("owed_revocations").and_then(toml::Value::as_array) {
            for key in list.iter().filter_map(toml::Value::as_str) {
                cfg.owe_revocation(key);
            }
        }
        cfg.secret_leftovers_pending = doc
            .get("secret_leftovers_pending")
            .and_then(toml::Value::as_bool)
            .unwrap_or(false);
        if let Some(t) = doc.get_mut("proxy").and_then(toml::Value::as_table_mut) {
            let keys = t.len();
            // An address that is not read can hold a password too.
            t.retain(|k: &str, v| {
                !k.eq_ignore_ascii_case("password")
                    && (!k.eq_ignore_ascii_case("address") || k == "address" && v.is_str())
            });
            if t.len() != keys {
                tracing::warn!(
                    "config: a proxy password or an address that cannot be read was written into the file; it was removed, enter it in the settings"
                );
                dirty = true;
            }
            cfg.proxy = lenient(t, "proxy");
            t.retain(|k: &str, _| !PROXY_KEYS.contains(&k));
        } else if doc.remove("proxy").is_some() {
            tracing::warn!("config: `proxy` is not a table; removed");
            dirty = true;
        }
        dirty |= cfg.proxy.repair();
        dirty |= cfg.sanitize();
        cfg.unknown = Unknown(Some(doc));
        let repair = Repair {
            // The next start finds nothing to put aside again.
            dirty: dirty || servers_unread,
            servers_unread,
        };
        (cfg, repair)
    }

    /// Repairs out-of-range values. Returns whether server ids changed (the file
    /// must then be saved so the ids stay stable).
    fn sanitize(&mut self) -> bool {
        let zoom = self.ui.zoom;
        if !zoom.is_finite() || zoom <= 0.0 {
            tracing::warn!(zoom, "config: invalid zoom reset");
            self.ui.zoom = UiPrefs::default().zoom;
        } else {
            self.ui.zoom = zoom.clamp(*ZOOM_RANGE.start(), *ZOOM_RANGE.end());
        }
        self.ui.image_cache_mb = self
            .ui
            .image_cache_mb
            .clamp(*IMAGE_CACHE_MB_RANGE.start(), *IMAGE_CACHE_MB_RANGE.end());
        if self.window.is_some_and(|w| {
            w.width == 0 || w.height == 0 || w.width > MAX_WINDOW_SIDE || w.height > MAX_WINDOW_SIDE
        }) {
            tracing::warn!("config: invalid window geometry ignored");
            self.window = None;
        }
        if self.ui.sidebar_threads_limit > MAX_SIDEBAR_THREADS_LIMIT {
            self.ui.sidebar_threads_limit = MAX_SIDEBAR_THREADS_LIMIT;
        }
        crate::sidebar_layout::sanitize_prefs(&mut self.ui);
        for s in &mut self.servers {
            crate::sidebar_layout::sanitize_kept_threads(&mut s.kept_threads_all_accounts);
            s.display_name = server_name(&s.display_name);
        }
        self.recent_emoji.truncate(MAX_RECENT_EMOJI);
        let texts = std::mem::take(&mut self.recent_status_texts);
        self.set_recent_status_texts(texts);
        let mut changed = false;
        let mut seen = std::collections::HashSet::new();
        for s in &mut self.servers {
            while !seen.insert(s.id.clone()) {
                tracing::warn!(id = %s.id, "config: duplicate server id replaced");
                s.id = ServerId::new_random();
                changed = true;
            }
        }
        if self
            .active_server
            .as_ref()
            .is_some_and(|id| self.server(id).is_none())
        {
            self.active_server = self.sorted_servers().first().map(|s| s.id.clone());
        }
        changed
    }

    /// Renames a `dir/config.toml` that was never read, as [`Self::load`]
    /// does with a broken one; nothing when there is none.
    pub fn move_unread_aside(dir: &Path) -> Result<(), ConfigError> {
        let path = dir.join(CONFIG_FILE);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io_err(&path)(e)),
            Ok(_) => Self::move_aside(&path, "it was not read at the start"),
        }
    }

    fn move_aside(path: &Path, reason: &str) -> Result<(), ConfigError> {
        let ts = chrono::Utc::now().timestamp();
        let mut broken = path.as_os_str().to_owned();
        broken.push(format!(".broken-{ts}"));
        let broken = PathBuf::from(broken);
        fs::rename(path, &broken).map_err(io_err(path))?;
        tracing::warn!(path = %path.display(), moved_to = %broken.display(), %reason, "config file moved aside");
        Ok(())
    }

    /// Keeps what was read as `config.toml.broken-<ts>`: some workspace of it
    /// is not in `self`. Without the proxy's settings, which are.
    fn copy_aside(&self, path: &Path) {
        let mut doc = self.unknown.0.clone().unwrap_or_default();
        doc.remove("proxy");
        let mut broken = path.as_os_str().to_owned();
        broken.push(format!(".broken-{}", chrono::Utc::now().timestamp()));
        let kept = toml::to_string_pretty(&doc)
            .map_err(ConfigError::from)
            .and_then(|text| write_atomic(Path::new(&broken), text.as_bytes()));
        match kept {
            Ok(()) => {
                tracing::warn!(copy = %broken.display(), "config: a server cannot be read; the file was copied")
            }
            Err(e) => {
                tracing::warn!(error = %e, "config: cannot copy a file with an unread server")
            }
        }
    }

    /// Writes `dir/config.toml` atomically (temp file + rename, mode 0600),
    /// keeping keys a newer version wrote.
    pub fn save(&self, dir: &Path) -> Result<(), ConfigError> {
        let mut out = toml::Table::try_from(self.for_file().as_ref())?;
        if let Some(raw) = self.unknown.0.as_ref() {
            merge_unknown(&mut out, raw, APP_KEYS);
            // Left out when default, but not a newer version's keys in it.
            if let Some(toml::Value::Table(t)) = raw.get("proxy")
                && !t.is_empty()
            {
                out.entry("proxy")
                    .or_insert_with(|| toml::Value::Table(toml::Table::new()));
            }
            let ui_known: Vec<&str> = UI_KEYS.iter().chain(RETIRED_UI_KEYS).copied().collect();
            for (key, known) in [
                ("ui", ui_known.as_slice()),
                ("window", WINDOW_KEYS),
                ("proxy", PROXY_KEYS),
            ] {
                if let (Some(toml::Value::Table(o)), Some(toml::Value::Table(r))) =
                    (out.get_mut(key), raw.get(key))
                {
                    merge_unknown(o, r, known);
                }
            }
            if let (Some(toml::Value::Array(o)), Some(toml::Value::Array(r))) =
                (out.get_mut("servers"), raw.get("servers"))
            {
                for entry in o.iter_mut().filter_map(toml::Value::as_table_mut) {
                    let id = entry.get("id").cloned();
                    if let Some(raw_entry) = r
                        .iter()
                        .filter_map(toml::Value::as_table)
                        .find(|t| t.get("id") == id.as_ref())
                    {
                        merge_unknown(entry, raw_entry, SERVER_KEYS);
                    }
                }
            }
        }
        let text = toml::to_string_pretty(&out)?;
        fs::create_dir_all(dir).map_err(io_err(dir))?;
        write_atomic(&dir.join(CONFIG_FILE), text.as_bytes())
    }

    /// This installation's device id, created on first use. Returns it and
    /// whether it was just created (the config needs saving).
    pub fn ensure_device_id(&mut self) -> (String, bool) {
        match &self.device_id {
            Some(d) if crate::flags::valid_id(d) => (d.clone(), false),
            _ => {
                let d = rocketchat::ids::random_id();
                self.device_id = Some(d.clone());
                (d, true)
            }
        }
    }

    pub fn server(&self, id: &ServerId) -> Option<&ServerEntry> {
        self.servers.iter().find(|s| &s.id == id)
    }

    pub fn server_mut(&mut self, id: &ServerId) -> Option<&mut ServerEntry> {
        self.servers.iter_mut().find(|s| &s.id == id)
    }

    /// Adds a server at the end of the list and returns its id.
    pub fn add_server(&mut self, mut entry: ServerEntry) -> ServerId {
        entry.sort_order = self
            .servers
            .iter()
            .map(|s| s.sort_order)
            .max()
            .map_or(0, |m| m + 1);
        let id = entry.id.clone();
        self.forget_removed(|removed| *removed == id);
        self.servers.push(entry);
        if self.active_server.is_none() {
            self.active_server = Some(id.clone());
        }
        id
    }

    /// Records that the secret store holds a token under `key` that is still to
    /// be revoked on its server. Returns the oldest key of this installation
    /// when it had to give way: its token is to be deleted.
    pub fn owe_revocation(&mut self, key: &str) -> Option<String> {
        if key.is_empty() || self.owed_revocations.iter().any(|k| k == key) {
            return None;
        }
        let of_this = |k: &String| self.owes(k);
        let own = self.owed_revocations.iter().filter(|k| of_this(k)).count();
        let oldest = self.owed_revocations.iter().position(of_this);
        let oldest = oldest.filter(|_| own >= MAX_OWED_REVOCATIONS);
        let gave_way = oldest.map(|i| self.owed_revocations.remove(i));
        self.owed_revocations.push(key.to_owned());
        gave_way
    }

    /// Whether this installation owes the sign-out of `key`: only its store
    /// has the token.
    pub fn owes(&self, key: &str) -> bool {
        self.installation.is_some() && installation::owed_by(key) == self.installation.as_deref()
    }

    /// Notes that `user_id` of `id` signed out on this installation. Without an
    /// id of its own nothing is noted.
    pub fn mark_signed_out(&mut self, id: &ServerId, user_id: &str, now: i64) {
        if let Some((mark, e)) = self.mark(id, user_id, now) {
            installation::put(&mut e.signed_out, mark);
        }
    }

    /// Notes that the open keyring of this installation has no token of
    /// `user_id`; whether that is new.
    pub fn note_no_token(&mut self, id: &ServerId, user_id: &str, now: i64) -> bool {
        match self.mark(id, user_id, now) {
            Some((mark, e)) => {
                let own = Some(mark.installation.as_str());
                let new = !installation::has(&e.no_saved_token, own, user_id);
                if new {
                    installation::put(&mut e.no_saved_token, mark);
                }
                new
            }
            None => false,
        }
    }

    fn mark(
        &mut self,
        id: &ServerId,
        user_id: &str,
        at: i64,
    ) -> Option<(AccountMark, &mut ServerEntry)> {
        let mark = AccountMark {
            installation: self.installation.clone()?,
            user_id: user_id.to_owned(),
            at,
        };
        Some((mark, self.server_mut(id)?))
    }

    /// Somebody signed in to `id` here: the marks of this installation go.
    pub fn signed_in(&mut self, id: &ServerId) {
        self.token_found(id);
        let own = self.installation.clone();
        if let Some(e) = self.server_mut(id) {
            installation::drop_own(&mut e.signed_out, own.as_deref());
        }
    }

    /// The store has a token for `id`; whether it was noted otherwise.
    pub fn token_found(&mut self, id: &ServerId) -> bool {
        let own = self.installation.clone();
        self.server_mut(id)
            .is_some_and(|e| installation::drop_own(&mut e.no_saved_token, own.as_deref()))
    }

    /// Whether this installation noted that `user_id` signed out of `id`.
    pub fn is_marked_signed_out(&self, id: &ServerId, user_id: &str) -> bool {
        self.signed_out_at(id, user_id).is_some()
    }

    /// When it did, in seconds since 1970.
    pub fn signed_out_at(&self, id: &ServerId, user_id: &str) -> Option<i64> {
        let own = self.installation.as_deref();
        installation::find(&self.server(id)?.signed_out, own, user_id).map(|m| m.at)
    }

    /// Whether this installation noted that it has no token of `user_id`.
    pub fn is_noted_without_token(&self, id: &ServerId, user_id: &str) -> bool {
        let own = self.installation.as_deref();
        self.server(id)
            .is_some_and(|e| installation::has(&e.no_saved_token, own, user_id))
    }

    /// Drops what other installations noted, owed and had to delete long ago;
    /// whether there was any.
    pub fn drop_old_foreign(&mut self, now: i64) -> bool {
        let own = self.installation.clone();
        let before = self.owed_revocations.len();
        let mut owed = std::mem::take(&mut self.owed_revocations);
        owed.retain(|k| self.owes(k) || !installation::is_old(installation::owed_since(k), now));
        self.owed_revocations = owed;
        let mut dropped = self.owed_revocations.len() != before;
        let before = self.to_delete.len();
        self.to_delete.retain(|d| !installation::is_old(d.at, now));
        dropped |= self.to_delete.len() != before;
        for e in &mut self.servers {
            dropped |= installation::drop_old(&mut e.signed_out, own.as_deref(), now);
            dropped |= installation::drop_old(&mut e.no_saved_token, own.as_deref(), now);
        }
        dropped
    }

    /// The id of this installation is known: from now on its own deletions
    /// count, and others' do not. `first`: it was just made. Then the entries
    /// without an id, which an older version wrote, count as its own.
    pub fn set_installation(&mut self, id: String, first: bool, now: i64) {
        let without_id = std::mem::take(&mut self.read_deletions);
        if !first {
            self.pending_secret_deletions
                .retain(|k| !without_id.contains(k));
            self.read_deletions = without_id;
        }
        let (own, others) = std::mem::take(&mut self.to_delete)
            .into_iter()
            .partition(|d| d.installation == id);
        self.to_delete = others;
        let own: Vec<ToDelete> = own;
        // What was noted before the id was known is a change.
        let noted = !self.pending_secret_deletions.is_empty() || !self.removed_servers.is_empty();
        let read_at = own.iter().map(|d| d.at).max();
        self.deletions_at = read_at.filter(|_| !noted).unwrap_or(now);
        for d in own {
            for key in &d.secrets {
                self.mark_secret_deletion(key);
            }
            for sid in d.servers {
                self.note_removed(sid);
            }
        }
        self.installation = Some(id);
    }

    /// Gives this installation's deletions the time `now` once theirs is
    /// [`installation::OWN_RENEWED`] old, so that no other one drops them;
    /// whether it did, which is to be saved.
    pub fn renew_deletions(&mut self, now: i64) -> bool {
        let any = !self.pending_secret_deletions.is_empty() || !self.removed_servers.is_empty();
        let age = now.saturating_sub(self.deletions_at);
        let due = self.installation.is_some() && any && age >= installation::OWN_RENEWED;
        if due {
            self.deletions_at = now;
        }
        due
    }

    fn deletions_changed(&mut self) {
        // Before the id is known `set_installation` sets the time.
        if self.installation.is_some() {
            self.deletions_at = chrono::Utc::now().timestamp();
        }
    }

    /// With this installation's deletions under its id.
    fn for_file(&self) -> Cow<'_, Self> {
        let Some(id) = &self.installation else {
            return Cow::Borrowed(self);
        };
        let mut file = self.clone();
        let own = ToDelete {
            installation: id.clone(),
            at: self.deletions_at,
            secrets: std::mem::take(&mut file.pending_secret_deletions),
            servers: std::mem::take(&mut file.removed_servers),
        };
        if !own.secrets.is_empty() || !own.servers.is_empty() {
            file.to_delete.push(own);
        }
        file.pending_secret_deletions = std::mem::take(&mut file.read_deletions);
        Cow::Owned(file)
    }

    /// The deletions this installation asked for, without those that lay in the
    /// file without an id.
    pub fn own_deletions(&self) -> impl Iterator<Item = &String> {
        let pending = self.pending_secret_deletions.iter();
        pending.filter(|k| !self.read_deletions.contains(k))
    }

    /// Before a save: what other installations noted is taken from `on_disk`,
    /// the text of the file as it is now, instead of what was read at the
    /// start. All else stays as it is here: this installation's own notes,
    /// the workspaces and their order, the preferences. While its id is not
    /// known it has written no note with one, so all of those are taken.
    ///
    /// Entries without an id (an older version's) are taken too, but for
    /// `followed`: those that this installation had on its own list since the
    /// file was last written ([`Self::own_deletions`]).
    ///
    /// Nothing is taken from a text that is no config, or a newer version's,
    /// nor for a workspace or a list it does not have in a readable form. What
    /// is old at `now` does not come back ([`Self::drop_old_foreign`]).
    pub fn take_foreign_notes(&mut self, on_disk: &str, followed: &[String], now: i64) {
        let Ok(doc) = toml::from_str::<toml::Table>(on_disk) else {
            return;
        };
        // Every config names its version: an empty file says nothing.
        let version = doc.get("version").and_then(toml::Value::as_integer);
        if version.is_none_or(|v| v > i64::from(CONFIG_VERSION)) {
            return;
        }
        let own = self.installation.clone();
        let is_own = |by: &str| own.as_deref() == Some(by);
        let old = |at: i64| installation::is_old(at, now);

        if doc.get("to_delete").is_none_or(toml::Value::is_array) {
            let list = doc.get("to_delete").and_then(toml::Value::as_array);
            let theirs = list.map(|l| read_to_delete(l)).unwrap_or_default();
            let own = |d: &ToDelete| is_own(&d.installation);
            installation::take_foreign(&mut self.to_delete, theirs, own, |d| old(d.at));
        }
        if let Some(mut theirs) = list_of::<String>(&doc, "owed_revocations") {
            theirs.retain(|k| !k.is_empty());
            let own = |k: &String| installation::owed_by(k).is_some_and(is_own);
            let old = |k: &String| old(installation::owed_since(k));
            installation::take_foreign(&mut self.owed_revocations, theirs, own, old);
        }
        let entries = doc.get("servers").and_then(toml::Value::as_array);
        let entries = entries.into_iter().flatten();
        let mut by_id: HashMap<&str, &toml::Table> = HashMap::new();
        for t in entries.filter_map(toml::Value::as_table) {
            if let Some(id) = t.get("id").and_then(toml::Value::as_str) {
                by_id.entry(id).or_insert(t);
            }
        }
        for e in &mut self.servers {
            let Some(entry) = by_id.get(e.id.as_str()) else {
                continue;
            };
            for (marks, key) in [
                (&mut e.signed_out, "signed_out"),
                (&mut e.no_saved_token, "no_saved_token"),
            ] {
                if let Some(theirs) = list_of::<AccountMark>(entry, key) {
                    let own = |m: &AccountMark| is_own(&m.installation);
                    installation::take_foreign(marks, theirs, own, |m| old(m.at));
                }
            }
        }
        if let Some(listed) = list_of::<String>(&doc, "pending_secret_deletions") {
            self.take_deletions_without_id(listed, followed);
        }
    }

    fn take_deletions_without_id(&mut self, listed: Vec<String>, followed: &[String]) {
        let own: HashSet<&String> = self.own_deletions().chain(followed).collect();
        let mut theirs: Vec<String> = Vec::new();
        let not_theirs = |k: &String| k.is_empty() || own.contains(k);
        installation::take_foreign(&mut theirs, listed, not_theirs, |_| false);
        if self.installation.is_some() {
            let over = theirs.len().saturating_sub(MAX_PENDING_SECRET_DELETIONS);
            self.read_deletions = theirs.split_off(over);
            return;
        }
        // Without an id this list is followed here as well: what was read and
        // has gone from it is done, only the rest is new.
        let list = &mut self.pending_secret_deletions;
        theirs.retain(|k| !self.read_deletions.contains(k));
        theirs.truncate(MAX_PENDING_SECRET_DELETIONS.saturating_sub(list.len()));
        list.append(&mut theirs);
    }

    fn note_removed(&mut self, id: ServerId) {
        if !self.removed_servers.contains(&id) {
            if self.removed_servers.len() >= MAX_REMOVED_SERVERS {
                self.removed_servers.remove(0);
            }
            self.removed_servers.push(id);
            self.deletions_changed();
        }
    }

    /// Drops those of `removed_servers` whose data is `gone`, or that are back;
    /// whether there were any.
    pub fn forget_removed(&mut self, gone: impl Fn(&ServerId) -> bool) -> bool {
        let before = self.removed_servers.len();
        self.removed_servers.retain(|sid| !gone(sid));
        let changed = self.removed_servers.len() != before;
        if changed {
            self.deletions_changed();
        }
        changed
    }

    /// Records that secret `key` must be deleted from the secret store and
    /// never be restored. Returns whether the list changed.
    pub fn mark_secret_deletion(&mut self, key: &str) -> bool {
        // Of this installation from now on, whoever wrote it before.
        self.read_deletions.retain(|k| k != key);
        if key.is_empty() || self.pending_secret_deletions.iter().any(|k| k == key) {
            return false;
        }
        // Bounded: the oldest entry gives way.
        if self.pending_secret_deletions.len() >= MAX_PENDING_SECRET_DELETIONS {
            self.pending_secret_deletions.remove(0);
        }
        self.pending_secret_deletions.push(key.to_owned());
        self.deletions_changed();
        true
    }

    /// Drops `keys` from the pending deletions (deleted for good, or written
    /// again by a new login). Returns whether the list changed.
    pub fn clear_secret_deletions(&mut self, keys: &[String]) -> bool {
        let before = self.pending_secret_deletions.len();
        self.pending_secret_deletions.retain(|k| !keys.contains(k));
        let changed = self.pending_secret_deletions.len() != before;
        if changed {
            self.deletions_changed();
        }
        changed
    }

    pub fn is_secret_deletion_pending(&self, key: &str) -> bool {
        self.pending_secret_deletions.iter().any(|k| k == key)
    }

    pub fn remove_server(&mut self, id: &ServerId) -> Option<ServerEntry> {
        let pos = self.servers.iter().position(|s| &s.id == id)?;
        let removed = self.servers.remove(pos);
        self.note_removed(id.clone());
        if self.active_server.as_ref() == Some(id) {
            self.active_server = self.sorted_servers().first().map(|s| s.id.clone());
        }
        Some(removed)
    }

    /// Servers in display order.
    pub fn sorted_servers(&self) -> Vec<&ServerEntry> {
        let mut v: Vec<&ServerEntry> = self.servers.iter().collect();
        v.sort_by_key(|s| (s.sort_order, s.added_at));
        v
    }

    /// Records a used emoji (most recent first, deduplicated, bounded).
    pub fn push_recent_emoji(&mut self, key: &str) {
        crate::emoji::push_recent(&mut self.recent_emoji, key, MAX_RECENT_EMOJI);
    }

    /// Replaces the recent status texts: trimmed, without blanks and
    /// duplicates, at most [`MAX_RECENT_STATUS_TEXTS`].
    pub fn set_recent_status_texts(&mut self, texts: Vec<String>) {
        let mut out: Vec<String> = Vec::new();
        for t in texts {
            let t = t.trim();
            if !t.is_empty() && !out.iter().any(|o| o == t) {
                out.push(t.to_owned());
            }
        }
        out.truncate(MAX_RECENT_STATUS_TEXTS);
        self.recent_status_texts = out;
    }
}

/// Where a write to `path` must land: the target of a symlink (so the link
/// survives), else `path` itself.
pub(crate) fn write_target(path: &Path) -> PathBuf {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => fs::canonicalize(path).unwrap_or_else(|_| {
            // Dangling link: follow it by hand.
            match fs::read_link(path) {
                Ok(t) if t.is_absolute() => t,
                Ok(t) => path.parent().unwrap_or(Path::new(".")).join(t),
                Err(_) => path.to_owned(),
            }
        }),
        _ => path.to_owned(),
    }
}

/// Writes `data` to `path` through a temporary sibling file and a rename, then
/// syncs the directory. A symlinked `path` is written through to its target. On
/// Unix the file is created with mode 0600.
pub(crate) fn write_atomic(path: &Path, data: &[u8]) -> Result<(), ConfigError> {
    write_with(&write_target(path), data, |tmp, path| fs::rename(tmp, path))
}

/// [`write_atomic`], but a file that is there already stays as it is.
pub(crate) fn write_new(path: &Path, data: &[u8]) -> Result<(), ConfigError> {
    write_with(path, data, |tmp, path| {
        let placed = match fs::hard_link(tmp, path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            // A file system without links.
            Err(_) if fs::symlink_metadata(path).is_err() => return fs::rename(tmp, path),
            placed => placed,
        };
        let _ = fs::remove_file(tmp);
        placed
    })
}

/// Writes `data` to a temporary file beside `path`, which `place` then puts
/// there.
fn write_with(
    path: &Path,
    data: &[u8],
    place: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> Result<(), ConfigError> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.tmp-{}", rocketchat::ids::random_id_len(8)));
    let result = (|| {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        place(&tmp, path)?;
        // Make the rename itself durable.
        #[cfg(unix)]
        if let Ok(d) = fs::File::open(dir) {
            let _ = d.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(io_err(path))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn token_kind_is_lenient() {
        let mut cfg = AppConfig::default();
        let mut e = ServerEntry::new("https://a.example", "A");
        e.token_kind = Some(TokenKind::Pat);
        cfg.add_server(e);
        let text = toml::to_string_pretty(&cfg).unwrap();
        assert!(text.contains("token_kind = \"pat\""));
        assert_eq!(
            AppConfig::parse(&text).unwrap().servers[0].token_kind,
            Some(TokenKind::Pat)
        );
        let bad = text.replace("token_kind = \"pat\"", "token_kind = \"weird\"");
        let parsed = AppConfig::parse(&bad).unwrap();
        assert_eq!(parsed.servers.len(), 1);
        assert_eq!(parsed.servers[0].token_kind, None);
        let none = text.replace("token_kind = \"pat\"\n", "");
        assert_eq!(AppConfig::parse(&none).unwrap().servers[0].token_kind, None);
    }

    /// The answer about plain http is saved and belongs to one address.
    #[test]
    fn http_confirmation_is_of_one_address() {
        let url = |s: &str| rocketchat::ServerUrl::parse(s).unwrap();
        let mut cfg = AppConfig::default();
        let mut e = ServerEntry::new("http://a.example:3000", "A");
        assert!(!e.http_confirmed(&url("http://a.example:3000")));
        e.http_confirmed_url = Some("http://a.example:3000".into());
        cfg.add_server(e);
        let text = toml::to_string_pretty(&cfg).unwrap();
        let saved = AppConfig::parse(&text).unwrap().servers[0].clone();
        assert!(saved.http_confirmed(&url("http://A.example:3000/")));
        for other in [
            "http://a.example",
            "http://a.example:3001",
            "http://a.example:3000/sub",
            "http://b.a.example:3000",
        ] {
            assert!(!saved.http_confirmed(&url(other)), "{other}");
        }
        let bad = text.replace("= \"http://a.example:3000\"\nadded_at", "= 1\nadded_at");
        assert_ne!(bad, text);
        assert_eq!(
            AppConfig::parse(&bad).unwrap().servers[0].http_confirmed_url,
            None
        );
    }

    /// The server's own address is written only when it is known, read back,
    /// and an unusable value costs nothing but itself.
    #[test]
    fn the_servers_own_address_is_kept() {
        let mut cfg = AppConfig::default();
        cfg.add_server(ServerEntry::new("https://a.example", "A"));
        let without = toml::to_string_pretty(&cfg).unwrap();
        assert!(!without.contains("site_url"), "{without}");
        assert_eq!(
            AppConfig::parse(&without).unwrap().servers[0].site_url,
            None
        );
        cfg.servers[0].site_url = Some("https://chat.a.example".into());
        let text = toml::to_string_pretty(&cfg).unwrap();
        assert_eq!(AppConfig::parse(&text).unwrap(), cfg);
        let bad = text.replace("site_url = \"https://chat.a.example\"", "site_url = 7");
        assert_ne!(bad, text);
        let read = AppConfig::parse(&bad).unwrap().servers[0].clone();
        assert_eq!(
            (read.site_url, read.url),
            (None, "https://a.example".into())
        );
    }

    /// A version that does not know a server's key keeps it through a save,
    /// `site_url` for the versions before it.
    #[test]
    fn a_servers_unknown_key_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(CONFIG_FILE);
        let text = "[[servers]]\nid = \"s1\"\nurl = \"https://a.example\"\nlater_key = \"x\"\n";
        fs::write(&file, text).unwrap();
        let mut cfg = AppConfig::load(dir.path()).unwrap();
        cfg.servers[0].username = Some("ada".into());
        cfg.save(dir.path()).unwrap();
        let saved = fs::read_to_string(&file).unwrap();
        assert!(saved.contains("later_key = \"x\""), "{saved}");
        assert!(saved.contains("username = \"ada\""), "{saved}");
    }

    /// A server's name is bounded when it is made, stored and loaded.
    #[test]
    fn server_names_are_bounded() {
        let long = "n".repeat(300);
        let short = format!("{}…", "n".repeat(99));
        assert_eq!(
            ServerEntry::new("https://a", long.clone()).display_name,
            short
        );
        assert_eq!(ServerEntry::new("https://a", " A\nB ").display_name, "A B");
        let mut cfg = AppConfig::default();
        let id = cfg.add_server(ServerEntry::new("https://a.example", "A"));
        cfg.server_mut(&id).unwrap().display_name = long.clone();
        let text = toml::to_string_pretty(&cfg).unwrap();
        assert!(text.contains(&short) && !text.contains(&long), "{text}");
        let old = text.replace(&short, &long);
        assert_eq!(
            AppConfig::parse(&old).unwrap().servers[0].display_name,
            short
        );
    }

    #[test]
    fn the_proxy_setting_is_kept_and_left_out_when_default() {
        let text = |c: &AppConfig| toml::to_string_pretty(c).unwrap();
        assert!(!text(&AppConfig::default()).contains("proxy"));
        let mut c = AppConfig {
            proxy: ProxyPrefs {
                mode: ProxyMode::Manual,
                address: "socks5://proxy.test:1080".into(),
                bypass: "a.test, 10.*".into(),
                user: "me".into(),
            },
            ..AppConfig::default()
        };
        assert_eq!(AppConfig::parse(&text(&c)).unwrap().proxy, c.proxy);
        // Off again, with what was entered.
        c.proxy.mode = ProxyMode::None;
        assert_eq!(AppConfig::parse(&text(&c)).unwrap().proxy, c.proxy);
        // A mode of a newer version, and a value of another type.
        let odd = AppConfig::parse(
            "[proxy]\nmode = \"script\"\naddress = \"http://a.test:1\"\nuser = 5\n",
        );
        let odd = odd.unwrap().proxy;
        assert_eq!(odd.mode, ProxyMode::System);
        assert_eq!((&*odd.address, &*odd.user), ("http://a.test:1", ""));
    }

    /// A newer version's keys stay; an own one that was cleared does not come back.
    #[test]
    fn a_proxys_unknown_keys_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(CONFIG_FILE);
        fs::write(
            &file,
            "[proxy]\nmode = \"manual\"\naddress = \"http://a.test:1\"\nuser = \"me\"\nscript = \"x\"\n",
        )
        .unwrap();
        let mut c = AppConfig::load(dir.path()).unwrap();
        c.proxy.user.clear();
        c.save(dir.path()).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("script = \"x\""), "{text}");
        assert!(!text.contains("user"), "{text}");

        // Also beside a setting that is left out.
        fs::write(&file, "[proxy]\nmode = \"script\"\nscript = \"x\"\n").unwrap();
        let c = AppConfig::load(dir.path()).unwrap();
        assert_eq!(c.proxy, ProxyPrefs::default());
        c.save(dir.path()).unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("[proxy]\nscript = \"x\""), "{text}");
        let again = AppConfig::load(dir.path()).unwrap();
        assert_eq!(again.proxy, ProxyPrefs::default());
    }

    /// The password of an address written by hand is gone from the file once it was read, and
    /// `Debug` shows neither it nor the user name.
    #[test]
    fn a_proxys_password_does_not_stay_in_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(CONFIG_FILE);
        fs::write(
            &file,
            "[proxy]\nmode = \"manual\"\naddress = \"http://nam3:s3cret@a.test:1\"\n",
        )
        .unwrap();
        let c = AppConfig::load(dir.path()).unwrap();
        assert_eq!(c.proxy.address, "http://a.test:1");
        assert_eq!(c.proxy.user, "nam3");
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("http://a.test:1"), "{text}");
        assert!(!text.contains("s3cret"), "{text}");
        let shown = format!("{c:?}");
        assert!(!shown.contains("s3cret") && !shown.contains("nam3"));
        let odd = AppConfig::parse("proxy = \"http://nam3:s3cret@a.test\"\n").unwrap();
        assert!(!format!("{odd:?}").contains("s3cret"));
    }

    /// The fields of every line that is logged.
    #[derive(Clone, Default)]
    struct Log(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

    impl tracing::field::Visit for Log {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn fmt::Debug) {
            self.0.lock().unwrap().push(format!("{field}={value:?}"));
        }
    }

    impl tracing::Subscriber for Log {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            event.record(&mut self.clone());
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    /// What is logged while `text` is loaded as `config.toml`.
    fn logged(text: &str) -> String {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(CONFIG_FILE), text).unwrap();
        let log = Log::default();
        // With one alone, a line first met on another thread would count as switched off.
        let _second = tracing::Dispatch::new(log.clone());
        tracing::subscriber::with_default(log.clone(), || AppConfig::load(dir.path()).unwrap());
        log.0.lock().unwrap().join("\n")
    }

    #[test]
    fn a_file_that_cannot_be_read_is_not_quoted() {
        for line in [
            "address = \"http://nam3:s3cret@a.test:1",
            "address = http://nam3:s3cret@a.test:1",
            "address = \"http://a.test:1\" nam3:s3cret",
            "address = 'nam3:s3cret@a.test\nuser = \"x\"",
            "nam3:s3cret@a.test",
            "address \"nam3:s3cret\"",
            "s3cret = 1\ns3cret = 2",
            "s3cret = 1\n[proxy.s3cret]\nx = 1",
            "address = \"\\s3cret\"",
            "address = [\"s3cret\", nam3]",
        ] {
            let text = format!("version = 1\n[proxy]\n{line}\n");
            let e = AppConfig::parse(&text).unwrap_err();
            assert!(e.starts_with("line ") && e.contains(", column "), "{e}");
            let log = logged(&text);
            assert!(log.contains(&e) && log.contains("moved aside"), "{log}");
            for text in [e, log] {
                assert!(!text.contains("s3cret") && !text.contains("nam3"), "{text}");
            }
        }
        let e = AppConfig::parse("version = 1\n[proxy]\n  mode = = 1\n").unwrap_err();
        assert!(e.starts_with("line 3, column 10: "), "{e}");
        // Read, but a value is of another kind.
        for line in [
            "mode = \"http://nam3:s3cret@a.test:1\"",
            "user = [\"nam3\", \"s3cret\"]",
            "address = { nam3 = \"s3cret\" }",
        ] {
            let log = logged(&format!("[proxy]\n{line}\n"));
            assert!(log.contains("config:") && log.contains("proxy"), "{log}");
            assert!(!log.contains("s3cret") && !log.contains("nam3"), "{log}");
        }
    }

    /// An address that is not read keeps its scheme and its host, and nothing that may be a
    /// sign-in, in memory, in the file and in what is logged.
    #[test]
    fn an_address_that_cannot_be_read_keeps_no_sign_in() {
        for (written, left) in [
            ("http://nam3:pw7@a.test:8080/x", "http://a.test:8080/x"),
            ("nam3:pw7@192.168.1:3128", "192.168.1:3128"),
            ("socks4://nam3:pw7@a.test", "socks4://a.test"),
            ("http:/nam3:pw7@a.test", "http:/a.test"),
            ("HTTPS//nam3:pw7@a.test", "HTTPS//a.test"),
            ("http:\\\\nam3:pw7@a b", "http:\\\\a b"),
            ("  socks4://nam3:pw7@a.test", "socks4://a.test"),
            ("http://nam3:pw@pw7/@a b", "http://a b"),
            ("nam3:/pw7@a b", "a b"),
            ("nam3:pw7://x@a b", "a b"),
            ("http://nam3:pw7@", "http://"),
            ("nam3:pw7%40192.168.1:3128", "192.168.1:3128"),
            ("nam3:pw7\u{ff20}a b", "a b"),
            // What is left can be read, and is then in its normal form.
            ("http://nam3:pw7 %@A.test", "http://a.test:80"),
            // Nothing in it.
            ("http://a.test:8080/x", "http://a.test:8080/x"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join(CONFIG_FILE);
            let text = format!("[proxy]\nmode = \"manual\"\naddress = '{written}'\n");
            fs::write(&file, &text).unwrap();
            let c = AppConfig::load(dir.path()).unwrap();
            assert_eq!(c.proxy.address, left, "{written}");
            assert_eq!((c.proxy.mode, &*c.proxy.user), (ProxyMode::Manual, ""));
            let text_left = fs::read_to_string(&file).unwrap();
            for shown in [text_left, logged(&text)] {
                assert!(!shown.contains("pw7") && !shown.contains("nam3"), "{shown}");
            }
            // Once is enough.
            let again = fs::read_to_string(&file).unwrap();
            assert!(
                !AppConfig::parse_inner(&again).unwrap().1.dirty,
                "{written}"
            );
        }
    }

    /// A password in a place of its own is not read, and is gone from the file at once.
    #[test]
    fn a_password_written_into_the_file_is_taken_out() {
        for text in [
            "[proxy]\nmode = \"manual\"\naddress = \"http://a.test:1\"\npassword = \"s3cret\"\n",
            "[proxy]\nPassword = \"s3cret\"\n",
            "proxy = \"http://nam3:s3cret@a.test:1\"\n",
            "[[proxy]]\naddress = \"http://nam3:s3cret@a.test:1\"\n",
            "[proxy]\nAddress = \"http://nam3:s3cret@a.test:1\"\n",
            "[proxy]\naddress = [\"http://nam3:s3cret@a.test:1\"]\n",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join(CONFIG_FILE);
            fs::write(&file, text).unwrap();
            let c = AppConfig::load(dir.path()).unwrap();
            assert!(!format!("{c:?}").contains("s3cret"), "{text}");
            let left = fs::read_to_string(&file).unwrap();
            assert!(!left.contains("s3cret"), "{left}");
        }
        // What this version does not know can be one too.
        let c = AppConfig::parse("[proxy]\npass = \"s3cret\"\n[more]\nx = \"s3cret\"\n").unwrap();
        assert!(!format!("{c:?}").contains("s3cret"));
    }

    /// The saved password is found by the address: both are in the one form.
    #[test]
    fn a_proxys_address_is_read_into_its_normal_form() {
        for (written, address) in [
            ("a.test", "http://a.test:80"),
            ("HTTP://A.test:80", "http://a.test:80"),
            ("http://a.test:80/", "http://a.test:80"),
            (" socks5h://a.test ", "socks5://a.test:1080"),
            // Not an address: left for the person to correct.
            ("a b", "a b"),
        ] {
            let text = format!("[proxy]\naddress = \"{written}\"\nuser = \"me\"\n");
            let (c, repair) = AppConfig::parse_inner(&text).unwrap();
            assert_eq!(c.proxy.address, address);
            assert_eq!(c.proxy.user, "me");
            assert_eq!(repair.dirty, written != address, "{written}");
        }
        // The user name beside it counts before the one in it.
        let c = AppConfig::parse("[proxy]\naddress = \"you:pw@a.test\"\nuser = \"me\"\n");
        assert_eq!(c.unwrap().proxy.user, "me");
        let c = AppConfig::parse("[proxy]\nbypass = \"a.test，b.test、c.test；d.test\"\n");
        assert_eq!(c.unwrap().proxy.bypass, "a.test,b.test,c.test,d.test");
    }

    #[test]
    fn too_long_values_of_a_proxy_are_not_taken() {
        let read = |key: &str, value: &str| {
            let text = format!("[proxy]\n{key} = \"{value}\"\n");
            AppConfig::parse(&text).unwrap().proxy
        };
        let long = "x".repeat(MAX_PROXY_ADDRESS + 1);
        assert_eq!(read("address", &long).address, "");
        // Also inside an address that can be read.
        let user = "x".repeat(MAX_PROXY_USER);
        assert_eq!(read("user", &user).user, user);
        assert_eq!(read("user", &format!("{user}x")).user, "");
        let split = read("address", &format!("{user}x:pw@a.test"));
        assert_eq!((&*split.address, &*split.user), ("http://a.test:80", ""));
        // Of the exceptions what counts stays; none is cut in two.
        let list = "a.test, ".repeat(MAX_PROXY_EXCEPTIONS_TEXT / 8);
        assert_eq!(read("bypass", &list).bypass, list);
        let kept = read("bypass", &format!("{list}bb.test, c.test")).bypass;
        assert_eq!(
            kept.trim_end_matches([',', ' ']),
            list.trim_end_matches([',', ' '])
        );
        assert_eq!(
            read("bypass", &"ü".repeat(MAX_PROXY_EXCEPTIONS_TEXT)).bypass,
            ""
        );
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let c = AppConfig::load(dir.path()).unwrap();
        assert_eq!(c, AppConfig::default());
    }

    #[test]
    fn close_to_tray_defaults_on_and_parses() {
        assert!(AppConfig::default().ui.close_to_tray);
        let c = AppConfig::parse("[ui]\nclose_to_tray = false\n").unwrap();
        assert!(!c.ui.close_to_tray);
        let c = AppConfig::parse("[ui]\nclose_to_tray = \"maybe\"\n").unwrap();
        assert!(c.ui.close_to_tray, "invalid value keeps the default");
    }

    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = AppConfig::default();
        let mut s = ServerEntry::new("https://chat.example.com", "Example");
        s.user_id = Some("u1".into());
        s.username = Some("alice".into());
        s.pinned_certificates.push(PinnedCertificate {
            host: "chat.example.com".into(),
            sha256: "ab".repeat(32),
        });
        let id = c.add_server(s);
        c.ui.theme = Theme::Dark;
        c.ui.language = Language::new("ru").unwrap();
        c.ui.use_real_names = Some(true);
        c.ui.zoom = 1.25;
        c.push_recent_emoji(":thumbsup:");
        c.window = Some(WindowGeometry {
            x: Some(10),
            y: None,
            width: 1200,
            height: 800,
            maximized: false,
        });
        c.save(dir.path()).unwrap();
        let loaded = AppConfig::load(dir.path()).unwrap();
        assert_eq!(loaded, c);
        assert_eq!(loaded.active_server, Some(id));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.path().join(CONFIG_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // No temp files left behind.
        let names: Vec<_> = fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(names.len(), 1);
    }

    /// The mobile facade's list of kept passphrases: absent from a file
    /// while empty (the desktop's files stay as they were), and once emptied
    /// it does not come back from the file it was loaded from.
    #[test]
    fn kept_passphrases_are_written_only_while_listed() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = AppConfig::default();
        let id = c.add_server(ServerEntry::new("https://chat.example.com", "Example"));
        c.save(dir.path()).unwrap();
        let text = || fs::read_to_string(dir.path().join(CONFIG_FILE)).unwrap();
        assert!(!text().contains("e2e_kept_passphrases"));
        c.server_mut(&id).unwrap().e2e_kept_passphrases = vec!["u1".into()];
        c.save(dir.path()).unwrap();
        let mut loaded = AppConfig::load(dir.path()).unwrap();
        assert_eq!(loaded.server(&id).unwrap().e2e_kept_passphrases, ["u1"]);
        loaded.server_mut(&id).unwrap().e2e_kept_passphrases.clear();
        loaded.save(dir.path()).unwrap();
        assert!(!text().contains("e2e_kept_passphrases"));
        let again = AppConfig::load(dir.path()).unwrap();
        assert!(again.server(&id).unwrap().e2e_kept_passphrases.is_empty());
    }

    #[test]
    fn tolerant_of_missing_and_unknown_fields() {
        let c = AppConfig::parse(
            r#"
            future_thing = 3
            [ui]
            theme = "dark"
            something_new = true
            [[servers]]
            id = "abc"
            url = "https://x.example"
            extra = 1
            "#,
        )
        .unwrap();
        assert_eq!(c.ui.theme, Theme::Dark);
        assert!(c.ui.desktop_notifications);
        assert_eq!(c.servers[0].id, ServerId("abc".into()));
        assert_eq!(c.servers[0].url, "https://x.example");
        assert_eq!(c.version, CONFIG_VERSION);
    }

    #[test]
    fn theme_name_is_optional() {
        let c = AppConfig::parse("[ui]\ntheme = \"dark\"\n").unwrap();
        assert_eq!(c.ui.theme_name, None);
        assert!(!toml::to_string(&c).unwrap().contains("theme_name"));
        let c = AppConfig::parse("[ui]\ntheme = \"light\"\ntheme_name = \"forest\"\n").unwrap();
        assert_eq!(c.ui.theme, Theme::Light);
        assert_eq!(c.ui.theme_name.as_deref(), Some("forest"));
        let again = AppConfig::parse(&toml::to_string(&c).unwrap()).unwrap();
        assert_eq!(again, c);
        // A wrong type keeps the built-in theme.
        let c = AppConfig::parse("[ui]\ntheme_name = 3\n").unwrap();
        assert_eq!(c.ui.theme_name, None);
    }

    #[test]
    fn corrupted_file_is_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(CONFIG_FILE), "this is [not toml").unwrap();
        let c = AppConfig::load(dir.path()).unwrap();
        assert_eq!(c, AppConfig::default());
        let names: Vec<String> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names.len(), 1);
        assert!(names[0].starts_with("config.toml.broken-"), "{names:?}");
    }

    /// Whether there was a file is told apart from its content; a file moved
    /// aside unread leaves its trace.
    #[test]
    fn a_missing_file_is_not_a_read_one() {
        let dir = tempfile::tempdir().unwrap();
        let load = || AppConfig::load_existing(dir.path()).unwrap();
        assert_eq!(load(), None);
        AppConfig::move_unread_aside(dir.path()).unwrap();
        assert!(AppConfig::never_saved(dir.path()));
        for text in ["", "this is [not toml"] {
            fs::write(dir.path().join(CONFIG_FILE), text).unwrap();
            assert!(load().is_some(), "{text}");
        }
        assert_eq!(load(), None);
        fs::write(dir.path().join(CONFIG_FILE), "").unwrap();
        AppConfig::move_unread_aside(dir.path()).unwrap();
        assert_eq!(load(), None);
        assert!(!AppConfig::never_saved(dir.path()));
    }

    #[test]
    fn wrong_types_fall_back_per_field() {
        let c = AppConfig::parse("servers = 5\nrecent_emoji = [1, \":joy:\"]").unwrap();
        assert!(c.servers.is_empty());
        assert_eq!(c.recent_emoji, [":joy:"]);
        assert!(AppConfig::parse("not = [toml").is_err());
    }

    #[test]
    fn language_codes() {
        let lang = |text: &str| AppConfig::parse(text).unwrap().ui.language;
        // Values of the old enum read the same.
        assert!(lang("").is_system());
        assert!(lang("[ui]\nlanguage = \"system\"").is_system());
        assert_eq!(lang("[ui]\nlanguage = \"en\"").as_str(), "en");
        assert_eq!(lang("[ui]\nlanguage = \"ru\"").as_str(), "ru");
        // Any plausible code is kept (external locales).
        assert_eq!(lang("[ui]\nlanguage = \"pt_BR\"").as_str(), "pt_BR");
        assert_eq!(lang("[ui]\nlanguage = \"zh-Hant\"").as_str(), "zh-Hant");
        // Not a code: the default, the rest of [ui] kept.
        for bad in [
            "\"\"",
            "\"../de\"",
            "\"a b\"",
            "5",
            &format!("\"{}\"", "x".repeat(33)),
        ] {
            let c = AppConfig::parse(&format!("[ui]\nlanguage = {bad}\nzoom = 1.5")).unwrap();
            assert!(c.ui.language.is_system(), "{bad}");
            assert!((c.ui.zoom - 1.5).abs() < 1e-6);
        }
        // Saved as a plain string.
        let mut c = AppConfig::default();
        c.ui.language = Language::new("pt_BR").unwrap();
        let doc: toml::Table = toml::from_str(&toml::to_string(&c).unwrap()).unwrap();
        assert_eq!(doc["ui"]["language"].as_str(), Some("pt_BR"));
        assert_eq!(
            AppConfig::default().ui.language,
            Language::new("system").unwrap()
        );
    }

    fn saved_with_two_servers(dir: &Path) -> AppConfig {
        let mut c = AppConfig::default();
        c.add_server(ServerEntry::new("https://a.example", "A"));
        c.add_server(ServerEntry::new("https://b.example", "B"));
        c.push_recent_emoji(":joy:");
        c.save(dir).unwrap();
        c
    }

    #[test]
    fn one_bad_value_keeps_everything_else() {
        let dir = tempfile::tempdir().unwrap();
        let orig = saved_with_two_servers(dir.path());
        let path = dir.path().join(CONFIG_FILE);
        let text = fs::read_to_string(&path).unwrap();
        for (from, to) in [
            ("theme = \"system\"", "theme = \"high-contrast\""),
            ("language = \"system\"", "language = \"../de\""),
            ("sound = true", "sound = \"yes\""),
            ("added_at = ", "added_at = \"soon\"\nx_old_added_at = "),
        ] {
            assert!(text.contains(from), "{from}");
            fs::write(&path, text.replacen(from, to, 1)).unwrap();
            let c = AppConfig::load(dir.path()).unwrap();
            assert_eq!(c.servers.len(), 2, "{to}");
            assert_eq!(c.servers[0].id, orig.servers[0].id);
            assert_eq!(c.recent_emoji, [":joy:"]);
            assert_eq!(c.ui.theme, Theme::System);
            assert_eq!(c.active_server, orig.active_server);
        }
        // Nothing was moved aside.
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn newer_fields_and_version_survive_a_save() {
        let dir = tempfile::tempdir().unwrap();
        saved_with_two_servers(dir.path());
        let path = dir.path().join(CONFIG_FILE);
        let text = fs::read_to_string(&path).unwrap().replace(
            "version = 1",
            "version = 2\nmotto = \"plain\"\n[future]\nflag = true",
        );
        let text = text.replacen("zoom = 1.0", "zoom = 1.0\naccent = \"teal\"", 1);
        let text = text.replacen("sort_order = 0", "sort_order = 0\nnickname = \"work\"", 1);
        fs::write(&path, text).unwrap();
        let mut c = AppConfig::load(dir.path()).unwrap();
        assert_eq!(c.version, 2);
        c.ui.zoom = 1.5;
        c.servers[0].user_id = Some("u1".into());
        c.save(dir.path()).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        let doc: toml::Table = toml::from_str(&saved).unwrap();
        assert_eq!(doc["version"].as_integer(), Some(2));
        assert_eq!(doc["motto"].as_str(), Some("plain"));
        assert_eq!(doc["future"]["flag"].as_bool(), Some(true));
        assert_eq!(doc["ui"]["accent"].as_str(), Some("teal"));
        assert_eq!(doc["ui"]["zoom"].as_float(), Some(1.5));
        assert_eq!(doc["servers"][0]["nickname"].as_str(), Some("work"));
        assert!(doc["servers"][1].get("nickname").is_none());
        // Known keys removed in memory are not resurrected.
        c.servers[0].user_id = None;
        c.save(dir.path()).unwrap();
        let doc: toml::Table = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert!(doc["servers"][0].get("user_id").is_none());
    }

    #[test]
    fn retired_keys_are_dropped_on_save() {
        let dir = tempfile::tempdir().unwrap();
        saved_with_two_servers(dir.path());
        let path = dir.path().join(CONFIG_FILE);
        let text = fs::read_to_string(&path).unwrap().replacen(
            "zoom = 1.0",
            "zoom = 1.0\nshow_avatars = false",
            1,
        );
        fs::write(&path, text).unwrap();
        let c = AppConfig::load(dir.path()).unwrap();
        c.save(dir.path()).unwrap();
        let doc: toml::Table = toml::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert!(doc["ui"].get("show_avatars").is_none());
        assert!(doc["ui"].get("zoom").is_some());
    }

    /// Another installation's marks and owed names stand until they are old.
    #[test]
    fn what_another_installation_noted_stands() {
        use crate::installation::{FOREIGN_KEPT, owed_name};
        let dir = tempfile::tempdir().unwrap();
        let mut c = AppConfig::default();
        let mut entry = ServerEntry::new("https://a", "A");
        entry.user_id = Some("U1".into());
        let sid = c.add_server(entry);
        let owed = |by: &str, n: i64| format!("rustket-revoke:a:U1:{}", owed_name(n, by));
        c.installation = Some("there".into());
        c.mark_signed_out(&sid, "U1", 10);
        c.note_no_token(&sid, "U1", 10);
        let theirs = owed("there", 10);
        assert_eq!(c.owe_revocation(&theirs), None);
        c.save(dir.path()).unwrap();

        let mut c = AppConfig::load(dir.path()).unwrap();
        assert_eq!(c.installation, None, "not in the file");
        assert!(!c.is_marked_signed_out(&sid, "U1") && !c.owes(&theirs));
        c.installation = Some("here".into());
        assert!(!c.is_marked_signed_out(&sid, "U1") && !c.is_noted_without_token(&sid, "U1"));
        c.mark_signed_out(&sid, "U1", 20);
        c.signed_in(&sid);
        assert!(!c.is_marked_signed_out(&sid, "U1"));
        assert_eq!(c.server(&sid).unwrap().signed_out.len(), 1);
        // The oldest of its own gives way, never theirs.
        let own: Vec<_> = (0..=MAX_OWED_REVOCATIONS as i64)
            .map(|n| owed("here", 100 + n))
            .collect();
        let gave_way: Vec<_> = own.iter().filter_map(|k| c.owe_revocation(k)).collect();
        assert_eq!(gave_way, own[..1]);
        assert!(c.owed_revocations.contains(&theirs));

        assert!(!c.drop_old_foreign(9 + FOREIGN_KEPT));
        assert!(c.drop_old_foreign(10 + FOREIGN_KEPT));
        assert_eq!(c.owed_revocations, own[1..]);
        let e = c.server(&sid).unwrap();
        assert!(e.signed_out.is_empty() && e.no_saved_token.is_empty());
    }

    #[test]
    fn known_key_lists_match_the_structs() {
        let mut c = AppConfig::default();
        let mut s = ServerEntry::new("https://a", "A");
        s.user_id = Some("u".into());
        s.username = Some("n".into());
        s.last_room = Some("r".into());
        s.token_kind = Some(TokenKind::Login);
        let mark = AccountMark {
            installation: "i".into(),
            user_id: "u".into(),
            at: 1,
        };
        s.signed_out = vec![mark.clone()];
        s.no_saved_token = vec![mark];
        s.status_hold = Some(crate::quiet::StatusHold {
            user_id: "u".into(),
            status: rocketchat::models::UserStatus::Online,
            text: String::new(),
            released: false,
            expires_at: None,
        });
        s.status_expiry = Some(crate::quiet::StatusExpiry {
            user_id: "u".into(),
            at: 1,
            status: rocketchat::models::UserStatus::Busy,
            text: String::new(),
            restore: None,
        });
        s.set_thread_kept("r", "t", true);
        let mut pending = crate::flags::FlagBlob::default();
        pending
            .edit(
                &crate::flags::FlagBlob::default(),
                &crate::flags::FlagEdit::Room {
                    rid: "r".into(),
                    color: Some(crate::flags::FlagColor::Red),
                },
                1,
                "d",
            )
            .unwrap();
        s.set_pending_flags("u", &pending);
        s.set_pending_blob(
            "u",
            &crate::service_sync::tests::toy(&[("a", Some("1"), 1)]),
        );
        s.e2e_kept_passphrases = vec!["u".into()];
        s.http_confirmed_url = Some("http://a.example".into());
        s.site_url = Some("https://chat.a.example".into());
        s.encrypted_rooms_kept = true;
        c.add_server(s);
        c.ensure_device_id();
        c.mark_secret_deletion("rustket:s:u");
        c.to_delete = vec![ToDelete::default()];
        c.owe_revocation("rustket-revoke:s:u:1-a");
        c.ui.use_real_names = Some(true);
        c.ui.theme_name = Some("forest".into());
        c.ui.clock_follows_device = false;
        c.accepted_terms = 1;
        c.secret_leftovers_pending = true;
        c.proxy = ProxyPrefs {
            mode: ProxyMode::Manual,
            address: "http://proxy.test:80".into(),
            bypass: "a.test".into(),
            user: "u".into(),
        };
        crate::sidebar_layout::apply(
            &mut c.ui,
            crate::sidebar_layout::LayoutEdit::AddGroup {
                name: "Work".into(),
                types: vec![GroupType::Channels],
            },
        );
        c.ui.sidebar_section_prefs.insert(
            "channels".into(),
            SectionPrefs {
                sort: Some(SidebarSort::Alphabetical),
                unread_first: None,
            },
        );
        assert!(!c.ui.sidebar_order.is_empty());
        c.window = Some(WindowGeometry {
            x: Some(1),
            y: Some(2),
            width: 3,
            height: 4,
            maximized: true,
        });
        let t = toml::Table::try_from(&c).unwrap();
        let keys = |t: &toml::Table| {
            let mut k: Vec<String> = t.keys().cloned().collect();
            k.sort();
            k
        };
        let sorted = |l: &[&str]| {
            let mut k: Vec<String> = l.iter().map(|s| (*s).to_owned()).collect();
            k.sort();
            k
        };
        assert_eq!(keys(&t), sorted(APP_KEYS));
        assert_eq!(keys(t["ui"].as_table().unwrap()), sorted(UI_KEYS));
        assert_eq!(keys(t["window"].as_table().unwrap()), sorted(WINDOW_KEYS));
        assert_eq!(keys(t["proxy"].as_table().unwrap()), sorted(PROXY_KEYS));
        assert_eq!(
            keys(t["servers"][0].as_table().unwrap()),
            sorted(SERVER_KEYS)
        );
    }

    /// The keys serde reads for `T` (its fields that are not skipped).
    fn fields_of<'de, T: Deserialize<'de>>() -> Vec<&'static str> {
        struct Ask<'a>(&'a mut Vec<&'static str>);
        impl<'de> serde::Deserializer<'de> for Ask<'_> {
            type Error = serde::de::value::Error;
            fn deserialize_any<V: serde::de::Visitor<'de>>(
                self,
                _: V,
            ) -> Result<V::Value, Self::Error> {
                Err(serde::de::Error::custom("not a struct"))
            }
            fn deserialize_struct<V: serde::de::Visitor<'de>>(
                self,
                _: &'static str,
                fields: &'static [&'static str],
                _: V,
            ) -> Result<V::Value, Self::Error> {
                self.0.extend(fields);
                Err(serde::de::Error::custom("fields read"))
            }
            serde::forward_to_deserialize_any! {
                bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str
                string bytes byte_buf option unit unit_struct newtype_struct
                seq tuple tuple_struct map enum identifier ignored_any
            }
        }
        let mut fields = Vec::new();
        let _ = T::deserialize(Ask(&mut fields));
        fields
    }

    /// Each list of known keys names every field of its struct, also one
    /// that is written only when it is set.
    #[test]
    fn known_keys_are_the_fields_of_their_structs() {
        for (what, mut fields, known) in [
            ("config", fields_of::<AppConfig>(), APP_KEYS),
            ("ui", fields_of::<UiPrefs>(), UI_KEYS),
            ("server", fields_of::<ServerEntry>(), SERVER_KEYS),
            ("window", fields_of::<WindowGeometry>(), WINDOW_KEYS),
            ("proxy", fields_of::<ProxyPrefs>(), PROXY_KEYS),
        ] {
            let mut known = known.to_vec();
            fields.sort_unstable();
            known.sort_unstable();
            assert!(!fields.is_empty(), "{what}");
            assert_eq!(fields, known, "{what}");
        }
    }

    /// A field written only when it is set goes from the file once it is
    /// cleared, instead of coming back as an unknown key.
    #[test]
    fn a_cleared_server_flag_does_not_come_back() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = AppConfig::default();
        let mut s = ServerEntry::new("https://a.example", "A");
        s.encrypted_rooms_kept = true;
        c.add_server(s);
        c.save(dir.path()).unwrap();
        let mut c = AppConfig::load(dir.path()).unwrap();
        assert!(c.servers[0].encrypted_rooms_kept);
        c.servers[0].encrypted_rooms_kept = false;
        c.save(dir.path()).unwrap();
        assert!(!AppConfig::load(dir.path()).unwrap().servers[0].encrypted_rooms_kept);
    }

    #[test]
    fn pending_flags_are_per_account_and_survive_a_save() {
        use crate::flags::{FlagBlob, FlagColor, FlagEdit};
        let mut s = ServerEntry::new("https://a", "A");
        let mut b = FlagBlob::default();
        let room = |c| FlagEdit::Room {
            rid: "r1".into(),
            color: c,
        };
        b.edit(&FlagBlob::default(), &room(Some(FlagColor::Blue)), 5, "d")
            .unwrap();
        // A removal is a tombstone (null), which TOML cannot hold directly;
        // one older than the flags' tombstone TTL is not saved.
        let now = chrono::Utc::now().timestamp_millis();
        let mut gone = FlagBlob::default();
        gone.edit(&b, &room(None), now, "d").unwrap();
        let mut stale = FlagBlob::default();
        stale.edit(&b, &room(None), 6, "d").unwrap();
        let mut old = ServerEntry::new("https://a", "A");
        assert!(old.set_pending_flags("u1", &stale));
        assert!(old.pending_flags("u1").is_empty());
        assert!(s.set_pending_flags("u1", &b));
        assert!(!s.set_pending_flags("u1", &b));
        assert!(s.set_pending_flags("u2", &gone));
        let mut c = AppConfig::default();
        c.add_server(s);
        let (dev, created) = c.ensure_device_id();
        assert!(created && crate::flags::valid_id(&dev));
        assert_eq!(c.ensure_device_id(), (dev.clone(), false));
        let text = toml::to_string(&c).unwrap();
        let mut c = AppConfig::parse(&text).unwrap();
        assert_eq!(c.device_id.as_deref(), Some(dev.as_str()));
        let s = &mut c.servers[0];
        assert_eq!(s.pending_flags("u1").to_value(), b.to_value());
        assert_eq!(s.pending_flags("u2").to_value(), gone.to_value());
        assert!(s.pending_flags("u2").view().room("r1").is_none());
        assert!(s.pending_flags("u3").is_empty());
        assert!(s.set_pending_flags("u1", &FlagBlob::default()));
        assert!(!s.set_pending_flags("u1", &FlagBlob::default()));
        assert_eq!(s.pending_flags_all_accounts.len(), 1);
        // Junk entries and an unparsable blob are ignored.
        let c = AppConfig::parse(
            r#"
            device_id = 5
            [[servers]]
            id = "s"
            pending_flags = [{ user_id = "u", blob = "not json" }, "junk"]
            "#,
        )
        .unwrap();
        assert_eq!(c.device_id, None);
        assert!(c.servers[0].pending_flags("u").is_empty());
    }

    #[test]
    fn pending_service_blobs_are_per_account_and_key() {
        use crate::service_sync::SyncBlob;
        use crate::service_sync::tests::{Toy, toy};
        let mut s = ServerEntry::new("https://a", "A");
        // Recent enough for the toy's tombstone TTL; older ones are not saved.
        let now = chrono::Utc::now().timestamp_millis();
        let a = toy(&[("a", Some("1"), 5), ("gone", None, now)]);
        let b = toy(&[("b", Some("2"), 7)]);
        assert!(s.set_pending_blob("u1", &a));
        assert!(!s.set_pending_blob("u1", &a));
        assert!(s.set_pending_blob("u2", &b));
        // Flags stay in their own list, other keys do not touch it.
        let mut flags = crate::flags::FlagBlob::default();
        flags
            .edit(
                &crate::flags::FlagBlob::default(),
                &crate::flags::FlagEdit::Room {
                    rid: "r1".into(),
                    color: Some(crate::flags::FlagColor::Red),
                },
                1,
                "d",
            )
            .unwrap();
        assert!(s.set_pending_blob("u1", &flags));
        assert_eq!(s.pending_flags_all_accounts.len(), 1);
        assert_eq!(s.pending_service_all_accounts.len(), 2);
        let mut c = AppConfig::default();
        c.add_server(s);
        let mut c = AppConfig::parse(&toml::to_string(&c).unwrap()).unwrap();
        let s = &mut c.servers[0];
        assert_eq!(s.pending_blob::<Toy>("u1"), a, "tombstones survive TOML");
        let mut stale = ServerEntry::new("https://a", "A");
        stale.set_pending_blob("u1", &toy(&[("a", Some("1"), 5), ("gone", None, 6)]));
        assert_eq!(stale.pending_blob::<Toy>("u1"), toy(&[("a", Some("1"), 5)]));
        assert_eq!(s.pending_blob::<Toy>("u2"), b);
        assert!(s.pending_blob::<Toy>("u3").is_empty());
        assert_eq!(s.pending_flags("u1").to_value(), flags.to_value());
        assert!(s.set_pending_blob("u1", &Toy::default()));
        assert!(!s.set_pending_blob("u1", &Toy::default()));
        assert_eq!(s.pending_service_all_accounts.len(), 1);
        assert_eq!(s.pending_flags_all_accounts.len(), 1);
        // Junk is ignored.
        let c = AppConfig::parse(
            r#"
            [[servers]]
            id = "s"
            pending_service = [{ user_id = "u", key = "rustketToy", blob = "not json" }, "junk", { user_id = "u" }]
            "#,
        )
        .unwrap();
        assert!(c.servers[0].pending_blob::<Toy>("u").is_empty());
        assert_eq!(c.servers[0].pending_service_all_accounts.len(), 1);
    }

    #[test]
    fn pending_mention_groups_survive_toml() {
        use crate::mention_groups::{MentionGroupBlob, MentionGroupEdit};
        let mut blob = MentionGroupBlob::default();
        let now = chrono::Utc::now().timestamp_millis();
        let edit = MentionGroupEdit::Upsert {
            id: "g1".into(),
            name: "backend".into(),
            members: vec!["alice".into(), "bob".into()],
        };
        blob.edit(&MentionGroupBlob::default(), &edit, now, "d")
            .unwrap();
        let gone = MentionGroupEdit::Delete { id: "g1".into() };
        let mut deleted = blob.clone();
        deleted
            .edit(&MentionGroupBlob::default(), &gone, now, "d")
            .unwrap();
        let mut s = ServerEntry::new("https://a", "A");
        assert!(s.set_pending_blob("u1", &deleted));
        assert!(s.pending_flags_all_accounts.is_empty());
        let mut c = AppConfig::default();
        c.add_server(s);
        let c = AppConfig::parse(&toml::to_string(&c).unwrap()).unwrap();
        let read: MentionGroupBlob = c.servers[0].pending_blob("u1");
        assert_eq!(read.groups, deleted.groups, "the removal survives");
    }

    fn with_sidebar_layout() -> AppConfig {
        use crate::sidebar_layout::{LayoutEdit, apply};
        let mut c = AppConfig::default();
        let mut s = ServerEntry::new("https://a", "A");
        s.user_id = Some("u".into());
        s.set_thread_kept("r1", "t1", true);
        c.add_server(s);
        apply(
            &mut c.ui,
            LayoutEdit::AddGroup {
                name: "Work".into(),
                types: vec![GroupType::Channels, GroupType::DirectMessages],
            },
        );
        apply(
            &mut c.ui,
            LayoutEdit::Move {
                id: SectionId::Builtin(crate::room_list::SectionKind::Threads),
                delta: -2,
            },
        );
        apply(
            &mut c.ui,
            LayoutEdit::SetSort {
                id: SectionId::Builtin(crate::room_list::SectionKind::Teams),
                sort: Some(SidebarSort::ActivityAsc),
            },
        );
        apply(
            &mut c.ui,
            LayoutEdit::SetThreadsMode(ThreadsMode::UnreadKept),
        );
        apply(
            &mut c.ui,
            LayoutEdit::SetDefaultSort(SidebarSort::ActivityAsc),
        );
        apply(&mut c.ui, LayoutEdit::SetThreadsLimit(50));
        c
    }

    #[test]
    fn sidebar_layout_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let c = with_sidebar_layout();
        c.save(dir.path()).unwrap();
        let text = fs::read_to_string(dir.path().join(CONFIG_FILE)).unwrap();
        assert!(text.contains("sidebar_sort = \"activity_asc\""), "{text}");
        assert!(text.contains("sidebar_threads = \"unread_kept\""), "{text}");
        assert!(text.contains("sidebar_threads_limit = 50"), "{text}");
        let loaded = AppConfig::load(dir.path()).unwrap();
        assert_eq!(loaded, c);
        assert_eq!(loaded.servers[0].kept_threads().count(), 1);
        // Defaults write none of the optional sidebar keys.
        let text = toml::to_string(&AppConfig::default()).unwrap();
        for k in ["sidebar_order", "sidebar_groups", "sidebar_section_prefs"] {
            assert!(!text.contains(k), "{k}");
        }
    }

    #[test]
    fn sidebar_lists_skip_bad_elements() {
        let c = AppConfig::parse(
            r#"
            [ui]
            sidebar_sort = "weird"
            unread_on_top = true
            sidebar_threads = "everything"
            sidebar_order = ["future_section", "channels", 3, "group:b"]
            sidebar_groups = [
                { id = "a", name = "A", types = ["teams"] },
                5,
                { id = "b", name = "B", types = ["channels", "omnichannel", "future"] },
                { id = "c", name = 7 },
            ]
            [ui.sidebar_section_prefs]
            channels = { sort = "weird", unread_first = true }
            teams = { sort = "alphabetical" }
            broken = 4
            [[servers]]
            id = "s"
            user_id = "u"
            kept_threads = [{ rid = "r", tmid = "t", user_id = "u" }, "junk"]
            "#,
        )
        .unwrap();
        let ui = &c.ui;
        assert_eq!(
            ui.sidebar_sort,
            SidebarSort::Activity,
            "only that key falls back"
        );
        assert!(ui.unread_on_top);
        assert_eq!(ui.sidebar_threads, ThreadsMode::Off);
        let groups: Vec<(&str, &[GroupType])> = ui
            .sidebar_groups
            .iter()
            .map(|g| (g.id.as_str(), g.types.as_slice()))
            .collect();
        assert_eq!(
            groups,
            [
                ("a", &[GroupType::Teams][..]),
                ("b", &[GroupType::Channels][..])
            ]
        );
        assert_eq!(
            ui.sidebar_order,
            [
                SectionId::Unknown("future_section".into()),
                SectionId::Builtin(crate::room_list::SectionKind::Channels),
                SectionId::group("b"),
            ]
        );
        assert!(
            !crate::sidebar_layout::effective_order(ui)
                .iter()
                .any(SectionId::is_unknown)
        );
        assert_eq!(ui.sidebar_section_prefs.len(), 2);
        assert_eq!(ui.sidebar_section_prefs["channels"].sort, None);
        assert_eq!(
            ui.sidebar_section_prefs["channels"].unread_first,
            Some(true)
        );
        assert_eq!(
            ui.sidebar_section_prefs["teams"].sort,
            Some(SidebarSort::Alphabetical)
        );
        assert_eq!(c.servers[0].kept_threads().count(), 1);
        // The unknown order id survives a save.
        let text = toml::to_string(&c).unwrap();
        assert!(text.contains("future_section"));
        let c = AppConfig::parse("[ui]\nsidebar_sort = \"activity_asc\"").unwrap();
        assert_eq!(c.ui.sidebar_sort, SidebarSort::ActivityAsc);
    }

    #[test]
    fn inbox_prefs_default_and_round_trip() {
        let d = UiPrefs::default();
        assert!(d.sidebar_pinned_views && !d.inbox_include_muted);
        let c = AppConfig::parse("[ui]\nunread_on_top = true").unwrap();
        assert!(c.ui.sidebar_pinned_views);
        let mut c = AppConfig::default();
        c.ui.sidebar_pinned_views = false;
        c.ui.inbox_include_muted = true;
        let back = AppConfig::parse(&toml::to_string(&c).unwrap()).unwrap();
        assert!(!back.ui.sidebar_pinned_views && back.ui.inbox_include_muted);
    }

    #[test]
    fn reminder_prefs_default_round_trip_and_clamp() {
        let d = UiPrefs::default();
        assert!(d.reminder_notifications && d.reminder_sound);
        assert_eq!(d.morning_hour(), 9);
        let c = AppConfig::parse("[ui]\nreminder_morning_hour = 3").unwrap();
        assert_eq!(c.ui.morning_hour(), 5);
        let c = AppConfig::parse("[ui]\nreminder_morning_hour = 20").unwrap();
        assert_eq!(c.ui.morning_hour(), 12);
        let mut c = AppConfig::default();
        c.ui.reminder_sound = false;
        c.ui.reminder_morning_hour = 7;
        let back = AppConfig::parse(&toml::to_string(&c).unwrap()).unwrap();
        assert!(!back.ui.reminder_sound && back.ui.reminder_notifications);
        assert_eq!(back.ui.morning_hour(), 7);
        // Not set: follows the message sound; set: stays independent.
        let c = AppConfig::parse("[ui]\nsound = false").unwrap();
        assert!(!c.ui.reminder_sound);
        let c = AppConfig::parse("[ui]\nsound = true").unwrap();
        assert!(c.ui.reminder_sound);
        let c = AppConfig::parse("[ui]\nsound = false\nreminder_sound = true").unwrap();
        assert!(c.ui.reminder_sound);
    }

    #[test]
    fn quiet_settings_default_and_round_trip() {
        use crate::quiet::{DayHours, PauseState, StatusExpiry, StatusHold};
        use rocketchat::models::UserStatus;
        let d = AppConfig::default();
        assert!(d.ui.pause_sets_busy);
        assert!(!d.ui.working_hours.enabled);
        assert_eq!(d.pause, PauseState::default());
        let mut c = AppConfig::default();
        c.ui.pause_sets_busy = false;
        c.ui.working_hours.enabled = true;
        c.ui.working_hours.set_day(
            chrono::Weekday::Sat,
            DayHours {
                on: true,
                start: 22 * 60,
                end: 6 * 60,
            },
        );
        c.pause.paused_until = Some(1_900_000_000_000);
        c.servers.push(ServerEntry {
            id: ServerId("s1".into()),
            url: "https://x.example".into(),
            status_hold: Some(StatusHold {
                user_id: "u1".into(),
                status: UserStatus::Away,
                text: "Lunch".into(),
                released: false,
                expires_at: None,
            }),
            status_expiry: Some(StatusExpiry {
                user_id: "u1".into(),
                at: 5,
                status: UserStatus::Busy,
                text: "Meeting".into(),
                restore: Some(UserStatus::Online),
            }),
            ..Default::default()
        });
        let text = toml::to_string(&c).unwrap();
        let back = AppConfig::parse(&text).unwrap();
        assert_eq!(back.ui.working_hours, c.ui.working_hours);
        assert!(!back.ui.pause_sets_busy);
        assert_eq!(back.pause, c.pause);
        assert_eq!(back.servers[0].status_hold, c.servers[0].status_hold);
        assert_eq!(back.servers[0].status_expiry, c.servers[0].status_expiry);
        // A broken entry falls back alone.
        let c = AppConfig::parse(
            "[pause]\npaused_until = \"soon\"\n[[servers]]\nid = \"s\"\nurl = \"https://x\"\nstatus_hold = 3\n",
        )
        .unwrap();
        assert_eq!(c.pause, PauseState::default());
        assert_eq!(c.servers[0].status_hold, None);
        assert_eq!(c.servers[0].url, "https://x");
    }

    #[test]
    fn sidebar_starred_threads_defaults_on() {
        assert!(UiPrefs::default().sidebar_starred_threads);
        let c = AppConfig::parse("[ui]\nunread_on_top = true").unwrap();
        assert!(c.ui.sidebar_starred_threads);
        let mut c = AppConfig::default();
        c.ui.sidebar_starred_threads = false;
        let text = toml::to_string(&c).unwrap();
        assert!(text.contains("sidebar_starred_threads = false"), "{text}");
        assert!(!AppConfig::parse(&text).unwrap().ui.sidebar_starred_threads);
    }

    #[test]
    fn sidebar_threads_limit_defaults_and_bounds() {
        assert_eq!(
            UiPrefs::default().sidebar_threads_limit,
            DEFAULT_SIDEBAR_THREADS_LIMIT
        );
        let limit = |v: &str| {
            AppConfig::parse(&format!(
                "[ui]\nunread_on_top = true\nsidebar_threads_limit = {v}"
            ))
            .unwrap()
            .ui
        };
        for (v, want) in [
            ("0", 0),
            ("7", 7),
            ("9999", MAX_SIDEBAR_THREADS_LIMIT),
            ("-3", DEFAULT_SIDEBAR_THREADS_LIMIT),
            ("\"many\"", DEFAULT_SIDEBAR_THREADS_LIMIT),
            ("1.5", DEFAULT_SIDEBAR_THREADS_LIMIT),
        ] {
            let ui = limit(v);
            assert_eq!(ui.sidebar_threads_limit, want, "{v}");
            assert!(ui.unread_on_top, "only that key falls back ({v})");
        }
        let c = AppConfig::parse("[ui]\nzoom = 1.0").unwrap();
        assert_eq!(c.ui.sidebar_threads_limit, DEFAULT_SIDEBAR_THREADS_LIMIT);
        let mut c = AppConfig::default();
        c.ui.sidebar_threads_limit = 0;
        let text = toml::to_string(&c).unwrap();
        assert_eq!(AppConfig::parse(&text).unwrap().ui.sidebar_threads_limit, 0);
    }

    #[test]
    fn hardware_acceleration_defaults_on() {
        assert!(UiPrefs::default().hardware_acceleration);
        assert!(
            AppConfig::parse("[ui]\nzoom = 1.0")
                .unwrap()
                .ui
                .hardware_acceleration
        );
        let c = AppConfig::parse("[ui]\nhardware_acceleration = false").unwrap();
        assert!(!c.ui.hardware_acceleration);
        let text = toml::to_string(&c).unwrap();
        assert!(!AppConfig::parse(&text).unwrap().ui.hardware_acceleration);
        let c = AppConfig::parse("[ui]\nhardware_acceleration = \"no\"").unwrap();
        assert!(c.ui.hardware_acceleration, "invalid value falls back");
    }

    #[test]
    fn system_title_bar_defaults_off() {
        assert!(!UiPrefs::default().system_title_bar);
        assert!(
            !AppConfig::parse("[ui]\nzoom = 1.0")
                .unwrap()
                .ui
                .system_title_bar
        );
        let c = AppConfig::parse("[ui]\nsystem_title_bar = true").unwrap();
        assert!(c.ui.system_title_bar);
        let text = toml::to_string(&c).unwrap();
        assert!(AppConfig::parse(&text).unwrap().ui.system_title_bar);
        let c = AppConfig::parse("[ui]\nsystem_title_bar = 1").unwrap();
        assert!(!c.ui.system_title_bar, "invalid value falls back");
    }

    #[test]
    fn log_file_defaults_off() {
        assert!(!UiPrefs::default().log_file);
        assert!(!AppConfig::parse("[ui]\nzoom = 1.0").unwrap().ui.log_file);
        let c = AppConfig::parse("[ui]\nlog_file = true").unwrap();
        assert!(c.ui.log_file);
        let text = toml::to_string(&c).unwrap();
        assert!(AppConfig::parse(&text).unwrap().ui.log_file);
        let c = AppConfig::parse("[ui]\nlog_file = \"yes\"\nzoom = 1.5").unwrap();
        assert!(!c.ui.log_file, "invalid value falls back");
        assert!(
            (c.ui.zoom - 1.5).abs() < f32::EPSILON,
            "other keys are kept"
        );
    }

    #[test]
    fn update_prefs_default_and_parse() {
        let c = AppConfig::parse("[ui]\nzoom = 1.0").unwrap();
        assert!(c.ui.check_updates && !c.ui.update_prereleases);
        let c = AppConfig::parse("[ui]\ncheck_updates = false\nupdate_prereleases = true").unwrap();
        assert!(!c.ui.check_updates && c.ui.update_prereleases);
        let text = toml::to_string(&c).unwrap();
        assert_eq!(AppConfig::parse(&text).unwrap().ui, c.ui);
        let c = AppConfig::parse("[ui]\ncheck_updates = \"no\"").unwrap();
        assert!(c.ui.check_updates, "invalid value falls back");
    }

    #[test]
    fn mark_read_on_open_defaults_off() {
        let c = AppConfig::parse("").unwrap();
        assert!(!c.ui.mark_read_on_open);
        let c = AppConfig::parse("[ui]\nmark_read_on_open = true").unwrap();
        assert!(c.ui.mark_read_on_open);
        let c = AppConfig::parse("[ui]\nmark_read_on_open = \"yes\"").unwrap();
        assert!(!c.ui.mark_read_on_open, "invalid value falls back");
    }

    #[test]
    fn escape_marks_read_defaults_on() {
        let c = AppConfig::parse("[ui]\nzoom = 1.0").unwrap();
        assert!(c.ui.escape_marks_read);
        let c = AppConfig::parse("[ui]\nescape_marks_read = false").unwrap();
        assert!(!c.ui.escape_marks_read);
    }

    #[test]
    fn broad_confirm_and_utc_offset_default_on() {
        let c = AppConfig::parse("[ui]\nzoom = 1.0").unwrap();
        assert!(c.ui.confirm_broad_mentions && c.ui.share_utc_offset);
        let c = AppConfig::parse("[ui]\nconfirm_broad_mentions = false\nshare_utc_offset = false")
            .unwrap();
        assert!(!c.ui.confirm_broad_mentions && !c.ui.share_utc_offset);
    }

    #[test]
    fn loaded_values_are_sanitised() {
        let c = AppConfig::parse("[ui]\nzoom = nan\n[window]\nwidth = 0\nheight = 0").unwrap();
        assert_eq!(c.ui.zoom, 1.0);
        assert_eq!(c.window, None);
        let c = AppConfig::parse("[ui]\nzoom = -inf\n[window]\nmaximized = true").unwrap();
        assert_eq!(c.ui.zoom, 1.0);
        assert_eq!(c.window, None, "no size");
        let c = AppConfig::parse("[ui]\nzoom = 40.0").unwrap();
        assert_eq!(c.ui.zoom, *ZOOM_RANGE.end());
        let c = AppConfig::parse("[ui]\nimage_cache_mb = 1").unwrap();
        assert_eq!(c.ui.image_cache_mb, *IMAGE_CACHE_MB_RANGE.start());
        let c = AppConfig::parse("[ui]\nzoom = 1.0").unwrap();
        assert_eq!(c.ui.image_cache_mb, DEFAULT_IMAGE_CACHE_MB);
        let c = AppConfig::parse(
            "active_server = \"gone\"\n[[servers]]\nid = \"a\"\nurl = \"https://1\"\n[[servers]]\nid = \"a\"\nurl = \"https://2\"\n[[servers]]\nid = \"\"\nurl = \"https://3\"",
        )
        .unwrap();
        assert_eq!(c.servers.len(), 3);
        let ids: std::collections::HashSet<_> = c.servers.iter().map(|s| s.id.clone()).collect();
        assert_eq!(ids.len(), 3, "duplicate and empty ids replaced");
        assert_eq!(c.servers[0].id, ServerId("a".into()));
        assert_eq!(c.active_server, Some(ServerId("a".into())));
    }

    #[test]
    fn generated_server_ids_are_written_back() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(CONFIG_FILE),
            "[[servers]]\nurl = \"https://x.example\"\n",
        )
        .unwrap();
        let a = AppConfig::load(dir.path()).unwrap();
        let b = AppConfig::load(dir.path()).unwrap();
        assert_eq!(a.servers[0].id, b.servers[0].id, "stable across loads");
    }

    #[test]
    fn save_twice() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = AppConfig::default();
        c.save(dir.path()).unwrap();
        c.ui.zoom = 2.0;
        c.save(dir.path()).unwrap();
        assert_eq!(AppConfig::load(dir.path()).unwrap().ui.zoom, 2.0);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_config_is_written_through() {
        let dir = tempfile::tempdir().unwrap();
        let dots = tempfile::tempdir().unwrap();
        let target = dots.path().join("rustket.toml");
        fs::write(&target, "").unwrap();
        std::os::unix::fs::symlink(&target, dir.path().join(CONFIG_FILE)).unwrap();
        let mut c = AppConfig::default();
        c.ui.zoom = 1.25;
        c.save(dir.path()).unwrap();
        let link = dir.path().join(CONFIG_FILE);
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(AppConfig::load(dir.path()).unwrap().ui.zoom, 1.25);
        assert!(fs::read_to_string(&target).unwrap().contains("zoom = 1.25"));
        // No temp files left next to the link or the target.
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        assert_eq!(fs::read_dir(dots.path()).unwrap().count(), 1);
    }

    #[test]
    fn remove_server_moves_active() {
        let mut c = AppConfig::default();
        let a = c.add_server(ServerEntry::new("https://a", "A"));
        let b = c.add_server(ServerEntry::new("https://b", "B"));
        assert_eq!(c.active_server, Some(a.clone()));
        c.remove_server(&a);
        assert_eq!(c.active_server, Some(b.clone()));
        c.remove_server(&b);
        assert_eq!(c.active_server, None);
    }

    #[test]
    fn recent_status_texts_round_trip_and_are_capped() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = AppConfig::default();
        c.set_recent_status_texts(
            ["a", " b ", "a", "", "c", "d", "e", "f", "g"]
                .map(String::from)
                .to_vec(),
        );
        assert_eq!(c.recent_status_texts, ["a", "b", "c", "d", "e"]);
        c.save(dir.path()).unwrap();
        let back = AppConfig::load(dir.path()).unwrap();
        assert_eq!(back.recent_status_texts, ["a", "b", "c", "d", "e"]);
        // Older files without the key, and too long or invalid lists.
        assert!(AppConfig::parse("").unwrap().recent_status_texts.is_empty());
        let c = AppConfig::parse(
            "recent_status_texts = [1, \"x\", \"x\", \"2\", \"3\", \"4\", \"5\", \"6\"]",
        )
        .unwrap();
        assert_eq!(c.recent_status_texts, ["x", "2", "3", "4", "5"]);
    }

    #[test]
    fn pending_secret_deletions_round_trip_and_survive_server_removal() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = AppConfig::default();
        let sid = c.add_server(ServerEntry::new("https://chat.example.com", "Chat"));
        assert!(c.mark_secret_deletion("rustket:s:u"));
        assert!(!c.mark_secret_deletion("rustket:s:u"), "no duplicates");
        assert!(!c.mark_secret_deletion(""));
        assert!(c.mark_secret_deletion("rustket-e2e:s:u:private_key"));
        c.remove_server(&sid);
        c.save(dir.path()).unwrap();
        let mut back = AppConfig::load(dir.path()).unwrap();
        assert_eq!(
            back.pending_secret_deletions,
            ["rustket:s:u", "rustket-e2e:s:u:private_key"]
        );
        assert!(back.is_secret_deletion_pending("rustket:s:u"));
        assert!(back.clear_secret_deletions(&["rustket:s:u".to_owned()]));
        assert!(!back.clear_secret_deletions(&["rustket:s:u".to_owned()]));
        assert!(!back.is_secret_deletion_pending("rustket:s:u"));
        // Older files without the key; invalid and repeated elements.
        assert!(
            AppConfig::parse("")
                .unwrap()
                .pending_secret_deletions
                .is_empty()
        );
        let c = AppConfig::parse("pending_secret_deletions = [1, \"a\", \"a\", \"b\"]").unwrap();
        assert_eq!(c.pending_secret_deletions, ["a", "b"]);
        // An emptied list leaves the file.
        back.clear_secret_deletions(&["rustket-e2e:s:u:private_key".to_owned()]);
        back.save(dir.path()).unwrap();
        let text = std::fs::read_to_string(dir.path().join(CONFIG_FILE)).unwrap();
        assert!(!text.contains("pending_secret_deletions"), "{text}");
    }

    #[test]
    fn secret_leftovers_pending_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = AppConfig {
            secret_leftovers_pending: true,
            ..AppConfig::default()
        };
        c.save(dir.path()).unwrap();
        let back = AppConfig::load(dir.path()).unwrap();
        assert!(back.secret_leftovers_pending);
        c = back;
        c.secret_leftovers_pending = false;
        c.save(dir.path()).unwrap();
        let text = std::fs::read_to_string(dir.path().join(CONFIG_FILE)).unwrap();
        assert!(!text.contains("secret_leftovers_pending"), "{text}");
        for text in ["", "secret_leftovers_pending = 1"] {
            assert!(!AppConfig::parse(text).unwrap().secret_leftovers_pending);
        }
    }

    #[test]
    fn never_saved_only_without_any_trace_of_a_config() {
        let dir = tempfile::tempdir().unwrap();
        assert!(AppConfig::never_saved(&dir.path().join("missing")));
        assert!(AppConfig::never_saved(dir.path()));
        fs::write(dir.path().join("other"), "").unwrap();
        assert!(AppConfig::never_saved(dir.path()));
        for name in [CONFIG_FILE, "config.toml.broken-1"] {
            let path = dir.path().join(name);
            // Also as a directory, which cannot be read as a file.
            fs::write(&path, "").unwrap();
            assert!(!AppConfig::never_saved(dir.path()), "{name}");
            fs::remove_file(&path).unwrap();
            fs::create_dir(&path).unwrap();
            assert!(!AppConfig::never_saved(dir.path()), "{name}");
            fs::remove_dir(&path).unwrap();
        }
        // The directory is a file.
        fs::write(dir.path().join("file"), "").unwrap();
        assert!(!cfg!(unix) || !AppConfig::never_saved(&dir.path().join("file")));
        #[cfg(unix)]
        {
            let link = dir.path().join(CONFIG_FILE);
            std::os::unix::fs::symlink(dir.path().join("gone"), link).unwrap();
            assert!(!AppConfig::never_saved(dir.path()));
        }
    }

    /// What the repair of the file leaves out stays beside it.
    #[test]
    fn a_file_with_a_workspace_that_cannot_be_read_is_kept() {
        let whole = "[[servers]]\nid = \"a\"\nurl = \"https://h\"\n";
        for (text, unread) in [
            ("", false),
            (whole, false),
            ("[[servers]]\nurl = \"https://h\"\n", false),
            ("servers = [1]", true),
            ("servers = 1", true),
            ("[[servers]]\nid = 5\nurl = \"https://h\"\n", true),
        ] {
            let text = format!("{text}\n[proxy]\npassword = \"pw\"\naddress = \"h:1\"\n");
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join(CONFIG_FILE), &text).unwrap();
            let kept = || -> Vec<String> {
                let files = fs::read_dir(dir.path()).unwrap().map(|f| f.unwrap().path());
                files
                    .filter(|f| f.to_string_lossy().contains(".broken-"))
                    .map(|f| fs::read_to_string(f).unwrap())
                    .collect()
            };
            AppConfig::load(dir.path()).unwrap();
            assert_eq!(kept().len(), usize::from(unread), "{text}");
            for copy in kept() {
                assert!(!copy.contains("pw") && !copy.contains("h:1"), "{copy}");
                let read = |t: &str| toml::from_str::<toml::Table>(t).unwrap()["servers"].clone();
                assert_eq!(read(&copy), read(&text));
            }
            // Repaired: once.
            let (_, repair) =
                AppConfig::parse_inner(&fs::read_to_string(dir.path().join(CONFIG_FILE)).unwrap())
                    .unwrap();
            assert!(!repair.servers_unread, "{text}");
        }
    }

    /// Deletions are of the installation that asked for them; those that an
    /// older version wrote without an id are followed at its first start only.
    #[test]
    fn deletions_are_of_one_installation() {
        use crate::installation::FOREIGN_KEPT;
        let dir = tempfile::tempdir().unwrap();
        let load = |id: &str, first: bool, now: i64| {
            let mut c = AppConfig::load(dir.path()).unwrap();
            c.set_installation(id.into(), first, now);
            c
        };
        let mut c = AppConfig::default();
        let sid = c.add_server(ServerEntry::new("https://a", "A"));
        c.mark_secret_deletion("older");
        c.save(dir.path()).unwrap();

        let mut c = load("here", true, 10);
        assert_eq!(c.pending_secret_deletions, ["older"]);
        c.mark_secret_deletion("mine");
        c.remove_server(&sid);
        c.save(dir.path()).unwrap();
        let text = fs::read_to_string(dir.path().join(CONFIG_FILE)).unwrap();
        assert!(!text.contains("pending_secret_deletions"), "{text}");

        let mut c = load("there", true, 20);
        assert!(!c.is_secret_deletion_pending("mine") && c.removed_servers.is_empty());
        c.mark_secret_deletion("theirs");
        c.deletions_at = 20;
        c.save(dir.path()).unwrap();
        // An older version between.
        let mut c = AppConfig::load(dir.path()).unwrap();
        c.mark_secret_deletion("without");
        c.save(dir.path()).unwrap();

        let mut c = AppConfig::load(dir.path()).unwrap();
        c.mark_secret_deletion("before the id");
        c.set_installation("here".into(), false, 30);
        let own = ["before the id", "older", "mine"];
        assert_eq!(c.pending_secret_deletions, own);
        assert_eq!(c.removed_servers, std::slice::from_ref(&sid));
        c.save(dir.path()).unwrap();
        let mut c = AppConfig::load(dir.path()).unwrap();
        assert_eq!(c.pending_secret_deletions, ["without"], "left alone");
        c.set_installation("here".into(), false, 40);
        assert_eq!(c.pending_secret_deletions, own);
        assert_eq!(c.to_delete.len(), 1);
        assert!(!c.drop_old_foreign(19 + FOREIGN_KEPT));
        assert!(c.drop_old_foreign(20 + FOREIGN_KEPT));
        assert_eq!(c.pending_secret_deletions, own);
        assert!(c.to_delete.is_empty());
    }

    /// Another installation drops a list by the time of its last change, not of
    /// the start of the program that wrote it; what a program that runs on
    /// still lists gets a newer time, long before it is dropped.
    #[test]
    fn a_long_run_keeps_its_deletions() {
        use crate::installation::{FOREIGN_KEPT, OWN_RENEWED};
        let dir = tempfile::tempdir().unwrap();
        let now = chrono::Utc::now().timestamp();
        let kept = |at: i64| {
            let mut c = AppConfig::load(dir.path()).unwrap();
            c.set_installation("there".into(), false, at);
            c.drop_old_foreign(at);
            c.to_delete.len()
        };
        let mut c = AppConfig::default();
        let sid = c.add_server(ServerEntry::new("https://a", "A"));
        c.set_installation("here".into(), true, now - FOREIGN_KEPT - 1);
        assert!(!c.renew_deletions(now), "nothing listed, nothing to write");
        c.mark_secret_deletion("mine");
        c.save(dir.path()).unwrap();
        assert_eq!(kept(now), 1);
        c.deletions_at = 0;
        c.remove_server(&sid);
        assert!(c.deletions_at >= now);
        c.deletions_at = 0;
        assert!(c.clear_secret_deletions(&["mine".into()]));
        assert!(c.deletions_at >= now);

        // It runs on: one write in all that time.
        c.deletions_at = now;
        c.save(dir.path()).unwrap();
        let mut at = now;
        for day in 1..=45 {
            at = now + day * 24 * 3600;
            let due = day * 24 * 3600 == OWN_RENEWED;
            assert_eq!(c.renew_deletions(at), due, "day {day}");
            if due {
                c.save(dir.path()).unwrap();
            }
        }
        assert_eq!(kept(now + FOREIGN_KEPT), 1);
        assert_eq!(kept(now + OWN_RENEWED + FOREIGN_KEPT), 0);
        // A start reads the time as it is.
        let mut c = AppConfig::load(dir.path()).unwrap();
        c.set_installation("here".into(), false, at);
        assert_eq!(c.deletions_at, now + OWN_RENEWED);
    }

    const DAY: i64 = 24 * 3600;
    const NOW: i64 = 100 * DAY;

    fn owed(by: &str, at: i64) -> String {
        format!("rustket-revoke:a:U1:{at}-{by}-x")
    }

    /// `c` as the installation `id` has it, which was made before.
    fn as_of(c: &AppConfig, id: &str) -> AppConfig {
        let mut c = AppConfig::parse(&file_of(c)).unwrap();
        c.set_installation(id.into(), false, NOW);
        c
    }

    fn file_of(c: &AppConfig) -> String {
        toml::to_string(c.for_file().as_ref()).unwrap()
    }

    /// One note of each kind by `c`'s installation; another `user`, another
    /// note.
    fn note_all(c: &mut AppConfig, sid: &ServerId, user: &str, at: i64) {
        c.mark_signed_out(sid, user, at);
        c.note_no_token(sid, user, at);
        let by = c.installation.clone().unwrap();
        c.owe_revocation(&owed(&by, at));
        c.mark_secret_deletion(&format!("{by}:{user}"));
        c.deletions_at = at;
    }

    /// Who noted what: `to_delete`, owed, `signed_out`, `no_saved_token`.
    fn notes(c: &AppConfig) -> [Vec<String>; 4] {
        let file = AppConfig::parse(&file_of(c)).unwrap();
        let marks = |of: fn(&ServerEntry) -> &Vec<AccountMark>| {
            let all = file.servers.iter().flat_map(of);
            all.map(|m| format!("{}:{}", m.installation, m.user_id))
                .collect()
        };
        let lists = file.to_delete.iter();
        [
            lists.flat_map(|d| d.secrets.clone()).collect(),
            file.owed_revocations.clone(),
            marks(|s| &s.signed_out),
            marks(|s| &s.no_saved_token),
        ]
    }

    /// A workspace, and one note of each kind by `here` and by `there`.
    fn noted_by_two() -> (AppConfig, ServerId) {
        let mut c = AppConfig::default();
        let sid = c.add_server(ServerEntry::new("https://a", "A"));
        let mut there = as_of(&c, "there");
        note_all(&mut there, &sid, "U1", NOW);
        let mut here = as_of(&there, "here");
        note_all(&mut here, &sid, "U1", NOW);
        (here, sid)
    }

    /// What another installation has dropped, changed or added since the start
    /// is so after a save here, and its copy of the own notes counts nothing.
    #[test]
    fn notes_of_others_are_those_of_the_file() {
        let (here, sid) = noted_by_two();
        // Without a change nothing changes, the order neither.
        let mut c = here.clone();
        c.take_foreign_notes(&file_of(&here), &[], NOW);
        assert_eq!(file_of(&c), file_of(&here));

        // The other one is done with its notes, and has old ones of this one.
        let mut there = as_of(&here, "there");
        there.signed_in(&sid);
        there.owed_revocations.retain(|k| *k == owed("here", NOW));
        there.pending_secret_deletions.clear();
        let mut c = here.clone();
        c.signed_in(&sid);
        c.owed_revocations.retain(|k| *k != owed("here", NOW));
        c.pending_secret_deletions.clear();
        note_all(&mut c, &sid, "U2", NOW + 1);
        c.take_foreign_notes(&file_of(&there), &[], NOW);
        let own = |a: &str| vec![a.to_owned()];
        let marks = || own("here:U2");
        assert_eq!(
            notes(&c),
            [marks(), vec![owed("here", NOW + 1)], marks(), marks()]
        );

        // It has noted something else.
        note_all(&mut there, &sid, "U3", NOW + 2);
        c.take_foreign_notes(&file_of(&there), &[], NOW);
        let both = || vec!["here:U2".to_owned(), "there:U3".to_owned()];
        let [deletions, owes, out, none] = notes(&c);
        let mut deletions = deletions;
        deletions.sort();
        assert_eq!([deletions, out, none], [both(), both(), both()]);
        assert_eq!(owes, [owed("here", NOW + 1), owed("there", NOW + 2)]);
    }

    /// What was dropped for its age does not come back from the file; what grew
    /// old while the program ran stays until the next start.
    #[test]
    fn old_notes_do_not_come_back_from_the_file() {
        use crate::installation::FOREIGN_KEPT;
        let (here, sid) = noted_by_two();
        let file = file_of(&here);
        let later = NOW + FOREIGN_KEPT;
        let count = |c: &AppConfig| notes(c).map(|n| n.len());
        // Without an id none is its own: as without the file, all go.
        let unknown = AppConfig::parse(&file).unwrap();
        for (mut c, left) in [(here.clone(), 1), (unknown, 0)] {
            c.take_foreign_notes(&file, &[], later);
            assert_eq!(count(&c), [2; 4], "not dropped yet");
            assert!(c.drop_old_foreign(later));
            c.take_foreign_notes(&file, &[], later);
            assert_eq!(count(&c), [left; 4]);
        }
        // Nor does one arrive that was never read here.
        let mut there = as_of(&here, "there");
        note_all(&mut there, &sid, "U9", NOW - FOREIGN_KEPT);
        let mut c = here.clone();
        c.signed_in(&sid);
        c.take_foreign_notes(&file_of(&there), &[], NOW);
        assert_eq!(notes(&c)[2], [""; 0]);
    }

    /// From what is no config of this version nothing is taken, and a list that
    /// is none leaves what was read.
    #[test]
    fn a_file_that_says_nothing_changes_no_note() {
        let (here, _) = noted_by_two();
        let newer = format!("version = {}\n", CONFIG_VERSION + 1);
        let odd = format!(
            "version = 1\nto_delete = 1\nowed_revocations = \"x\"\n\
             [[servers]]\nid = \"{}\"\nsigned_out = 1\nno_saved_token = {{}}\n",
            here.servers[0].id
        );
        for text in ["", "servers = []", "version = 1\n[[servers", &newer, &odd] {
            let mut c = here.clone();
            c.take_foreign_notes(text, &[], NOW);
            assert_eq!(file_of(&c), file_of(&here), "{text}");
        }
    }

    /// While the own id is not known, every note with an id is that of the
    /// file; a deletion noted here is not lost, nor one that came meanwhile.
    #[test]
    fn without_an_id_the_notes_are_those_of_the_file() {
        let (mut here, sid) = noted_by_two();
        here.read_deletions = vec!["read".into(), "done".into()];
        let mut c = AppConfig::parse(&file_of(&here)).unwrap();
        c.mark_secret_deletion("noted here");
        c.mark_secret_deletion("noted and done");
        let followed: Vec<String> = c.own_deletions().cloned().collect();
        assert_eq!(followed, ["noted here", "noted and done"]);
        c.clear_secret_deletions(&["done".into(), "noted and done".into()]);

        let mut there = as_of(&here, "there");
        there.signed_in(&sid);
        note_all(&mut there, &sid, "U3", NOW + 1);
        there.read_deletions = ["read", "done", "noted and done", "came"]
            .map(str::to_owned)
            .to_vec();
        c.take_foreign_notes(&file_of(&there), &followed, NOW);
        assert_eq!(notes(&c), notes(&there));
        assert_eq!(c.pending_secret_deletions, ["read", "noted here", "came"]);

        // The limit holds, and what was noted here goes first.
        let many: Vec<_> = (0..MAX_PENDING_SECRET_DELETIONS)
            .map(|i| format!("k{i}"))
            .collect();
        there.read_deletions = many;
        c.take_foreign_notes(&file_of(&there), &followed, NOW);
        let list = &c.pending_secret_deletions;
        assert_eq!(list.len(), MAX_PENDING_SECRET_DELETIONS);
        assert_eq!(list[..3], ["read", "noted here", "came"]);
    }

    /// An older version's entries without an id are for whoever has still to
    /// follow them, but for those that are this installation's now.
    #[test]
    fn deletions_without_an_id_are_those_of_the_file() {
        let mut older = AppConfig::default();
        older.mark_secret_deletion("mine now");
        older.mark_secret_deletion("gone");
        let mut c = as_of(&older, "here");
        c.mark_secret_deletion("mine now");
        let file = "version = 1\npending_secret_deletions = \
                    [\"mine now\", \"done\", \"new\", \"new\", \"\"]";
        c.take_foreign_notes(file, &["done".into()], NOW);
        assert_eq!(c.read_deletions, ["new"]);
        assert_eq!(c.pending_secret_deletions, ["mine now"]);

        // The limit holds: the newest stay.
        let keys = (0..MAX_PENDING_SECRET_DELETIONS + 3).map(|i| format!("k{i}"));
        let keys: Vec<_> = keys.collect();
        let file = format!("version = 1\npending_secret_deletions = {keys:?}");
        c.take_foreign_notes(&file, &[], NOW);
        assert_eq!(c.read_deletions, keys[3..]);
        assert_eq!(c.pending_secret_deletions, ["mine now"]);
    }

    /// Only the notes are taken: a workspace that only the file has does not
    /// come, one that only this config has stays with all it has, and the rest
    /// of a workspace is as it is here.
    #[test]
    fn nothing_but_notes_is_taken_from_the_file() {
        let (mut here, sid) = noted_by_two();
        let mut there = as_of(&here, "there");
        let gone = there.add_server(ServerEntry::new("https://gone", "Gone"));
        there.mark_signed_out(&gone, "U1", NOW);
        // Its entry written anew, without the own marks.
        *there.server_mut(&sid).unwrap() = ServerEntry {
            id: sid.clone(),
            ..ServerEntry::new("https://other", "Other")
        };
        there.mark_signed_out(&sid, "U7", NOW);
        there.servers.reverse();
        there.ui.zoom = 2.0;
        there.recent_emoji = vec![":x:".into()];
        there.device_id = Some("other".into());
        let mut entry = ServerEntry::new("https://b", "B");
        entry.signed_out = here.servers[0].signed_out.clone();
        here.add_server(entry);

        let mut c = here.clone();
        c.take_foreign_notes(&file_of(&there), &[], NOW);
        let users = |i: usize| -> Vec<_> {
            let marks = c.servers[i].signed_out.iter();
            marks
                .map(|m| (m.installation.as_str(), m.user_id.as_str()))
                .collect()
        };
        assert_eq!(users(0), [("here", "U1"), ("there", "U7")]);
        assert_eq!(users(1), [("there", "U1"), ("here", "U1")]);
        let bare = |c: &AppConfig| {
            let mut c = c.clone();
            for s in &mut c.servers {
                s.signed_out.clear();
                s.no_saved_token.clear();
            }
            c.to_delete.clear();
            c.owed_revocations.clear();
            file_of(&c)
        };
        assert_eq!(bare(&c), bare(&here));
    }

    #[test]
    fn owed_revocations_round_trip_and_are_bounded() {
        let mut c = AppConfig {
            installation: Some("here".into()),
            ..Default::default()
        };
        let key = |i: usize| format!("k{i}:1-here-x");
        for i in 0..MAX_OWED_REVOCATIONS {
            assert_eq!(c.owe_revocation(&key(i)), None);
        }
        assert_eq!(c.owe_revocation(&key(3)), None, "no duplicates");
        assert_eq!(c.owe_revocation(&key(99)), Some(key(0)));
        assert_eq!(c.owed_revocations.len(), MAX_OWED_REVOCATIONS);
        let text = toml::to_string(&c).unwrap();
        let back = AppConfig::parse(&text).unwrap();
        assert_eq!(back.owed_revocations, c.owed_revocations);
        let odd = AppConfig::parse("owed_revocations = [1, \"a\", \"\", \"a\"]");
        assert_eq!(odd.unwrap().owed_revocations, ["a"]);
    }

    #[test]
    fn pending_secret_deletions_are_bounded() {
        let mut c = AppConfig::default();
        for i in 0..MAX_PENDING_SECRET_DELETIONS + 3 {
            c.mark_secret_deletion(&format!("k{i}"));
        }
        assert_eq!(
            c.pending_secret_deletions.len(),
            MAX_PENDING_SECRET_DELETIONS
        );
        let newest = format!("k{}", MAX_PENDING_SECRET_DELETIONS + 2);
        assert!(c.is_secret_deletion_pending(&newest));
        assert!(!c.is_secret_deletion_pending("k0"));
    }

    #[test]
    fn recent_emoji_bounded() {
        let mut c = AppConfig::default();
        for i in 0..50 {
            c.push_recent_emoji(&format!(":e{i}:"));
        }
        c.push_recent_emoji(":e10:");
        assert_eq!(c.recent_emoji.len(), MAX_RECENT_EMOJI);
        assert_eq!(c.recent_emoji[0], ":e10:");
        assert_eq!(c.recent_emoji.iter().filter(|e| *e == ":e10:").count(), 1);
    }

    #[test]
    fn indicator_scheme_defaults_to_rocketchat() {
        assert_eq!(IndicatorScheme::default(), IndicatorScheme::Rustket);
        assert_eq!(
            UiPrefs::default().indicator_scheme,
            IndicatorScheme::RocketChat
        );
        assert_eq!(
            AppConfig::default().ui.indicator_scheme,
            IndicatorScheme::RocketChat
        );
        // An existing config without the key.
        let c = AppConfig::parse("version = 1\n[ui]\ndensity = \"condensed\"\n").unwrap();
        assert_eq!(c.ui.density, Density::Condensed);
        assert_eq!(c.ui.indicator_scheme, IndicatorScheme::RocketChat);
        // No `[ui]` table at all.
        let c = AppConfig::parse("version = 1\n").unwrap();
        assert_eq!(c.ui.indicator_scheme, IndicatorScheme::RocketChat);
    }

    #[test]
    fn indicator_scheme_round_trips_and_rejects_unknown_values() {
        for scheme in [IndicatorScheme::Rustket, IndicatorScheme::RocketChat] {
            let mut c = AppConfig::default();
            c.ui.indicator_scheme = scheme;
            let text = toml::to_string(&c).unwrap();
            assert_eq!(AppConfig::parse(&text).unwrap().ui.indicator_scheme, scheme);
        }
        let c = AppConfig::parse("[ui]\nindicator_scheme = \"rustket\"\n").unwrap();
        assert_eq!(c.ui.indicator_scheme, IndicatorScheme::Rustket);
        let c = AppConfig::parse("[ui]\nindicator_scheme = \"rocketchat\"\n").unwrap();
        assert_eq!(c.ui.indicator_scheme, IndicatorScheme::RocketChat);
        let c = AppConfig::parse("[ui]\nindicator_scheme = \"slack\"\ndensity = \"condensed\"\n")
            .unwrap();
        assert_eq!(c.ui.indicator_scheme, IndicatorScheme::RocketChat);
        assert_eq!(c.ui.density, Density::Condensed);
        let c = AppConfig::parse("[ui]\nindicator_scheme = 3\n").unwrap();
        assert_eq!(c.ui.indicator_scheme, IndicatorScheme::RocketChat);
    }

    #[test]
    fn hidden_words_and_terms_roundtrip() {
        let mut c = AppConfig::default();
        assert_eq!(c.accepted_terms, 0);
        assert!(c.ui.hidden_words.phrases.is_empty() && c.ui.hidden_words.whole_word);
        c.accepted_terms = 3;
        c.ui.hidden_words.add("Spoiler").unwrap();
        c.ui.hidden_words.whole_word = false;
        let text = toml::to_string(&c).unwrap();
        let back = AppConfig::parse(&text).unwrap();
        assert_eq!(back.accepted_terms, 3);
        assert_eq!(back.ui.hidden_words, c.ui.hidden_words);
        // Bad values fall back to the defaults without losing the rest.
        let back =
            AppConfig::parse("accepted_terms = -1\n[ui]\nhidden_words = 5\nclock_24h = false\n")
                .unwrap();
        assert_eq!(back.accepted_terms, 0);
        assert!(back.ui.hidden_words.phrases.is_empty());
        assert!(!back.ui.clock_24h);
    }

    #[test]
    fn clock_follows_device_defaults_on_and_is_not_written_when_on() {
        assert!(UiPrefs::default().clock_follows_device);
        let c = AppConfig::parse("[ui]\nclock_24h = false\n").unwrap();
        assert!(c.ui.clock_follows_device);
        let text = toml::to_string(&AppConfig::default()).unwrap();
        assert!(!text.contains("clock_follows_device"), "{text}");
        let mut c = AppConfig::default();
        c.ui.clock_follows_device = false;
        let text = toml::to_string(&c).unwrap();
        assert!(text.contains("clock_follows_device = false"), "{text}");
        let back = AppConfig::parse(&text).unwrap();
        assert!(!back.ui.clock_follows_device);
        // A wrong type keeps the default without losing the rest.
        let back = AppConfig::parse("[ui]\nclock_follows_device = 3\nclock_24h = false\n").unwrap();
        assert!(back.ui.clock_follows_device);
        assert!(!back.ui.clock_24h);
    }

    #[test]
    fn a_saved_default_config_has_no_clock_follows_device_line() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = AppConfig::default();
        c.ui.clock_24h = false;
        c.save(dir.path()).unwrap();
        let text = fs::read_to_string(dir.path().join(CONFIG_FILE)).unwrap();
        assert!(text.contains("clock_24h = false"), "{text}");
        assert!(!text.contains("clock_follows_device"), "{text}");
    }
}
