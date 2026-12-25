//! Window operations on the (single) main window: show/raise, hide to the
//! tray, minimize.

use iced::Task;
use iced::window::{self, Mode};

/// Shows, un-minimizes and focuses the window.
pub fn show<T: Send + 'static>() -> Task<T> {
    window::latest().then(|id| match id {
        Some(id) => window::set_mode(id, Mode::Windowed)
            .chain(window::minimize(id, false))
            .chain(window::gain_focus(id)),
        None => Task::none(),
    })
}

/// Shows the window without raising it.
pub fn reveal<T: Send + 'static>() -> Task<T> {
    window::latest().then(|id| match id {
        Some(id) => window::set_mode(id, Mode::Windowed),
        None => Task::none(),
    })
}

/// Hides the window (it lives on in the tray).
pub fn hide<T: Send + 'static>() -> Task<T> {
    window::latest().then(|id| match id {
        Some(id) => window::set_mode(id, Mode::Hidden),
        None => Task::none(),
    })
}

/// Minimizes the window (start minimized without a tray).
pub fn minimize<T: Send + 'static>() -> Task<T> {
    window::latest().then(|id| match id {
        Some(id) => window::minimize(id, true),
        None => Task::none(),
    })
}

/// Hides the window when it was just minimized (minimize to tray). The
/// output says whether it was hidden.
pub fn hide_if_minimized() -> Task<bool> {
    window::latest().then(|id| match id {
        Some(id) => window::is_minimized(id).then(move |m| {
            if m == Some(true) {
                window::set_mode::<bool>(id, Mode::Hidden).chain(Task::done(true))
            } else {
                Task::done(false)
            }
        }),
        None => Task::done(false),
    })
}

/// The window's id in the window system.
pub fn raw_id() -> Task<u64> {
    window::latest().then(|id| match id {
        Some(id) => window::raw_id::<u64>(id),
        None => Task::none(),
    })
}

/// Sets the window icon.
pub fn set_icon<T: Send + 'static>(icon: iced::window::Icon) -> Task<T> {
    window::latest().then(move |id| match id {
        Some(id) => window::set_icon(id, icon.clone()),
        None => Task::none(),
    })
}
