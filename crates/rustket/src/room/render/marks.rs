//! Notes for what the gate cut or removed from a message (design §3.5
//! "Timeline row", §3.8). A mark only adds a note: what is drawn of the
//! message itself never depends on one, so a forged mark in the cache can
//! add a line but hide nothing.

use crate::i18n::t;
use iced::widget::row;
use iced::{Alignment, Element};
use rocketchat::models::Message;
use rustket_ui::icon::{self, Icon};
use rustket_ui::style;
use rustket_ui::theme::{SPACE_1, TEXT_CAPTION, TEXT_SMALL};
use rustket_ui::widget::text;

type El = Element<'static, super::RenderMsg>;

/// A muted line under the part it is about (plain text: not selected or
/// copied with the body).
fn note(label: String) -> El {
    text(label)
        .size(TEXT_CAPTION)
        .style(style::text_hint)
        .into()
}

/// The lock line of a stub whose `content` the gate removed for its size
/// (`encrypted_too_large`). Being a stub is decided by the content alone
/// (`is_stub`); a stub without the mark (the web's confirm-upload edge) is
/// drawn as before, so the mark only picks this wording.
pub(super) fn too_large_stub(msg: &Message) -> Option<El> {
    if !(msg.bounded.encrypted_too_large && rustket_core::e2e::shown::is_stub(msg)) {
        return None;
    }
    Some(
        row![
            icon::sized(Icon::Lock, 13.0).style(style::text_hint),
            text(t!("room_render.encrypted_too_large").into_owned())
                .size(TEXT_SMALL)
                .style(style::text_hint),
        ]
        .spacing(SPACE_1)
        .align_y(Alignment::Center)
        .into(),
    )
}

/// Under a body whose `msg` the gate cut (`text_cut`).
pub(super) fn text_cut(msg: &Message) -> Option<El> {
    msg.bounded
        .text_cut
        .is_some()
        .then(|| note(t!("room_render.text_cut").into_owned()))
}

/// Under top-level attachment `index` when a text of it was cut. The
/// list is sorted: the gate and `Marks::merge` insert in order (a cached
/// list comes back through `merge`).
pub(super) fn attachment_text_cut(msg: &Message, index: usize) -> Option<El> {
    let index = u32::try_from(index).ok()?;
    msg.bounded
        .cut_attachments
        .binary_search(&index)
        .is_ok()
        .then(|| note(t!("room_render.attachment_text_cut").into_owned()))
}

/// After the attachments when the gate dropped some past its caps.
pub(super) fn attachments_hidden(msg: &Message) -> Option<El> {
    let n = msg.bounded.more_attachments;
    (n > 0).then(|| {
        note(
            t!(
                format!("room_render.attachments_hidden_{}", super::plural(n.into())),
                count = n
            )
            .into_owned(),
        )
    })
}

/// After everything else when a displayed part (blocks, link previews,
/// files) was dropped.
pub(super) fn part_hidden(msg: &Message) -> Option<El> {
    msg.bounded
        .part_hidden
        .then(|| note(t!("room_render.part_hidden").into_owned()))
}
