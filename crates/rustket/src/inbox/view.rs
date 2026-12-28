//! Rendering of the inbox views. Message bodies go through the shared
//! renderer (`room::timeline::Viewer`), rows through the timeline's row
//! layout; badges use the sidebar's colours, so only mentions are loud.

use std::time::Instant;

use crate::i18n::t;
use iced::widget::{column, container, row, scrollable, space};
use iced::{Alignment, Element, Length};
use rocketchat::ServerUrl;
use rocketchat::models::Message as RcMessage;
use rustket_core::config::UiPrefs;
use rustket_core::inbox::feeds::FeedState;
use rustket_core::inbox::{ActivityFilter, ActivityItem, PendingMentions, Tier, UnreadRoom};
use rustket_core::indicators::{IndicatorScheme, rc_badge};
use rustket_core::room_list::{self, Avatar, ThreadListItem, ThreadTitle};
use rustket_core::{ServerId, Workspace};
use rustket_ui::icon::{self, Icon};
use rustket_ui::style;
use rustket_ui::theme::{
    SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_BODY, TEXT_CAPTION, TEXT_SMALL, font_semibold,
};
use rustket_ui::widget::{
    AvatarShape, BadgeCap, BadgeKind, BadgePlace, ButtonSize, MessageRowProps, TooltipPosition,
    avatar, badge, badge_in, divider, dot, dot_in, ellipsis, empty_state, header_bar, icon_button,
    icon_button_with, keyed_list, keyed_row, message_row, message_toolbar, modal_keyed,
    primary_button, prose, prose_line, secondary_button, shown_name, spinner, text, tooltip,
};

use super::{InboxKind, InboxScreen, InboxState, Msg, ROOMS_PAGE};
use crate::images::{self, Images};
use crate::room::ViewCtx;
use crate::room::panel::common;
use crate::room::render::{self, RenderCtx, plural};
use crate::room::timeline::ViewerMsg;
use crate::room::timeline::list::{Common, id_key, kept_row};

/// What the views read besides the screen.
pub struct Ctx<'a> {
    pub server_id: &'a ServerId,
    pub server: &'a ServerUrl,
    pub workspace: &'a Workspace,
    pub images: &'a Images,
    pub prefs: &'a UiPrefs,
    pub state: &'a InboxState,
    /// The session is connected (read marks need it).
    pub online: bool,
    pub now: Instant,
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

    fn rc(&self) -> bool {
        self.prefs.indicator_scheme == IndicatorScheme::RocketChat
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

    fn room_avatar<M: 'static>(&self, rid: &str, size: f32) -> Element<'static, M> {
        let e = self.workspace.room(rid);
        let av = match e.map(room_list::room_kind) {
            Some(room_list::RoomKind::Direct) => Avatar::User {
                username: e.map(|e| e.name().to_owned()).unwrap_or_default(),
            },
            _ => Avatar::Room {
                rid: rid.to_owned(),
                etag: e
                    .and_then(|e| e.room.as_ref())
                    .and_then(|r| r.avatar_etag.clone()),
            },
        };
        let src = self
            .images
            .avatar(self.server_id, self.server, &av, &self.room_name(rid));
        avatar(src, size, AvatarShape::Rounded).into()
    }
}

/// A message row, whole: its `lazy` key, and what it is built from beside the
/// body, for which `body` stands, and the face.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Row {
    /// [`Common::body_key`]
    body: u64,
    rid: String,
    mid: String,
    time: String,
    line: Line,
    tools: Tools,
    /// Of a mention: where it is.
    place: Option<Place>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Line {
    /// A system message.
    System(String),
    Message {
        name: String,
        username: String,
        face: images::State,
        mention: bool,
        edited: bool,
    },
}

/// The buttons of the row under the pointer.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Tools {
    Unread {
        /// The thread an answer goes to.
        tmid: String,
        /// Quoting needs the message shown decrypted, as in the timeline.
        quotable: bool,
    },
    Mention {
        tmid: String,
        /// The mention is in that thread.
        in_thread: bool,
        online: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Place {
    text: String,
    group: bool,
}

/// A child of a room's head row in All unreads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Head {
    Face,
    Name,
    /// There or not, as the room is counted: the buttons after it stay what
    /// they are.
    Badge,
    Read,
    Skip,
    Open,
}

/// The place of a child in the lists of the views.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    /// A heading or a button, by its place among them.
    Fixed(u8),
    Room(u64),
    Divider(u64),
    /// A message, a room's mentions or a thread.
    Item(u8, u64),
}

impl Key {
    fn is_item(&self) -> bool {
        matches!(self, Self::Item(..))
    }

    fn of(item: &ActivityItem) -> Self {
        let (kind, id) = match item {
            ActivityItem::RoomMentions { rid, .. } => (1, id_key(rid)),
            ActivityItem::MentionedThread(t) | ActivityItem::Thread(t) => (2, id_key(&t.tmid)),
            ActivityItem::Mention { rid, mid, .. } => (3, id_key(&format!("{rid}/{mid}"))),
            ActivityItem::ThreadMention { rid, tmid, .. } => (4, id_key(&format!("{rid}/{tmid}"))),
        };
        Self::Item(kind, id)
    }
}

impl Tools {
    fn view(&self, rid: &str, mid: &str) -> Element<'static, Msg> {
        let tool = |icon_, on, label| icon_button_with(icon_, on, label, false, 28.0);
        let in_thread = |tmid: &String| {
            tool(
                Icon::MessageCircle,
                Some(Msg::ReplyInThread {
                    rid: rid.to_owned(),
                    tmid: tmid.clone(),
                }),
                t!("inbox.reply_in_thread").into_owned(),
            )
        };
        message_toolbar(match self {
            Self::Unread { tmid, quotable } => vec![
                tool(
                    Icon::Reply,
                    quotable.then(|| Msg::Reply {
                        rid: rid.to_owned(),
                        mid: mid.to_owned(),
                    }),
                    t!("inbox.reply").into_owned(),
                ),
                in_thread(tmid),
                tool(
                    Icon::Eye,
                    Some(Msg::Reveal {
                        rid: rid.to_owned(),
                        mid: mid.to_owned(),
                    }),
                    t!("inbox.show_in_room").into_owned(),
                ),
            ],
            Self::Mention {
                tmid,
                in_thread: thread,
                online,
            } => {
                let (mark, tip) = if *thread {
                    let (rid, tmid) = (rid.to_owned(), tmid.clone());
                    (Msg::MarkThreadRead { rid, tmid }, t!("inbox.mark_read"))
                } else {
                    let tip = t!("inbox.mark_read_room_tip");
                    (Msg::MarkRead(rid.to_owned()), tip)
                };
                vec![
                    tool(Icon::Check, online.then_some(mark), tip.into_owned()),
                    in_thread(tmid),
                ]
            }
        })
    }
}

impl Row {
    /// The timeline's row layout with the shared body of `m`; a mention stands
    /// under its place, and a click shows it in its room (its thread for a
    /// thread mention).
    fn view(&self, m: &RcMessage, rc: &RenderCtx<'_>) -> Element<'static, Msg> {
        let line = match &self.line {
            Line::System(what) => container(
                row![
                    icon::sized(Icon::Info, 13.0).style(style::text_hint),
                    text(what.clone())
                        .size(TEXT_SMALL)
                        .style(style::text_secondary)
                        .width(Length::Fill),
                    text(self.time.clone())
                        .size(TEXT_CAPTION)
                        .style(style::text_hint),
                ]
                .spacing(SPACE_2)
                .align_y(Alignment::Center),
            )
            .padding([SPACE_1, SPACE_4])
            .into(),
            Line::Message {
                name,
                username,
                mention,
                edited,
                ..
            } => {
                let rid = m.rid.clone();
                let body = render::message_body_with(m, rc).map(move |v| Msg::View {
                    rid: rid.clone(),
                    m: ViewerMsg::Render(v),
                });
                let username = username.clone();
                let user = Avatar::User { username };
                let src = rc.images.avatar(rc.server_id, rc.server, &user, name);
                let face = avatar(src, 36.0, AvatarShape::Rounded);
                let mut p = MessageRowProps::new(face, name.clone(), self.time.clone(), body);
                p.is_mention_highlight = *mention;
                p.edited = *edited;
                p.edited_label = t!("room_timeline.edited").into_owned();
                p.actions_toolbar = Some(self.tools.view(&self.rid, &self.mid));
                message_row(p)
            }
        };
        let Some(at) = &self.place else {
            return line;
        };
        let kind = if at.group {
            BadgeKind::GroupMention
        } else {
            BadgeKind::Mention
        };
        let place = at.text.clone();
        let place = container(
            row![
                kind_dot(kind),
                prose(place).size(TEXT_CAPTION).style(style::text_secondary)
            ]
            .spacing(SPACE_2)
            .align_y(Alignment::Center),
        )
        .padding([SPACE_1, SPACE_4]);
        rustket_ui::widget::selectable::click_area(
            column![place, line],
            Msg::Reveal {
                rid: self.rid.clone(),
                mid: self.mid.clone(),
            },
        )
    }
}

/// The room's badge as its sidebar row shows it.
fn room_badge(r: &UnreadRoom) -> Option<Element<'static, Msg>> {
    let kind = crate::workspace::sidebar::badge_kind(&r.badge)?;
    let count = crate::format::count_u32(r.badge.count);
    Some(if count > 0 {
        badge(count, kind)
    } else {
        container(dot(kind, 8.0)).padding([0.0, SPACE_1]).into()
    })
}

/// The room's badge under the Rocket.Chat scheme: its full counter in the
/// content palette with the itemised tooltip; never a dot.
fn room_badge_rc(ws: &Workspace, rid: &str) -> Option<Element<'static, Msg>> {
    let b = ws.room(rid).map(rc_badge)?;
    let kind = crate::workspace::sidebar::widget_kind(b.kind()?);
    Some(tip(
        badge_in(b.count, kind, BadgePlace::Content, BadgeCap::None),
        crate::workspace::sidebar::rc_unread_title(&b.title),
    ))
}

/// Whether a view's message row takes the mention tint: Rustket's row
/// highlight; Rocket.Chat tints no row for a mention.
fn mention_tint(scheme: IndicatorScheme, ws: &Workspace, m: &RcMessage) -> bool {
    scheme == IndicatorScheme::Rustket && crate::room::timeline::row::highlights_in(ws, m)
}

/// A mention or thread dot of the views (content palette under
/// Rocket.Chat).
fn kind_dot(kind: BadgeKind) -> Element<'static, Msg> {
    dot_in(kind, 8.0, BadgePlace::Content)
}

fn tip(content: Element<'static, Msg>, label: String) -> Element<'static, Msg> {
    tooltip(content, label, TooltipPosition::Bottom)
}

fn caption(s: String) -> Element<'static, Msg> {
    text(s)
        .size(TEXT_CAPTION)
        .style(style::text_secondary)
        .into()
}

fn link(label: String, on: Msg) -> Element<'static, Msg> {
    common::link(label, on)
}

impl InboxScreen {
    pub fn view<'a>(&'a self, c: &Ctx<'a>) -> Element<'a, Msg> {
        let body = match self.kind {
            InboxKind::Unreads => self.unreads(c),
            InboxKind::CatchUp => self.catch_up_view(c),
            InboxKind::Activity => self.activity_view(c),
        };
        // The image lightbox of a body covers the view, as in the room.
        let lightbox = self.image_rid.as_ref().and_then(|rid| {
            let e = self.viewer.overlay(&c.room_ctx(rid))?;
            let (r1, r2) = (rid.clone(), rid.clone());
            Some((
                e.map(move |m| Msg::View { rid: r1.clone(), m }),
                Msg::View {
                    rid: r2,
                    m: crate::room::timeline::ViewerMsg::CloseImage,
                },
            ))
        });
        let (overlay, dismiss) = match lightbox {
            Some((e, d)) => (Some((1u8, e)), Some(d)),
            None => (None, None),
        };
        let user = self
            .user
            .as_ref()
            .map(|u| u.view(&c.view_ctx(&u.rid)).map(Msg::User));
        let body = crate::room::panel::user_info::beside(body, user);
        container(modal_keyed(body, overlay, dismiss))
            .style(style::container_room)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn close_button() -> Element<'static, Msg> {
        icon_button(Icon::X, Some(Msg::Close), t!("inbox.close"))
    }

    fn include_muted(c: &Ctx<'_>) -> bool {
        c.prefs.inbox_include_muted
    }

    // --- All unreads -----------------------------------------------------------------

    fn unreads<'a>(&'a self, c: &Ctx<'a>) -> Element<'a, Msg> {
        let rooms = self.rooms(c.workspace, c.state, Self::include_muted(c));
        let total = rooms.len();
        let mut summary = t!(
            format!("inbox.summary_{}", plural(total as u64)),
            count = total
        )
        .into_owned();
        // Shift+Esc and the window title count rooms with unread threads
        // too; this view leaves those to Activity.
        let threads = c.workspace.rooms().values().any(|e| {
            e.sub
                .as_ref()
                .is_some_and(rocketchat::models::Subscription::has_unread_threads)
        });
        if threads {
            summary = format!("{summary} · {}", t!("inbox.threads_in_activity"));
        }
        let any = total > 0;
        let mark_all: Element<'static, Msg> = secondary_button(
            t!("inbox.mark_all_read"),
            (any && c.online).then_some(Msg::MarkAll),
        )
        .icon(Icon::CheckCheck)
        .size(ButtonSize::Small)
        .into();
        let mark_tip = if c.online {
            t!("inbox.mark_all_read_tip").into_owned()
        } else {
            t!("inbox.offline").into_owned()
        };
        let muted_on = Self::include_muted(c);
        let actions = vec![
            secondary_button(t!("inbox.catch_up"), any.then_some(Msg::StartCatchUp))
                .icon(Icon::ListChecks)
                .size(ButtonSize::Small)
                .into(),
            tip(mark_all, mark_tip),
            icon_button_with(
                Icon::BellOff,
                Some(Msg::ToggleMuted),
                t!("inbox.include_muted").into_owned(),
                muted_on,
                32.0,
            ),
            Self::close_button(),
        ];
        let header = header_bar(
            Some(icon::sized(Icon::Inbox, 18.0).into()),
            t!("inbox.all_unreads").into_owned(),
            Some(summary),
            actions,
        );
        if !any {
            return column![
                header,
                empty_state(
                    Icon::CheckCheck,
                    t!("inbox.caught_up_title"),
                    t!("inbox.caught_up_subtitle")
                )
            ]
            .into();
        }
        // By room and message: what arrives on top builds itself, not the rows
        // below it.
        let mut list = keyed_list()
            .keep_focus(|key| matches!(key, Key::Room(_)), &[Icon::ArrowRight])
            .spacing(SPACE_2)
            .padding([SPACE_3, 0.0])
            .width(Length::Fill);
        for r in rooms.iter().take(self.rooms_wanted()) {
            let id = id_key(&r.rid);
            list = list.push(Key::Room(id), self.group(c, r, false));
            list = list.push(
                Key::Divider(id),
                container(divider()).padding([0.0, SPACE_4]),
            );
        }
        let left = total.saturating_sub(self.rooms_wanted());
        if left > 0 {
            let n = left.min(ROOMS_PAGE);
            list = list.push(
                Key::Fixed(0),
                container(secondary_button(
                    t!(
                        format!("inbox.load_more_rooms_{}", plural(n as u64)),
                        count = n
                    ),
                    Some(Msg::LoadMoreRooms),
                ))
                .center_x(Length::Fill)
                .padding(SPACE_2),
            );
        }
        column![
            header,
            scrollable(list)
                .height(Length::Fill)
                .style(style::scrollable)
        ]
        .into()
    }

    /// A room with its unread messages (`catch_up`: the room fills the view
    /// and its own actions are in the bottom bar).
    fn group<'a>(&'a self, c: &Ctx<'a>, r: &UnreadRoom, catch_up: bool) -> Element<'a, Msg> {
        let rid = r.rid.clone();
        let name = ellipsis(c.room_name(&rid))
            .size(TEXT_BODY)
            .font(font_semibold());
        let mut head = keyed_row()
            .spacing(SPACE_2)
            .align_items(Alignment::Center)
            .push(Head::Face, c.room_avatar(&rid, 24.0))
            .push(Head::Name, name);
        // The badge sits with the actions: the name (`Fill`) takes the
        // row up to them (a badge after a short name floated mid-row).
        let b = if c.rc() {
            room_badge_rc(c.workspace, &r.rid)
        } else {
            room_badge(r)
        };
        if let Some(b) = b {
            head = head.push(Head::Badge, b);
        }
        if !catch_up {
            head = head
                .push(
                    Head::Read,
                    icon_button(
                        Icon::Check,
                        c.online.then(|| Msg::MarkRead(rid.clone())),
                        t!("inbox.mark_read"),
                    ),
                )
                .push(
                    Head::Skip,
                    icon_button(
                        Icon::SkipForward,
                        Some(Msg::Skip(rid.clone())),
                        t!("inbox.skip"),
                    ),
                );
        }
        head = head.push(
            Head::Open,
            icon_button(
                Icon::ArrowRight,
                Some(Msg::OpenRoom(rid.clone())),
                t!("inbox.open_room"),
            ),
        );
        let mut col = keyed_list()
            .keep_focus(Key::is_item, &[Icon::Eye])
            .spacing(SPACE_1)
            .width(Length::Fill)
            .push(Key::Fixed(0), container(head).padding([0.0, SPACE_4]));
        for (key, e) in self.feed_rows(c, &rid) {
            col = col.push(key, e);
        }
        col.into()
    }

    /// The loaded unread messages of a room, oldest first, with the
    /// "earlier" row above them.
    fn feed_rows<'a>(&'a self, c: &Ctx<'a>, rid: &str) -> Vec<(Key, Element<'a, Msg>)> {
        let mut out: Vec<(Key, Element<'a, Msg>)> = Vec::new();
        let feed = c.workspace.feeds().feed(rid);
        let pad = |e: Element<'static, Msg>| -> (Key, Element<'a, Msg>) {
            let e = container(e).padding([SPACE_1, SPACE_4 + 32.0]);
            (Key::Fixed(1), e.into())
        };
        let Some(f) = feed.filter(|f| !f.messages().is_empty() || f.is_loaded()) else {
            match feed.map(|f| f.state()) {
                Some(FeedState::Failed(e)) => out.push(pad(row![
                    caption(t!("inbox.load_failed", error = e.as_str()).into_owned()),
                    link(t!("inbox.retry").into_owned(), Msg::Retry(rid.to_owned())),
                ]
                .spacing(SPACE_2)
                .align_y(Alignment::Center)
                .into())),
                _ => out.push(pad(spinner(16.0))),
            }
            return out;
        };
        // The newest messages only: a busy room's feed grows to hundreds.
        let hidden = f.messages().len().saturating_sub(self.shown(rid));
        if hidden > 0 {
            let n = hidden as u64 + f.earlier();
            let label = t!(format!("inbox.earlier_unread_{}", plural(n)), count = n).into_owned();
            out.push(pad(row![
                caption(label),
                link(
                    t!("inbox.show_earlier").into_owned(),
                    Msg::ShowEarlier(rid.to_owned()),
                ),
            ]
            .spacing(SPACE_2)
            .align_y(Alignment::Center)
            .into()));
        } else if f.is_full() {
            out.push(pad(link(
                t!("inbox.more_in_room").into_owned(),
                Msg::OpenRoom(rid.to_owned()),
            )));
        } else if f.earlier() > 0 {
            let n = f.earlier();
            let label = t!(format!("inbox.earlier_unread_{}", plural(n)), count = n).into_owned();
            let action: Element<'static, Msg> = if f.is_loading_earlier() {
                spinner(14.0)
            } else {
                link(
                    t!("inbox.load_earlier").into_owned(),
                    Msg::LoadEarlier(rid.to_owned()),
                )
            };
            out.push(pad(row![caption(label), action]
                .spacing(SPACE_2)
                .align_y(Alignment::Center)
                .into()));
        }
        if f.messages().is_empty() {
            let (_, nothing) = pad(link(
                t!("inbox.nothing_loaded").into_owned(),
                Msg::OpenRoom(rid.to_owned()),
            ));
            out.push((Key::Fixed(2), nothing));
        }
        let common = Common::new(&c.room_ctx(rid), rid);
        for m in &f.messages()[hidden..] {
            let tools = Tools::Unread {
                tmid: m.tmid.clone().unwrap_or_else(|| m.id.clone()),
                quotable: !crate::e2e::shown::undecrypted(m),
            };
            let row = self.row(c, &common, rid, m, tools, None);
            out.push((Key::Item(0, id_key(&m.id)), self.kept(c, m, row)));
        }
        out
    }

    /// What the row of `m` shows. All it reads of the app is read here.
    fn row(
        &self,
        c: &Ctx<'_>,
        common: &Common,
        rid: &str,
        m: &RcMessage,
        tools: Tools,
        place: Option<Place>,
    ) -> Row {
        let ws = c.workspace;
        let vc = c.room_ctx(rid);
        let use_real = c.use_real();
        let line = if m.is_system() {
            Line::System(crate::room::panel::messages::system_text(ws, m, use_real))
        } else {
            let username = m.u.username.clone().unwrap_or_default();
            let name = m
                .alias
                .clone()
                .filter(|a| !a.is_empty())
                .unwrap_or_else(|| {
                    common::user_display(ws, use_real, &username, m.u.name.as_deref())
                });
            let user = Avatar::User {
                username: username.clone(),
            };
            Line::Message {
                name,
                username,
                face: c.images.state(&Images::avatar_url(c.server, &user)),
                mention: mention_tint(c.prefs.indicator_scheme, ws, m),
                edited: m.edited_at.is_some(),
            }
        };
        Row {
            body: common.body_key(&vc, m, self.viewer.render.key(&m.id)),
            rid: rid.to_owned(),
            mid: m.id.clone(),
            time: common::time_label(m.ts, &vc),
            line,
            tools,
            place,
        }
    }

    /// The widget of `row`, built again only when it is another one.
    fn kept<'a>(&'a self, c: &Ctx<'a>, m: &'a RcMessage, row: Row) -> Element<'a, Msg> {
        let rc = self.viewer.rc(&c.view_ctx(&m.rid));
        kept_row(row, c.prefs.zoom, move |row: &Row| row.view(m, &rc))
    }

    // --- Catch up --------------------------------------------------------------------

    fn catch_up_view<'a>(&'a self, c: &Ctx<'a>) -> Element<'a, Msg> {
        let Some(cu) = self.catch_up() else {
            return column![].into();
        };
        let (pos, total) = cu.progress();
        let Some(rid) = cu.current().map(str::to_owned) else {
            let header = header_bar(
                Some(icon::sized(Icon::ListChecks, 18.0).into()),
                t!("inbox.catch_up").into_owned(),
                None,
                vec![Self::close_button()],
            );
            let mut done = column![empty_state(
                Icon::CheckCheck,
                t!("inbox.caught_up_title"),
                String::new()
            )]
            .spacing(SPACE_3)
            .align_x(Alignment::Center);
            let skipped = cu.skipped_count();
            if skipped > 0 {
                done = done.push(primary_button(
                    t!(
                        format!("inbox.review_skipped_{}", plural(skipped as u64)),
                        count = skipped
                    ),
                    Some(Msg::ReviewSkipped),
                ));
            }
            done = done.push(secondary_button(
                t!("inbox.all_unreads"),
                Some(Msg::Open(InboxKind::Unreads)),
            ));
            return column![header, container(done).center(Length::Fill)].into();
        };
        let room = self
            .rooms(c.workspace, c.state, Self::include_muted(c))
            .into_iter()
            .find(|r| r.rid == rid)
            .unwrap_or_else(|| UnreadRoom {
                rid: rid.clone(),
                tier: Tier::Unread,
                ls: None,
                lm: None,
                badge: c
                    .workspace
                    .room(&rid)
                    .map(room_list::badge)
                    .unwrap_or_default(),
            });
        let header = header_bar(
            Some(icon::sized(Icon::ListChecks, 18.0).into()),
            t!("inbox.catch_up_progress", pos = pos, total = total).into_owned(),
            Some(c.room_name(&rid)),
            vec![
                secondary_button(t!("inbox.all_unreads"), Some(Msg::Open(InboxKind::Unreads)))
                    .size(ButtonSize::Small)
                    .into(),
                Self::close_button(),
            ],
        );
        let body = scrollable(container(self.group(c, &room, true)).padding([SPACE_3, 0.0]))
            .height(Length::Fill)
            .style(style::scrollable);
        let bar = container(
            column![
                row![
                    secondary_button(t!("inbox.back"), (pos > 1).then_some(Msg::Back))
                        .icon(Icon::ChevronLeft),
                    secondary_button(t!("inbox.skip"), Some(Msg::SkipCurrent))
                        .icon(Icon::SkipForward),
                    space().width(Length::Fill),
                    tip(
                        primary_button(
                            t!("inbox.mark_read_next"),
                            c.online.then_some(Msg::ReadNext)
                        )
                        .icon(Icon::Check)
                        .into(),
                        if c.online {
                            t!("inbox.mark_read_room_tip").into_owned()
                        } else {
                            t!("inbox.offline").into_owned()
                        }
                    ),
                ]
                .spacing(SPACE_2)
                .align_y(Alignment::Center),
                text(t!("inbox.catch_up_keys").into_owned())
                    .size(TEXT_CAPTION)
                    .style(style::text_hint),
            ]
            .spacing(SPACE_2),
        )
        .padding([SPACE_3, SPACE_4])
        .style(style::container_header);
        column![header, body, divider(), bar].into()
    }

    // --- Activity --------------------------------------------------------------------

    fn activity_view<'a>(&'a self, c: &Ctx<'a>) -> Element<'a, Msg> {
        let items = self.activity(c.workspace, c.use_real());
        let any = !items.is_empty();
        let mark_all: Element<'static, Msg> = secondary_button(
            t!("inbox.mark_all_read"),
            (any && c.online).then_some(Msg::MarkAll),
        )
        .icon(Icon::CheckCheck)
        .size(ButtonSize::Small)
        .into();
        let header = header_bar(
            Some(icon::sized(Icon::AtSign, 18.0).into()),
            t!("inbox.activity").into_owned(),
            None,
            vec![
                tip(
                    mark_all,
                    if c.online {
                        t!("inbox.mark_all_activity_tip").into_owned()
                    } else {
                        t!("inbox.offline").into_owned()
                    },
                ),
                Self::close_button(),
            ],
        );
        let pills = container(common::filter_pills(
            &ActivityFilter::ALL.map(|f| {
                (
                    f,
                    match f {
                        ActivityFilter::All => t!("inbox.filter_all"),
                        ActivityFilter::Mentions => t!("inbox.filter_mentions"),
                        ActivityFilter::Threads => t!("inbox.filter_threads"),
                    }
                    .into_owned(),
                )
            }),
            self.filter(),
            Msg::Filter,
        ))
        .padding([SPACE_3, SPACE_4]);
        if !any {
            return column![
                header,
                pills,
                empty_state(
                    Icon::AtSign,
                    t!("inbox.no_activity_title"),
                    t!("inbox.no_activity_subtitle")
                )
            ]
            .into();
        }
        let mut list = keyed_list()
            // "Reply in thread", of a mention and of a thread.
            .keep_focus(Key::is_item, &[Icon::MessageCircle, Icon::Reply])
            .padding(iced::Padding::ZERO.bottom(SPACE_3))
            .width(Length::Fill);
        let common = Common::new(&c.room_ctx(""), "");
        let mut in_threads = false;
        let mut first = true;
        for item in items.iter().take(self.activity_shown()) {
            let thread = !item.is_mention();
            if first || thread != in_threads {
                let title = if thread {
                    t!("inbox.section_threads")
                } else {
                    t!("inbox.section_mentions")
                };
                list = list.push(
                    Key::Fixed(u8::from(thread)),
                    container(
                        text(title.into_owned())
                            .size(TEXT_CAPTION)
                            .font(font_semibold())
                            .style(style::text_hint),
                    )
                    .padding([SPACE_2, SPACE_4]),
                );
                in_threads = thread;
                first = false;
            }
            list = list.push(Key::of(item), self.activity_row(c, &common, item));
        }
        let left = items.len().saturating_sub(self.activity_shown());
        if left > 0 {
            list = list.push(
                Key::Fixed(2),
                container(secondary_button(
                    t!("inbox.show_more", count = left.min(super::ACTIVITY_PAGE)),
                    Some(Msg::ShowMoreActivity),
                ))
                .center_x(Length::Fill)
                .padding(SPACE_2),
            );
        }
        column![
            header,
            pills,
            scrollable(list)
                .height(Length::Fill)
                .style(style::scrollable)
        ]
        .into()
    }

    fn activity_row<'a>(
        &'a self,
        c: &Ctx<'a>,
        common: &Common,
        item: &ActivityItem,
    ) -> Element<'a, Msg> {
        let ws = c.workspace;
        match item {
            ActivityItem::RoomMentions {
                rid,
                group,
                pending,
            } => self.room_line(c, rid, *group, pending),
            ActivityItem::MentionedThread(t) | ActivityItem::Thread(t) => self.thread_row(c, t),
            ActivityItem::Mention { rid, group, .. } => match self.mention_message(ws, item) {
                Some(m) => self.mention_row(c, common, rid, m, None, *group),
                None => self.room_line(c, rid, *group, &PendingMentions::Loading),
            },
            ActivityItem::ThreadMention { rid, tmid, .. } => match self.mention_message(ws, item) {
                Some(m) => self.mention_row(c, common, rid, m, Some(tmid), false),
                None => self.room_line(c, rid, false, &PendingMentions::Loading),
            },
        }
    }

    /// A mention: where it is, then the message.
    fn mention_row<'a>(
        &'a self,
        c: &Ctx<'a>,
        common: &Common,
        rid: &str,
        m: &'a RcMessage,
        tmid: Option<&String>,
        group: bool,
    ) -> Element<'a, Msg> {
        let row = self.mention(c, common, rid, m, tmid, group);
        self.kept(c, m, row)
    }

    fn mention(
        &self,
        c: &Ctx<'_>,
        common: &Common,
        rid: &str,
        m: &RcMessage,
        tmid: Option<&String>,
        group: bool,
    ) -> Row {
        let ws = c.workspace;
        // The room leads the line and does not turn it.
        let mut place = shown_name(&c.room_name(rid)).into_owned();
        if let Some(t) = tmid {
            let title = thread_title(ws, t);
            place = format!("{place} · {}", t!("inbox.in_thread", title = title));
        } else if group {
            place = format!("{place} · {}", t!("inbox.group_mention"));
        }
        let tools = Tools::Mention {
            tmid: tmid
                .or(m.tmid.as_ref())
                .cloned()
                .unwrap_or_else(|| m.id.clone()),
            in_thread: tmid.is_some(),
            online: c.online,
        };
        let place = Place { text: place, group };
        self.row(c, &common.in_room(ws, rid), rid, m, tools, Some(place))
    }

    fn mention_message<'w>(&self, ws: &'w Workspace, item: &ActivityItem) -> Option<&'w RcMessage> {
        let feeds = ws.feeds();
        match item {
            ActivityItem::Mention { rid, mid, .. } => {
                feeds.feed(rid)?.messages().iter().find(|m| &m.id == mid)
            }
            ActivityItem::ThreadMention { rid, tmid, .. } => feeds.thread_mention(rid, tmid),
            _ => None,
        }
    }

    /// A room with mentions none of which is loaded.
    fn room_line(
        &self,
        c: &Ctx<'_>,
        rid: &str,
        group: bool,
        pending: &PendingMentions,
    ) -> Element<'static, Msg> {
        let kind = if group {
            BadgeKind::GroupMention
        } else {
            BadgeKind::Mention
        };
        let note: Element<'static, Msg> = match pending {
            PendingMentions::Loading => row![
                spinner(12.0),
                caption(t!("sidebar.thread_loading").into_owned())
            ]
            .spacing(SPACE_1)
            .align_y(Alignment::Center)
            .into(),
            PendingMentions::Failed(e) => row![
                caption(t!("inbox.load_failed", error = e.as_str()).into_owned()),
                link(t!("inbox.retry").into_owned(), Msg::Retry(rid.to_owned())),
            ]
            .spacing(SPACE_2)
            .align_y(Alignment::Center)
            .into(),
            PendingMentions::Older => caption(t!("inbox.older_mentions").into_owned()),
        };
        let line = row![
            kind_dot(kind),
            c.room_avatar(rid, 20.0),
            ellipsis(c.room_name(rid))
                .size(TEXT_BODY)
                .font(font_semibold()),
            note,
        ]
        .spacing(SPACE_2)
        .align_y(Alignment::Center);
        common::list_row(line, Some(Msg::OpenRoom(rid.to_owned())))
    }

    fn thread_row(&self, c: &Ctx<'_>, t: &ThreadListItem) -> Element<'static, Msg> {
        let title = crate::workspace::sidebar::thread_title_text(t);
        let kind =
            crate::workspace::sidebar::thread_kind_in(c.workspace, t, c.prefs.indicator_scheme)
                .unwrap_or(BadgeKind::Thread);
        let vc = c.room_ctx(&t.rid);
        let mut meta = format!(
            "{} · {}",
            t.room_name,
            t!("room_panel.replies", count = t.tcount)
        );
        if t.tlm.is_some() {
            meta = format!(
                "{meta} · {}",
                t!(
                    "room_panel.last_reply",
                    time = common::time_label(t.tlm, &vc)
                )
            );
        }
        let main = row![
            kind_dot(kind),
            icon::sized(Icon::MessageCircle, 16.0).style(style::text_secondary),
            column![
                prose_line(title).size(TEXT_BODY).font(font_semibold()),
                caption(meta),
            ]
            .spacing(2)
            .width(Length::Fill),
            icon_button_with(
                Icon::Check,
                c.online.then(|| Msg::MarkThreadRead {
                    rid: t.rid.clone(),
                    tmid: t.tmid.clone(),
                }),
                t!("inbox.mark_read").into_owned(),
                false,
                28.0,
            ),
            icon_button_with(
                Icon::Reply,
                Some(Msg::ReplyInThread {
                    rid: t.rid.clone(),
                    tmid: t.tmid.clone(),
                }),
                t!("inbox.reply_in_thread").into_owned(),
                false,
                28.0,
            ),
        ]
        .spacing(SPACE_2)
        .align_y(Alignment::Center);
        common::list_row(
            main,
            Some(Msg::OpenThread {
                rid: t.rid.clone(),
                tmid: t.tmid.clone(),
            }),
        )
    }
}

/// The name of a thread by its parent, if loaded, as the sidebar makes it
/// (the first line, else what the parent carries), cut to 60 characters.
fn thread_title(ws: &Workspace, tmid: &str) -> String {
    ws.thread_index()
        .parent(tmid)
        .map(|p| {
            // As the sidebar names it: never the server text of an
            // encrypted parent this process has not decrypted.
            if crate::e2e::shown::undecrypted(p) {
                return t!("preview.encrypted").into_owned();
            }
            match room_list::thread_title(p) {
                ThreadTitle::Text(t) if t.trim().is_empty() => t!("room_panel.thread").into_owned(),
                ThreadTitle::Text(t) => t.chars().take(60).collect(),
                _ => String::new(),
            }
        })
        .unwrap_or_default()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod rc_tests {
    use super::*;
    use rocketchat::models::{Mention, Room, RoomType, Subscription, User, UserRef};
    use rustket_core::Change;

    fn ws() -> Workspace {
        let mut ws = Workspace::new();
        ws.apply_me(User {
            id: "me".into(),
            username: Some("me".into()),
            ..Default::default()
        });
        for (rid, unread) in [("hot", 2), ("read", 0)] {
            ws.apply_room(
                Change::Inserted,
                Room {
                    id: rid.into(),
                    t: RoomType::Channel,
                    name: Some(rid.into()),
                    ..Default::default()
                },
            );
            ws.apply_subscription(
                Change::Inserted,
                Subscription {
                    id: format!("s-{rid}"),
                    rid: rid.into(),
                    name: rid.into(),
                    t: RoomType::Channel,
                    open: true,
                    unread,
                    user_mentions: unread,
                    alert: unread > 0,
                    u: UserRef {
                        id: "me".into(),
                        username: Some("me".into()),
                        name: None,
                    },
                    ..Default::default()
                },
            );
        }
        ws
    }

    /// A thread whose parent quotes a message is named by the parent's text.
    #[test]
    fn thread_titles_leave_quote_links_out() {
        let mut ws = ws();
        ws.set_thread_config(
            rustket_core::config::ThreadsMode::UnreadKept,
            [("hot", "p")],
        );
        ws.apply_thread_parents(vec![RcMessage {
            id: "p".into(),
            rid: "hot".into(),
            msg: "[ ](https://chat.example.com/channel/x?msg=abc)\nagreed".into(),
            tcount: Some(1),
            ..Default::default()
        }]);
        assert_eq!(thread_title(&ws, "p"), "agreed");
        // A parent that only quotes is named by what it quotes.
        ws.apply_thread_parents(vec![RcMessage {
            id: "p".into(),
            rid: "hot".into(),
            msg: "[ ](https://chat.example.com/channel/x?msg=abc)".into(),
            tcount: Some(1),
            attachments: Some(vec![rocketchat::models::MessageAttachment {
                text: Some("the quoted text".into()),
                ..Default::default()
            }]),
            ..Default::default()
        }]);
        assert_eq!(thread_title(&ws, "p"), "the quoted text");
        // One that says nothing at all has the panel's word, not a blank.
        ws.apply_thread_parents(vec![RcMessage {
            id: "p".into(),
            rid: "hot".into(),
            tcount: Some(1),
            ..Default::default()
        }]);
        assert_eq!(thread_title(&ws, "p"), t!("room_panel.thread"));
    }

    /// A thread whose parent has nothing to show is called "Thread" in the
    /// list, as in the sidebar.
    #[test]
    fn a_thread_without_a_text_has_a_name() {
        rust_i18n::set_locale("en");
        let ws = ws();
        let (sid, url) = (
            ServerId("s".into()),
            ServerUrl::parse("http://localhost:3000").unwrap(),
        );
        let (images, prefs) = (Images::new(None), UiPrefs::default());
        let state = InboxState::default();
        let c = Ctx {
            server_id: &sid,
            server: &url,
            workspace: &ws,
            images: &images,
            prefs: &prefs,
            state: &state,
            online: true,
            now: Instant::now(),
        };
        let shown = |title: ThreadTitle| {
            let t = ThreadListItem {
                rid: "hot".into(),
                tmid: "t".into(),
                room_name: "room".into(),
                room_kind: room_list::RoomKind::Channel,
                title,
                author: None,
                avatar: room_list::Avatar::Room {
                    rid: "hot".into(),
                    etag: None,
                },
                tcount: 1,
                tlm: None,
                unread: None,
                kept: false,
                following: false,
                starred: false,
                flag: None,
            };
            crate::tree_probe::texts(InboxScreen::new(InboxKind::Activity).thread_row(&c, &t))
        };
        let has = |texts: &[String], want: &str| texts.iter().any(|t| t == want);
        let t = shown(ThreadTitle::Text(String::new()));
        assert!(has(&t, "Thread"), "{t:?}");
        let t = shown(ThreadTitle::Text("agreed".into()));
        assert!(has(&t, "agreed") && !has(&t, "Thread"), "{t:?}");
    }

    /// The views' room header draws the RC counter of an unread room only,
    /// and a mention of the user tints its row under Rustket only.
    #[test]
    fn views_follow_the_scheme() {
        let ws = ws();
        assert!(room_badge_rc(&ws, "hot").is_some());
        assert!(room_badge_rc(&ws, "read").is_none());
        assert!(room_badge_rc(&ws, "missing").is_none());
        let m = RcMessage {
            id: "m".into(),
            rid: "hot".into(),
            msg: "@me hi".into(),
            u: UserRef {
                id: "bob".into(),
                username: Some("bob".into()),
                name: None,
            },
            mentions: Some(vec![Mention {
                id: "me".into(),
                username: Some("me".into()),
                ..Default::default()
            }]),
            ..Default::default()
        };
        assert!(mention_tint(IndicatorScheme::Rustket, &ws, &m));
        assert!(!mention_tint(IndicatorScheme::RocketChat, &ws, &m));
    }

    /// "Mark as read" of a mention needs the session: a row kept from before it
    /// came or went is another one. So is a row whose buttons go elsewhere.
    #[test]
    fn a_row_is_of_its_connection_and_buttons() {
        let ws = ws();
        let (sid, url) = (
            ServerId("s".into()),
            ServerUrl::parse("http://localhost:3999").unwrap(),
        );
        let (images, prefs) = (Images::new(None), UiPrefs::default());
        let state = InboxState::default();
        let screen = InboxScreen::new(InboxKind::Activity);
        let m = RcMessage {
            id: "m".into(),
            rid: "hot".into(),
            msg: "@me hi".into(),
            ..Default::default()
        };
        let row = |online: bool, tmid: Option<&str>, group: bool| {
            let c = Ctx {
                server_id: &sid,
                server: &url,
                workspace: &ws,
                images: &images,
                prefs: &prefs,
                state: &state,
                online,
                now: Instant::now(),
            };
            let common = Common::new(&c.room_ctx("hot"), "hot");
            let tmid = tmid.map(str::to_owned);
            let mut row = screen.mention(&c, &common, "hot", &m, tmid.as_ref(), group);
            // The minute may change between two rows.
            row.body = 0;
            row
        };
        let first = row(true, None, false);
        assert_eq!(first, row(true, None, false));
        assert_ne!(first, row(false, None, false), "the connection");
        assert_ne!(first, row(true, Some("t"), false), "a thread");
        assert_ne!(first, row(true, None, true), "a mention of all");
    }

    /// "Mark as read" takes its row off the list. Pressed again on the
    /// keyboard it is the next row's, until the last one is gone.
    #[test]
    fn marking_read_goes_on_with_the_next_row() {
        use iced_runtime::user_interface::{Cache, UserInterface};
        rust_i18n::set_locale("en");
        let ts = |n: i64| rocketchat::RcDate::from_millis(1_700_000_000_000 + n * 60_000);
        let mut ws = ws();
        let rooms = ["a", "b", "c"];
        for (rid, n) in rooms.into_iter().zip(1..) {
            ws.apply_room(
                Change::Inserted,
                Room {
                    id: rid.into(),
                    t: RoomType::Channel,
                    name: Some(rid.into()),
                    lm: ts(n),
                    ..Default::default()
                },
            );
            ws.apply_subscription(
                Change::Inserted,
                Subscription {
                    id: format!("s-{rid}"),
                    rid: rid.into(),
                    name: rid.into(),
                    t: RoomType::Channel,
                    open: true,
                    unread: 1,
                    user_mentions: 1,
                    alert: true,
                    ls: ts(0),
                    tunread: (rid == "a").then(|| vec!["p".into()]),
                    ..Default::default()
                },
            );
            let req = ws.begin_feed(rid, false).unwrap();
            let m = RcMessage {
                id: format!("m-{rid}"),
                rid: rid.into(),
                msg: "@me hi".into(),
                ts: ts(n),
                mentions: Some(vec![Mention {
                    id: "me".into(),
                    username: Some("me".into()),
                    ..Default::default()
                }]),
                ..Default::default()
            };
            let page = rocketchat::models::History {
                messages: vec![m],
                raw_len: 1,
                ..Default::default()
            };
            ws.finish_feed(&req, Ok(page));
        }
        ws.set_thread_config(rustket_core::config::ThreadsMode::UnreadKept, [("a", "p")]);
        ws.apply_thread_parents(vec![RcMessage {
            id: "p".into(),
            rid: "a".into(),
            msg: "a thread".into(),
            tcount: Some(1),
            ..Default::default()
        }]);
        // "hot" has mentions and nothing loaded: a row without a button in
        // Activity, the last room in All unreads.
        let (sid, url) = (
            ServerId("s".into()),
            ServerUrl::parse("http://localhost:3999").unwrap(),
        );
        let (images, prefs) = (Images::new(None), UiPrefs::default());
        for (kind, want) in [
            (InboxKind::Unreads, ["c", "b", "a", "hot"]),
            (InboxKind::Activity, ["c", "b", "a", "p"]),
        ] {
            let mut screen = InboxScreen::new(kind);
            let mut state = InboxState::default();
            let mut cache = Cache::default();
            let mut renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
                rustket_ui::theme::font_regular(),
                iced::Pixels(TEXT_BODY),
            ));
            let mut pass = |screen: &InboxScreen, state: &InboxState, tab: bool, enter: bool| {
                let c = Ctx {
                    server_id: &sid,
                    server: &url,
                    workspace: &ws,
                    images: &images,
                    prefs: &prefs,
                    state,
                    online: true,
                    now: Instant::now(),
                };
                let size = iced::Size::new(900.0, 700.0);
                let kept = std::mem::take(&mut cache);
                let mut ui = UserInterface::build(screen.view(&c), size, kept, &mut renderer);
                if tab {
                    let next = rustket_ui::widget::focus_cycle(true);
                    crate::tree_probe::run_operations(&mut ui, &renderer, next);
                }
                let mut said = Vec::new();
                if enter {
                    let _ = ui.update(
                        &[crate::tree_probe::enter()],
                        iced::mouse::Cursor::Unavailable,
                        &mut renderer,
                        &mut iced::advanced::clipboard::Null,
                        &mut said,
                    );
                }
                cache = ui.into_cache();
                said
            };
            let marked = |said: &[Msg]| match said {
                [Msg::MarkRead(id) | Msg::MarkThreadRead { tmid: id, .. }] => Some(id.clone()),
                _ => None,
            };
            // Until the first "Mark as read"; what the others would do is left out.
            let first = (0..40).find_map(|_| {
                let said = pass(&screen, &state, true, true);
                marked(&said).map(|_| said)
            });
            let mut said = first.unwrap();
            for id in want {
                assert_eq!(marked(&said).as_deref(), Some(id), "{kind:?}: {said:?}");
                for m in std::mem::take(&mut said) {
                    screen.update(m, &ws, &mut state, false, true);
                }
                said = pass(&screen, &state, false, true);
            }
            assert!(said.is_empty(), "{kind:?}: {said:?}");

            // "Reply in thread" has the focus and its row leaves by itself: the
            // next row has no such button, or one with another icon, and Enter
            // marks nothing as read.
            let mut screen = InboxScreen::new(kind);
            let mut state = InboxState::default();
            let in_thread = |said: &[Msg], id: &str| matches!(said, [Msg::ReplyInThread { tmid, .. }] if tmid == id);
            let found = (0..40).any(|_| in_thread(&pass(&screen, &state, true, true), "m-a"));
            assert!(found, "{kind:?}");
            screen.update(Msg::MarkRead("a".into()), &ws, &mut state, false, true);
            let said = pass(&screen, &state, false, true);
            let right = match kind {
                InboxKind::Unreads => matches!(&said[..], [Msg::OpenRoom(rid)] if rid == "hot"),
                _ => in_thread(&said, "p"),
            };
            assert!(right, "{kind:?}: {said:?}");
        }
    }
}
