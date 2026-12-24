//! A control that appears where another one was: it takes no click and no key
//! until it has been in sight for a moment.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

use iced::advanced::layout::{self, Layout};
use iced::advanced::overlay;
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree, Widget, tree};
use iced::advanced::{Clipboard, Shell};
use iced::{Element, Event, Length, Rectangle, Size, Theme, Vector, mouse, window};

/// How long the content is only looked at: the one time for every question
/// whose yes counts only after it was seen.
pub const SETTLE: Duration = Duration::from_millis(800);

/// Shows `content`, which gets clicks and keys only once it has been in sight
/// for [`SETTLE`]. Content with another `key` starts anew. The time is that of
/// the window's redraws; no clock is read.
pub fn settle<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    key: impl Hash,
) -> Element<'a, Message> {
    let mut h = DefaultHasher::new();
    key.hash(&mut h);
    Element::new(Settle {
        content: content.into(),
        key: h.finish(),
    })
}

struct Settle<'a, Message> {
    content: Element<'a, Message>,
    key: u64,
}

struct State {
    key: u64,
    /// The first redraw with the content.
    since: Option<Instant>,
    ready: bool,
}

impl State {
    fn new(key: u64) -> Self {
        Self {
            key,
            since: None,
            ready: false,
        }
    }
}

impl<Message> Widget<Message, Theme, iced::Renderer> for Settle<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::new(self.key))
    }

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
        let state = tree.state.downcast_mut::<State>();
        if state.key != self.key {
            // Its old content may hold the focus or a half-made click.
            *state = State::new(self.key);
            tree.children = vec![Tree::new(&self.content)];
        } else {
            tree.diff_children(std::slice::from_ref(&self.content));
        }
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
        let state = tree.state.downcast_mut::<State>();
        let redraw = if let Event::Window(window::Event::RedrawRequested(now)) = event {
            if !state.ready {
                let at = *state.since.get_or_insert(*now) + SETTLE;
                state.ready = *now >= at;
                if !state.ready {
                    shell.request_redraw_at(window::RedrawRequest::At(at));
                }
            }
            true
        } else {
            false
        };
        let cursor = match state.ready {
            true => cursor,
            // A button takes its resting look then.
            false if redraw => mouse::Cursor::Unavailable,
            false => return,
        };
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
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        if !tree.state.downcast_ref::<State>().ready {
            return mouse::Interaction::None;
        }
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
    use iced::keyboard;
    use iced::widget::button;
    use iced_runtime::user_interface::{Cache, UserInterface};

    fn view(key: u8) -> Element<'static, u8> {
        settle(
            crate::widget::focus_ring(
                button(crate::widget::text("x"))
                    .width(100)
                    .height(40)
                    .on_press(key),
                Some(key),
            ),
            key,
        )
    }

    /// A click and a pressed Enter count only after the content was in sight
    /// for the time, by the redraws' own time; other content waits again.
    #[test]
    fn clicks_and_keys_wait_until_it_was_seen() {
        let mut renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
            crate::theme::font_regular(),
            iced::Pixels(crate::theme::TEXT_BODY),
        ));
        let at = iced::Point::new(10.0, 10.0);
        let click = [
            Event::Mouse(mouse::Event::CursorMoved { position: at }),
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ];
        let key = keyboard::Key::Named(keyboard::key::Named::Enter);
        let enter = [Event::Keyboard(keyboard::Event::KeyPressed {
            key: key.clone(),
            modified_key: key,
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Enter),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        })];
        let start = Instant::now();
        let mut cache = Cache::default();
        let mut run = |key: u8, after: Option<Duration>| {
            let mut ui = UserInterface::build(
                view(key),
                Size::new(200.0, 100.0),
                std::mem::take(&mut cache),
                &mut renderer,
            );
            let mut events = Vec::new();
            if let Some(after) = after {
                events.push(Event::Window(window::Event::RedrawRequested(start + after)));
            }
            let mut out = Vec::new();
            let mut send = |ui: &mut UserInterface<'_, u8, Theme, iced::Renderer>,
                            renderer: &mut iced::Renderer,
                            events: &[Event]| {
                let _ = ui.update(
                    events,
                    mouse::Cursor::Available(at),
                    renderer,
                    &mut iced::advanced::clipboard::Null,
                    &mut out,
                );
            };
            send(&mut ui, &mut renderer, &events);
            send(&mut ui, &mut renderer, &click);
            let mut focus = iced::advanced::widget::operation::focusable::focus_next::<()>();
            ui.operate(&renderer, &mut focus);
            if let iced::advanced::widget::operation::Outcome::Chain(mut next) = focus.finish() {
                ui.operate(&renderer, &mut *next);
            }
            send(&mut ui, &mut renderer, &enter);
            cache = ui.into_cache();
            out
        };
        let none: Vec<u8> = Vec::new();
        assert_eq!(run(1, None), none, "never drawn");
        assert_eq!(run(1, Some(Duration::ZERO)), none);
        assert_eq!(run(1, Some(SETTLE - Duration::from_millis(1))), none);
        assert_eq!(run(1, Some(SETTLE)), [1, 1]);
        assert_eq!(run(1, None), [1, 1], "ready");
        assert_eq!(run(2, Some(SETTLE * 2)), none, "another question");
        assert_eq!(run(2, Some(SETTLE * 3)), [2, 2]);
    }
}
