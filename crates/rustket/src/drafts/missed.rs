//! "These scheduled messages were not sent on time": scheduled messages
//! whose time passed while Rustket was off (or not connected) are not sent
//! automatically; this dialog lists them over every server with Send now,
//! Reschedule and Delete (and Send all / Delete all). Closing it leaves them
//! in the Drafts & scheduled view, marked as not sent.

use crate::i18n::t;
use iced::widget::{column, container, row, scrollable};
use iced::{Alignment, Element, Length};
use rustket_core::ServerId;
use rustket_ui::Icon;
use rustket_ui::style;
use rustket_ui::theme::{SPACE_1, SPACE_2, SPACE_3, TEXT_BODY, TEXT_SMALL, font_semibold};
use rustket_ui::widget::{
    danger_button, dialog, ellipsis, icon_button_with, keyed_list, primary_button, prose,
    secondary_button, text,
};

use crate::later::when::{self, WhenPicker};
use crate::room::timeline::list::id_key;

/// The dialog's state (`app::Modal::Missed`).
#[derive(Debug, Default)]
pub struct Missed {
    /// The message being rescheduled.
    pub reschedule: Option<(ServerId, String, WhenPicker)>,
    /// "Delete all" asks first (the texts are only on this device).
    pub confirm_delete_all: bool,
}

#[derive(Debug, Clone)]
pub enum MissedMsg {
    SendNow(ServerId, String),
    Reschedule(ServerId, String),
    Delete(ServerId, String),
    SendAll,
    DeleteAll,
    ConfirmDeleteAll,
    CancelDeleteAll,
    Picker(when::Msg),
    CancelReschedule,
}

/// One listed message.
pub struct Item {
    pub sid: ServerId,
    pub id: String,
    /// Room (and server, with several) it goes to.
    pub place: String,
    pub when: String,
    pub preview: String,
    /// Open in a dialog of Drafts & scheduled: nothing here acts on it.
    pub held: bool,
}

pub fn view<'a, M: Clone + 'a>(
    state: &'a Missed,
    items: Vec<Item>,
    now: chrono::DateTime<chrono::Local>,
    morning: u32,
    clock_24h: bool,
    wrap: impl Fn(MissedMsg) -> M + Copy + 'a,
    close: M,
) -> Element<'a, M> {
    if let Some((_, _, picker)) = &state.reschedule {
        let back = wrap(MissedMsg::CancelReschedule);
        return dialog(
            t!("scheduled.reschedule").into_owned(),
            picker
                .view(now, morning, clock_24h)
                .map(move |m| wrap(MissedMsg::Picker(m))),
            vec![when::cancel(back.clone())],
            Some(back),
        );
    }
    if state.confirm_delete_all {
        let back = wrap(MissedMsg::CancelDeleteAll);
        return dialog(
            t!("scheduled.delete_all_title").into_owned(),
            text(t!("scheduled.delete_all_body").into_owned()).size(TEXT_BODY),
            vec![
                when::cancel(back.clone()),
                danger_button(
                    t!("scheduled.delete_all"),
                    Some(wrap(MissedMsg::ConfirmDeleteAll)),
                )
                .into(),
            ],
            Some(back),
        );
    }
    // A message that went hands the focus on to no button that sends or deletes
    // the next one.
    let mut list = keyed_list()
        .keep_focus(|_| true, &[Icon::CalendarClock])
        .never_on(&[Icon::Send, Icon::Trash2])
        .spacing(SPACE_3);
    for it in items {
        let (sid, id) = (it.sid.clone(), it.id.clone());
        let key = id_key(&format!("{sid}/{id}"));
        let tools: Element<'a, M> = if it.held {
            text(t!("scheduled.being_edited").into_owned())
                .size(TEXT_SMALL)
                .style(style::text_secondary)
                .into()
        } else {
            row![
                icon_button_with(
                    Icon::Send,
                    Some(wrap(MissedMsg::SendNow(sid.clone(), id.clone()))),
                    t!("scheduled.send_now"),
                    false,
                    28.0
                ),
                icon_button_with(
                    Icon::CalendarClock,
                    Some(wrap(MissedMsg::Reschedule(sid.clone(), id.clone()))),
                    t!("scheduled.reschedule"),
                    false,
                    28.0
                ),
                icon_button_with(
                    Icon::Trash2,
                    Some(wrap(MissedMsg::Delete(sid, id))),
                    t!("scheduled.delete"),
                    false,
                    28.0
                ),
            ]
            .spacing(SPACE_1)
            .into()
        };
        list = list.push(
            key,
            row![
                column![
                    row![
                        text(it.when).size(TEXT_SMALL).style(style::text_danger),
                        text("·").size(TEXT_SMALL).style(style::text_hint),
                        ellipsis(it.place).size(TEXT_SMALL).font(font_semibold()),
                    ]
                    .spacing(SPACE_1),
                    prose(it.preview.clone())
                        .size(TEXT_BODY)
                        .wrapping(text::Wrapping::WordOrGlyph),
                ]
                .spacing(SPACE_1)
                .width(Length::Fill),
                tools,
            ]
            .spacing(SPACE_2)
            .align_y(Alignment::Center),
        );
    }
    let body = column![
        text(t!("scheduled.missed_body").into_owned())
            .size(TEXT_SMALL)
            .style(style::text_secondary),
        container(scrollable(list).height(Length::Shrink)).max_height(360),
    ]
    .spacing(SPACE_3);
    dialog(
        t!("scheduled.missed_title").into_owned(),
        body,
        vec![
            secondary_button(t!("scheduled.decide_later"), Some(close.clone())).into(),
            danger_button(t!("scheduled.delete_all"), Some(wrap(MissedMsg::DeleteAll))).into(),
            primary_button(t!("scheduled.send_all"), Some(wrap(MissedMsg::SendAll))).into(),
        ],
        Some(close),
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::tree_probe::{overflow, wrapping_contents};

    fn item(place: &str, preview: &str) -> Item {
        Item {
            sid: ServerId("s".into()),
            id: "m1".into(),
            place: place.to_owned(),
            when: "Dec 3, 09:00".into(),
            preview: preview.to_owned(),
            held: false,
        }
    }

    // A long room name or one long word in the text ran over the tools and
    // past the dialog.
    #[test]
    fn item_keeps_its_tools() {
        let state = Missed::default();
        let now = chrono::Local::now();
        for (name, c) in wrapping_contents() {
            for (place, preview) in [(c.as_str(), "See you at 10"), ("#dev", c.as_str())] {
                let v = view(
                    &state,
                    vec![item(place, preview)],
                    now,
                    9,
                    true,
                    |m| m,
                    MissedMsg::CancelDeleteAll,
                );
                // The window's narrowest width: the dialog is narrower still.
                let o = overflow(v, 480.0, 600.0);
                let shown = rustket_ui::widget::shown_text(preview);
                let over: Vec<_> = o
                    .overdrawn
                    .iter()
                    .filter(|t| *t == place || *t == preview || *t == &shown)
                    .collect();
                assert!(over.is_empty(), "{name}: {over:?}");
            }
        }
    }
}
