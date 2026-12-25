//! The window's size and maximized state across restarts (`[window]` of the
//! config). The position is left to the window manager.

use std::path::Path;
use std::time::Duration;

use iced::window::{self, Mode};
use iced::{Point, Size, Task};
use rocketchat::auth::parse_deep_link;
use rustket_core::config::{AppConfig, CONFIG_FILE, WindowGeometry};
use rustket_core::policy::Policy;

use super::App;
use crate::message::Message;
use crate::workspace::titlebar::MIN_WINDOW_SIZE;

/// The window's size before one was saved, in units of the interface zoom.
const DEFAULT_SIZE: Size = Size::new(1280.0, 820.0);
/// The size is read this long after the last resize: by then the window
/// manager has said whether the window is maximized.
const SETTLE: Duration = Duration::from_millis(500);

/// What a window cut to its monitor takes of it at most.
const ROOM: Size = Size::new(0.9, 0.85);
/// Where it is moved to: this part of the monitor from its corner.
const CORNER: f32 = 0.05;
/// Windows and macOS leave the corner of a too large window where it was,
/// which can be off the screen; the primary monitor is at their origin.
const MOVES: bool = cfg!(any(windows, target_os = "macos"));

/// What the window opens with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Opening {
    /// In units of the zoom, as iced takes it.
    pub size: Size,
    pub maximized: bool,
    /// It is not shown before the tray has answered: a start into the tray.
    pub hidden: bool,
}

/// Whether the program starts minimized: into the tray where there is one.
/// Pending terms and a blocked policy keep the window on screen: they block
/// everything else that would tell the user Rustket is waiting. So does one of
/// `links` that Rustket takes: the person clicked it and waits for its room.
/// (macOS hands links over later, to the running program.)
pub(super) fn starts_minimized(config: &AppConfig, policy: &Policy, links: &[String]) -> bool {
    policy.apply(&config.ui).start_minimized
        && !links.iter().any(|l| parse_deep_link(l).is_some())
        && !crate::legal::terms_pending(config)
        && !policy.is_blocked()
}

/// The saved window, read without side effects like
/// `titlebar::saved_system_title_bar`; any error yields the default.
pub fn saved(dir: Option<&Path>, policy: &Policy, links: &[String]) -> Opening {
    let config = dir
        .and_then(|d| std::fs::read_to_string(d.join(CONFIG_FILE)).ok())
        .and_then(|text| AppConfig::parse(&text).ok())
        .unwrap_or_default();
    opening(&config, policy, links, crate::desktop::wayland_session())
}

/// `wayland`: a window cannot be hidden, it is minimized instead.
fn opening(config: &AppConfig, policy: &Policy, links: &[String], wayland: bool) -> Opening {
    let zoom = policy.apply(&config.ui).zoom;
    let g = config.window;
    Opening {
        size: g.map_or(DEFAULT_SIZE, |g| Plain::of(g, zoom).size),
        maximized: g.is_some_and(|g| g.maximized),
        hidden: !wayland && starts_minimized(config, policy, links),
    }
}

/// The size of a window that is not maximized, in units of the zoom.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plain {
    size: Size,
    zoom: f32,
}

/// The window as it was seen last, or is saved.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Kept {
    /// The size it has, or goes back to.
    plain: Plain,
    maximized: bool,
}

pub(super) fn kept(config: &AppConfig) -> Option<Kept> {
    let g = config.window?;
    Some(Kept {
        plain: Plain::of(g, config.ui.zoom),
        maximized: g.maximized,
    })
}

impl Kept {
    /// The size a maximized window goes back to.
    pub fn maximized(self) -> Option<Plain> {
        self.maximized.then_some(self.plain)
    }

    /// Runs `show` on a window that was not on screen yet and finishes it
    /// ([`Self::finish`]).
    pub fn show_first<T: Send + 'static>(self, show: Task<T>, x11: bool) -> Task<T> {
        match self.maximized() {
            _ if !x11 => show.chain(self.finish()),
            Some(plain) => plain.show_maximized(show),
            None => self.plain.show_cut(show),
        }
    }

    /// Finishes what the window's settings could not do: a window larger than
    /// its monitor is cut to it, and a maximized one is maximized again, since
    /// on X11 the request of the settings goes out before the window is mapped
    /// and is lost. Elsewhere the window is maximized already and winit does
    /// nothing.
    fn finish<T: Send + 'static>(self) -> Task<T> {
        let Self { plain, maximized } = self;
        window::latest().and_then(move |id| {
            // The saved size counts, not the window's: the window manager may
            // have cut that to the whole monitor.
            let fit = window::monitor_size(id).then(move |monitor| {
                if monitor.and_then(|m| plain.cut(m)).is_none() {
                    return Task::none();
                }
                window::is_maximized(id).then(move |maximized| {
                    if maximized {
                        // The size it goes back to.
                        window::maximize(id, false).chain(plain.fit(id, MOVES))
                    } else {
                        plain.fit(id, MOVES)
                    }
                })
            });
            if maximized {
                fit.chain(window::maximize(id, true))
            } else {
                fit
            }
        })
    }
}

impl Plain {
    fn of(g: WindowGeometry, zoom: f32) -> Self {
        let size = Size::new(g.width as f32 / zoom, g.height as f32 / zoom);
        Self { size, zoom }.at_least_min()
    }

    /// The smallest size of the window does not know the zoom (iced hands
    /// `min_size` on without it).
    fn at_least_min(self) -> Self {
        let size = Size::new(
            self.size.width.max(MIN_WINDOW_SIZE.width / self.zoom),
            self.size.height.max(MIN_WINDOW_SIZE.height / self.zoom),
        );
        Self { size, ..self }
    }

    /// Cut to the monitor, with room left for a taskbar, a Dock or a menu
    /// bar; none when it fits.
    fn cut(self, monitor: Size) -> Option<Self> {
        let Size { width, height } = self.size;
        if width < monitor.width + 1.0 && height < monitor.height + 1.0 {
            return None;
        }
        let size = Size::new(
            width.min(monitor.width * ROOM.width),
            height.min(monitor.height * ROOM.height),
        );
        Some(Self { size, ..self }.at_least_min())
    }

    /// Runs `show` on a window that is cut to its monitor while it is hidden:
    /// a window manager maximizes by itself one that is as large as the
    /// monitor when it comes on screen. Until then the monitor is a guess: one
    /// that came up on another gets the size that this one takes.
    fn show_cut<T: Send + 'static>(self, show: Task<T>) -> Task<T> {
        let mut show = Some(show);
        window::latest()
            .and_then(move |id| {
                window::monitor_size(id).then(move |monitor| {
                    let Some(plain) = monitor.and_then(|m| self.cut(m)) else {
                        return Task::done(self);
                    };
                    window::resize(id, plain.size).chain(Task::done(plain))
                })
            })
            .then(move |given| {
                let show = show.take().unwrap_or_else(Task::none);
                show.chain(window::latest().and_then(move |id| {
                    window::monitor_size(id).then(move |monitor| {
                        let plain = monitor.map_or(given, |m| self.cut(m).unwrap_or(self));
                        if plain == given {
                            return Task::none();
                        }
                        window::is_maximized(id).then(move |maximized| {
                            let resize = window::resize(id, plain.size);
                            if maximized {
                                window::maximize(id, false).chain(resize)
                            } else {
                                resize
                            }
                        })
                    })
                }))
            })
    }

    /// Runs `show` and maximizes the window, which goes back to this size. It
    /// gets the size while it is hidden: a window manager may maximize a
    /// window as large as the monitor by itself and then take no size.
    pub fn show_maximized<T: Send + 'static>(self, show: Task<T>) -> Task<T> {
        let resize = window::latest().and_then(move |id| {
            window::monitor_size(id).then(move |monitor| {
                let plain = monitor.and_then(|m| self.cut(m)).unwrap_or(self);
                window::resize(id, plain.size)
            })
        });
        let maximize = window::latest().and_then(|id| window::maximize(id, true));
        resize.chain(show).chain(maximize)
    }

    /// Cuts the window to its monitor. `moved`: it goes to the corner of the
    /// primary monitor too and is cut to that one.
    fn fit<T: Send + 'static>(self, id: window::Id, moved: bool) -> Task<T> {
        window::monitor_size(id).and_then(move |monitor| {
            let Some(plain) = self.cut(monitor) else {
                return Task::none();
            };
            let resize = window::resize(id, plain.size);
            if !moved {
                return resize;
            }
            let placed = window::monitor_size(id).and_then(move |monitor: Size| {
                let resize = plain
                    .cut(monitor)
                    .map_or_else(Task::none, |p| window::resize(id, p.size));
                // A position does not know the zoom.
                let corner = Point::new(
                    monitor.width * CORNER * plain.zoom,
                    monitor.height * CORNER * plain.zoom,
                );
                resize.chain(window::move_to(id, corner))
            });
            resize
                .chain(window::move_to(id, Point::ORIGIN))
                .chain(placed)
        })
    }
}

/// The window is exactly as large as the monitor.
fn covers(size: Size, monitor: Size) -> bool {
    (size.width - monitor.width).abs() < 1.0 && (size.height - monitor.height).abs() < 1.0
}

/// `old` after the window was seen with `size` (in units of `zoom`). The
/// config holds sizes without the zoom, which can change while the window
/// stays as it is. A maximized window keeps the size it goes back to; a
/// minimized one can have none and changes nothing.
fn seen(
    old: Option<WindowGeometry>,
    size: Size,
    zoom: f32,
    maximized: bool,
) -> Option<WindowGeometry> {
    let px = |side: f32| (side * zoom).round() as u32;
    if px(size.width) == 0 || px(size.height) == 0 {
        return old;
    }
    let mut g = old.unwrap_or(WindowGeometry {
        width: px(DEFAULT_SIZE.width),
        height: px(DEFAULT_SIZE.height),
        ..WindowGeometry::default()
    });
    g.maximized = maximized;
    if !maximized {
        g.width = px(size.width);
        g.height = px(size.height);
    }
    Some(g)
}

impl App {
    /// Finishes the window ([`Kept::finish`]). A Wayland compositor decides
    /// the size itself and takes the settings' request.
    pub(super) fn open_as_saved(&self) -> Task<Message> {
        match kept(&self.config) {
            Some(kept) if !self.desktop.wayland => kept.finish(),
            _ => Task::none(),
        }
    }

    pub(super) fn on_window_resized(&mut self) -> Task<Message> {
        self.window_stamp += 1;
        let stamp = self.window_stamp;
        Task::perform(tokio::time::sleep(SETTLE), move |()| {
            Message::WindowSettled(stamp)
        })
    }

    /// Reads the window unless it was resized again. A full-screen or
    /// hidden one is not looked at, nor a plain one as large as the monitor:
    /// on X11 the window manager's full screen is not known as one.
    pub(super) fn on_window_settled(&self, stamp: u64) -> Task<Message> {
        if stamp != self.window_stamp {
            return Task::none();
        }
        window::latest().and_then(|id| {
            window::mode(id).then(move |mode| {
                if mode != Mode::Windowed {
                    return Task::none();
                }
                window::size(id).then(move |size| {
                    window::is_maximized(id).then(move |max| {
                        window::monitor_size(id).then(move |monitor| {
                            if !max && monitor.is_some_and(|m| covers(size, m)) {
                                return Task::none();
                            }
                            Task::done(Message::WindowSeen(size, max))
                        })
                    })
                })
            })
        })
    }

    pub(super) fn on_window_seen(&mut self, size: Size, maximized: bool) -> Task<Message> {
        let now = seen(self.config.window, size, self.config.ui.zoom, maximized);
        if now == self.config.window {
            return Task::none();
        }
        self.config.window = now;
        self.save_config_unasked()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use futures::StreamExt as _;
    use iced_runtime::Action;
    use iced_runtime::window::Action as Ask;

    use super::*;
    use crate::app::{Flags, SecretsMode};
    use crate::desktop::{Desktop, Message as Told, tray};

    fn app(dir: &Path) -> App {
        let (app, _) = App::new(Flags {
            config_dir: Some(dir.to_owned()),
            secrets: SecretsMode::Memory,
            open_urls: false,
            ..Flags::default()
        });
        app
    }

    /// A window as the window system has it.
    struct Fake {
        mode: Mode,
        size: Size,
        maximized: bool,
        monitor: Option<Size>,
        /// The monitor it comes up on, where that is another one.
        shown_on: Option<Size>,
        /// What it was asked to become, in order.
        asked: Vec<Asked>,
    }

    #[derive(Debug, Clone, PartialEq)]
    enum Asked {
        Size(Size),
        Maximized(bool),
        Shown,
        Hidden,
        Minimized,
        At(Point),
    }

    const MONITOR: Size = Size::new(1920.0, 1080.0);

    impl Fake {
        fn new(mode: Mode, size: Size, maximized: bool) -> Self {
            Self {
                mode,
                size,
                maximized,
                monitor: Some(MONITOR),
                shown_on: None,
                asked: Vec::new(),
            }
        }

        /// What `task` brings while this window answers.
        async fn answer(&mut self, task: Task<Message>) -> Vec<Message> {
            let Some(mut actions) = iced_runtime::task::into_stream(task) else {
                return Vec::new();
            };
            let id = window::Id::unique();
            let mut out = Vec::new();
            while let Some(a) = actions.next().await {
                let Action::Window(ask) = a else {
                    if let Action::Output(m) = a {
                        out.push(m);
                    }
                    continue;
                };
                match ask {
                    Ask::GetLatest(c) => drop(c.send(Some(id))),
                    Ask::GetMode(_, c) => drop(c.send(self.mode)),
                    Ask::GetSize(_, c) => drop(c.send(self.size)),
                    Ask::GetMaximized(_, c) => drop(c.send(self.maximized)),
                    Ask::GetMonitorSize(_, c) => drop(c.send(self.monitor)),
                    Ask::Resize(_, size) => {
                        self.size = size;
                        self.asked.push(Asked::Size(size));
                    }
                    Ask::Maximize(_, maximized) => {
                        self.maximized = maximized;
                        self.asked.push(Asked::Maximized(maximized));
                    }
                    Ask::Move(_, at) => self.asked.push(Asked::At(at)),
                    Ask::SetMode(_, mode) => {
                        self.mode = mode;
                        self.asked.push(if mode == Mode::Hidden {
                            Asked::Hidden
                        } else {
                            self.monitor = self.shown_on.or(self.monitor);
                            Asked::Shown
                        });
                    }
                    Ask::Minimize(_, true) => self.asked.push(Asked::Minimized),
                    _ => {}
                }
            }
            out
        }
    }

    /// Resizes the window of `app` to `size` and lets it settle.
    async fn resize(app: &mut App, mode: Mode, size: Size, maximized: bool) {
        let mut window = Fake::new(mode, size, maximized);
        let mut messages = vec![Message::WindowResized];
        while let Some(m) = messages.pop() {
            let task = app.update(m);
            let out = window.answer(task).await;
            messages.extend(
                out.into_iter()
                    .filter(|m| matches!(m, Message::WindowSettled(_) | Message::WindowSeen(..))),
            );
        }
    }

    /// Saves a window of `size` and starts the program on it.
    fn app_with(dir: &Path, size: (u32, u32), maximized: bool) -> App {
        let mut c = AppConfig::default();
        c.window = Some(WindowGeometry {
            width: size.0,
            height: size.1,
            maximized,
            ..WindowGeometry::default()
        });
        c.save(dir).unwrap();
        app(dir)
    }

    /// The size a window was given is the one it opens with next time; a
    /// maximized one opens so and keeps the size it goes back to.
    #[tokio::test(start_paused = true)]
    async fn the_size_of_the_window_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let policy = Policy::default();
        let opens = || saved(Some(dir.path()), &policy, &[]);
        AppConfig::default().save(dir.path()).unwrap();
        let mut app = app(dir.path());
        assert_eq!(opens().size, DEFAULT_SIZE);

        let size = Size::new(1000.0, 700.0);
        resize(&mut app, Mode::Windowed, size, false).await;
        app.flush_config();
        let opening = |maximized| Opening {
            size,
            maximized,
            hidden: false,
        };
        assert_eq!(opens(), opening(false));

        let screen = MONITOR;
        resize(&mut app, Mode::Windowed, screen, true).await;
        app.flush_config();
        assert_eq!(opens(), opening(true));

        // Neither the full screen, also one the window manager made and iced
        // does not know of, nor hidden, nor minimized.
        let kept = app.config.window;
        resize(&mut app, Mode::Fullscreen, screen, false).await;
        resize(&mut app, Mode::Windowed, screen, false).await;
        resize(&mut app, Mode::Hidden, size, false).await;
        resize(&mut app, Mode::Windowed, Size::ZERO, false).await;
        assert_eq!(app.config.window, kept);
    }

    /// Only the last of several resizes is read.
    #[tokio::test]
    async fn a_window_still_being_resized_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        let _ = app.on_window_resized();
        let _ = app.on_window_resized();
        assert_eq!(app.on_window_settled(1).units(), 0);
        assert!(app.on_window_settled(2).units() > 0);
    }

    /// The zoom changes what is in the window, not the window.
    #[test]
    fn a_changed_zoom_does_not_change_the_window() {
        let g = seen(None, Size::new(1000.0, 700.0), 1.5, false).unwrap();
        assert_eq!((g.width, g.height), (1500, 1050));
        let dir = tempfile::tempdir().unwrap();
        let mut c = AppConfig::default();
        c.window = Some(g);
        c.ui.zoom = 1.25;
        c.save(dir.path()).unwrap();
        let opens = saved(Some(dir.path()), &Policy::default(), &[]);
        assert_eq!(opens.size, Size::new(1200.0, 840.0));
        // Never below what the title bar needs, which the zoom does not change.
        c.window = Some(WindowGeometry {
            width: 10,
            height: 10,
            ..g
        });
        c.save(dir.path()).unwrap();
        let opens = saved(Some(dir.path()), &Policy::default(), &[]);
        assert_eq!(opens.size, Size::new(480.0 / 1.25, 400.0 / 1.25));
    }

    /// The first request can be lost (X11): a window saved maximized is
    /// maximized again once it is open, any other is left alone.
    #[tokio::test]
    async fn a_saved_maximized_window_is_maximized_once_it_is_open() {
        let dir = tempfile::tempdir().unwrap();
        let opened = Size::new(1000.0, 700.0);
        for (maximized, asked) in [(true, vec![Asked::Maximized(true)]), (false, vec![])] {
            let app = app_with(dir.path(), (1000, 700), maximized);
            let mut window = Fake::new(Mode::Windowed, opened, false);
            let _ = window.answer(app.open_as_saved()).await;
            assert_eq!(window.asked, asked);
        }
    }

    /// The start itself does it.
    #[tokio::test]
    async fn the_start_finishes_the_window() {
        let dir = tempfile::tempdir().unwrap();
        drop(app_with(dir.path(), (1000, 700), true));
        let (_app, start) = App::new(Flags {
            config_dir: Some(dir.path().to_owned()),
            secrets: SecretsMode::Memory,
            open_urls: false,
            ..Flags::default()
        });
        let mut window = Fake::new(Mode::Windowed, Size::new(1000.0, 700.0), false);
        let limit = std::time::Duration::from_secs(20);
        let _ = tokio::time::timeout(limit, window.answer(start)).await;
        assert_eq!(window.asked, [Asked::Maximized(true)]);
    }

    /// A window saved on a larger monitor is cut to this one, before it is
    /// maximized; without a known monitor it stays.
    #[tokio::test]
    async fn a_window_is_no_larger_than_its_monitor() {
        let dir = tempfile::tempdir().unwrap();
        let large = Size::new(3800.0, 700.0);
        let cut = || Asked::Size(Size::new(1728.0, 700.0));
        let max = Asked::Maximized;
        for (saved_max, opened, monitor, asked) in [
            (false, false, Some(MONITOR), vec![cut()]),
            (true, false, Some(MONITOR), vec![cut(), max(true)]),
            // Already maximized: the size it goes back to is cut.
            (
                true,
                true,
                Some(MONITOR),
                vec![max(false), cut(), max(true)],
            ),
            (false, false, None, vec![]),
        ] {
            let app = app_with(dir.path(), (3800, 700), saved_max);
            // The window manager may have cut it to the whole monitor.
            for size in [large, MONITOR] {
                let mut window = Fake::new(Mode::Windowed, size, opened);
                window.monitor = monitor;
                let _ = window.answer(app.open_as_saved()).await;
                // Where it is moved as well: the test below.
                window.asked.retain(|a| !matches!(a, Asked::At(_)));
                assert_eq!(window.asked, asked);
            }
        }
    }

    /// A taskbar, a Dock or a menu bar hides nothing of a window that was
    /// cut, at any zoom.
    #[tokio::test]
    async fn a_cut_window_leaves_room_on_its_monitor() {
        let id = window::Id::unique();
        let g = WindowGeometry {
            width: 3800,
            height: 2000,
            ..WindowGeometry::default()
        };
        for zoom in [1.0, 2.0] {
            // iced gives the sizes in units of the zoom, takes a position
            // without it.
            let of = |w: f32, h: f32| Asked::Size(Size::new(w / zoom, h / zoom));
            let mut window = Fake::new(Mode::Windowed, Size::ZERO, false);
            window.monitor = Some(Size::new(1920.0 / zoom, 1080.0 / zoom));
            let _ = window.answer(Plain::of(g, zoom).fit(id, false)).await;
            assert_eq!(window.asked, [of(1728.0, 918.0)]);

            window.asked.clear();
            let _ = window.answer(Plain::of(g, zoom).fit(id, true)).await;
            let at = |x, y| Asked::At(Point::new(x, y));
            assert_eq!(
                window.asked,
                [of(1728.0, 918.0), at(0.0, 0.0), at(96.0, 54.0)]
            );

            // Never below the smallest size.
            window.asked.clear();
            window.monitor = Some(Size::new(500.0 / zoom, 420.0 / zoom));
            let _ = window.answer(Plain::of(g, zoom).fit(id, false)).await;
            assert_eq!(window.asked, [of(480.0, 400.0)]);
        }
    }

    /// The compositor of a Wayland session decides the size.
    #[tokio::test]
    async fn a_window_on_wayland_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        for (maximized, size) in [(true, MONITOR), (false, Size::new(3800.0, 2000.0))] {
            let mut app = app_with(dir.path(), (3800, 2000), maximized);
            app.desktop.wayland = true;
            let mut window = Fake::new(Mode::Windowed, size, maximized);
            let _ = window.answer(app.open_as_saved()).await;
            assert_eq!(window.asked, []);
        }
    }

    /// An X11 window manager forgets that a hidden window was maximized, and
    /// the size it goes back to.
    #[tokio::test]
    async fn a_window_shown_again_is_maximized_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_with(dir.path(), (1000, 700), true);
        assert!(app.desktop.kept.is_some_and(|k| k.maximized));
        let plain = Asked::Size(Size::new(1000.0, 700.0));
        for (hidden, maximized, asked) in [
            (
                true,
                true,
                vec![plain, Asked::Shown, Asked::Maximized(true)],
            ),
            (true, false, vec![Asked::Shown]),
            (false, true, vec![Asked::Shown]),
        ] {
            app.desktop = crate::desktop::Desktop::x11_with_tray();
            app.desktop.hidden = hidden;
            let size = if maximized {
                MONITOR
            } else {
                Size::new(1000.0, 700.0)
            };
            let _ = app.update(Message::WindowSeen(size, maximized));
            let mut window = Fake::new(Mode::Hidden, MONITOR, false);
            let show = app.desktop.show_window().map(Message::Desktop);
            let _ = window.answer(show).await;
            assert_eq!(window.asked, asked);
        }
    }

    /// A start into the tray does not show the window, but for what the
    /// person has to see first; on Wayland a window cannot be hidden.
    #[test]
    fn a_start_into_the_tray_opens_hidden() {
        let config = |minimized| {
            let mut c = AppConfig::default();
            crate::legal::accept_terms(&mut c);
            c.ui.start_minimized = minimized;
            c
        };
        let policy = Policy::default();
        assert!(opening(&config(true), &policy, &[], false).hidden);
        assert!(!opening(&config(true), &policy, &[], true).hidden);
        assert!(!opening(&config(false), &policy, &[], false).hidden);
        let mut pending = config(true);
        pending.accepted_terms = Default::default();
        assert!(!opening(&pending, &policy, &[], false).hidden);
        // Nor a start by a link: the person waits for its room.
        let started_by = |link: &str| opening(&config(true), &policy, &[link.to_owned()], false);
        for link in [
            "rocketchat://room?host=chat.test&rid=R1&path=channel/general",
            "https://go.rocket.chat/room?host=chat.test&rid=R1&path=channel/general",
        ] {
            assert!(!started_by(link).hidden, "{link}");
        }
        for other in ["", "notes.txt", "https://example.com/some/path"] {
            assert!(started_by(other).hidden, "{other:?}");
        }
        // Not a config that cannot be read either.
        assert!(!saved(None, &policy, &[]).hidden);
    }

    /// Runs `messages` and what they bring on `desktop`, whose window does
    /// what it is told.
    async fn tell(
        desktop: &mut Desktop,
        window: &mut Fake,
        messages: impl IntoIterator<Item = Told>,
    ) {
        for m in messages {
            let (task, asks) = desktop.update(m);
            let _ = window.answer(task.map(Message::Desktop)).await;
            for r in asks {
                assert!(matches!(r, crate::desktop::Request::ShowWindow));
                let show = desktop.show_window().map(Message::Desktop);
                let _ = window.answer(show).await;
            }
        }
    }

    /// A window that starts hidden comes on screen as it was saved: when
    /// something shows it, before or after the tray answered, or even before
    /// it exists; minimized when there is no tray or no answer of it.
    #[tokio::test]
    async fn a_window_that_started_hidden_is_shown_as_it_was_saved() {
        use tray::Message::{Activate, Ready};
        let tray = |m| Told::Tray(m);
        let made = || Told::WindowMade;
        let size = Size::new(1000.0, 700.0);
        let max = Asked::Maximized;
        let kept = |width: f32, maximized| Kept {
            plain: Plain {
                size: Size::new(width, 700.0),
                zoom: 1.0,
            },
            maximized,
        };
        let raised = [
            vec![made(), tray(Ready(true)), tray(Activate)],
            vec![made(), tray(Activate), tray(Ready(true))],
            vec![tray(Activate), made(), tray(Ready(true))],
            vec![tray(Ready(true)), tray(Activate), made()],
            vec![made(), tray(Activate), tray(Ready(false)), Told::TrayWaited],
        ];
        let minimized = [
            vec![made(), tray(Ready(false))],
            vec![tray(Ready(false)), made(), Told::TrayWaited],
            vec![made(), Told::TrayWaited, tray(Ready(false))],
            vec![made(), Told::TrayWaited, tray(Ready(true))],
        ];
        let cut = || Asked::Size(Size::new(1728.0, 700.0));
        for (x11, saved, asked) in [
            (true, None, vec![Asked::Shown]),
            (true, Some(kept(1000.0, false)), vec![Asked::Shown]),
            (
                true,
                Some(kept(1000.0, true)),
                vec![Asked::Size(size), Asked::Shown, max(true)],
            ),
            (
                false,
                Some(kept(1000.0, true)),
                vec![Asked::Shown, max(true)],
            ),
            (true, Some(kept(3800.0, false)), vec![cut(), Asked::Shown]),
            (false, Some(kept(3800.0, false)), vec![Asked::Shown, cut()]),
        ] {
            let ways = raised.iter().map(|w| (w, false));
            for (way, small) in ways.chain(minimized.iter().map(|w| (w, true))) {
                let (mut d, _) = Desktop::hidden_start(saved, x11, true);
                let mut window = Fake::new(Mode::Hidden, size, false);
                tell(&mut d, &mut window, way.iter().cloned()).await;
                window.asked.retain(|a| !matches!(a, Asked::At(_)));
                let mut asked = asked.clone();
                asked.extend(small.then_some(Asked::Minimized));
                window.asked.dedup_by(|a, b| a == b && *a == Asked::Shown);
                assert_eq!(window.asked, asked, "{way:?} x11 {x11}");
                assert!(!d.hidden, "{way:?}");
            }
        }
    }

    /// The monitor of a hidden window is a guess: the size is cut to the one
    /// it comes up on, and not cut where it fits.
    #[tokio::test]
    async fn a_window_is_cut_to_the_monitor_it_comes_up_on() {
        let size = Size::new(2000.0, 900.0);
        let kept = Kept {
            plain: Plain { size, zoom: 1.0 },
            maximized: false,
        };
        let cut = |m: Size| {
            Size::new(
                m.width * ROOM.width,
                size.height.min(m.height * ROOM.height),
            )
        };
        let small = Size::new(1280.0, 800.0);
        for (shown_on, then) in [
            (MONITOR, None),
            (Size::new(2560.0, 1440.0), Some(size)),
            (small, Some(cut(small))),
        ] {
            let mut window = Fake::new(Mode::Hidden, size, false);
            window.shown_on = Some(shown_on);
            let show = kept.show_first(crate::desktop::window::show(), true);
            let _ = window.answer(show).await;
            window.asked.dedup();
            let mut asked = vec![Asked::Size(Size::new(1728.0, 900.0)), Asked::Shown];
            asked.extend(then.map(Asked::Size));
            assert_eq!(window.asked, asked, "{shown_on:?}");
        }
    }

    /// With a tray the window stays hidden and is never touched; the next
    /// close hides it as any other.
    #[tokio::test]
    async fn a_start_into_the_tray_never_shows_the_window() {
        let ready = || Told::Tray(tray::Message::Ready(true));
        for way in [
            [Told::WindowMade, ready(), Told::TrayWaited],
            [ready(), Told::WindowMade, Told::TrayWaited],
        ] {
            let (mut d, _) = Desktop::hidden_start(None, true, true);
            assert!(d.hidden && !d.in_use(), "from the first moment");
            let mut window = Fake::new(Mode::Hidden, MONITOR, false);
            tell(&mut d, &mut window, way).await;
            assert_eq!(window.asked, []);
            assert!(d.hidden && !d.in_use());
            tell(
                &mut d,
                &mut window,
                [Told::Tray(tray::Message::Activate), ready()],
            )
            .await;
            assert_eq!(window.asked, [Asked::Shown]);
            let prefs = rustket_core::config::UiPrefs {
                close_to_tray: true,
                ..Default::default()
            };
            let hide = d.on_close_requested(&prefs).unwrap();
            let _ = window.answer(hide.map(Message::Desktop)).await;
            assert_eq!(window.asked, [Asked::Shown, Asked::Hidden]);
        }
    }

    /// The first task of the program says that the window exists, and later
    /// that the tray had its time: a window nobody can bring back is not
    /// left hidden. One hidden for nothing is shown at once.
    #[tokio::test(start_paused = true)]
    async fn a_hidden_window_does_not_wait_for_ever() {
        for (minimized, asked) in [
            (true, vec![Asked::Shown, Asked::Minimized]),
            (false, vec![Asked::Shown]),
        ] {
            let (mut d, first) = Desktop::hidden_start(None, true, minimized);
            let mut window = Fake::new(Mode::Hidden, MONITOR, false);
            let told = window.answer(first.map(Message::Desktop)).await;
            assert_eq!(told.len(), 2);
            for m in told {
                let Message::Desktop(m) = m else {
                    panic!("{m:?}");
                };
                tell(&mut d, &mut window, [m]).await;
            }
            assert_eq!(window.asked, asked);
        }
    }

    fn aside(dir: &Path) -> Vec<String> {
        let name = |f: &std::fs::DirEntry| f.file_name().to_string_lossy().into_owned();
        std::fs::read_dir(dir)
            .unwrap()
            .map(|f| f.unwrap())
            .filter(|f| name(f).starts_with("config.toml.broken-"))
            .map(|f| std::fs::read_to_string(f.path()).unwrap())
            .collect()
    }

    /// A config that was not read, whether it could not be or came later, is
    /// not replaced because the window was resized; what a person does moves
    /// it aside, and the size of the window is saved with that.
    #[tokio::test(start_paused = true)]
    async fn a_resize_does_not_replace_a_config_that_was_not_read() {
        for unreadable in [true, false] {
            let home = tempfile::tempdir().unwrap();
            let dir = home.path().join("later");
            let file = dir.join(CONFIG_FILE);
            if unreadable {
                // Reading a directory fails on every system.
                std::fs::create_dir_all(&file).unwrap();
            }
            let mut app = app(&dir);
            if unreadable {
                std::fs::remove_dir(&file).unwrap();
            } else {
                std::fs::create_dir_all(&dir).unwrap();
            }
            std::fs::write(&file, "kept").unwrap();
            let size = Size::new(1000.0, 700.0);
            resize(&mut app, Mode::Windowed, size, false).await;
            app.flush_config();
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "kept");
            let _ = app.save_config();
            app.flush_config();
            assert_eq!(saved(Some(&dir), &Policy::default(), &[]).size, size);
            assert_eq!(aside(&dir), ["kept"]);
        }
    }

    /// The first start: nothing is written before the person accepts the
    /// terms, then the size the window has by now is.
    #[tokio::test(start_paused = true)]
    async fn the_first_save_holds_the_size_of_the_window() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        let size = Size::new(1000.0, 700.0);
        resize(&mut app, Mode::Windowed, size, false).await;
        app.flush_config();
        assert!(AppConfig::never_saved(dir.path()));
        let accept = crate::screens::terms::Message::Accept;
        let _ = app.update(Message::Terms(accept));
        app.flush_config();
        assert_eq!(saved(Some(dir.path()), &Policy::default(), &[]).size, size);
        assert!(!rustket_core::legal::terms_pending(
            &AppConfig::load(dir.path()).unwrap()
        ));
        assert!(aside(dir.path()).is_empty());
    }

    /// A broken config is kept under another name, so the size is saved.
    #[tokio::test(start_paused = true)]
    async fn a_config_moved_aside_does_not_stop_the_save() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), "not = [toml").unwrap();
        let mut app = app(dir.path());
        let size = Size::new(1000.0, 700.0);
        resize(&mut app, Mode::Windowed, size, false).await;
        app.flush_config();
        assert_eq!(saved(Some(dir.path()), &Policy::default(), &[]).size, size);
        assert_eq!(aside(dir.path()), ["not = [toml"]);
    }

    /// The app listens to the resizes of its window.
    #[tokio::test(start_paused = true)]
    async fn a_resize_of_the_window_reaches_the_app() {
        use futures::FutureExt as _;
        use iced::advanced::subscription::{Event, into_recipes};

        let dir = tempfile::tempdir().unwrap();
        let app = app(dir.path());
        let mut seen = 0;
        for recipe in into_recipes(app.subscription()) {
            let event = Event::Interaction {
                window: window::Id::unique(),
                event: iced::Event::Window(window::Event::Resized(MONITOR)),
                status: iced::event::Status::Ignored,
            };
            let mut messages = recipe.stream(futures::stream::iter([event]).boxed());
            while let Some(Some(m)) = messages.next().now_or_never() {
                seen += usize::from(matches!(m, Message::WindowResized));
            }
        }
        assert_eq!(seen, 1);
    }
}
