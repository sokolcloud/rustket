//! Contact history (`docs/omnichannel.md` §10): the contact's closed chats
//! (`omnichannel/contacts.history`), and one past chat read-only with search
//! (`livechat/{rid}/messages`, oldest first).

use crate::i18n::t;
use iced::widget::{Column, column, container, row, scrollable};
use iced::{Alignment, Element, Length, Task};
use rocketchat::models::{Message as RcMessage, Paginated, Room};
use rocketchat::rest::LivechatPage;
use rustket_ui::icon::{self, Icon};
use rustket_ui::style;
use rustket_ui::theme::{
    SPACE_1, SPACE_2, SPACE_3, TEXT_BODY, TEXT_CAPTION, TEXT_SMALL, font_semibold,
};
use rustket_ui::widget::{ChipKind, chip, divider, ellipsis, shown_name, text, text::is_blank};

use super::PanelKind;
use super::info::source_icon;
use crate::error::Res;
use crate::room::panel::common::{self, list_row, load_more, search_field};
use crate::room::render::{RenderMsg, RenderState};
use crate::room::{Action, Effect, UpdateCtx, ViewCtx, panel};

const PAGE: u64 = 25;

#[derive(Debug, Clone)]
pub enum Msg {
    Chats(u64, Res<Paginated<Room>>),
    Messages(u64, Res<Paginated<RcMessage>>),
    More,
    Query(String),
    Search(u64),
    Retry,
    Open(String),
    Render(RenderMsg),
}

enum Mode {
    List,
    Chat(String),
}

pub struct HistoryPanel {
    mode: Mode,
    chats: Vec<Room>,
    messages: Vec<RcMessage>,
    total: u64,
    /// Offset of the next page: past every element the server sent,
    /// refused and unparsable ones included.
    next: u64,
    loading: bool,
    error: Option<String>,
    query: String,
    seq: u64,
    /// How far the long messages are expanded.
    render: RenderState,
}

/// The text of the system message `m`, cut like that of a room's row.
fn system_line(m: &RcMessage) -> String {
    crate::room::render::system::cut(
        crate::omnichannel::system::text(m, &rust_i18n::locale()).unwrap_or_else(|| m.msg.clone()),
    )
}

impl HistoryPanel {
    fn new(mode: Mode) -> Self {
        Self {
            mode,
            chats: Vec::new(),
            messages: Vec::new(),
            total: 0,
            next: 0,
            loading: false,
            error: None,
            query: String::new(),
            seq: 0,
            render: RenderState::reading(),
        }
    }

    pub fn list() -> Self {
        Self::new(Mode::List)
    }

    pub fn chat(rid: &str) -> Self {
        Self::new(Mode::Chat(rid.to_owned()))
    }

    fn len(&self) -> u64 {
        match self.mode {
            Mode::List => self.chats.len() as u64,
            Mode::Chat(_) => self.messages.len() as u64,
        }
    }

    /// A page that started at [`Self::next`] arrived.
    fn paged(&mut self, total: u64, raw_len: usize) {
        self.total = total;
        self.next += raw_len as u64;
    }

    /// The offset of the next page, when there is one.
    fn more(&self) -> Option<u64> {
        (self.next < self.total).then_some(self.next)
    }

    fn load(&mut self, ctx: &UpdateCtx<'_>, offset: u64) -> Task<Msg> {
        self.loading = true;
        self.error = None;
        self.next = offset;
        self.seq += 1;
        let seq = self.seq;
        let page = LivechatPage::new(offset, PAGE);
        match &self.mode {
            Mode::List => {
                let Some(cid) = ctx
                    .workspace
                    .room(ctx.rid)
                    .and_then(|e| e.room.as_ref())
                    .and_then(|r| r.contact_id.clone())
                else {
                    self.loading = false;
                    return Task::none();
                };
                ctx.rest_task(
                    move |rest| async move { rest.omnichannel_contact_history(&cid, None, page).await },
                    move |r| Msg::Chats(seq, r),
                )
            }
            Mode::Chat(rid) => {
                let rid = rid.clone();
                let q = Some(self.query.trim().to_owned()).filter(|q| !q.is_empty());
                ctx.rest_task(
                    move |rest| async move {
                        rest.livechat_room_messages(&rid, q.as_deref(), page, true)
                            .await
                    },
                    move |r| Msg::Messages(seq, r),
                )
            }
        }
    }

    pub fn activate(&mut self, ctx: &mut UpdateCtx<'_>) -> Action<Msg> {
        Action::task(self.load(ctx, 0))
    }

    pub fn update(&mut self, msg: Msg, ctx: &mut UpdateCtx<'_>) -> Action<Msg> {
        match msg {
            Msg::Chats(seq, r) if seq == self.seq => {
                self.loading = false;
                match r {
                    Ok(p) => {
                        self.paged(p.total, p.raw_len);
                        self.chats.extend(p.items);
                    }
                    Err(f) => self.error = Some(crate::omnichannel::error_text(&f)),
                }
            }
            Msg::Messages(seq, r) if seq == self.seq => {
                self.loading = false;
                match r {
                    Ok(p) => {
                        self.paged(p.total, p.raw_len);
                        self.messages.extend(p.items);
                    }
                    Err(f) => self.error = Some(crate::omnichannel::error_text(&f)),
                }
            }
            Msg::Chats(..) | Msg::Messages(..) => {}
            Msg::More if !self.loading => {
                if let Some(offset) = self.more() {
                    return Action::task(self.load(ctx, offset));
                }
            }
            Msg::More => {}
            Msg::Query(q) => {
                self.query = q;
                self.seq += 1;
                return Action::task(panel::debounce(Msg::Search(self.seq)));
            }
            Msg::Search(seq) if seq == self.seq => {
                self.messages.clear();
                return Action::task(self.load(ctx, 0));
            }
            Msg::Search(_) => {}
            Msg::Retry => {
                self.chats.clear();
                self.messages.clear();
                return Action::task(self.load(ctx, 0));
            }
            Msg::Open(rid) => {
                return Action::effect(Effect::OpenPanel(panel::Kind::Omnichannel(
                    PanelKind::ContactHistoryChat(rid),
                )));
            }
            Msg::Render(RenderMsg::OpenUrl(u)) => {
                return Action::effect(Effect::OpenUrl(u.to_string()));
            }
            Msg::Render(m @ (RenderMsg::ShowMore(..) | RenderMsg::ToggleExpanded(..))) => {
                self.render.handle(&m);
            }
            Msg::Render(_) => {}
        }
        Action::none()
    }

    fn chat_row<'a>(&self, r: &'a Room, ctx: &ViewCtx<'a>) -> Element<'a, Msg> {
        let src = r.omnichannel_source().map(|s| s.kind).unwrap_or_default();
        let when = r.closed_at.or(r.ts);
        let agent = r
            .served_by_agent()
            .and_then(|s| s.username)
            .map(|u| format!("@{u}"))
            .unwrap_or_default();
        let mut meta = row![
            text(common::time_label(when, ctx))
                .size(TEXT_CAPTION)
                .style(style::text_secondary),
            text(agent).size(TEXT_CAPTION).style(style::text_secondary),
            text(crate::teams::count_text(
                "omnichannel.messages_count",
                r.msgs.unwrap_or(0),
            ))
            .size(TEXT_CAPTION)
            .style(style::text_secondary),
        ]
        .spacing(SPACE_2);
        for tag in r.tags.iter().flatten().take(3) {
            meta = meta.push(chip(tag.clone(), ChipKind::Neutral));
        }
        // Tags that do not fit go to a second line.
        let meta = meta.wrap().vertical_spacing(SPACE_1);
        let name = r.fname.clone().unwrap_or_default();
        list_row(
            row![
                icon::sized(source_icon(src), 16.0).style(style::text_secondary),
                column![ellipsis(name).size(TEXT_BODY).font(font_semibold()), meta]
                    .spacing(SPACE_1)
                    .width(Length::Fill),
            ]
            .spacing(SPACE_3)
            .align_y(Alignment::Center),
            Some(Msg::Open(r.id.clone())),
        )
    }

    fn message_row<'a>(
        &'a self,
        m: &'a RcMessage,
        ctx: &ViewCtx<'a>,
        common: &crate::room::timeline::list::Common,
    ) -> Element<'a, Msg> {
        let author = m
            .alias
            .clone()
            .filter(|a| !is_blank(a))
            .or_else(|| m.u.name.clone().filter(|n| !is_blank(n)))
            .or_else(|| m.u.username.clone())
            .unwrap_or_default();
        let body: Element<'a, Msg> = if m.is_system() {
            text(system_line(m))
                .size(TEXT_SMALL)
                .style(style::text_secondary)
                .into()
        } else {
            // Built again only when what it shows changes, not per view pass.
            let key = common.body_key(ctx, m, self.render.key(&m.id));
            let rc = crate::room::render::reading(ctx, &self.render);
            iced::widget::lazy(key, move |_| {
                crate::room::render::message_body_with(m, &rc).map(Msg::Render)
            })
            .into()
        };
        container(
            column![
                row![
                    text(shown_name(&author).into_owned())
                        .size(TEXT_SMALL)
                        .font(font_semibold()),
                    text(common::time_label(m.ts, ctx))
                        .size(TEXT_CAPTION)
                        .style(style::text_hint),
                ]
                .spacing(SPACE_2)
                .align_y(Alignment::Center),
                body,
            ]
            .spacing(2),
        )
        .padding([SPACE_2, SPACE_3])
        .width(Length::Fill)
        .into()
    }

    pub fn view<'a>(&'a self, ctx: &ViewCtx<'a>) -> Element<'a, Msg> {
        let mut list: Column<'a, Msg> = column![].spacing(0);
        let empty = self.len() == 0;
        if let (Some(e), true) = (&self.error, empty) {
            return common::error_state(e, Msg::Retry);
        }
        match &self.mode {
            Mode::List => {
                if empty && !self.loading {
                    return common::empty(Icon::History, t!("omnichannel.no_history").into_owned());
                }
                for r in &self.chats {
                    list = list.push(self.chat_row(r, ctx));
                }
            }
            Mode::Chat(_) => {
                let common = crate::room::timeline::list::Common::new(ctx, ctx.rid);
                for m in self
                    .messages
                    .iter()
                    .filter(|m| !crate::omnichannel::system::hidden(m))
                {
                    list = list.push(self.message_row(m, ctx, &common));
                }
                if empty && !self.loading {
                    list = list.push(common::empty(
                        Icon::MessageSquare,
                        t!("omnichannel.no_messages").into_owned(),
                    ));
                }
            }
        }
        list = list.push(load_more(self.loading, self.more().is_some(), Msg::More));
        let scroll = scrollable(list)
            .height(Length::Fill)
            .style(style::scrollable);
        match &self.mode {
            Mode::List => scroll.into(),
            Mode::Chat(_) => column![
                container(search_field(
                    &self.query,
                    t!("omnichannel.search_messages").into_owned(),
                    Msg::Query
                ))
                .padding(SPACE_3),
                divider(),
                scroll,
            ]
            .height(Length::Fill)
            .into(),
        }
    }
}

#[cfg(test)]
pub(crate) use tests::overflow_shot;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::images::Images;
    use crate::tree_probe::{bounds_at, click_text, long_contents, overflow, shoot, texts};
    use rocketchat::ServerUrl;
    use rustket_core::config::UiPrefs;
    use rustket_core::{ServerId, Workspace};

    struct Fx {
        sid: ServerId,
        url: ServerUrl,
        ws: Workspace,
        images: Images,
        prefs: UiPrefs,
    }

    impl Fx {
        fn new() -> Self {
            Self {
                sid: ServerId("s".into()),
                url: ServerUrl::parse("http://localhost:3000").unwrap(),
                ws: Workspace::new(),
                images: Images::new(None),
                prefs: UiPrefs::default(),
            }
        }

        fn ctx(&self) -> ViewCtx<'_> {
            ViewCtx {
                server_id: &self.sid,
                server: &self.url,
                rid: "R1",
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

    fn chat(tags: [&str; 3]) -> Room {
        serde_json::from_value(serde_json::json!({
            "_id": "L1", "t": "l", "fname": "Visitor", "tags": tags,
            "servedBy": {"_id": "a", "username": "m.shalenko"},
            "msgs": 12, "ts": "2026-11-07T21:48:45.593Z"
        }))
        .unwrap()
    }

    /// The next page starts past every message the server sent, refused
    /// ones (too large to load) included.
    #[test]
    fn pages_pass_refused_messages() {
        let mut panel = HistoryPanel::chat("R1");
        panel.messages.push(RcMessage::default());
        panel.paged(10, 3);
        assert_eq!(panel.more(), Some(3));
        panel.paged(10, 7);
        assert_eq!(panel.more(), None);
    }

    /// A long text of a system message is cut as in a room, also when it is
    /// not one of omnichannel's.
    #[test]
    fn system_lines_are_cut() {
        for t in ["livechat-close", "room_changed_topic"] {
            let m = |text: String| RcMessage {
                t: Some(t.into()),
                msg: text,
                ..RcMessage::default()
            };
            assert_eq!(system_line(&m("c".repeat(1 << 16))).chars().count(), 1_000);
            assert!(system_line(&m("solved".into())).contains("solved"));
        }
    }

    /// A message of more than a row shows is read to its end: its "Show more"
    /// works although nothing else in it does.
    #[test]
    fn long_messages_expand() {
        use crate::room::render::fold::EXPAND_BODY;
        rust_i18n::set_locale("en");
        let fx = Fx::new();
        let cells: Vec<_> = (1..=60)
            .map(|i| {
                serde_json::json!({"type": "TABLE_CELL",
                    "value": [{"type": "PLAIN_TEXT", "value": format!("c{i}")}]})
            })
            .collect();
        let m: RcMessage = serde_json::from_value(serde_json::json!({
            "_id": "m", "rid": "R1", "msg": "x", "u": {"_id": "u"},
            "md": [{"type": "TABLE", "value": {"header": cells, "rows": []}}],
        }))
        .unwrap();
        let mut panel = HistoryPanel::chat("R1");
        let ctx = fx.ctx();
        let common = crate::room::timeline::list::Common::new(&ctx, "R1");
        let last = |panel: &HistoryPanel| {
            texts(panel.message_row(&m, &ctx, &common))
                .iter()
                .any(|l| l == "c60")
        };
        assert!(!last(&panel));
        let sent = click_text(panel.message_row(&m, &ctx, &common), "Show more").unwrap();
        let [Msg::Render(more @ RenderMsg::ShowMore(_, EXPAND_BODY))] = &sent[..] else {
            panic!("{sent:?}");
        };
        panel.render.handle(more);
        assert!(last(&panel));
    }

    // Tags from the server ran over one another and past the panel; short
    // tags that do not fit next to each other must not shrink to an empty
    // pill.
    #[test]
    fn chat_row_keeps_tags_inside() {
        let fx = Fx::new();
        let ctx = fx.ctx();
        let panel = HistoryPanel::list();
        let tags = ["vip", "billing", "eu"];
        let r = chat(tags);
        for width in [300.0, 360.0] {
            let o = overflow(panel.chat_row(&r, &ctx), width, 200.0);
            for (i, tag) in tags.iter().enumerate() {
                let alone = overflow(chip::<Msg>(*tag, ChipKind::Neutral), 400.0, 50.0)
                    .node
                    .size()
                    .width;
                let got = bounds_at(&o.node, &[0, 1, 1, 3 + i]).map_or(0.0, |b| b.width);
                assert!(got >= alone - 0.5, "{tag} at {width}: {got} of {alone}");
            }
        }
        for (name, c) in long_contents() {
            let r = chat([&c, &c, &c]);
            for width in [300.0, 360.0] {
                let o = overflow(panel.chat_row(&r, &ctx), width, 200.0);
                assert!(
                    o.overdrawn.is_empty(),
                    "{name} at {width}: {:?}",
                    o.overdrawn
                );
                assert_eq!(o.ink_beyond, 0, "{name} at {width}");
            }
        }
    }

    /// `s10b-ordinary.png` and `s10b-long.png` for the overflow pictures.
    pub(crate) fn overflow_shot(dir: &std::path::Path) {
        let fx = Fx::new();
        let ctx = fx.ctx();
        let panel = HistoryPanel::list();
        let latin = long_contents()[0].1.clone();
        for (file, r) in [
            ("s10b-ordinary.png", chat(["vip", "billing", "eu"])),
            ("s10b-long.png", chat([&latin, &latin, &latin])),
        ] {
            shoot(panel.chat_row(&r, &ctx), 360.0, 120.0, dir, file);
        }
    }
}
