//! Enter as a dialog's default action (opt-in).

use iced::advanced::layout::{self, Layout};
use iced::advanced::overlay;
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree, Widget};
use iced::advanced::{Clipboard, Shell};
use iced::{Element, Event, Length, Rectangle, Size, Theme, Vector, keyboard, mouse};

/// Wraps a whole dialog card. A fresh, plain Enter (main or keypad; no
/// Shift, Ctrl, Alt or Cmd; not a key repeat) that nothing inside took
/// publishes `on_enter`. A focused button or a field with its own submit
/// keeps the key. `None`: no default. Never use it on a confirmation of
/// something destructive or hard to undo.
pub fn enter_key<'a, Message: Clone + 'a>(
    content: impl Into<Element<'a, Message>>,
    on_enter: Option<Message>,
) -> Element<'a, Message> {
    Element::new(EnterKey {
        content: content.into(),
        on_enter,
    })
}

// Stateless on purpose: a dialog with another root (the broad-mention question) gets a fresh
// tree, so no focus passes between them.
struct EnterKey<'a, Message> {
    content: Element<'a, Message>,
    on_enter: Option<Message>,
}

impl<Message: Clone> Widget<Message, Theme, iced::Renderer> for EnterKey<'_, Message> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        if shell.is_event_captured() {
            return;
        }
        // The logical key: a key an input method took is `Process` on Windows,
        // with the physical Enter.
        if let Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Enter),
            modifiers,
            repeat: false,
            ..
        }) = event
            && modifiers.is_empty()
            && let Some(message) = &self.on_enter
        {
            shell.publish(message.clone());
            shell.capture_event();
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use iced::advanced::widget::Id;
    use iced::advanced::widget::operation::{Focusable, focusable};
    use iced::event::Status;
    use iced::keyboard::key::{Code, Named, Physical};
    use iced::keyboard::{Key, Location, Modifiers};
    use iced::widget::{column, text_input};
    use iced_runtime::user_interface::{Cache, UserInterface};

    use crate::widget::{primary_button, secondary_button};

    #[derive(Debug, Clone, PartialEq)]
    enum M {
        Go,
        No,
        Close,
        Dismiss,
        Submit,
        Base,
        Input(String),
    }

    fn base() -> Element<'static, M> {
        text_input("", "")
            .id("base")
            .on_input(M::Input)
            .on_submit(M::Base)
            .into()
    }

    /// Focusables in the dialog: X 0, field a 1, field b 2 (with submit),
    /// No 3, Go 4.
    fn view(on_enter: Option<M>) -> Element<'static, M> {
        let card = crate::widget::dialog(
            "T",
            column![
                text_input("", "").on_input(M::Input),
                text_input("", "").on_input(M::Input).on_submit(M::Submit),
            ],
            vec![
                secondary_button("No", Some(M::No)).into(),
                primary_button("Go", Some(M::Go)).into(),
            ],
            Some(M::Close),
        );
        crate::widget::modal(base(), Some(enter_key(card, on_enter)), Some(M::Dismiss))
    }

    struct Harness {
        cache: Option<Cache>,
        renderer: iced::Renderer,
        on_enter: Option<M>,
    }

    impl Harness {
        fn new(on_enter: Option<M>) -> Self {
            Self {
                cache: Some(Cache::default()),
                renderer: iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
                    crate::theme::font_regular(),
                    iced::Pixels(crate::theme::TEXT_BODY),
                )),
                on_enter,
            }
        }

        fn with_ui<T>(
            &mut self,
            el: Element<'static, M>,
            f: impl FnOnce(&mut UserInterface<'static, M, Theme, iced::Renderer>, &iced::Renderer) -> T,
        ) -> T {
            let cache = self.cache.take().unwrap_or_default();
            let mut ui =
                UserInterface::build(el, Size::new(800.0, 600.0), cache, &mut self.renderer);
            let out = f(&mut ui, &self.renderer);
            self.cache = Some(ui.into_cache());
            out
        }

        fn send(&mut self, events: &[Event]) -> (Vec<M>, Vec<Status>) {
            let el = view(self.on_enter.clone());
            let cache = self.cache.take().unwrap_or_default();
            let mut ui =
                UserInterface::build(el, Size::new(800.0, 600.0), cache, &mut self.renderer);
            let mut out = Vec::new();
            let (_, status) = ui.update(
                events,
                mouse::Cursor::Unavailable,
                &mut self.renderer,
                &mut iced::advanced::clipboard::Null,
                &mut out,
            );
            self.cache = Some(ui.into_cache());
            (out, status)
        }

        fn operate(&mut self, op: &mut dyn Operation) {
            let el = view(self.on_enter.clone());
            self.with_ui(el, |ui, r| ui.operate(r, op));
        }

        /// Nothing focused, then `tabs` Tab presses.
        fn tabs(&mut self, tabs: usize) {
            self.operate(&mut focusable::unfocus::<()>());
            let (ms, _) = self.send(&vec![tab(); tabs]);
            assert!(ms.is_empty());
            let mut ring = Ring::default();
            self.operate(&mut ring);
            assert_eq!((ring.total, ring.focused), (5, Some(tabs - 1)));
        }
    }

    fn press(
        key: Key,
        physical: Code,
        location: Location,
        modifiers: Modifiers,
        repeat: bool,
    ) -> Event {
        // As winit sends it: an Enter carries its text.
        let text = matches!(key, Key::Named(Named::Enter)).then(|| "\r".into());
        Event::Keyboard(keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key: Physical::Code(physical),
            location,
            modifiers,
            text,
            repeat,
        })
    }

    fn enter_with(modifiers: Modifiers, repeat: bool) -> Event {
        press(
            Key::Named(Named::Enter),
            Code::Enter,
            Location::Standard,
            modifiers,
            repeat,
        )
    }

    fn enter() -> Event {
        enter_with(Modifiers::empty(), false)
    }

    fn tab() -> Event {
        press(
            Key::Named(Named::Tab),
            Code::Tab,
            Location::Standard,
            Modifiers::empty(),
            false,
        )
    }

    /// Focusables and the position of the focused one.
    #[derive(Default)]
    struct Ring {
        total: usize,
        focused: Option<usize>,
    }

    impl Operation for Ring {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }

        fn focusable(&mut self, _: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
            if state.is_focused() {
                self.focused = Some(self.total);
            }
            self.total += 1;
        }
    }

    #[test]
    fn a_plain_enter_with_nothing_focused_publishes() {
        let mut h = Harness::new(Some(M::Go));
        let (ms, status) = h.send(&[enter()]);
        assert_eq!(ms, [M::Go]);
        assert_eq!(status, [Status::Captured]);
        let numpad = press(
            Key::Named(Named::Enter),
            Code::NumpadEnter,
            Location::Numpad,
            Modifiers::empty(),
            false,
        );
        let (ms, _) = h.send(&[numpad]);
        assert_eq!(ms, [M::Go]);
        // Captured by the wrapper itself, not only by a modal around it.
        let mut ui = UserInterface::build(
            enter_key(base(), Some(M::Go)),
            Size::new(800.0, 600.0),
            Cache::default(),
            &mut h.renderer,
        );
        let mut out = Vec::new();
        let (_, status) = ui.update(
            &[enter()],
            mouse::Cursor::Unavailable,
            &mut h.renderer,
            &mut iced::advanced::clipboard::Null,
            &mut out,
        );
        assert_eq!(out, [M::Go]);
        assert_eq!(status, [Status::Captured]);
    }

    #[test]
    fn modified_or_repeated_enter_publishes_nothing() {
        let mut h = Harness::new(Some(M::Go));
        for m in [
            Modifiers::SHIFT,
            Modifiers::CTRL,
            Modifiers::ALT,
            Modifiers::LOGO,
        ] {
            let (ms, _) = h.send(&[enter_with(m, false)]);
            assert_eq!(ms, [], "{m:?}");
        }
        let (ms, _) = h.send(&[enter_with(Modifiers::empty(), true)]);
        assert_eq!(ms, []);
    }

    #[test]
    fn no_default_publishes_nothing() {
        let mut h = Harness::new(None);
        let (ms, status) = h.send(&[enter()]);
        assert_eq!(ms, []);
        assert_eq!(status, [Status::Captured], "the modal still takes it");
    }

    #[test]
    fn a_focused_button_keeps_its_enter() {
        let mut h = Harness::new(Some(M::Go));
        for (tabs, want) in [(1, M::Close), (4, M::No), (5, M::Go)] {
            h.tabs(tabs);
            let (ms, _) = h.send(&[enter()]);
            assert_eq!(ms, [want], "after {tabs} Tab");
        }
    }

    #[test]
    fn a_field_with_its_own_submit_keeps_its_enter() {
        let mut h = Harness::new(Some(M::Go));
        h.tabs(2);
        let (ms, _) = h.send(&[enter()]);
        assert_eq!(ms, [M::Go], "a field without submit");
        h.tabs(3);
        let (ms, _) = h.send(&[enter()]);
        assert_eq!(ms, [M::Submit], "a field with submit");
    }

    #[test]
    fn the_enter_an_input_method_took_publishes_nothing() {
        let mut h = Harness::new(Some(M::Go));
        let process = press(
            Key::Named(Named::Process),
            Code::Enter,
            Location::Standard,
            Modifiers::empty(),
            false,
        );
        let (ms, _) = h.send(&[process]);
        assert_eq!(ms, []);
    }

    #[test]
    fn escape_and_tab_work_through_the_wrapper() {
        let mut h = Harness::new(Some(M::Go));
        let escape = press(
            Key::Named(Named::Escape),
            Code::Escape,
            Location::Standard,
            Modifiers::empty(),
            false,
        );
        let (ms, _) = h.send(&[escape]);
        assert_eq!(ms, [M::Dismiss]);
        let (ms, _) = h.send(&[tab()]);
        assert_eq!(ms, []);
        let mut ring = Ring::default();
        h.operate(&mut ring);
        assert_eq!((ring.total, ring.focused), (5, Some(0)));
    }

    #[test]
    fn a_base_field_focused_before_the_dialog_never_submits() {
        let mut h = Harness::new(Some(M::Go));
        let alone = || crate::widget::modal(base(), None, Some(M::Dismiss));
        h.with_ui(alone(), |ui, r| {
            ui.operate(r, &mut focusable::focus::<()>(Id::new("base")))
        });
        let (ms, _) = h.send(&[enter()]);
        assert_eq!(ms, [M::Go]);
        // The base field kept its focus under the dialog all along.
        let mut ring = Ring::default();
        h.with_ui(alone(), |ui, r| ui.operate(r, &mut ring));
        assert_eq!((ring.total, ring.focused), (1, Some(0)));
    }
}
