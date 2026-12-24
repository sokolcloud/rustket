//! Banners (connection state, certificate warnings…).

use iced::widget::{button, container, row, text};
use iced::{Alignment, Color, Element, Length, Theme, border};

use crate::icon::{self, Icon};
use crate::style;
use crate::theme::{
    SPACE_1, SPACE_2, SPACE_3, TEXT_BODY, Tokens, font_semibold, radius_sm, tokens,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BannerKind {
    #[default]
    Info,
    Success,
    Warning,
    Error,
}

impl BannerKind {
    pub fn colors(self, t: &Tokens) -> (Color, Color) {
        match self {
            BannerKind::Info => (t.info_bg, t.info_fg),
            BannerKind::Success => (t.success_bg, t.success_fg),
            BannerKind::Warning => (t.warning_bg, t.warning_fg),
            BannerKind::Error => (t.error_bg, t.error_fg),
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            BannerKind::Info => Icon::Info,
            BannerKind::Success => Icon::CircleCheck,
            BannerKind::Warning => Icon::TriangleAlert,
            BannerKind::Error => Icon::CircleAlert,
        }
    }

    pub(crate) fn container_style(self) -> fn(&Theme) -> container::Style {
        match self {
            BannerKind::Info => style::container_banner_info,
            BannerKind::Success => style::container_banner_success,
            BannerKind::Warning => style::container_banner_warning,
            BannerKind::Error => style::container_banner_error,
        }
    }
}

fn action_button<'a, Message: Clone + 'a>(
    kind: BannerKind,
    label: String,
    message: Message,
) -> Element<'a, Message> {
    button(text(label).size(TEXT_BODY).font(font_semibold()))
        .padding([2, 8])
        .style(move |theme: &Theme, status| {
            let t = tokens(theme);
            let (_, fg) = kind.colors(t);
            let background = match status {
                button::Status::Hovered => Some(fg.scale_alpha(0.12).into()),
                button::Status::Pressed => Some(fg.scale_alpha(0.2).into()),
                _ => None,
            };
            button::Style {
                background,
                text_color: fg,
                border: border::rounded(radius_sm())
                    .width(1)
                    .color(fg.scale_alpha(0.5)),
                ..button::Style::default()
            }
        })
        .on_press(message)
        .into()
}

/// Rounded inline banner with icon, text and an optional action.
pub fn banner<'a, Message: Clone + 'a>(
    kind: BannerKind,
    message: impl Into<String>,
    action: Option<(String, Message)>,
) -> Element<'a, Message> {
    // Beside a button that leaves the text no width, a line per letter would
    // make the banner thousands of pixels high.
    let wrapping = if action.is_some() {
        text::Wrapping::Word
    } else {
        text::Wrapping::WordOrGlyph
    };
    let mut content = row![
        icon::sized(kind.icon(), 16.0),
        text(message.into())
            .size(TEXT_BODY)
            .wrapping(wrapping)
            .width(Length::Fill),
    ]
    .spacing(SPACE_2)
    .align_y(Alignment::Center);
    if let Some((label, msg)) = action {
        content = content.push(action_button(kind, label, msg));
    }
    container(content)
        .padding([SPACE_2, SPACE_3])
        .width(Length::Fill)
        .style(kind.container_style())
        .into()
}

/// Full-width flat strip (no border/radius), e.g. "Reconnecting…" above the timeline.
pub fn status_strip<'a, Message: Clone + 'a>(
    kind: BannerKind,
    message: impl Into<String>,
    leading: Option<Element<'a, Message>>,
    action: Option<(String, Message)>,
) -> Element<'a, Message> {
    let lead = leading.unwrap_or_else(|| icon::sized(kind.icon(), 14.0).into());
    // A line holding a bidi control is not broken (cosmic-text), so the
    // controls go.
    let message = super::ellipsis::sanitize_bidi(&message.into()).into_owned();
    // The lead stays beside the text; the action goes under the text when
    // both do not fit on one line.
    let mut content = row![
        row![
            lead,
            text(message)
                .size(TEXT_BODY - 1.0)
                .font(font_semibold())
                .wrapping(text::Wrapping::WordOrGlyph)
        ]
        .spacing(SPACE_2)
        .align_y(Alignment::Center)
    ]
    .spacing(SPACE_2)
    .align_y(Alignment::Center);
    if let Some((label, msg)) = action {
        content = content.push(action_button(kind, label, msg));
    }
    container(
        content
            .wrap()
            .vertical_spacing(SPACE_1)
            .align_x(iced::alignment::Horizontal::Center),
    )
    .padding([4, 12])
    .center_x(Length::Fill)
    .style(style::container_strip(kind))
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::{check, renderer, wrapping_contents};

    // A long reason wrapped the text and squeezed the action out of the
    // strip.
    #[test]
    fn strip_keeps_its_action() {
        let r = &mut renderer();
        for (name, c) in wrapping_contents() {
            for width in [210.0, 300.0, 600.0] {
                let strip = status_strip(
                    BannerKind::Warning,
                    c.clone(),
                    None,
                    Some(("Retry".to_owned(), ())),
                );
                let o = check(r, strip, width, 1000.0);
                assert!(
                    o.overdrawn.is_empty(),
                    "{name} at {width}: {:?}",
                    o.overdrawn
                );
                assert_eq!(o.ink_beyond, 0, "{name} at {width}");
            }
        }
    }

    /// A word longer than the line breaks inside the box.
    #[test]
    fn a_banner_keeps_its_text_inside() {
        let r = &mut renderer();
        for text in ["Konstantinopolsky".repeat(4), "ระหว่างทาง".repeat(6)] {
            let b = banner::<()>(BannerKind::Warning, text, None);
            let o = check(r, b, 120.0, 1000.0);
            assert!(o.overdrawn.is_empty(), "{:?}", o.overdrawn);
            assert_eq!(o.ink_beyond, 0);
        }
    }

    #[test]
    fn a_banner_with_a_button_stays_low() {
        let r = &mut renderer();
        let text = "Finish signing in in the browser, then paste the address here.";
        let mut b = banner(
            BannerKind::Info,
            text,
            Some(("Open the browser again".to_owned(), ())),
        );
        let mut tree = iced::advanced::widget::Tree::new(&b);
        let node = b.as_widget_mut().layout(
            &mut tree,
            r,
            &iced::advanced::layout::Limits::new(
                iced::Size::ZERO,
                iced::Size::new(200.0, f32::INFINITY),
            ),
        );
        assert!(node.size().height < 400.0, "{:?}", node.size());
    }
}
