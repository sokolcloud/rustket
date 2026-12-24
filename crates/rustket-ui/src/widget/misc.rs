//! Small decorations: tooltips, chips/tags, keyboard hints, dividers.

use iced::widget::{Column, column, container, row, tooltip as iced_tooltip};
use iced::{Alignment, Element, Length, Theme, border};

use crate::style;
use crate::theme::{TEXT_CAPTION, TEXT_MICRO, font_mono, font_semibold, radius_sm, tokens};
use crate::widget::text;

pub use iced::widget::tooltip::Position as TooltipPosition;

/// Wraps `content` with a consistently styled text tooltip.
pub fn tooltip<'a, Message: 'a>(
    content: impl Into<Element<'a, Message>>,
    label: impl Into<String>,
    position: TooltipPosition,
) -> Element<'a, Message> {
    iced_tooltip(
        content,
        container(text(label.into()).size(TEXT_CAPTION))
            .padding([4, 8])
            .style(style::container_tooltip),
        position,
    )
    .gap(6)
    .snap_within_viewport(true)
    .into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChipKind {
    #[default]
    Neutral,
    Primary,
    Danger,
    Warning,
    Success,
}

/// Small rounded tag, e.g. user roles (Admin, Owner, Bot).
pub fn chip<'a, Message: 'a>(label: impl Into<String>, kind: ChipKind) -> Element<'a, Message> {
    container(
        super::ellipsis::ellipsis(label.into())
            .size(TEXT_MICRO + 1.0)
            .font(font_semibold())
            .width(Length::Shrink),
    )
    .padding([1, 6])
    .style(move |theme: &Theme| {
        let t = tokens(theme);
        let (bg, fg) = match kind {
            ChipKind::Neutral => (t.surface_sunken, t.text_secondary),
            ChipKind::Primary => (t.info_bg, t.info_fg),
            ChipKind::Danger => (t.error_bg, t.error_fg),
            ChipKind::Warning => (t.warning_bg, t.warning_fg),
            ChipKind::Success => (t.success_bg, t.success_fg),
        };
        container::Style {
            text_color: Some(fg),
            background: Some(bg.into()),
            border: border::rounded(radius_sm()).width(1).color(t.border),
            ..container::Style::default()
        }
    })
    .into()
}

/// Keyboard key hint (`Ctrl`, `K`, `Enter`).
pub fn kbd<'a, Message: 'a>(key: impl Into<String>) -> Element<'a, Message> {
    // The monospace font has no arrows (its fallback glyphs are tiny): only
    // the arrows are drawn in the UI font, the rest stays monospace.
    let mono = TEXT_MICRO + 1.0;
    let parts = kbd_parts(&key.into()).into_iter().map(|part| match part {
        KbdPart::Gap => iced::widget::space().width(mono * 0.6).into(),
        KbdPart::Text(part, arrows) => {
            let (font, size) = if arrows {
                (iced::Font::DEFAULT, TEXT_MICRO + 3.0)
            } else {
                (font_mono(), mono)
            };
            text(part)
                .size(size)
                .font(font)
                .wrapping(text::Wrapping::None)
                .into()
        }
    });
    container(row(parts).align_y(Alignment::Center))
        .padding([1, 5])
        .style(|theme: &Theme| {
            let t = tokens(theme);
            container::Style {
                text_color: Some(t.text_secondary),
                background: Some(t.surface_sunken.into()),
                border: border::rounded(radius_sm()).width(1).color(t.border_strong),
                ..container::Style::default()
            }
        })
        .into()
}

/// A piece of a keycap label.
#[derive(Debug, PartialEq, Eq)]
enum KbdPart {
    /// A run of arrows (`true`) or of other characters.
    Text(String, bool),
    /// A blank between runs (drawn as a fixed gap: a text's edge blanks
    /// may not take room).
    Gap,
}

/// `key` split into runs of arrows and of other characters.
fn kbd_parts(key: &str) -> Vec<KbdPart> {
    let mut runs: Vec<(String, bool)> = Vec::new();
    for c in key.chars() {
        let arrow = matches!(c, '←' | '↑' | '→' | '↓');
        match runs.last_mut() {
            Some((run, a)) if *a == arrow => run.push(c),
            _ => runs.push((c.to_string(), arrow)),
        }
    }
    let mut out = Vec::new();
    for (run, arrows) in runs {
        let trimmed = run.trim();
        if run.starts_with(char::is_whitespace) && out.last() != Some(&KbdPart::Gap) {
            out.push(KbdPart::Gap);
        }
        if !trimmed.is_empty() {
            out.push(KbdPart::Text(trimmed.to_owned(), arrows));
            if run.ends_with(char::is_whitespace) {
                out.push(KbdPart::Gap);
            }
        }
    }
    out
}

/// 1px horizontal line in the border colour.
pub fn divider<'a, Message: 'a>() -> Element<'a, Message> {
    container(iced::widget::space().height(1))
        .width(Length::Fill)
        .height(1)
        .style(style::container_divider)
        .into()
}

/// 1px vertical line in the border colour.
pub fn vertical_divider<'a, Message: 'a>() -> Element<'a, Message> {
    container(iced::widget::space().width(1))
        .height(Length::Fill)
        .width(1)
        .style(style::container_divider)
        .into()
}

/// `top` with `gap` below it, or an empty placeholder: always one tree node,
/// so the widgets after it keep their positions (and their widget state:
/// focus, cursor, scroll offset) when `top` comes and goes.
pub fn slot<'a, Message: 'a>(top: Option<Element<'a, Message>>, gap: f32) -> Element<'a, Message> {
    match top {
        Some(top) => container(top)
            .padding(iced::Padding {
                bottom: gap,
                ..iced::Padding::ZERO
            })
            .into(),
        None => iced::widget::space().into(),
    }
}

/// `body` below an optional `top` (an error banner, a notice) separated by
/// `gap`. `body` keeps its widget state when `top` appears or disappears,
/// which it would not as the next child of a column (iced diffs children by
/// position).
pub fn above<'a, Message: 'a>(
    top: Option<Element<'a, Message>>,
    gap: f32,
    body: impl Into<Element<'a, Message>>,
) -> Column<'a, Message> {
    column![slot(top, gap), body.into()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keycaps_split_arrows_from_the_rest() {
        use KbdPart::{Gap, Text};
        let t = |s: &str, a: bool| Text(s.to_owned(), a);
        assert_eq!(kbd_parts("Ctrl+K"), [t("Ctrl+K", false)]);
        assert_eq!(kbd_parts("Ctrl Shift"), [t("Ctrl Shift", false)]);
        assert_eq!(
            kbd_parts("Alt+Shift+↑"),
            [t("Alt+Shift+", false), t("↑", true)]
        );
        assert_eq!(
            kbd_parts("↑ / ↓"),
            [t("↑", true), Gap, t("/", false), Gap, t("↓", true)]
        );
        assert_eq!(kbd_parts("Skip →"), [t("Skip", false), Gap, t("→", true)]);
        assert!(kbd_parts("").is_empty());
    }

    // A tag longer than its row ran over the next chips and past the row
    // (the omnichannel history's tags).
    #[test]
    fn chips_stay_inside_their_row() {
        use crate::probe::{check, long_contents, renderer};
        let r = &mut renderer();
        let chips = |c: &str| -> Element<'static, ()> {
            row![
                chip(c.to_owned(), ChipKind::Neutral),
                chip("Bot", ChipKind::Primary)
            ]
            .spacing(4)
            .into()
        };
        let one_line = check(r, chips("Admin"), 200.0, 100.0).node.size().height;
        for (name, c) in long_contents() {
            for width in [60.0, 120.0, 240.0] {
                let o = check(r, chips(&c), width, 100.0);
                assert!(
                    o.overdrawn.is_empty(),
                    "{name} at {width}: {:?}",
                    o.overdrawn
                );
                assert_eq!(o.ink_beyond, 0, "{name} at {width}");
                assert!(
                    (o.node.size().height - one_line).abs() < 0.5,
                    "{name} at {width}"
                );
            }
        }
    }
}
