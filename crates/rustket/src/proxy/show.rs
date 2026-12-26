//! Shows a field of the card or the dialog: focuses it and scrolls it into view, together with
//! its label and the text under it.

use iced::advanced::widget::operation::{Focusable, Outcome, Scrollable};
use iced::advanced::widget::{Id, Operation};
use iced::widget::scrollable::AbsoluteOffset;
use iced::{Rectangle, Vector};

/// Space kept round it.
const MARGIN: f32 = 8.0;

/// Focuses the input `input` and scrolls so that the container `field` round it is in view.
pub fn show<M: Send + 'static>(field: &'static str, input: &'static str) -> iced::Task<M> {
    iced::advanced::widget::operate(Show {
        field: Id::new(field),
        input: Id::new(input),
        pending: None,
        stack: Vec::new(),
        seen: 0,
        scroll: None,
    })
}

/// A scrollable the traversal is in.
#[derive(Clone, Copy)]
struct Frame {
    ordinal: usize,
    bounds: Rectangle,
    translation: f32,
}

impl Frame {
    /// The offset that shows `target`; `None` when it is in view already.
    fn offset(&self, target: Rectangle) -> Option<f32> {
        let top = target.y - self.bounds.y;
        let bottom = top + target.height;
        if top >= self.translation && bottom <= self.translation + self.bounds.height {
            return None;
        }
        let up = top - MARGIN;
        let fits = target.height + 2.0 * MARGIN <= self.bounds.height;
        let y = if fits && top >= self.translation {
            bottom + MARGIN - self.bounds.height
        } else {
            up
        };
        Some(y.max(0.0).round())
    }
}

struct Show {
    field: Id,
    input: Id,
    /// A scrollable announced right before its `traverse`.
    pending: Option<Frame>,
    stack: Vec<Frame>,
    seen: usize,
    scroll: Option<ScrollTo>,
}

impl<T> Operation<T> for Show {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
        let entered = self.pending.take();
        self.stack.extend(entered);
        operate(self);
        if entered.is_some() {
            self.stack.pop();
        }
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        self.pending = None;
        if id == Some(&self.field) {
            self.scroll = self.stack.last().and_then(|frame| {
                Some(ScrollTo {
                    ordinal: frame.ordinal,
                    y: frame.offset(bounds)?,
                    seen: 0,
                })
            });
        }
    }

    fn focusable(&mut self, id: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
        self.pending = None;
        if id == Some(&self.input) {
            state.focus();
        } else if state.is_focused() {
            state.unfocus();
        }
    }

    fn scrollable(
        &mut self,
        _: Option<&Id>,
        bounds: Rectangle,
        _: Rectangle,
        translation: Vector,
        _: &mut dyn Scrollable,
    ) {
        self.pending = Some(Frame {
            ordinal: self.seen,
            bounds,
            translation: translation.y,
        });
        self.seen += 1;
    }

    fn finish(&self) -> Outcome<T> {
        match self.scroll {
            Some(scroll) => Outcome::Chain(Box::new(scroll)),
            None => Outcome::None,
        }
    }
}

/// Scrolls the `ordinal`-th scrollable to `y`.
#[derive(Clone, Copy)]
struct ScrollTo {
    ordinal: usize,
    y: f32,
    seen: usize,
}

impl<T> Operation<T> for ScrollTo {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
        operate(self);
    }

    fn scrollable(
        &mut self,
        _: Option<&Id>,
        _: Rectangle,
        _: Rectangle,
        _: Vector,
        state: &mut dyn Scrollable,
    ) {
        if self.seen == self.ordinal {
            state.scroll_to(AbsoluteOffset {
                x: None,
                y: Some(self.y),
            });
        }
        self.seen += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Input(bool);

    impl Focusable for Input {
        fn is_focused(&self) -> bool {
            self.0
        }
        fn focus(&mut self) {
            self.0 = true;
        }
        fn unfocus(&mut self) {
            self.0 = false;
        }
    }

    impl Scrollable for Input {
        fn snap_to(&mut self, _: iced::widget::scrollable::RelativeOffset<Option<f32>>) {}
        fn scroll_to(&mut self, _: AbsoluteOffset<Option<f32>>) {}
        fn scroll_by(&mut self, _: AbsoluteOffset, _: Rectangle, _: Rectangle) {}
    }

    fn op() -> Show {
        Show {
            field: Id::new("field"),
            input: Id::new("input"),
            pending: None,
            stack: Vec::new(),
            seen: 0,
            scroll: None,
        }
    }

    /// Only one field has the focus after it.
    #[test]
    fn the_focus_moves() {
        let mut show: Box<dyn Operation> = Box::new(op());
        let (mut before, mut input) = (Input(true), Input(false));
        let bounds = Rectangle::default();
        show.focusable(Some(&Id::new("other")), bounds, &mut before);
        show.focusable(Some(&Id::new("input")), bounds, &mut input);
        assert!(!before.0 && input.0);
    }

    /// A scrollable whose content is not gone through holds nothing that comes after it.
    #[test]
    fn what_comes_after_a_scrollable_is_not_in_it() {
        let view = Rectangle::with_size(iced::Size::new(100.0, 100.0));
        let below = Rectangle { y: 500.0, ..view };
        type Between = fn(&mut dyn Operation);
        let between: [(&str, Between, bool); 3] = [
            ("nothing", |_| {}, true),
            (
                "a container",
                |op| op.container(None, Rectangle::default()),
                false,
            ),
            (
                "an input",
                |op| op.focusable(None, Rectangle::default(), &mut Input::default()),
                false,
            ),
        ];
        for (what, between, inside) in between {
            let mut show: Box<dyn Operation> = Box::new(op());
            show.scrollable(None, view, below, Vector::ZERO, &mut Input::default());
            between(show.as_mut());
            show.traverse(&mut |op| op.container(Some(&Id::new("field")), below));
            assert_eq!(matches!(show.finish(), Outcome::Chain(_)), inside, "{what}");
        }
    }
}
