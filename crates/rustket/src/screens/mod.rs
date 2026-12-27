//! Full-window screens shown before a workspace is available.

pub mod account;
pub mod add_server;
pub mod admin;
pub mod cert;
pub mod directory;
pub mod keyring_wait;
pub mod login;
pub mod page;
pub mod policy_block;
pub mod policy_notice;
pub mod settings;
pub mod terms;

use iced::widget::{column, container};
use iced::{Alignment, Element, Length};
use rustket_ui::style;
use rustket_ui::theme::{SPACE_2, SPACE_6, TEXT_BODY, TEXT_HEADLINE, font_semibold};
use rustket_ui::widget::text;

/// Width of the centred cards that stand alone in the window: the add-server,
/// login and terms screens.
pub const CARD_WIDTH: f32 = 440.0;

/// Centred card used by the add-server and login screens.
pub fn card<'a, M: 'a>(
    title: String,
    subtitle: Option<String>,
    body: Element<'a, M>,
) -> Element<'a, M> {
    let mut head = column![
        text(title)
            .size(TEXT_HEADLINE)
            .font(font_semibold())
            .width(Length::Fill)
            .align_x(iced::alignment::Horizontal::Center)
    ]
    .spacing(SPACE_2)
    .width(Length::Fill)
    .align_x(Alignment::Center);
    if let Some(s) = subtitle {
        head = head.push(
            text(s)
                .size(TEXT_BODY)
                .style(style::text_secondary)
                // A long address breaks instead of losing its end.
                .wrapping(text::Wrapping::WordOrGlyph)
                .width(Length::Fill)
                .align_x(iced::alignment::Horizontal::Center),
        );
    }
    let card = container(column![head, body].spacing(SPACE_6).width(Length::Fill))
        .padding(32)
        .max_width(CARD_WIDTH)
        .style(style::container_card);
    container(iced::widget::scrollable(
        container(card).center_x(Length::Fill).padding(SPACE_6),
    ))
    .center(Length::Fill)
    .style(style::container_room)
    .into()
}
