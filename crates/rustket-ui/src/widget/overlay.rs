//! Modal dialogs and toast notifications.

use std::hash::{DefaultHasher, Hash, Hasher};

use iced::widget::{column, container, row, scrollable, space};
use iced::{Alignment, Element, Length, Theme, border};

use super::button::icon_button_with;
use super::feedback::BannerKind;
use super::layer::{Kind, Layered};
use crate::icon::{self, Icon};
use crate::style;
use crate::theme::{
    SPACE_1, SPACE_2, SPACE_3, SPACE_4, SPACE_5, SPACE_6, TEXT_BODY, TEXT_TITLE, font_semibold,
    tokens,
};
use crate::widget::text;

/// Shows `overlay` centred over `base` on a dimmed backdrop, as a real iced
/// overlay: it is drawn after the whole tree and blocks all input to `base`
/// (clicks, scrolling, hover, keyboard except Tab). Clicking the backdrop or
/// pressing Escape publishes `on_dismiss` (Escape is consumed, so app-level
/// `keyboard::listen()` subscriptions do not see it while the modal is open;
/// one Escape dismisses even when an input in the dialog has focus).
///
/// Always call it (with `overlay = None` when closed): the wrapper stays in the
/// tree so opening/closing never resets the base's widget state. Content taller
/// than the window is limited to the window minus margins ([`dialog`] scrolls).
/// Tab/Shift+Tab cycle focus inside the content; focus operations do not reach
/// the base while the modal is open. Escape goes to the content first unless an
/// input in it has focus. Use [`modal_keyed`] when different dialogs can replace
/// each other while the modal stays open.
pub fn modal<'a, Message: Clone + 'a>(
    base: impl Into<Element<'a, Message>>,
    overlay: Option<Element<'a, Message>>,
    on_dismiss: Option<Message>,
) -> Element<'a, Message> {
    Layered::new(
        base.into(),
        overlay,
        Kind::Modal {
            on_dismiss,
            backdrop: |theme| tokens(theme).backdrop,
            padding: SPACE_6,
        },
    )
    .into()
}

/// Like [`modal`], with an identity for the dialog content: when the key changes
/// (e.g. one dialog replaced by another while the modal stays open) the content's
/// widget state (focus, scroll, inputs) starts fresh instead of being inherited.
pub fn modal_keyed<'a, Message: Clone + 'a, K: Hash>(
    base: impl Into<Element<'a, Message>>,
    overlay: Option<(K, Element<'a, Message>)>,
    on_dismiss: Option<Message>,
) -> Element<'a, Message> {
    let (key, overlay) = match overlay {
        Some((key, element)) => {
            let mut hasher = DefaultHasher::new();
            key.hash(&mut hasher);
            (Some(hasher.finish()), Some(element))
        }
        None => (None, None),
    };
    Layered::new(
        base.into(),
        overlay,
        Kind::Modal {
            on_dismiss,
            backdrop: |theme| tokens(theme).backdrop,
            padding: SPACE_6,
        },
    )
    .key(key)
    .into()
}

/// Standard dialog card: title row (with optional close button), body and a
/// right-aligned row of actions.
pub fn dialog<'a, Message: Clone + 'a>(
    title: impl Into<String>,
    body: impl Into<Element<'a, Message>>,
    actions: Vec<Element<'a, Message>>,
    on_close: Option<Message>,
) -> Element<'a, Message> {
    let mut header = row![
        text(title.into())
            .size(TEXT_TITLE)
            .font(font_semibold())
            .width(Length::Fill)
    ]
    .align_y(Alignment::Center)
    .spacing(SPACE_2);
    if let Some(msg) = on_close {
        header = header.push(icon_button_with(Icon::X, Some(msg), "", false, 28.0));
    }
    let mut content = column![header, body.into()].spacing(SPACE_4);
    if !actions.is_empty() {
        content = content.push(
            row![space().width(Length::Fill)]
                .extend(actions)
                .spacing(SPACE_2)
                .align_y(Alignment::Center),
        );
    }
    // The whole card scrolls when it is taller than the window, so the actions
    // stay reachable.
    container(
        scrollable(content.padding(SPACE_6))
            .height(Length::Shrink)
            .style(style::scrollable),
    )
    .width(Length::Fixed(460.0))
    .style(style::container_modal)
    .into()
}

/// A transient notification; `action` adds a button (label, message) under
/// the text.
#[derive(Debug, Clone, PartialEq)]
pub struct Toast<Message = ()> {
    pub id: u64,
    pub kind: BannerKind,
    pub title: String,
    pub body: String,
    pub action: Option<(String, Message)>,
}

impl<Message> Toast<Message> {
    /// A toast without an action.
    pub fn new(
        id: u64,
        kind: BannerKind,
        title: impl Into<String>,
        body: impl Into<String>,
    ) -> Self {
        Self {
            id,
            kind,
            title: title.into(),
            body: body.into(),
            action: None,
        }
    }

    pub fn with_action(mut self, label: impl Into<String>, message: Message) -> Self {
        self.action = Some((label.into(), message));
        self
    }
}

/// Stacks `list` (oldest first) in the bottom-right corner over `base`. Expiry is up
/// to the caller (e.g. a `Task` that sleeps and publishes the close message).
/// Toasts are an overlay above everything (including a [`modal`]); the base stays
/// interactive outside the toast cards. Always call it, even with an empty list,
/// so the base keeps its widget state when toasts come and go.
pub fn toasts<'a, Message: Clone + 'a>(
    base: impl Into<Element<'a, Message>>,
    list: &'a [Toast<Message>],
    on_close: impl Fn(u64) -> Message + 'a,
) -> Element<'a, Message> {
    toasts_with(base, Vec::new(), list, on_close)
}

/// [`toasts`] with `pinned` cards (e.g. ringing calls) under the toasts, closest
/// to the corner, in the same column: neither covers the other, and presses on
/// any card stop there. Like the toasts, the pinned cards are drawn above every
/// modal of `base`.
pub fn toasts_with<'a, Message: Clone + 'a>(
    base: impl Into<Element<'a, Message>>,
    pinned: Vec<Element<'a, Message>>,
    list: &'a [Toast<Message>],
    on_close: impl Fn(u64) -> Message + 'a,
) -> Element<'a, Message> {
    // Toasts and pinned cards are two always-present groups, so the pinned cards
    // keep their tree position (and e.g. a pressed button) when toasts come and go.
    let gap = if list.is_empty() || pinned.is_empty() {
        0.0
    } else {
        SPACE_2
    };
    let cards = (!list.is_empty() || !pinned.is_empty()).then(|| {
        column![
            column(list.iter().map(|t| toast_card(t, on_close(t.id))))
                .spacing(SPACE_2)
                .width(Length::Fill),
            column(pinned).spacing(SPACE_2).width(Length::Fill),
        ]
        .spacing(gap)
        .width(Length::Fixed(TOAST_WIDTH))
        .into()
    });
    Layered::new(base.into(), cards, Kind::Corner { padding: SPACE_5 }).into()
}

/// Width of the corner column of [`toasts`] and [`toasts_with`].
pub const TOAST_WIDTH: f32 = 340.0;

fn toast_card<'a, Message: Clone + 'a>(
    toast: &'a Toast<Message>,
    on_close: Message,
) -> Element<'a, Message> {
    let kind = toast.kind;
    // A file name or a path is one word: it breaks inside instead of
    // running over the close button.
    let mut texts = column![
        text(&toast.title)
            .size(TEXT_BODY)
            .font(font_semibold())
            .wrapping(text::Wrapping::WordOrGlyph)
    ]
    .spacing(SPACE_1);
    if !toast.body.is_empty() {
        texts = texts.push(
            text(&toast.body)
                .size(TEXT_BODY - 1.0)
                .style(style::text_secondary)
                .wrapping(text::Wrapping::WordOrGlyph),
        );
    }
    if let Some((label, message)) = &toast.action {
        texts = texts.push(
            container(
                super::button::secondary_button(label.as_str(), Some(message.clone()))
                    .size(super::button::ButtonSize::Small),
            )
            .padding(iced::Padding::ZERO.top(SPACE_1)),
        );
    }
    let accent = icon::sized(kind.icon(), 18.0).style(move |theme: &Theme| {
        let t = tokens(theme);
        crate::widget::text::Style {
            color: Some(match kind {
                BannerKind::Info => t.link,
                BannerKind::Success => t.success_text,
                BannerKind::Warning => t.warning_icon,
                BannerKind::Error => t.danger_text,
            }),
        }
    });
    Element::from(
        container(
            row![
                accent,
                texts.width(Length::Fill),
                icon_button_with(Icon::X, Some(on_close), "", false, 24.0)
            ]
            .spacing(SPACE_3)
            .align_y(Alignment::Start),
        )
        .padding([SPACE_3, SPACE_4])
        .width(Length::Fill)
        .style(move |theme: &Theme| {
            let mut s = style::container_popover(theme);
            let t = tokens(theme);
            let edge = match kind {
                BannerKind::Info => t.link,
                BannerKind::Success => t.success_text,
                BannerKind::Warning => t.warning_icon,
                BannerKind::Error => t.danger_text,
            };
            s.border = border::rounded(crate::theme::radius_md())
                .width(1)
                .color(edge.scale_alpha(0.6));
            s
        }),
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::probe::{bounds_at, check, renderer, wrapping_contents};

    // A file name or a path in a toast ran over the close button and off
    // the card. The card's shadow is ink right of it, so the check is by
    // layout only.
    #[test]
    fn toast_keeps_its_close_button() {
        let r = &mut renderer();
        for (name, c) in wrapping_contents() {
            for (title, body) in [(c.clone(), c.clone()), ("Download finished".to_owned(), c)] {
                let toast = Toast::<()>::new(1, BannerKind::Success, title, body);
                let o = check(r, toast_card(&toast, ()), TOAST_WIDTH, 1000.0);
                assert!(o.overdrawn.is_empty(), "{name}: {:?}", o.overdrawn);
                let close = bounds_at(&o.node, &[0, 2]).unwrap();
                assert!((close.width - 24.0).abs() < 0.5, "{name}: {close:?}");
                assert!(
                    close.x + close.width <= TOAST_WIDTH + 0.5,
                    "{name}: {close:?}"
                );
            }
        }
    }
}
