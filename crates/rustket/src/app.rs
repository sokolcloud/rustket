//! Application state, update and subscriptions (`view` is in `app/view.rs`).

mod after_update;
mod answers;
mod components;
#[cfg(test)]
mod dm_reply_tests;
pub(crate) mod drafts;
#[cfg(test)]
mod encrypted_search_tests;
mod hosted_user;
mod inbox;
pub mod keyring;
mod keys;
mod later;
mod links;
mod lots;
#[cfg(test)]
mod lots_tests;
mod mention_groups;
pub mod owed;
mod policy_state;
mod proxy;
mod quiet;
pub(crate) mod reminders;
#[cfg(test)]
mod remove_tests;
pub(crate) mod revocations;
mod rooms;
mod search;
mod secret_writes;
mod secrets;
mod server_policy;
mod session;
mod star_kept;
mod subscription;
mod sync;
mod uikit;
mod view;
pub mod window;
#[cfg(test)]
pub(crate) use view::layered;

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::i18n::t;
use iced::{Task, Theme};
use rocketchat::models::User;
use rocketchat::rest::LoginResult;
use rocketchat::{Credentials, ServerUrl};
use rustket_core::ServerId;
use rustket_core::config::{AppConfig, IndicatorScheme, Theme as ThemePref, TokenKind, UiPrefs};
use rustket_core::indicators::{RcSignal, rc_workspace_signal};
use rustket_core::policy::{Policy, Snapshot};
use rustket_core::room_list;
use rustket_core::secrets::{FilePolicy, SecretBackend, SecretStore, SwitchableStore};
use rustket_ui::Mode;
use rustket_ui::widget::{BannerKind, Toast};

use crate::component;
use crate::config_writer::ConfigWriter;
use crate::deeplink::PendingLogin;
use crate::images::{self, Images};
use crate::message::{Message, ModalMessage};
use crate::room;
use crate::screens::add_server::{self, AddServer};
use crate::single_instance::ListenerSlot;
use crate::ui_state::UiState;
use crate::url_handler;
use crate::workspace::sidebar;
use crate::workspace::{ServerState, rail};
use secrets::open_secrets;
pub use star_kept::StarJob;
use subscription::{query_handler_task, query_maximized};

/// How long a toast stays.
const TOAST_TTL: Duration = Duration::from_secs(6);
/// How long a toast with an action button stays (it may need a decision).
const TOAST_ACTION_TTL: Duration = Duration::from_secs(20);
/// How long a room deep link waits for its server to load.
pub const ROOM_LINK_TTL: Duration = Duration::from_secs(120);
/// Delay before the confirm button of a token confirmation is enabled.
pub const CONFIRM_ARM_DELAY: Duration = rustket_ui::widget::SETTLE;
/// Longest wait for the server-side logout.
pub const LOGOUT_TIMEOUT: Duration = Duration::from_secs(10);
/// Sidebar rows whose avatars are prefetched (the rest load when shown).
pub const AVATAR_PREFETCH_ROWS: usize = 200;

/// Where secrets come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SecretsMode {
    /// OS keyring, file fallback, memory fallback.
    #[default]
    System,
    /// In-memory only (tests, snapshot).
    Memory,
}

/// Startup options.
#[derive(Clone, Default)]
pub struct Flags {
    /// Config directory; `None` = `AppConfig::default_dir()`.
    pub config_dir: Option<PathBuf>,
    /// Do not read or write any config file (tests).
    pub ephemeral: bool,
    pub cache_dir: Option<PathBuf>,
    pub secrets: SecretsMode,
    /// URLs from argv (deep links).
    pub urls: Vec<String>,
    pub listener: Option<ListenerSlot>,
    /// Open URLs in the external browser (off for tests/snapshots).
    pub open_urls: bool,
    /// Real desktop integration: tray, notifications, sounds, idle → away,
    /// window hiding (off for tests/snapshots).
    pub desktop: bool,
    /// Whether the window was opened with system decorations (`main.rs`);
    /// `None`: as `UiPrefs::system_title_bar` says.
    pub window_decorated: Option<bool>,
    /// The window was made hidden (`window::Opening::hidden`); the app shows it.
    pub window_hidden: bool,
    /// Base directory of the offline cache (`crate::cache`); `None`: off.
    pub offline_cache: Option<PathBuf>,
    /// No other Rustket runs with these directories (`single_instance`).
    pub sole_instance: bool,
    /// Starts with this indicator scheme instead of the config's (ephemeral
    /// runs: tests, snapshots).
    pub indicator_scheme: Option<IndicatorScheme>,
    /// The enterprise policy resolved at start-up (`crate::policy::load`);
    /// the default is the empty policy.
    pub policy: Arc<Policy>,
    /// The snapshots `policy` was resolved from: the refresh compares its
    /// reads with them (`crate::policy::refresh::Debounce`).
    pub policy_sources: Vec<Snapshot>,
    /// Re-reads the policy sources every
    /// [`crate::policy::refresh::POLL_INTERVAL`] (a real desktop run only;
    /// off for tests and snapshots).
    pub policy_refresh: bool,
}

pub enum Screen {
    Loading,
    AddServer(Box<AddServer>),
    /// No server is configured and the policy does not let the user add
    /// one (`AllowUserServers = false`): a plain screen says so.
    NoServers,
    /// The active server: login or workspace.
    Server,
    Settings(Box<crate::screens::settings::Settings>),
    Account(ServerId, Box<crate::screens::account::Account>),
    Directory(ServerId, Box<crate::screens::directory::Directory>),
    Admin(ServerId, Box<crate::screens::admin::Admin>),
}

pub enum Modal {
    /// Login-CSRF protection for Token links: shows the account and server and
    /// signs in only after explicit confirmation (enabled after a short delay).
    ConfirmToken {
        server_id: ServerId,
        credentials: Credentials,
        user: Box<User>,
        armed: bool,
        /// Identifies this showing; a stale `ArmConfirm` never arms it.
        stamp: u64,
    },
    /// Before a click on a message goes to an app that did not write it
    /// (`crate::uikit::controller::ask`); armed like the above.
    ConfirmApp {
        server_id: ServerId,
        epoch: u64,
        question: Box<crate::uikit::controller::ask::Question>,
        armed: bool,
        stamp: u64,
    },
    OfferAddServer {
        url: ServerUrl,
    },
    RegisterHandler {
        current: Option<String>,
        loaded: bool,
        busy: bool,
        error: Option<String>,
        /// Paths writable by a shared group (registration needs confirmation).
        warnings: Vec<String>,
    },
    ConfirmRemove(ServerId),
    /// Turning on `UiPrefs::secrets_memory_only`: the consequences, and the
    /// servers whose generated E2E password is not saved yet.
    SecretsMemoryOnly {
        pending: Vec<ServerId>,
    },
    CreateRoom(ServerId, Box<crate::dialogs::create_room::CreateRoom>),
    QuickSwitcher(ServerId, Box<crate::dialogs::quick_switcher::QuickSwitcher>),
    /// The keyboard shortcuts cheat sheet (Ctrl/Cmd+/).
    Shortcuts,
    /// "Mark all as read" (Shift+Esc) of a server: the rooms fixed when it
    /// opened, and the progress once confirmed.
    ReadAll {
        server_id: ServerId,
        rids: Vec<String>,
        /// Confirmed and running: the dialog cannot be dismissed.
        busy: bool,
        done: usize,
        failed: usize,
        /// Identifies this run in the read queue (`reads::Origin::ReadAll`).
        stamp: u64,
    },
    /// Scheduled messages that were not sent on time (`crate::drafts::missed`).
    Missed(crate::drafts::missed::Missed),
    /// Pause notifications until a custom time (`crate::quiet`).
    PauseCustom(crate::later::when::WhenPicker),
    /// The proxy setting, from "Add a workspace" (`crate::proxy`).
    Proxy(Box<crate::proxy::Form>),
}

impl Modal {
    /// `armed` and `stamp` of a dialog whose yes counts only after it was on
    /// top for [`CONFIRM_ARM_DELAY`].
    fn arming(&mut self) -> Option<(&mut bool, &mut u64)> {
        match self {
            Self::ConfirmToken { armed, stamp, .. } | Self::ConfirmApp { armed, stamp, .. } => {
                Some((armed, stamp))
            }
            _ => None,
        }
    }
}

pub struct App {
    /// `config.ui` is the effective copy: the user's preferences with the
    /// fields the policy forces (docs/policy.md section 7).
    pub config: AppConfig,
    /// The enterprise policy in force ([`Self::set_policy`] replaces it).
    pub policy: Arc<Policy>,
    /// The user's own preferences: what is saved.
    user_prefs: UiPrefs,
    /// `config.ui` as the last reconcile left it.
    effective_prefs: UiPrefs,
    /// The policy refresh: the timer is on, a read is in flight, the
    /// snapshots last accepted.
    policy_refresh: bool,
    policy_reading: bool,
    policy_debounce: crate::policy::refresh::Debounce,
    /// "Details" of the blocking screen is open.
    pub policy_block_details: bool,
    /// The policy blocked at start and has not ended since: its end picks
    /// the server to show again by the start rule (docs/policy.md 9.7).
    policy_blocked_at_start: bool,
    /// Where launch at login is registered: the system's with real desktop
    /// integration, else none (tests set a temporary one).
    pub(crate) autostart: Option<crate::desktop::autostart::Autostart>,
    /// `LaunchAtLogin` is to be applied once the accounts may run: set at
    /// start and when a refresh changes the key (`app::policy_state`).
    launch_at_login_due: bool,
    pub config_dir: Option<PathBuf>,
    pub ui_state: UiState,
    writer: Option<ConfigWriter>,
    /// The rooms seen encrypted, beside the config (`None` without one).
    pub(crate) kept_rooms: Option<crate::e2e::kept::KeptRooms>,
    /// The secret store: `secret_switch` as handed to sessions and E2E.
    pub secrets: Option<Arc<dyn SecretStore>>,
    /// The same instance, for switching its backend at runtime.
    pub secret_switch: Option<Arc<SwitchableStore>>,
    pub secret_backend: Option<SecretBackend>,
    /// The wait for a keyring that could not be read (`app::keyring`).
    pub(crate) keyring: keyring::Wait,
    /// Token writes and purges, one at a time (`app::secret_writes`).
    secret_writes: secret_writes::SecretWrites,
    /// The proxy setting (`crate::proxy`).
    pub proxy: crate::proxy::Proxy,
    /// `SwitchableStore::apply_policy` is running.
    pub secrets_switching: bool,
    /// Whether the user started the running switch (not a policy
    /// follow-up): only a user's failed switch rolls the preference back.
    secrets_switch_by_user: bool,
    /// The store opened on the plain file while moving off it: its warning
    /// waits for the move's outcome and shows if the store stays there.
    secrets_file_warning_deferred: bool,
    /// The file policy the secret store is opened with: `on_secrets_ready`
    /// moves the store when the preference changed meanwhile.
    secrets_opened_with: FilePolicy,
    /// The secret store was to move to the file while the policy could not be
    /// read: it follows the value in force once it can.
    secrets_move_due: bool,
    /// The settings tab shown last this session (not saved).
    pub settings_tab: crate::screens::settings::Tab,
    pub servers: BTreeMap<ServerId, ServerState>,
    pub active: Option<ServerId>,
    pub screen: Screen,
    pub toasts: Vec<Toast<Message>>,
    /// Those that hold a typed text and were not seen yet: their time begins
    /// when the window is shown.
    toasts_unseen: Vec<u64>,
    /// What stood over the room after the last update ([`App::covers`]).
    covers_seen: Vec<String>,
    /// How often something of it went ([`room::ViewCtx::uncovered`]).
    uncovered: u64,
    next_toast: u64,
    pub modals: Vec<Modal>,
    pub images: Images,
    pub system_mode: Option<Mode>,
    /// External colour themes (`crate::themes`).
    pub themes: crate::themes::Themes,
    /// External translations (`crate::locales`).
    pub locales: crate::locales::Locales,
    pub focused: bool,
    pub handler_registered: bool,
    listener: Option<ListenerSlot>,
    /// Links that wait for the accounts to start and run
    /// ([`Self::accounts_live`], `booted`).
    queued_links: Vec<String>,
    /// The tokens read from the secret store while the terms wait for
    /// acceptance (`App::start_workspaces`).
    boot_tokens: Option<BTreeMap<ServerId, Option<String>>>,
    /// Those of them whose saved token could not be read.
    boot_unreadable: Vec<ServerId>,
    /// The saved accounts were started (`App::start_workspaces`).
    booted: bool,
    open_urls: bool,
    pub secrets_mode: SecretsMode,
    stamp: u64,
    /// Token confirmations waiting for the single confirmation slot.
    confirm_queue: VecDeque<(ServerId, Credentials, Box<User>)>,
    /// Logins obtained for a confirmation that is not answered yet
    /// ([`Self::sign_out_unconfirmed`]).
    unconfirmed: Vec<session::Unconfirmed>,
    /// What quitting waits for ([`Self::before_exit`]).
    pub(crate) revocations: revocations::Revocations,
    /// Sign-outs the server has not confirmed (`app::owed`).
    owed: owed::Owed,
    /// Servers removed in this run.
    former: Vec<answers::Former>,
    save_stamp: u64,
    /// Counts the resizes of the window (`app::window`).
    window_stamp: u64,
    pub desktop: crate::desktop::Desktop,
    /// The unread signals over all servers and the scheme, last given to
    /// `desktop` (Rocket.Chat's signal is zero under the Rustket scheme).
    last_unread: (room_list::WorkspaceSignal, RcSignal, IndicatorScheme),
    /// Video calls: ringing, popups, call dialogs (`crate::videoconf`).
    pub calls: crate::videoconf::Calls,
    /// Instance of the create-room / quick-switcher dialog opened last: task
    /// results of a closed dialog never reach the next one.
    dialog_instances: (u64, u64),
    /// Custom title bar pointer and maximize state.
    pub titlebar: crate::workspace::titlebar::TitleBar,
    /// Whether the window has system decorations now (kept in step with
    /// `UiPrefs::system_title_bar` by `sync_decorations`); with
    /// `native_frame`, which always keeps them, whether the layout is the
    /// system title bar's.
    pub decorated: bool,
    /// The window keeps the system frame and its buttons in either layout
    /// ([`crate::workspace::titlebar::NATIVE_FRAME`]: macOS). A field so tests
    /// cover both layouts on every platform.
    pub native_frame: bool,
    /// Offline cache (`crate::cache`).
    pub offline: crate::cache::Caches,
    /// The paced star queue ("Move kept threads to Favorites", Later).
    star_kept: star_kept::StarKept,
    /// Reminder firing and notifications (`app::reminders`).
    reminder_timer: reminders::ReminderTimer,
    /// Mentions in large rooms the server does not notify
    /// (`rustket_core::notify::large_room`).
    large_rooms: rustket_core::notify::large_room::Fallback,
    /// Pauses, status calls and the timer of scheduled messages
    /// (`app::quiet`).
    quiet: quiet::QuietRuntime,
    /// In-app updates (`crate::updater`).
    #[cfg(feature = "self-update")]
    pub updater: crate::updater::Updater,
}

/// The window title for the unread signal over all signed-in accounts:
/// "Rustket (N)" with N mentions, else "Rustket •" while any counted row is
/// unread, else "Rustket".
pub fn window_title(signal: room_list::WorkspaceSignal) -> String {
    if signal.mentions > 0 {
        format!("{} ({})", t!("app.title"), signal.mentions)
    } else if signal.any() {
        format!("{} •", t!("app.title"))
    } else {
        t!("app.title").into_owned()
    }
}

/// The window title under the Rocket.Chat scheme, for the active account's
/// signal: "Rustket (N)" with its unread number, none above 999 and never a
/// bullet (Rocket.Chat's document title).
pub fn window_title_rc(active: RcSignal) -> String {
    if (1..=999).contains(&active.unread) {
        format!("{} ({})", t!("app.title"), active.unread)
    } else {
        t!("app.title").into_owned()
    }
}

/// Whether `t` offers a typed text that is nowhere else.
fn holds_text(t: &Toast<Message>) -> bool {
    matches!(&t.action, Some((_, Message::ToastAction(_, m))) if matches!(**m, Message::CopyEdits(_)))
}

fn close_toast_after(id: u64, ttl: Duration) -> Task<Message> {
    Task::perform(tokio::time::sleep(ttl), move |_| Message::CloseToast(id))
}

impl App {
    pub fn new(flags: Flags) -> (Self, Task<Message>) {
        let config_dir = if flags.ephemeral {
            None
        } else {
            flags
                .config_dir
                .clone()
                .or_else(|| AppConfig::default_dir().ok())
        };
        let read = config_dir.as_deref().and_then(|dir| {
            AppConfig::load_existing(dir).unwrap_or_else(|e| {
                tracing::warn!(error = %e, "config unreadable; using defaults");
                None
            })
        });
        let was_read = read.is_some();
        let mut config = read.unwrap_or_default();
        let mut offline = crate::cache::Caches::new(flags.offline_cache.clone());
        offline.sweep = flags.sole_instance;
        if let Some(s) = flags.indicator_scheme {
            config.ui.indicator_scheme = s;
        }
        // Tests and snapshots start past the terms screen.
        if flags.ephemeral {
            crate::legal::accept_terms(&mut config);
        }
        let policy = flags.policy.clone();
        // Managed servers the config lacks become ordinary entries.
        let added_servers = !crate::policy::servers::reconcile(&policy, &mut config).is_empty();
        let user_prefs = config.ui.clone();
        config.ui = policy.apply(&user_prefs);
        let effective_prefs = config.ui.clone();
        let mut locales =
            crate::locales::Locales::new(config_dir.as_deref().map(crate::locales::locales_dir));
        locales.reload(&config.ui.language);
        let start_minimized = window::starts_minimized(&config, &policy, &flags.urls);
        let mut desktop = if flags.desktop {
            crate::desktop::Desktop::system(&rustket_core::config::UiPrefs {
                start_minimized,
                ..config.ui.clone()
            })
        } else {
            crate::desktop::Desktop::new()
        };
        desktop.kept = window::kept(&config);
        let window_hidden = flags.desktop && flags.window_hidden;
        let first_show = if window_hidden {
            desktop.start_hidden().map(Message::Desktop)
        } else {
            Task::none()
        };
        // A window that starts hidden may never report losing the focus.
        let focused = !(flags.desktop && start_minimized);
        crate::room::emoji_picker::set_recent(&config.recent_emoji);
        let ui_state = config_dir.as_deref().map(UiState::load).unwrap_or_default();
        let writer = config_dir
            .clone()
            .and_then(|dir| ConfigWriter::spawn(dir, was_read));
        let kept_rooms = config_dir.as_deref().map(crate::e2e::kept::KeptRooms::new);
        let mut servers = BTreeMap::new();
        for entry in &config.servers {
            match ServerState::from_entry(entry, &policy) {
                Ok(s) => {
                    servers.insert(entry.id.clone(), s);
                }
                Err(e) => tracing::warn!(url = %entry.url, error = %e, "skipping server"),
            }
        }
        let cache_dir = flags
            .cache_dir
            .clone()
            .map(|d| d.join("images"))
            .or_else(images::default_cache_dir);
        let decorated = flags.window_decorated.unwrap_or(config.ui.system_title_bar);
        let mut themes =
            crate::themes::Themes::new(config_dir.as_deref().map(crate::themes::themes_dir));
        themes.rescan();
        themes.apply(config.ui.theme_name.as_deref());
        crate::themes::apply_indicator_look(config.ui.indicator_scheme);
        let mut app = Self {
            config,
            policy,
            user_prefs,
            effective_prefs,
            policy_refresh: flags.policy_refresh,
            policy_reading: false,
            policy_debounce: crate::policy::refresh::Debounce::new(flags.policy_sources.clone()),
            policy_block_details: false,
            policy_blocked_at_start: flags.policy.is_blocked(),
            autostart: if flags.desktop {
                crate::desktop::autostart::Autostart::system()
            } else {
                None
            },
            launch_at_login_due: true,
            config_dir,
            ui_state,
            writer,
            kept_rooms,
            secrets: None,
            secret_switch: None,
            secret_backend: None,
            keyring: keyring::Wait::new(flags.secrets),
            secret_writes: secret_writes::SecretWrites::default(),
            proxy: crate::proxy::Proxy {
                process: flags.desktop.then(crate::proxy::process),
                ..Default::default()
            },
            secrets_switching: false,
            secrets_switch_by_user: false,
            secrets_file_warning_deferred: false,
            secrets_opened_with: FilePolicy::Allowed,
            secrets_move_due: false,
            settings_tab: Default::default(),
            servers,
            active: None,
            screen: Screen::Loading,
            toasts: Vec::new(),
            toasts_unseen: Vec::new(),
            covers_seen: Vec::new(),
            uncovered: 0,
            next_toast: 0,
            modals: Vec::new(),
            images: Images::new(cache_dir),
            system_mode: None,
            themes,
            locales,
            focused,
            handler_registered: false,
            listener: flags.listener.clone(),
            queued_links: flags.urls.clone(),
            boot_tokens: None,
            boot_unreadable: Vec::new(),
            booted: false,
            open_urls: flags.open_urls,
            secrets_mode: flags.secrets,
            stamp: 0,
            confirm_queue: VecDeque::new(),
            unconfirmed: Vec::new(),
            revocations: Default::default(),
            owed: Default::default(),
            former: Vec::new(),
            save_stamp: 0,
            window_stamp: 0,
            desktop,
            last_unread: Default::default(),
            calls: crate::videoconf::Calls::default(),
            dialog_instances: (0, 0),
            titlebar: Default::default(),
            decorated,
            native_frame: crate::workspace::titlebar::NATIVE_FRAME,
            offline,
            star_kept: Default::default(),
            reminder_timer: Default::default(),
            large_rooms: Default::default(),
            quiet: Default::default(),
            #[cfg(feature = "self-update")]
            updater: crate::updater::Updater::new(flags.desktop),
        };
        // The password follows once the secret store is open; nothing connects before.
        app.apply_proxy();
        app.active = app.initial_active(app.config.active_server.clone());
        if added_servers {
            let _ = app.save_config_unasked();
        }
        let wanted = app.startup_token_reads();
        let mode = flags.secrets;
        let proxy = app.wants_proxy_password();
        let policy = app.secrets_file_policy();
        app.secrets_opened_with = policy;
        let open = Task::perform(
            async move {
                tokio::task::spawn_blocking(move || open_secrets(mode, policy, wanted, proxy)).await
            },
            |r| match r {
                Ok(s) => Message::SecretsReady(s),
                Err(e) => {
                    tracing::error!(error = %e, "secret store task failed");
                    Message::SecretsReady(secrets::not_opened())
                }
            },
        );
        let theme = iced::system::theme().map(Message::SystemTheme);
        let handler = query_handler_task();
        // Media opened with the system player in earlier runs.
        let media = crate::room::timeline::transfer::purge_media_task(
            app.images.disk_dir(),
            true,
            Message::Noop,
        );
        // The window manager may map the window maximized.
        let maximized = if app.custom_chrome() {
            query_maximized()
        } else {
            Task::none()
        };
        let window = if window_hidden {
            first_show
        } else {
            app.open_as_saved()
        };
        // Image disk cache cap (Settings → Storage).
        images::set_disk_cap_mb(app.config.ui.image_cache_mb);
        let trim = images::trim_task(app.images.disk_dir(), Message::Noop);
        (
            app,
            Task::batch([open, theme, handler, media, maximized, window, trim]),
        )
    }

    // --- helpers ---------------------------------------------------------------

    pub fn mode(&self) -> Mode {
        match self.config.ui.theme {
            ThemePref::Light => Mode::Light,
            ThemePref::Dark => Mode::Dark,
            ThemePref::System => self.system_mode.unwrap_or(Mode::Light),
        }
    }

    pub fn theme(&self) -> Theme {
        rustket_ui::theme(self.mode())
    }

    /// UI zoom (`UiPrefs::zoom`).
    pub fn scale_factor(&self) -> f32 {
        self.config.ui.zoom
    }

    /// The terms of use are accepted. Until then Rustket does not talk to
    /// any workspace (the accounts start on acceptance) and shows nothing
    /// of them outside the terms screen: no notifications, no unread
    /// counts in the title, tray or Dock, no links acted on.
    pub(crate) fn terms_accepted(&self) -> bool {
        !crate::legal::terms_pending(&self.config)
    }

    /// The accounts may run and show: the terms are accepted and the policy
    /// is not in a blocking state (docs/policy.md section 9.7). While it is,
    /// every server is suspended (`crate::policy::servers::standing`) and
    /// the blocking screen covers the window: nothing of the accounts is
    /// shown or acted on, as before the terms are accepted.
    pub(crate) fn accounts_live(&self) -> bool {
        self.terms_accepted() && !self.policy.is_blocked()
    }

    pub fn title(&self) -> String {
        if !self.accounts_live() {
            return t!("app.title").into_owned();
        }
        match self.config.ui.indicator_scheme {
            IndicatorScheme::Rustket => window_title(self.unread_signal()),
            IndicatorScheme::RocketChat => window_title_rc(
                self.active
                    .as_ref()
                    .and_then(|id| self.servers.get(id))
                    .map(|s| rc_workspace_signal(&s.workspace))
                    .unwrap_or_default(),
            ),
        }
    }

    /// Rocket.Chat's unread signal summed over all servers.
    pub(crate) fn rc_signal(&self) -> RcSignal {
        self.servers
            .values()
            .map(|s| rc_workspace_signal(&s.workspace))
            .sum()
    }

    /// The unread signal summed over all servers (signed-out ones have an
    /// empty workspace).
    pub(crate) fn unread_signal(&self) -> room_list::WorkspaceSignal {
        self.servers
            .values()
            .map(|s| room_list::workspace_signal(&s.workspace))
            .sum()
    }

    fn next_stamp(&mut self) -> u64 {
        self.stamp += 1;
        self.stamp
    }

    pub fn toast(
        &mut self,
        kind: BannerKind,
        title: impl Into<String>,
        body: impl Into<String>,
    ) -> Task<Message> {
        self.next_toast += 1;
        let id = self.next_toast;
        self.push_toast(Toast::new(id, kind, title, body))
    }

    /// [`Self::toast`] with an action button (`label`, then `action` runs
    /// and the toast closes).
    pub fn toast_with_action(
        &mut self,
        kind: BannerKind,
        title: impl Into<String>,
        body: impl Into<String>,
        label: impl Into<String>,
        action: Message,
    ) -> Task<Message> {
        self.next_toast += 1;
        let id = self.next_toast;
        let toast = Toast::new(id, kind, title, body);
        // The blocking screen refuses navigation: no button that does nothing.
        let toast = if self.policy.is_blocked() && policy_state::leads_behind_the_block(&action) {
            toast
        } else {
            toast.with_action(label, Message::ToastAction(id, Box::new(action)))
        };
        self.push_toast(toast)
    }

    fn push_toast(&mut self, toast: Toast<Message>) -> Task<Message> {
        let id = toast.id;
        let ttl = if toast.action.is_some() {
            TOAST_ACTION_TTL
        } else {
            TOAST_TTL
        };
        let waits = self.desktop.hidden && holds_text(&toast);
        self.toasts.push(toast);
        while self.toasts.len() > 4 {
            let seen = |t: &Toast<Message>| !self.toasts_unseen.contains(&t.id);
            let oldest = self.toasts[..4].iter().position(seen);
            self.toasts.remove(oldest.unwrap_or(0));
        }
        if waits {
            self.toasts_unseen.push(id);
            return Task::none();
        }
        close_toast_after(id, ttl)
    }

    /// The time of toast `id` is over, or the person closed it. One that holds
    /// a typed text stays while the window is hidden.
    fn close_toast(&mut self, id: u64) {
        let held = self.toasts.iter().any(|t| t.id == id && holds_text(t));
        if !(held && self.desktop.hidden) {
            self.toasts.retain(|t| t.id != id);
        } else if !self.toasts_unseen.contains(&id) {
            self.toasts_unseen.push(id);
        }
    }

    /// The window is shown: the time of the toasts that waited for it begins.
    /// Runs after every update.
    fn toasts_seen(&mut self) -> Task<Message> {
        if self.desktop.hidden {
            return Task::none();
        }
        let seen = std::mem::take(&mut self.toasts_unseen).into_iter();
        Task::batch(seen.map(|id| close_toast_after(id, TOAST_ACTION_TTL)))
    }

    fn on_terms(&mut self, m: crate::screens::terms::Message) -> Task<Message> {
        use crate::screens::terms::Message as T;
        match m {
            T::Accept => {
                if self.terms_accepted() {
                    return Task::none();
                }
                crate::legal::accept_terms(&mut self.config);
                let save = self.save_config();
                let start = self.start_workspaces();
                let focus = if matches!(self.screen, Screen::AddServer(_)) {
                    iced::widget::operation::focus(add_server::URL_INPUT_ID)
                } else {
                    Task::none()
                };
                Task::batch([save, start, focus])
            }
            T::OpenTerms => self.open_url(crate::legal::TERMS_URL.to_owned()),
            T::OpenPrivacy => self.open_url(crate::legal::PRIVACY_URL.to_owned()),
            T::Quit => self.go(crate::message::Go::Quit),
        }
    }

    /// Queues the current config + UI state for the single writer thread.
    pub(crate) fn save_config(&self) -> Task<Message> {
        if let Some(w) = &self.writer {
            w.save(self.config_to_save(), self.ui_state.clone());
        }
        Task::none()
    }

    /// [`Self::save_config`] for what runs without a person (a timer, the
    /// start, the window, an answer of the server): it never replaces a file
    /// that was not read (`crate::config_writer`).
    pub(crate) fn save_config_unasked(&self) -> Task<Message> {
        if let Some(w) = &self.writer {
            w.save_unasked(self.config_to_save(), self.ui_state.clone());
        }
        Task::none()
    }

    /// The config as saved: its preferences are the user's view, never a
    /// value the policy forces. Computed from `config.ui` because a save can
    /// be queued in the middle of an update, before the reconcile.
    fn config_to_save(&self) -> AppConfig {
        let mut config = self.config.clone();
        config.ui = self.user_view();
        config
    }

    /// The user's own preferences as they are now (`config.ui` without the
    /// forced values).
    pub fn user_view(&self) -> UiPrefs {
        self.policy.unapply(&self.config.ui, &self.user_prefs)
    }

    /// Section 7's reconcile after an update: a write to a free field of
    /// `config.ui` is adopted into the user's copy, a write to a forced
    /// field is undone. Nothing to do while the policy forces no field: the
    /// stale copies are then ignored by `user_view` and by `set_policy`
    /// (the old policy's `unapply`).
    fn reconcile_prefs(&mut self) {
        let locks_any = rustket_core::policy::LockedPref::ALL
            .into_iter()
            .any(|f| self.policy.locks(f));
        if !locks_any || self.config.ui == self.effective_prefs {
            return;
        }
        self.user_prefs = self.policy.unapply(&self.config.ui, &self.user_prefs);
        let effective = self.policy.apply(&self.user_prefs);
        if effective != self.config.ui {
            self.config.ui.clone_from(&effective);
        }
        self.effective_prefs = effective;
    }

    /// Replaces the policy (the refresh): the user's own values survive,
    /// fields the new policy forces take its values, with the side effects
    /// their handlers have (docs/policy.md section 7): an open memory-only
    /// confirmation closes, the secret store follows the effective
    /// `secrets_memory_only` (once it is open, or after a switch still
    /// running), an offered pre-release is withdrawn, and the updater
    /// follows its effective mode (`updater::app::mode_changed`).
    pub fn set_policy(&mut self, new: Arc<Policy>) -> Task<Message> {
        let was_memory_only = self.config.ui.secrets_memory_only;
        let was_blocked = self.policy.is_blocked();
        let launch_changed = self.policy.launch_at_login() != new.launch_at_login();
        #[cfg(feature = "self-update")]
        let had_prereleases = self.config.ui.update_prereleases;
        #[cfg(feature = "self-update")]
        let old_update_mode = crate::updater::app::mode(self);
        let (user, effective) =
            Policy::reconcile(&self.policy, &new, &self.config.ui, &self.user_prefs);
        self.policy = new;
        self.user_prefs = user;
        self.config.ui.clone_from(&effective);
        self.effective_prefs = effective;
        let locked = self
            .policy
            .locks(rustket_core::policy::LockedPref::SecretsMemoryOnly);
        if locked {
            self.modals
                .retain(|m| !matches!(m, Modal::SecretsMemoryOnly { .. }));
        }
        let mut tasks = Vec::new();
        #[cfg(feature = "self-update")]
        if had_prereleases && !self.config.ui.update_prereleases {
            tasks.push(crate::updater::app::update(
                self,
                crate::updater::app::Msg::PrereleasesOff,
            ));
        }
        #[cfg(feature = "self-update")]
        tasks.push(crate::updater::app::mode_changed(self, old_update_mode));
        let memory_only = self.config.ui.secrets_memory_only;
        // A switch already running follows the effective value when it ends;
        // a store not open yet when it opens. A move to the file held back
        // under the block is made up for after it.
        if (memory_only != was_memory_only || self.secrets_move_due) && !self.secrets_switching {
            tasks.push(self.apply_secrets_file_policy(memory_only, false));
        }
        if self.policy.is_blocked() && !was_blocked {
            tasks.push(self.enter_blocked());
        }
        tasks.push(self.apply_server_policy());
        // A sign-out may have waited for a server that is allowed again.
        self.owed.at_once();
        if was_blocked && !self.policy.is_blocked() {
            self.policy_block_ended();
        }
        tasks.push(self.apply_sign_in_policy());
        // Out of the block: the links that waited (the servers started above).
        tasks.push(self.handle_queued_links());
        if launch_changed {
            self.launch_at_login_due = true;
        }
        tasks.push(self.apply_launch_at_login());
        Task::batch(tasks)
    }

    /// The refresh timer: reads the sources on a blocking thread, never two
    /// reads at once.
    fn on_policy_poll(&mut self) -> Task<Message> {
        if self.policy_reading {
            return Task::none();
        }
        self.policy_reading = true;
        Task::perform(
            async { tokio::task::spawn_blocking(crate::policy::read_sources).await },
            |r| Message::PolicyRead(r.ok()),
        )
    }

    /// A refresh read: debounced, resolved, and put in force when the
    /// policy differs in anything (values, report, blocking states).
    fn on_policy_read(&mut self, snapshots: Option<Vec<Snapshot>>) -> Task<Message> {
        self.policy_reading = false;
        let Some(snapshots) = snapshots else {
            tracing::warn!("policy: the refresh read failed");
            return Task::none();
        };
        let used = self.policy_debounce.accept(snapshots);
        let new = rustket_core::policy::resolve(used, &crate::policy::context());
        if new == *self.policy {
            return Task::none();
        }
        crate::policy::log_replaced(&self.policy, &new);
        self.set_policy(Arc::new(new))
    }

    /// Blocks until queued config writes are on disk (tests, shutdown).
    pub fn flush_config(&self) {
        if let Some(w) = &self.writer {
            w.flush();
        }
        if let Some(k) = &self.kept_rooms {
            k.finish();
        }
    }

    /// Opens `<config dir>/themes` in the file manager, creating it first.
    pub(crate) fn open_themes_folder(&mut self) -> Task<Message> {
        let Some(dir) = self.themes.dir.clone() else {
            return Task::none();
        };
        if let Err(e) = std::fs::create_dir_all(&dir) {
            return self.toast(
                BannerKind::Error,
                t!("settings.themes_folder_failed"),
                e.to_string(),
            );
        }
        if !self.open_urls {
            return Task::none();
        }
        let path = dir.display().to_string();
        Task::perform(crate::room::timeline::transfer::open_path(dir), move |r| {
            if r.is_err() {
                tracing::warn!("cannot open the themes folder");
                Message::ThemesFolderNotOpened(path.clone())
            } else {
                Message::Noop
            }
        })
    }

    /// Settings → "Show log folder": creates the folder (user-only on Unix)
    /// and opens it.
    pub(crate) fn open_log_folder(&mut self, dir: std::path::PathBuf) -> Task<Message> {
        if let Err(e) = crate::logging::create_dir(&dir) {
            return self.toast(
                BannerKind::Error,
                t!("settings.log_folder_failed"),
                e.to_string(),
            );
        }
        if !self.open_urls {
            return Task::none();
        }
        let path = dir.display().to_string();
        Task::perform(crate::room::timeline::transfer::open_path(dir), move |r| {
            if r.is_err() {
                tracing::warn!("cannot open the log folder");
                Message::LogFolderNotOpened(path.clone())
            } else {
                Message::Noop
            }
        })
    }

    pub(crate) fn open_locales_folder(&mut self) -> Task<Message> {
        let Some(dir) = self.locales.dir.clone() else {
            return Task::none();
        };
        if let Err(e) = std::fs::create_dir_all(&dir) {
            return self.toast(
                BannerKind::Error,
                t!("settings.locales_folder_failed"),
                e.to_string(),
            );
        }
        if !self.open_urls {
            return Task::none();
        }
        let path = dir.display().to_string();
        Task::perform(crate::room::timeline::transfer::open_path(dir), move |r| {
            if r.is_err() {
                tracing::warn!("cannot open the locales folder");
                Message::LocalesFolderNotOpened(path.clone())
            } else {
                Message::Noop
            }
        })
    }

    /// Settings → Import…: picks `.toml` files and copies them into the
    /// themes or locales folder.
    pub(crate) fn import_files(&mut self, kind: crate::import::Kind) -> Task<Message> {
        use crate::import::Kind;
        let dir = match kind {
            Kind::Themes => self.themes.dir.clone(),
            Kind::Locales => self.locales.dir.clone(),
        };
        let Some(dir) = dir else {
            return Task::none();
        };
        Task::perform(
            async move {
                let Some(files) = crate::import::pick().await else {
                    return Ok(Vec::new());
                };
                tokio::task::spawn_blocking(move || crate::import::import(&dir, kind, &files))
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()))
            },
            move |r| Message::Imported(kind, r),
        )
    }

    fn on_imported(
        &mut self,
        kind: crate::import::Kind,
        r: Result<Vec<String>, String>,
    ) -> Task<Message> {
        match r {
            Ok(names) if names.is_empty() => Task::none(),
            Ok(names) => {
                match kind {
                    crate::import::Kind::Themes => {
                        self.themes.rescan();
                        self.themes.apply(self.config.ui.theme_name.as_deref());
                    }
                    crate::import::Kind::Locales => {
                        self.locales.reload(&self.config.ui.language);
                    }
                }
                self.toast(
                    BannerKind::Success,
                    t!("settings.import_done"),
                    names.join(", "),
                )
            }
            Err(e) => self.toast(BannerKind::Error, t!("settings.import_failed"), e),
        }
    }

    fn server_urls(&self) -> Vec<ServerUrl> {
        self.servers.values().map(|s| s.url.clone()).collect()
    }

    fn pending_logins(&self) -> Vec<PendingLogin> {
        self.servers
            .values()
            .filter_map(|s| s.login.as_ref()?.pending_login().cloned())
            .collect()
    }

    fn room_task(
        sid: &ServerId,
        epoch: u64,
        rid: &str,
        task: Task<room::Message>,
    ) -> Task<Message> {
        let (sid, rid) = (sid.clone(), rid.to_owned());
        task.map(move |m| Message::Room(sid.clone(), epoch, rid.clone(), m))
    }

    // --- update ----------------------------------------------------------------

    pub fn update(&mut self, message: Message) -> Task<Message> {
        let flushes = matches!(message, Message::FlushImages);
        // Dropped at the end: the session's next lot is formed after the pass.
        let _token = match &message {
            Message::Server(_, _, lot) => lot.token.clone(),
            _ => None,
        };
        let task = match self.admit(message) {
            Ok(m) => self.update_inner(m),
            Err(dropped) => dropped,
        };
        let pass = self.pass();
        // The frame to come may show less: looked at once after it.
        if !flushes && self.images.is_crowded() {
            images::VIEW_MISSES.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        Task::batch([task, pass])
    }

    /// What follows from the changes of a message: once after it, and within
    /// a lot of a session's events where one of them asks for it
    /// (`app/lots.rs`).
    fn pass(&mut self) -> Task<Message> {
        self.reconcile_prefs();
        let after = self.after_update();
        let confirm = self.show_next_confirmation();
        let unused = self.sign_out_unconfirmed();
        let unread = self.unread_hook();
        let unread = Task::batch([
            unread,
            self.omni_after_update(),
            self.login_shown(),
            self.toasts_seen(),
            self.keyring_after_update(),
            self.owed_after_update(),
            self.renew_deletions(),
        ]);
        self.drop_orphaned_read_all();
        Task::batch([after, confirm, unused, unread])
    }

    fn update_inner(&mut self, message: Message) -> Task<Message> {
        // The app's own keys and drops act on what the terms screen and the
        // blocking screen cover.
        if !self.accounts_live()
            && matches!(
                message,
                Message::Shortcut(_)
                    | Message::CatchUpKey(_)
                    | Message::LaterKey(_)
                    | Message::FileDropped(_)
            )
        {
            return Task::none();
        }
        match message {
            Message::Noop => Task::none(),
            // Taken apart by `admit`.
            m @ Message::Answer(..) => self.update(m),
            Message::Terms(m) => self.on_terms(m),
            Message::FileDropped(path) => self.route_file_drop(path),
            Message::Go(go) => self.go(go),
            Message::Dialog(instance, m) => self.on_dialog_result(instance, *m),
            Message::E2e(sid, epoch, m) => self.on_e2e(sid, epoch, m),
            Message::Cache(m) => crate::cache::update(self, m),
            #[cfg(feature = "self-update")]
            Message::Updater(m) => crate::updater::app::update(self, m),
            Message::SecretsReady(s) => self.on_secrets_ready(s),
            Message::SystemTheme(mode) => {
                self.system_mode = match mode {
                    iced::theme::Mode::Dark => Some(Mode::Dark),
                    iced::theme::Mode::Light => Some(Mode::Light),
                    iced::theme::Mode::None => None,
                };
                Task::none()
            }
            Message::WindowFocused(f) => {
                let desktop = self
                    .desktop
                    .on_focus_changed(f, &self.config.ui)
                    .map(Message::Desktop);
                // The room read mark follows in `sync_room_visibility`.
                if !f {
                    self.focused = false;
                    crate::cache::store_drafts(self);
                } else if self.desktop.focused {
                    self.on_focus_gained();
                    return Task::batch([desktop, self.look_at_keyring_on_focus()]);
                }
                desktop
            }
            Message::Tick => {
                let now = Instant::now();
                for s in self.servers.values_mut() {
                    s.workspace.expire_typing(now);
                }
                Task::none()
            }
            Message::CloseToast(id) => {
                self.close_toast(id);
                Task::none()
            }
            Message::CopyEdits(texts) => iced::clipboard::write(texts.0),
            Message::ToastAction(id, action) => {
                self.toasts.retain(|t| t.id != id);
                self.update(*action)
            }
            Message::SecretsPolicyApplied(on, backend, error) => {
                self.on_secrets_policy_applied(on, backend, error)
            }
            Message::PolicyPoll => self.on_policy_poll(),
            Message::PolicyRead(snapshots) => self.on_policy_read(snapshots),
            Message::SecretsPurged(cleared, error, missed) => {
                self.keyring.missed_deletions(missed);
                self.on_secrets_purged(&cleared, error)
            }
            Message::SecretsPendingFound(found) => {
                if let Some(Modal::SecretsMemoryOnly { pending }) = self.modals.last_mut() {
                    for sid in found {
                        if !pending.contains(&sid) {
                            pending.push(sid);
                        }
                    }
                }
                Task::none()
            }
            Message::ThemesFolderNotOpened(path) => self.toast(
                BannerKind::Error,
                t!("settings.themes_folder_open_failed"),
                path,
            ),
            Message::LocalesFolderNotOpened(path) => self.toast(
                BannerKind::Error,
                t!("settings.locales_folder_open_failed"),
                path,
            ),
            Message::LogFolderNotOpened(path) => {
                self.toast(BannerKind::Error, t!("settings.log_folder_failed"), path)
            }
            Message::RevealFile(path) => self.reveal_file(path),
            Message::OpenNotificationSettings => self.open_notification_settings(),
            Message::FileNotOpened(path) => {
                self.toast(BannerKind::Error, t!("room_timeline.open_failed"), path)
            }
            Message::Imported(kind, r) => self.on_imported(kind, r),
            Message::ShowAddServer if !self.may_add_servers() || self.policy.is_blocked() => {
                Task::none()
            }
            Message::ShowAddServer if !self.may_leave(Message::ShowAddServer) => Task::none(),
            Message::ShowAddServer => {
                self.screen = Screen::AddServer(Box::new(AddServer::new(!self.servers.is_empty())));
                iced::widget::operation::focus(add_server::URL_INPUT_ID)
            }
            Message::AddServer(m) => self.on_add_server(m),
            Message::PolicyNotice(m) => self.on_policy_notice(m),
            Message::PolicyBlock(m) => self.on_policy_block(m),
            Message::LaunchAtLoginApplied(on, r) => self.on_launch_at_login(on, r),
            Message::AutostartShared(paths) => self.on_autostart_shared(&paths),
            Message::ServerTokenRead(sid, uid, creds) => self.on_server_token(sid, uid, creds),
            Message::Keyring(m) => self.on_keyring(m),
            Message::Owed(m) => self.on_owed(m),
            Message::Login(sid, m) => self.on_login(sid, m),
            Message::Rail(m) if !self.may_leave(Message::Rail(m.clone())) => Task::none(),
            Message::Rail(m) => match m {
                rail::Message::Select(sid) => self.activate(sid),
                rail::Message::Add => Task::done(Message::ShowAddServer),
                rail::Message::Settings => self.navigate(component::Nav::Settings),
            },
            Message::Sidebar(sid, m) => self.on_sidebar(sid, m),
            Message::Settings(m) => {
                let forced = self.recheck_launch_at_login(&m);
                let shared = match &m {
                    crate::screens::settings::Message::AutostartSet(true, Ok(_)) => {
                        Self::autostart_warnings()
                    }
                    _ => Task::none(),
                };
                let task = self.on_settings(m);
                Task::batch([task, self.sync_decorations(), forced, shared])
            }
            Message::TitleBar(m) => self.on_title_bar(m),
            Message::Account(sid, m) => self.on_account(sid, m),
            Message::Directory(sid, m) => self.on_directory(sid, m),
            Message::Admin(sid, m) => self.on_admin(sid, m),
            Message::CreateRoom(sid, m) => self.on_create_room(sid, m),
            Message::QuickSwitcher(sid, m) => self.on_quick_switcher(sid, m),
            Message::StatusMenu(sid, m) => self.on_status_menu(sid, m),
            Message::UiKit(sid, epoch, m) => self.on_uikit_in(sid, epoch, m),
            Message::Desktop(m) => self.on_desktop(m),
            Message::Calls(m) => self.on_calls(m),
            Message::Shortcut(s) => self.on_shortcut(s),
            Message::Reads(sid, epoch, m) => self.on_reads(sid, epoch, m),
            Message::Inbox(sid, epoch, m) => self.on_inbox(sid, epoch, m),
            Message::CatchUpKey(k) => self.on_catch_up_key(k),
            Message::Later(sid, epoch, m) => self.on_later(sid, epoch, m),
            Message::LaterKey(k) => self.on_later_key(k),
            Message::Search(sid, epoch, m) => self.on_search(sid, epoch, m),
            Message::LaterCopy(sid, epoch, r) => self.on_later_copy(sid, epoch, r),
            Message::LaterSync(sid, epoch, m) => self.on_later_sync(sid, epoch, m),
            Message::ReminderSync(sid, epoch, m) => self.on_reminder_sync(sid, epoch, m),
            Message::RemindersDue(at) => self.on_reminders_due(at),
            Message::LargeRoomDue => self.on_large_room_due(),
            Message::NotificationRecheck(sid, n) => self.show_notification(&sid, n, false),
            Message::Drafts(sid, epoch, m) => self.on_drafts(sid, epoch, m),
            Message::Missed(m) => self.on_missed(m),
            Message::Quiet(m) => self.on_quiet(m),
            Message::ReminderNotify(m) => self.on_reminder_notify(m),
            Message::ReminderAction(a) => self.on_reminder_action(a),
            Message::ReminderFetched(sid, epoch, mid, at, r) => {
                self.on_reminder_fetched(sid, epoch, mid, at, r)
            }
            Message::MessageStarred {
                sid,
                epoch,
                m,
                on,
                job,
                result,
            } => self.on_message_starred(sid, epoch, *m, on, job, result),
            Message::FocusNext(forward) => rustket_ui::widget::focus_cycle(forward),
            Message::FocusRegion(forward) => self.focus_region(forward),
            Message::Escape => self.on_escape(),
            Message::SidebarResized(w) => {
                self.ui_state.sidebar_width = w;
                self.save_stamp += 1;
                let stamp = self.save_stamp;
                Task::perform(tokio::time::sleep(Duration::from_millis(500)), move |_| {
                    Message::SaveDebounced(stamp)
                })
            }
            Message::Room(sid, epoch, rid, m) => self.on_room(sid, epoch, rid, m),
            Message::Server(sid, generation, lot) => self.on_server_lot(sid, generation, lot),
            Message::Omni(sid, epoch, m) => self.on_omni(sid, epoch, m),
            Message::Threads(sid, epoch, m) => self.on_threads(sid, epoch, m),
            Message::Flags(sid, epoch, m) => self.on_flags(sid, epoch, m),
            Message::ServicePushed(sid, epoch, o) => self.on_service_pushed(sid, epoch, o),
            Message::ServiceRecovery(sid, epoch, m) => self.on_service_recovery(sid, epoch, m),
            Message::MentionGroups(sid, epoch, m) => self.on_mention_groups(sid, epoch, m),
            Message::MentionGroupChecked(sid, check, report) => {
                self.mention_group_checked(sid, *check, report)
            }
            Message::SetFlag(sid, edit) => self.set_flag(&sid, edit),
            Message::InitialLoaded(sid, epoch, link, r) => {
                self.on_initial_loaded(sid, epoch, link, r)
            }
            Message::Resynced(sid, epoch, link, delta, rooms) => {
                self.on_resynced(sid, epoch, link, delta, rooms)
            }
            Message::RetrySync(sid, epoch) => {
                if self.servers.get(&sid).is_some_and(|s| s.is_session(epoch)) {
                    return self.resync(&sid);
                }
                Task::none()
            }
            Message::RetryOwed(sid, epoch, seq) => self.on_retry_owed(sid, epoch, seq),
            Message::OwedLoaded(sid, epoch, seq, data) => {
                self.on_owed_loaded(sid, epoch, seq, data)
            }
            Message::RoomLinkResolved(sid, mid, fallback, r) => {
                self.room_link_resolved(&sid, mid, fallback, *r)
            }
            Message::RoomLinkExpired(sid, stamp) => {
                let expired = self
                    .servers
                    .get_mut(&sid)
                    .filter(|s| s.pending_room.as_ref().is_some_and(|p| p.2 == stamp))
                    .map(|s| s.pending_room.take());
                if expired.is_some() {
                    return self.toast(
                        BannerKind::Warning,
                        t!("deeplink.room_link_timeout"),
                        String::new(),
                    );
                }
                Task::none()
            }
            Message::ArmConfirm(stamp) => {
                if let Some((armed, s)) = self.modals.last_mut().and_then(Modal::arming)
                    && *s == stamp
                {
                    *armed = true;
                }
                Task::none()
            }
            Message::WindowResized => self.on_window_resized(),
            Message::WindowSettled(stamp) => self.on_window_settled(stamp),
            Message::WindowSeen(size, maximized) => self.on_window_seen(size, maximized),
            Message::SaveDebounced(stamp) => {
                if stamp == self.save_stamp {
                    return self.save_config();
                }
                Task::none()
            }
            Message::CloseRequested(id) => {
                if let Some(hide) = self.desktop.on_close_requested(&self.config.ui) {
                    return hide.map(Message::Desktop);
                }
                if !self.may_leave(Message::CloseRequested(id)) {
                    return Task::none();
                }
                self.before_exit();
                iced::window::close(id)
            }
            Message::FlushImages => Task::none(),
            Message::PurgeStaleMedia => Task::batch([
                crate::room::timeline::transfer::purge_media_task(
                    self.images.disk_dir(),
                    true,
                    Message::Noop,
                ),
                Task::perform(crate::e2e::files::purge_private_media(true), |()| {
                    Message::Noop
                }),
                images::trim_task(self.images.disk_dir(), Message::Noop),
            ]),
            Message::ImageLoaded(sid, generation, url, r) => {
                // Results of a purged cache (logout, removal) are dropped and
                // never written back.
                let current = self.servers.contains_key(&sid)
                    && self.images.finish(&sid, generation, url, r.fetched);
                match r.write {
                    Some((path, bytes)) if current => Task::perform(
                        async move {
                            tokio::task::spawn_blocking(move || {
                                images::write_cache_entry(&path, &bytes).map(|()| path)
                            })
                            .await
                        },
                        move |r| match r {
                            Ok(Ok(path)) => Message::ImageStored(sid.clone(), generation, path),
                            Ok(Err(e)) => {
                                tracing::debug!(error = %e, "image cache write failed");
                                Message::Noop
                            }
                            Err(_) => Message::Noop,
                        },
                    ),
                    _ => Task::none(),
                }
            }
            // Written while the cache was purged: it goes after it.
            Message::ImageStored(sid, generation, path) => {
                if self.servers.contains_key(&sid) && self.images.generation(&sid) == generation {
                    return Task::none();
                }
                Task::perform(
                    async move {
                        let _ =
                            tokio::task::spawn_blocking(move || std::fs::remove_file(path)).await;
                    },
                    |()| Message::Noop,
                )
            }
            Message::DeepLinks(urls) => {
                // Another launch (with or without links): raise the window.
                let raise = self.desktop.show_window().map(Message::Desktop);
                if urls.is_empty() {
                    return raise;
                }
                if !self.booted || !self.accounts_live() {
                    self.queued_links.extend(urls);
                    return raise;
                }
                let mut tasks: Vec<_> = urls.into_iter().map(|u| self.handle_link(&u)).collect();
                tasks.push(raise);
                Task::batch(tasks)
            }
            Message::TokenUser(sid, creds, r) => self.on_token_user(sid, creds, r),
            Message::SamlLinkLogin(sid, token, r) => self.on_saml_link_login(sid, token, r),
            Message::TokenStored(sid, r) => self.on_token_stored(&sid, r),
            Message::ProxyPasswordStored(r) => self.on_proxy_password_stored(r),
            Message::Proxy(m) => self.on_proxy(m),
            Message::RetryConnection(sid) => {
                self.retry_connection(&sid);
                Task::none()
            }
            Message::LoggedOut(sid, r) => {
                if let Err(e) = r {
                    tracing::warn!(server = %sid, error = %e, "logout call failed");
                    return self.toast(BannerKind::Warning, t!("app.revoke_failed"), e);
                }
                Task::none()
            }
            Message::HandlerQueried(current, registered, check) => {
                self.handler_registered = registered;
                for s in self.servers.values_mut() {
                    if let Some(l) = s.login.as_mut() {
                        l.handler_registered = registered;
                    }
                }
                for m in &mut self.modals {
                    if let Modal::RegisterHandler {
                        current: c,
                        loaded,
                        warnings,
                        error,
                        ..
                    } = m
                    {
                        *c = current.clone();
                        *loaded = true;
                        match &check {
                            Ok(w) => *warnings = w.clone(),
                            Err(e) => *error = Some(e.clone()),
                        }
                    }
                }
                Task::none()
            }
            Message::HandlerRegistered(r) => {
                for m in &mut self.modals {
                    if let Modal::RegisterHandler { busy, error, .. } = m {
                        *busy = false;
                        if let Err(e) = &r {
                            *error = Some(e.clone());
                        }
                    }
                }
                match r {
                    Ok(_) => {
                        self.modals
                            .retain(|m| !matches!(m, Modal::RegisterHandler { .. }));
                        let t = self.toast(
                            BannerKind::Success,
                            t!("handler.registered"),
                            String::new(),
                        );
                        Task::batch([t, query_handler_task()])
                    }
                    Err(_) => Task::none(),
                }
            }
            Message::TokenRevoked(name, server, revoked) => {
                self.on_token_revoked(&name, &server, revoked)
            }
            Message::MarkedUnread(sid, rid, ts, r) => match r {
                Ok(()) => self.toast(BannerKind::Success, t!("app.marked_unread"), String::new()),
                Err(e) => {
                    tracing::warn!(server = %sid, error = %e, "subscriptions.unread failed");
                    if let Some(s) = self.servers.get_mut(&sid) {
                        s.workspace.marking_unread_failed(&rid, ts);
                    }
                    self.toast(
                        BannerKind::Error,
                        t!("app.mark_unread_failed"),
                        e.user_text(),
                    )
                }
            },
            Message::StarKeptNext => self.on_star_kept_next(),
            Message::ThreadStarred {
                sid,
                epoch,
                rid,
                tmid,
                on,
                queued,
                result,
            } if !self.is_current(&sid, epoch) => {
                tracing::debug!(server = %sid, %rid, %tmid, on, queued, ok = result.is_ok(), "star of an old session");
                Task::none()
            }
            Message::ThreadStarred {
                sid,
                epoch: _,
                rid,
                tmid,
                on,
                queued,
                result,
            } => match result {
                // The parent's realtime update confirms it; a queued star
                // of a kept thread is archived in Later.
                Ok(()) if queued => self.star_kept_done(&sid, &rid, &tmid),
                Ok(()) => Task::none(),
                Err(e) => {
                    tracing::warn!(server = %sid, %rid, %tmid, on, error = %e, "thread star failed");
                    if let Some(s) = self.servers.get_mut(&sid) {
                        s.workspace.set_thread_starred(&rid, &tmid, !on);
                    }
                    if queued {
                        self.star_kept_failed(sid, rid, tmid, &e);
                        return Task::none();
                    }
                    let title = if on {
                        t!("sidebar.star_thread_failed")
                    } else {
                        t!("sidebar.unstar_thread_failed")
                    };
                    self.toast(BannerKind::Error, title, e.user_text())
                }
            },
            Message::SidebarFavoriteDone(sid, on, r) => match r {
                // The subscription update moves the row.
                Ok(()) => Task::none(),
                Err(e) => {
                    tracing::warn!(server = %sid, error = %e, "rooms.favorite failed");
                    use crate::room::panel::common::RoomActionView as _;
                    let title = crate::room::panel::common::RoomAction::Favorite(on).label();
                    self.toast(
                        BannerKind::Error,
                        title,
                        crate::room::panel::common::failure_text(&e),
                    )
                }
            },
            Message::SidebarThreadDone(sid, rid, call, r) => match r {
                // The subscription and parent updates bring the change.
                Ok(()) => Task::none(),
                Err(e) => {
                    tracing::warn!(server = %sid, ?call, error = %e, "thread call failed");
                    if matches!(call, sidebar::ThreadCall::MarkRoomRead)
                        && let Some(s) = self.servers.get_mut(&sid)
                    {
                        s.workspace.reading_failed(&rid);
                    }
                    let title = match call {
                        sidebar::ThreadCall::MarkRead => t!("sidebar.thread_read_failed"),
                        sidebar::ThreadCall::MarkRoomRead => t!("sidebar.room_read_failed"),
                        sidebar::ThreadCall::Unfollow => t!("sidebar.thread_unfollow_failed"),
                    };
                    self.toast(BannerKind::Error, title, e.user_text())
                }
            },
            Message::Modal(m) => self.on_modal(m),
            // A running "Mark all as read" finishes first.
            Message::CloseModal
                if matches!(self.modals.last(), Some(Modal::ReadAll { busy: true, .. })) =>
            {
                Task::none()
            }
            Message::CloseModal => {
                let closed = self.modals.pop();
                if let Some(Modal::ConfirmApp {
                    server_id,
                    epoch,
                    question,
                    ..
                }) = closed
                {
                    return self.answer_app(server_id, epoch, *question, false);
                }
                if let Some(Modal::ConfirmToken { server_id, .. }) = closed {
                    // Rejecting the account also ends the browser login.
                    if let Some(l) = self
                        .servers
                        .get_mut(&server_id)
                        .and_then(|s| s.login.as_mut())
                    {
                        l.cancel_pending();
                    }
                    self.drop_token_confirmations(&server_id);
                }
                Task::none()
            }
        }
    }

    /// Alt(+Shift)+Up/Down: the previous/next (unread) room in sidebar order
    /// of the active server (collapsed sections are skipped).
    fn room_step(&mut self, step: crate::desktop::shortcuts::RoomStep) -> Task<Message> {
        if !matches!(self.screen, Screen::Server) || !self.modals.is_empty() {
            return Task::none();
        }
        let Some(sid) = self.active.clone() else {
            return Task::none();
        };
        let Some(s) = self.servers.get(&sid) else {
            return Task::none();
        };
        let rows: Vec<(&str, bool)> = crate::omnichannel::sidebar::step_order(
            &s.id,
            &s.workspace,
            &s.sidebar.sections,
            s.sidebar.collapsed(&self.ui_state.collapsed_sections),
        )
        .into_iter()
        .map(|i| (i.rid.as_str(), i.marked(self.config.ui.indicator_scheme)))
        .collect();
        let Some(rid) = crate::desktop::shortcuts::target(&rows, s.active_room.as_deref(), step)
            .map(str::to_owned)
        else {
            return Task::none();
        };
        // Keep the newly opened room's row in view.
        let reveal = s
            .sidebar
            .reveal(&rid, &self.config.ui, &self.ui_state.collapsed_sections);
        Task::batch([self.open_room(&sid, &rid), reveal])
    }

    /// F6 / Shift+F6 (`crate::focus`).
    fn focus_region(&self, forward: bool) -> Task<Message> {
        let room = self
            .active
            .as_ref()
            .and_then(|sid| self.servers.get(sid))
            .filter(|_| matches!(self.screen, Screen::Server))
            .and_then(|s| {
                let rid = s.active_room.as_deref()?;
                let rv = s.rooms.get(rid)?;
                let tmid = match rv.panel.kind() {
                    Some(room::panel::Kind::Thread(t)) => Some(t.as_str()),
                    _ => None,
                };
                Some((rid, tmid))
            });
        rustket_ui::widget::focus_region(crate::focus::regions(room), forward)
    }

    /// Escape no widget took (popovers, dialogs and focused inputs handle
    /// their own): on the server view the chain of `escape_on_server`
    /// (`app/keys.rs`); else close the settings, account, directory or
    /// administration page.
    fn on_escape(&mut self) -> Task<Message> {
        if !self.modals.is_empty() {
            return Task::none();
        }
        match &self.screen {
            Screen::Settings(_) => self.on_settings(crate::screens::settings::Message::Close),
            // Admin asks first when settings edits are unsaved.
            Screen::Account(sid, _) => Task::done(Message::Account(
                sid.clone(),
                crate::screens::account::Message::Close,
            )),
            Screen::Directory(sid, _) => Task::done(Message::Directory(
                sid.clone(),
                crate::screens::directory::Message::Close,
            )),
            Screen::Admin(sid, _) => Task::done(Message::Admin(
                sid.clone(),
                crate::screens::admin::Message::Close,
            )),
            Screen::Server => self.escape_on_server(),
            Screen::Loading | Screen::AddServer(_) | Screen::NoServers => Task::none(),
        }
    }

    // --- modals ----------------------------------------------------------------

    fn on_modal(&mut self, m: ModalMessage) -> Task<Message> {
        match m {
            ModalMessage::ConfirmToken => {
                let Some(Modal::ConfirmToken {
                    server_id,
                    credentials,
                    user,
                    armed: true,
                    ..
                }) = self.modals.last()
                else {
                    return Task::none();
                };
                let (server_id, credentials, user) =
                    (server_id.clone(), credentials.clone(), user.clone());
                self.drop_token_confirmations(&server_id);
                let Some(l) = self
                    .servers
                    .get_mut(&server_id)
                    .and_then(|s| s.login.as_mut())
                else {
                    return Task::none();
                };
                // Re-check: the login that accepted this link must still be live.
                let live = l.token_claim_matches(&credentials, Instant::now());
                l.cancel_pending();
                if !live {
                    return Task::none();
                }
                let a = self.activate_for_login(&server_id);
                let r = LoginResult {
                    user_id: credentials.user_id,
                    auth_token: credentials.auth_token,
                    me: Some(*user),
                };
                Task::batch([a, self.logged_in(&server_id, r, TokenKind::Login)])
            }
            ModalMessage::ConfirmApp => {
                if !matches!(
                    self.modals.last(),
                    Some(Modal::ConfirmApp { armed: true, .. })
                ) {
                    return Task::none();
                }
                match self.modals.pop() {
                    Some(Modal::ConfirmApp {
                        server_id,
                        epoch,
                        question,
                        ..
                    }) => self.answer_app(server_id, epoch, *question, true),
                    _ => Task::none(),
                }
            }
            ModalMessage::AddOfferedServer => {
                let Some(Modal::OfferAddServer { url }) = self.modals.pop() else {
                    return Task::none();
                };
                // The policy may have changed while the dialog was open.
                if let Some(reason) = self.add_refusal(&url) {
                    return self.refuse_link(reason);
                }
                self.go(crate::message::Go::AddServer(url))
            }
            ModalMessage::OpenRegisterHandler => {
                self.modals.pop();
                self.open_register_handler()
            }
            ModalMessage::RegisterHandler => {
                for m in &mut self.modals {
                    if let Modal::RegisterHandler { busy, .. } = m {
                        *busy = true;
                    }
                }
                Task::perform(
                    async {
                        tokio::task::spawn_blocking(url_handler::register_current)
                            .await
                            .unwrap_or_else(|e| Err(e.to_string()))
                    },
                    Message::HandlerRegistered,
                )
            }
            ModalMessage::ConfirmRemove(sid) => {
                self.modals.pop();
                if !self.may_remove_server(&sid) {
                    return Task::none();
                }
                self.sign_out(&sid, crate::e2e::SignOut::RemoveServer)
            }
            ModalMessage::ConfirmSecretsMemoryOnly => {
                self.modals
                    .retain(|m| !matches!(m, Modal::SecretsMemoryOnly { .. }));
                self.set_secrets_memory_only(true)
            }
            ModalMessage::ConfirmReadAll => self.confirm_read_all(),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    #[test]
    fn openable_urls() {
        use rustket_core::uikit::is_openable_url;
        assert!(is_openable_url("https://chat.example.com/oauth?x=1"));
        assert!(is_openable_url("http://localhost:3000/home"));
        assert!(is_openable_url("mailto:a@b.c"));
        for bad in [
            "smb://attacker.example/share",
            "file:///etc/passwd",
            "/usr/bin/xterm",
            "javascript:alert(1)",
            "x.desktop",
            "https://",
            "mailto:",
        ] {
            assert!(!is_openable_url(bad), "{bad}");
        }
    }

    /// Item 7: the title counts mentions; other counted unread is a dot.
    #[test]
    fn window_title_counts_mentions() {
        use crate::app::window_title;
        use rustket_core::room_list::{BadgeVariant, WorkspaceSignal};
        let sig = |mentions, strongest, rooms| WorkspaceSignal {
            mentions,
            strongest,
            rooms,
        };
        assert_eq!(window_title(sig(0, None, 0)), "Rustket");
        assert_eq!(
            window_title(sig(0, Some(BadgeVariant::Thread), 3)),
            "Rustket •"
        );
        assert_eq!(
            window_title(sig(2, Some(BadgeVariant::Mention), 5)),
            "Rustket (2)"
        );
        // Several accounts: summed.
        let two = [
            sig(1, Some(BadgeVariant::Mention), 1),
            sig(0, Some(BadgeVariant::GroupMention), 2),
        ];
        assert_eq!(window_title(two.into_iter().sum()), "Rustket (1)");
    }

    /// Rocket.Chat: "Rustket (N)" for 1…999 of the active account's unread,
    /// no number above 999 and never a bullet.
    #[test]
    fn window_title_rc_counts_unread() {
        use crate::app::window_title_rc;
        use rustket_core::indicators::RcSignal;
        let rc = |unread, bullet| RcSignal { unread, bullet };
        assert_eq!(window_title_rc(rc(0, false)), "Rustket");
        assert_eq!(window_title_rc(rc(0, true)), "Rustket");
        assert_eq!(window_title_rc(rc(1, true)), "Rustket (1)");
        assert_eq!(window_title_rc(rc(999, false)), "Rustket (999)");
        assert_eq!(window_title_rc(rc(1000, false)), "Rustket");
    }

    /// A scheme switch alone pushes the tray again (the unread is unchanged).
    #[test]
    fn scheme_switch_alone_repushes_the_desktop() {
        use crate::app::{App, Flags, SecretsMode};
        use rustket_core::config::IndicatorScheme;
        let (mut app, _) = App::new(Flags {
            ephemeral: true,
            secrets: SecretsMode::Memory,
            open_urls: false,
            indicator_scheme: Some(IndicatorScheme::Rustket),
            ..Flags::default()
        });
        let _ = app.unread_hook();
        assert_eq!(app.desktop.tray.state().scheme, IndicatorScheme::Rustket);
        app.config.ui.indicator_scheme = IndicatorScheme::RocketChat;
        let _ = app.unread_hook();
        assert_eq!(app.desktop.tray.state().scheme, IndicatorScheme::RocketChat);
        app.config.ui.indicator_scheme = IndicatorScheme::Rustket;
        let _ = app.unread_hook();
        assert_eq!(app.desktop.tray.state().scheme, IndicatorScheme::Rustket);
    }

    /// The terms screen covers the app until accepted; accepting stores the
    /// current version.
    #[test]
    fn terms_gate() {
        use crate::app::{App, Flags, SecretsMode};
        use crate::component::Nav;
        use crate::screens::terms::Message as T;
        let (mut app, _) = App::new(Flags {
            ephemeral: true,
            secrets: SecretsMode::Memory,
            open_urls: false,
            ..Flags::default()
        });
        assert!(
            !crate::legal::terms_pending(&app.config),
            "tests start past it"
        );
        app.config.accepted_terms = 0;
        assert!(crate::legal::terms_pending(&app.config));
        assert!(!app.terms_accepted());
        let _ = app.view();
        for nav in [Nav::AboutSettings, Nav::Settings, Nav::HelpSettings] {
            assert!(!app.menu_may_navigate(&nav), "hidden by the terms");
        }
        let _ = app.update(crate::message::Message::Terms(T::OpenTerms));
        assert!(crate::legal::terms_pending(&app.config));
        let _ = app.update(crate::message::Message::Terms(T::Accept));
        assert_eq!(app.config.accepted_terms, crate::legal::TERMS_VERSION);
        assert!(!crate::legal::terms_pending(&app.config));
        assert!(app.terms_accepted());
    }

    /// "Show log folder" creates a missing folder (user-only on Unix) and
    /// reports a folder that cannot be created with a toast.
    #[tokio::test]
    async fn show_log_folder_creates_the_folder() {
        use crate::app::{App, Flags, SecretsMode};
        let (mut app, _) = App::new(Flags {
            ephemeral: true,
            secrets: SecretsMode::Memory,
            open_urls: false,
            ..Flags::default()
        });
        let tmp = tempfile::tempdir().unwrap();
        let logs = tmp.path().join("a").join("logs");
        let toasts = app.toasts.len();
        let _ = app.open_log_folder(logs.clone());
        assert!(logs.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&logs).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }
        assert_eq!(app.toasts.len(), toasts, "no toast");

        let plain = tmp.path().join("plain");
        std::fs::write(&plain, "x").unwrap();
        let _ = app.open_log_folder(plain.join("logs"));
        assert_eq!(app.toasts.len(), toasts + 1);
        let toast = app.toasts.last().unwrap();
        assert_eq!(toast.kind, rustket_ui::widget::BannerKind::Error);
        assert_eq!(toast.title, crate::i18n::t!("settings.log_folder_failed"));
    }
}
