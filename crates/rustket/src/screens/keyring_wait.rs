//! The page of an account whose saved sign-in waits for the system's keyring
//! (`crate::app::keyring`).

use iced::widget::column;
use iced::{Alignment, Element, Length};
use rustket_core::ServerId;
use rustket_ui::style;
use rustket_ui::theme::{SPACE_3, TEXT_BODY};
use rustket_ui::widget::{primary_button, secondary_button, text};

use crate::app::keyring::{Msg, Shown};
use crate::i18n::t;

pub fn view<'a>(name: &str, sid: &ServerId, shown: Shown) -> Element<'a, Msg> {
    let line = |t: String| {
        text(t)
            .size(TEXT_BODY)
            .style(style::text_secondary)
            .width(Length::Fill)
            .align_x(iced::alignment::Horizontal::Center)
    };
    let mut col = column![].spacing(SPACE_3).align_x(Alignment::Center);
    if shown.trying {
        col = col.push(line(t!("app.keyring_wait_trying").into_owned()));
    } else if shown.failed {
        col = col.push(line(t!("app.keyring_wait_refused").into_owned()));
    } else if shown.looks {
        col = col.push(line(t!("app.keyring_wait_looks").into_owned()));
    }
    let again = (!shown.trying).then_some(Msg::TryAgain);
    col = col
        .push(primary_button(t!("app.keyring_wait_again"), again).width(Length::Fill))
        .push(
            secondary_button(t!("app.keyring_wait_anew"), Some(Msg::SignIn(sid.clone())))
                .width(Length::Fill),
        );
    super::card(
        name.to_owned(),
        Some(t!("app.keyring_wait").into_owned()),
        col.into(),
    )
}
