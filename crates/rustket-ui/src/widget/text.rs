//! The texts of the app: iced's own `Text` and `Rich`, made only here, so
//! that every one of them is cleaned: `text` draws a label ([`shown_label`]),
//! [`prose`] and the spans what people write ([`shown_text`]). `text` is both the
//! function and this module, which passes on the rest of
//! `iced::widget::text`; nothing else of the app takes a text from iced
//! (`no_module_takes_text_from_iced` in `crates/rustket` checks it).
//!
//! What iced draws itself (labels of checkboxes, toggles and radios, pick
//! lists, placeholders) never comes here: a caller cleans it where it hands
//! it over. The walk over the sources cannot see two more ways: iced makes a
//! text of a plain `&str` handed over as an element (`container(name)`,
//! `iced::widget::tooltip(x, name, …)`), and an input shows its value; a
//! read-only one is given a cleaned value.

use iced::Font;

pub use iced::widget::Text;
pub use iced::widget::text::{
    Alignment, Catalog, Fragment, IntoFragment, LineHeight, Rich, Shaping, Span, Style, StyleFn,
    Wrapping,
};
pub use rustket_core::shown_text::{
    is_blank, is_direction_control, label_cow, shown_cow, shown_label, shown_name, shown_text,
};

/// iced's `text` of `content` as [`shown_label`] gives it: a name, a title, a
/// sentence of the app. What people write goes through [`prose`].
pub fn text<'a, Theme, Renderer>(
    content: impl IntoFragment<'a>,
) -> iced::advanced::widget::Text<'a, Theme, Renderer>
where
    Theme: Catalog + 'a,
    Renderer: iced::advanced::text::Renderer,
{
    iced::advanced::widget::Text::new(label_cow(content.into_fragment()))
}

/// iced's `text` of something people wrote (a preview, a topic, a poll): as
/// [`shown_text`] gives it, with the marks Hebrew and Arabic need.
pub fn prose<'a, Theme, Renderer>(
    content: impl IntoFragment<'a>,
) -> iced::advanced::widget::Text<'a, Theme, Renderer>
where
    Theme: Catalog + 'a,
    Renderer: iced::advanced::text::Renderer,
{
    iced::advanced::widget::Text::new(shown_cow(content.into_fragment()))
}

/// iced's `rich_text` of `spans`, the text of each as [`shown_text`] gives it.
pub fn rich_text<'a, Link, Message, Theme, Renderer>(
    spans: Vec<Span<'a, Link, Font>>,
) -> Rich<'a, Link, Message, Theme, Renderer>
where
    Link: Clone + 'static,
    Theme: Catalog + 'a,
    Renderer: iced::advanced::text::Renderer<Font = Font>,
{
    Rich::with_spans(shown_spans(spans))
}

/// `spans` with the text of each as [`shown_text`] gives it.
pub(crate) fn shown_spans<Link>(mut spans: Vec<Span<'_, Link, Font>>) -> Vec<Span<'_, Link, Font>> {
    for s in &mut spans {
        s.text = shown_cow(std::mem::take(&mut s.text));
    }
    spans
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use std::borrow::Cow;

    use iced::advanced::layout::{Layout, Limits};
    use iced::advanced::widget::{Id, Operation, Tree};
    use iced::{Element, Rectangle, Size};

    use super::*;
    use crate::widget::clamp;

    const WRITTEN: &str = "a\u{202E}b\u{2066}c\u{2069}\u{2029}d\u{200F}";
    const SHOWN: &str = "abc\nd\u{200F}";
    const LABEL: &str = "abc\nd";

    fn drawn(mut e: Element<'_, ()>) -> Vec<String> {
        struct Texts(Vec<String>);
        impl Operation for Texts {
            fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
                operate(self);
            }
            fn text(&mut self, _: Option<&Id>, _: Rectangle, text: &str) {
                self.0.push(text.to_owned());
            }
        }
        let renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
            Font::DEFAULT,
            iced::Pixels(14.0),
        ));
        let mut tree = Tree::new(&e);
        let limits = Limits::new(Size::ZERO, Size::new(300.0, 300.0));
        let node = e.as_widget_mut().layout(&mut tree, &renderer, &limits);
        let mut texts = Texts(Vec::new());
        e.as_widget_mut()
            .operate(&mut tree, Layout::new(&node), &renderer, &mut texts);
        texts.0
    }

    #[test]
    fn every_text_widget_draws_a_cleaned_text() {
        assert_eq!(drawn(text(WRITTEN).into()), [LABEL]);
        assert_eq!(drawn(text(WRITTEN.to_owned()).into()), [LABEL]);
        assert_eq!(drawn(prose(WRITTEN).into()), [SHOWN]);
        assert_eq!(drawn(text(12).into()), ["12"]);
        assert_eq!(drawn(clamp(WRITTEN).into()), [SHOWN]);
        let spans: Vec<Span<'_, (), Font>> =
            vec![Span::new(WRITTEN), Span::new("plain"), Span::new(WRITTEN)];
        let shown = shown_spans(spans);
        let texts: Vec<&str> = shown.iter().map(|s| &*s.text).collect();
        assert_eq!(texts, [SHOWN, "plain", SHOWN]);
        assert!(matches!(shown[1].text, Cow::Borrowed("plain")));
    }
}
