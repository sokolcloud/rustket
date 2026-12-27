//! Modal dialogs of message lists: delete confirmation, report, who reacted,
//! who has read it, image lightbox.

use std::cell::RefCell;
use std::collections::HashSet;

use crate::i18n::t;
use iced::alignment::Horizontal;
use iced::widget::{button, column, container, image, row, scrollable, space, text_input};
use iced::{Alignment, ContentFit, Element, Length};
use rocketchat::RcDate;
use rocketchat::models::ReadReceipt;
use rustket_core::reactions::{self, ReactionGroup, Reactor};
use rustket_core::receipts::{Readers, ReceiptsFailure};
use rustket_ui::icon::Icon;
use rustket_ui::style;
use rustket_ui::theme::{
    SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_BODY, TEXT_CAPTION, TEXT_SMALL, font_semibold,
};
use rustket_ui::widget::{
    AvatarShape, avatar, danger_button, dialog, ellipsis, empty_state, hover_box, icon_button_with,
    loading_placeholder, prose, reaction_pill, secondary_button, shown_name, side_keys, spinner,
    text, text::is_blank,
};

use super::interact::Msg as Message;
use super::pictures::{Older, Walk, Way};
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
    /// Who has read `mid`; `seq` drops answers of an earlier load.
    /// `loaded_unread`: the message was not read by everyone when the list
    /// was asked for (it is asked again once it is).
    ReadReceipts {
        mid: String,
        seq: u64,
        state: ReceiptsState,
        loaded_unread: bool,
        /// The filter field (more than [`RECEIPTS_FILTER_FROM`] readers).
        filter: String,
        /// Matching readers listed.
        shown: usize,
        tab: ReceiptsTab,
        /// The room's members, for the "Not yet" tab.
        members: MembersState,
    },
}

/// The readers list of the read receipts dialog.
#[derive(Debug, Clone, PartialEq)]
pub enum ReceiptsState {
    Loading,
    Loaded(Readers),
    /// Why, and the text the dialog shows.
    Failed(ReceiptsFailure, String),
}

/// The tab of the read receipts dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiptsTab {
    Read,
    /// Members without a receipt ([`MembersView::Tab`]).
    NotRead,
}

/// The room's members of the read receipts dialog: asked once with the
/// readers, only while the message is not read by everyone.
#[derive(Debug, Clone, PartialEq)]
pub enum MembersState {
    /// Not asked: the message was read by everyone.
    None,
    /// Asked with the dialog's load `seq`.
    Loading(u64),
    /// The first [`NOT_READ_MEMBERS`] members and the room's member count.
    Loaded(Vec<rocketchat::models::UserSummary>, u64),
    Failed,
}

/// Members above which the dialog has no "Not yet" tab.
pub const NOT_READ_MEMBERS: u64 = 100;

/// What the read receipts dialog shows of the members without a receipt.
#[derive(Debug, Clone, PartialEq)]
pub enum MembersView {
    /// Nothing: read by everyone, or the readers or members not loaded.
    Hidden,
    /// The "Not yet" tab with these members.
    Tab(Vec<rustket_core::receipts::NotRead>),
    /// More members than [`NOT_READ_MEMBERS`], or fewer listed than the
    /// room has: their count.
    TooMany(u64),
    /// Every member listed has a receipt (the server waits for one it does
    /// not list, such as a deactivated account).
    NoneListed,
    /// The members could not be listed.
    Failed,
}

/// Readers the read receipts dialog lists at first and adds per "Show more".
pub const DIALOG_RECEIPTS: usize = 200;
/// Readers above which the read receipts dialog has a filter field.
pub const RECEIPTS_FILTER_FROM: usize = 12;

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
            reactions: m.map_or(0, |m| {
                m.reactions
                    .iter()
                    .flatten()
                    .map(|(k, _)| rustket_core::own_state::reaction_count(m, k))
                    .sum()
            }),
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
            reacted.everyone.len()
                + reacted
                    .groups
                    .iter()
                    .map(|g| g.count.saturating_sub(g.users.len()))
                    .sum::<usize>(),
        ),
        Some(t) => {
            let group = reacted.groups.iter().find(|g| g.emoji == t);
            let users = group.map(|g| g.users.as_slice()).unwrap_or_default();
            (
                users
                    .iter()
                    .take(DIALOG_REACTORS)
                    .map(|u| row(u, &[], u.name.is_some()))
                    .collect(),
                group.map_or(0, |g| g.count),
            )
        }
    };
    let more = total.saturating_sub(rows.len());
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
            prose(excerpt).size(TEXT_SMALL).style(style::text_secondary),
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
        t!("moderation.report_user_title", user = shown_name(username)).into_owned(),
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
            u32::try_from(g.count).unwrap_or(u32::MAX),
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
            shown_name(&common::user_display(ctx.workspace, real, username, name)).into_owned();
        let secondary = if real && name.is_some_and(|n| !is_blank(n)) {
            format!("@{username}")
        } else {
            name.unwrap_or_default().to_owned()
        };
        // Without a second line the name is centred with the avatar.
        let avatar = common::user_avatar(ctx, username, &shown, 28.0);
        let mut names = column![ellipsis(shown).size(TEXT_BODY).font(font_semibold())];
        if !secondary.trim().is_empty() {
            names = names.push(
                ellipsis(shown_name(&secondary).into_owned())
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

/// When a reader read the message: the time today, else date and time.
pub fn reader_time(
    ts: Option<RcDate>,
    now: chrono::DateTime<chrono::Local>,
    ctx: &ViewCtx<'_>,
) -> String {
    use chrono::TimeZone;
    let Some(ts) = ts else {
        return String::new();
    };
    let Some(local) = chrono::Local
        .timestamp_millis_opt(ts.timestamp_millis())
        .single()
    else {
        return String::new();
    };
    if local.date_naive() == now.date_naive() {
        super::row::time_label(Some(ts), ctx.prefs.clock_24h)
    } else {
        common::date_time_label(ts, ctx)
    }
}

/// The name a reader row shows and its second line (`@username` under a
/// real name).
fn reader_names(r: &ReadReceipt, real: bool, ctx: &ViewCtx<'_>) -> (String, Option<String>) {
    let Some(user) = r.user.as_ref() else {
        return (t!("room_timeline.receipts_unknown_user").into_owned(), None);
    };
    let name = user.name.as_deref().filter(|n| !is_blank(n));
    match user.username.as_deref().filter(|u| !is_blank(u)) {
        Some(username) => {
            let shown = common::user_display(ctx.workspace, real, username, name);
            let second = (real && name.is_some()).then(|| format!("@{username}"));
            (shown, second)
        }
        None => (
            name.map_or_else(
                || t!("room_timeline.receipts_unknown_user").into_owned(),
                str::to_owned,
            ),
            None,
        ),
    }
}

/// One reader: avatar, name (and `@username`), when; a click opens the
/// profile of a reader with a username.
fn reader_row<'a>(
    r: &ReadReceipt,
    real: bool,
    now: chrono::DateTime<chrono::Local>,
    ctx: &ViewCtx<'a>,
) -> Element<'a, Message> {
    let (shown, second) = reader_names(r, real, ctx);
    let shown = shown_name(&shown).into_owned();
    let username = r
        .user
        .as_ref()
        .and_then(|u| u.username.as_deref())
        .filter(|u| !is_blank(u));
    let face = match username {
        Some(u) => common::user_avatar(ctx, u, &shown, 28.0),
        None => avatar(
            ctx.images.avatar(
                ctx.server_id,
                ctx.server,
                &rustket_core::room_list::Avatar::UserId {
                    uid: r.user_id.clone(),
                },
                &shown,
            ),
            28.0,
            AvatarShape::Rounded,
        )
        .into(),
    };
    let mut names = column![ellipsis(shown).size(TEXT_BODY).font(font_semibold())];
    if let Some(second) = second {
        names = names.push(
            ellipsis(shown_name(&second).into_owned())
                .size(TEXT_SMALL)
                .style(|theme: &iced::Theme| style::text_secondary(theme).color),
        );
    }
    let line = row![
        face,
        names.width(Length::Fill),
        text(reader_time(r.ts, now, ctx))
            .size(TEXT_CAPTION)
            .wrapping(text::Wrapping::None)
            .style(style::text_hint),
    ]
    .spacing(SPACE_2)
    .align_y(Alignment::Center);
    match username {
        Some(u) => button(line)
            .padding([SPACE_1, SPACE_2])
            .width(Length::Fill)
            .style(style::button_list_item(false))
            .on_press(Message::OpenUser(u.to_owned()))
            .into(),
        None => container(line)
            .padding([SPACE_1, SPACE_2])
            .width(Length::Fill)
            .into(),
    }
}

/// Who has read a message: whether everyone has (`unread`: not yet, as the
/// timeline holds the message), then the readers, oldest first, with a
/// filter above more than [`RECEIPTS_FILTER_FROM`] and "Show more" below the
/// first `shown` matches.
pub fn read_receipts<'a>(
    state: &'a ReceiptsState,
    unread: bool,
    filter: &str,
    shown: usize,
    ctx: &ViewCtx<'a>,
) -> Element<'a, Message> {
    dialog(
        t!("room_timeline.receipts_title").into_owned(),
        receipts_body(state, unread, filter, shown, ctx),
        Vec::new(),
        Some(Message::CloseDialog),
    )
}

/// The body of [`read_receipts`].
fn receipts_body<'a>(
    state: &'a ReceiptsState,
    unread: bool,
    filter: &str,
    shown: usize,
    ctx: &ViewCtx<'a>,
) -> Element<'a, Message> {
    let status = text(if unread {
        t!("room_timeline.receipt_not_everyone").into_owned()
    } else {
        t!("room_timeline.receipt_everyone").into_owned()
    })
    .size(TEXT_SMALL)
    .style(style::text_secondary);
    let body: Element<'a, Message> = match state {
        ReceiptsState::Loading => common::loading(),
        ReceiptsState::Failed(failure, why) => {
            let mut col = column![
                text(why.clone())
                    .size(TEXT_BODY)
                    .style(style::text_secondary)
            ]
            .spacing(SPACE_3);
            // The other answers do not change on a second try.
            if matches!(
                failure,
                ReceiptsFailure::RateLimited | ReceiptsFailure::Other
            ) {
                col = col.push(secondary_button(
                    t!("room_timeline.retry").into_owned(),
                    Some(Message::ReceiptsRetry),
                ));
            }
            col.into()
        }
        ReceiptsState::Loaded(readers) if readers.total == 0 => text(if unread {
            t!("room_timeline.receipts_none_yet").into_owned()
        } else {
            t!("room_timeline.receipts_no_list").into_owned()
        })
        .size(TEXT_BODY)
        .style(style::text_hint)
        .into(),
        ReceiptsState::Loaded(readers) => readers_list(
            column![
                text(t!("room_timeline.receipts_read", count = readers.total).into_owned())
                    .size(TEXT_CAPTION)
                    .font(font_semibold())
            ],
            readers,
            filter,
            shown,
            ctx,
        ),
    };
    column![status, body].spacing(SPACE_3).into()
}

/// [`read_receipts`] with the room's members (S9), while the message is not
/// read by everyone: the "Read" and "Not yet" tabs once both lists are
/// loaded, or under the readers why no member is listed.
pub fn read_receipts_with_members<'a>(
    state: &'a ReceiptsState,
    unread: bool,
    filter: &str,
    shown: usize,
    tab: ReceiptsTab,
    members: MembersView,
    ctx: &ViewCtx<'a>,
) -> Element<'a, Message> {
    let ReceiptsState::Loaded(readers) = state else {
        return read_receipts(state, unread, filter, shown, ctx);
    };
    let why = match members {
        _ if !unread => return read_receipts(state, unread, filter, shown, ctx),
        MembersView::Hidden => return read_receipts(state, unread, filter, shown, ctx),
        MembersView::Tab(not_read) => {
            return dialog(
                t!("room_timeline.receipts_title").into_owned(),
                tabbed_body(readers, not_read, filter, shown, tab, ctx),
                Vec::new(),
                Some(Message::CloseDialog),
            );
        }
        MembersView::TooMany(total) => {
            t!("room_timeline.receipts_room_members", count = total).into_owned()
        }
        MembersView::NoneListed => t!("room_timeline.receipts_not_read_none").into_owned(),
        MembersView::Failed => t!("room_timeline.receipts_members_failed").into_owned(),
    };
    dialog(
        t!("room_timeline.receipts_title").into_owned(),
        column![
            receipts_body(state, unread, filter, shown, ctx),
            text(why).size(TEXT_SMALL).style(style::text_hint),
        ]
        .spacing(SPACE_3),
        Vec::new(),
        Some(Message::CloseDialog),
    )
}

/// The status line, the two tabs and the chosen tab's list.
fn tabbed_body<'a>(
    readers: &'a Readers,
    not_read: Vec<rustket_core::receipts::NotRead>,
    filter: &str,
    shown: usize,
    tab: ReceiptsTab,
    ctx: &ViewCtx<'a>,
) -> Element<'a, Message> {
    let status = text(t!("room_timeline.receipt_not_everyone").into_owned())
        .size(TEXT_SMALL)
        .style(style::text_secondary);
    let pill = |label: String, to: ReceiptsTab| {
        button(text(label).size(TEXT_CAPTION).font(font_semibold()))
            .padding([3, 10])
            .style(style::button_reaction(tab == to))
            .on_press(Message::ReceiptsTab(to))
    };
    let tabs = row![
        pill(
            t!("room_timeline.receipts_read", count = readers.total).into_owned(),
            ReceiptsTab::Read
        ),
        pill(
            t!("room_timeline.receipts_not_read", count = not_read.len()).into_owned(),
            ReceiptsTab::NotRead
        ),
    ]
    .spacing(SPACE_1)
    .wrap()
    .vertical_spacing(SPACE_1);
    let content = match tab {
        ReceiptsTab::Read => readers_tab(readers, filter, shown, ctx),
        ReceiptsTab::NotRead => not_read_tab(&not_read, ctx),
    };
    column![status, tabs, content].spacing(SPACE_3).into()
}

/// `head`, then the filter field above more than [`RECEIPTS_FILTER_FROM`]
/// readers, then the first `shown` readers matching `filter` with "Show more"
/// below them, or why none is listed.
fn readers_list<'a>(
    head: iced::widget::Column<'a, Message>,
    readers: &'a Readers,
    filter: &str,
    shown: usize,
    ctx: &ViewCtx<'a>,
) -> Element<'a, Message> {
    let mut col = head.spacing(SPACE_2);
    if readers.total > RECEIPTS_FILTER_FROM {
        col = col.push(common::search_field(
            filter,
            t!("room_panel.search_members").into_owned(),
            Message::ReceiptsFilter,
        ));
    }
    let mut matching = readers.matching(filter).peekable();
    if matching.peek().is_none() {
        return col
            .push(
                text(t!("room_panel.no_members").into_owned())
                    .size(TEXT_BODY)
                    .style(style::text_hint),
            )
            .into();
    }
    let real = common::use_real_names(ctx);
    let now = chrono::Local::now();
    let mut list = column![].spacing(2).width(Length::Fill);
    for r in matching.by_ref().take(shown) {
        list = list.push(reader_row(r, real, now, ctx));
    }
    if matching.next().is_some() {
        list = list.push(
            container(secondary_button(
                t!("room_render.show_more").into_owned(),
                Some(Message::ReceiptsMore),
            ))
            .width(Length::Fill)
            .center_x(Length::Fill)
            .padding(SPACE_2),
        );
    }
    col.push(scrolled_list(list)).into()
}

/// The rows below `list`, scrolled within 360 px (the scrollbar beside the
/// rows, not over their times).
fn scrolled_list<'a>(list: iced::widget::Column<'a, Message>) -> Element<'a, Message> {
    container(
        scrollable(list)
            .direction(scrollable::Direction::Vertical(
                scrollable::Scrollbar::new().spacing(SPACE_1),
            ))
            .height(Length::Shrink),
    )
    .max_height(360)
    .width(Length::Fill)
    .into()
}

/// The "Read" tab: the readers as [`receipts_body`] lists them, without its
/// count (the tab carries it).
fn readers_tab<'a>(
    readers: &'a Readers,
    filter: &str,
    shown: usize,
    ctx: &ViewCtx<'a>,
) -> Element<'a, Message> {
    if readers.total == 0 {
        return text(t!("room_timeline.receipts_none_yet").into_owned())
            .size(TEXT_BODY)
            .style(style::text_hint)
            .into();
    }
    readers_list(column![], readers, filter, shown, ctx)
}

/// The "Not yet" tab: what it lists, then the members.
fn not_read_tab<'a>(
    not_read: &[rustket_core::receipts::NotRead],
    ctx: &ViewCtx<'a>,
) -> Element<'a, Message> {
    let real = common::use_real_names(ctx);
    let mut list = column![].spacing(2).width(Length::Fill);
    for n in not_read {
        list = list.push(member_row(n, real, ctx));
    }
    column![
        text(t!("room_timeline.receipts_not_read_caption").into_owned())
            .size(TEXT_SMALL)
            .style(style::text_hint),
        scrolled_list(list),
    ]
    .spacing(SPACE_2)
    .into()
}

/// One member without a receipt: avatar, name (and `@username`), "joined
/// later" under a later joiner; a click opens the profile of a member with
/// a username.
fn member_row<'a>(
    n: &rustket_core::receipts::NotRead,
    real: bool,
    ctx: &ViewCtx<'a>,
) -> Element<'a, Message> {
    let m = &n.member;
    let name = m.name.as_deref().filter(|s| !is_blank(s));
    let username = m.username.as_deref().filter(|u| !is_blank(u));
    let (shown, second) = match username {
        Some(u) => (
            common::user_display(ctx.workspace, real, u, name),
            (real && name.is_some()).then(|| format!("@{u}")),
        ),
        None => (
            name.map_or_else(
                || t!("room_timeline.receipts_unknown_user").into_owned(),
                str::to_owned,
            ),
            None,
        ),
    };
    let shown = shown_name(&shown).into_owned();
    let face = match username {
        Some(u) => common::user_avatar(ctx, u, &shown, 28.0),
        None => avatar(
            ctx.images.avatar(
                ctx.server_id,
                ctx.server,
                &rustket_core::room_list::Avatar::UserId { uid: m.id.clone() },
                &shown,
            ),
            28.0,
            AvatarShape::Rounded,
        )
        .into(),
    };
    let mut names = column![ellipsis(shown).size(TEXT_BODY).font(font_semibold())];
    if let Some(second) = second {
        names = names.push(
            ellipsis(shown_name(&second).into_owned())
                .size(TEXT_SMALL)
                .style(|theme: &iced::Theme| style::text_secondary(theme).color),
        );
    }
    if n.joined_after {
        names = names.push(
            text(t!("room_timeline.receipts_joined_later").into_owned())
                .size(TEXT_SMALL)
                .style(style::text_hint),
        );
    }
    let line = row![face, names.width(Length::Fill)]
        .spacing(SPACE_2)
        .align_y(Alignment::Center);
    match username {
        Some(u) => button(line)
            .padding([SPACE_1, SPACE_2])
            .width(Length::Fill)
            .style(style::button_list_item(false))
            .on_press(Message::OpenUser(u.to_owned()))
            .into(),
        None => container(line)
            .padding([SPACE_1, SPACE_2])
            .width(Length::Fill)
            .into(),
    }
}

static EMPTY: RenderState = RenderState::new();

/// What the lightbox has of its picture.
#[derive(Clone, Copy)]
pub enum Picture<'a> {
    Full(&'a Loaded),
    /// The full one is on its way or could not be fetched: what the message
    /// shows of it, if anything.
    Small {
        copy: Option<&'a Loaded>,
        failed: bool,
    },
    /// Deleted while it was shown.
    Gone,
}

/// The buttons at both sides of the lightbox, shown under the pointer and
/// while one has the focus. The older pictures are on the left in every
/// language.
fn beside<'a>(body: Element<'a, ViewerMsg>, walk: &Walk) -> Element<'a, ViewerMsg> {
    let side = |way: Way, i: Icon, label: String, align: Horizontal| -> Element<'a, ViewerMsg> {
        let msg = walk.can(way).then_some(ViewerMsg::Go(way));
        let button =
            container(icon_button_with(i, msg, label, false, 40.0)).style(style::container_popover);
        container(button)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(align)
            .align_y(Alignment::Center)
            .into()
    };
    let previous = t!("room_timeline.image_previous").into_owned();
    let next = t!("room_timeline.image_next").into_owned();
    let layers = vec![
        side(Way::Older, Icon::ChevronLeft, previous, Horizontal::Left),
        side(Way::Newer, Icon::ChevronRight, next, Horizontal::Right),
    ];
    hover_box(body, layers, |_, _| container::Style::default()).into()
}

/// The place in the row, and what is known of the pages before it.
fn place<'a>(walk: &Walk) -> Element<'a, ViewerMsg> {
    let small = |s: String| text(s).size(TEXT_SMALL).style(style::text_hint);
    match (walk.older(), walk.place()) {
        (Some(Older::Loading), _) => row![
            spinner(16.0),
            small(t!("room_timeline.loading_older").into_owned())
        ]
        .spacing(SPACE_2)
        .align_y(Alignment::Center)
        .into(),
        (Some(Older::Failed), _) => small(t!("room_timeline.history_failed").into_owned()).into(),
        (_, Some((n, all))) => {
            small(t!("room_timeline.image_place", n = n, all = all).into_owned()).into()
        }
        _ => space().into(),
    }
}

/// Full-window image viewer: fit or 1:1 with zoom, open in browser, save; with
/// `walk` also the way to the pictures before and after it.
pub fn lightbox(
    img: &ImageRef,
    zoom: bool,
    shown: Picture<'_>,
    walk: Option<&Walk>,
) -> Element<'static, ViewerMsg> {
    let gone = matches!(shown, Picture::Gone);
    let tool =
        |i: Icon, label: String, msg: ViewerMsg, active: bool| -> Element<'static, ViewerMsg> {
            let works = !gone || matches!(msg, ViewerMsg::CloseImage);
            icon_button_with(i, works.then_some(msg), label, active, 32.0)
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
    let (loaded, failed) = match shown {
        Picture::Full(l) => (Some(l), false),
        Picture::Small { copy, failed } => (copy, failed),
        Picture::Gone => (None, false),
    };
    let sentence = || t!("room_timeline.image_not_loaded").into_owned();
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
        None if gone => empty_state(
            Icon::Image,
            t!("room_timeline.image_gone").into_owned(),
            String::new(),
        ),
        None if failed => empty_state(Icon::Image, sentence(), String::new()),
        None => loading_placeholder(None),
    };
    let stay = (zoom && walk.is_some_and(Walk::waits)).then_some(ViewerMsg::Stay);
    let walk = walk.filter(|w| w.can(Way::Older) || w.can(Way::Newer));
    let body = match walk {
        Some(w) => beside(body, w),
        None => body,
    };
    let small = |s: String| text(s).size(TEXT_SMALL).style(style::text_hint);
    let below: Element<'static, ViewerMsg> = match shown {
        Picture::Full(l) => small(format!("{} × {}", l.width, l.height)).into(),
        Picture::Gone | Picture::Small { copy: None, .. } => small(String::new()).into(),
        Picture::Small { failed: true, .. } => small(sentence()).into(),
        Picture::Small { .. } => spinner(16.0),
    };
    let below = row![container(below).width(Length::Fill)]
        .push(walk.map(place))
        .align_y(Alignment::Center);
    let card = container(
        column![
            header,
            container(body).height(Length::Fill).width(Length::Fill),
            below,
        ]
        .spacing(SPACE_3),
    )
    .padding(SPACE_4)
    .width(Length::Fill)
    .height(Length::Fill)
    .style(style::container_modal);
    let go = |step| ViewerMsg::Go(if step < 0 { Way::Older } else { Way::Newer });
    side_keys(card, go, stay)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use rocketchat::models::{ReadReceipt, UserRef};
    use rustket_core::receipts::Readers;

    use super::*;

    /// What a [`ViewCtx`] borrows.
    struct Parts {
        ws: rustket_core::Workspace,
        images: crate::images::Images,
        prefs: rustket_core::config::UiPrefs,
        sid: rustket_core::ServerId,
        url: rocketchat::ServerUrl,
    }

    impl Parts {
        fn new(real_names: bool) -> Self {
            let prefs = rustket_core::config::UiPrefs {
                use_real_names: Some(real_names),
                ..Default::default()
            };
            Self {
                ws: rustket_core::Workspace::new(),
                images: crate::images::Images::new(None),
                prefs,
                sid: rustket_core::ServerId("s".into()),
                url: rocketchat::ServerUrl::parse("http://localhost:3000").unwrap(),
            }
        }

        fn ctx(&self) -> ViewCtx<'_> {
            ViewCtx {
                server_id: &self.sid,
                server: &self.url,
                rid: "r",
                workspace: &self.ws,
                images: &self.images,
                prefs: &self.prefs,
                connected: true,
                panel: None,
                uncovered: 0,
                now: std::time::Instant::now(),
            }
        }
    }

    fn reader(uid: &str, username: Option<&str>, name: Option<&str>, ts: i64) -> ReadReceipt {
        ReadReceipt {
            id: format!("rr-{uid}"),
            room_id: "r".into(),
            user_id: uid.into(),
            message_id: "m1".into(),
            ts: RcDate::from_millis(ts),
            user: Some(UserRef {
                id: uid.into(),
                username: username.map(str::to_owned),
                name: name.map(str::to_owned),
            }),
        }
    }

    /// Readers with `c` as username and name, one without a username, one
    /// without a user, `extra` plain ones; read a year ago (the longest
    /// time label).
    fn long_readers(c: &str, extra: usize) -> Readers {
        let old = chrono::Utc::now().timestamp_millis() - 400 * 86_400_000;
        let mut list = vec![
            reader("a", Some(c), Some(c), old),
            reader("b", None, Some(c), old + 1),
            ReadReceipt {
                user: None,
                ..reader("c", None, None, old + 2)
            },
        ];
        list.extend(
            (0..extra).map(|k| reader(&format!("x{k}"), Some(&format!("x{k}")), None, old + 3)),
        );
        Readers::new(list, "author")
    }

    /// The dialog's body fits the card (460 less its padding) with long
    /// names, real names or usernames, with and without the filter; the
    /// whole card keeps its width (layout only: its shadow is ink).
    #[test]
    fn read_receipts_dialog_fits() {
        const BODY: f32 = 460.0 - 2.0 * rustket_ui::theme::SPACE_6;
        for real in [false, true] {
            let parts = Parts::new(real);
            let ctx = parts.ctx();
            for (name, c) in crate::tree_probe::long_contents() {
                // Unfiltered: the user-less row too; 43 rows scroll, so the
                // scrollbar is laid out beside the times.
                for (extra, filter) in [
                    (0, String::new()),
                    (RECEIPTS_FILTER_FROM, c.clone()),
                    (40, String::new()),
                ] {
                    let state = ReceiptsState::Loaded(long_readers(&c, extra));
                    let case = format!("{name} real={real} extra={extra}");
                    let o = crate::tree_probe::overflow(
                        receipts_body(&state, true, &filter, 1000, &ctx),
                        BODY,
                        2000.0,
                    );
                    assert!(o.overdrawn.is_empty(), "{case}: {:?}", o.overdrawn);
                    assert_eq!(o.ink_beyond, 0, "{case}");
                    if extra == 40 {
                        // Body, its scrolled list, the rows' times: left of
                        // the scrollbar (10) and its spacing.
                        let times: Vec<_> = (0..3 + extra)
                            .filter_map(|k| {
                                crate::tree_probe::bounds_at(&o.node, &[1, 2, 0, 0, k, 0, 2])
                            })
                            .collect();
                        assert_eq!(times.len(), 3 + extra, "{case}");
                        for t in times {
                            assert!(t.x + t.width <= BODY - 14.0 + 0.5, "{case}: {t:?}");
                        }
                    }
                    let o = crate::tree_probe::overflow(
                        read_receipts(&state, false, &filter, 1000, &ctx),
                        1280.0,
                        2000.0,
                    );
                    assert!(o.overdrawn.is_empty(), "{case}: {:?}", o.overdrawn);
                    assert!(
                        o.node.size().width <= 460.0 + 0.5,
                        "{case}: {:?}",
                        o.node.size()
                    );
                }
            }
            for state in [
                ReceiptsState::Loading,
                ReceiptsState::Failed(
                    ReceiptsFailure::Other,
                    t!("errors.unexpected_answer").into_owned(),
                ),
                ReceiptsState::Loaded(Readers::default()),
            ] {
                for unread in [false, true] {
                    let o = crate::tree_probe::overflow(
                        receipts_body(&state, unread, "", 200, &ctx),
                        BODY,
                        2000.0,
                    );
                    assert!(o.overdrawn.is_empty(), "{state:?}: {:?}", o.overdrawn);
                    assert_eq!(o.ink_beyond, 0, "{state:?}");
                }
            }
        }
    }

    /// The dialog loaded with a few readers and with more than
    /// [`RECEIPTS_FILTER_FROM`] (the filter shown), empty for a message not
    /// read by everyone, and failed (no read receipts: no Retry); light and dark, into
    /// `$RUSTKET_SHOT_DIR`. Switches the process-wide render mode: run it
    /// alone (`cargo test -p rustket --lib read_receipts_pictures -- --ignored`).
    #[test]
    #[ignore = "writes PNG files; run with RUSTKET_SHOT_DIR set"]
    fn read_receipts_pictures() {
        use crate::room::render;
        use rustket_ui::theme::Mode;
        struct LightAfter;
        impl Drop for LightAfter {
            fn drop(&mut self) {
                render::set_mode(Mode::Light);
            }
        }
        let Some(dir) = std::env::var_os("RUSTKET_SHOT_DIR").map(std::path::PathBuf::from) else {
            eprintln!("skipped: set RUSTKET_SHOT_DIR to write the pictures");
            return;
        };
        std::fs::create_dir_all(&dir).expect("shot dir");
        let _light = LightAfter;
        rust_i18n::set_locale("en");
        let parts = Parts::new(true);
        let ctx = parts.ctx();
        let now = chrono::Utc::now().timestamp_millis();
        let today = chrono::Local::now()
            .date_naive()
            .and_hms_opt(9, 41, 0)
            .and_then(|t| {
                use chrono::TimeZone;
                chrono::Local.from_local_datetime(&t).earliest()
            })
            .map_or(now, |t| t.timestamp_millis());
        let old = now - 9 * 86_400_000;
        let few = Readers::new(
            vec![
                reader("u1", Some("alice"), Some("Alice Example"), today),
                reader("u2", Some("bob"), None, today + 60_000),
                reader(
                    "u3",
                    Some("konstantin.konstantinopolsky"),
                    Some("Konstantin Konstantinopolsky-Wolkenstein von Rosenberg"),
                    today + 120_000,
                ),
                reader("u4", None, Some("Carol (no username)"), old),
                ReadReceipt {
                    user: None,
                    ..reader("u5", None, None, old + 1)
                },
            ],
            "author",
        );
        let many = Readers::new(
            (0..30)
                .map(|k| {
                    reader(
                        &format!("m{k}"),
                        Some(&format!("member{k:02}")),
                        Some(&format!("Member Number {k}")),
                        old + k * 3_600_000,
                    )
                })
                .collect(),
            "author",
        );
        let cases = [
            ("loaded", ReceiptsState::Loaded(few), true),
            ("many", ReceiptsState::Loaded(many), false),
            ("empty", ReceiptsState::Loaded(Readers::default()), true),
            (
                "failed",
                ReceiptsState::Failed(
                    ReceiptsFailure::Unavailable,
                    t!("room_timeline.receipts_unavailable").into_owned(),
                ),
                true,
            ),
        ];
        let (width, height) = (520.0, 720.0);
        for mode in [Mode::Light, Mode::Dark] {
            render::set_mode(mode);
            for (name, state, unread) in &cases {
                let view: Element<'_, Message> =
                    container(read_receipts(state, *unread, "", DIALOG_RECEIPTS, &ctx))
                        .center(Length::Fill)
                        .into();
                crate::tree_probe::shoot_in(
                    view,
                    width,
                    height,
                    &dir,
                    &format!(
                        "read-receipts-{}-{name}.png",
                        if mode == Mode::Dark { "dark" } else { "light" }
                    ),
                    mode,
                    None,
                );
            }
        }
    }

    /// A member without a receipt; `later`: joined after the message.
    fn not_read(
        id: &str,
        username: Option<&str>,
        name: Option<&str>,
        later: bool,
    ) -> rustket_core::receipts::NotRead {
        rustket_core::receipts::NotRead {
            member: rocketchat::models::UserSummary {
                id: id.into(),
                username: username.map(str::to_owned),
                name: name.map(str::to_owned),
                ..Default::default()
            },
            joined_after: later,
        }
    }

    /// Read receipts (S9): both tabs, the over-100 caption and the failed
    /// caption fit the card's body with long names (real names or
    /// usernames), the later joiner's note included.
    #[test]
    fn not_yet_tab_fits() {
        const BODY: f32 = 460.0 - 2.0 * rustket_ui::theme::SPACE_6;
        for real in [false, true] {
            let parts = Parts::new(real);
            let ctx = parts.ctx();
            for (name, c) in crate::tree_probe::long_contents() {
                let state = ReceiptsState::Loaded(long_readers(&c, RECEIPTS_FILTER_FROM));
                let members = || {
                    MembersView::Tab(vec![
                        not_read("a", Some(&c), Some(&c), true),
                        not_read("b", None, Some(&c), false),
                        not_read("c", None, None, true),
                    ])
                };
                let views = [
                    (ReceiptsTab::Read, members()),
                    (ReceiptsTab::NotRead, members()),
                    (ReceiptsTab::Read, MembersView::TooMany(12_345)),
                    (ReceiptsTab::Read, MembersView::Failed),
                ];
                for (tab, view) in views {
                    let case = format!("{name} real={real} {tab:?} {view:?}");
                    let body = match view {
                        MembersView::Tab(list) => {
                            let ReceiptsState::Loaded(readers) = &state else {
                                unreachable!()
                            };
                            tabbed_body(readers, list, "", 1000, tab, &ctx)
                        }
                        other => iced::widget::column![
                            receipts_body(&state, true, "", 1000, &ctx),
                            text(format!("{other:?}")).size(TEXT_SMALL),
                        ]
                        .into(),
                    };
                    let o = crate::tree_probe::overflow(body, BODY, 4000.0);
                    assert!(o.overdrawn.is_empty(), "{case}: {:?}", o.overdrawn);
                    assert_eq!(o.ink_beyond, 0, "{case}");
                }
                for view in [
                    MembersView::Tab(vec![not_read("a", Some(&c), Some(&c), true)]),
                    MembersView::TooMany(12_345),
                    MembersView::Failed,
                ] {
                    let o = crate::tree_probe::overflow(
                        read_receipts_with_members(
                            &state,
                            true,
                            "",
                            1000,
                            ReceiptsTab::NotRead,
                            view,
                            &ctx,
                        ),
                        1280.0,
                        4000.0,
                    );
                    assert!(o.overdrawn.is_empty(), "{name}: {:?}", o.overdrawn);
                    assert!(o.node.size().width <= 460.0 + 0.5, "{name}");
                }
            }
        }
    }

    /// The dialog with the "Not yet" tab chosen (a later joiner among the
    /// members), with the caption of a room over 100 members and with the
    /// members call failed; light and dark, into `$RUSTKET_SHOT_DIR`.
    /// Switches the process-wide render mode: run it alone.
    #[test]
    #[ignore = "writes PNG files; run with RUSTKET_SHOT_DIR set"]
    fn not_yet_pictures() {
        use crate::room::render;
        use rustket_ui::theme::Mode;
        struct LightAfter;
        impl Drop for LightAfter {
            fn drop(&mut self) {
                render::set_mode(Mode::Light);
            }
        }
        let Some(dir) = std::env::var_os("RUSTKET_SHOT_DIR").map(std::path::PathBuf::from) else {
            eprintln!("skipped: set RUSTKET_SHOT_DIR to write the pictures");
            return;
        };
        std::fs::create_dir_all(&dir).expect("shot dir");
        let _light = LightAfter;
        rust_i18n::set_locale("en");
        let parts = Parts::new(true);
        let ctx = parts.ctx();
        let now = chrono::Utc::now().timestamp_millis();
        let readers = ReceiptsState::Loaded(Readers::new(
            vec![
                reader("u1", Some("alice"), Some("Alice Example"), now - 3_600_000),
                reader("u2", Some("bob"), None, now - 60_000),
            ],
            "author",
        ));
        let members = || {
            MembersView::Tab(vec![
                not_read("m1", Some("carol"), Some("Carol Jones"), false),
                not_read(
                    "m2",
                    Some("konstantin.konstantinopolsky"),
                    Some("Konstantin Konstantinopolsky-Wolkenstein von Rosenberg"),
                    false,
                ),
                not_read("m3", Some("dave"), Some("Dave Newcomer"), true),
                not_read("m4", None, Some("Erin (no username)"), false),
            ])
        };
        let cases = [
            ("not-yet", ReceiptsTab::NotRead, members()),
            ("read-tab", ReceiptsTab::Read, members()),
            ("over-100", ReceiptsTab::Read, MembersView::TooMany(250)),
            ("members-failed", ReceiptsTab::Read, MembersView::Failed),
        ];
        let (width, height) = (520.0, 620.0);
        for mode in [Mode::Light, Mode::Dark] {
            render::set_mode(mode);
            for (name, tab, view) in &cases {
                let view: Element<'_, Message> = container(read_receipts_with_members(
                    &readers,
                    true,
                    "",
                    DIALOG_RECEIPTS,
                    *tab,
                    view.clone(),
                    &ctx,
                ))
                .center(Length::Fill)
                .into();
                crate::tree_probe::shoot_in(
                    view,
                    width,
                    height,
                    &dir,
                    &format!(
                        "not-yet-{}-{name}.png",
                        if mode == Mode::Dark { "dark" } else { "light" }
                    ),
                    mode,
                    None,
                );
            }
        }
    }

    /// An emoji tab's pill shows the original count of a cut list.
    #[test]
    fn reaction_tab_pills_count_cut_lists_by_their_totals() {
        let users: Vec<String> = (0..450).map(|i| format!("u{i}")).collect();
        let mut m = rocketchat::models::Message {
            id: "m1".into(),
            rid: "r".into(),
            ..Default::default()
        };
        m.reactions = Some(
            serde_json::from_value(serde_json::json!({
                ":tada:": {"usernames": users},
                ":eyes:": {"usernames": ["u1", "solo"]},
            }))
            .unwrap(),
        );
        m.bounded.reaction_totals.insert(":tada:".into(), 12_000);
        let mut reacted = Reacted::default();
        reacted.follow(Some(&m));
        let parts = Parts::new(false);
        let texts = crate::tree_probe::texts(reactions(&reacted, None, &parts.ctx()));
        assert!(texts.contains(&"12000".to_owned()), "{texts:?}");
        assert!(!texts.contains(&"450".to_owned()), "{texts:?}");
    }

    /// A cut list's total that changes while the kept lists and
    /// `updated_at` stay the same still recomputes the dialog: its change
    /// key counts reactions by their totals.
    #[test]
    fn reaction_dialog_follows_a_changed_total() {
        let users: Vec<String> = (0..450).map(|i| format!("u{i}")).collect();
        let mut m = rocketchat::models::Message {
            id: "m1".into(),
            rid: "r".into(),
            updated_at: rocketchat::RcDate::from_millis(1_000),
            ..Default::default()
        };
        m.reactions = Some(
            serde_json::from_value(serde_json::json!({
                ":tada:": {"usernames": users},
                ":eyes:": {"usernames": ["u1", "solo"]},
            }))
            .unwrap(),
        );
        m.bounded.reaction_totals.insert(":tada:".into(), 12_000);
        let mut reacted = Reacted::default();
        reacted.follow(Some(&m));
        assert_eq!(reacted.total, 12_002);
        m.bounded.reaction_totals.insert(":tada:".into(), 13_000);
        reacted.follow(Some(&m));
        assert_eq!(reacted.computed(), 2);
        assert_eq!(reacted.total, 13_002);
        let parts = Parts::new(false);
        let texts = crate::tree_probe::texts(reactions(&reacted, None, &parts.ctx()));
        assert!(texts.contains(&"13000".to_owned()), "{texts:?}");
        assert!(!texts.contains(&"12000".to_owned()), "{texts:?}");
    }

    /// The names in the list of who reacted are drawn cleaned.
    #[test]
    fn nothing_drawn_holds_direction_controls() {
        let m = rocketchat::models::Message {
            id: "m1".into(),
            rid: "r".into(),
            reactions: Some(
                serde_json::from_value(serde_json::json!({
                    ":no\u{202E}ne:": {"usernames": ["b\u{2066}ob\u{2029}by"]},
                }))
                .unwrap(),
            ),
            ..Default::default()
        };
        let mut reacted = Reacted::default();
        reacted.follow(Some(&m));
        let parts = Parts::new(false);
        let drawn = crate::tree_probe::drawn(reactions(&reacted, None, &parts.ctx()));
        crate::tree_probe::assert_shown("reactions", &drawn, &["none", "bob"]);
    }
}
