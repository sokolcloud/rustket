//! Modal dialogs of message lists: delete confirmation, report, who reacted,
//! image lightbox.

use std::cell::RefCell;
use std::collections::HashSet;

use iced::widget::{button, column, container, image, row, scrollable, text, text_input};
use iced::{Alignment, ContentFit, Element, Length};
use rust_i18n::t;
use rustket_core::reactions::{self, ReactionGroup, Reactor};
use rustket_ui::icon::Icon;
use rustket_ui::style;
use rustket_ui::theme::{
    SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_BODY, TEXT_CAPTION, TEXT_SMALL, font_semibold,
};
use rustket_ui::widget::{
    danger_button, dialog, ellipsis, icon_button_with, loading_placeholder, reaction_pill,
    sanitize_bidi, secondary_button,
};

use super::interact::Msg as Message;
use super::viewer::ViewerMsg;
use crate::images::Loaded;
use crate::room::ViewCtx;
use crate::room::panel::common;
use crate::room::render::{ImageRef, RenderCtx, RenderState, emoji_element, emoji_piece};

/// The open dialog.
#[derive(Debug, Clone, PartialEq)]
pub enum Dialog {
    Delete {
        mid: String,
        busy: bool,
    },
    Report {
        mid: String,
        description: String,
        busy: bool,
    },
    /// Report the author `uid` (`username`) of a message to the moderators.
    ReportUser {
        uid: String,
        username: String,
        description: String,
        busy: bool,
    },
    /// Who reacted to `mid`; `tab` is one emoji, `None` all of them.
    /// `reacted` follows the message: the view brings it up to date
    /// ([`Reacted::follow`]).
    Reactions {
        mid: String,
        tab: Option<String>,
        reacted: RefCell<Reacted>,
    },
    /// "Remind me about this message".
    Remind {
        mid: String,
        rid: String,
        tmid: Option<String>,
        picker: crate::later::when::WhenPicker,
    },
}

/// Who reacted to a message, grouped once per change of the message (not
/// on every view pass). Names are the message's own (`Reaction.names`);
/// the names the client knows are read for the listed rows only, when they
/// are shown ([`reactor_rows`]).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Reacted {
    pub groups: Vec<ReactionGroup>,
    /// Each reactor once with the emojis they used (the "All" tab), and
    /// whether the message named them at their first reaction.
    pub everyone: Vec<(Reactor, Vec<String>, bool)>,
    /// All reactions (one per user and emoji).
    pub total: usize,
    /// The state of the message the groups were computed from; `None`
    /// before the first computation.
    from: Option<Seen>,
    /// Computations so far.
    computed: u64,
}

/// What [`Reacted`] was computed from: whether the message was there, its
/// `updated_at` (the server sets it on every change of the reactions, at
/// millisecond resolution) and its numbers of emojis and reactions, which
/// also tell two states apart that have no or an equal `updated_at` (two
/// reaction changes in one server millisecond). Left out: a swap or a move
/// between emojis that keeps both counts inside one millisecond.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Seen {
    present: bool,
    updated_at: Option<rocketchat::RcDate>,
    emojis: usize,
    /// Reactions, one per user and emoji; a reaction added or removed at
    /// an equal `updated_at` changes it.
    reactions: usize,
}

impl Reacted {
    /// Brings the groups up to date with `m` as it is now (`None`: the
    /// message is gone, which shows empty groups); a view pass with the
    /// message unchanged costs one step per emoji, nothing that grows with
    /// its reactors.
    pub fn follow(&mut self, m: Option<&rocketchat::models::Message>) {
        let map = m.and_then(|m| m.reactions.as_ref());
        let seen = Seen {
            present: m.is_some(),
            updated_at: m.and_then(|m| m.updated_at),
            emojis: map.map_or(0, |r| r.len()),
            reactions: map.map_or(0, |r| r.values().map(|r| r.usernames.len()).sum()),
        };
        if self.from == Some(seen) {
            return;
        }
        let groups = m
            .map(|m| reactions::groups(m, &rustket_core::presence::Presence::new()))
            .unwrap_or_default();
        // Whether a reactor's first reaction carries the message's name for
        // them: if not, a known name comes before one from a later reaction.
        let mut first: HashSet<&str> = HashSet::new();
        let named: Vec<bool> = groups
            .iter()
            .flat_map(|g| &g.users)
            .filter(|u| first.insert(u.username.as_str()))
            .map(|u| u.name.is_some())
            .collect();
        let everyone = reactions::by_user(&groups)
            .into_iter()
            .zip(named)
            .map(|((u, e), n)| (u, e, n))
            .collect();
        self.total = reactions::total(&groups);
        self.everyone = everyone;
        self.groups = groups;
        self.from = Some(seen);
        self.computed += 1;
    }

    /// How many times the groups were computed.
    #[cfg(test)]
    pub fn computed(&self) -> u64 {
        self.computed
    }
}

/// Most reactors a tab of the reactions dialog lists; "+K" says how many
/// more there are.
pub const DIALOG_REACTORS: usize = 200;

/// A listed reactor: username, the name to show and the emojis they used
/// (empty in one emoji's tab).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReactorRow<'r> {
    pub username: &'r str,
    pub name: Option<&'r str>,
    pub emojis: &'r [String],
}

/// The rows a tab of the reactions dialog lists (at most
/// [`DIALOG_REACTORS`]) and how many it leaves out. A row's name is the
/// message's own for that reaction, else the one `presence` knows now.
pub fn reactor_rows<'r>(
    reacted: &'r Reacted,
    tab: Option<&str>,
    presence: &'r rustket_core::presence::Presence,
) -> (Vec<ReactorRow<'r>>, usize) {
    let known = |u: &str| presence.get_by_username(u).and_then(|e| e.name.as_deref());
    let row = |u: &'r Reactor, emojis: &'r [String], own_first: bool| {
        let own = u.name.as_deref();
        ReactorRow {
            username: &u.username,
            name: if own_first {
                own
            } else {
                known(&u.username).or(own)
            },
            emojis,
        }
    };
    let (rows, total): (Vec<_>, usize) = match tab {
        None => (
            reacted
                .everyone
                .iter()
                .take(DIALOG_REACTORS)
                .map(|(u, e, n)| row(u, e, *n))
                .collect(),
            reacted.everyone.len(),
        ),
        Some(t) => {
            let users = reacted
                .groups
                .iter()
                .find(|g| g.emoji == t)
                .map(|g| g.users.as_slice())
                .unwrap_or_default();
            (
                users
                    .iter()
                    .take(DIALOG_REACTORS)
                    .map(|u| row(u, &[], u.name.is_some()))
                    .collect(),
                users.len(),
            )
        }
    };
    let more = total - rows.len();
    (rows, more)
}

pub const REPORT_INPUT_ID: &str = "timeline-report-description";

pub fn delete(busy: bool) -> Element<'static, Message> {
    dialog(
        t!("room_timeline.delete_title").into_owned(),
        text(t!("room_timeline.delete_body").into_owned()).size(TEXT_BODY),
        vec![
            secondary_button(
                t!("room_timeline.cancel").into_owned(),
                Some(Message::CloseDialog),
            )
            .into(),
            danger_button(
                t!("room_timeline.delete_confirm").into_owned(),
                (!busy).then_some(Message::ConfirmDelete),
            )
            .into(),
        ],
        Some(Message::CloseDialog),
    )
}

/// The reminder dialog: a line of the message and the time picker.
pub fn remind<'a>(
    excerpt: String,
    picker: &'a crate::later::when::WhenPicker,
    ctx: &ViewCtx<'a>,
) -> Element<'a, Message> {
    let now = chrono::Local::now();
    dialog(
        t!("room_timeline.remind_title").into_owned(),
        column![
            text(excerpt).size(TEXT_SMALL).style(style::text_secondary),
            picker
                .view(now, ctx.prefs.morning_hour(), ctx.prefs.clock_24h)
                .map(Message::Remind),
        ]
        .spacing(SPACE_3),
        vec![
            secondary_button(
                t!("room_timeline.cancel").into_owned(),
                Some(Message::CloseDialog),
            )
            .into(),
        ],
        Some(Message::CloseDialog),
    )
}

pub fn report(description: &str, busy: bool) -> Element<'static, Message> {
    report_dialog(
        t!("room_timeline.report_title").into_owned(),
        t!("room_timeline.report_body").into_owned(),
        description,
        busy,
    )
}

/// "Report user": why, sent to the workspace's moderators.
pub fn report_user(username: &str, description: &str, busy: bool) -> Element<'static, Message> {
    report_dialog(
        t!(
            "moderation.report_user_title",
            user = sanitize_bidi(username)
        )
        .into_owned(),
        t!("moderation.report_user_body").into_owned(),
        description,
        busy,
    )
}

fn report_dialog(
    title: String,
    body: String,
    description: &str,
    busy: bool,
) -> Element<'static, Message> {
    let ready = !description.trim().is_empty() && !busy;
    let input = text_input(&t!("room_timeline.report_placeholder"), description)
        .id(REPORT_INPUT_ID)
        .on_input(Message::ReportText)
        .on_submit_maybe(ready.then_some(Message::SubmitReport))
        .padding([SPACE_2, SPACE_3])
        .style(style::text_input);
    dialog(
        title,
        column![
            text(body).size(TEXT_SMALL).style(style::text_secondary),
            input,
        ]
        .spacing(SPACE_3),
        vec![
            secondary_button(
                t!("room_timeline.cancel").into_owned(),
                Some(Message::CloseDialog),
            )
            .into(),
            danger_button(
                t!("room_timeline.report_send").into_owned(),
                ready.then_some(Message::SubmitReport),
            )
            .into(),
        ],
        Some(Message::CloseDialog),
    )
}

/// Who reacted: one tab for all reactions and one per emoji, then the users
/// (a click opens their profile).
pub fn reactions<'a>(
    reacted: &Reacted,
    tab: Option<&str>,
    ctx: &ViewCtx<'a>,
) -> Element<'a, Message> {
    let groups = &reacted.groups;
    let real = common::use_real_names(ctx);
    let rc = RenderCtx {
        interactive: false,
        ..RenderCtx::from_view(ctx, &EMPTY)
    };
    // A tab whose emoji is gone falls back to all.
    let tab = tab.filter(|t| groups.iter().any(|g| g.emoji == *t));
    let close = Message::CloseDialog;
    if groups.is_empty() {
        return dialog(
            t!("room_timeline.reactions_title").into_owned(),
            text(t!("room_timeline.reactions_empty").into_owned())
                .size(TEXT_BODY)
                .style(style::text_hint),
            Vec::new(),
            Some(close),
        );
    }
    let mut tabs: Vec<Element<'a, Message>> = vec![
        button(
            text(t!("room_timeline.reactions_all", count = reacted.total).into_owned())
                .size(TEXT_CAPTION)
                .font(font_semibold()),
        )
        .padding([3, 10])
        .style(style::button_reaction(tab.is_none()))
        .on_press(Message::ReactionsTab(None))
        .into(),
    ];
    for g in groups {
        tabs.push(reaction_pill(
            emoji_element::<Message>(emoji_piece(&g.emoji, &rc), 16.0),
            u32::try_from(g.users.len()).unwrap_or(u32::MAX),
            tab == Some(g.emoji.as_str()),
            Some(Message::ReactionsTab(Some(g.emoji.clone()))),
        ));
    }
    let (rows, more) = reactor_rows(reacted, tab, ctx.workspace.presence());
    let mut list = column![].spacing(2).width(Length::Fill);
    for ReactorRow {
        username,
        name,
        emojis,
    } in rows
    {
        let shown =
            sanitize_bidi(&common::user_display(ctx.workspace, real, username, name)).into_owned();
        let secondary = if real && name.is_some_and(|n| !n.trim().is_empty()) {
            format!("@{username}")
        } else {
            name.unwrap_or_default().to_owned()
        };
        // Without a second line the name is centred with the avatar.
        let avatar = common::user_avatar(ctx, username, &shown, 28.0);
        let mut names = column![ellipsis(shown).size(TEXT_BODY).font(font_semibold())];
        if !secondary.trim().is_empty() {
            names = names.push(
                ellipsis(sanitize_bidi(&secondary).into_owned())
                    .size(TEXT_SMALL)
                    .style(|theme: &iced::Theme| style::text_secondary(theme).color),
            );
        }
        let mut line = row![avatar, names.width(Length::Fill)]
            .spacing(SPACE_2)
            .align_y(Alignment::Center);
        if !emojis.is_empty() {
            let mut used = row![].spacing(SPACE_1).align_y(Alignment::Center);
            for e in emojis {
                used = used.push(emoji_element::<Message>(emoji_piece(e, &rc), 16.0));
            }
            line = line.push(used);
        }
        list = list.push(
            button(line)
                .padding([SPACE_1, SPACE_2])
                .width(Length::Fill)
                .style(style::button_list_item(false))
                .on_press(Message::OpenUser(username.to_owned())),
        );
    }
    if more > 0 {
        list = list.push(
            container(
                text(t!("room_render.reactions_more", count = more).into_owned())
                    .size(TEXT_SMALL)
                    .style(style::text_hint),
            )
            .padding([SPACE_1, SPACE_2]),
        );
    }
    dialog(
        t!("room_timeline.reactions_title").into_owned(),
        column![
            row(tabs).spacing(SPACE_1).wrap().vertical_spacing(SPACE_1),
            container(scrollable(list).height(Length::Shrink))
                .max_height(360)
                .width(Length::Fill),
        ]
        .spacing(SPACE_3),
        Vec::new(),
        Some(close),
    )
}

static EMPTY: RenderState = RenderState::new();

/// Full-window image viewer: fit or 1:1 with zoom, open in browser, save.
pub fn lightbox(
    img: &ImageRef,
    zoom: bool,
    loaded: Option<&Loaded>,
) -> Element<'static, ViewerMsg> {
    let tool =
        |i: Icon, label: String, msg: ViewerMsg, active: bool| -> Element<'static, ViewerMsg> {
            icon_button_with(i, Some(msg), label, active, 32.0)
        };
    let header = row![
        ellipsis(img.title.clone())
            .size(TEXT_BODY)
            .font(font_semibold())
            .width(Length::Fill),
        tool(
            if zoom { Icon::Minimize } else { Icon::ZoomIn },
            if zoom {
                t!("room_timeline.image_fit").into_owned()
            } else {
                t!("room_timeline.image_zoom").into_owned()
            },
            ViewerMsg::ToggleZoom,
            zoom,
        ),
        tool(
            Icon::ExternalLink,
            t!("room_timeline.open_in_viewer").into_owned(),
            ViewerMsg::OpenImageExternally,
            false,
        ),
        tool(
            Icon::Download,
            t!("room_timeline.save_image").into_owned(),
            ViewerMsg::SaveImage,
            false,
        ),
        tool(
            Icon::X,
            t!("room_timeline.close").into_owned(),
            ViewerMsg::CloseImage,
            false
        ),
    ]
    .spacing(SPACE_2)
    .align_y(Alignment::Center);
    let body: Element<'static, ViewerMsg> = match loaded {
        Some(l) if zoom => image::viewer(l.handle.clone())
            .width(Length::Fill)
            .height(Length::Fill)
            .min_scale(0.25)
            .max_scale(8.0)
            .into(),
        Some(l) => container(
            image(l.handle.clone())
                .content_fit(ContentFit::ScaleDown)
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .center(Length::Fill)
        .into(),
        None => loading_placeholder(None),
    };
    let size = loaded
        .map(|l| format!("{} × {}", l.width, l.height))
        .unwrap_or_default();
    container(
        column![
            header,
            container(body).height(Length::Fill).width(Length::Fill),
            text(size).size(TEXT_SMALL).style(style::text_hint),
        ]
        .spacing(SPACE_3),
    )
    .padding(SPACE_4)
    .width(Length::Fill)
    .height(Length::Fill)
    .style(style::container_modal)
    .into()
}
