//! Edit room information (`docs/omnichannel.md` §8.1, web `RoomEdit`): topic,
//! tags and the room custom fields. Always sends the full tag list (omitted
//! tags are cleared by the server), the topic only when it was changed.
//! What the gate cut is never sent back: a cut topic or dropped custom
//! fields are read-only, and cut tags (neither sendable nor omittable)
//! refuse the save.

use std::collections::BTreeMap;

use crate::i18n::t;
use iced::widget::{Column, column, container, row, scrollable};
use iced::{Alignment, Element, Length};
use rocketchat::models::SaveRoomInfo;
use rustket_core::omnichannel::permissions as perm;
use rustket_core::omnichannel::room::can_edit_room_info;
use rustket_core::permissions::{RoomEditLocks, has_permission, room_edit_locks};
use rustket_ui::icon::Icon;
use rustket_ui::style;
use rustket_ui::theme::{SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_SMALL};
use rustket_ui::widget::{
    ChipKind, chip, divider, icon_button, primary_button, secondary_button, text, text_field,
};

use super::PanelKind;
use crate::error::Res;
use crate::room::panel::common;
use crate::room::{Action, Effect, UpdateCtx, ViewCtx, panel};

#[derive(Debug, Clone)]
pub enum Msg {
    Topic(String),
    TagInput(String),
    AddTag,
    RemoveTag(String),
    Field(String, String),
    Save,
    Cancel,
    Saved(Res<()>),
}

#[derive(Default)]
pub struct EditPanel {
    loaded: bool,
    topic: String,
    /// The topic as loaded: the topic is sent only when it differs.
    topic_before: String,
    tags: Vec<String>,
    tag_input: String,
    /// Room custom field values by field id.
    fields: BTreeMap<String, String>,
    /// What the gate cut in the room as loaded.
    locks: RoomEditLocks,
    busy: bool,
    error: Option<String>,
}

impl EditPanel {
    pub fn activate(&mut self, ctx: &mut UpdateCtx<'_>) -> Action<Msg> {
        if let Some(room) = ctx.workspace.room(ctx.rid).and_then(|e| e.room.as_ref()) {
            self.load(room);
        }
        Action::none()
    }

    fn load(&mut self, room: &rocketchat::models::Room) {
        self.topic = room.topic.clone().unwrap_or_default();
        self.topic_before = self.topic.clone();
        self.locks = room_edit_locks(room);
        self.tags = room.tags.clone().unwrap_or_default();
        if let Some(obj) = room
            .livechat_data
            .as_ref()
            .and_then(serde_json::Value::as_object)
        {
            for (k, v) in obj {
                if let Some(s) = v.as_str() {
                    self.fields.insert(k.clone(), s.to_owned());
                }
            }
        }
        self.loaded = true;
    }

    fn add_tag(&mut self) {
        let tag = self.tag_input.trim().to_owned();
        if !tag.is_empty() && !self.tags.contains(&tag) {
            self.tags.push(tag);
        }
        self.tag_input.clear();
    }

    /// What the gate cut, in the room as loaded or as it is now.
    fn locks(&self, room: &rocketchat::models::Room) -> RoomEditLocks {
        let now = room_edit_locks(room);
        let l = self.locks;
        RoomEditLocks {
            name: l.name || now.name,
            fname: l.fname || now.fname,
            topic: l.topic || now.topic,
            announcement: l.announcement || now.announcement,
            description: l.description || now.description,
            tags: l.tags || now.tags,
            livechat_data: l.livechat_data || now.livechat_data,
        }
    }

    /// The request body for `room` (custom fields only when they may be
    /// shown); `None` while the tags are cut (no body keeps them all).
    pub fn body(&self, room: &rocketchat::models::Room, with_fields: bool) -> Option<SaveRoomInfo> {
        let locks = self.locks(room);
        if locks.tags {
            return None;
        }
        let mut b = SaveRoomInfo::from_room(room);
        let topic = self.topic.trim();
        if !locks.topic && topic != self.topic_before.trim() {
            b.room.topic = Some(topic.to_owned());
        }
        let mut tags = self.tags.clone();
        tags.sort();
        b.room.tags = tags;
        if with_fields && !locks.livechat_data && !self.fields.is_empty() {
            b.room.livechat_data = Some(self.fields.clone());
        }
        Some(b)
    }

    pub fn update(&mut self, msg: Msg, ctx: &mut UpdateCtx<'_>) -> Action<Msg> {
        match msg {
            Msg::Topic(s) if !self.locks.topic => self.topic = s,
            Msg::Topic(_) => {}
            Msg::TagInput(s) => self.tag_input = s,
            Msg::AddTag => self.add_tag(),
            Msg::RemoveTag(tag) => {
                self.tags.retain(|t| *t != tag);
                // Not on to the cross of the tag that takes its place.
                return Action::task(iced::advanced::widget::operate(
                    iced::advanced::widget::operation::focusable::unfocus(),
                ));
            }
            Msg::Field(k, v) if !self.locks.livechat_data => {
                self.fields.insert(k, v);
            }
            Msg::Field(..) => {}
            Msg::Cancel => {
                return Action::effect(Effect::OpenPanel(panel::Kind::Omnichannel(
                    PanelKind::Info,
                )));
            }
            Msg::Save if !self.busy => {
                if !self.tag_input.trim().is_empty() {
                    self.add_tag();
                }
                let Some(room) = ctx.workspace.room(ctx.rid).and_then(|e| e.room.clone()) else {
                    return Action::none();
                };
                let with_fields = has_permission(
                    ctx.workspace,
                    perm::VIEW_LIVECHAT_ROOM_CUSTOMFIELDS,
                    Some(ctx.rid),
                );
                let Some(body) = self.body(&room, with_fields) else {
                    self.error = Some(t!("omnichannel.tags_too_long").into_owned());
                    return Action::none();
                };
                self.busy = true;
                self.error = None;
                return Action::task(ctx.rest_task(
                    move |rest| async move { rest.livechat_save_room_info(&body).await },
                    Msg::Saved,
                ));
            }
            Msg::Save => {}
            Msg::Saved(r) => {
                self.busy = false;
                match r {
                    Ok(()) => {
                        return Action::effect(common::ok_toast(
                            t!("omnichannel.saved").into_owned(),
                        ))
                        .with(Effect::OpenPanel(panel::Kind::Omnichannel(PanelKind::Info)));
                    }
                    Err(f) => self.error = Some(crate::omnichannel::error_text(&f)),
                }
            }
        }
        Action::none()
    }

    pub fn view<'a>(&'a self, ctx: &ViewCtx<'a>) -> Element<'a, Msg> {
        let ws = ctx.workspace;
        let Some(room) = ws.room(ctx.rid).and_then(|e| e.room.as_ref()) else {
            return common::loading();
        };
        if !self.loaded {
            return common::loading();
        }
        let allowed = can_edit_room_info(ws, room);
        let locks = self.locks(room);
        let enabled = allowed && !self.busy && !locks.tags;
        let too_long = || t!("room_panel.text_too_long").into_owned();
        let mut topic = text_field(
            t!("omnichannel.info.topic").into_owned(),
            &self.topic,
            Msg::Topic,
        )
        .disabled(!enabled || locks.topic);
        if locks.topic {
            topic = topic.help(too_long());
        }
        let mut col: Column<'a, Msg> = column![topic].spacing(SPACE_4).padding(SPACE_4);
        let mut tags_row = row![].spacing(SPACE_1).align_y(Alignment::Center);
        for tag in &self.tags {
            tags_row = tags_row.push(
                row![
                    chip(tag.clone(), ChipKind::Neutral),
                    icon_button(
                        Icon::X,
                        enabled.then(|| Msg::RemoveTag(tag.clone())),
                        t!("omnichannel.remove_tag"),
                    ),
                ]
                .align_y(Alignment::Center),
            );
        }
        col = col.push(
            column![
                row![
                    text_field(
                        t!("omnichannel.info.tags").into_owned(),
                        &self.tag_input,
                        Msg::TagInput
                    )
                    .placeholder(t!("omnichannel.tag_placeholder"))
                    .on_submit(Msg::AddTag)
                    .disabled(!enabled),
                    secondary_button(
                        t!("omnichannel.add_tag").into_owned(),
                        (enabled && !self.tag_input.trim().is_empty()).then_some(Msg::AddTag)
                    ),
                ]
                .spacing(SPACE_2)
                .align_y(Alignment::End),
                tags_row.wrap(),
            ]
            .spacing(SPACE_1),
        );
        if has_permission(ws, perm::VIEW_LIVECHAT_ROOM_CUSTOMFIELDS, Some(ctx.rid)) {
            let omni = crate::omnichannel::room::omni_of(ctx.server_id);
            for f in omni
                .custom_fields
                .iter()
                .filter(|f| f.is_visible_room_field())
            {
                let id = f.id.clone();
                let value = self.fields.get(&f.id).map(String::as_str).unwrap_or("");
                let mut field =
                    text_field(f.label.clone(), value, move |v| Msg::Field(id.clone(), v))
                        .disabled(!enabled || locks.livechat_data);
                if locks.livechat_data {
                    field = field.help(too_long());
                }
                col = col.push(field);
            }
        }
        if locks.tags {
            col = col.push(
                text(t!("omnichannel.tags_too_long").into_owned())
                    .size(TEXT_SMALL)
                    .style(style::text_hint),
            );
        }
        if !allowed {
            col = col.push(
                text(t!("omnichannel.edit_not_allowed").into_owned())
                    .size(TEXT_SMALL)
                    .style(style::text_hint),
            );
        }
        if let Some(e) = &self.error {
            col = col.push(text(e.clone()).size(TEXT_SMALL).style(style::text_danger));
        }
        column![
            scrollable(col)
                .height(Length::Fill)
                .style(style::scrollable),
            divider(),
            container(
                row![
                    iced::widget::space().width(Length::Fill),
                    secondary_button(t!("omnichannel.cancel").into_owned(), Some(Msg::Cancel)),
                    primary_button(
                        t!("omnichannel.save").into_owned(),
                        enabled.then_some(Msg::Save)
                    )
                    .loading(self.busy),
                ]
                .spacing(SPACE_2)
            )
            .padding(SPACE_3),
        ]
        .height(Length::Fill)
        .into()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn body_keeps_all_tags() {
        let room: rocketchat::models::Room = serde_json::from_value(json!({
            "_id":"r","t":"l","topic":"old","tags":["b","a"],"v":{"_id":"vis"}
        }))
        .unwrap();
        let mut p = EditPanel {
            topic: " new ".into(),
            tags: vec!["b".into(), "a".into()],
            ..Default::default()
        };
        p.tag_input = "c".into();
        p.add_tag();
        let b = serde_json::to_value(p.body(&room, false).unwrap()).unwrap();
        assert_eq!(b["roomData"]["tags"], json!(["a", "b", "c"]));
        assert_eq!(b["roomData"]["topic"], "new");
        assert_eq!(b["guestData"], json!({"_id": "vis"}));
        p.tags.clear();
        let b = serde_json::to_value(p.body(&room, false).unwrap()).unwrap();
        assert_eq!(b["roomData"]["tags"], json!([]), "sent even when empty");
    }

    fn loaded(room: &serde_json::Value) -> (rocketchat::models::Room, EditPanel) {
        let room: rocketchat::models::Room = serde_json::from_value(room.clone()).unwrap();
        let mut p = EditPanel::default();
        p.load(&room);
        (room, p)
    }

    /// An ordinary save sends today's body, but the topic only when the
    /// editor changed it: a save never overwrites a topic another agent
    /// set meanwhile.
    #[test]
    fn omnichannel_topic_sent_only_when_changed() {
        let (room, mut p) = loaded(&json!({
            "_id": "r", "t": "l", "topic": "old", "tags": ["b", "a"], "v": {"_id": "vis"},
            "livechatData": {"order": "42"}
        }));
        let body = |p: &EditPanel| serde_json::to_value(p.body(&room, true).unwrap()).unwrap();
        assert_eq!(
            body(&p),
            json!({
                "guestData": {"_id": "vis"},
                "roomData": {"_id": "r", "tags": ["a", "b"], "livechatData": {"order": "42"}}
            })
        );
        p.topic = " old ".into();
        assert!(
            body(&p)["roomData"].get("topic").is_none(),
            "same once trimmed"
        );
        p.topic = " new ".into();
        assert_eq!(body(&p)["roomData"]["topic"], "new");
        p.topic.clear();
        assert_eq!(body(&p)["roomData"]["topic"], "", "cleared: removed");
    }

    /// Cut tags cannot be sent (the server would delete the dropped ones)
    /// nor omitted (it would delete all): the save is refused with a note,
    /// before any request.
    #[test]
    fn omnichannel_tags_cut_refuses_save() {
        let tags: Vec<String> = (0..300).map(|i| format!("tag-{i}")).collect();
        let (room, mut p) = loaded(&json!({
            "_id": "r", "t": "l", "topic": "old", "tags": tags, "v": {"_id": "vis"}
        }));
        assert!(room.bounded.tags_cut);
        p.topic = "new".into();
        assert!(p.body(&room, true).is_none());
        // A room whose tags are whole again (another agent removed some):
        // what this editor holds is still a head of the old list.
        let whole: rocketchat::models::Room =
            serde_json::from_value(json!({"_id": "r", "t": "l", "tags": ["a"]})).unwrap();
        assert!(p.body(&whole, true).is_none());
    }

    /// Dropped room custom fields are read-only and never sent; the topic
    /// of a cut one is never sent either.
    #[test]
    fn omnichannel_cut_fields_are_not_sent() {
        let long = "x".repeat(70 * 1024);
        let (room, mut p) = loaded(&json!({
            "_id": "r", "t": "l", "topic": long, "tags": ["a"], "v": {"_id": "vis"},
            "livechatData": {"order": long}
        }));
        assert!(room.bounded.topic_cut && room.bounded.livechat_data_dropped);
        p.fields.insert("order".into(), "42".into());
        p.topic = "short".into();
        let b = serde_json::to_value(p.body(&room, true).unwrap()).unwrap();
        assert_eq!(b["roomData"], json!({"_id": "r", "tags": ["a"]}));
    }

    /// The editor holds the cut topic it loaded; once the room is whole
    /// again (another agent changed it), the held text still never goes back.
    #[test]
    fn omnichannel_topic_cut_as_loaded_never_sent() {
        let long = "x".repeat(70 * 1024);
        let (_, mut p) = loaded(&json!({
            "_id": "r", "t": "l", "topic": long, "tags": ["a"], "v": {"_id": "vis"}
        }));
        let whole: rocketchat::models::Room = serde_json::from_value(json!({
            "_id": "r", "t": "l", "topic": "short", "tags": ["a"], "v": {"_id": "vis"}
        }))
        .unwrap();
        p.topic.push('!');
        let b = serde_json::to_value(p.body(&whole, true).unwrap()).unwrap();
        assert!(b["roomData"].get("topic").is_none(), "{b}");
    }

    /// The focus leaves the cross of a removed tag, or a second Enter would
    /// remove the tag that takes its place.
    #[test]
    fn a_removed_tag_gives_the_focus_to_no_other() {
        let mut p = EditPanel {
            tags: vec!["a".into(), "b".into()],
            ..Default::default()
        };
        let mut ws = rustket_core::Workspace::new();
        let mut ctx = UpdateCtx {
            server_id: &rustket_core::ServerId("t-tags".into()),
            server: &rocketchat::ServerUrl::parse("http://chat.test").unwrap(),
            rid: "r",
            workspace: &mut ws,
            session: None,
            images: &crate::images::Images::new(None),
            prefs: &Default::default(),
        };
        let a = p.update(Msg::RemoveTag("a".into()), &mut ctx);
        assert_eq!(p.tags, ["b"]);
        let button = || -> Element<'_, Msg> {
            let field = iced::widget::text_input("", "").id("x");
            field.on_input(|_| Msg::AddTag).into()
        };
        let focused = |task| crate::tree_probe::focus_after(button(), Some("x"), task).len();
        assert_eq!(focused(iced::Task::none()), 1);
        assert_eq!(focused(a.task), 0);
    }
}
