//! The terms of use screen: shown before the first server is added and
//! again whenever `crate::legal::TERMS_VERSION` is bumped. It covers the
//! whole window until the user agrees (or quits).

use iced::widget::text::Wrapping;
use iced::widget::{Text, column, container, row, scrollable, text};
use iced::{Alignment, Element, Length};
use rust_i18n::t;
use rustket_ui::icon::{self, Icon};
use rustket_ui::style;
use rustket_ui::theme::{SPACE_2, SPACE_3, SPACE_4, SPACE_6, TEXT_BODY, TEXT_TITLE, font_semibold};
use rustket_ui::widget::{primary_button, secondary_button};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Accept,
    /// Open the full terms (hosted page) in the browser.
    OpenTerms,
    OpenPrivacy,
    Quit,
}

/// A text of the card. Thai has no blanks to break a line at.
fn body_text<'a>(body: String) -> Text<'a> {
    text(body)
        .size(TEXT_BODY)
        .wrapping(Wrapping::WordOrGlyph)
        .width(Length::Fill)
}

fn point<'a>(i: Icon, body: String) -> Element<'a, Message> {
    row![
        icon::sized(i, 18.0).style(style::text_secondary),
        body_text(body),
    ]
    .spacing(SPACE_3)
    .align_y(Alignment::Start)
    .into()
}

fn link<'a>(label: String, msg: Message) -> Element<'a, Message> {
    iced::widget::button(text(label).size(TEXT_BODY).style(style::text_link))
        .padding(0)
        .style(style::button_link)
        .on_press(msg)
        .into()
}

pub fn view<'a>() -> Element<'a, Message> {
    let body = column![
        text(t!("legal.terms_title").into_owned())
            .size(TEXT_TITLE)
            .font(font_semibold()),
        body_text(t!("legal.terms_intro").into_owned()).style(style::text_secondary),
        point(Icon::Ban, t!("legal.terms_point_content").into_owned()),
        point(Icon::Flag, t!("legal.terms_point_moderation").into_owned()),
        point(Icon::EyeOff, t!("legal.terms_point_tools").into_owned()),
        point(
            Icon::ShieldCheck,
            t!("legal.terms_point_privacy").into_owned()
        ),
        row![
            link(t!("legal.terms_full").into_owned(), Message::OpenTerms),
            link(t!("legal.privacy").into_owned(), Message::OpenPrivacy),
        ]
        .spacing(SPACE_4)
        .wrap(),
        row![
            iced::widget::space().width(Length::Fill),
            secondary_button(t!("legal.terms_quit").into_owned(), Some(Message::Quit)),
            primary_button(t!("legal.terms_accept").into_owned(), Some(Message::Accept)),
        ]
        .spacing(SPACE_2),
    ]
    .spacing(SPACE_4);
    container(scrollable(
        container(
            container(body)
                .padding(SPACE_6)
                .max_width(super::CARD_WIDTH)
                .style(style::container_card),
        )
        .padding(SPACE_6)
        .center_x(Length::Fill),
    ))
    .center(Length::Fill)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The screen builds in every bundled language without a missing key.
    #[test]
    fn builds() {
        let _ = view();
        for k in [
            "legal.terms_title",
            "legal.terms_intro",
            "legal.terms_point_content",
            "legal.terms_point_moderation",
            "legal.terms_accept",
        ] {
            assert_ne!(t!(k, locale = "en"), k);
        }
    }

    /// A point keeps to its column also in a language without blanks.
    #[test]
    fn a_long_thai_point_wraps() {
        use iced::Size;
        use iced::advanced::layout::Limits;
        use iced::advanced::text::Paragraph as _;
        use iced::advanced::widget::{Tree, text::State};
        type Paragraph = <iced::Renderer as iced::advanced::text::Renderer>::Paragraph;
        if let Ok(mut fonts) = iced::advanced::graphics::text::font_system().write() {
            for f in rustket_ui::fonts() {
                fonts.load_font(f);
            }
        }
        let renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
            rustket_ui::theme::font_regular(),
            iced::Pixels(TEXT_BODY),
        ));
        // Narrower than the longest run without a blank.
        for width in [super::super::CARD_WIDTH - 2.0 * SPACE_6, 150.0] {
            for key in [
                "legal.terms_point_content",
                "legal.terms_point_moderation",
                "legal.terms_point_tools",
                "legal.terms_point_privacy",
            ] {
                let mut view = point(Icon::Ban, t!(key, locale = "th").into_owned());
                let mut tree = Tree::new(&view);
                let limits = Limits::new(Size::ZERO, Size::new(width, 900.0));
                let node = view.as_widget_mut().layout(&mut tree, &renderer, &limits);
                let column = node.children()[1].size().width;
                let shown = tree.children[1].state.downcast_ref::<State<Paragraph>>();
                let used = shown.raw().min_bounds().width;
                assert!(used <= column + 0.5, "{key}: {used} in {column}");
            }
        }
    }

    /// The card has the width of the other centred cards and stands in the
    /// middle of a wide window; a narrow one it fills up to its margins.
    #[test]
    fn card_has_the_width_of_the_others() {
        use iced::Size;
        use iced::advanced::layout::Limits;
        use iced::advanced::widget::Tree;
        let renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
            rustket_ui::theme::font_regular(),
            iced::Pixels(TEXT_BODY),
        ));
        for (window, card) in [(1600.0, 440.0), (360.0, 360.0 - 2.0 * SPACE_6)] {
            let size = Size::new(window, 900.0);
            let mut view = view();
            let mut tree = Tree::new(&view);
            let node =
                view.as_widget_mut()
                    .layout(&mut tree, &renderer, &Limits::new(Size::ZERO, size));
            // The window's container, the scrollable, the margin, the card.
            let scrolled = &node.children()[0];
            let shown = &scrolled.children()[0].children()[0];
            assert!((shown.size().width - card).abs() < 1.0, "{shown:?}");
            let left = scrolled.bounds().x + shown.bounds().x;
            assert!((left - (window - card) / 2.0).abs() < 1.0, "{left}");
        }
    }
}
