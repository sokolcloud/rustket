//! Two parts side by side in which the leading one gives way: the trailing
//! part (a time, a count, a button) is laid out first with the whole width,
//! the leading part (a shrink `ellipsis`, or a row ending in one) gets what
//! is left. Placed like a `row` with `align_y(Center)`.

use iced::advanced::layout::{self, Layout};
use iced::advanced::overlay;
use iced::advanced::renderer;
use iced::advanced::widget::{Operation, Tree, Widget};
use iced::advanced::{Clipboard, Shell};
use iced::{Element, Event, Length, Pixels, Point, Rectangle, Size, Theme, Vector, mouse};

pub struct GiveWay<'a, Message> {
    /// `[leading, trailing]`.
    children: Vec<Element<'a, Message>>,
    spacing: f32,
}

/// `leading` then `trailing`; `trailing` keeps its width, `leading` is laid
/// out in the width left. A shrink `leading` keeps `trailing` right after it.
pub fn give_way<'a, Message: 'a>(
    leading: impl Into<Element<'a, Message>>,
    trailing: impl Into<Element<'a, Message>>,
) -> GiveWay<'a, Message> {
    GiveWay {
        children: vec![leading.into(), trailing.into()],
        spacing: 0.0,
    }
}

impl<Message> GiveWay<'_, Message> {
    pub fn spacing(mut self, spacing: impl Into<Pixels>) -> Self {
        self.spacing = spacing.into().0;
        self
    }
}

impl<'a, Message: 'a> From<GiveWay<'a, Message>> for Element<'a, Message> {
    fn from(g: GiveWay<'a, Message>) -> Self {
        Element::new(g)
    }
}

impl<Message> Widget<Message, Theme, iced::Renderer> for GiveWay<'_, Message> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Shrink, Length::Shrink)
    }

    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.children);
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        // Exactly two children, by construction (`give_way`).
        let max = limits.max();
        let trailing = self.children[1].as_widget_mut().layout(
            &mut tree.children[1],
            renderer,
            &layout::Limits::new(Size::ZERO, max),
        );
        let tw = trailing.size().width;
        let left = (max.width - tw - self.spacing).max(0.0);
        let leading = self.children[0].as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            &layout::Limits::new(Size::ZERO, Size::new(left, max.height)),
        );
        let (ls, ts) = (leading.size(), trailing.size());
        let height = ls.height.max(ts.height);
        let x = (ls.width + self.spacing).min((max.width - tw).max(0.0));
        let leading = leading.move_to(Point::new(0.0, (height - ls.height) / 2.0));
        let trailing = trailing.move_to(Point::new(x, (height - ts.height) / 2.0));
        let size = limits.resolve(Length::Shrink, Length::Shrink, Size::new(x + tw, height));
        layout::Node::with_children(size, vec![leading, trailing])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            for ((child, state), layout) in self
                .children
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children())
            {
                child
                    .as_widget_mut()
                    .operate(state, layout, renderer, operation);
            }
        });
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
        for ((child, state), layout) in self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            child.as_widget_mut().update(
                state, event, layout, cursor, renderer, clipboard, shell, viewport,
            );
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
        self.children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .map(|((child, state), layout)| {
                child
                    .as_widget()
                    .mouse_interaction(state, layout, cursor, viewport, renderer)
            })
            .max()
            .unwrap_or_default()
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
        // Cut to the bounds: when even the trailing part does not fit, its
        // last texts are squeezed and would otherwise be drawn past the row.
        let Some(clip) = layout.bounds().intersection(viewport) else {
            return;
        };
        for ((child, state), layout) in self
            .children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
        {
            if layout.bounds().intersects(&clip) {
                child
                    .as_widget()
                    .draw(state, renderer, theme, style, layout, cursor, &clip);
            }
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, iced::Renderer>> {
        overlay::from_children(
            &mut self.children,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use iced::widget::{row, text};
    use iced::{Alignment, Length};

    use super::*;
    use crate::probe::{bounds_at, check, long_contents, renderer};
    use crate::widget::ellipsis;

    // Content that fits is placed exactly as by a centred row.
    #[test]
    fn fits_like_a_row() {
        let r = &mut renderer();
        for width in [100.0, 400.0] {
            let g = check(
                r,
                give_way::<()>(text("Alice").size(14), text("12:00").size(12)).spacing(8),
                width,
                100.0,
            );
            let w = check::<()>(
                r,
                row![text("Alice").size(14), text("12:00").size(12)]
                    .spacing(8)
                    .align_y(Alignment::Center),
                width,
                100.0,
            );
            let (a, b) = (g.node.size(), w.node.size());
            assert!(
                (a.width - b.width).abs() < 0.01 && (a.height - b.height).abs() < 0.01,
                "at {width}: {a:?} vs {b:?}"
            );
            for i in 0..2 {
                let (a, b) = (
                    bounds_at(&g.node, &[i]).unwrap(),
                    bounds_at(&w.node, &[i]).unwrap(),
                );
                assert!(
                    (a.x - b.x).abs() < 0.01
                        && (a.y - b.y).abs() < 0.01
                        && (a.width - b.width).abs() < 0.01
                        && (a.height - b.height).abs() < 0.01,
                    "child {i} at {width}: {a:?} vs {b:?}"
                );
            }
        }
    }

    #[test]
    fn leading_gives_way() {
        let r = &mut renderer();
        for (name, c) in long_contents() {
            for width in [60.0, 120.0, 300.0] {
                let o = check(
                    r,
                    give_way::<()>(
                        ellipsis(c.as_str()).width(Length::Shrink),
                        text("12:00").size(12),
                    )
                    .spacing(8),
                    width,
                    100.0,
                );
                let case = format!("{name} at {width}");
                assert!(o.overdrawn.is_empty(), "{case}: {:?}", o.overdrawn);
                assert_eq!(o.ink_beyond, 0, "{case}");
                let lead = bounds_at(&o.node, &[0]).unwrap();
                let trail = bounds_at(&o.node, &[1]).unwrap();
                assert!(trail.x + trail.width <= width + 0.5, "{case}: {trail:?}");
                assert!(
                    trail.x >= lead.x + lead.width + 8.0 - 0.5,
                    "{case}: {lead:?} {trail:?}"
                );
            }
        }
    }

    // Even a trailing part wider than the whole width is cut at the edge.
    #[test]
    fn trailing_wider_than_all() {
        let r = &mut renderer();
        let word = long_contents()[0].1.clone();
        let o = check(
            r,
            give_way::<()>(ellipsis("x").width(Length::Shrink), text(word)),
            50.0,
            100.0,
        );
        assert_eq!(o.ink_beyond, 0);
    }
}
