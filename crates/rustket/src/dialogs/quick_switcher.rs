//! Quick switcher (Ctrl+K): local rooms (fuzzy on name/fname, unread first)
//! plus `spotlight` (users and rooms the user has not joined), with debounced
//! queries and stale responses dropped. Up/Down select, Enter opens. In
//! forward mode ([`QuickSwitcher::for_forward`]) it picks the room messages
//! are forwarded to instead.
//! Owner: account agent. Strings: `locales/quick_switcher.yml`
//! (`quick_switcher.*`).

use std::cell::RefCell;
use std::time::Duration;

use iced::widget::{button, column, container, row, text, text_input};
use iced::{Alignment, Element, Length, Subscription, Task};
use rocketchat::models::{RoomType, SpotlightResult};
use rust_i18n::t;
use rustket_core::Workspace;
use rustket_core::indicators::{IndicatorScheme, RcBadge};
use rustket_core::room_list::{self, Avatar, RoomKind, RoomListOptions};
use rustket_core::workspace::RoomEntry;
use rustket_ui::icon::{self, Icon};
use rustket_ui::style;
use rustket_ui::theme::{SPACE_1, SPACE_2, SPACE_3, TEXT_BODY, TEXT_CAPTION, TEXT_SMALL};
use rustket_ui::widget::{
    AvatarShape, BadgeCap, BadgeKind, BadgePlace, TooltipPosition, avatar, badge, badge_in, dialog,
    dot, kbd, row_colors, row_fonts, spinner, tooltip,
};

use crate::component::{Action, Ctx, Effect, ViewCtx};
use crate::error::Res;
use crate::screens::directory::open::{self, Opened, Target};

pub const INPUT_ID: &str = "quick-switcher";
const DEBOUNCE: Duration = Duration::from_millis(250);
const MAX_LOCAL: usize = 8;
const MAX_TOTAL: usize = 12;

#[derive(Debug, Clone)]
pub enum Message {
    Query(String),
    Fire(u64),
    Spotlight(u64, String, Res<SpotlightResult>),
    Up,
    Down,
    Select(usize),
    Open(usize),
    Submit,
    Opened(Box<Res<Opened>>),
    Close,
}

/// One result row.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    /// A room in the sidebar.
    Local {
        rid: String,
        name: String,
        kind: RoomKind,
        avatar: Avatar,
        unread: u64,
        /// The badge kind the sidebar row shows.
        badge_kind: Option<BadgeKind>,
        /// The Rocket.Chat badge (filled under that scheme only).
        rc: RcBadge,
        /// Not in the sidebar (`open: false`); opening it shows it again.
        hidden: bool,
        archived: bool,
    },
    /// A user without a DM yet (from `spotlight`).
    User { username: String, name: String },
    /// A room the user has not joined (from `spotlight`).
    Room {
        rid: String,
        name: String,
        private: bool,
    },
}

impl Item {
    fn target(&self) -> Target {
        match self {
            Item::Local { rid, .. } | Item::Room { rid, .. } => Target::Room(rid.clone()),
            Item::User { username, .. } => Target::User(username.clone()),
        }
    }
}

/// (generation, room count).
type CacheKey = (u64, usize);

#[derive(Debug, Default)]
pub struct QuickSwitcher {
    pub query: String,
    pub selected: usize,
    /// Bumped by every query change.
    pub seq: u64,
    /// The latest spotlight result and the query it was for.
    pub remote: Option<(String, SpotlightResult)>,
    pub searching: bool,
    pub busy: bool,
    pub error: Option<String>,
    /// Bumped whenever the results may change (query, spotlight answer).
    generation: u64,
    /// The rows for (`generation`, room count), so `view` and the arrow keys
    /// don't rescore every room.
    cache: RefCell<Option<(CacheKey, Vec<Item>)>>,
    /// Forward mode: the messages to forward to the picked room.
    forward: Option<Vec<crate::room::ForwardRef>>,
}

/// Fuzzy score of `candidate` for `query` (lowercase); 0 = no match.
pub fn score(query: &str, candidate: &str) -> u32 {
    if query.is_empty() {
        return 1;
    }
    let c = candidate.to_lowercase();
    if c == query {
        return 1000;
    }
    if c.starts_with(query) {
        return 800 - c.len().min(200) as u32;
    }
    if let Some(i) = c.find(query) {
        let boundary = c[..i]
            .chars()
            .next_back()
            .is_some_and(|p| matches!(p, '-' | '_' | '.' | ' ' | '/'));
        return if boundary { 600 } else { 400 } - i.min(100) as u32;
    }
    // Subsequence: every query char in order; tighter spans score higher.
    let mut chars = c.char_indices();
    let mut first = None;
    let mut last = 0;
    for q in query.chars() {
        match chars.by_ref().find(|(_, ch)| *ch == q) {
            Some((i, _)) => {
                first.get_or_insert(i);
                last = i;
            }
            None => return 0,
        }
    }
    let span = last - first.unwrap_or(0) + 1;
    (200usize.saturating_sub(span * 4)).max(10) as u32
}

/// What a `@` / `#` prefix limits the search to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    All,
    People,
    Rooms,
}

/// The rows for `query`: matching subscribed rooms, hidden and archived ones
/// included (unread first, then score, then activity), then spotlight users
/// without a listed DM and rooms not joined. `@` limits the search to people
/// and direct messages, `#` to rooms.
pub fn results(
    ws: &Workspace,
    opts: &RoomListOptions,
    query: &str,
    remote: Option<&SpotlightResult>,
) -> Vec<Item> {
    results_for(ws, opts, query, remote, false)
}

/// Whether messages can be forwarded to joined room `e`: the user may post
/// there, it is not end-to-end encrypted (the server must read the quote
/// links) and not an omnichannel room.
fn forward_target(ws: &Workspace, e: &RoomEntry) -> bool {
    use crate::e2e::outgoing::{Mode, mode};
    rustket_core::permissions::post_block(ws, e.rid()).is_none()
        && !matches!(e.room_type(), RoomType::Livechat | RoomType::Voip)
        && !matches!(mode(ws, e.rid()), Mode::Encrypt(_) | Mode::Blocked)
}

/// [`results`]; `forward`: only rooms messages can be forwarded to and
/// people (no rooms the user has not joined).
pub fn results_for(
    ws: &Workspace,
    opts: &RoomListOptions,
    query: &str,
    remote: Option<&SpotlightResult>,
    forward: bool,
) -> Vec<Item> {
    let query = query.trim();
    let scope = if query.starts_with('@') {
        Scope::People
    } else if query.starts_with('#') {
        Scope::Rooms
    } else {
        Scope::All
    };
    let q = query.trim_start_matches(['@', '#']).to_lowercase();
    let mut local: Vec<(bool, u32, Option<rocketchat::RcDate>, &RoomEntry)> = ws
        .rooms()
        .values()
        .filter(|e| e.sub.is_some() && !e.is_service_room())
        .filter(|e| !forward || forward_target(ws, e))
        .filter(|e| {
            let direct = e.room_type() == RoomType::Direct;
            match scope {
                Scope::All => true,
                Scope::People => direct,
                Scope::Rooms => !direct,
            }
        })
        .filter_map(|e| {
            let shown = room_list::display_name(ws, e, opts.use_real_names);
            let s = [Some(shown.as_str()), Some(e.name()), e.fname()]
                .into_iter()
                .flatten()
                .map(|c| score(&q, c))
                .max()
                .unwrap_or(0);
            (s > 0).then(|| (room_list::room_is_unread(e), s, e.last_activity(), e))
        })
        .collect();
    local.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(b.1.cmp(&a.1))
            .then(b.2.cmp(&a.2))
            .then(a.3.rid().cmp(b.3.rid()))
    });
    let mut out: Vec<Item> = local
        .into_iter()
        .take(MAX_LOCAL)
        .map(|(_, _, _, e)| {
            let i = room_list::item(ws, e, opts);
            Item::Local {
                badge_kind: crate::workspace::sidebar::badge_kind(&i.badge),
                rc: i.rc,
                unread: i.badge.count,
                hidden: !e.sub.as_ref().is_some_and(|s| s.open),
                archived: i.archived,
                rid: i.rid,
                name: i.display_name,
                kind: i.kind,
                avatar: i.avatar,
            }
        })
        .collect();
    if let Some(r) = remote {
        let me = ws.username().unwrap_or_default();
        let listed = |rid: &str| {
            out.iter()
                .any(|i| matches!(i, Item::Local { rid: r, .. } if r == rid))
        };
        let mut extra = Vec::new();
        if scope != Scope::Rooms {
            for u in &r.users {
                let Some(username) = u.username.as_deref() else {
                    continue;
                };
                // Skip people whose DM is in the sidebar or in the results,
                // and in forward mode those whose (hidden) DM is no target.
                let has_dm = open::local_dm(ws, username).is_some_and(|rid| {
                    listed(&rid)
                        || ws.subscription(&rid).is_some_and(|s| s.open)
                        || (forward && !ws.room(&rid).is_some_and(|e| forward_target(ws, e)))
                });
                if username == me || has_dm {
                    continue;
                }
                extra.push(Item::User {
                    username: username.to_owned(),
                    name: u.name.clone().unwrap_or_else(|| username.to_owned()),
                });
            }
        }
        if scope != Scope::People && !forward {
            for room in &r.rooms {
                if room.t == RoomType::Direct
                    || (ws.subscription(&room.id).is_some() && listed(&room.id))
                    || ws.is_service_room(&room.id)
                {
                    continue;
                }
                extra.push(Item::Room {
                    rid: room.id.clone(),
                    name: room
                        .fname
                        .clone()
                        .or_else(|| room.name.clone())
                        .unwrap_or_else(|| room.id.clone()),
                    private: room.t == RoomType::Private,
                });
            }
        }
        out.extend(extra);
    }
    out.truncate(MAX_TOTAL);
    out
}

fn options(ctx_ws: &Workspace, prefs: &rustket_core::config::UiPrefs) -> RoomListOptions {
    let mut o = RoomListOptions::from_prefs(prefs, ctx_ws);
    o.unread_on_top = false;
    o
}

impl QuickSwitcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// The switcher in forward mode for `refs`.
    pub fn for_forward(refs: Vec<crate::room::ForwardRef>) -> Self {
        Self {
            forward: Some(refs),
            ..Self::default()
        }
    }

    /// In forward mode, opening a room becomes forwarding to it. The opened
    /// room is checked again: a DM that was hidden or just created may be
    /// encrypted or read-only; then the switcher stays open with an error.
    fn retarget(&mut self, ws: &Workspace, mut a: Action<Message>) -> Action<Message> {
        let Some(refs) = &self.forward else {
            return a;
        };
        let refused = a.effects.iter().any(|e| {
            matches!(e, Effect::OpenRoom(rid)
                if !ws.room(rid).is_some_and(|e| forward_target(ws, e)))
        });
        if refused {
            self.error = Some(t!("quick_switcher.forward_refused").into_owned());
            return Action::none();
        }
        for e in &mut a.effects {
            if let Effect::OpenRoom(rid) = e {
                *e = Effect::ForwardTo {
                    rid: std::mem::take(rid),
                    refs: refs.clone(),
                };
            }
        }
        a
    }

    /// Focuses the search field (run when the dialog opens).
    pub fn focus() -> Task<Message> {
        iced::widget::operation::focus(INPUT_ID)
    }

    fn items(&self, ws: &Workspace, prefs: &rustket_core::config::UiPrefs) -> Vec<Item> {
        let key = (self.generation, ws.rooms().len());
        if let Some((k, items)) = self.cache.borrow().as_ref()
            && *k == key
        {
            return items.clone();
        }
        let remote = self
            .remote
            .as_ref()
            .filter(|(q, _)| *q == self.query.trim())
            .map(|(_, r)| r);
        let items = results_for(
            ws,
            &options(ws, prefs),
            &self.query,
            remote,
            self.forward.is_some(),
        );
        *self.cache.borrow_mut() = Some((key, items.clone()));
        items
    }

    pub fn update(&mut self, msg: Message, ctx: &mut Ctx<'_>) -> Action<Message> {
        match msg {
            Message::Query(q) => {
                self.query = q;
                self.generation += 1;
                self.selected = 0;
                self.seq += 1;
                self.error = None;
                if self.query.trim().is_empty() {
                    self.searching = false;
                    return Action::none();
                }
                self.searching = true;
                let seq = self.seq;
                Action::task(Task::perform(tokio::time::sleep(DEBOUNCE), move |_| {
                    Message::Fire(seq)
                }))
            }
            Message::Fire(seq) => {
                if seq != self.seq {
                    return Action::none();
                }
                let q = self.query.trim().to_owned();
                let q2 = q.clone();
                Action::task(ctx.rest_task(
                    move |rest| async move { rest.spotlight(&q).await },
                    move |r| Message::Spotlight(seq, q2, r),
                ))
            }
            Message::Spotlight(seq, q, r) => {
                if seq != self.seq {
                    return Action::none();
                }
                self.searching = false;
                self.generation += 1;
                match r {
                    Ok(res) => self.remote = Some((q, res)),
                    Err(e) => self.error = Some(e.user_text()),
                }
                Action::none()
            }
            Message::Up => {
                self.selected = self.selected.saturating_sub(1);
                Action::none()
            }
            Message::Down => {
                let n = self.items(ctx.workspace, &ctx.config.ui).len();
                if self.selected + 1 < n {
                    self.selected += 1;
                }
                Action::none()
            }
            Message::Select(i) => {
                self.selected = i;
                Action::none()
            }
            Message::Submit => self.open(self.selected, ctx),
            Message::Open(i) => self.open(i, ctx),
            Message::Opened(r) => {
                let r = *r;
                self.busy = false;
                match open::finish(ctx.workspace, r) {
                    Ok(a) => {
                        let a = self.retarget(ctx.workspace, a);
                        if a.effects.is_empty() {
                            a
                        } else {
                            a.with(Effect::Close)
                        }
                    }
                    Err(e) => {
                        self.error = Some(e);
                        Action::none()
                    }
                }
            }
            Message::Close => Action::effect(Effect::Close),
        }
    }

    fn open(&mut self, i: usize, ctx: &mut Ctx<'_>) -> Action<Message> {
        if self.busy {
            return Action::none();
        }
        let Some(item) = self.items(ctx.workspace, &ctx.config.ui).into_iter().nth(i) else {
            return Action::none();
        };
        self.selected = i;
        self.error = None;
        let a = open::open(ctx, item.target(), |r| Message::Opened(Box::new(r)));
        if a.effects.is_empty() {
            self.busy = true;
            a
        } else {
            let a = self.retarget(ctx.workspace, a);
            if a.effects.is_empty() {
                a
            } else {
                a.with(Effect::Close)
            }
        }
    }

    pub fn subscription(&self) -> Subscription<Message> {
        iced::event::listen_with(|event, _status, _window| match event {
            iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key: iced::keyboard::Key::Named(named),
                ..
            }) => match named {
                iced::keyboard::key::Named::ArrowUp => Some(Message::Up),
                iced::keyboard::key::Named::ArrowDown => Some(Message::Down),
                _ => None,
            },
            _ => None,
        })
    }

    pub fn view<'a>(&'a self, ctx: &ViewCtx<'a>) -> Element<'a, Message> {
        let items = self.items(ctx.workspace, &ctx.config.ui);
        let mut list = column![].spacing(2);
        let mut last_group = None;
        for (i, item) in items.iter().enumerate() {
            let group = match item {
                Item::Local { .. } => 0,
                _ => 1,
            };
            if last_group != Some(group) && group == 1 {
                list = list.push(
                    container(
                        text(t!("quick_switcher.more_results"))
                            .size(TEXT_CAPTION)
                            .style(style::text_hint),
                    )
                    .padding([SPACE_1, SPACE_2]),
                );
            }
            last_group = Some(group);
            list = list.push(self.row(i, item, ctx));
        }
        if items.is_empty() && !self.searching {
            list = list.push(
                container(
                    text(t!("quick_switcher.no_results"))
                        .size(TEXT_SMALL)
                        .style(style::text_secondary),
                )
                .padding(SPACE_3),
            );
        }
        let mut input_row = row![
            icon::sized(Icon::Search, 16.0).style(style::text_secondary),
            text_input(
                &if self.forward.is_some() {
                    t!("quick_switcher.forward_placeholder")
                } else {
                    t!("quick_switcher.placeholder")
                },
                &self.query
            )
            .id(INPUT_ID)
            .on_input(Message::Query)
            .on_submit(Message::Submit)
            .style(style::text_input)
            .size(TEXT_BODY)
            .padding([8, 10])
            .width(Length::Fill)
        ]
        .spacing(SPACE_2)
        .align_y(Alignment::Center);
        if self.searching || self.busy {
            input_row = input_row.push(spinner(16.0));
        }
        let mut body = column![input_row].spacing(SPACE_2);
        if let Some(e) = &self.error {
            body = body.push(text(e.as_str()).size(TEXT_SMALL).style(style::text_danger));
        }
        body = body.push(list);
        body = body.push(
            row![
                kbd("↑↓"),
                text(t!("quick_switcher.hint_navigate"))
                    .size(TEXT_CAPTION)
                    .style(style::text_hint),
                kbd("Enter"),
                text(t!("quick_switcher.hint_open"))
                    .size(TEXT_CAPTION)
                    .style(style::text_hint),
                kbd("Esc"),
                text(t!("quick_switcher.hint_close"))
                    .size(TEXT_CAPTION)
                    .style(style::text_hint),
            ]
            .spacing(SPACE_1)
            .align_y(Alignment::Center),
        );
        let title = match &self.forward {
            Some(refs) => {
                let n = refs.len() as u64;
                t!(
                    format!(
                        "quick_switcher.forward_title_{}",
                        crate::room::render::plural(n)
                    ),
                    count = n
                )
            }
            None => t!("quick_switcher.title"),
        };
        dialog(title, body, Vec::new(), Some(Message::Close))
    }

    fn row<'a>(&'a self, i: usize, item: &Item, ctx: &ViewCtx<'a>) -> Element<'a, Message> {
        let (av, name, login, kind_icon, hint) = match item {
            Item::Local {
                name,
                kind,
                avatar,
                hidden,
                archived,
                ..
            } => (
                avatar.clone(),
                name.clone(),
                None,
                kind_icon(*kind),
                if *archived {
                    Some(t!("quick_switcher.archived").into_owned())
                } else if *hidden {
                    Some(t!("quick_switcher.hidden").into_owned())
                } else {
                    None
                },
            ),
            Item::User { username, name } => (
                Avatar::User {
                    username: username.clone(),
                },
                name.clone(),
                (name != username).then(|| format!("(@{username})")),
                Icon::AtSign,
                Some(t!("quick_switcher.start_dm").into_owned()),
            ),
            Item::Room { rid, name, private } => (
                Avatar::Room {
                    rid: rid.clone(),
                    etag: None,
                },
                name.clone(),
                None,
                if *private { Icon::Lock } else { Icon::Hash },
                Some(t!("quick_switcher.not_joined").into_owned()),
            ),
        };
        let src = ctx.images.avatar(ctx.server_id, ctx.server, &av, &name);
        let rc = local_rc(item, ctx.config.ui.indicator_scheme);
        let name = rustket_ui::widget::ellipsis(name).size(TEXT_BODY);
        let (kind_icon, name) = match rc {
            // Rocket.Chat's navbar search: the sidebar row's highlighted name.
            Some(b) => {
                let look = rustket_ui::theme::IndicatorLook::RocketChat;
                let colors = move |theme: &iced::Theme| {
                    row_colors(rustket_ui::theme::tokens(theme), look, b.highlighted, false)
                };
                (
                    icon::sized(kind_icon, 14.0).style(move |theme: &iced::Theme| {
                        iced::widget::text::Style {
                            color: Some(colors(theme).icon),
                        }
                    }),
                    name.font(row_fonts(look, b.highlighted).0)
                        .style(move |theme: &iced::Theme| Some(colors(theme).title)),
                )
            }
            None => (
                icon::sized(kind_icon, 14.0).style(style::text_secondary),
                name,
            ),
        };
        let name: Element<'a, Message> = match login {
            // The login identifies: the display name gives way first.
            Some(login) => container(
                rustket_ui::widget::give_way(
                    name.width(Length::Shrink),
                    rustket_ui::widget::ellipsis(login)
                        .size(TEXT_BODY)
                        .width(Length::Shrink),
                )
                .spacing(SPACE_1),
            )
            .width(Length::Fill)
            .into(),
            None => name.into(),
        };
        let mut line = row![avatar(src, 24.0, AvatarShape::Rounded), kind_icon, name,]
            .spacing(SPACE_2)
            .align_y(Alignment::Center);
        if let Some(h) = hint {
            line = line.push(text(h).size(TEXT_CAPTION).style(style::text_hint));
        }
        if let Some(b) = rc {
            // The full counter in the content palette, never a dot.
            if let Some(kind) = b.kind() {
                line = line.push(tooltip(
                    badge_in(
                        b.count,
                        crate::workspace::sidebar::widget_kind(kind),
                        BadgePlace::Content,
                        BadgeCap::None,
                    ),
                    crate::workspace::sidebar::rc_unread_title(&b.title),
                    TooltipPosition::Bottom,
                ));
            }
        } else if let Item::Local {
            unread,
            badge_kind: Some(kind),
            ..
        } = item
        {
            // The sidebar row's counter, or its dot (alert only).
            line = line.push(if *unread > 0 {
                badge(crate::format::count_u32(*unread), *kind)
            } else {
                container(dot(*kind, 8.0)).padding([0.0, SPACE_1]).into()
            });
        }
        button(line)
            .width(Length::Fill)
            .padding([6, 8])
            .style(style::button_list_item(i == self.selected))
            .on_press(Message::Open(i))
            .into()
    }
}

fn kind_icon(k: RoomKind) -> Icon {
    match k {
        RoomKind::Channel => Icon::Hash,
        RoomKind::Private => Icon::Lock,
        RoomKind::Direct => Icon::AtSign,
        RoomKind::GroupDirect => Icon::Users,
        RoomKind::Discussion => Icon::MessagesSquare,
        RoomKind::Team { .. } => Icon::Users,
        RoomKind::Omnichannel => Icon::Headset,
    }
}

/// The Rocket.Chat badge a sidebar room's row draws under `scheme`; `None`
/// under Rustket (the sidebar's own counter or dot).
fn local_rc(item: &Item, scheme: IndicatorScheme) -> Option<RcBadge> {
    match item {
        Item::Local { rc, .. } if scheme == IndicatorScheme::RocketChat => Some(*rc),
        _ => None,
    }
}

#[cfg(test)]
pub(crate) use tests::overflow_shot;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rocketchat::models::{Room, RoomSummary, Subscription, User, UserRef, UserSummary};
    use rustket_core::Change;

    fn add(ws: &mut Workspace, rid: &str, name: &str, t: RoomType, unread: u64) {
        ws.apply_room(
            Change::Updated,
            Room {
                id: rid.into(),
                t,
                name: Some(name.into()),
                ..Default::default()
            },
        );
        ws.apply_subscription(
            Change::Updated,
            Subscription {
                id: format!("s-{rid}"),
                rid: rid.into(),
                name: name.into(),
                t,
                open: true,
                unread,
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

    fn ws() -> Workspace {
        let mut ws = Workspace::new();
        ws.apply_me(User {
            id: "me".into(),
            username: Some("me".into()),
            ..Default::default()
        });
        add(&mut ws, "r1", "dev-public", RoomType::Channel, 0);
        add(&mut ws, "r2", "random", RoomType::Channel, 0);
        add(&mut ws, "r3", "devops", RoomType::Private, 3);
        add(&mut ws, "d1", "bob", RoomType::Direct, 0);
        ws
    }

    fn rids(items: &[Item]) -> Vec<String> {
        items
            .iter()
            .map(|i| match i {
                Item::Local { rid, .. } | Item::Room { rid, .. } => rid.clone(),
                Item::User { username, .. } => format!("@{username}"),
            })
            .collect()
    }

    #[test]
    fn fuzzy_scores() {
        assert!(score("dev", "dev") > score("dev", "devops"));
        assert!(score("dev", "devops") > score("dev", "my-dev"));
        assert!(score("dev", "my-dev") > score("dev", "mydev"));
        assert!(score("dev", "mydev") > score("dev", "d-e-v"));
        assert!(score("dpb", "dev-public") > 0);
        assert_eq!(score("xyz", "dev-public"), 0);
        assert_eq!(score("", "anything"), 1);
    }

    #[test]
    fn unread_rooms_come_first() {
        let ws = ws();
        let opts = RoomListOptions::default();
        let r = results(&ws, &opts, "dev", None);
        assert_eq!(rids(&r), vec!["r3", "r1"]);
        let r = results(&ws, &opts, "#rand", None);
        assert_eq!(rids(&r), vec!["r2"]);
        let all = results(&ws, &opts, "", None);
        assert_eq!(all.len(), 4);
        assert_eq!(rids(&all)[0], "r3");
    }

    #[test]
    fn spotlight_adds_people_and_rooms_not_in_the_sidebar() {
        let ws = ws();
        let remote = SpotlightResult {
            users: vec![
                UserSummary {
                    id: "u-bob".into(),
                    username: Some("bob".into()),
                    ..Default::default()
                },
                UserSummary {
                    id: "u-me".into(),
                    username: Some("me".into()),
                    ..Default::default()
                },
                UserSummary {
                    id: "u-dev".into(),
                    username: Some("devon".into()),
                    name: Some("Devon".into()),
                    ..Default::default()
                },
            ],
            rooms: vec![
                RoomSummary {
                    id: "r1".into(),
                    t: RoomType::Channel,
                    name: Some("dev-public".into()),
                    ..Default::default()
                },
                RoomSummary {
                    id: "r9".into(),
                    t: RoomType::Channel,
                    name: Some("dev-other".into()),
                    ..Default::default()
                },
            ],
        };
        let r = results(&ws, &RoomListOptions::default(), "dev", Some(&remote));
        assert_eq!(rids(&r), vec!["r3", "r1", "@devon", "r9"]);
        assert_eq!(r[3].target(), Target::Room("r9".into()));
        assert_eq!(r[2].target(), Target::User("devon".into()));
    }

    #[test]
    fn hidden_and_archived_rooms_are_found_and_prefixes_scope() {
        let mut ws = ws();
        let mut s = ws.subscription("d1").unwrap().clone();
        s.open = false;
        ws.apply_subscription(Change::Updated, s);
        add(&mut ws, "r4", "old-dev", RoomType::Channel, 0);
        let mut s = ws.subscription("r4").unwrap().clone();
        s.archived = Some(true);
        ws.apply_subscription(Change::Updated, s);
        let opts = RoomListOptions::default();
        let r = results(&ws, &opts, "bob", Some(&spotlight_with("bob")));
        // The hidden DM is listed (once); spotlight's bob is not repeated.
        assert_eq!(rids(&r), vec!["d1"]);
        assert!(matches!(&r[0], Item::Local { hidden: true, .. }));
        let r = results(&ws, &opts, "old", None);
        assert!(matches!(&r[..], [Item::Local { archived: true, .. }]));
        // `@` only people and DMs, `#` only rooms.
        assert_eq!(rids(&results(&ws, &opts, "@", None)), vec!["d1"]);
        assert!(!rids(&results(&ws, &opts, "#", None)).contains(&"d1".to_owned()));
        assert!(results(&ws, &opts, "#bob", Some(&spotlight_with("bob"))).is_empty());
    }

    #[test]
    fn service_rooms_are_never_found() {
        let mut ws = ws();
        add(&mut ws, "svc", "rustket-sync-me", RoomType::Private, 1);
        let fields = rocketchat::models::ServiceFields::new("me").to_custom_fields();
        let mut s = ws.subscription("svc").unwrap().clone();
        s.open = false;
        s.roles = Some(vec!["owner".into()]);
        s.custom_fields = Some(fields.clone());
        ws.apply_subscription(Change::Updated, s);
        let mut r = ws.room("svc").unwrap().room.clone().unwrap();
        r.u = Some(UserRef {
            id: "me".into(),
            username: Some("me".into()),
            name: None,
        });
        r.users_count = Some(1);
        r.custom_fields = Some(fields.clone());
        ws.apply_room(Change::Updated, r.clone());
        // Someone else's marked room is an ordinary one.
        add(&mut ws, "forged", "rustket-sync-x", RoomType::Private, 0);
        let mut s = ws.subscription("forged").unwrap().clone();
        s.roles = Some(vec!["owner".into()]);
        s.custom_fields = Some(fields.clone());
        ws.apply_subscription(Change::Updated, s);
        ws.apply_room(
            Change::Updated,
            Room {
                id: "forged".into(),
                name: Some("rustket-sync-x".into()),
                u: Some(UserRef {
                    id: "bob".into(),
                    username: Some("bob".into()),
                    name: None,
                }),
                ..r
            },
        );
        assert!(ws.is_service_room("svc") && !ws.is_service_room("forged"));
        let remote = SpotlightResult {
            users: vec![],
            rooms: vec![RoomSummary {
                id: "svc".into(),
                t: RoomType::Private,
                name: Some("rustket-sync-me".into()),
                ..Default::default()
            }],
        };
        let opts = RoomListOptions::default();
        assert_eq!(
            rids(&results(&ws, &opts, "rustket", Some(&remote))),
            vec!["forged"]
        );
        assert!(!rids(&results(&ws, &opts, "", None)).contains(&"svc".to_owned()));
    }

    fn with_ctx<R>(ws: &mut Workspace, f: impl FnOnce(&mut Ctx<'_>) -> R) -> R {
        let sid = rustket_core::ServerId("s".into());
        let url = rocketchat::ServerUrl::parse("http://localhost:3000").unwrap();
        let images = crate::images::Images::new(None);
        let config = rustket_core::AppConfig::default();
        let mut ctx = Ctx {
            server_id: &sid,
            server: &url,
            workspace: ws,
            session: None,
            images: &images,
            config: &config,
        };
        f(&mut ctx)
    }

    fn spotlight_with(username: &str) -> SpotlightResult {
        SpotlightResult {
            users: vec![UserSummary {
                id: format!("u-{username}"),
                username: Some(username.into()),
                ..Default::default()
            }],
            rooms: vec![],
        }
    }

    #[tokio::test]
    async fn stale_spotlight_responses_are_dropped() {
        let mut ws = ws();
        let mut qs = QuickSwitcher::new();
        with_ctx(&mut ws, |ctx| {
            let _ = qs.update(Message::Query("de".into()), ctx);
            let first = qs.seq;
            let _ = qs.update(Message::Query("dev".into()), ctx);
            assert!(qs.searching);
            // The answer for "de" arrives after "dev" was typed: dropped.
            let _ = qs.update(
                Message::Spotlight(first, "de".into(), Ok(spotlight_with("deirdre"))),
                ctx,
            );
            assert!(qs.remote.is_none() && qs.searching);
            // A debounce timer of an older query does nothing.
            assert!(qs.update(Message::Fire(first), ctx).effects.is_empty());
            let seq = qs.seq;
            let _ = qs.update(
                Message::Spotlight(seq, "dev".into(), Ok(spotlight_with("devon"))),
                ctx,
            );
            assert!(!qs.searching);
            let items = qs.items(ctx.workspace, &ctx.config.ui);
            assert!(
                items
                    .iter()
                    .any(|i| matches!(i, Item::User { username, .. } if username == "devon"))
            );
        });
    }

    #[tokio::test]
    async fn keyboard_selection_and_open() {
        let mut ws = ws();
        let mut qs = QuickSwitcher::new();
        with_ctx(&mut ws, |ctx| {
            let _ = qs.update(Message::Query("dev".into()), ctx);
            let _ = qs.update(Message::Up, ctx);
            assert_eq!(qs.selected, 0);
            let _ = qs.update(Message::Down, ctx);
            let _ = qs.update(Message::Down, ctx);
            assert_eq!(qs.selected, 1, "two local matches");
            let a = qs.update(Message::Submit, ctx);
            assert!(matches!(&a.effects[..], [Effect::OpenRoom(r), Effect::Close] if r == "r1"));
            // A user without a DM needs `im.create` first (a task, no effect yet).
            qs.remote = Some(("dev".into(), spotlight_with("devon")));
            qs.generation += 1;
            let n = qs.items(ctx.workspace, &ctx.config.ui).len();
            let a = qs.update(Message::Open(n - 1), ctx);
            assert!(a.effects.is_empty() && qs.busy);
        });
    }

    fn forward_refs() -> Vec<crate::room::ForwardRef> {
        vec![crate::room::ForwardRef {
            rid: "r2".into(),
            mid: "m1".into(),
            author: "bob".into(),
            excerpt: "hi".into(),
        }]
    }

    /// Forward mode offers rooms the user can post to (not read-only, not
    /// encrypted) and people, but no rooms the user has not joined.
    #[test]
    fn forward_mode_offers_only_targets() {
        let mut ws = ws();
        let mut ro = ws.room("r1").unwrap().room.clone().unwrap();
        ro.ro = Some(true);
        ws.apply_room(Change::Updated, ro);
        let mut enc = ws.room("r3").unwrap().room.clone().unwrap();
        enc.encrypted = Some(true);
        ws.apply_room(Change::Updated, enc);
        let remote = SpotlightResult {
            users: spotlight_with("devon").users,
            rooms: vec![RoomSummary {
                id: "r9".into(),
                t: RoomType::Channel,
                name: Some("dev-other".into()),
                ..Default::default()
            }],
        };
        let opts = RoomListOptions::default();
        let normal = results_for(&ws, &opts, "", Some(&remote), false);
        assert!(rids(&normal).contains(&"r1".to_owned()));
        let fwd = rids(&results_for(&ws, &opts, "", Some(&remote), true));
        assert_eq!(fwd, vec!["d1", "r2", "@devon"]);
        // A person behind a hidden encrypted DM is no target either.
        add(&mut ws, "d2", "devon", RoomType::Direct, 0);
        let mut s = ws.subscription("d2").unwrap().clone();
        s.open = false;
        ws.apply_subscription(Change::Updated, s);
        let mut enc = ws.room("d2").unwrap().room.clone().unwrap();
        enc.encrypted = Some(true);
        ws.apply_room(Change::Updated, enc);
        assert!(
            rids(&results_for(&ws, &opts, "", Some(&remote), false)).contains(&"d2".to_owned())
        );
        let fwd = rids(&results_for(&ws, &opts, "", Some(&remote), true));
        assert_eq!(fwd, vec!["d1", "r2"]);
    }

    #[tokio::test]
    async fn forward_mode_forwards_instead_of_opening() {
        let mut ws = ws();
        let mut qs = QuickSwitcher::for_forward(forward_refs());
        with_ctx(&mut ws, |ctx| {
            let _ = qs.update(Message::Query("rand".into()), ctx);
            let a = qs.update(Message::Submit, ctx);
            assert!(matches!(
                &a.effects[..],
                [Effect::ForwardTo { rid, refs }, Effect::Close]
                    if rid == "r2" && refs[..] == forward_refs()[..]
            ));
            // A fetched room (a new DM) is forwarded to as well.
            let room = Room {
                id: "d9".into(),
                t: RoomType::Direct,
                ..Default::default()
            };
            let sub = Subscription {
                id: "s-d9".into(),
                rid: "d9".into(),
                name: "devon".into(),
                t: RoomType::Direct,
                open: true,
                ..Default::default()
            };
            let a = qs.update(
                Message::Opened(Box::new(Ok(open::Opened {
                    room,
                    sub: Some(sub),
                }))),
                ctx,
            );
            assert!(matches!(
                &a.effects[..],
                [Effect::ForwardTo { rid, .. }, Effect::Close] if rid == "d9"
            ));
            // A DM that turns out encrypted is refused; the switcher stays.
            let room = Room {
                id: "d8".into(),
                t: RoomType::Direct,
                encrypted: Some(true),
                ..Default::default()
            };
            let a = qs.update(
                Message::Opened(Box::new(Ok(open::Opened { room, sub: None }))),
                ctx,
            );
            assert!(a.effects.is_empty());
            assert!(qs.error.is_some() && !qs.busy);
        });
        // Ctrl+K's switcher still opens.
        let mut qs = QuickSwitcher::new();
        with_ctx(&mut ws, |ctx| {
            let _ = qs.update(Message::Query("rand".into()), ctx);
            let a = qs.update(Message::Submit, ctx);
            assert!(matches!(&a.effects[..], [Effect::OpenRoom(r), Effect::Close] if r == "r2"));
        });
    }

    /// Sidebar rooms draw the RC badge under Rocket.Chat only.
    #[test]
    fn local_rows_take_the_rc_badge_per_scheme() {
        let ws = ws();
        let opts = RoomListOptions {
            scheme: IndicatorScheme::RocketChat,
            ..Default::default()
        };
        let r = results(&ws, &opts, "devops", None);
        let b = local_rc(&r[0], IndicatorScheme::RocketChat).unwrap();
        assert_eq!(b.count, 3);
        assert!(b.kind().is_some());
        assert_eq!(local_rc(&r[0], IndicatorScheme::Rustket), None);
        let user = Item::User {
            username: "x".into(),
            name: "x".into(),
        };
        assert_eq!(local_rc(&user, IndicatorScheme::RocketChat), None);
    }

    struct ViewFx {
        sid: rustket_core::ServerId,
        url: rocketchat::ServerUrl,
        ws: Workspace,
        images: crate::images::Images,
        config: rustket_core::config::AppConfig,
    }

    impl ViewFx {
        fn new(scheme: IndicatorScheme) -> Self {
            let mut config = rustket_core::config::AppConfig::default();
            config.ui.indicator_scheme = scheme;
            Self {
                sid: rustket_core::ServerId("s".into()),
                url: rocketchat::ServerUrl::parse("http://localhost:3000").unwrap(),
                ws: ws(),
                images: crate::images::Images::new(None),
                config,
            }
        }

        fn ctx(&self) -> ViewCtx<'_> {
            ViewCtx {
                server_id: &self.sid,
                server: &self.url,
                workspace: &self.ws,
                images: &self.images,
                config: &self.config,
                connected: true,
                now: std::time::Instant::now(),
            }
        }
    }

    /// The three kinds of result, each named `name`, with every neighbour
    /// the name can have (hint, badge).
    fn named(name: &str) -> [Item; 3] {
        [
            Item::Room {
                rid: "x".into(),
                name: name.to_owned(),
                private: false,
            },
            Item::User {
                username: "u".into(),
                name: name.to_owned(),
            },
            Item::Local {
                rid: "x".into(),
                name: name.to_owned(),
                kind: RoomKind::Channel,
                avatar: Avatar::Room {
                    rid: "x".into(),
                    etag: None,
                },
                unread: 12,
                badge_kind: Some(BadgeKind::Mention),
                rc: RcBadge {
                    count: 12,
                    highlighted: true,
                    ..Default::default()
                },
                hidden: true,
                archived: false,
            },
        ]
    }

    // A long name covered the hint ("Direct message") and the unread badge.
    #[test]
    fn row_keeps_hint_and_badge() {
        let qs = QuickSwitcher::new();
        for scheme in [IndicatorScheme::Rustket, IndicatorScheme::RocketChat] {
            let fx = ViewFx::new(scheme);
            let ctx = fx.ctx();
            let heights: Vec<f32> = named("dev")
                .iter()
                .map(|item| {
                    crate::tree_probe::overflow(qs.row(0, item, &ctx), 412.0, 200.0)
                        .node
                        .size()
                        .height
                })
                .collect();
            for (name, c) in crate::tree_probe::long_contents() {
                for (item, one_line) in named(&c).iter().zip(&heights) {
                    let o = crate::tree_probe::overflow(qs.row(0, item, &ctx), 412.0, 200.0);
                    let case = format!("{scheme:?} {name} at 412");
                    assert!(o.overdrawn.is_empty(), "{case}: {:?}", o.overdrawn);
                    assert_eq!(o.ink_beyond, 0, "{case}");
                    let h = o.node.size().height;
                    assert!((h - one_line).abs() < 0.5, "{case}: {h} high");
                }
            }
        }
    }

    // A user's login identifies them: a long display name was cut first
    // and took the login with it.
    #[test]
    fn user_row_keeps_the_login() {
        let qs = QuickSwitcher::new();
        let fx = ViewFx::new(IndicatorScheme::Rustket);
        let ctx = fx.ctx();
        let login = |name: &str| {
            let item = Item::User {
                username: "e.smirnova".into(),
                name: name.to_owned(),
            };
            let o = crate::tree_probe::overflow(qs.row(0, &item, &ctx), 412.0, 200.0);
            crate::tree_probe::bounds_at(&o.node, &[0, 2, 0, 1]).map(|b| b.width)
        };
        let short = login("dev").unwrap_or(0.0);
        assert!(short > 0.0, "no login node: {short}");
        let mut names = vec![("two words".to_owned(), "Екатерина Смирнова".repeat(2))];
        names.extend(
            crate::tree_probe::long_contents()
                .into_iter()
                .filter(|(_, c)| !c.is_empty())
                .map(|(n, c)| (n.to_owned(), c)),
        );
        for (name, c) in names {
            let got = login(&c);
            assert!(
                got.is_some_and(|w| (w - short).abs() < 0.5),
                "{name}: {got:?}, not {short}"
            );
        }
    }

    /// `s1-ordinary.png` and `s1-long.png` for the overflow pictures.
    pub(crate) fn overflow_shot(dir: &std::path::Path) {
        let qs = QuickSwitcher::new();
        let fx = ViewFx::new(IndicatorScheme::Rustket);
        let ctx = fx.ctx();
        let long = crate::tree_probe::long_contents();
        for (file, name) in [
            ("s1-ordinary.png", "dev-backend"),
            ("s1-long.png", &long[0].1),
        ] {
            let rows = named(name).map(|item| qs.row(0, &item, &ctx));
            crate::tree_probe::shoot(
                iced::widget::Column::with_children(rows),
                412.0,
                140.0,
                dir,
                file,
            );
        }
    }
}
