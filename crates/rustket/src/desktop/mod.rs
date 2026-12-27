//! Desktop integration: notifications, tray, Dock badge (macOS), window
//! behaviour (close / minimize to tray, start minimized), idle → away, sounds,
//! autostart, keyboard shortcuts. Owner: desktop agent. Strings: `locales/desktop.yml`
//! (`desktop.*`).
//!
//! The app calls the hooks below; everything else is internal.
//! [`Desktop::new`] is inert (no tray, no notifications, no sounds, no idle
//! polling): tests and snapshots use it. The binary uses [`Desktop::system`].

pub mod autostart;
pub mod badge_art;
#[cfg(all(unix, not(target_os = "macos")))]
mod dbus;
pub mod dock;
#[cfg(target_os = "linux")]
mod focus;
pub mod icon;
pub mod idle;
pub mod keyboard_access;
pub mod keyring;
pub mod menu_bar;
pub mod notifications;
pub mod offline;
pub mod open;
pub mod origin;
pub mod sandbox;
pub mod shortcuts;
pub mod sound;
#[cfg(all(test, unix, not(target_os = "macos")))]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod test_bus;
pub mod tray;
pub mod window;

use std::collections::HashMap;
use std::time::Duration;

use iced::{Subscription, Task};
use rocketchat::models::UserStatus;
use rocketchat::session::DesktopNotification;
use rustket_core::config::UiPrefs;
use rustket_core::workspace::ConnectionState;
use rustket_core::{ServerId, Workspace};

pub use notifications::NotifyEnv;

#[derive(Debug, Clone)]
pub enum Message {
    Notifications(notifications::Message),
    Tray(tray::Message),
    Idle(idle::Message),
    /// The window was hidden to the tray (`true`) or not.
    WindowHidden(bool),
    /// The window's X11 id.
    X11Window(u64),
    /// The window has the focus: the answer to this question.
    FocusFound(u64),
    /// The window that starts hidden exists: it can be shown from now on.
    WindowMade,
    /// The tray had [`TRAY_WAIT`] to answer.
    TrayWaited,
    /// Alt(+Shift)+Up/Down.
    RoomStep(shortcuts::RoomStep),
    /// The macOS main menu.
    MenuBar(menu_bar::Message),
    /// A mouse button was pressed while the window has its element
    /// ([`keyboard_access`]).
    ElementPressed,
    /// The time to look for accounts without a connection.
    OfflineTick(std::time::Instant),
}

/// What the desktop layer asks the app to do.
#[derive(Debug, Clone)]
pub enum Request {
    /// Open a room (notification click); the window is raised separately.
    OpenRoom { server_id: ServerId, rid: String },
    /// Open a thread of a room (notification of a thread reply).
    OpenThread {
        server_id: ServerId,
        rid: String,
        tmid: String,
    },
    /// Show / raise the window.
    ShowWindow,
    /// The window has the focus (X11, where it is asked for).
    Focused,
    /// The notification server went away: the ids of what it showed mean
    /// nothing to the next one.
    NotificationsForgotten,
    /// Show the window on this page (macOS main menu).
    Navigate(crate::component::Nav),
    /// Open an http(s) URL in the browser (macOS Help menu).
    OpenUrl(&'static str),
    /// Quit the app (tray menu, macOS main menu).
    Quit,
    /// Session idle time, sampled every [`idle::POLL_INTERVAL`]: the app runs
    /// [`Desktop::idle_calls`] and sends the presence calls.
    IdleTime(Duration),
    /// Set this status on every logged-in server (tray menu).
    SetStatus(UserStatus),
    /// Pause notifications (tray menu).
    Pause(rustket_core::quiet::PausePreset),
    /// Resume paused notifications (tray menu).
    Resume,
    /// Open the previous/next (unread) room in sidebar order.
    RoomStep(shortcuts::RoomStep),
    /// A notification server signal for a notification shown by another
    /// component (call notifications, `crate::videoconf`).
    ForeignSignal(u32, notifications::Signal),
    /// "Join" on a server conference notification (`crate::videoconf`).
    JoinCall {
        server_id: ServerId,
        call_id: String,
    },
    /// The test notification was not shown: the system does not allow the
    /// app's notifications (macOS System Settings).
    NotificationsBlocked,
}

/// A value of `me.settings.preferences`.
pub(crate) fn user_pref<'a>(ws: &'a Workspace, key: &str) -> Option<&'a serde_json::Value> {
    ws.me()
        .and_then(|m| m.settings.as_ref())
        .and_then(|s| s.preferences.as_ref())
        .and_then(|p| p.get(key))
}

/// The account's sound preferences (`me.settings.preferences`; `None`: not
/// set).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AccountSound {
    /// `newMessageNotification` (a sound name, `none` = off).
    pub new_message: Option<String>,
    /// `newRoomNotification` (a sound name, `none` = off).
    pub new_room: Option<String>,
    pub notifications_volume: Option<f64>,
    pub master_volume: Option<f64>,
}

impl AccountSound {
    pub fn of(ws: &Workspace) -> Self {
        let text = |k: &str| user_pref(ws, k).and_then(|v| v.as_str()).map(str::to_owned);
        let num = |k: &str| user_pref(ws, k).and_then(|v| v.as_f64());
        Self {
            new_message: text("newMessageNotification"),
            new_room: text("newRoomNotification"),
            notifications_volume: num("notificationsSoundVolume"),
            master_volume: num("masterVolume"),
        }
    }

    /// The volume of notification sounds in percent, as Rocket.Chat web
    /// plays them: `notificationsSoundVolume` × `masterVolume` (each 0..=100,
    /// 100 when not set).
    pub fn volume(&self) -> u8 {
        let pct = |v: Option<f64>| {
            v.filter(|v| v.is_finite())
                .unwrap_or(100.0)
                .clamp(0.0, 100.0)
        };
        (pct(self.notifications_volume) * pct(self.master_volume) / 100.0).round() as u8
    }

    /// The notification or master volume is zero: no sound.
    pub fn volume_muted(&self) -> bool {
        self.volume() == 0
    }

    /// The new-message sound is "None".
    pub fn new_message_off(&self) -> bool {
        self.new_message.as_deref() == Some("none")
    }

    /// The account's new-message sound (`chime` when not set); `None` when
    /// it is "None".
    pub fn message_sound(&self) -> Option<&str> {
        match sound_choice(self.new_message.as_deref()) {
            Some("none") => None,
            Some(name) => Some(name),
            None => Some(DEFAULT_MESSAGE_SOUND),
        }
    }

    /// The account's new-room sound (`door` when not set); `None` when it is
    /// "None".
    pub fn room_sound(&self) -> Option<&str> {
        match sound_choice(self.new_room.as_deref()) {
            Some("none") => None,
            Some(name) => Some(name),
            None => Some(DEFAULT_ROOM_SOUND),
        }
    }
}

/// Rocket.Chat's default `newMessageNotification`.
pub const DEFAULT_MESSAGE_SOUND: &str = "chime";
/// Rocket.Chat's default `newRoomNotification`.
pub const DEFAULT_ROOM_SOUND: &str = "door";

/// A sound preference's own choice: `None` for unset, empty and "default".
pub fn sound_choice(v: Option<&str>) -> Option<&str> {
    v.filter(|v| !v.is_empty() && *v != "default")
}

/// Whether winit will use Wayland (it prefers Wayland whenever a Wayland
/// display is set), where windows can be neither hidden nor queried for
/// being minimized. Never on Windows and macOS.
pub fn wayland_session() -> bool {
    if cfg!(any(windows, target_os = "macos")) {
        return false;
    }
    ["WAYLAND_DISPLAY", "WAYLAND_SOCKET"]
        .iter()
        .any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty()))
}

/// What the window can do with the tray (settings screen).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TraySupport {
    /// A tray host shows our icon.
    pub available: bool,
    /// The window can be hidden (not on Wayland: it is minimized instead).
    pub can_hide: bool,
}

/// How long a window that starts hidden waits for the tray's first answer.
/// The tray gives one within about 10 s (its connection, the start of its
/// service and the question for a host, `tray::sni`), at once on Windows and
/// macOS; this holds whatever becomes of it.
const TRAY_WAIT: Duration = Duration::from_secs(12);

/// How a window comes on screen for the first time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum First {
    /// Nothing in the tray could bring it back.
    Minimized,
    Raised,
}

/// A window that started hidden, until it is on screen for the first time.
#[derive(Debug, Default)]
struct Unseen {
    /// The window exists ([`Message::WindowMade`]).
    made: bool,
    /// It was to be shown before it existed.
    wanted: Option<First>,
}

#[derive(Debug, Default)]
pub struct Desktop {
    pub notifications: notifications::Notifications,
    pub tray: tray::Tray,
    pub idle: idle::Idle,
    pub sound: sound::Sound,
    /// Real desktop integration (not in tests).
    enabled: bool,
    /// The window is hidden to the tray.
    pub hidden: bool,
    /// The window as it was last seen, or is saved.
    pub kept: Option<crate::app::window::Kept>,
    /// The window started hidden and was not on screen yet.
    unseen: Option<Unseen>,
    pub focused: bool,
    /// An X11 session: the focus is asked for ([`focus`]).
    x11: bool,
    /// The window's id there, once it is known.
    x11_window: Option<u32>,
    /// The window may have the focus: the question that finds out, while the
    /// window is not hidden.
    focus_question: Option<u64>,
    focus_questions: u64,
    /// Start hidden/minimized once the tray answered.
    start_minimized: bool,
    /// The window has the element of [`keyboard_access`] (macOS).
    has_element: bool,
    locale: String,
    /// Wayland session: "hiding" minimizes.
    pub wayland: bool,
    /// Last seen connection state per server (`true`: connected), to notice
    /// reconnects.
    connected: HashMap<ServerId, bool>,
    /// Accounts without a connection, for the tray.
    offline: offline::Offline,
    /// The Dock badge last set (macOS).
    dock_badge: Option<String>,
    /// The art of the window icon last set (Linux, Windows; the Rocket.Chat
    /// scheme badges it).
    window_art: tray::TrayArt,
}

impl Desktop {
    /// Inert desktop layer (tests, snapshots).
    pub fn new() -> Self {
        Self {
            focused: true,
            ..Self::default()
        }
    }

    /// A desktop with a tray on X11, where the focus is asked for.
    #[cfg(test)]
    pub(crate) fn x11_with_tray() -> Self {
        let mut d = Self::new();
        d.enabled = true;
        d.x11 = true;
        d.x11_window = Some(7);
        d.tray.available = true;
        d
    }

    /// A program whose window was made hidden, with its first task.
    #[cfg(test)]
    pub(crate) fn hidden_start(
        kept: Option<crate::app::window::Kept>,
        x11: bool,
        minimized: bool,
    ) -> (Self, Task<Message>) {
        let mut d = Self {
            enabled: true,
            x11,
            kept,
            start_minimized: minimized,
            ..Self::new()
        };
        let first = d.start_hidden();
        (d, first)
    }

    /// Answers the question about the focus that is asked now, if one is.
    #[cfg(test)]
    pub(crate) fn focus_answer(&self) -> Option<Message> {
        let id = self.focus_question.filter(|_| !self.hidden)?;
        Some(Message::FocusFound(id))
    }

    /// The real desktop: notification server, tray, idle polling, sounds.
    pub fn system(prefs: &UiPrefs) -> Self {
        Self {
            notifications: notifications::Notifications::with_backend(
                notifications::system_backend(),
            ),
            tray: tray::Tray::system(),
            idle: idle::Idle::system(),
            sound: sound::Sound::system(),
            enabled: true,
            hidden: false,
            kept: None,
            unseen: None,
            focused: true,
            x11: cfg!(target_os = "linux") && !wayland_session(),
            x11_window: None,
            focus_question: None,
            focus_questions: 0,
            start_minimized: prefs.start_minimized,
            has_element: false,
            locale: crate::i18n::cache_tag(),
            wayland: wayland_session(),
            connected: HashMap::new(),
            offline: offline::Offline::default(),
            dock_badge: None,
            window_art: tray::TrayArt::Plain,
        }
    }

    /// The window was made hidden. It stays so until the tray says that there
    /// is none (then it is shown minimized) or something shows it; one that
    /// was not to start minimized is shown as soon as it exists.
    pub(crate) fn start_hidden(&mut self) -> Task<Message> {
        self.hidden = true;
        self.doubt_focus();
        self.unseen = Some(Unseen::default());
        if !self.start_minimized {
            let _ = self.show_window();
        }
        // The app's first task runs once the window is open.
        Task::batch([
            Task::done(Message::WindowMade),
            Task::perform(tokio::time::sleep(TRAY_WAIT), |()| Message::TrayWaited),
        ])
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// The window icon can carry the Rocket.Chat badge: the conditions of
    /// `set_window_art` (not on Wayland, which ignores window icons, nor on
    /// macOS, which uses the Dock).
    pub fn window_icon_badges(&self) -> bool {
        self.enabled && !self.wayland && !cfg!(target_os = "macos")
    }

    pub fn tray_support(&self) -> TraySupport {
        TraySupport {
            available: self.tray.available,
            can_hide: !self.wayland,
        }
    }

    /// Returns follow-up work and requests for the app.
    pub fn update(&mut self, msg: Message) -> (Task<Message>, Vec<Request>) {
        match msg {
            Message::Notifications(m) => {
                let (task, requests, sound) = self.notifications.update(m);
                if let Some(sound) = sound {
                    self.sound.play_alone(&sound);
                }
                (task, requests)
            }
            Message::Tray(tray::Message::Activate) => {
                if self.tray.available && !self.hidden && self.focused {
                    (self.hide_window(), Vec::new())
                } else {
                    (Task::none(), vec![Request::ShowWindow])
                }
            }
            Message::Tray(tray::Message::Ready(ok)) => {
                let (task, requests) = self.tray.update(tray::Message::Ready(ok));
                if std::mem::take(&mut self.start_minimized) {
                    return (Task::batch([task, self.minimize_start(ok)]), requests);
                }
                if !ok && self.hidden {
                    // The tray went away, for a moment (a panel that restarts)
                    // or for good: nothing there could bring the window back,
                    // so it shows itself.
                    return (Task::batch([task, self.show_window()]), requests);
                }
                (task, requests)
            }
            Message::Tray(m) => self.tray.update(m),
            Message::Idle(m) => self.idle.update(m),
            Message::WindowHidden(hidden) => {
                if hidden {
                    self.hidden = true;
                    self.doubt_focus();
                }
                (Task::none(), Vec::new())
            }
            Message::WindowMade => {
                let Some(unseen) = &mut self.unseen else {
                    return (Task::none(), Vec::new());
                };
                unseen.made = true;
                let task = match unseen.wanted {
                    Some(how) => self.show_first(how),
                    None => self.find_x11_window(),
                };
                (task, Vec::new())
            }
            Message::TrayWaited => {
                if !std::mem::take(&mut self.start_minimized) {
                    return (Task::none(), Vec::new());
                }
                tracing::warn!("the tray does not answer; the window is shown minimized");
                (self.minimize_start(false), Vec::new())
            }
            Message::X11Window(id) => {
                self.x11_window = u32::try_from(id).ok();
                (Task::none(), Vec::new())
            }
            Message::FocusFound(question) => {
                if self.hidden || self.focus_question != Some(question) {
                    return (Task::none(), Vec::new());
                }
                self.focus_question = None;
                self.focused = true;
                (Task::none(), vec![Request::Focused])
            }
            Message::RoomStep(step) => (Task::none(), vec![Request::RoomStep(step)]),
            // The app calls `follow_connections` after every message.
            Message::OfflineTick(now) => {
                self.offline.tick(now);
                (Task::none(), Vec::new())
            }
            Message::ElementPressed => {
                keyboard_access::pressed();
                (Task::none(), Vec::new())
            }
            Message::MenuBar(menu_bar::Message::Init) => {
                #[cfg(target_os = "macos")]
                if self.enabled {
                    menu_bar::install();
                }
                (Task::none(), Vec::new())
            }
            Message::MenuBar(menu_bar::Message::Item(item)) => match menu_bar::request(item) {
                Some(r) => (Task::none(), vec![r]),
                None => (self.hide_window(), Vec::new()),
            },
        }
    }

    pub fn subscription(&self) -> Subscription<Message> {
        // Alt+arrows also while a widget (the composer) captured the key.
        let shortcuts = iced::event::listen_with(|event, _status, _window| match event {
            iced::Event::Keyboard(ev) => shortcuts::from_event(&ev).map(Message::RoomStep),
            _ => None,
        });
        let menu_bar = if self.enabled {
            menu_bar::subscription().map(Message::MenuBar)
        } else {
            Subscription::none()
        };
        let offline = if self.enabled && self.offline.wants_ticks() {
            iced::time::every(offline::TICK).map(Message::OfflineTick)
        } else {
            Subscription::none()
        };
        let element = if self.has_element {
            iced::event::listen_with(|event, _status, _window| match event {
                iced::Event::Mouse(iced::mouse::Event::ButtonPressed(_)) => {
                    Some(Message::ElementPressed)
                }
                _ => None,
            })
        } else {
            Subscription::none()
        };
        Subscription::batch([
            shortcuts,
            menu_bar,
            offline,
            element,
            self.focus_subscription(),
            self.tray.subscription().map(Message::Tray),
            self.idle.subscription().map(Message::Idle),
            self.notifications
                .subscription()
                .map(Message::Notifications),
        ])
    }

    #[cfg(target_os = "linux")]
    fn focus_subscription(&self) -> Subscription<Message> {
        match self.open_question() {
            Some(q) => Subscription::run_with(q, focus::gained).map(Message::FocusFound),
            None => Subscription::none(),
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn focus_subscription(&self) -> Subscription<Message> {
        Subscription::none()
    }

    /// The question about the focus to ask now.
    #[cfg(target_os = "linux")]
    fn open_question(&self) -> Option<focus::Question> {
        if self.hidden {
            return None;
        }
        Some(focus::Question {
            id: self.focus_question?,
            window: self.x11_window?,
        })
    }

    /// X11: what the window heard of the focus does not count from now on, the
    /// server is asked.
    fn doubt_focus(&mut self) {
        if self.x11 {
            self.focused = false;
            self.focus_questions += 1;
            self.focus_question = Some(self.focus_questions);
        }
    }

    /// Whether the user can be looking at the window: it is not hidden and has
    /// the focus.
    pub fn in_use(&self) -> bool {
        self.focused && !self.hidden
    }

    /// Shows and raises the window.
    pub fn show_window(&mut self) -> Task<Message> {
        let hidden = std::mem::take(&mut self.hidden);
        if !self.enabled {
            return Task::none();
        }
        if self.unseen.is_some() {
            // Asked for: the tray's answer does not hide it any more.
            self.start_minimized = false;
            return self.show_first(First::Raised);
        }
        // An X11 window manager forgets the state of a window that is hidden,
        // and the size it goes back to.
        if hidden
            && self.x11
            && let Some(plain) = self.kept.and_then(|k| k.maximized())
        {
            return plain.show_maximized(window::show());
        }
        window::show()
    }

    /// Shows the window that started hidden as it was saved, now or as soon
    /// as it exists.
    fn show_first(&mut self, how: First) -> Task<Message> {
        self.hidden = false;
        let Some(unseen) = &mut self.unseen else {
            return Task::none();
        };
        if !unseen.made {
            unseen.wanted = unseen.wanted.max(Some(how));
            return Task::none();
        }
        self.unseen = None;
        let show = match how {
            First::Raised => window::show(),
            First::Minimized => window::reveal(),
        };
        let shown = match self.kept {
            Some(kept) => kept.show_first(show, self.x11),
            None => show,
        };
        match how {
            First::Raised => shown,
            First::Minimized => shown.chain(window::minimize()),
        }
    }

    /// The end of a start "minimized", once the tray answered (`tray`: there
    /// is one) or did not in time.
    fn minimize_start(&mut self, tray: bool) -> Task<Message> {
        self.doubt_focus();
        match (tray, self.unseen.is_some()) {
            // It was never shown.
            (true, true) => {
                self.hidden = true;
                self.find_x11_window()
            }
            (true, false) => self.hide_window(),
            (false, true) => self.show_first(First::Minimized),
            (false, false) => window::minimize(),
        }
    }

    /// Hides the window to the tray; on Wayland, where a window cannot be
    /// hidden, it is minimized instead.
    fn hide_window(&mut self) -> Task<Message> {
        if self.wayland {
            return window::minimize();
        }
        self.hidden = true;
        if let Some(unseen) = &mut self.unseen {
            unseen.wanted = None;
        }
        self.doubt_focus();
        Task::batch([self.find_x11_window(), window::hide()])
    }

    /// The window asked to close. `Some(task)`: it was hidden to the tray
    /// instead; `None`: quit (the app flushes the config and closes).
    pub fn on_close_requested(&mut self, prefs: &UiPrefs) -> Option<Task<Message>> {
        (self.enabled && prefs.close_to_tray && self.tray.available).then(|| self.hide_window())
    }

    /// Asks for the window's X11 id while it is not known.
    fn find_x11_window(&self) -> Task<Message> {
        if !self.x11 || self.x11_window.is_some() {
            return Task::none();
        }
        window::raw_id().map(Message::X11Window)
    }

    /// The window gained or lost focus: a minimized window goes to the tray
    /// when "minimize to tray" is on. On X11 a gained focus counts only when
    /// the server confirms it ([`Request::Focused`]).
    pub fn on_focus_changed(&mut self, focused: bool, prefs: &UiPrefs) -> Task<Message> {
        if focused && self.x11 {
            if !self.in_use() {
                self.doubt_focus();
            }
            return self.find_x11_window();
        }
        // Windows: a maximized window is shown and given the focus for a
        // moment while it is made hidden.
        if focused && self.hidden && self.unseen.is_some() {
            return Task::none();
        }
        self.focused = focused;
        self.focus_question = None;
        if focused {
            self.hidden = false;
            if self.enabled {
                self.has_element = keyboard_access::focused();
            }
            return Task::none();
        }
        if self.enabled && prefs.minimize_to_tray && self.tray.available && !self.wayland {
            return window::hide_if_minimized().map(Message::WindowHidden);
        }
        Task::none()
    }

    /// A `{uid}/notification` event arrived for `server_id` (after it was
    /// applied to `workspace`).
    pub fn on_notification(
        &mut self,
        server_id: &ServerId,
        server_name: &str,
        notification: &DesktopNotification,
        workspace: &Workspace,
        prefs: &UiPrefs,
        env: &NotifyEnv<'_>,
    ) -> Task<Message> {
        let env = NotifyEnv {
            window_active: env.window_active && self.in_use(),
            ..*env
        };
        let (task, sound) =
            self.notifications
                .notify(server_id, server_name, notification, workspace, prefs, &env);
        if let Some(sound) = sound {
            self.sound.play_alone(&sound);
        }
        task
    }

    /// The unread signal over all servers changed.
    pub fn on_unread_changed(
        &mut self,
        signal: rustket_core::room_list::WorkspaceSignal,
    ) -> Task<Message> {
        self.tray.set_unread(&signal);
        let badge = dock::badge_label(&signal);
        if self.enabled && badge != self.dock_badge {
            #[cfg(target_os = "macos")]
            dock::apply(badge.as_deref());
            self.dock_badge = badge;
        }
        self.set_window_art(tray::TrayArt::Plain)
    }

    /// The unread signals over all servers changed under the Rocket.Chat
    /// scheme: the tray, Dock and window icon show the desktop app's total
    /// unread (`rc`), or its bullet.
    pub fn on_unread_changed_rc(
        &mut self,
        signal: rustket_core::room_list::WorkspaceSignal,
        rc: rustket_core::indicators::RcSignal,
    ) -> Task<Message> {
        self.tray.set_unread_rc(&signal, rc);
        let badge = Some(dock::badge_label_rc(rc)).filter(|b| !b.is_empty());
        if self.enabled && badge != self.dock_badge {
            #[cfg(target_os = "macos")]
            dock::apply(badge.as_deref());
            self.dock_badge = badge;
        }
        self.set_window_art(tray::TrayArt::of(
            &signal,
            &rc,
            rustket_core::indicators::IndicatorScheme::RocketChat,
        ))
    }

    /// The art of the window icon now (see [`Self::on_unread_changed_rc`]).
    pub fn window_art(&self) -> tray::TrayArt {
        self.window_art
    }

    /// Badges the window icon with `art` when it changed (the plain icon
    /// again for [`tray::TrayArt::Plain`]). macOS keeps the Dock instead.
    fn set_window_art(&mut self, art: tray::TrayArt) -> Task<Message> {
        if art == self.window_art || cfg!(target_os = "macos") {
            return Task::none();
        }
        self.window_art = art;
        // winit ignores window icons on Wayland.
        if !self.enabled || self.wayland {
            return Task::none();
        }
        let icon = match art.glyph() {
            Some(_) => icon::window_icon_rc(art),
            None => icon::window_icon(),
        };
        icon.map_or_else(Task::none, window::set_icon)
    }

    /// Called after every update with the logged-in servers: closes the
    /// notifications of rooms that were read (or of servers that are gone)
    /// and keeps the tray status in sync with the active server.
    pub fn on_state<'a>(
        &mut self,
        servers: &[(&'a ServerId, &'a Workspace)],
        active: Option<&ServerId>,
    ) -> Task<Message> {
        let mut tasks = Vec::new();
        // A reconnect resets the connection status to online: auto-away is
        // sent again. Servers that are gone are forgotten.
        self.connected
            .retain(|sid, _| servers.iter().any(|(s, _)| *s == sid));
        for (sid, ws) in servers {
            let now = *ws.connection() == ConnectionState::Connected;
            let before = self.connected.insert((*sid).clone(), now);
            if now && before == Some(false) {
                self.idle.reconnected(sid);
            }
        }
        self.idle
            .retain(|sid| servers.iter().any(|(s, _)| *s == sid));
        if !self.notifications.is_empty() {
            for (sid, ws) in servers {
                tasks.push(self.notifications.sync_read(sid, ws));
            }
            let alive: Vec<&ServerId> = servers.iter().map(|(s, _)| *s).collect();
            tasks.push(self.notifications.retain_servers(&alive));
        }
        let active_ws = servers
            .iter()
            .find(|(s, _)| Some(*s) == active)
            .filter(|(_, ws)| ws.user_id().is_some())
            .map(|(_, ws)| *ws);
        self.tray.set_status(
            active_ws.map(|ws| (ws.my_status(), crate::workspace::status_menu::offered(ws))),
        );
        if self.enabled {
            let locale = crate::i18n::cache_tag();
            if locale != self.locale {
                self.locale = locale;
                self.tray.refresh();
                #[cfg(target_os = "macos")]
                menu_bar::refresh();
            }
        }
        Task::batch(tasks)
    }

    /// Called after every update with the signed-in accounts that are meant to
    /// have a connection: the tray tells of those without one for long
    /// ([`offline`]).
    pub fn follow_connections(&mut self, accounts: &[offline::Account<'_>]) {
        let line = self.offline.follow(accounts, std::time::Instant::now());
        self.tray.set_offline(line);
    }

    /// Presence calls for an idle-time sample: `(server, call)` for every
    /// connected server in `servers`.
    pub fn idle_calls<'a>(
        &mut self,
        idle: Duration,
        servers: impl IntoIterator<Item = (&'a ServerId, &'a Workspace)>,
    ) -> Vec<(ServerId, idle::PresenceCall)> {
        servers
            .into_iter()
            .filter_map(|(sid, ws)| {
                let call = self
                    .idle
                    .decide(sid, idle, idle::AwayPrefs::of(ws), ws.my_status())?;
                Some((sid.clone(), call))
            })
            .collect()
    }

    /// "Send test notification" (settings), with the message sound of
    /// `account` (the active account's preferences).
    pub fn test_notification(&mut self, prefs: &UiPrefs, account: &AccountSound) -> Task<Message> {
        let sound = notifications::message_sound(prefs.sound, None, account).ok();
        if !prefs.desktop_notifications {
            if let Some(sound) = sound {
                self.sound.play_alone(&sound);
            }
            return Task::none();
        }
        self.notifications.test(sound)
    }

    /// Plays Rocket.Chat sound `name` at the volume of `account` (a sound
    /// picked in Account → Preferences).
    pub fn preview_sound(&self, name: &str, account: &AccountSound) {
        let volume = account.volume();
        if volume > 0 && name != "none" {
            self.sound.play_rc(
                &sound::RcSound {
                    name: name.to_owned(),
                    volume,
                },
                false,
            );
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn account_sound_volume_and_names() {
        let a = AccountSound::default();
        assert_eq!(a.volume(), 100);
        assert_eq!(a.message_sound(), Some("chime"));
        assert_eq!(a.room_sound(), Some("door"));
        let a = AccountSound {
            new_message: Some("default".into()),
            new_room: Some("none".into()),
            notifications_volume: Some(70.0),
            master_volume: Some(50.0),
        };
        assert_eq!(a.volume(), 35);
        assert!(!a.volume_muted());
        assert_eq!(a.message_sound(), Some("chime"));
        assert_eq!(a.room_sound(), None);
        let loud = AccountSound {
            notifications_volume: Some(250.0),
            master_volume: Some(f64::NAN),
            ..AccountSound::default()
        };
        assert_eq!(loud.volume(), 100);
        let off = AccountSound {
            notifications_volume: Some(-5.0),
            ..AccountSound::default()
        };
        assert!(off.volume_muted());
        assert_eq!(sound_choice(Some("")), None);
        assert_eq!(sound_choice(Some("ding")), Some("ding"));
    }

    #[test]
    fn inert_desktop_never_hides_the_window() {
        let mut d = Desktop::new();
        let prefs = UiPrefs {
            close_to_tray: true,
            minimize_to_tray: true,
            ..UiPrefs::default()
        };
        assert!(d.on_close_requested(&prefs).is_none(), "quits");
        d.tray.available = true;
        assert!(d.on_close_requested(&prefs).is_none(), "still inert");
        let _ = d.on_focus_changed(false, &prefs);
        assert!(!d.focused && !d.hidden);
    }

    #[test]
    fn close_to_tray_and_tray_toggle() {
        let mut d = Desktop::new();
        d.enabled = true;
        let mut prefs = UiPrefs::default();
        // No tray host: closing quits.
        assert!(d.on_close_requested(&prefs).is_none());
        let _ = d.update(Message::Tray(tray::Message::Ready(true)));
        assert!(d.on_close_requested(&prefs).is_some());
        assert!(d.hidden);
        // Clicking the tray icon shows it again.
        let (_, r) = d.update(Message::Tray(tray::Message::Activate));
        assert!(matches!(r.as_slice(), [Request::ShowWindow]));
        let _ = d.show_window();
        let _ = d.on_focus_changed(true, &prefs);
        assert!(!d.hidden);
        // Visible and focused: the click hides it.
        let (_, r) = d.update(Message::Tray(tray::Message::Activate));
        assert!(r.is_empty() && d.hidden);
        prefs.close_to_tray = false;
        let _ = d.show_window();
        assert!(d.on_close_requested(&prefs).is_none());
    }

    #[test]
    fn start_minimized_hides_once_the_tray_is_up() {
        let mut d = Desktop::new();
        d.enabled = true;
        d.start_minimized = true;
        let _ = d.update(Message::Tray(tray::Message::Ready(true)));
        assert!(d.hidden);
        let _ = d.show_window();
        let _ = d.update(Message::Tray(tray::Message::Ready(true)));
        assert!(!d.hidden, "only at startup");
    }

    /// A tray that comes late: until then closing quits, and a window that is
    /// in use by then stays, also after a start "minimized".
    #[test]
    fn a_late_tray_works_and_hides_nothing() {
        let mut d = Desktop::new();
        d.enabled = true;
        d.start_minimized = true;
        let prefs = UiPrefs {
            close_to_tray: true,
            ..UiPrefs::default()
        };
        let _ = d.update(Message::Tray(tray::Message::Ready(false)));
        assert!(!d.hidden, "minimized, not hidden");
        assert!(d.on_close_requested(&prefs).is_none(), "quits");
        let _ = d.update(Message::Tray(tray::Message::Ready(true)));
        assert!(!d.hidden, "the window stays");
        assert!(d.on_close_requested(&prefs).is_some(), "to the tray");
        assert!(d.hidden);
    }

    /// A tray that goes away gives the hidden window back; when it returns it
    /// takes the next close again.
    #[test]
    fn a_tray_that_goes_away_gives_the_window_back() {
        let mut d = Desktop::new();
        d.enabled = true;
        let prefs = UiPrefs {
            close_to_tray: true,
            ..UiPrefs::default()
        };
        let _ = d.update(Message::Tray(tray::Message::Ready(true)));
        assert!(d.on_close_requested(&prefs).is_some());
        assert!(d.hidden);
        let _ = d.update(Message::Tray(tray::Message::Ready(false)));
        assert!(!d.hidden, "shown again");
        assert!(d.on_close_requested(&prefs).is_none());
        let _ = d.update(Message::Tray(tray::Message::Ready(true)));
        assert!(!d.hidden);
        assert!(d.on_close_requested(&prefs).is_some());
    }

    /// X tells a window under the pointer of the focus while it is being
    /// hidden: it stays hidden until it is shown, and has the focus when the
    /// server says so.
    #[test]
    fn a_focus_told_while_hidden_does_not_count() {
        let mut d = Desktop::x11_with_tray();
        let prefs = UiPrefs {
            close_to_tray: true,
            ..UiPrefs::default()
        };
        assert!(d.on_close_requested(&prefs).is_some());
        let _ = d.on_focus_changed(false, &prefs);
        let _ = d.on_focus_changed(true, &prefs);
        assert!(d.hidden && !d.focused);
        assert!(d.focus_answer().is_none(), "nothing to ask while hidden");
        let _ = d.update(Message::Tray(tray::Message::Ready(false)));
        assert!(!d.hidden, "the tray went: shown again");
        assert!(!d.in_use(), "not before the server says so");
        let answer = d.focus_answer().unwrap();
        let (_, r) = d.update(answer.clone());
        assert!(d.in_use() && matches!(r[..], [Request::Focused]));

        // An answer to an earlier question is none.
        let _ = d.on_focus_changed(false, &prefs);
        let _ = d.on_focus_changed(true, &prefs);
        let (_, r) = d.update(answer);
        assert!(!d.in_use() && r.is_empty());
        let _ = d.on_focus_changed(false, &prefs);
        assert!(d.focus_answer().is_none(), "it lost the focus");
    }

    /// Hidden without a word about the focus from the system: the window asks
    /// when it is shown.
    #[test]
    fn a_shown_window_asks_for_its_focus() {
        let mut d = Desktop::x11_with_tray();
        let _ = d.hide_window();
        assert!(!d.in_use());
        let _ = d.show_window();
        assert!(d.focus_answer().is_some());
    }

    /// A focus told of a window that started hidden and was not shown yet
    /// does not count: it is shown when the tray goes away.
    #[tokio::test]
    async fn a_focus_before_the_first_show_does_not_count() {
        let prefs = UiPrefs::default();
        let (mut d, _) = Desktop::hidden_start(None, false, true);
        let _ = d.update(Message::WindowMade);
        let _ = d.on_focus_changed(true, &prefs);
        assert!(d.hidden && !d.in_use());
        let _ = d.update(Message::Tray(tray::Message::Ready(true)));
        let _ = d.on_focus_changed(true, &prefs);
        assert!(d.hidden && !d.in_use());
        let (task, _) = d.update(Message::Tray(tray::Message::Ready(false)));
        assert!(!d.hidden && task.units() > 0, "shown");
        let _ = d.on_focus_changed(false, &prefs);
        let _ = d.on_focus_changed(true, &prefs);
        assert!(d.in_use());
    }

    /// Started minimized without a tray: the first click on a late icon shows
    /// the window.
    #[test]
    fn a_click_on_a_late_icon_shows_a_minimized_window() {
        let mut d = Desktop::x11_with_tray();
        d.start_minimized = true;
        let _ = d.update(Message::Tray(tray::Message::Ready(false)));
        let _ = d.on_focus_changed(true, &UiPrefs::default());
        let _ = d.update(Message::Tray(tray::Message::Ready(true)));
        let (_, r) = d.update(Message::Tray(tray::Message::Activate));
        assert!(!d.hidden && matches!(r[..], [Request::ShowWindow]));
    }

    /// The time is looked at only while an account is without a connection,
    /// the X server asked only while the focus is in doubt, the mouse followed
    /// only while the window has its element.
    #[test]
    fn what_is_listened_to_follows_the_state() {
        use iced::advanced::subscription::into_recipes;
        let count = |d: &Desktop| into_recipes(d.subscription()).len();
        let mut d = Desktop::x11_with_tray();
        let before = count(&d);
        let sid = ServerId("a".into());
        let account = |connected| offline::Account {
            id: &sid,
            name: "Work",
            connected,
        };
        d.follow_connections(&[account(false)]);
        assert_eq!(count(&d), before + 1);
        d.follow_connections(&[account(true)]);
        assert_eq!(count(&d), before);
        d.has_element = true;
        assert_eq!(count(&d), before + 1);
        d.has_element = false;
        assert_eq!(count(&d), before);
        if cfg!(target_os = "linux") {
            d.doubt_focus();
            assert_eq!(count(&d), before + 1);
            d.hidden = true;
            assert_eq!(count(&d), before);
        }
    }

    /// An account that stays without a connection reaches the tray.
    #[test]
    fn the_tray_tells_of_a_lost_connection() {
        rust_i18n::set_locale("en");
        let mut d = Desktop::new();
        let sid = ServerId("a".into());
        let account = |connected| offline::Account {
            id: &sid,
            name: "Work",
            connected,
        };
        d.follow_connections(&[account(false)]);
        let start = std::time::Instant::now();
        assert_eq!(d.tray.state().offline, None);
        for n in 1..=7 {
            let _ = d.update(Message::OfflineTick(start + offline::TICK * n));
        }
        d.follow_connections(&[account(false)]);
        assert_eq!(d.tray.state().offline.as_deref(), Some("No connection"));
        d.follow_connections(&[account(true)]);
        assert_eq!(d.tray.state().offline, None);
    }

    #[test]
    fn tray_status_follows_the_active_server() {
        let mut d = Desktop::new();
        let mut ws = Workspace::new();
        let sid = ServerId("a".into());
        let _ = d.on_state(&[(&sid, &ws)], Some(&sid));
        assert_eq!(d.tray.state().status, None, "not logged in");
        ws.apply_me(
            serde_json::from_value(
                serde_json::json!({"_id": "me", "username": "me", "status": "busy"}),
            )
            .unwrap(),
        );
        let _ = d.on_state(&[(&sid, &ws)], Some(&sid));
        assert_eq!(d.tray.state().status, Some(UserStatus::Busy));
        let _ = d.on_unread_changed(rustket_core::room_list::WorkspaceSignal {
            mentions: 2,
            strongest: Some(rustket_core::room_list::BadgeVariant::Mention),
            rooms: 4,
        });
        assert_eq!((d.tray.state().unread, d.tray.state().mentions), (4, 2));
    }

    /// The Rocket.Chat hook fills the tray with the desktop app's art and
    /// badges the window icon; the Rustket hook restores the plain icon.
    #[test]
    fn rc_unread_hook_and_window_icon() {
        use rustket_core::indicators::RcSignal;
        use rustket_core::room_list::WorkspaceSignal;
        // macOS badges the Dock instead.
        let badged = |a| {
            if cfg!(target_os = "macos") {
                tray::TrayArt::Plain
            } else {
                a
            }
        };
        let mut d = Desktop::new();
        let sig = WorkspaceSignal::default();
        assert_eq!(d.window_art(), tray::TrayArt::Plain);
        let _ = d.on_unread_changed_rc(
            sig,
            RcSignal {
                unread: 4,
                bullet: false,
            },
        );
        assert_eq!(d.tray.state().art, tray::TrayArt::RcCount(4));
        assert_eq!(d.window_art(), badged(tray::TrayArt::RcCount(4)));
        let _ = d.on_unread_changed_rc(
            sig,
            RcSignal {
                unread: 0,
                bullet: true,
            },
        );
        assert_eq!(d.window_art(), badged(tray::TrayArt::RcDot));
        let _ = d.on_unread_changed(sig);
        assert_eq!(d.window_art(), tray::TrayArt::Plain);
        assert_eq!(
            d.tray.state().scheme,
            rustket_core::indicators::IndicatorScheme::Rustket
        );
    }
}
