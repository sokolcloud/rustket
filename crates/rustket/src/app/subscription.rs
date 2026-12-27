//! Custom title bar and subscriptions.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use iced::{Subscription, Task, window};
use rustket_core::config::Theme as ThemePref;

use super::{App, Modal, Screen};
use crate::images;
use crate::message::Message;
use crate::session;
use crate::single_instance;
use crate::url_handler;

/// When text was last typed. Read when an app's view wants the focus; a
/// message for each key would redraw the window once more.
static TYPED: Mutex<Option<Instant>> = Mutex::new(None);

pub(super) fn last_typed() -> Option<Instant> {
    *TYPED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether `event` changes a text that has the focus. Enter does not count:
/// it sends the slash command whose view then takes the focus, and this runs
/// beside the update that handles it.
fn types(event: &iced::Event) -> bool {
    use iced::advanced::input_method::Event as Ime;
    use iced::keyboard::{Event, Key, key::Named};
    match event {
        iced::Event::InputMethod(Ime::Commit(_)) => true,
        // A text being composed; an empty one ends it.
        iced::Event::InputMethod(Ime::Preedit(text, _)) => !text.is_empty(),
        iced::Event::Keyboard(Event::KeyPressed {
            key,
            physical_key,
            modifiers,
            text,
            ..
        }) => match key {
            Key::Named(Named::Backspace | Named::Delete | Named::Space) => true,
            Key::Named(_) => false,
            // Paste and cut; the other chords type nothing. Text with
            // Ctrl+Alt is AltGr.
            Key::Character(_) if modifiers.command() && !modifiers.alt() => key
                .to_latin(*physical_key)
                .is_some_and(|c| matches!(c.to_ascii_lowercase(), 'v' | 'x')),
            _ => text
                .as_ref()
                .is_some_and(|t| t.chars().any(|c| !c.is_control())),
        },
        _ => false,
    }
}

impl App {
    // --- custom title bar ------------------------------------------------------

    /// Whether the app draws its own title bar (with the workspaces) and,
    /// without `native_frame`, the window frame.
    pub fn custom_chrome(&self) -> bool {
        !self.decorated
    }

    /// Applies `UiPrefs::system_title_bar` to the window. iced can only flip
    /// decorations, so the current state is tracked and only a difference
    /// issues a toggle. With `native_frame` (macOS) only the layout changes:
    /// the window keeps its decorations.
    pub(super) fn sync_decorations(&mut self) -> Task<Message> {
        if self.config.ui.system_title_bar == self.decorated {
            return Task::none();
        }
        self.decorated = self.config.ui.system_title_bar;
        if self.native_frame {
            return if self.decorated {
                Task::none()
            } else {
                query_maximized()
            };
        }
        let toggle = window::latest().and_then(window::toggle_decorations);
        if self.decorated {
            return toggle;
        }
        // Maximize changes made under the system frame went unnoticed.
        toggle.chain(query_maximized())
    }

    pub(super) fn on_title_bar(&mut self, m: crate::workspace::titlebar::Message) -> Task<Message> {
        use crate::workspace::titlebar::{Outcome, WindowOp};
        match self.titlebar.update(m, Instant::now()) {
            Outcome::None => Task::none(),
            Outcome::Rail(m) => Task::done(Message::Rail(m)),
            Outcome::QueryMaximized => query_maximized(),
            Outcome::Window(op) => window::latest().and_then(move |id| match op {
                WindowOp::Drag => window::drag(id),
                WindowOp::ToggleMaximize => window::toggle_maximize(id),
                WindowOp::Minimize => window::minimize(id, true),
                WindowOp::Resize(d) => window::drag_resize(id, d),
                WindowOp::Close => Task::done(Message::CloseRequested(id)),
            }),
        }
    }

    // --- subscriptions -----------------------------------------------------------

    pub fn subscription(&self) -> Subscription<Message> {
        let mut subs = Vec::new();
        // No workspace connection before the terms are accepted or while
        // the policy blocks the accounts (they are suspended then too).
        let live = self.accounts_live();
        for s in self.servers.values().filter(|_| live) {
            // A server the policy suspends gets no connection, also while
            // its tear-down is under way.
            if let Some(spec) = s.spec().filter(|_| !self.is_suspended(&s.id)) {
                subs.push(
                    session::subscription(spec)
                        .map(|(sid, generation, lot)| Message::Server(sid, generation, lot)),
                );
            }
            subs.push(crate::e2e::subscription(s));
            for (rid, rv) in &s.rooms {
                subs.push(
                    rv.subscription()
                        .with((s.id.clone(), s.generation, rid.clone()))
                        .map(|((sid, epoch, rid), m)| Message::Room(sid, epoch, rid, m)),
                );
            }
        }
        if let Some(slot) = &self.listener {
            subs.push(single_instance::subscription(slot.clone()).map(Message::DeepLinks));
        }
        // Links and Dock clicks arrive as Apple Events (`macos_events`).
        #[cfg(target_os = "macos")]
        subs.push(crate::os_events::subscription().map(|e| match e {
            crate::os_events::OsEvent::Url(url) => Message::DeepLinks(vec![url]),
            crate::os_events::OsEvent::Reopen => Message::DeepLinks(Vec::new()),
        }));
        if self.config.ui.theme == ThemePref::System {
            subs.push(iced::system::theme_changes().map(Message::SystemTheme));
        }
        subs.push(iced::event::listen_with(
            |event, _status, _id| match event {
                iced::Event::Window(window::Event::Focused) => Some(Message::WindowFocused(true)),
                iced::Event::Window(window::Event::Unfocused) => {
                    Some(Message::WindowFocused(false))
                }
                _ => None,
            },
        ));
        // Every message redraws the window; typing labels are not visible while
        // it is hidden to the tray (expired entries go at the next tick).
        if !self.desktop.hidden
            && self
                .servers
                .values()
                .any(|s| s.workspace.typing().next_expiry().is_some())
        {
            subs.push(iced::time::every(Duration::from_secs(1)).map(|_| Message::Tick));
        }
        #[cfg(feature = "self-update")]
        subs.extend(crate::updater::app::subscription(self));
        // The policy refresh (a read in flight skips a tick).
        if self.policy_refresh {
            subs.push(
                iced::time::every(crate::policy::refresh::POLL_INTERVAL)
                    .map(|_| Message::PolicyPoll),
            );
        }
        // A long-running session expires opened media too, not only startup.
        subs.push(
            iced::time::every(crate::room::timeline::transfer::MEDIA_PURGE_INTERVAL)
                .map(|_| Message::PurgeStaleMedia),
        );
        subs.push(iced::event::listen_with(|event, _status, _id| {
            if types(&event) {
                *TYPED.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
            }
            None
        }));
        // Image misses recorded while drawing a frame are fetched right after it.
        // `listen_with` passes no redraw on.
        subs.push(iced::event::listen_raw(|event, _status, _id| match event {
            iced::Event::Window(window::Event::RedrawRequested(_))
                if images::VIEW_MISSES.swap(false, std::sync::atomic::Ordering::Relaxed) =>
            {
                Some(Message::FlushImages)
            }
            _ => None,
        }));
        subs.push(window::close_requests().map(Message::CloseRequested));
        subs.push(window::resize_events().map(|_| Message::WindowResized));
        if self.custom_chrome() {
            subs.push(
                window::resize_events()
                    .map(|_| Message::TitleBar(crate::workspace::titlebar::Message::Resized)),
            );
        }
        // The title strip under a native frame moves the window too.
        if self.custom_chrome() || self.native_frame {
            subs.push(self.titlebar.subscription().map(Message::TitleBar));
        }
        // Files dropped onto the window go to the active composer.
        subs.push(iced::event::listen_with(
            |event, _status, _id| match event {
                iced::Event::Window(window::Event::FileDropped(path)) => {
                    Some(Message::FileDropped(path))
                }
                _ => None,
            },
        ));
        // App-wide chords, also while a widget captured the key (a focused
        // composer swallows them): `crate::keymap`.
        subs.push(iced::event::listen_with(|event, status, _id| {
            crate::keymap::from_event(&event, status).map(Message::Shortcut)
        }));
        // Tab: focus traversal (modal dialogs keep Tab). F6: regions.
        // Escape: `App::on_escape`. Enter, Left, Right: catch-up; Enter, Up,
        // Down, E: Later. Only keys no widget took.
        subs.push(iced::keyboard::listen().filter_map(|ev| {
            match ev {
                iced::keyboard::Event::KeyPressed {
                    key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Tab),
                    modifiers,
                    ..
                } if !modifiers.command() && !modifiers.alt() => {
                    Some(Message::FocusNext(!modifiers.shift()))
                }
                iced::keyboard::Event::KeyPressed {
                    key: iced::keyboard::Key::Named(iced::keyboard::key::Named::F6),
                    modifiers,
                    ..
                } if !modifiers.command() && !modifiers.alt() => {
                    Some(Message::FocusRegion(!modifiers.shift()))
                }
                iced::keyboard::Event::KeyPressed {
                    key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                    modifiers,
                    repeat,
                    ..
                } => {
                    // A held Escape: the first press closed what it was
                    // for; repeats would walk on through the Esc chain.
                    (modifiers.is_empty() && !repeat).then_some(Message::Escape)
                }
                // Enter / Left / Right: the catch-up view; Enter, Up, Down, E:
                // the Later view (ignored elsewhere).
                iced::keyboard::Event::KeyPressed {
                    key,
                    physical_key,
                    modifiers,
                    repeat: false,
                    ..
                } => crate::inbox::CatchUpKey::of(&key, modifiers)
                    .map(Message::CatchUpKey)
                    .or_else(|| {
                        crate::later::LaterKey::of(&key, physical_key, modifiers)
                            .map(Message::LaterKey)
                    }),
                _ => None,
            }
        }));
        subs.push(self.desktop.subscription().map(Message::Desktop));
        subs.push(self.calls.subscription().map(Message::Calls));
        match &self.screen {
            Screen::Settings(c) => {
                subs.push(c.subscription(!self.desktop.hidden).map(Message::Settings))
            }
            Screen::Account(sid, c) => subs.push(
                c.subscription()
                    .with(sid.clone())
                    .map(|(sid, m)| Message::Account(sid, m)),
            ),
            Screen::Directory(sid, c) => subs.push(
                c.subscription()
                    .with(sid.clone())
                    .map(|(sid, m)| Message::Directory(sid, m)),
            ),
            Screen::Admin(sid, c) => subs.push(
                c.subscription()
                    .with(sid.clone())
                    .map(|(sid, m)| Message::Admin(sid, m)),
            ),
            _ => {}
        }
        // The proxy dialog says what the system has set, which can change.
        if matches!(self.modals.last(), Some(Modal::Proxy(_))) && !self.desktop.hidden {
            let every = crate::screens::settings::PROXY_REFRESH;
            subs.push(iced::time::every(every).map(|_| Message::Noop));
        }
        for m in &self.modals {
            match m {
                Modal::CreateRoom(sid, c) => subs.push(
                    c.subscription()
                        .with(sid.clone())
                        .map(|(sid, m)| Message::CreateRoom(sid, m)),
                ),
                Modal::QuickSwitcher(sid, c) => subs.push(
                    c.subscription()
                        .with(sid.clone())
                        .map(|(sid, m)| Message::QuickSwitcher(sid, m)),
                ),
                _ => {}
            }
        }
        for s in self.servers.values().filter(|_| live) {
            subs.push(
                s.status_menu
                    .subscription()
                    .with(s.id.clone())
                    .map(|(sid, m)| Message::StatusMenu(sid, m)),
            );
        }
        Subscription::batch(subs)
    }
}

/// Reads the window's maximize state into the custom title bar.
pub(super) fn query_maximized() -> Task<Message> {
    use crate::workspace::titlebar::Message as Tm;
    window::latest()
        .and_then(|id| window::is_maximized(id).map(|m| Message::TitleBar(Tm::Maximized(m))))
}

pub(super) fn query_handler_task() -> Task<Message> {
    Task::perform(
        async {
            tokio::task::spawn_blocking(|| {
                let q = url_handler::query();
                (q.current, q.registered, q.check)
            })
            .await
            .unwrap_or_else(|e| (None, false, Err(e.to_string())))
        },
        |(c, reg, check)| Message::HandlerQueried(c, reg, check),
    )
}

#[cfg(test)]
mod tests {
    use super::types;
    use iced::keyboard::{Event, Key, Location, Modifiers, key};

    fn press(key: Key, text: Option<&str>, modifiers: Modifiers) -> iced::Event {
        iced::Event::Keyboard(Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key: key::Physical::Unidentified(key::NativeCode::Unidentified),
            location: Location::Standard,
            modifiers,
            text: text.map(Into::into),
            repeat: false,
        })
    }

    #[test]
    fn only_what_changes_a_text_is_typing() {
        use iced::advanced::input_method::Event as Ime;
        let none = Modifiers::empty();
        let c = |s: &str| Key::Character(s.into());
        let named = |k| press(Key::Named(k), None, none);
        for e in [
            press(c("a"), Some("a"), none),
            press(c("я"), Some("я"), Modifiers::SHIFT),
            press(c("v"), None, Modifiers::COMMAND),
            named(key::Named::Backspace),
            named(key::Named::Space),
            iced::Event::InputMethod(Ime::Commit("字".into())),
            iced::Event::InputMethod(Ime::Preedit("zi".into(), Some(0..2))),
        ] {
            assert!(types(&e), "{e:?}");
        }
        for e in [
            press(c("k"), Some("\u{b}"), Modifiers::COMMAND),
            press(Key::Named(key::Named::Enter), Some("\r"), none),
            named(key::Named::Shift),
            named(key::Named::Escape),
            named(key::Named::Tab),
            named(key::Named::ArrowUp),
            iced::Event::InputMethod(Ime::Opened),
            iced::Event::InputMethod(Ime::Preedit(String::new(), None)),
            iced::Event::Mouse(iced::mouse::Event::CursorLeft),
        ] {
            assert!(!types(&e), "{e:?}");
        }
    }
}
