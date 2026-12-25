//! A row of a long list that costs nearly nothing while it is out of sight.
//!
//! iced asks every built row for the pointer and gives it every event, also
//! the rows nobody sees. [`off_screen`] keeps from a row outside the viewport
//! what only a visible row needs: the question for the pointer, the redraws
//! and the mouse moves. Everything else still reaches it: keys, presses,
//! releases, the wheel and widget operations (focus, a jump); after any of them
//! it is also asked for an overlay again.
//!
//! What a widget may leave half-done is finished:
//! - after a row was in sight, the next redraw and the next mouse move still
//!   reach it (hover looks and tooltips end), and so does the first redraw
//!   after it was built (iced's buttons take their look from it);
//! - while a mouse button pressed on the row is held, it gets everything (a
//!   text selection or a scroll bar dragged while the row scrolls away);
//! - while a widget in it has the keyboard focus, it gets the redraws (a text
//!   field asks for the input method with them).
//!
//! The layout of a row is kept, on screen or off, while its key, the limits
//! it was given and the loaded fonts stay. A widget whose size depends on
//! more than that says so with `Shell::invalidate_layout`, and a row with an
//! overlay (a menu, a tooltip) is laid out in every pass, since events inside
//! the overlay do not come through here.

use iced::advanced::layout::{self, Layout};
use iced::advanced::overlay;
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree, Widget, tree};
use iced::advanced::{Clipboard, Shell};
use iced::{Element, Event, Length, Point, Rectangle, Size, Theme, Vector, mouse, window};

use super::ellipsis::{FontVersion, font_version};

/// `content` as a row of a scrolled list. `key` changes whenever `content` is
/// built anew (the hash of a `lazy` row's dependency) and with whatever else
/// its layout depends on.
pub fn off_screen<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    key: u64,
) -> Element<'a, Message> {
    Element::new(OffScreen {
        content: content.into(),
        key,
    })
}

struct OffScreen<'a, Message> {
    content: Element<'a, Message>,
    key: u64,
}

#[allow(clippy::struct_excessive_bools)]
struct State {
    key: u64,
    /// No redraw since the content was built.
    fresh: bool,
    /// In sight since the last redraw / mouse move that was passed on.
    owes_redraw: bool,
    owes_move: bool,
    /// A widget inside had the keyboard focus at the last redraw off screen.
    focused: bool,
    /// The mouse button pressed on the row and not released yet.
    held: Option<mouse::Button>,
    /// It had no overlay when asked, and nothing that could open one came since.
    quiet: bool,
    /// The content's layout at the origin, and what it was made for.
    node: layout::Node,
    limits: Option<layout::Limits>,
    fonts: FontVersion,
    /// The content is laid out anew in the next pass.
    stale: bool,
}

/// The kept layout `node` where the row is now.
fn placed<'n>(row: Layout<'_>, node: &'n layout::Node) -> Layout<'n> {
    Layout::with_offset(row.position() - Point::ORIGIN, node)
}

impl State {
    /// Whether `event` is kept from the row, which is off screen.
    fn withholds(&mut self, event: &Event) -> bool {
        if self.held.is_some() {
            return false;
        }
        match event {
            Event::Window(window::Event::RedrawRequested(_)) => {
                let fresh = std::mem::take(&mut self.fresh);
                let owed = std::mem::take(&mut self.owes_redraw);
                !(fresh || owed || self.focused)
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => !std::mem::take(&mut self.owes_move),
            _ => false,
        }
    }
}

impl<Message> Widget<Message, Theme, iced::Renderer> for OffScreen<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State {
            key: self.key,
            fresh: true,
            owes_redraw: false,
            owes_move: false,
            focused: false,
            held: None,
            quiet: false,
            node: layout::Node::default(),
            limits: None,
            fonts: FontVersion::default(),
            stale: true,
        })
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<State>();
        if state.key != self.key {
            state.key = self.key;
            state.fresh = true;
            state.quiet = false;
            state.stale = true;
        }
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<State>();
        let fonts = font_version();
        if state.stale || state.limits != Some(*limits) || state.fonts != fonts {
            let content = self.content.as_widget_mut();
            let node = content.layout(&mut tree.children[0], renderer, limits);
            state.node = node.move_to(Point::ORIGIN);
            state.limits = Some(*limits);
            state.fonts = fonts;
            state.stale = false;
        }
        layout::Node::new(state.node.size())
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        let state = tree.state.downcast_mut::<State>();
        state.quiet = false;
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            placed(layout, &state.node),
            renderer,
            operation,
        );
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
        let bounds = layout.bounds();
        let on_screen = bounds.intersects(viewport);
        let redraw = matches!(event, Event::Window(window::Event::RedrawRequested(_)));
        if on_screen {
            state.owes_redraw = true;
            state.owes_move = true;
            state.fresh &= !redraw;
        } else {
            let left = state.owes_redraw || state.focused;
            if state.withholds(event) {
                return;
            }
            if redraw && left {
                state.focused = super::layer::has_focus(
                    &mut self.content,
                    &mut tree.children[0],
                    placed(layout, &state.node),
                    renderer,
                );
            }
        }
        state.quiet = false;
        if let Event::Mouse(mouse::Event::ButtonPressed(button)) = event
            && state.held.is_none_or(|held| held == *button)
        {
            state.held = cursor.is_over(bounds).then_some(*button);
        }
        // A layout found invalid before this row is not this row's.
        let invalid = shell.is_layout_invalid();
        shell.revalidate_layout(|| {});
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            placed(layout, &state.node),
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        state.stale |=
            shell.is_layout_invalid() || matches!(event, Event::Window(window::Event::Rescaled(_)));
        if invalid {
            shell.invalidate_layout();
        }
        if let Event::Mouse(mouse::Event::ButtonReleased(button)) = event
            && state.held == Some(*button)
        {
            state.held = None;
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
        let state = tree.state.downcast_ref::<State>();
        if state.held.is_none() && !layout.bounds().intersects(viewport) {
            return mouse::Interaction::None;
        }
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            placed(layout, &state.node),
            cursor,
            viewport,
            renderer,
        )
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
        let state = tree.state.downcast_ref::<State>();
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            placed(layout, &state.node),
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, iced::Renderer>> {
        let state = tree.state.downcast_mut::<State>();
        if state.quiet {
            return None;
        }
        let State {
            node, stale, quiet, ..
        } = state;
        let overlay = self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            placed(layout, node),
            renderer,
            viewport,
            translation,
        );
        *quiet = overlay.is_none();
        *stale |= overlay.is_some();
        overlay
    }
}

#[cfg(test)]
mod tests;
