//! Room header: avatar, name, topic / presence / parent room, buttons that open
//! the right panel and the room menu (lists, preferences, favorite, hide,
//! leave …).
//! Strings: `locales/room_header.yml` (`room_header.*`).

use crate::i18n::t;
use iced::widget::{column, container, mouse_area, row};
use iced::{Alignment, Element, Length, Subscription, Theme};
use rocketchat::models::{RoomType, UserStatus};
use rustket_core::config::IndicatorScheme;
use rustket_core::permissions;
use rustket_core::room_list;
use rustket_core::workspace::{Changes, Workspace};
use rustket_ui::icon::{self, Icon};
use rustket_ui::style;
use rustket_ui::theme::{
    HEADER_HEIGHT, SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_CAPTION, TEXT_SMALL, TEXT_SUBTITLE,
    font_semibold, tokens,
};
use rustket_ui::widget::{
    BadgeCap, BadgeKind, BadgePlace, ChipKind, MenuEntry, MenuItem, Placement, chip, divider,
    ellipsis, icon_button_with, popover, popover_menu, presence_dot, prose_line,
};

use super::panel::common::{self, RoomAction, RoomActionView};
use super::{Action, Effect, UpdateCtx, ViewCtx, panel};
use crate::error::Res;

#[derive(Debug, Clone)]
pub enum Message {
    TogglePanel(panel::Kind),
    ToggleMenu,
    CloseMenu,
    /// A menu entry opening a panel.
    MenuPanel(panel::Kind),
    Room(RoomAction),
    Confirm,
    Cancel,
    Done(RoomAction, Res<()>),
    OpenRoom(String),
    /// Menu: create a discussion in this room.
    CreateDiscussion,
    /// The "Video call" button (`crate::videoconf`).
    StartCall,
    /// Omnichannel quick action or panel (`crate::omnichannel::room`).
    Omni(crate::omnichannel::room::Request),
    /// Menu: an app action button (`crate::uikit::buttons`).
    UiKit(Box<crate::uikit::UiKitMsg>),
    /// End-to-end encryption: menu entries, dialogs, room body buttons.
    E2e(crate::e2e::room::Msg),
    /// Menu: set the room's flag (`None`: remove it).
    Flag(Option<rustket_core::flags::FlagColor>),
    /// A bookmark chip: open its link.
    OpenBookmark(String),
    /// Bookmarks row or menu: open the "Add bookmark" dialog.
    AddBookmark,
    /// The "Add bookmark" dialog.
    Bookmark(super::bookmarks::Msg),
    BookmarkSaved(Res<super::bookmarks::Saved>),
}

pub struct Header {
    rid: String,
    /// The open right panel (set by `RoomView` before each update): menu
    /// entries open their panel, or keep it open, instead of toggling it.
    panel: Option<panel::Kind>,
    menu_open: bool,
    confirm: Option<RoomAction>,
    busy: bool,
    /// End-to-end encryption dialogs of this room.
    e2e: crate::e2e::room::RoomE2e,
    /// The open "Add bookmark" dialog.
    add_bookmark: Option<super::bookmarks::AddBookmark>,
}

/// What the header shows for a room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Buttons {
    pub threads: bool,
    /// The dot of the Threads button ([`threads_badge`]).
    pub threads_unread: Option<BadgeKind>,
    pub discussions: bool,
    pub members: bool,
    pub team_channels: bool,
    /// Members are team members (a team main room the user is in; a
    /// non-member previewing gets an empty `teams.members`).
    pub team_members: bool,
    /// Info opens the user profile in 1:1 DMs.
    pub info: panel::Kind,
}

/// The dot of the room header's Threads button: the strongest unread
/// thread of the room (`room_list::threads_unread`), whatever the sidebar's
/// Threads section mode, so unread threads stay findable with it off.
pub fn threads_badge(sub: Option<&rocketchat::models::Subscription>) -> Option<BadgeKind> {
    sub.and_then(room_list::threads_unread)
        .map(crate::workspace::sidebar::widget_kind)
}

/// Rocket.Chat's counter on the Threads button (`useThreadRoomAction`):
/// the number of unread threads, coloured Mention > GroupMention > Thread,
/// whatever the room's R1–R4. `None` without the button or unread threads.
pub fn threads_counter(
    b: &Buttons,
    sub: Option<&rocketchat::models::Subscription>,
) -> Option<(u64, BadgeKind)> {
    if !b.threads {
        return None;
    }
    sub.and_then(rustket_core::indicators::rc_threads_button)
        .map(|(n, v)| (n, crate::workspace::sidebar::widget_kind(v)))
}

/// Characters of a topic or an announcement the header reads: one line of it
/// fits, and every layout pass lays out only this much.
const TOPIC_CHARS: usize = 1024;

/// The header's one line of `topic` (its first [`TOPIC_CHARS`]
/// characters).
pub(crate) fn topic_line(topic: &str, clock_24h: bool) -> String {
    crate::format::md_one_line_start(topic, TOPIC_CHARS, clock_24h)
}

/// The line of the announcement bar of `rid` ([`topic_line`] of the room's
/// announcement), `None` when there is nothing to show.
fn announcement_line(ws: &Workspace, rid: &str, clock_24h: bool) -> Option<String> {
    ws.room(rid)?
        .room
        .as_ref()?
        .announcement
        .as_deref()
        .map(|t| topic_line(t, clock_24h))
        .filter(|a| !a.is_empty())
}

/// 1:1 direct message partner (username), if `rid` is one.
pub fn dm_partner(ws: &Workspace, rid: &str) -> Option<String> {
    let e = ws.room(rid)?;
    if e.room_type() != RoomType::Direct {
        return None;
    }
    let room = e.room.as_ref();
    let uids = room.and_then(|r| r.uids.as_ref()).map_or(0, Vec::len);
    if uids > 2 {
        return None;
    }
    let me = ws.username().unwrap_or_default();
    room.and_then(|r| r.usernames.as_ref())
        .and_then(|u| u.iter().find(|n| n.as_str() != me).cloned())
        .or_else(|| Some(e.name().to_owned()).filter(|n| !n.is_empty()))
}

pub fn buttons(ws: &Workspace, rid: &str) -> Buttons {
    let dm = dm_partner(ws, rid);
    let entry = ws.room(rid);
    // Omnichannel rooms: the chat info panel; no threads, discussions or members.
    if entry.is_some_and(|e| e.room_type() == RoomType::Livechat) {
        return Buttons {
            threads: false,
            threads_unread: None,
            discussions: false,
            members: false,
            team_channels: false,
            team_members: false,
            info: panel::Kind::Omnichannel(crate::omnichannel::panel::PanelKind::Info),
        };
    }
    let threads = ws.settings().threads_enabled();
    Buttons {
        threads,
        threads_unread: threads
            .then(|| threads_badge(ws.subscription(rid)))
            .flatten(),
        // Discussions cannot be nested (the web hides it inside one too).
        discussions: ws.settings().discussions_enabled()
            && !entry.is_some_and(|e| e.is_discussion()),
        members: dm.is_none(),
        team_channels: entry.is_some_and(|e| e.is_team()),
        team_members: entry.is_some_and(|e| e.is_team()) && ws.subscription(rid).is_some(),
        info: match dm {
            Some(u) => panel::Kind::UserInfo(u),
            None => panel::Kind::Info,
        },
    }
}

/// Menu entries for `rid`.
/// `overflow`: header buttons that did not fit, listed first.
pub fn menu_entries(
    ws: &Workspace,
    rid: &str,
    overflow: &[HeaderButton],
) -> Vec<MenuEntry<Message>> {
    menu_entries_counted(ws, rid, overflow, None)
}

/// [`menu_entries`] where a moved Threads button shows `threads` (the
/// Rocket.Chat counter, [`threads_counter`]) as a pill in place of its dot.
pub fn menu_entries_counted(
    ws: &Workspace,
    rid: &str,
    overflow: &[HeaderButton],
    threads: Option<(u64, BadgeKind)>,
) -> Vec<MenuEntry<Message>> {
    let mut v: Vec<MenuEntry<Message>> = Vec::new();
    let item = |icon: Icon, key: &str, kind: panel::Kind| -> MenuEntry<Message> {
        MenuItem::new(t!(key).into_owned(), Message::MenuPanel(kind))
            .icon(icon)
            .into()
    };
    for b in overflow {
        let item =
            MenuItem::new(t!(b.key).into_owned(), Message::MenuPanel(b.kind.clone())).icon(b.icon);
        let item = match threads {
            Some(c) if b.kind == panel::Kind::Threads => item.badge(Some(c)),
            _ => item.dot(b.dot),
        };
        v.push(item.into());
    }
    if !overflow.is_empty() {
        v.push(MenuEntry::Separator);
    }
    let room_type = ws.room(rid).map(|e| e.room_type());
    let direct = room_type == Some(RoomType::Direct);
    if ws.settings().allow_pinning() {
        v.push(item(Icon::Pin, "room_header.pinned", panel::Kind::Pinned));
    }
    v.push(item(
        Icon::Star,
        "room_header.starred",
        panel::Kind::Starred,
    ));
    // The web offers mentions in channels, groups and teams only.
    if !direct {
        v.push(item(
            Icon::AtSign,
            "room_header.mentions",
            panel::Kind::Mentions,
        ));
    }
    v.push(item(
        Icon::Paperclip,
        "room_header.files",
        panel::Kind::Files,
    ));
    v.push(MenuEntry::Separator);
    if rustket_core::room_notify::offered(ws, rid) {
        v.push(item(
            Icon::Bell,
            "room_header.notification_prefs",
            panel::Kind::NotificationPrefs,
        ));
    }
    if panel::settings::offered(ws, rid) {
        v.push(item(
            Icon::Settings,
            "room_header.room_settings",
            panel::Kind::RoomSettings,
        ));
        if crate::room::bookmarks::can_add(ws, rid) {
            v.push(
                MenuItem::new(t!("bookmarks.add").into_owned(), Message::AddBookmark)
                    .icon(Icon::BookmarkPlus)
                    .into(),
            );
        }
    }
    for (icon, key, kind) in crate::teams::header_menu(ws, rid) {
        v.push(item(icon, key, kind));
    }
    // Direct messages do not accept invites (`error-room-type-not-allowed`).
    if rustket_core::room_admin::invite_offered(ws, rid) {
        v.push(item(
            Icon::UserPlus,
            "room_header.invite",
            panel::Kind::Invite,
        ));
    }
    if permissions::can_create_discussion(ws, Some(rid)) && ws.subscription(rid).is_some() {
        v.push(
            MenuItem::new(
                t!("room_header.create_discussion").into_owned(),
                Message::CreateDiscussion,
            )
            .icon(Icon::MessagesSquare)
            .into(),
        );
    }
    v.extend(crate::e2e::room::menu_entries_with(ws, rid, Message::E2e));
    let fav = common::is_favorite(ws, rid);
    let actions = [
        RoomAction::Favorite(!fav),
        RoomAction::MarkRead,
        RoomAction::Hide,
        RoomAction::Leave,
    ];
    let allowed: Vec<RoomAction> = actions
        .into_iter()
        .filter(|a| common::room_action_allowed(ws, rid, *a))
        .collect();
    if !allowed.is_empty() {
        v.push(MenuEntry::Separator);
    }
    let item = |a: RoomAction| -> MenuEntry<Message> {
        MenuItem::new(a.label(), Message::Room(a))
            .icon(a.icon())
            .danger(a.danger())
            .into()
    };
    // Favorites, the flag block, then the other actions.
    let (fav_action, rest): (Vec<RoomAction>, Vec<RoomAction>) = allowed
        .into_iter()
        .partition(|a| matches!(a, RoomAction::Favorite(_)));
    v.extend(fav_action.into_iter().map(item));
    if crate::workspace::flag_menu::can_flag_room(ws, rid) {
        if !matches!(v.last(), Some(MenuEntry::Separator)) {
            v.push(MenuEntry::Separator);
        }
        v.extend(crate::workspace::flag_menu::entries(
            ws.flags(),
            ws.room_flag(rid),
            Message::Flag,
        ));
        if !rest.is_empty() {
            v.push(MenuEntry::Separator);
        }
    }
    v.extend(rest.into_iter().map(item));
    v.extend(crate::uikit::buttons::room_entries(ws, rid, |m| {
        Message::UiKit(Box::new(m))
    }));
    v
}

/// How many of `total` omnichannel actions stay inline in a header `width`
/// px wide next to `room_slots` room buttons (incl. the menu trigger), so
/// the room name keeps [`MIN_TITLE_WIDTH`].
fn omni_inline(width: f32, room_slots: usize, total: usize) -> usize {
    let budget = width - 2.0 * SPACE_4 - 32.0 - 2.0 * SPACE_3 - MIN_TITLE_WIDTH;
    let free = budget - room_slots as f32 * BUTTON_SLOT;
    ((free / BUTTON_SLOT).floor().max(0.0) as usize).min(total)
}

/// Omnichannel actions moved into the header menu, above its other entries.
fn omni_entries(
    actions: Vec<crate::omnichannel::room::HeaderAction>,
    mut entries: Vec<MenuEntry<Message>>,
) -> Vec<MenuEntry<Message>> {
    if actions.is_empty() {
        return entries;
    }
    let mut v: Vec<MenuEntry<Message>> = actions
        .into_iter()
        .map(|a| {
            let disabled = a.request.is_none();
            let msg = a.request.map_or(Message::CloseMenu, Message::Omni);
            MenuItem::new(a.label, msg)
                .icon(a.icon)
                .disabled(disabled)
                .into()
        })
        .collect();
    if !entries.is_empty() {
        v.push(MenuEntry::Separator);
    }
    v.append(&mut entries);
    v
}

/// `button` with an unread dot on its top-right corner. Always a stack, so
/// the button keeps its widget state when the dot comes and goes.
fn with_dot<'a>(button: Element<'a, Message>, dot: Option<BadgeKind>) -> Element<'a, Message> {
    let layer: Element<'a, Message> = match dot {
        Some(kind) => container(rustket_ui::widget::dot(kind, 8.0))
            .width(Length::Fill)
            .align_x(Alignment::End)
            .padding(iced::Padding::ZERO.top(3.0).right(3.0))
            .into(),
        None => iced::widget::space().into(),
    };
    iced::widget::stack![button, layer].into()
}

/// Room kept above and right of the Threads button for the counter pill,
/// which sits over the icon's corner like Rocket.Chat's
/// `translate(30%, -30%)`.
const COUNTER_ROOM: f32 = 6.0;

/// `button` with Rocket.Chat's counter pill on its top-right corner (content
/// palette, `99+`); a stack like [`with_dot`], on a base padded by
/// [`COUNTER_ROOM`] (bottom too, so the button stays centred in the row).
fn with_counter<'a>(
    button: Element<'a, Message>,
    counter: Option<(u64, BadgeKind)>,
) -> Element<'a, Message> {
    let button = container(button).padding(
        iced::Padding::ZERO
            .top(COUNTER_ROOM)
            .bottom(COUNTER_ROOM)
            .right(COUNTER_ROOM),
    );
    let layer: Element<'a, Message> = match counter {
        Some((n, kind)) => container(rustket_ui::widget::badge_in(
            n,
            kind,
            BadgePlace::Content,
            BadgeCap::At99,
        ))
        .width(Length::Fill)
        .align_x(Alignment::End)
        .into(),
        None => iced::widget::space().into(),
    };
    iced::widget::stack![button, layer].into()
}

/// What an inline header button carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ButtonDecor {
    /// Rocket.Chat's counter pill (the Threads button under that scheme).
    Counter(Option<(u64, BadgeKind)>),
    Dot(Option<BadgeKind>),
}

/// The decoration of inline button `hb` under `scheme`; `counter` is the
/// Threads counter ([`threads_counter`]).
fn button_decor(
    scheme: IndicatorScheme,
    hb: &HeaderButton,
    counter: Option<(u64, BadgeKind)>,
) -> ButtonDecor {
    if scheme == IndicatorScheme::RocketChat && hb.kind == panel::Kind::Threads {
        ButtonDecor::Counter(counter)
    } else {
        ButtonDecor::Dot(hb.dot)
    }
}

/// The strongest of the dots of header buttons moved into the menu (the
/// menu trigger shows it).
fn strongest_dot(dots: impl Iterator<Item = BadgeKind>) -> Option<BadgeKind> {
    room_list::strongest(dots.map(crate::workspace::sidebar::core_kind))
        .map(crate::workspace::sidebar::widget_kind)
}

/// The dot of the menu trigger: the strongest dot of the buttons moved
/// into the menu; none under Rocket.Chat (Q23).
fn trigger_dot(scheme: IndicatorScheme, overflow: &[HeaderButton]) -> Option<BadgeKind> {
    match scheme {
        IndicatorScheme::Rustket => strongest_dot(overflow.iter().filter_map(|b| b.dot)),
        IndicatorScheme::RocketChat => None,
    }
}

/// Narrow headers drop the call button: "Video call" moves to the menu top.
fn with_call_entry(
    mut entries: Vec<MenuEntry<Message>>,
    ws: &Workspace,
    rid: &str,
    call_inline: bool,
) -> Vec<MenuEntry<Message>> {
    use rustket_core::teams::{CallButton, video_call_button};
    if call_inline || video_call_button(ws, rid) != CallButton::Enabled {
        return entries;
    }
    let item = MenuItem::new(t!("videoconf.call").into_owned(), Message::StartCall)
        .icon(Icon::Video)
        .into();
    entries.insert(0, MenuEntry::Separator);
    entries.insert(0, item);
    entries
}

/// A header button opening a panel.
#[derive(Debug, Clone)]
pub struct HeaderButton {
    pub icon: Icon,
    pub key: &'static str,
    pub kind: panel::Kind,
    /// Unread dot on the button (or after its menu entry).
    pub dot: Option<BadgeKind>,
}

const BUTTON_SLOT: f32 = 32.0 + SPACE_1;
/// Width kept for the room name before buttons move into the menu.
const MIN_TITLE_WIDTH: f32 = 160.0;

/// Splits the header buttons into the ones shown inline and the ones moved
/// into the menu for a header `width` px wide, plus whether the disabled
/// call placeholder still fits. Team channels, discussions, threads,
/// members and search go into the menu in that order; Info always stays.
pub fn layout_buttons(b: &Buttons, width: f32) -> (Vec<HeaderButton>, Vec<HeaderButton>, bool) {
    let info_key = if matches!(b.info, panel::Kind::UserInfo(_)) {
        "room_header.user_info"
    } else {
        "room_header.room_info"
    };
    // Display order with a drop priority (lower drops first).
    let mut all: Vec<(u8, HeaderButton)> = Vec::new();
    let mut push = |prio: u8, icon: Icon, key: &'static str, kind: panel::Kind| {
        let dot = if kind == panel::Kind::Threads {
            b.threads_unread
        } else {
            None
        };
        all.push((
            prio,
            HeaderButton {
                icon,
                key,
                kind,
                dot,
            },
        ));
    };
    if b.threads {
        push(
            3,
            Icon::MessageCircle,
            "room_header.threads",
            panel::Kind::Threads,
        );
    }
    push(u8::MAX, Icon::Info, info_key, b.info.clone());
    if b.team_channels {
        push(
            1,
            Icon::LayoutList,
            "room_header.team_channels",
            panel::Kind::TeamChannels,
        );
    }
    if b.discussions {
        push(
            2,
            Icon::MessagesSquare,
            "room_header.discussions",
            panel::Kind::Discussions,
        );
    }
    if b.members {
        // A team main room lists team members with team roles.
        let kind = if b.team_members {
            panel::Kind::TeamMembers
        } else {
            panel::Kind::Members
        };
        push(4, Icon::Users, "room_header.members", kind);
    }
    push(5, Icon::Search, "room_header.search", panel::Kind::Search);

    let budget = width - 2.0 * SPACE_4 - 32.0 - 2.0 * SPACE_3 - MIN_TITLE_WIDTH;
    // Slots: the buttons, the menu trigger and the call placeholder.
    let fits = |n: usize| (n as f32) * BUTTON_SLOT <= budget;
    let call = fits(all.len() + 2);
    let mut overflow_prios: Vec<u8> = Vec::new();
    if !call {
        let mut prios: Vec<u8> = all
            .iter()
            .map(|(p, _)| *p)
            .filter(|p| *p != u8::MAX)
            .collect();
        prios.sort_unstable();
        for p in prios {
            if fits(all.len() - overflow_prios.len() + 1) {
                break;
            }
            overflow_prios.push(p);
        }
    }
    let (over, inline): (Vec<_>, Vec<_>) = all
        .into_iter()
        .partition(|(p, _)| overflow_prios.contains(p));
    (
        inline.into_iter().map(|(_, b)| b).collect(),
        over.into_iter().map(|(_, b)| b).collect(),
        call,
    )
}

impl Header {
    pub fn new(rid: &str) -> Self {
        Self {
            rid: rid.to_owned(),
            panel: None,
            menu_open: false,
            confirm: None,
            busy: false,
            e2e: Default::default(),
            add_bookmark: None,
        }
    }

    pub fn update(&mut self, msg: Message, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        match msg {
            Message::TogglePanel(kind) => Action::effect(Effect::OpenPanel(kind)),
            Message::ToggleMenu => {
                self.menu_open = !self.menu_open;
                self.confirm = None;
                Action::none()
            }
            Message::CloseMenu => {
                self.menu_open = false;
                Action::none()
            }
            Message::MenuPanel(kind) => {
                self.menu_open = false;
                if self.panel.as_ref() == Some(&kind) {
                    return Action::none();
                }
                Action::effect(Effect::OpenPanel(kind))
            }
            Message::CreateDiscussion => {
                self.menu_open = false;
                Action::effect(Effect::StartDiscussion { pmid: None })
            }
            Message::UiKit(m) => {
                self.menu_open = false;
                Action::effect(Effect::UiKit(m))
            }
            Message::Room(RoomAction::MarkRead) => {
                self.menu_open = false;
                Action::effect(Effect::MarkAllRead)
            }
            Message::Room(a) => {
                self.menu_open = false;
                if a.needs_confirm() {
                    self.confirm = Some(a);
                    Action::none()
                } else {
                    self.run(a, ctx)
                }
            }
            Message::Confirm => match self.confirm {
                Some(a) => self.run(a, ctx),
                None => Action::none(),
            },
            Message::Cancel => {
                if !self.busy {
                    self.confirm = None;
                }
                Action::none()
            }
            Message::Done(a, r) => {
                self.busy = false;
                self.confirm = None;
                match r {
                    Ok(()) => a.done_action(),
                    Err(e) => Action::effect(common::error_toast(&a.label(), &e)),
                }
            }
            Message::OpenRoom(rid) => Action::effect(Effect::OpenRoom(rid)),
            Message::StartCall => {
                self.menu_open = false;
                Action::effect(Effect::Call(crate::videoconf::CallAction::Start(
                    self.rid.clone(),
                )))
            }
            Message::Omni(r) => {
                self.menu_open = false;
                Action::effect(Effect::Omni(r))
            }
            Message::E2e(m) => {
                self.menu_open = false;
                self.e2e.update(m, ctx).map(Message::E2e)
            }
            Message::Flag(color) => {
                self.menu_open = false;
                Action::effect(Effect::SetFlag(rustket_core::flags::FlagEdit::Room {
                    rid: self.rid.clone(),
                    color,
                }))
            }
            Message::OpenBookmark(url) => Action::effect(Effect::OpenUrl(url)),
            Message::AddBookmark => {
                self.menu_open = false;
                if !super::bookmarks::can_add(ctx.workspace, &self.rid) {
                    return Action::none();
                }
                self.add_bookmark = Some(Default::default());
                Action::task(iced::widget::operation::focus(super::bookmarks::URL_ID))
            }
            Message::Bookmark(m) => self.bookmark(m, ctx),
            Message::BookmarkSaved(r) => {
                let Some(d) = self.add_bookmark.as_mut() else {
                    return Action::none();
                };
                d.saving = false;
                match r {
                    Ok(super::bookmarks::Saved::Added) => {
                        self.add_bookmark = None;
                        Action::effect(common::ok_toast(t!("bookmarks.added").into_owned()))
                    }
                    Ok(super::bookmarks::Saved::DescriptionTooLong) => {
                        d.error = Some(t!("room_panel.text_too_long").into_owned());
                        Action::none()
                    }
                    Err(e) => {
                        d.error = Some(e.user_text());
                        Action::none()
                    }
                }
            }
        }
    }

    fn bookmark(&mut self, m: super::bookmarks::Msg, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        use super::bookmarks::Msg as B;
        let Some(d) = self.add_bookmark.as_mut() else {
            return Action::none();
        };
        match m {
            B::Title(v) => d.title = v,
            B::Url(v) => {
                d.url = v;
                d.error = None;
            }
            B::Cancel => {
                if !d.saving {
                    self.add_bookmark = None;
                }
            }
            B::Save => {
                if d.saving || d.url.trim().is_empty() {
                    return Action::none();
                }
                let Some(url) = super::bookmarks::normalize_url(&d.url) else {
                    d.error = Some(t!("bookmarks.invalid_url").into_owned());
                    return Action::none();
                };
                d.saving = true;
                let (rid, title) = (self.rid.clone(), d.title.clone());
                return Action::task(ctx.rest_task(
                    move |rest| super::bookmarks::save(rest, rid, title, url),
                    Message::BookmarkSaved,
                ));
            }
        }
        Action::none()
    }

    /// Whether [`Self::overlay`] shows something.
    pub fn has_overlay(&self) -> bool {
        self.add_bookmark.is_some() || self.e2e.dialog.is_some()
    }

    /// The E2E dialog over the room, if open.
    pub fn overlay<'a>(&'a self, ctx: &ViewCtx<'a>) -> Option<(Element<'a, Message>, Message)> {
        if let Some(d) = &self.add_bookmark {
            return Some((
                d.view(Message::Bookmark),
                Message::Bookmark(super::bookmarks::Msg::Cancel),
            ));
        }
        self.e2e
            .overlay(ctx)
            .map(|(e, d)| (e.map(Message::E2e), Message::E2e(d)))
    }

    /// What replaces the timeline of an encrypted room that cannot be read
    /// yet (enter/save the password, waiting for the room key).
    pub fn e2e_body<'a>(&'a self, ctx: &ViewCtx<'a>) -> Option<Element<'a, Message>> {
        let ws = ctx.workspace;
        let name = ws
            .room(&self.rid)
            .map(|e| room_list::display_name(ws, e, ws.use_real_names(ctx.prefs.use_real_names)))
            .unwrap_or_default();
        crate::e2e::room::body(ctx, name).map(|e| e.map(Message::E2e))
    }

    /// Which right panel is open (see [`Header::update`]).
    pub fn set_panel(&mut self, kind: Option<panel::Kind>) {
        self.panel = kind;
    }

    fn run(&mut self, a: RoomAction, ctx: &UpdateCtx<'_>) -> Action<Message> {
        if self.busy {
            return Action::none();
        }
        self.busy = true;
        let rid = self.rid.clone();
        Action::task(ctx.rest_task(move |rest| a.run(rest, rid), move |r| Message::Done(a, r)))
    }

    pub fn on_changes(&mut self, changes: &Changes, ctx: &mut UpdateCtx<'_>) -> Action<Message> {
        let _ = (changes, ctx);
        Action::none()
    }

    pub fn subscription(&self) -> Subscription<Message> {
        Subscription::none()
    }

    pub fn view<'a>(&'a self, ctx: &ViewCtx<'a>) -> Element<'a, Message> {
        let (server_id, server, rid, workspace, images, prefs, connected, panel_kind, now) = (
            ctx.server_id,
            ctx.server,
            ctx.rid,
            ctx.workspace,
            ctx.images,
            ctx.prefs,
            ctx.connected,
            ctx.panel,
            ctx.now,
        );
        let bar = iced::widget::responsive(move |size| {
            let ctx = ViewCtx {
                server_id,
                server,
                rid,
                workspace,
                images,
                prefs,
                connected,
                panel: panel_kind,
                uncovered: 0,
                now,
            };
            self.bar(&ctx, size.width)
        });
        // Always one node for the announcement, so the tree below keeps its
        // shape when one is set or cleared.
        column![
            container(bar)
                .height(HEADER_HEIGHT)
                .width(Length::Fill)
                .padding([0.0, SPACE_4])
                .center_y(HEADER_HEIGHT)
                .style(style::container_header),
            divider(),
            rustket_ui::widget::slot(self.announcement_bar(ctx), 0.0),
            rustket_ui::widget::slot(self.bookmarks_bar(ctx), 0.0),
        ]
        .spacing(0)
        .into()
    }

    /// The room announcement under the header, as in the web client; a click
    /// opens Room info with the whole text.
    fn announcement_bar<'a>(&'a self, ctx: &ViewCtx<'a>) -> Option<Element<'a, Message>> {
        let ws = ctx.workspace;
        let line = announcement_line(ws, &self.rid, ctx.prefs.clock_24h)?;
        let content = row![
            icon::sized(Icon::Megaphone, 14.0),
            prose_line(line)
                .size(TEXT_SMALL)
                .style(|t: &Theme| Some(tokens(t).info_fg)),
        ]
        .spacing(SPACE_2)
        .align_y(Alignment::Center);
        let mut area = mouse_area(
            container(content)
                .width(Length::Fill)
                .padding([SPACE_1 + 2.0, SPACE_4])
                .style(|t: &Theme| {
                    let tk = tokens(t);
                    container::Style {
                        text_color: Some(tk.info_fg),
                        background: Some(tk.info_bg.into()),
                        ..container::Style::default()
                    }
                }),
        );
        let info = buttons(ws, &self.rid).info;
        if ctx.panel != Some(&info) {
            area = area
                .interaction(iced::mouse::Interaction::Pointer)
                .on_press(Message::TogglePanel(info));
        }
        Some(area.into())
    }

    /// The links of the room's topic, announcement and description as
    /// chips (setting `room_bookmarks`).
    fn bookmarks_bar<'a>(&'a self, ctx: &ViewCtx<'a>) -> Option<Element<'a, Message>> {
        if !ctx.prefs.room_bookmarks {
            return None;
        }
        let links = super::bookmarks::of_room(ctx.workspace, &self.rid);
        let add =
            super::bookmarks::can_add(ctx.workspace, &self.rid).then_some(Message::AddBookmark);
        let site = ctx.workspace.settings().str("Site_Url");
        let home = rustket_core::links::Home::new(ctx.server, site);
        super::bookmarks::bar(&links, &home, Message::OpenBookmark, add)
    }

    /// The header row for a header `width` px wide (incl. padding).
    fn bar<'a>(&'a self, ctx: &ViewCtx<'a>, width: f32) -> Element<'a, Message> {
        let width = width + 2.0 * SPACE_4;
        let ws = ctx.workspace;
        let entry = ws.room(&self.rid);
        let use_real = ws.use_real_names(ctx.prefs.use_real_names);
        let dm = dm_partner(ws, &self.rid);
        let name = match entry {
            Some(e) => room_list::display_name(ws, e, use_real),
            None => t!("room_header.unknown_room").into_owned(),
        };
        let avatar: Element<'a, Message> = match (&dm, entry) {
            (Some(u), _) => common::user_avatar(ctx, u, &name, 32.0),
            (None, Some(e)) if e.room_type() == RoomType::Direct => {
                common::user_avatar(ctx, e.name(), &name, 32.0)
            }
            (None, Some(e)) => common::room_avatar(
                ctx,
                &self.rid,
                e.room.as_ref().and_then(|r| r.avatar_etag.clone()),
                &name,
                32.0,
            ),
            (None, None) => rustket_ui::widget::avatar(
                rustket_ui::widget::AvatarSource::initials(&name, &self.rid),
                32.0,
                rustket_ui::widget::AvatarShape::Rounded,
            )
            .into(),
        };

        // Title row: type glyph, name, team badge.
        let glyph = entry.and_then(|e| {
            if e.is_discussion() {
                Some(Icon::MessagesSquare)
            } else if e.is_team() {
                Some(Icon::Users)
            } else {
                match e.room_type() {
                    RoomType::Private => Some(Icon::Lock),
                    RoomType::Channel => Some(Icon::Hash),
                    _ => None,
                }
            }
        });
        let mut title = row![].spacing(SPACE_1).align_y(Alignment::Center);
        if let Some(g) = glyph {
            title = title.push(icon::sized(g, 15.0).style(style::text_secondary));
        }
        if let Some(key) = crate::e2e::room::header_icon(ws, &self.rid) {
            title = title.push(key);
        }
        title = title.push(
            ellipsis(name.clone())
                .size(TEXT_SUBTITLE)
                .font(font_semibold()),
        );
        if entry.is_some_and(|e| e.is_team()) {
            title = title.push(chip(t!("room_header.team").into_owned(), ChipKind::Primary));
        }
        if entry.is_some_and(|e| e.is_archived()) {
            title = title.push(chip(
                t!("room_header.archived").into_owned(),
                ChipKind::Neutral,
            ));
        }

        let topic = || {
            entry
                .and_then(|e| e.room.as_ref())
                // The announcement has its own bar under the header.
                .and_then(|r| r.topic.as_deref())
                .map(|t| topic_line(t, ctx.prefs.clock_24h))
                .filter(|t| !t.is_empty())
                .map(|one_line| -> Element<'a, Message> {
                    mouse_area(
                        prose_line(one_line)
                            .size(TEXT_CAPTION)
                            .style(|t: &Theme| Some(tokens(t).text_secondary)),
                    )
                    .interaction(iced::mouse::Interaction::Pointer)
                    .on_press(Message::TogglePanel(buttons(ws, &self.rid).info))
                    .into()
                })
        };
        // Subtitle: presence (DM), parent room (discussion) or topic.
        let subtitle: Option<Element<'a, Message>> = if let Some(u) = &dm {
            let p = ws.presence().get_by_username(u);
            let status = p.map(|p| p.status).unwrap_or(UserStatus::Offline);
            let text_ = p
                .and_then(|p| p.status_text.clone())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| common::status_label(status));
            Some(
                row![
                    presence_dot(common::presence_of(status), 8.0),
                    prose_line(text_)
                        .size(TEXT_CAPTION)
                        .style(|t: &Theme| Some(tokens(t).text_secondary)),
                ]
                .spacing(SPACE_1 + 2.0)
                .align_y(Alignment::Center)
                .into(),
            )
        } else if let Some((main, team)) = crate::teams::back_to_team(ws, &self.rid) {
            // A child room keeps its topic next to the link.
            Some(match topic() {
                Some(t) => crate::teams::back_link_with(team, Message::OpenRoom(main), t),
                None => crate::teams::back_link(team, Message::OpenRoom(main)),
            })
        } else if let Some(prid) = entry.and_then(|e| {
            e.room
                .as_ref()
                .and_then(|r| r.prid.clone())
                .or_else(|| e.sub.as_ref().and_then(|s| s.prid.clone()))
        }) {
            // Only a parent room in the workspace can be opened.
            let parent: Element<'a, Message> = match ws.room(&prid) {
                Some(p) => common::link(
                    room_list::display_name(ws, p, use_real),
                    Message::OpenRoom(prid),
                ),
                None => ellipsis(t!("room_header.parent_room").into_owned())
                    .size(TEXT_CAPTION)
                    .style(|t: &Theme| Some(tokens(t).text_secondary))
                    .into(),
            };
            Some(
                row![
                    icon::sized(Icon::CornerDownRight, 12.0).style(style::text_secondary),
                    parent,
                ]
                .spacing(SPACE_1)
                .align_y(Alignment::Center)
                .into(),
            )
        } else {
            topic()
        };
        let mut titles = column![title].spacing(0).width(Length::Fill);
        if let Some(s) = subtitle {
            titles = titles.push(s);
        }

        // Buttons; the ones that do not fit go into the menu.
        // Omnichannel actions come first: the room buttons get the rest, and
        // the omnichannel actions that still do not fit go into the menu too.
        let mut omni = crate::omnichannel::room::header_actions(ctx);
        let room_buttons = buttons(ws, &self.rid);
        // Rocket.Chat: a counter on Threads, and no dot on the menu trigger.
        let rc = ctx.prefs.indicator_scheme == IndicatorScheme::RocketChat;
        let counter = if rc {
            threads_counter(&room_buttons, ws.subscription(&self.rid))
        } else {
            None
        };
        // The counter's room next to the Threads button.
        let width = if rc && room_buttons.threads {
            width - COUNTER_ROOM
        } else {
            width
        };
        let (inline, overflow, call) =
            layout_buttons(&room_buttons, width - omni.len() as f32 * BUTTON_SLOT);
        let room_slots = inline.len() + 1 + usize::from(call);
        let omni_menu = omni.split_off(omni_inline(width, room_slots, omni.len()));
        let mut actions = row![].spacing(SPACE_1).align_y(Alignment::Center);
        for a in omni {
            actions = actions.push(
                icon_button_with(a.icon, a.request, a.label, a.active, 32.0).map(Message::Omni),
            );
        }
        if call && let Some(b) = crate::videoconf::header_button(ws, &self.rid, Message::StartCall)
        {
            actions = actions.push(b);
        }
        for hb in inline {
            let active = ctx.panel == Some(&hb.kind);
            let decor = button_decor(ctx.prefs.indicator_scheme, &hb, counter);
            let button = icon_button_with(
                hb.icon,
                Some(Message::TogglePanel(hb.kind)),
                t!(hb.key).into_owned(),
                active,
                32.0,
            );
            actions = actions.push(match decor {
                ButtonDecor::Counter(c) => with_counter(button, c),
                ButtonDecor::Dot(d) => with_dot(button, d),
            });
        }

        let trigger = with_dot(
            icon_button_with(
                Icon::EllipsisVertical,
                Some(Message::ToggleMenu),
                t!("room_header.more").into_owned(),
                self.menu_open,
                32.0,
            ),
            trigger_dot(ctx.prefs.indicator_scheme, &overflow),
        );
        let kebab: Element<'a, Message> = match self.confirm {
            Some(a) => popover(
                trigger,
                common::confirm_card(
                    a.confirm_text(&name),
                    a.label(),
                    a.danger(),
                    self.busy,
                    Message::Confirm,
                    Message::Cancel,
                ),
                true,
                Placement::BelowEnd,
                Message::Cancel,
            ),
            None => popover_menu(
                trigger,
                &omni_entries(
                    omni_menu,
                    with_call_entry(
                        menu_entries_counted(ws, &self.rid, &overflow, counter),
                        ws,
                        &self.rid,
                        call,
                    ),
                ),
                self.menu_open,
                Message::CloseMenu,
                Placement::BelowEnd,
            ),
        };
        actions = actions.push(kebab);

        row![avatar, titles, actions]
            .spacing(SPACE_3)
            .align_y(Alignment::Center)
            .height(Length::Fill)
            .into()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use rocketchat::models::{Permission, Setting, Subscription};
    use rustket_core::workspace::Change;
    use serde_json::json;

    fn ws(t: &str, extra_room: serde_json::Value) -> Workspace {
        let mut ws = Workspace::new();
        ws.apply_me(
            serde_json::from_value(json!({"_id": "me", "username": "me", "roles": ["user"]}))
                .unwrap(),
        );
        let sub: Subscription = serde_json::from_value(json!({
            "_id": "s", "rid": "r", "name": "bob", "t": t, "u": {"_id": "me"}, "unread": 2, "roles": ["owner"]
        }))
        .unwrap();
        ws.apply_subscription(Change::Inserted, sub);
        let mut room = json!({"_id": "r", "t": t, "name": "bob"});
        if let (Some(o), Some(e)) = (room.as_object_mut(), extra_room.as_object()) {
            o.extend(e.clone());
        }
        ws.apply_room(Change::Inserted, serde_json::from_value(room).unwrap());
        for (id, v) in [("Threads_enabled", true), ("Discussion_enabled", true)] {
            ws.apply_setting(
                Change::Updated,
                Setting {
                    id: id.into(),
                    value: json!(v),
                    ..Default::default()
                },
            );
        }
        for (p, r) in [("leave-c", vec!["user"]), ("edit-room", vec!["owner"])] {
            ws.apply_permission(
                Change::Updated,
                Permission {
                    id: p.into(),
                    roles: r.into_iter().map(String::from).collect(),
                    updated_at: None,
                },
            );
        }
        ws
    }

    #[test]
    fn dm_buttons_open_user_info() {
        let ws = ws(
            "d",
            json!({"uids": ["me", "b"], "usernames": ["me", "bob"]}),
        );
        assert_eq!(dm_partner(&ws, "r").as_deref(), Some("bob"));
        let b = buttons(&ws, "r");
        assert!(!b.members);
        assert_eq!(b.info, panel::Kind::UserInfo("bob".into()));
    }

    #[test]
    fn group_dm_is_not_a_partner() {
        let ws = ws("d", json!({"uids": ["me", "b", "c"]}));
        assert_eq!(dm_partner(&ws, "r"), None);
        assert!(buttons(&ws, "r").members);
    }

    /// The flag block follows Favorites; a choice closes the menu and sets
    /// the room's flag. Omnichannel rooms have none.
    #[test]
    fn menu_has_the_flag_block_after_favorites() {
        use rustket_core::flags::{FlagColor, FlagEdit};
        let w = ws("c", json!({}));
        let entries = menu_entries(&w, "r", &[]);
        let fav = entries
            .iter()
            .position(|e| matches!(e, MenuEntry::Item(i) if matches!(i.on_select, Message::Room(RoomAction::Favorite(_)))))
            .unwrap();
        assert!(matches!(entries[fav + 1], MenuEntry::Separator));
        assert!(matches!(entries[fav + 2], MenuEntry::Header(_)));
        let flags: Vec<_> = entries
            .iter()
            .filter_map(|e| match e {
                MenuEntry::Item(i) => match i.on_select {
                    Message::Flag(c) => Some((c, i.swatch, i.checked)),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        assert_eq!(flags.len(), 6, "no removal without a flag");
        assert_eq!(flags[0], (Some(FlagColor::Red), Some(0), Some(false)));
        let mut h = Header::new("r");
        h.menu_open = true;
        let mut w = w;
        let sid = rustket_core::ServerId("s".into());
        let server = rocketchat::ServerUrl::parse("http://localhost:3000").unwrap();
        let images = crate::images::Images::new(None);
        let prefs = rustket_core::config::UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &server,
            rid: "r",
            workspace: &mut w,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let a = h.update(Message::Flag(Some(FlagColor::Yellow)), &mut ctx);
        assert!(!h.menu_open);
        assert!(matches!(
            a.effects.as_slice(),
            [Effect::SetFlag(FlagEdit::Room { rid, color: Some(FlagColor::Yellow) })] if rid == "r"
        ));
        let live = ws("l", json!({}));
        assert!(
            !menu_entries(&live, "r", &[]).iter().any(
                |e| matches!(e, MenuEntry::Item(i) if matches!(i.on_select, Message::Flag(_)))
            )
        );
    }

    #[test]
    fn channel_menu_respects_permissions() {
        let ws = ws("c", json!({}));
        let labels: Vec<String> = menu_entries(&ws, "r", &[])
            .into_iter()
            .filter_map(|e| match e {
                MenuEntry::Item(i) => Some(i.label),
                _ => None,
            })
            .collect();
        assert!(labels.contains(&t!("room_header.room_settings").into_owned()));
        assert!(labels.contains(&RoomAction::Leave.label()));
        assert!(labels.contains(&RoomAction::MarkRead.label()));
        assert!(labels.contains(&RoomAction::Favorite(true).label()));
        assert!(!labels.contains(&t!("room_header.invite").into_owned()));
        let b = buttons(&ws, "r");
        assert!(b.members && b.threads && b.discussions && !b.team_channels);
    }

    #[test]
    fn dm_menu_has_no_leave_or_settings() {
        let ws = ws("d", json!({"uids": ["me", "b"]}));
        let labels: Vec<String> = menu_entries(&ws, "r", &[])
            .into_iter()
            .filter_map(|e| match e {
                MenuEntry::Item(i) => Some(i.label),
                _ => None,
            })
            .collect();
        assert!(!labels.contains(&RoomAction::Leave.label()));
        assert!(!labels.contains(&t!("room_header.room_settings").into_owned()));
        assert!(labels.contains(&RoomAction::Hide.label()));
    }

    #[test]
    fn livechat_menu_has_no_room_settings() {
        let ws = ws("l", json!({}));
        assert!(permissions::can_edit_room(&ws, "r"));
        let l = labels(&ws);
        assert!(!l.contains(&t!("room_header.room_settings").into_owned()));
        assert_eq!(
            panel::settings::Allowed::compute(&ws, "r"),
            panel::settings::Allowed::default()
        );
    }

    #[test]
    fn broadcast_room_keeps_read_only() {
        let mut ws = ws("c", json!({"broadcast": true, "ro": true}));
        for p in ["set-readonly", "set-react-when-readonly"] {
            ws.apply_permission(
                Change::Updated,
                Permission {
                    id: p.into(),
                    roles: vec!["owner".into()],
                    updated_at: None,
                },
            );
        }
        let a = panel::settings::Allowed::compute(&ws, "r");
        assert!(a.edit && !a.read_only && !a.react_when_read_only);
        let plain = {
            let mut w = ws.clone();
            w.apply_room(
                Change::Updated,
                serde_json::from_value(json!({"_id": "r", "t": "c", "name": "bob", "ro": true}))
                    .unwrap(),
            );
            panel::settings::Allowed::compute(&w, "r")
        };
        assert!(plain.read_only && plain.react_when_read_only);
    }

    fn labels(ws: &Workspace) -> Vec<String> {
        menu_entries(ws, "r", &[])
            .into_iter()
            .filter_map(|e| match e {
                MenuEntry::Item(i) => Some(i.label),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn gating_follows_the_web() {
        // Discussions cannot be nested.
        let disc = ws("p", json!({"prid": "parent"}));
        assert!(!buttons(&disc, "r").discussions);
        // No mentions or invites in DMs, even with invite permissions.
        let mut dm = ws("d", json!({"uids": ["me", "b", "c"]}));
        dm.apply_permission(
            Change::Updated,
            Permission {
                id: "create-invite-links".into(),
                roles: vec!["owner".into(), "user".into()],
                updated_at: None,
            },
        );
        let l = labels(&dm);
        assert!(!l.contains(&t!("room_header.mentions").into_owned()));
        assert!(!l.contains(&t!("room_header.invite").into_owned()));
        assert!(l.contains(&t!("room_header.starred").into_owned()));
        // Pinned and favorite follow their settings.
        let mut c = ws("c", json!({}));
        assert!(labels(&c).contains(&t!("room_header.pinned").into_owned()));
        for id in ["Message_AllowPinning", "Favorite_Rooms"] {
            c.apply_setting(
                Change::Updated,
                Setting {
                    id: id.into(),
                    value: json!(false),
                    ..Default::default()
                },
            );
        }
        let l = labels(&c);
        assert!(!l.contains(&t!("room_header.pinned").into_owned()));
        assert!(!l.contains(&RoomAction::Favorite(true).label()));
    }

    #[test]
    fn menu_entries_open_or_keep_their_panel() {
        let mut w = ws("c", json!({}));
        let sid = rustket_core::ServerId("s".into());
        let url = rocketchat::ServerUrl::parse("http://localhost:3000").unwrap();
        let images = crate::images::Images::new(None);
        let prefs = rustket_core::config::UiPrefs::default();
        let mut ctx = UpdateCtx {
            server_id: &sid,
            server: &url,
            rid: "r",
            workspace: &mut w,
            session: None,
            images: &images,
            prefs: &prefs,
        };
        let mut h = Header::new("r");
        // Already open: the menu entry keeps it (no toggle effect).
        h.set_panel(Some(panel::Kind::Files));
        let a = h.update(Message::MenuPanel(panel::Kind::Files), &mut ctx);
        assert!(a.effects.is_empty());
        // Another panel open: the entry opens its own.
        h.set_panel(Some(panel::Kind::Members));
        let a = h.update(Message::MenuPanel(panel::Kind::Files), &mut ctx);
        assert!(matches!(
            a.effects.as_slice(),
            [Effect::OpenPanel(panel::Kind::Files)]
        ));
        // Header buttons still toggle.
        h.set_panel(Some(panel::Kind::Files));
        let a = h.update(Message::TogglePanel(panel::Kind::Files), &mut ctx);
        assert!(matches!(
            a.effects.as_slice(),
            [Effect::OpenPanel(panel::Kind::Files)]
        ));
        let a = h.update(Message::CreateDiscussion, &mut ctx);
        assert!(matches!(
            a.effects.as_slice(),
            [Effect::StartDiscussion { pmid: None }]
        ));
    }

    #[test]
    fn create_discussion_needs_the_permission() {
        let entry = t!("room_header.create_discussion").into_owned();
        let mut w = ws("c", json!({}));
        assert!(!labels(&w).contains(&entry));
        w.apply_permission(
            Change::Updated,
            Permission {
                id: "start-discussion".into(),
                roles: vec!["user".into()],
                updated_at: None,
            },
        );
        assert!(labels(&w).contains(&entry));
    }

    #[test]
    fn hide_closes_the_room() {
        let a: Action<Message> = RoomAction::Hide.done_action();
        assert!(a.effects.iter().any(|e| matches!(e, Effect::CloseRoom)));
        let a: Action<Message> = RoomAction::Favorite(true).done_action();
        assert!(a.effects.is_empty());
    }

    /// Livechat actions count in the width budget: in a narrow header the
    /// ones that do not fit go into the menu instead of squeezing the name.
    #[test]
    fn omnichannel_actions_keep_the_title_width() {
        let base = 2.0 * SPACE_4 + 32.0 + 2.0 * SPACE_3 + MIN_TITLE_WIDTH;
        // Info + menu trigger, room for two more slots.
        assert_eq!(omni_inline(base + 4.0 * BUTTON_SLOT, 2, 4), 2);
        assert_eq!(omni_inline(base + 10.0 * BUTTON_SLOT, 2, 4), 4);
        assert_eq!(omni_inline(320.0, 2, 4), 0);
        let actions = vec![crate::omnichannel::room::HeaderAction {
            icon: Icon::CircleX,
            label: "Close".into(),
            request: None,
            active: false,
        }];
        let entries = omni_entries(actions, vec![MenuEntry::Separator]);
        assert!(matches!(&entries[0], MenuEntry::Item(i) if i.disabled));
        assert_eq!(entries.len(), 3);
    }

    #[test]
    fn narrow_headers_move_buttons_into_the_menu() {
        let b = Buttons {
            threads: true,
            threads_unread: None,
            discussions: true,
            members: true,
            team_channels: true,
            team_members: true,
            info: panel::Kind::Info,
        };
        let (inline, over, call) = layout_buttons(&b, 1200.0);
        assert_eq!(inline.len(), 6);
        assert!(over.is_empty() && call);
        // Room for the title plus info, two buttons and the menu trigger.
        let w = 2.0 * SPACE_4 + 32.0 + 2.0 * SPACE_3 + MIN_TITLE_WIDTH + 4.0 * BUTTON_SLOT;
        let (inline, over, call) = layout_buttons(&b, w);
        assert!(!call);
        let kinds: Vec<_> = inline.iter().map(|b| b.kind.clone()).collect();
        assert_eq!(
            kinds,
            vec![
                panel::Kind::Info,
                panel::Kind::TeamMembers,
                panel::Kind::Search
            ]
        );
        let kinds: Vec<_> = over.iter().map(|b| b.kind.clone()).collect();
        assert_eq!(
            kinds,
            vec![
                panel::Kind::Threads,
                panel::Kind::TeamChannels,
                panel::Kind::Discussions
            ]
        );
        // Info stays even when nothing fits.
        let (inline, _, _) = layout_buttons(&b, 100.0);
        assert_eq!(inline.len(), 1);
        assert_eq!(inline[0].kind, panel::Kind::Info);
    }

    /// Unread threads light the Threads button (inline or in the menu,
    /// whose trigger then shows the dot), in every sidebar Threads mode.
    #[test]
    fn threads_button_shows_unread_threads() {
        let mut w = ws("c", json!({}));
        assert_eq!(buttons(&w, "r").threads_unread, None);
        let mut sub = w.subscription("r").unwrap().clone();
        sub.tunread = Some(vec!["t1".into(), "t2".into()]);
        w.apply_subscription(Change::Updated, sub.clone());
        let b = buttons(&w, "r");
        assert_eq!(b.threads_unread, Some(BadgeKind::Thread));
        sub.tunread_group = Some(vec!["t2".into()]);
        w.apply_subscription(Change::Updated, sub.clone());
        assert_eq!(
            buttons(&w, "r").threads_unread,
            Some(BadgeKind::GroupMention)
        );
        sub.tunread_user = Some(vec!["t1".into()]);
        w.apply_subscription(Change::Updated, sub.clone());
        let b = buttons(&w, "r");
        assert_eq!(b.threads_unread, Some(BadgeKind::Mention));
        let (inline, _, _) = layout_buttons(&b, 1200.0);
        let threads = inline
            .iter()
            .find(|h| h.kind == panel::Kind::Threads)
            .unwrap();
        assert_eq!(threads.dot, Some(BadgeKind::Mention));
        assert!(
            inline
                .iter()
                .filter(|h| h.kind != panel::Kind::Threads)
                .all(|h| h.dot.is_none())
        );
        let w_narrow = 2.0 * SPACE_4 + 32.0 + 2.0 * SPACE_3 + MIN_TITLE_WIDTH + 2.0 * BUTTON_SLOT;
        let (_, over, _) = layout_buttons(&b, w_narrow);
        assert!(over.iter().any(|h| h.kind == panel::Kind::Threads));
        assert_eq!(
            strongest_dot(over.iter().filter_map(|h| h.dot)),
            Some(BadgeKind::Mention)
        );
        let entries = menu_entries(&w, "r", &over);
        assert!(entries.iter().any(|e| matches!(e, MenuEntry::Item(i)
            if matches!(i.on_select, Message::MenuPanel(panel::Kind::Threads))
                && i.dot == Some(BadgeKind::Mention))));
        // R3: no red or orange.
        sub.hide_mention_status = Some(true);
        w.apply_subscription(Change::Updated, sub.clone());
        assert_eq!(buttons(&w, "r").threads_unread, Some(BadgeKind::Thread));
        // Threads off on the server: no button, no dot.
        w.apply_setting(
            Change::Updated,
            Setting {
                id: "Threads_enabled".into(),
                value: json!(false),
                ..Default::default()
            },
        );
        let b = buttons(&w, "r");
        assert!(!b.threads && b.threads_unread.is_none());
    }

    /// H1 under Rocket.Chat: the Threads counter counts unread threads
    /// (Mention > GroupMention > Thread, R1–R4 ignored, 99+); moved into
    /// the menu, its entry carries the pill and the trigger has no dot.
    #[test]
    fn rocketchat_threads_counter() {
        use rustket_ui::theme::{IndicatorLook, with_indicator_look};
        let mut w = ws("c", json!({}));
        let counter = |w: &Workspace| threads_counter(&buttons(w, "r"), w.subscription("r"));
        assert_eq!(counter(&w), None);
        let mut sub = w.subscription("r").unwrap().clone();
        sub.tunread = Some(vec!["t1".into(), "t2".into()]);
        w.apply_subscription(Change::Updated, sub.clone());
        assert_eq!(counter(&w), Some((2, BadgeKind::Thread)));
        sub.tunread_group = Some(vec!["t2".into()]);
        w.apply_subscription(Change::Updated, sub.clone());
        assert_eq!(counter(&w), Some((2, BadgeKind::GroupMention)));
        sub.tunread_user = Some(vec!["t1".into()]);
        // R1–R4 change nothing.
        sub.disable_notifications = Some(true);
        sub.hide_unread_status = Some(true);
        sub.hide_mention_status = Some(true);
        sub.mute_group_mentions = Some(true);
        w.apply_subscription(Change::Updated, sub.clone());
        assert_eq!(counter(&w), Some((2, BadgeKind::Mention)));
        sub.tunread = Some((0..100).map(|i| format!("t{i}")).collect());
        w.apply_subscription(Change::Updated, sub.clone());
        let c = counter(&w);
        assert_eq!(c, Some((100, BadgeKind::Mention)));
        assert_eq!(
            rustket_ui::widget::badge_label_in(100, BadgeCap::At99),
            "99+"
        );

        let b = buttons(&w, "r");
        let w_narrow = 2.0 * SPACE_4 + 32.0 + 2.0 * SPACE_3 + MIN_TITLE_WIDTH + 2.0 * BUTTON_SLOT;
        let (_, over, _) = layout_buttons(&b, w_narrow);
        assert!(over.iter().any(|h| h.kind == panel::Kind::Threads));
        let entries = menu_entries_counted(&w, "r", &over, c);
        assert!(entries.iter().any(|e| matches!(e, MenuEntry::Item(i)
            if matches!(i.on_select, Message::MenuPanel(panel::Kind::Threads))
                && i.badge == Some((100, BadgeKind::Mention))
                && i.dot.is_none())));
        assert_eq!(trigger_dot(IndicatorScheme::RocketChat, &over), None);
        // Rustket keeps its dot rule (here R2 hides it).
        assert_eq!(
            trigger_dot(IndicatorScheme::Rustket, &over),
            b.threads_unread
        );
        let lit = [HeaderButton {
            icon: Icon::MessageCircle,
            key: "room_header.threads",
            kind: panel::Kind::Threads,
            dot: Some(BadgeKind::Thread),
        }];
        assert_eq!(
            trigger_dot(IndicatorScheme::Rustket, &lit),
            Some(BadgeKind::Thread)
        );
        assert_eq!(trigger_dot(IndicatorScheme::RocketChat, &lit), None);
        // Inline: the Threads button takes the pill under RC only.
        let pill = Some((3, BadgeKind::Mention));
        assert_eq!(
            button_decor(IndicatorScheme::RocketChat, &lit[0], pill),
            ButtonDecor::Counter(pill)
        );
        assert_eq!(
            button_decor(IndicatorScheme::Rustket, &lit[0], pill),
            ButtonDecor::Dot(Some(BadgeKind::Thread))
        );
        let info = HeaderButton {
            icon: Icon::Info,
            key: "room_header.room_info",
            kind: panel::Kind::Info,
            dot: None,
        };
        assert_eq!(
            button_decor(IndicatorScheme::RocketChat, &info, pill),
            ButtonDecor::Dot(None)
        );
        assert!(
            menu_entries(&w, "r", &over)
                .iter()
                .all(|e| !matches!(e, MenuEntry::Item(i) if i.badge.is_some()))
        );

        // The header builds with the pill, inline and in the menu.
        let sid = rustket_core::ServerId("s".into());
        let server = rocketchat::ServerUrl::parse("http://localhost:3000").unwrap();
        let images = crate::images::Images::new(None);
        let prefs = rustket_core::config::UiPrefs {
            indicator_scheme: IndicatorScheme::RocketChat,
            ..Default::default()
        };
        let ctx = ViewCtx {
            server_id: &sid,
            server: &server,
            rid: "r",
            workspace: &w,
            images: &images,
            prefs: &prefs,
            connected: true,
            panel: None,
            uncovered: 0,
            now: std::time::Instant::now(),
        };
        let mut h = Header::new("r");
        h.menu_open = true;
        with_indicator_look(IndicatorLook::RocketChat, || {
            let _ = h.bar(&ctx, 1200.0);
            let _ = h.bar(&ctx, w_narrow);
            let _ = with_counter(iced::widget::space().into(), c);
        });

        // No Threads button, no counter.
        w.apply_setting(
            Change::Updated,
            Setting {
                id: "Threads_enabled".into(),
                value: json!(false),
                ..Default::default()
            },
        );
        assert_eq!(counter(&w), None);
    }

    /// The header reads at most 1,024 characters of a topic; an ordinary
    /// topic gives the line it gave before.
    #[test]
    fn topic_line_reads_a_prefix() {
        let topic = "Release **notes** at <https://x.org|x> on Friday";
        assert_eq!(
            topic_line(topic, true),
            crate::format::md_one_line(topic, true)
        );
        let huge = "word ".repeat(800_000);
        let line = topic_line(&huge, true);
        assert!(line.chars().count() <= TOPIC_CHARS, "{}", line.len());
        assert!(line.starts_with("word word"));
    }

    /// The announcement bar reads as much of an announcement.
    #[test]
    fn announcement_line_reads_a_prefix() {
        let mut ws = Workspace::new();
        let mut line = |announcement: &str| {
            ws.apply_room(
                rustket_core::workspace::Change::Updated,
                rocketchat::models::Room {
                    id: "r".into(),
                    announcement: Some(announcement.into()),
                    ..Default::default()
                },
            );
            announcement_line(&ws, "r", true)
        };
        assert_eq!(line("Freeze **today**").as_deref(), Some("Freeze today"));
        assert_eq!(line(" "), None);
        let long = line(&"word ".repeat(10_000)).unwrap();
        assert!(long.starts_with("word word") && long.chars().count() <= TOPIC_CHARS);
        // A spoiler that ends behind the cut stays masked.
        let hidden = line(&format!("Answer: ||{}||", "secret ".repeat(300)));
        assert_eq!(hidden.as_deref(), Some("Answer: •••"));
    }
}
