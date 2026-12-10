//! Directory of one server: channels, users and teams (`directory` endpoint:
//! type, text, sort, pagination). Click: channel → open (preview) / join,
//! user → DM, team → its main room. Owner: account agent. Strings:
//! `locales/directory.yml` (`directory.*`).

pub mod open;

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use iced::widget::{button, column, container, row, text};
use iced::{Alignment, Element, Length, Subscription, Task};
use rocketchat::RcDate;
use rocketchat::models::DirectoryEntry;
use rocketchat::rest::Query;
use rust_i18n::t;
use rustket_core::room_list::Avatar;
use rustket_ui::icon::{self, Icon};
use rustket_ui::style;
use rustket_ui::theme::{
    SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_BODY, TEXT_CAPTION, TEXT_SMALL, font_medium,
};
use rustket_ui::widget::{
    AvatarShape, BannerKind, avatar, banner, ellipsis, empty_state, give_way, loading_placeholder,
    secondary_button,
};
use serde_json::{Value, json};

use crate::component::{Action, Ctx, Effect, ViewCtx};
use crate::error::Res;
use open::{Opened, Target};

pub const PAGE_SIZE: u64 = 25;
pub const SEARCH_ID: &str = "directory-search";
const DEBOUNCE: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum Tab {
    #[default]
    Channels,
    Users,
    Teams,
}

impl Tab {
    pub const ALL: [Tab; 3] = [Tab::Channels, Tab::Users, Tab::Teams];

    fn api_type(self) -> &'static str {
        match self {
            Tab::Channels => "channels",
            Tab::Users => "users",
            Tab::Teams => "teams",
        }
    }

    fn i18n_key(self) -> &'static str {
        match self {
            Tab::Channels => "directory.channels",
            Tab::Users => "directory.users",
            Tab::Teams => "directory.teams",
        }
    }

    /// Sort keys the server accepts for this type.
    pub fn sorts(self) -> &'static [Sort] {
        match self {
            Tab::Users => &[Sort::Name, Sort::Username, Sort::Created],
            _ => &[Sort::Name, Sort::Members, Sort::Created],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Sort {
    Name,
    Username,
    Members,
    Created,
}

impl Sort {
    fn field(self) -> &'static str {
        match self {
            Sort::Name => "name",
            Sort::Username => "username",
            Sort::Members => "usersCount",
            Sort::Created => "createdAt",
        }
    }

    fn i18n_key(self) -> &'static str {
        match self {
            Sort::Name => "directory.sort_name",
            Sort::Username => "directory.sort_username",
            Sort::Members => "directory.sort_members",
            Sort::Created => "directory.sort_created",
        }
    }
}

/// One directory row (channel, team or user).
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub id: String,
    pub kind: EntryKind,
    pub name: String,
    pub fname: Option<String>,
    pub username: Option<String>,
    pub topic: Option<String>,
    pub users_count: Option<u64>,
    pub rooms_count: Option<u64>,
    pub created: Option<RcDate>,
    pub avatar_etag: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Channel { private: bool },
    Team { private: bool },
    User,
}

impl Entry {
    /// The screen's row of a gated `directory` row.
    pub fn from_row(tab: Tab, r: DirectoryEntry) -> Self {
        let private = r.t.as_deref() == Some("p");
        let kind = match tab {
            Tab::Users => EntryKind::User,
            Tab::Teams => EntryKind::Team { private },
            Tab::Channels if r.team_main == Some(true) => EntryKind::Team { private },
            Tab::Channels => EntryKind::Channel { private },
        };
        Self {
            name: r
                .name
                .or_else(|| r.username.clone())
                .unwrap_or_else(|| r.id.clone()),
            id: r.id,
            kind,
            fname: r.fname,
            username: r.username,
            topic: r.topic.filter(|t| !t.is_empty()),
            users_count: r.users_count,
            rooms_count: r.rooms_count,
            created: r.created_at.or(r.ts),
            avatar_etag: r.avatar_etag,
        }
    }

    pub fn title(&self) -> &str {
        match self.kind {
            EntryKind::User => self.fname.as_deref().unwrap_or(&self.name),
            _ => self
                .fname
                .as_deref()
                .filter(|f| !f.is_empty())
                .unwrap_or(&self.name),
        }
    }

    /// What clicking the row opens: `None` for a user without a username
    /// (a direct message is addressed by username; the display name could
    /// name someone else).
    pub fn target(&self) -> Option<Target> {
        match self.kind {
            EntryKind::User => self.username.clone().map(Target::User),
            _ => Some(Target::Room(self.id.clone())),
        }
    }

    /// A user's picture by username, or by id without one (never by the
    /// display name, which may be another user's username).
    pub fn avatar(&self) -> Avatar {
        match (self.kind, &self.username) {
            (EntryKind::User, Some(username)) => Avatar::User {
                username: username.clone(),
            },
            (EntryKind::User, None) => Avatar::UserId {
                uid: self.id.clone(),
            },
            _ => Avatar::Room {
                rid: self.id.clone(),
                etag: self.avatar_etag.clone(),
            },
        }
    }
}

/// One page of results.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    pub rows: Vec<Entry>,
    pub offset: u64,
    pub total: u64,
}

/// The query a page was loaded for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub tab: Tab,
    pub text: String,
    pub sort: Sort,
    pub ascending: bool,
    pub offset: u64,
}

impl Request {
    pub fn query(&self) -> Query {
        let mut sort = serde_json::Map::new();
        sort.insert(
            self.sort.field().to_owned(),
            json!(if self.ascending { 1 } else { -1 }),
        );
        Query::new()
            .push("type", self.tab.api_type())
            .opt("text", Some(self.text.trim()).filter(|t| !t.is_empty()))
            .push("sort", Value::Object(sort))
            .push("count", PAGE_SIZE)
            .push("offset", self.offset)
    }
}

pub async fn fetch(rest: rocketchat::RestClient, req: Request) -> rocketchat::Result<Page> {
    let p = rest.directory(&req.query()).await?;
    Ok(Page {
        rows: p
            .items
            .into_iter()
            .map(|r| Entry::from_row(req.tab, r))
            .collect(),
        offset: p.offset,
        total: p.total,
    })
}

#[derive(Debug, Clone)]
pub enum Message {
    Init,
    Tab(Tab),
    Text(String),
    Fire(u64),
    Loaded(u64, Res<Page>),
    Sort(Sort),
    Prev,
    Next,
    Open(Entry),
    Join(String),
    Opened(Box<Res<Opened>>),
    Close,
}

static INSTANCES: AtomicU64 = AtomicU64::new(1);

#[derive(Debug)]
pub struct Directory {
    instance: u64,
    pub tab: Tab,
    pub text: String,
    pub sort: Sort,
    pub ascending: bool,
    pub offset: u64,
    pub page: Option<Page>,
    pub loading: bool,
    pub error: Option<String>,
    /// Bumped by every query change; older responses are dropped.
    pub seq: u64,
    /// Row being opened/joined.
    pub busy: Option<String>,
}

#[allow(clippy::new_without_default)]
impl Directory {
    pub fn new() -> Self {
        Self {
            instance: INSTANCES.fetch_add(1, Ordering::Relaxed),
            tab: Tab::Channels,
            text: String::new(),
            sort: Sort::Name,
            ascending: true,
            offset: 0,
            page: None,
            loading: false,
            error: None,
            seq: 0,
            busy: None,
        }
    }

    pub fn request(&self) -> Request {
        Request {
            tab: self.tab,
            text: self.text.clone(),
            sort: self.sort,
            ascending: self.ascending,
            offset: self.offset,
        }
    }

    /// Loads the current request now (tagged with a new sequence number).
    fn load(&mut self, ctx: &Ctx<'_>) -> Action<Message> {
        self.seq += 1;
        self.loading = true;
        let seq = self.seq;
        let req = self.request();
        Action::task(ctx.rest_task(
            move |rest| fetch(rest, req),
            move |r| Message::Loaded(seq, r),
        ))
    }

    pub fn update(&mut self, msg: Message, ctx: &mut Ctx<'_>) -> Action<Message> {
        match msg {
            Message::Init => {
                let focus = iced::widget::operation::focus(SEARCH_ID);
                let a = self.load(ctx);
                Action::task(Task::batch([a.task, focus]))
            }
            Message::Tab(t) => {
                if t == self.tab {
                    return Action::none();
                }
                self.tab = t;
                if !t.sorts().contains(&self.sort) {
                    self.sort = Sort::Name;
                    self.ascending = true;
                }
                self.offset = 0;
                self.page = None;
                self.load(ctx)
            }
            Message::Text(s) => {
                self.text = s;
                self.offset = 0;
                self.seq += 1;
                self.loading = true;
                let seq = self.seq;
                Action::task(Task::perform(tokio::time::sleep(DEBOUNCE), move |_| {
                    Message::Fire(seq)
                }))
            }
            Message::Fire(seq) => {
                if seq != self.seq {
                    return Action::none();
                }
                self.load(ctx)
            }
            Message::Loaded(seq, r) => {
                if seq != self.seq {
                    return Action::none();
                }
                self.loading = false;
                match r {
                    Ok(mut p) => {
                        self.error = None;
                        // Rustket's own hidden service room is not a room to open.
                        p.rows.retain(|e| !ctx.workspace.is_service_room(&e.id));
                        self.page = Some(p);
                    }
                    Err(e) => self.error = Some(e.user_text()),
                }
                Action::none()
            }
            Message::Sort(s) => {
                if s == self.sort {
                    self.ascending = !self.ascending;
                } else {
                    self.sort = s;
                    // Counts and dates: largest/newest first.
                    self.ascending = matches!(s, Sort::Name | Sort::Username);
                }
                self.offset = 0;
                self.load(ctx)
            }
            Message::Prev => {
                if self.offset == 0 {
                    return Action::none();
                }
                self.offset = self.offset.saturating_sub(PAGE_SIZE);
                self.load(ctx)
            }
            Message::Next => {
                let total = self.page.as_ref().map_or(0, |p| p.total);
                if self.offset + PAGE_SIZE >= total {
                    return Action::none();
                }
                self.offset += PAGE_SIZE;
                self.load(ctx)
            }
            Message::Open(e) => {
                let Some(target) = e.target().filter(|_| self.busy.is_none()) else {
                    return Action::none();
                };
                let a = open::open(ctx, target, |r| Message::Opened(Box::new(r)));
                if a.effects.is_empty() {
                    self.busy = Some(e.id);
                }
                a
            }
            Message::Join(rid) => {
                if self.busy.is_some() {
                    return Action::none();
                }
                let a = open::open(ctx, Target::Join(rid.clone()), |r| {
                    Message::Opened(Box::new(r))
                });
                if a.effects.is_empty() {
                    self.busy = Some(rid);
                }
                a
            }
            Message::Opened(r) => {
                let r = *r;
                self.busy = None;
                match open::finish(ctx.workspace, r) {
                    Ok(a) => a,
                    Err(e) => Action::effect(Effect::Toast(
                        BannerKind::Error,
                        t!("directory.open_failed").into_owned(),
                        e,
                    )),
                }
            }
            Message::Close => Action::effect(Effect::Close),
        }
    }

    pub fn subscription(&self) -> Subscription<Message> {
        Subscription::run_with(self.instance, |_| {
            use iced::futures::StreamExt;
            iced::futures::stream::once(async { Message::Init })
                .chain(iced::futures::stream::pending())
        })
    }

    pub fn view<'a>(&'a self, ctx: &ViewCtx<'a>) -> Element<'a, Message> {
        let tabs = row(Tab::ALL.iter().map(|&tab| {
            button(text(t!(tab.i18n_key()).into_owned()).size(TEXT_BODY))
                .padding([6, 12])
                .style(if tab == self.tab {
                    style::button_primary
                } else {
                    style::button_secondary
                })
                .on_press(Message::Tab(tab))
                .into()
        }))
        .spacing(SPACE_2);
        let search = iced::widget::text_input(&t!("directory.search"), &self.text)
            .id(SEARCH_ID)
            .on_input(Message::Text)
            .style(style::text_input)
            .size(TEXT_BODY)
            .padding([8, 12])
            .width(Length::Fill);
        let sorts = row(self.tab.sorts().iter().map(|&s| {
            let active = s == self.sort;
            let mut label = t!(s.i18n_key()).into_owned();
            if active {
                label.push_str(if self.ascending { " ↑" } else { " ↓" });
            }
            button(text(label).size(TEXT_SMALL))
                .padding([4, 10])
                .style(if active {
                    style::button_icon_active
                } else {
                    style::button_ghost
                })
                .on_press(Message::Sort(s))
                .into()
        }))
        .spacing(SPACE_1)
        .align_y(Alignment::Center);
        let toolbar = row![
            search,
            text(t!("directory.sort_by"))
                .size(TEXT_SMALL)
                .style(style::text_secondary),
            sorts
        ]
        .spacing(SPACE_3)
        .align_y(Alignment::Center);

        let mut body = column![tabs, toolbar].spacing(SPACE_4);
        if let Some(e) = &self.error {
            body = body.push(banner(BannerKind::Error, e.clone(), None));
        }
        let list: Element<'a, Message> = match &self.page {
            None => loading_placeholder(None),
            Some(p) if p.rows.is_empty() => container(empty_state(
                Icon::SearchX,
                t!("directory.empty"),
                t!("directory.empty_hint"),
            ))
            .height(260)
            .into(),
            Some(p) => {
                let mut col = column![].spacing(SPACE_1);
                for e in &p.rows {
                    col = col.push(self.row_view(e, ctx));
                }
                col.into()
            }
        };
        body = body.push(list);
        if let Some(p) = &self.page
            && p.total > 0
        {
            let first = (self.offset + 1).min(p.total);
            let last = (self.offset + p.rows.len() as u64).min(p.total);
            body = body.push(
                row![
                    text(t!(
                        "directory.range",
                        first = first,
                        last = last,
                        total = p.total
                    ))
                    .size(TEXT_SMALL)
                    .style(style::text_secondary)
                    .width(Length::Fill),
                    secondary_button(
                        t!("directory.prev"),
                        (self.offset > 0).then_some(Message::Prev)
                    )
                    .icon(Icon::ChevronLeft),
                    secondary_button(
                        t!("directory.next"),
                        (self.offset + PAGE_SIZE < p.total).then_some(Message::Next)
                    )
                    .icon(Icon::ChevronRight),
                ]
                .spacing(SPACE_2)
                .align_y(Alignment::Center),
            );
        }
        crate::screens::page::page(
            t!("directory.title").into_owned(),
            body.into(),
            Message::Close,
        )
    }

    fn row_view<'a>(&'a self, e: &'a Entry, ctx: &ViewCtx<'a>) -> Element<'a, Message> {
        let ws = ctx.workspace;
        let src = ctx
            .images
            .avatar(ctx.server_id, ctx.server, &e.avatar(), e.title());
        let kind_icon = match e.kind {
            EntryKind::Channel { private: false } => Icon::Hash,
            EntryKind::Channel { private: true } => Icon::Lock,
            EntryKind::Team { .. } => Icon::Users,
            EntryKind::User => Icon::User,
        };
        let joined = ws.subscription(&e.id).is_some();
        let name = ellipsis(e.title())
            .size(TEXT_BODY)
            .font(font_medium())
            .width(Length::Shrink);
        // The name gives way; "Joined" keeps its width right after it.
        let name: Element<'a, Message> = if joined && e.kind != EntryKind::User {
            give_way(
                name,
                text(t!("directory.joined"))
                    .size(TEXT_CAPTION)
                    .style(style::text_success),
            )
            .spacing(SPACE_1)
            .into()
        } else {
            name.into()
        };
        let title = row![
            icon::sized(kind_icon, 14.0).style(style::text_secondary),
            name
        ]
        .spacing(SPACE_1)
        .align_y(Alignment::Center);
        let sub_line = match e.kind {
            EntryKind::User => e.username.as_ref().map(|u| format!("@{u}")),
            _ => e.topic.clone(),
        };
        let mut info = column![title].spacing(2);
        if let Some(s) = sub_line {
            info = info.push(
                ellipsis(s)
                    .size(TEXT_SMALL)
                    .style(|t: &iced::Theme| Some(rustket_ui::tokens(t).text_secondary)),
            );
        }
        let mut meta = row![].spacing(SPACE_4).align_y(Alignment::Center);
        if let Some(n) = e.users_count {
            meta = meta.push(stat(
                Icon::User,
                t!("directory.members", n = n).into_owned(),
                110.0,
            ));
        }
        if let (EntryKind::Team { .. }, Some(n)) = (e.kind, e.rooms_count) {
            meta = meta.push(stat(
                Icon::MessagesSquare,
                t!("directory.rooms", n = n).into_owned(),
                100.0,
            ));
        }
        if let Some(d) = e.created {
            meta = meta.push(stat(Icon::Calendar, date_label(d), 96.0));
        }
        let busy = self.busy.as_deref() == Some(e.id.as_str());
        let mut line = row![
            avatar(src, 36.0, AvatarShape::Rounded),
            info.width(Length::Fill),
            meta
        ]
        .spacing(SPACE_3)
        .align_y(Alignment::Center);
        let joinable = !joined
            && matches!(
                e.kind,
                EntryKind::Channel { private: false } | EntryKind::Team { private: false }
            );
        if e.kind != EntryKind::User {
            // A fixed slot keeps the columns aligned with or without the button.
            let slot: Element<'a, Message> = if joinable {
                secondary_button(
                    t!("directory.join"),
                    self.busy.is_none().then(|| Message::Join(e.id.clone())),
                )
                .loading(busy)
                .into()
            } else {
                text("").into()
            };
            line = line.push(container(slot).width(84).align_x(Alignment::End));
        }
        button(line)
            .width(Length::Fill)
            .padding([SPACE_2, SPACE_3])
            .style(style::button_list_item(busy))
            .on_press_maybe(
                (self.busy.is_none() && e.target().is_some()).then(|| Message::Open(e.clone())),
            )
            .into()
    }
}

/// A fixed-width stat column, so rows line up whatever the numbers.
fn stat<'a>(i: Icon, label: String, width: f32) -> Element<'a, Message> {
    row![
        icon::sized(i, 13.0).style(style::text_hint),
        text(label)
            .size(TEXT_CAPTION)
            .style(style::text_secondary)
            .wrapping(iced::widget::text::Wrapping::None)
    ]
    .spacing(SPACE_1)
    .align_y(Alignment::Center)
    .width(width)
    .into()
}

/// Local calendar date of a timestamp (`2026-11-08`).
pub fn date_label(d: RcDate) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(d.timestamp_millis())
        .single()
        .map(|l| l.format("%Y-%m-%d").to_string())
        .unwrap_or_default()
}

#[cfg(test)]
pub(crate) use tests::overflow_shot;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A row of `v` through the gate, as `fetch` reads it.
    fn parse(tab: Tab, v: &Value) -> Option<Entry> {
        serde_json::from_value::<DirectoryEntry>(v.clone())
            .ok()
            .map(|r| Entry::from_row(tab, r))
    }

    /// A row of `v` without the gate: the view tests lay out contents
    /// longer than the gate lets through.
    fn ungated(tab: Tab, v: &Value) -> Entry {
        Entry::from_row(tab, DirectoryEntry::deserialize(v.clone()).unwrap())
    }

    #[test]
    fn parses_rows_of_every_type() {
        let ch = json!({"_id":"r1","fname":"rk-acct-ch","name":"rk-acct-ch","t":"c","usersCount":2,
            "ts":"2026-11-07T21:48:45.593Z","topic":"Hello topic","default":false});
        let e = parse(Tab::Channels, &ch).unwrap();
        assert_eq!(e.kind, EntryKind::Channel { private: false });
        assert_eq!(e.topic.as_deref(), Some("Hello topic"));
        assert_eq!(e.users_count, Some(2));
        assert!(e.created.is_some());
        assert_eq!(e.target(), Some(Target::Room("r1".into())));

        let team =
            json!({"_id":"r2","name":"t","t":"p","teamMain":true,"teamId":"T","roomsCount":3});
        let e = parse(Tab::Teams, &team).unwrap();
        assert_eq!(e.kind, EntryKind::Team { private: true });
        assert_eq!(e.rooms_count, Some(3));

        let user = json!({"_id":"u1","createdAt":"2026-11-07T15:55:00.509Z","name":"Rocket.Cat","username":"rocket.cat"});
        let e = parse(Tab::Users, &user).unwrap();
        assert_eq!(e.kind, EntryKind::User);
        assert_eq!(e.title(), "Rocket.Cat");
        assert_eq!(e.target(), Some(Target::User("rocket.cat".into())));
        assert!(parse(Tab::Users, &json!({"name": "x"})).is_none());
    }

    /// A user row without a username opens nothing: the display name is not
    /// an address (it may be another user's username, or none).
    #[test]
    fn user_row_without_username_has_no_target() {
        let user = json!({"_id": "u2", "name": "Alice Example"});
        let e = parse(Tab::Users, &user).unwrap();
        assert_eq!(e.title(), "Alice Example");
        assert_eq!(e.target(), None);
        let mut fx = ViewFx::new("joined");
        let mut ctx = Ctx {
            server_id: &fx.sid,
            server: &fx.url,
            workspace: &mut fx.ws,
            session: None,
            images: &fx.images,
            config: &fx.config,
        };
        let mut d = Directory::new();
        let _ = d.update(Message::Open(e), &mut ctx);
        assert!(d.busy.is_none(), "nothing is being opened");
        // With a username the row opens (it is busy until the answer).
        let user = json!({"_id": "u3", "name": "Bob Example", "username": "bob"});
        let e = parse(Tab::Users, &user).unwrap();
        let _ = d.update(Message::Open(e), &mut ctx);
        assert_eq!(d.busy.as_deref(), Some("u3"));
    }

    /// A user row whose username the gate left out (over 255 bytes) opens
    /// nothing and shows the picture of its id, never of its display name
    /// (which may be another user's username); a long title is cut and a
    /// row with an over-long id is not read at all.
    #[test]
    fn user_row_with_a_dropped_username_acts_on_nobody() {
        let user = json!({"_id": "u2", "name": "bob", "username": "b".repeat(256)});
        let e = parse(Tab::Users, &user).unwrap();
        assert_eq!(e.username, None);
        assert_eq!(e.title(), "bob");
        assert_eq!(e.target(), None);
        assert_eq!(e.avatar(), Avatar::UserId { uid: "u2".into() });
        let user = json!({"_id": "u3", "name": "Bob", "username": "bob"});
        let e = parse(Tab::Users, &user).unwrap();
        assert_eq!(
            e.avatar(),
            Avatar::User {
                username: "bob".into()
            }
        );
        let long = "x".repeat(1 << 20);
        let room = json!({"_id": "r1", "name": "dev", "fname": long, "t": "c", "topic": long});
        let e = parse(Tab::Channels, &room).unwrap();
        assert_eq!(e.title().chars().count(), rocketchat::bound::MAX_LABEL);
        assert_eq!(
            e.topic.as_deref().map(|t| t.chars().count()),
            Some(rocketchat::bound::MAX_LABEL)
        );
        let room = json!({"_id": "r".repeat(256), "name": "dev", "t": "c"});
        assert!(parse(Tab::Channels, &room).is_none());
    }

    /// `fetch` reads through the record transport: a row past the element
    /// cap is left out of the page alone (a whole-body read would keep it),
    /// and the request is `directory` with the screen's query.
    #[tokio::test]
    async fn fetch_reads_rows_one_at_a_time() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let row = |id: &str| json!({"_id": id, "t": "c", "name": id, "usersCount": 2});
        let mut heavy = row("heavy");
        heavy["pad"] = json!("p".repeat(20_000));
        let body = json!({"result": [row("r1"), heavy, row("r3")],
                          "count": 3, "offset": 0, "total": 3, "success": true})
        .to_string();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut head = Vec::new();
            let mut chunk = [0u8; 4096];
            while !head.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = sock.read(&mut chunk).await.unwrap();
                assert!(n > 0);
                head.extend_from_slice(&chunk[..n]);
            }
            let answer = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(answer.as_bytes()).await.unwrap();
            String::from_utf8_lossy(&head).into_owned()
        });
        let tls = rocketchat::TlsConfig::new().build().unwrap();
        let url = rocketchat::ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap();
        let config = rocketchat::rest::RestConfig {
            element_weight_cap: 16 << 10,
            ..Default::default()
        };
        let rest = rocketchat::RestClient::with_config(url, &tls, config).unwrap();
        let req = Request {
            tab: Tab::Channels,
            text: String::new(),
            sort: Sort::Name,
            ascending: true,
            offset: 0,
        };
        let page = fetch(rest, req).await.unwrap();
        let ids: Vec<&str> = page.rows.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["r1", "r3"]);
        assert_eq!(page.total, 3);
        let head = server.await.unwrap();
        assert!(
            head.starts_with("GET /api/v1/directory?type=channels"),
            "{head}"
        );
    }

    #[test]
    fn query_has_type_text_sort_and_paging() {
        let req = Request {
            tab: Tab::Users,
            text: " ali ".into(),
            sort: Sort::Created,
            ascending: false,
            offset: 25,
        };
        let q = req.query().apply("directory");
        assert!(q.contains("type=users"), "{q}");
        assert!(q.contains("text=ali"), "{q}");
        assert!(q.contains("sort=%7B%22createdAt%22%3A-1%7D"), "{q}");
        assert!(q.contains("count=25") && q.contains("offset=25"), "{q}");
        let req = Request {
            text: "  ".into(),
            ..req
        };
        assert!(!req.query().apply("d").contains("text="));
    }

    struct ViewFx {
        sid: rustket_core::ServerId,
        url: rocketchat::ServerUrl,
        ws: rustket_core::Workspace,
        images: crate::images::Images,
        config: rustket_core::config::AppConfig,
    }

    impl ViewFx {
        /// A workspace in which the room `joined` is subscribed.
        fn new(joined: &str) -> Self {
            use rocketchat::models::{RoomType, Subscription, User, UserRef};
            let mut ws = rustket_core::Workspace::new();
            ws.apply_me(User {
                id: "me".into(),
                username: Some("me".into()),
                ..Default::default()
            });
            ws.apply_subscription(
                rustket_core::Change::Updated,
                Subscription {
                    id: format!("s-{joined}"),
                    rid: joined.into(),
                    name: "joined".into(),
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
            Self {
                sid: rustket_core::ServerId("s".into()),
                url: rocketchat::ServerUrl::parse("http://localhost:3000").unwrap(),
                ws,
                images: crate::images::Images::new(None),
                config: rustket_core::config::AppConfig::default(),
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

    /// A channel row (`J` is joined, `N` is not) with every column.
    fn channel(id: &str, fname: &str, topic: &str) -> Entry {
        let v = json!({"_id": id, "name": "dev", "fname": fname, "t": "c", "usersCount": 42,
            "ts": "2026-11-07T21:48:45.593Z", "topic": topic});
        ungated(Tab::Channels, &v)
    }

    /// Every row kind whose topic, title or login is `c`, with the widths
    /// it is checked at.
    fn entries(c: &str) -> Vec<(Entry, &'static [f32])> {
        const ALL: &[f32] = &[560.0, 800.0];
        const TEAM: &[f32] = &[800.0];
        let user = json!({"_id": "u1", "name": c, "username": c});
        let team = json!({"_id": "T1", "name": "t", "fname": c, "t": "c", "teamMain": true,
            "roomsCount": 3, "usersCount": 42, "ts": "2026-11-07T21:48:45.593Z"});
        vec![
            (channel("J", "dev", c), ALL),
            (channel("N", "dev", c), ALL),
            (channel("J", c, "Hello topic"), ALL),
            (channel("N", c, "Hello topic"), ALL),
            (ungated(Tab::Users, &user), ALL),
            (ungated(Tab::Teams, &team), TEAM),
        ]
    }

    // A long topic covered the member count, the date and Join; a long
    // one-word title pushed "Joined" out.
    #[test]
    fn row_keeps_stats_join_and_joined_mark() {
        let fx = ViewFx::new("J");
        let ctx = fx.ctx();
        let d = Directory::new();
        let check =
            |e: &Entry, width: f32| crate::tree_probe::overflow(d.row_view(e, &ctx), width, 400.0);
        let plain = |c: &str| entries(if c.is_empty() { "" } else { "dev" });
        let heights: Vec<Vec<(f32, f32)>> = ["dev", ""]
            .iter()
            .map(|c| {
                plain(c)
                    .iter()
                    .map(|(e, _)| {
                        (
                            check(e, 560.0).node.size().height,
                            check(e, 1200.0).node.size().height,
                        )
                    })
                    .collect()
            })
            .collect();
        // Join's label is wider than its slot's padding allows in some
        // locales (it reaches into the padding, not past the button), and
        // other tests switch the process locale.
        let join: Vec<String> = ["en", "ru", "es", "th", "zh"]
            .into_iter()
            .map(|l| t!("directory.join", locale = l).into_owned())
            .collect();
        for (name, c) in crate::tree_probe::long_contents() {
            // An empty topic or login shows no second line.
            let ordinary = &heights[usize::from(c.is_empty())];
            for ((e, widths), (narrow, wide)) in entries(&c).iter().zip(ordinary) {
                for &width in *widths {
                    let o = check(e, width);
                    let case = format!("{name} {:?} {} at {width}", e.kind, e.id);
                    let over: Vec<_> = o.overdrawn.iter().filter(|t| !join.contains(t)).collect();
                    assert!(over.is_empty(), "{case}: {over:?}");
                    assert_eq!(o.ink_beyond, 0, "{case}");
                    let h = o.node.size().height;
                    let one_line = if width < 800.0 { *narrow } else { *wide };
                    assert!(
                        (h - one_line).abs() < 0.5,
                        "{case}: {h} high, not {one_line}"
                    );
                }
            }
        }
    }

    /// `s3-*.png` (a long topic) and `s13-*.png` (a long joined title).
    pub(crate) fn overflow_shot(dir: &std::path::Path) {
        let fx = ViewFx::new("J");
        let ctx = fx.ctx();
        let d = Directory::new();
        let long = crate::tree_probe::long_contents();
        let latin = long[0].1.as_str();
        for (file, e) in [
            ("s3-ordinary.png", channel("N", "dev", "Backend talk")),
            ("s3-long.png", channel("N", "dev", latin)),
            (
                "s13-ordinary.png",
                channel("J", "dev-backend", "Hello topic"),
            ),
            ("s13-long.png", channel("J", latin, "Hello topic")),
        ] {
            crate::tree_probe::shoot(d.row_view(&e, &ctx), 520.0, 70.0, dir, file);
        }
    }
}
