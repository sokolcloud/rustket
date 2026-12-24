//! Channel bookmarks under the room header (`rustket_core::bookmarks`):
//! chips for the links of the topic, announcement and description, and the
//! "Add bookmark" dialog that appends a link to the description
//! (`rooms.saveRoomSettings`). Strings: `locales/bookmarks.yml`.

use std::cell::RefCell;
use std::hash::{DefaultHasher, Hash, Hasher};

use crate::i18n::t;
use iced::widget::{button, column, container, row, scrollable};
use iced::{Alignment, Element, Length};
use rocketchat::models::Room;
use rustket_core::Workspace;
use rustket_core::bookmarks::{self, Bookmark};
use rustket_core::permissions::room_edit_locks;
use rustket_ui::icon::{self, Icon};
use rustket_ui::style;
use rustket_ui::theme::{SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_CAPTION, TEXT_SMALL};
use rustket_ui::widget::{
    TooltipPosition, dialog, divider, icon_button_with, primary_button, secondary_button,
    shown_label, text, text_field, tooltip,
};

/// Characters of a chip's label.
const LABEL_CHARS: usize = 32;
/// Id of the URL field (focused when the dialog opens).
pub const URL_ID: &str = "bookmark-url";

#[derive(Debug, Clone)]
pub enum Msg {
    Title(String),
    Url(String),
    Save,
    Cancel,
}

/// The "Add bookmark" dialog.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AddBookmark {
    pub title: String,
    pub url: String,
    pub saving: bool,
    pub error: Option<String>,
}

thread_local! {
    /// The last extraction, by a hash of the three fields: the header asks
    /// on every frame, the fields rarely change.
    static LAST: RefCell<Option<(u64, Vec<Bookmark>)>> = const { RefCell::new(None) };
}

/// The links of room `rid`, in field order.
pub fn of_room(ws: &Workspace, rid: &str) -> Vec<Bookmark> {
    let Some(r) = ws.room(rid).and_then(|e| e.room.as_ref()) else {
        return Vec::new();
    };
    let fields = (
        r.topic.as_deref(),
        r.announcement.as_deref(),
        r.description.as_deref(),
    );
    let mut h = DefaultHasher::new();
    fields.hash(&mut h);
    let key = h.finish();
    LAST.with_borrow_mut(|last| {
        if let Some((k, links)) = last.as_ref()
            && *k == key
        {
            return links.clone();
        }
        let links = bookmarks::extract(fields.0, fields.1, fields.2);
        *last = Some((key, links.clone()));
        links
    })
}

/// Who may add bookmarks: the users who may edit the room info, while the
/// description is whole (a cut one cannot be saved back).
pub fn can_add(ws: &Workspace, rid: &str) -> bool {
    super::panel::settings::offered(ws, rid)
        && !ws
            .room(rid)
            .and_then(|e| e.room.as_ref())
            .is_some_and(|r| room_edit_locks(r).description)
}

/// The URL as typed, with `https://` when it has no scheme, normalized
/// (`bookmarks::web_url`); `None` when it is not a web address.
pub fn normalize_url(input: &str) -> Option<String> {
    let s = input.trim();
    let s = if s.contains("://") {
        s.to_owned()
    } else {
        format!("https://{s}")
    };
    bookmarks::web_url(&s)
}

/// How a save ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Saved {
    Added,
    /// The description as the server has it now is too long to be saved
    /// back here: nothing was sent.
    DescriptionTooLong,
}

/// Appends the link of `d` to the room's description as the server has it
/// now (not the local copy, which may lag behind another editor's change
/// or not be loaded at all) and saves it.
pub async fn save(
    rest: rocketchat::RestClient,
    rid: String,
    title: String,
    url: String,
) -> rocketchat::Result<Saved> {
    let room = rest.rooms_info(&rid).await?;
    let Some(description) = with_link(&room, &title, &url) else {
        return Ok(Saved::DescriptionTooLong);
    };
    let body = serde_json::json!({
        "rid": rid,
        "roomDescription": description,
    });
    super::panel::api::save_room_settings(rest, body).await?;
    Ok(Saved::Added)
}

/// `room`'s description with the link appended; `None` when the gate cut
/// the description (saving it would destroy its tail).
fn with_link(room: &Room, title: &str, url: &str) -> Option<String> {
    if room_edit_locks(room).description {
        return None;
    }
    Some(bookmarks::append(
        room.description.as_deref().unwrap_or_default(),
        title,
        url,
    ))
}

/// The chip row; `None` when the room has no links.
pub fn bar<'a, M: Clone + 'a>(
    links: &[Bookmark],
    home: &rustket_core::links::Home,
    open: impl Fn(String) -> M,
    add: Option<M>,
) -> Option<Element<'a, M>> {
    if links.is_empty() {
        return None;
    }
    let mut chips: Vec<Element<'a, M>> = Vec::new();
    for b in links {
        // Titles come from other users' text; the URL is normalized.
        let label = shown_label(&bookmarks::label(b, LABEL_CHARS, home)).into_owned();
        let content = row![
            icon::sized(Icon::Link2, 12.0).style(style::text_secondary),
            text(label)
                .size(TEXT_CAPTION)
                .wrapping(text::Wrapping::None),
        ]
        .spacing(SPACE_1)
        .align_y(Alignment::Center);
        let chip = button(content)
            .padding([2.0, SPACE_2])
            .style(style::button_reaction(false))
            .on_press(open(b.url.clone()));
        let tip = shown_label(&b.url).into_owned();
        chips.push(tooltip(chip, tip, TooltipPosition::Bottom));
    }
    // One line whatever the number of links (it sits above the timeline
    // and the composer): the rest scrolls sideways.
    let mut line = row![
        scrollable(
            row(chips)
                .spacing(SPACE_1)
                .padding(iced::Padding::ZERO.bottom(4.0))
        )
        .direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::new()
                .width(3)
                .scroller_width(3)
                .margin(0),
        ))
        .style(style::scrollable)
        .width(Length::Fill)
    ]
    .spacing(SPACE_1)
    .align_y(Alignment::Center);
    if let Some(m) = add {
        line = line.push(icon_button_with(
            Icon::BookmarkPlus,
            Some(m),
            t!("bookmarks.add"),
            false,
            22.0,
        ));
    }
    let strip = container(line)
        .width(Length::Fill)
        .padding([SPACE_1 + 1.0, SPACE_4])
        .style(style::container_header);
    Some(column![strip, divider()].into())
}

impl AddBookmark {
    pub fn view<'a, M: Clone + 'a>(
        &'a self,
        wrap: impl Fn(Msg) -> M + Copy + 'a,
    ) -> Element<'a, M> {
        let content = column![
            text_field(t!("bookmarks.url"), &self.url, move |v| wrap(Msg::Url(v)))
                .placeholder("https://")
                .id(URL_ID)
                .error(self.error.clone())
                .on_submit(wrap(Msg::Save)),
            text_field(t!("bookmarks.title_label"), &self.title, move |v| wrap(
                Msg::Title(v)
            ))
            .placeholder(t!("bookmarks.title_placeholder"))
            .on_submit(wrap(Msg::Save)),
            text(t!("bookmarks.add_hint"))
                .size(TEXT_SMALL)
                .style(style::text_hint),
        ]
        .spacing(SPACE_3);
        let ready = !self.saving && !self.url.trim().is_empty();
        dialog(
            t!("bookmarks.add_title").into_owned(),
            content,
            vec![
                secondary_button(t!("room_composer.cancel"), Some(wrap(Msg::Cancel))).into(),
                primary_button(t!("bookmarks.save"), ready.then(|| wrap(Msg::Save)))
                    .loading(self.saving)
                    .into(),
            ],
            Some(wrap(Msg::Cancel)),
        )
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn urls_get_a_scheme() {
        assert_eq!(
            normalize_url(" example.com/x ").as_deref(),
            Some("https://example.com/x")
        );
        assert_eq!(
            normalize_url("HTTP://A.example.com").as_deref(),
            Some("http://a.example.com/")
        );
        assert_eq!(
            normalize_url("example.com/a b").as_deref(),
            Some("https://example.com/a%20b")
        );
        assert_eq!(normalize_url("ftp://a.example.com"), None);
        assert_eq!(normalize_url("not a url"), None);
    }

    /// A description the gate cut is never saved back with a link: its
    /// tail past the bound would be lost. "Add bookmark" is not offered
    /// for such a room either.
    #[test]
    fn bookmark_save_refused_on_cut_description() {
        let room: Room = serde_json::from_value(serde_json::json!({
            "_id": "r", "t": "c", "name": "dev", "description": "x".repeat(70 * 1024)
        }))
        .unwrap();
        assert!(room.bounded.description_cut);
        assert_eq!(with_link(&room, "Docs", "https://docs.example.com/"), None);
        let mut ws = Workspace::new();
        ws.apply_me(
            serde_json::from_value(
                serde_json::json!({"_id": "me", "username": "me", "roles": ["admin"]}),
            )
            .unwrap(),
        );
        ws.apply_permission(
            rustket_core::Change::Updated,
            rocketchat::models::Permission {
                id: "edit-room".into(),
                roles: vec!["admin".into()],
                updated_at: None,
            },
        );
        ws.apply_room(rustket_core::Change::Inserted, room.clone());
        let mut whole = room;
        whole.description = Some("Read the docs".into());
        whole.bounded = Default::default();
        assert_eq!(
            with_link(&whole, "Docs", "https://docs.example.com/").as_deref(),
            Some(bookmarks::append("Read the docs", "Docs", "https://docs.example.com/").as_str())
        );
        assert!(!can_add(&ws, "r"));
        ws.apply_room(rustket_core::Change::Updated, whole);
        assert!(
            can_add(&ws, "r"),
            "offered again once the description is whole"
        );
    }
}
