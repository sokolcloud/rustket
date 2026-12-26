//! macOS "Full Keyboard Access" (System Settings → Accessibility →
//! Keyboard): with it on, Space presses the element the setting has in hand;
//! into a text element that has the focus it is typed. The window shows
//! accessibility nothing but its title bar buttons, so Space would press one
//! of those. While the setting is on, the window's content view is therefore
//! shown as one text area that is always empty.
//!
//! Without the setting nothing is done. Once made, the element stays until
//! the window goes, also when the setting is switched off: without it the
//! setting would go back to the title bar buttons.

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "macos")]
pub use macos::{focused, pressed};

/// The window got the focus. Whether its element is there.
#[cfg(not(target_os = "macos"))]
pub fn focused() -> bool {
    false
}

/// A mouse button was pressed in the window.
#[cfg(not(target_os = "macos"))]
pub fn pressed() {}

/// The content view of the app's window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Missing,
    /// As the toolkit made it.
    Plain,
    /// The element was made of it.
    Element,
}

/// What to do when the window gets the focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Nothing,
    /// Make the element.
    Make,
    /// Say again that the element has the focus: the setting may have moved
    /// on to another one.
    Tell,
    /// The element is needed and there is no view to make it of.
    NoView,
}

/// VoiceOver finds its way by itself and would read an empty text area; an
/// element that is there already stays.
pub fn step(
    view: View,
    setting_on: impl FnOnce() -> bool,
    voice_over: impl FnOnce() -> bool,
) -> Step {
    match view {
        View::Element => Step::Tell,
        _ if !setting_on() || voice_over() => Step::Nothing,
        View::Plain => Step::Make,
        View::Missing => Step::NoView,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_done_without_the_setting_or_beside_voice_over() {
        for view in [View::Missing, View::Plain] {
            assert_eq!(step(view, || false, || false), Step::Nothing);
            assert_eq!(step(view, || false, || true), Step::Nothing);
            assert_eq!(step(view, || true, || true), Step::Nothing);
        }
    }

    #[test]
    fn the_setting_asks_for_one_element() {
        assert_eq!(step(View::Plain, || true, || false), Step::Make);
        assert_eq!(step(View::Missing, || true, || false), Step::NoView);
    }

    #[test]
    fn an_element_stays_whatever_the_settings_say_later() {
        for (setting, voice_over) in [(false, false), (false, true), (true, false), (true, true)] {
            assert_eq!(
                step(View::Element, || setting, || voice_over),
                Step::Tell,
                "{setting} {voice_over}"
            );
        }
    }
}
