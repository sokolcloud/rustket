//! Rendering of the Later view: tabs, rows (the timeline's row layout with
//! the shared body renderer) and the view's dialogs.

use std::time::Instant;

use crate::i18n::t;
use chrono::{DateTime, Local};
use iced::widget::{button, checkbox, column, container, row, scrollable};
use iced::{Alignment, Element, Length};
use rocketchat::ServerUrl;
use rocketchat::models::Message as RcMessage;
use rustket_core::config::UiPrefs;
use rustket_core::later::LaterStatus;
use rustket_core::room_list::{self, Avatar};
use rustket_core::workspace::{LaterRow, LaterTab};
use rustket_core::{ServerId, Workspace};
use rustket_ui::icon::{self, Icon};
use rustket_ui::style;
use rustket_ui::theme::{
    SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_BODY, TEXT_CAPTION, TEXT_SMALL, font_semibold,
};
use rustket_ui::widget::{
    AvatarShape, MessageRowProps, TooltipPosition, avatar, danger_button, dialog, empty_state,
    header_bar, icon_button, icon_button_with, keyed_list, message_row, message_tools, modal_keyed,
    prose, secondary_button, text, tooltip,
};

use super::{Dialog, LaterView, Msg};
use crate::images::{self, Images};
use crate::room::ViewCtx;
use crate::room::panel::common;
use crate::room::render::{self, RenderCtx, plural};
use crate::room::timeline::ViewerMsg;
use crate::room::timeline::list::{Common, id_key, kept_row};
use crate::workspace::service_sync::Status;

/// Id of the list's scrollable.
const LIST_ID: &str = "later-list";

fn row_id(mid: &str) -> iced::widget::Id {
    iced::widget::Id::from(format!("later-row-{mid}"))
}

/// Scrolls the list so that the row of `mid` shows (in the middle, like a
/// message the timeline jumps to).
pub fn reveal<M: Send + 'static>(mid: &str) -> iced::Task<M> {
    crate::room::timeline::list::reveal(iced::widget::Id::new(LIST_ID), row_id(mid), false)
}

/// What the view reads besides its state.
pub struct Ctx<'a> {
    pub server_id: &'a ServerId,
    pub server: &'a ServerUrl,
    pub workspace: &'a Workspace,
    pub images: &'a Images,
    pub prefs: &'a UiPrefs,
    /// The session is connected (unstarring needs it).
    pub online: bool,
    /// Sync state of the Later and reminder keys (the worse of both).
    pub sync: Status,
    /// Rooms scanned for starred messages / to scan, while scans run.
    pub scanning: Option<(usize, usize)>,
    pub now: Instant,
    pub local_now: DateTime<Local>,
}

impl<'a> Ctx<'a> {
    /// The room context of a body (`rid` lives as long as the data).
    fn view_ctx(&self, rid: &'a str) -> ViewCtx<'a> {
        ViewCtx {
            server_id: self.server_id,
            server: self.server,
            rid,
            workspace: self.workspace,
            images: self.images,
            prefs: self.prefs,
            connected: self.online,
            panel: None,
            uncovered: 0,
            now: self.now,
        }
    }

    fn room_ctx<'r>(&'r self, rid: &'r str) -> ViewCtx<'r> {
        ViewCtx {
            server_id: self.server_id,
            server: self.server,
            rid,
            workspace: self.workspace,
            images: self.images,
            prefs: self.prefs,
            connected: self.online,
            panel: None,
            uncovered: 0,
            now: self.now,
        }
    }

    fn use_real(&self) -> bool {
        self.workspace.use_real_names(self.prefs.use_real_names)
    }

    fn room_name(&self, rid: &str) -> String {
        self.workspace
            .room(rid)
            .map(|e| room_list::display_name(self.workspace, e, self.use_real()))
            .unwrap_or_default()
    }

    fn moment(&self, at_ms: i64) -> String {
        crate::format::moment(at_ms, self.local_now, self.prefs.clock_24h)
    }

    fn now_ms(&self) -> i64 {
        self.local_now.timestamp_millis()
    }
}

/// The place of a child in the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    Row(u64),
    More,
    Clear,
}

/// A row, whole: its `lazy` key, and what it is built from beside the body,
/// for which `body` stands, and the face.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Row {
    /// [`Common::body_key`]; [`Common::view_key`] without a message.
    body: u64,
    rid: String,
    mid: String,
    selected: bool,
    /// `None`: a reminder set on another device whose message this one has not
    /// seen.
    message: Option<Shown>,
    /// The room's name.
    room: String,
    in_thread: bool,
    /// Index of the thread's or the room's flag.
    flag: Option<usize>,
    /// When it is due and when it reminds, and whether that is past.
    due: Option<(String, bool)>,
    reminder: Option<(String, bool)>,
    tools: Tools,
}

/// The line over a message, and the message.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Shown {
    name: String,
    username: String,
    face: images::State,
    time: String,
    edited: bool,
    encrypted: bool,
}

/// What the buttons under the pointer depend on, with the row's reminder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Tools {
    starred: bool,
    status: LaterStatus,
    /// In the tab of the reminders.
    reminders: bool,
    online: bool,
}

fn tab_label(t: LaterTab) -> String {
    match t {
        LaterTab::InProgress => t!("later.tab_in_progress"),
        LaterTab::Reminders => t!("later.tab_reminders"),
        LaterTab::Done => t!("later.tab_done"),
        LaterTab::Archived => t!("later.tab_archived"),
    }
    .into_owned()
}

fn chip(icon_: Icon, label: String, danger: bool) -> Element<'static, Msg> {
    let style = if danger {
        style::text_danger
    } else {
        style::text_secondary
    };
    row![
        icon::sized(icon_, 12.0).style(style),
        text(label).size(TEXT_CAPTION).style(style),
    ]
    .spacing(SPACE_1)
    .align_y(Alignment::Center)
    .into()
}

impl Row {
    /// The chips under a row's author line: room, due date, reminder.
    fn chips(&self) -> Element<'static, Msg> {
        let place = if self.in_thread {
            t!("later.thread_in", room = self.room.as_str()).into_owned()
        } else {
            self.room.clone()
        };
        let what = if self.tools.starred {
            Icon::Star
        } else {
            Icon::Bell
        };
        let mut chips = row![chip(what, place, false)]
            .spacing(SPACE_3)
            .align_y(Alignment::Center);
        if let Some(flag) = self.flag {
            chips = chips.push(rustket_ui::widget::flag_glyph(flag, 10.0));
        }
        if let Some((time, past)) = &self.due {
            let label = if *past {
                t!("later.overdue", time = time.as_str())
            } else {
                t!("later.due_on", time = time.as_str())
            };
            chips = chips.push(chip(Icon::CalendarClock, label.into_owned(), *past));
        }
        if let Some((time, past)) = &self.reminder {
            chips = chips.push(chip(Icon::AlarmClock, time.clone(), *past));
        }
        chips.into()
    }

    fn toolbar(&self) -> Element<'static, Msg> {
        let mid = &self.mid;
        let tools = self.tools;
        let tool = |icon_: Icon, label: String, on: Option<Msg>| -> (char, Element<'static, Msg>) {
            let button = icon_button_with(icon_, on, label, false, 28.0);
            // "Remind me" and "Change reminder" are one button.
            let key = match icon_ {
                Icon::Clock => Icon::AlarmClock,
                other => other,
            };
            (char::from(key), button)
        };
        let mut t = vec![tool(
            Icon::ArrowUpRight,
            t!("later.act_open").into_owned(),
            Some(Msg::Open(mid.clone())),
        )];
        if tools.starred && !tools.reminders {
            match tools.status {
                LaterStatus::InProgress => {
                    t.push(tool(
                        Icon::CircleCheck,
                        t!("later.act_done").into_owned(),
                        Some(Msg::SetStatus(mid.clone(), LaterStatus::Done)),
                    ));
                    t.push(tool(
                        Icon::Archive,
                        t!("later.act_archive").into_owned(),
                        Some(Msg::SetStatus(mid.clone(), LaterStatus::Archived)),
                    ));
                }
                LaterStatus::Done | LaterStatus::Archived => t.push(tool(
                    Icon::RotateCcw,
                    t!("later.act_reopen").into_owned(),
                    Some(Msg::SetStatus(mid.clone(), LaterStatus::InProgress)),
                )),
            }
            t.push(tool(
                Icon::CalendarClock,
                t!("later.act_due").into_owned(),
                Some(Msg::Due(mid.clone())),
            ));
        }
        if self.reminder.is_some() {
            if tools.reminders {
                t.push(tool(
                    Icon::AlarmClockPlus,
                    t!("later.act_snooze_60").into_owned(),
                    Some(Msg::Snooze(mid.clone(), 60)),
                ));
            }
            t.push(tool(
                Icon::AlarmClock,
                t!("later.act_edit_reminder").into_owned(),
                Some(Msg::Remind(mid.clone())),
            ));
            t.push(tool(
                Icon::AlarmClockOff,
                t!("later.act_remove_reminder").into_owned(),
                Some(Msg::RemoveReminder(mid.clone())),
            ));
        } else {
            t.push(tool(
                Icon::Clock,
                t!("later.act_remind").into_owned(),
                Some(Msg::Remind(mid.clone())),
            ));
        }
        if tools.starred {
            let label = if tools.online {
                t!("later.act_remove").into_owned()
            } else {
                format!("{} ({})", t!("later.act_remove"), t!("later.not_connected"))
            };
            t.push(tool(
                Icon::StarOff,
                label,
                tools.online.then(|| Msg::Unstar(mid.clone())),
            ));
        }
        // After the press that takes its own button away the focus is on
        // "Remind me", which only asks for a time.
        message_tools(t, &[Icon::Clock, Icon::AlarmClock])
    }

    /// The row with the shared body of its message.
    fn view(&self, m: Option<(&RcMessage, &RenderCtx<'_>)>) -> Element<'static, Msg> {
        let (chips, toolbar) = (self.chips(), self.toolbar());
        let mut p = match (&self.message, m) {
            (Some(shown), Some((m, rc))) => {
                let rid = self.rid.clone();
                let body: Element<'static, Msg> = if shown.encrypted {
                    text(t!("later.encrypted").into_owned())
                        .size(TEXT_BODY)
                        .style(style::text_hint)
                        .into()
                } else {
                    render::message_body_with(m, rc).map(move |v| Msg::View {
                        rid: rid.clone(),
                        m: ViewerMsg::Render(v),
                    })
                };
                let user = Avatar::User {
                    username: shown.username.clone(),
                };
                let name = shown.name.as_str();
                let src = rc.images.avatar(rc.server_id, rc.server, &user, name);
                let mut p = MessageRowProps::new(
                    avatar(src, 36.0, AvatarShape::Rounded),
                    name,
                    shown.time.clone(),
                    column![body, chips].spacing(SPACE_1),
                );
                p.edited = shown.edited;
                p.edited_label = t!("room_timeline.edited").into_owned();
                p
            }
            // Only where it is.
            _ => MessageRowProps::new(
                container(icon::sized(Icon::Bell, 20.0).style(style::text_hint)).center_x(36.0),
                t!("later.message_in", room = self.room.as_str()).into_owned(),
                String::new(),
                chips,
            ),
        };
        p.actions_toolbar = Some(toolbar);
        p.is_selected = self.selected;
        let press = Msg::Select(self.mid.clone());
        container(iced::widget::mouse_area(message_row(p)).on_press(press))
            .id(row_id(&self.mid))
            .into()
    }
}

impl LaterView {
    pub fn view<'a>(&'a self, c: &Ctx<'a>) -> Element<'a, Msg> {
        let counts = self.counts(c.workspace);
        let tabs = row(LaterTab::ALL.iter().zip(counts).map(|(t, n)| {
            let label = if n > 0 && matches!(t, LaterTab::InProgress | LaterTab::Reminders) {
                format!("{} ({n})", tab_label(*t))
            } else {
                tab_label(*t)
            };
            button(text(label).size(TEXT_SMALL).font(font_semibold()))
                .padding([4.0, SPACE_3])
                .style(style::button_reaction(self.tab == *t))
                .on_press(Msg::Tab(*t))
                .into()
        }))
        .spacing(SPACE_2)
        .align_y(Alignment::Center);
        let actions = vec![
            icon_button(Icon::RefreshCw, Some(Msg::Refresh), t!("later.refresh")),
            icon_button(Icon::X, Some(Msg::Close), t!("later.close")),
        ];
        let header = header_bar(
            Some(icon::sized(Icon::BookmarkCheck, 18.0).into()),
            t!("later.title").into_owned(),
            None,
            actions,
        );
        let mut top = column![container(tabs).padding([SPACE_2, SPACE_4])].spacing(SPACE_1);
        match &c.sync {
            Status::Synced => {}
            Status::Pending => {
                top = top.push(
                    container(
                        text(t!("later.sync_pending").into_owned())
                            .size(TEXT_CAPTION)
                            .style(style::text_hint),
                    )
                    .padding([0.0, SPACE_4]),
                )
            }
            Status::Failed(e) => {
                top = top.push(
                    container(
                        text(t!("later.sync_failed", error = e.as_str()).into_owned())
                            .size(TEXT_CAPTION)
                            .style(style::text_danger),
                    )
                    .padding([0.0, SPACE_4]),
                )
            }
        }
        if let Some((done, total)) = c.scanning.filter(|_| self.tab != LaterTab::Reminders) {
            top = top.push(
                container(
                    text(t!("later.scanning", done = done, total = total).into_owned())
                        .size(TEXT_CAPTION)
                        .style(style::text_hint),
                )
                .padding([0.0, SPACE_4]),
            );
        }
        let body = self.list(c);
        let main = column![header, top, body]
            .width(Length::Fill)
            .height(Length::Fill);
        let user = self
            .user
            .as_ref()
            .map(|u| u.view(&c.view_ctx(&u.rid)).map(Msg::User));
        let main = crate::room::panel::user_info::beside(main.into(), user);
        let (overlay, dismiss) = match self.overlay(c) {
            Some((k, e)) => (Some((k, e)), Some(Msg::CloseDialog)),
            None => match self.lightbox(c) {
                Some((e, d)) => (Some((4, e)), Some(d)),
                None => (None, None),
            },
        };
        container(modal_keyed(main, overlay, dismiss))
            .style(style::container_room)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn list<'a>(&'a self, c: &Ctx<'a>) -> Element<'a, Msg> {
        let ws = c.workspace;
        if self.tab != LaterTab::Reminders && !ws.settings().allow_starring() {
            return container(empty_state(
                Icon::StarOff,
                t!("later.starring_off"),
                String::new(),
            ))
            .center(Length::Fill)
            .into();
        }
        let rows = self.rows(ws);
        if rows.is_empty() {
            let (icon_, title, body) = match self.tab {
                LaterTab::InProgress => (
                    Icon::BookmarkCheck,
                    t!("later.empty_title"),
                    t!("later.empty_body"),
                ),
                LaterTab::Reminders => (
                    Icon::Clock,
                    t!("later.empty_reminders_title"),
                    t!("later.empty_reminders_body"),
                ),
                LaterTab::Done | LaterTab::Archived => {
                    (Icon::Inbox, t!("later.empty_other"), "".into())
                }
            };
            return container(empty_state(icon_, title, body))
                .center(Length::Fill)
                .into();
        }
        // After a row that left the focus is never on "Remove reminder" or
        // "Remove from Later" of another message.
        let mut col = keyed_list()
            .keep_focus(
                |key| matches!(key, Key::Row(_)),
                &[Icon::AlarmClock, Icon::Clock, Icon::ArrowUpRight],
            )
            .never_on(&[Icon::AlarmClockOff, Icon::StarOff])
            .width(Length::Fill);
        let common = Common::new(&c.room_ctx(""), "");
        for r in rows.iter().take(self.shown) {
            col = col.push(Key::Row(id_key(&r.mid)), self.row(c, &common, r));
        }
        let left = rows.len().saturating_sub(self.shown);
        if left > 0 {
            col = col.push(
                Key::More,
                container(secondary_button(
                    t!("later.show_more", count = left.min(super::PAGE)),
                    Some(Msg::ShowMore),
                ))
                .center_x(Length::Fill)
                .padding(SPACE_2),
            );
        }
        if self.tab == LaterTab::Done {
            let clear =
                secondary_button(t!("later.clear_done"), c.online.then_some(Msg::ClearDone))
                    .icon(Icon::Trash2);
            let clear: Element<'a, Msg> = if c.online {
                clear.into()
            } else {
                tooltip(clear, t!("later.not_connected"), TooltipPosition::Top)
            };
            col = col.push(Key::Clear, container(clear).padding([SPACE_3, SPACE_4]));
        }
        scrollable(col)
            .id(iced::widget::Id::new(LIST_ID))
            .height(Length::Fill)
            .into()
    }

    fn row<'a>(&'a self, c: &Ctx<'a>, common: &Common, r: &LaterRow) -> Element<'a, Msg> {
        let m = c.workspace.later_message(&r.mid);
        let row = self.row_of(c, common, r, m);
        let body = m.map(|m| (m, self.viewer.rc(&c.view_ctx(&m.rid))));
        kept_row(row, c.prefs.zoom, move |row: &Row| {
            row.view(body.as_ref().map(|(m, rc)| (*m, rc)))
        })
    }

    /// What the row of `r` with its message `m` shows. All it reads of the app
    /// is read here.
    fn row_of(&self, c: &Ctx<'_>, common: &Common, r: &LaterRow, m: Option<&RcMessage>) -> Row {
        let ws = c.workspace;
        let now = c.now_ms();
        let flag = r
            .tmid
            .as_deref()
            .and_then(|t| ws.thread_flag(t))
            .or_else(|| ws.room_flag(&r.rid));
        let moment = |at: i64| (c.moment(at), at <= now);
        let shown = |m: &RcMessage| {
            let vc = c.room_ctx(&m.rid);
            let username = m.u.username.clone().unwrap_or_default();
            let name = m
                .alias
                .clone()
                .filter(|a| !a.is_empty())
                .unwrap_or_else(|| {
                    common::user_display(ws, c.use_real(), &username, m.u.name.as_deref())
                });
            let user = Avatar::User {
                username: username.clone(),
            };
            Shown {
                name,
                username,
                face: c.images.state(&Images::avatar_url(c.server, &user)),
                time: common::time_label(m.ts, &vc),
                edited: m.edited_at.is_some(),
                encrypted: crate::e2e::shown::undecrypted(m),
            }
        };
        Row {
            body: match m {
                Some(m) => common.in_room(ws, &m.rid).body_key(
                    &c.room_ctx(&m.rid),
                    m,
                    self.viewer.render.key(&m.id),
                ),
                None => common.view_key(),
            },
            // Of the message, where there is one: its room is the one its
            // links and pictures belong to.
            rid: m.map_or(&r.rid, |m| &m.rid).clone(),
            mid: r.mid.clone(),
            selected: self.selected.as_deref() == Some(r.mid.as_str()),
            message: m.map(shown),
            room: c.room_name(&r.rid),
            in_thread: r.tmid.is_some(),
            flag: flag.map(|f| f.index()),
            due: r.due_ms.filter(|_| r.starred).map(moment),
            reminder: r.reminder_ms.map(moment),
            tools: Tools {
                starred: r.starred,
                status: r.status,
                reminders: self.tab == LaterTab::Reminders,
                online: c.online,
            },
        }
    }

    /// The image lightbox of a row's body, with the message closing it.
    fn lightbox(&self, c: &Ctx<'_>) -> Option<(Element<'static, Msg>, Msg)> {
        let rid = self.image_rid.clone()?;
        let e = self.viewer.overlay(&c.room_ctx(&rid))?;
        let r2 = rid.clone();
        Some((
            e.map(move |m| Msg::View { rid: r2.clone(), m }),
            Msg::View {
                rid,
                m: crate::room::timeline::ViewerMsg::CloseImage,
            },
        ))
    }

    /// The open dialog with a key for the modal.
    fn overlay<'a>(&'a self, c: &Ctx<'_>) -> Option<(u8, Element<'a, Msg>)> {
        let close = Msg::CloseDialog;
        match self.dialog.as_ref()? {
            Dialog::Remind { mid, picker, .. } => {
                let content = column![
                    excerpt(c, mid),
                    picker
                        .view(c.local_now, c.prefs.morning_hour(), c.prefs.clock_24h)
                        .map(Msg::Picker),
                ]
                .spacing(SPACE_3);
                Some((
                    1,
                    dialog(
                        t!("room_timeline.remind_title").into_owned(),
                        content,
                        vec![super::when::cancel(close.clone())],
                        Some(close),
                    ),
                ))
            }
            Dialog::Due {
                mid,
                picker,
                also_remind,
                ..
            } => {
                let content = column![
                    excerpt(c, mid),
                    picker
                        .view(c.local_now, c.prefs.morning_hour(), c.prefs.clock_24h)
                        .map(Msg::Picker),
                    checkbox(*also_remind)
                        .label(t!("later.due_also_remind").into_owned())
                        .on_toggle(Msg::AlsoRemind)
                        .text_size(TEXT_SMALL),
                ]
                .spacing(SPACE_3);
                Some((
                    2,
                    dialog(
                        t!("later.due_title").into_owned(),
                        content,
                        vec![super::when::cancel(close.clone())],
                        Some(close),
                    ),
                ))
            }
            Dialog::ClearDone(items) => {
                let n = items.len() as u64;
                Some((
                    3,
                    dialog(
                        t!("later.clear_done_title").into_owned(),
                        text(
                            t!(format!("later.clear_done_body_{}", plural(n)), count = n)
                                .into_owned(),
                        )
                        .size(TEXT_BODY),
                        vec![
                            super::when::cancel(close.clone()),
                            danger_button(
                                t!("later.clear_done_confirm").into_owned(),
                                c.online.then_some(Msg::ConfirmClearDone),
                            )
                            .into(),
                        ],
                        Some(close),
                    ),
                ))
            }
        }
    }
}

/// One line of the message a dialog is about.
fn excerpt(c: &Ctx<'_>, mid: &str) -> Element<'static, Msg> {
    let line = match c.workspace.later_message(mid) {
        Some(m) if crate::e2e::shown::undecrypted(m) => t!("later.encrypted").into_owned(),
        Some(m) => crate::room::ForwardRef::of(m).excerpt,
        None => String::new(),
    };
    prose(line)
        .size(TEXT_SMALL)
        .style(style::text_secondary)
        .into()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// What a row's buttons are there for is part of what it is.
    #[test]
    fn a_row_is_of_its_buttons() {
        let (sid, url) = (
            ServerId("s".into()),
            ServerUrl::parse("http://localhost:3999").unwrap(),
        );
        let (images, prefs, ws) = (Images::new(None), UiPrefs::default(), Workspace::new());
        let first = LaterRow {
            mid: "m".into(),
            rid: "r".into(),
            tmid: None,
            starred: true,
            status: LaterStatus::InProgress,
            due_ms: None,
            reminder_ms: None,
            ts_ms: None,
        };
        let row = |online: bool, tab: LaterTab, r: &LaterRow| {
            let c = Ctx {
                server_id: &sid,
                server: &url,
                workspace: &ws,
                images: &images,
                prefs: &prefs,
                online,
                sync: Status::Synced,
                scanning: None,
                now: Instant::now(),
                local_now: Local::now(),
            };
            let common = Common::new(&c.room_ctx(""), "");
            let mut row = LaterView::new(tab).row_of(&c, &common, r, None);
            // The minute may change between two rows.
            row.body = 0;
            row
        };
        let of = |r: &LaterRow| row(true, LaterTab::InProgress, r);
        assert_eq!(of(&first), of(&first));
        assert_ne!(
            of(&first),
            row(false, LaterTab::InProgress, &first),
            "the connection"
        );
        assert_ne!(
            of(&first),
            row(true, LaterTab::Reminders, &first),
            "the tab"
        );
        let other = |change: fn(&mut LaterRow)| {
            let mut r = first.clone();
            change(&mut r);
            r
        };
        assert_ne!(of(&first), of(&other(|r| r.starred = false)), "the star");
        let done = other(|r| r.status = LaterStatus::Done);
        assert_ne!(of(&first), of(&done), "the status");
        let thread = other(|r| r.tmid = Some("t".into()));
        assert_ne!(of(&first), of(&thread), "a thread");
    }
}
