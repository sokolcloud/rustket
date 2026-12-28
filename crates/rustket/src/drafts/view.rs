//! Rendering of the Drafts & scheduled view and its dialogs.

use std::collections::HashSet;

use crate::i18n::t;
use chrono::{DateTime, Local};
use iced::widget::{button, column, container, row, scrollable};
use iced::{Alignment, Element, Length};
use rustket_core::Workspace;
use rustket_core::config::UiPrefs;
use rustket_core::room_list;
use rustket_core::scheduled::Scheduled;
use rustket_core::workspace::DraftKey;
use rustket_ui::icon::{self, Icon};
use rustket_ui::style;
use rustket_ui::theme::{SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_BODY, TEXT_SMALL, font_semibold};
use rustket_ui::widget::{
    danger_button, dialog, ellipsis, empty_state, header_bar, icon_button, icon_button_with,
    keyed_list, modal_keyed, multiline, primary_button, prose, shown_name, text,
};

use super::{Dialog, DraftsView, Msg, preview};
use crate::later::when;
use crate::room::timeline::list::id_key;

/// Characters of a row's text.
const PREVIEW_CHARS: usize = 240;

/// What the view reads besides its state.
pub struct Ctx<'a> {
    pub workspace: &'a Workspace,
    pub prefs: &'a UiPrefs,
    pub local_now: DateTime<Local>,
    /// The drafts kept on disk; the others say that they are not.
    pub kept: HashSet<DraftKey>,
}

impl Ctx<'_> {
    fn moment(&self, at_ms: i64) -> String {
        crate::format::moment(at_ms, self.local_now, self.prefs.clock_24h)
    }
}

/// Where a message goes: the room's name, "Thread in #room" for a reply.
pub fn place(ws: &Workspace, prefs: &UiPrefs, rid: &str, tmid: Option<&str>) -> String {
    let real = ws.use_real_names(prefs.use_real_names);
    // Display names are other users' text: no bidi controls in a label.
    let room = ws
        .room(rid)
        .map(|e| shown_name(&room_list::display_name(ws, e, real)).into_owned())
        .unwrap_or_default();
    match tmid {
        Some(_) => t!("later.thread_in", room = room.as_str()).into_owned(),
        None => room,
    }
}

fn section_title<'a>(label: String, n: usize) -> Element<'a, Msg> {
    container(
        text(format!("{label} ({n})"))
            .size(TEXT_SMALL)
            .font(font_semibold())
            .style(style::text_secondary),
    )
    .padding([SPACE_2, SPACE_4])
    .into()
}

fn tool(ic: Icon, label: String, on: Msg) -> Element<'static, Msg> {
    icon_button_with(ic, Some(on), label, false, 28.0)
}

/// The place of a child in the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    /// A section's title, by its place among them.
    Title(u8),
    Scheduled(u64),
    Draft(u64),
}

impl DraftsView {
    pub fn view<'a>(&'a self, c: &Ctx<'a>) -> Element<'a, Msg> {
        let ws = c.workspace;
        let header = header_bar(
            Some(icon::sized(Icon::NotebookPen, 18.0).into()),
            t!("scheduled.title").into_owned(),
            None,
            vec![icon_button(Icon::X, Some(Msg::Close), t!("later.close"))],
        );
        let scheduled = ws.scheduled().sorted();
        let drafts = super::drafts(ws);
        let body: Element<'a, Msg> = if scheduled.is_empty() && drafts.is_empty() {
            container(empty_state(
                Icon::NotebookPen,
                t!("scheduled.empty_title"),
                t!("scheduled.empty_body"),
            ))
            .center(Length::Fill)
            .into()
        } else {
            // A row that moves takes its buttons along. After one that left the
            // focus is never on "Send now" or "Delete" of another message.
            let mut col = keyed_list()
                .keep_focus(
                    |key| matches!(key, Key::Scheduled(_)),
                    &[Icon::CalendarClock],
                )
                .never_on(&[Icon::Send, Icon::Trash2])
                .width(Length::Fill);
            if !scheduled.is_empty() {
                let title = t!("scheduled.section_scheduled").into_owned();
                col = col.push(Key::Title(0), section_title(title, scheduled.len()));
                for s in &scheduled {
                    col = col.push(Key::Scheduled(id_key(s.id())), self.scheduled_row(c, s));
                }
            }
            if !drafts.is_empty() {
                let title = t!("scheduled.section_drafts").into_owned();
                col = col.push(Key::Title(1), section_title(title, drafts.len()));
                for (rid, tmid, text) in &drafts {
                    let key = format!("{rid}/{}", tmid.as_deref().unwrap_or_default());
                    let row = draft_row(c, rid, tmid.as_deref(), text);
                    col = col.push(Key::Draft(id_key(&key)), row);
                }
            }
            scrollable(col.padding(iced::Padding::default().bottom(SPACE_4)))
                .height(Length::Fill)
                .into()
        };
        let main = column![header, body]
            .width(Length::Fill)
            .height(Length::Fill);
        container(modal_keyed(main, self.overlay(c), Some(Msg::CloseDialog)))
            .style(style::container_room)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn scheduled_row(&self, c: &Ctx<'_>, s: &Scheduled) -> Element<'static, Msg> {
        let m = &s.message;
        let where_ = place(c.workspace, c.prefs, &m.rid, m.tmid.as_deref());
        let (when_line, when_style): (String, fn(&iced::Theme) -> text::Style) = if s.missed {
            (
                t!(
                    "scheduled.missed_at",
                    time = missed_when(c.moment(s.send_at), s.error.as_deref())
                )
                .into_owned(),
                style::text_danger,
            )
        } else {
            (c.moment(s.send_at), style::text_secondary)
        };
        let id = s.id().to_owned();
        let tools = row![
            tool(
                Icon::Send,
                t!("scheduled.send_now").into_owned(),
                Msg::SendNow(id.clone())
            ),
            tool(
                Icon::CalendarClock,
                t!("scheduled.reschedule").into_owned(),
                Msg::Reschedule(id.clone())
            ),
            tool(
                Icon::Pencil,
                t!("scheduled.edit").into_owned(),
                Msg::Edit(id.clone())
            ),
            tool(
                Icon::Trash2,
                t!("scheduled.delete").into_owned(),
                Msg::Delete(id)
            ),
        ]
        .spacing(SPACE_1)
        .align_y(Alignment::Center);
        let info = column![
            row![
                icon::sized(Icon::ClockArrowUp, 14.0).style(when_style),
                text(when_line).size(TEXT_SMALL).style(when_style),
                text("·").size(TEXT_SMALL).style(style::text_hint),
                ellipsis(where_).size(TEXT_SMALL).font(font_semibold()),
            ]
            .spacing(SPACE_1)
            .align_y(Alignment::Center),
            prose(preview(&m.msg, PREVIEW_CHARS))
                .size(TEXT_BODY)
                .wrapping(text::Wrapping::WordOrGlyph),
        ]
        .spacing(SPACE_1)
        .width(Length::Fill);
        let open = Msg::Open {
            rid: m.rid.clone(),
            tmid: m.tmid.clone(),
        };
        let content = row![
            button(info)
                .padding(0)
                .style(style::button_ghost)
                .on_press(open)
                .width(Length::Fill),
            tools
        ]
        .spacing(SPACE_3)
        .align_y(Alignment::Center);
        container(content)
            .padding([SPACE_2, SPACE_4])
            .width(Length::Fill)
            .into()
    }

    /// The open dialog with a key for the modal.
    fn overlay<'a>(&'a self, c: &Ctx<'_>) -> Option<(u8, Element<'a, Msg>)> {
        let close = Msg::CloseDialog;
        let excerpt = |id: &str| -> Element<'a, Msg> {
            let line = c
                .workspace
                .scheduled()
                .get(id)
                .map(|s| preview(&s.message.msg, 120))
                .unwrap_or_default();
            text(line)
                .size(TEXT_SMALL)
                .style(style::text_secondary)
                .into()
        };
        match self.dialog.as_ref()? {
            Dialog::Reschedule { id, picker } => Some((
                1,
                dialog(
                    t!("scheduled.reschedule").into_owned(),
                    column![
                        excerpt(id),
                        picker
                            .view(c.local_now, c.prefs.morning_hour(), c.prefs.clock_24h)
                            .map(Msg::Picker),
                    ]
                    .spacing(SPACE_3),
                    vec![when::cancel(close.clone())],
                    Some(close),
                ),
            )),
            Dialog::Edit {
                confirm: Some(b), ..
            } => Some((
                4,
                crate::room::composer::broad::dialog(b, Msg::BroadCancelled, Msg::BroadConfirmed),
            )),
            Dialog::Edit { content, .. } => {
                let editor = multiline(content)
                    .on_action(Msg::EditAction)
                    .padding([SPACE_2, SPACE_3])
                    .size(TEXT_BODY)
                    .height(Length::Fixed(160.0));
                let save = (!content.text().trim().is_empty()).then_some(Msg::SaveEdit);
                Some((
                    2,
                    dialog(
                        t!("scheduled.edit").into_owned(),
                        editor,
                        vec![
                            when::cancel(close.clone()),
                            primary_button(t!("scheduled.save"), save).into(),
                        ],
                        Some(close),
                    ),
                ))
            }
            Dialog::Delete(id) => Some((
                3,
                dialog(
                    t!("scheduled.delete_title").into_owned(),
                    excerpt(id),
                    vec![
                        when::cancel(close.clone()),
                        danger_button(t!("scheduled.delete"), Some(Msg::ConfirmDelete)).into(),
                    ],
                    Some(close),
                ),
            )),
        }
    }
}

/// Why a draft is gone once the app quits; `None` for one that is kept.
fn not_kept(c: &Ctx<'_>, rid: &str, tmid: Option<&str>, draft: &str) -> Option<String> {
    if c.kept.contains(&(rid.to_owned(), tmid.map(str::to_owned))) {
        return None;
    }
    let encrypted = c
        .workspace
        .room(rid)
        .is_some_and(|e| e.is_encrypted() || e.sub.as_ref().is_some_and(|s| s.e2e_key.is_some()));
    let note = if encrypted {
        t!("scheduled.draft_not_kept_encrypted")
    } else if rustket_core::cache::drafts::too_long(draft) {
        t!("scheduled.draft_not_kept_long")
    } else {
        t!("scheduled.draft_not_kept")
    };
    Some(note.into_owned())
}

fn draft_row(c: &Ctx<'_>, rid: &str, tmid: Option<&str>, text_: &str) -> Element<'static, Msg> {
    let where_ = place(c.workspace, c.prefs, rid, tmid);
    let info = column![
        row![
            icon::sized(Icon::Pencil, 14.0).style(style::text_secondary),
            ellipsis(where_).size(TEXT_SMALL).font(font_semibold()),
        ]
        .spacing(SPACE_1)
        .align_y(Alignment::Center),
        prose(preview(text_, PREVIEW_CHARS))
            .size(TEXT_BODY)
            .wrapping(text::Wrapping::WordOrGlyph),
    ]
    .push(not_kept(c, rid, tmid, text_).map(|note| {
        text(note)
            .size(TEXT_SMALL)
            .style(style::text_secondary)
            .wrapping(text::Wrapping::WordOrGlyph)
    }))
    .spacing(SPACE_1)
    .width(Length::Fill);
    container(
        button(info)
            .padding([SPACE_2, SPACE_4])
            .width(Length::Fill)
            .style(style::button_list_item(false))
            .on_press(Msg::Open {
                rid: rid.to_owned(),
                tmid: tmid.map(str::to_owned),
            }),
    )
    .width(Length::Fill)
    .into()
}

/// When a missed scheduled message was due, with why it was not sent when
/// it came back from the outbox.
pub fn missed_when(time: String, error: Option<&str>) -> String {
    match error {
        Some(e) => format!("{time} · {e}"),
        None => time,
    }
}

#[cfg(test)]
pub(crate) use tests::overflow_shot;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::tree_probe::{long_contents, overflow, shoot};
    use rocketchat::models::{Room, RoomType, Subscription, User, UserRef};
    use rustket_core::Change;

    /// A workspace with the room `R1` named `name`.
    fn ws(name: &str) -> Workspace {
        let mut ws = Workspace::new();
        ws.apply_me(User {
            id: "me".into(),
            username: Some("me".into()),
            ..Default::default()
        });
        ws.apply_room(
            Change::Updated,
            Room {
                id: "R1".into(),
                t: RoomType::Channel,
                name: Some(name.into()),
                ..Default::default()
            },
        );
        ws.apply_subscription(
            Change::Updated,
            Subscription {
                id: "s-R1".into(),
                rid: "R1".into(),
                name: name.into(),
                t: RoomType::Channel,
                open: true,
                u: UserRef {
                    id: "me".into(),
                    username: Some("me".into()),
                    name: None,
                },
                ..Default::default()
            },
        );
        ws
    }

    fn scheduled(msg: &str) -> Scheduled {
        let m = serde_json::from_value(serde_json::json!({"_id": "s1", "rid": "R1", "msg": msg}))
            .unwrap();
        Scheduled::new(m, NOW_MS + 3_600_000)
    }

    /// A fixed "now" (2026-12-03 09:00 UTC), so the pictures do not change
    /// between runs.
    const NOW_MS: i64 = 1_796_288_400_000;

    /// The scheduled row and the draft row of room `room` with text `msg`.
    fn rows(room: &str, msg: &str, prefs: &UiPrefs) -> [Element<'static, Msg>; 2] {
        let ws = ws(room);
        let c = Ctx {
            workspace: &ws,
            prefs,
            local_now: chrono::TimeZone::timestamp_millis_opt(&Local, NOW_MS).unwrap(),
            kept: HashSet::new(),
        };
        [
            DraftsView::new().scheduled_row(&c, &scheduled(msg)),
            draft_row(&c, "R1", None, msg),
        ]
    }

    // A long room name covered Send now, Reschedule, Edit and Delete; a long
    // word in the text ran over them too.
    #[test]
    fn rows_keep_their_tools() {
        let prefs = UiPrefs::default();
        for (name, c) in long_contents() {
            for (room, msg) in [(c.as_str(), "See you at 10"), ("dev", c.as_str())] {
                for width in [210.0, 274.0, 600.0] {
                    for row in rows(room, msg, &prefs) {
                        let o = overflow(row, width, 2000.0);
                        let case = format!("{name} {:?} at {width}", (room.len(), msg.len()));
                        if width >= 600.0 {
                            assert!(o.overdrawn.is_empty(), "{case}: {:?}", o.overdrawn);
                        }
                        assert_eq!(o.ink_beyond, 0, "{case}");
                    }
                }
            }
        }
    }

    /// A draft that goes with the app says so, and why.
    #[test]
    fn a_draft_that_is_not_kept_says_so() {
        fn note(ws: &Workspace, kept: &[DraftKey], tmid: Option<&str>) -> Option<String> {
            note_of(ws, kept, tmid, "a draft")
        }
        fn note_of(
            ws: &Workspace,
            kept: &[DraftKey],
            tmid: Option<&str>,
            draft: &str,
        ) -> Option<String> {
            let c = Ctx {
                workspace: ws,
                prefs: &UiPrefs::default(),
                local_now: Local::now(),
                kept: kept.iter().cloned().collect(),
            };
            not_kept(&c, "R1", tmid, draft)
        }
        let mut ws = ws("dev");
        let kept = [("R1".to_owned(), None)];
        assert_eq!(note(&ws, &kept, None), None);
        assert_eq!(
            note(&ws, &kept, Some("t")).as_deref(),
            Some(&*t!("scheduled.draft_not_kept"))
        );
        let long = "\u{1F980}".repeat(rustket_core::cache::drafts::MAX_DRAFT_CHARS);
        assert_eq!(
            note_of(&ws, &[], None, &long).as_deref(),
            Some(&*t!("scheduled.draft_not_kept"))
        );
        assert_eq!(
            note_of(&ws, &[], None, &format!("{long}x")).as_deref(),
            Some(&*t!("scheduled.draft_not_kept_long"))
        );
        ws.apply_room(
            Change::Updated,
            Room {
                id: "R1".into(),
                encrypted: Some(true),
                ..Default::default()
            },
        );
        assert_eq!(
            note(&ws, &[], None).as_deref(),
            Some(&*t!("scheduled.draft_not_kept_encrypted"))
        );
    }

    /// `s6-ordinary.png` and `s6-long.png` for the overflow pictures.
    pub(crate) fn overflow_shot(dir: &std::path::Path) {
        let prefs = UiPrefs::default();
        let latin = long_contents()[0].1.clone();
        for (file, room, msg) in [
            ("s6-ordinary.png", "dev-backend", "See you at 10"),
            ("s6-long.png", latin.as_str(), latin.as_str()),
        ] {
            shoot(
                iced::widget::Column::with_children(rows(room, msg, &prefs)),
                600.0,
                140.0,
                dir,
                file,
            );
        }
    }
}
