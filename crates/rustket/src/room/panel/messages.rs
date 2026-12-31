//! Message lists: threads (with filters), pinned, starred, mentions and the
//! room search. Bodies go through the shared message renderer.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use crate::i18n::t;
use iced::widget::{column, container, mouse_area, row, scrollable};
use iced::{Alignment, Element, Length, Task};
use rocketchat::models::md::{Block, Inline};
use rocketchat::models::{Message as RcMessage, MessageAttachment, Paginated, RoomType};
use rustket_core::e2e::memory::Why;
use rustket_core::room_list::{self, PreviewKind};
use rustket_core::thread_index::follows;
use rustket_core::workspace::{Changes, Workspace};
use rustket_ui::icon::{self, Icon};
use rustket_ui::style;
use rustket_ui::theme::{
    SPACE_1, SPACE_2, SPACE_3, SPACE_4, TEXT_BODY, TEXT_CAPTION, font_semibold,
};
use rustket_ui::widget::{
    AvatarShape, BadgePlace, TooltipPosition, avatar, clamp, divider, dot_in, ellipsis,
    icon_button_with, text, tooltip,
};

use super::api::{self, MessageList, ThreadFilter};
use super::common;
use super::paged::{LoadState, PageReq, Paged};
use super::{Kind, debounce};
use crate::e2e::markdown::parse_start;
use crate::e2e::outgoing::{SearchBlock, room_search_block};
use crate::e2e::room::Searched;
use crate::error::Res;
use crate::room::render::char_prefix;
use crate::room::timeline::pictures::{self, Row};
use crate::room::timeline::{Viewer, ViewerMsg};
use crate::room::{Action, Effect, UpdateCtx, ViewCtx};

/// Translated action text of a system message (the sidebar's preview keys).
pub fn system_text(ws: &Workspace, m: &RcMessage, use_real: bool) -> String {
    let p = room_list::preview(ws, m, RoomType::Channel, false, use_real);
    let arg = p.text.unwrap_or_default();
    let s = t!(
        p.i18n_key.as_str(),
        text = rustket_ui::widget::shown_name(&arg)
    )
    .into_owned();
    if s.ends_with(p.i18n_key.as_str()) {
        t!("preview.system.generic").into_owned()
    } else {
        s
    }
}

/// Lines of the root message a Threads panel item shows, as in Rocket.Chat.
const THREAD_PREVIEW_LINES: usize = 2;

/// Characters kept of a thread root in the Threads panel (the view shows two
/// lines of it).
const THREAD_PREVIEW_MAX_CHARS: usize = 400;

/// Characters of a root read to tell whether it has a text, as the sidebar's
/// preview reads them.
const TEXT_SOURCE_CHARS: usize = 8192;

/// Plain-text preview of a thread root for the Threads panel: the root's text
/// (see [`thread_preview_text`]), else the sidebar's label for what it
/// carries ("Image: shot.png", "Attachment: quoted text", "Encrypted
/// message", …), else "Message".
fn thread_preview(ws: &Workspace, m: &RcMessage, use_real: bool, clock_24h: bool) -> String {
    if m.is_system() {
        return system_text(ws, m, use_real);
    }
    // The sidebar's label of a root that is not plain text.
    let label = |m: &RcMessage| {
        let mut p = room_list::preview(ws, m, RoomType::Direct, false, use_real);
        p.own = false;
        p.author = None;
        (p.kind != PreviewKind::Text).then(|| (p.kind, crate::workspace::sidebar::preview_text(&p)))
    };
    // A quote-only root has no text for the sidebar either: its label is made
    // below, from the flattened quote.
    let blank = || m.plain_text_prefix(TEXT_SOURCE_CHARS).trim().is_empty();
    if let Some((kind, l)) = label(m)
        && (kind == PreviewKind::Encrypted || blank())
    {
        return l;
    }
    thread_preview_text(m, clock_24h).unwrap_or_else(|| {
        // Only quote permalinks in the text (a quote reply or a forward
        // without a comment): label what the attachments carry.
        // The label names the first attachment by its title, else its text:
        // that text is the quoted message's raw markdown, so flatten it the
        // same way (spoilers masked, markers dropped).
        let bare = RcMessage {
            u: m.u.clone(),
            file: m.file.clone(),
            files: m
                .files
                .as_ref()
                .map(|f| f.iter().take(1).cloned().collect()),
            attachments: m
                .attachments
                .as_ref()
                .and_then(|l| l.first())
                .map(|a| vec![label_source(a, clock_24h)]),
            ..RcMessage::default()
        };
        label(&bare).map_or_else(|| t!("preview.text").into_owned(), |(_, l)| l)
    })
}

/// What the sidebar's label reads of a message's first attachment `a`, its
/// text flattened when it has no title.
fn label_source(a: &MessageAttachment, clock_24h: bool) -> MessageAttachment {
    let start = |s: &Option<String>| {
        s.as_deref()
            .map(|s| char_prefix(s, TEXT_SOURCE_CHARS).to_owned())
    };
    // Only whether there is one is asked.
    let is = |s: &Option<String>| s.as_ref().map(|_| String::new());
    let quotes = a.attachments.as_deref().unwrap_or_default();
    MessageAttachment {
        title: start(&a.title),
        text: match (&a.title, &a.text, &a.md) {
            (Some(_), _, _) | (_, None, _) => None,
            (None, Some(_), Some(md)) if !md.is_empty() => flatten(md, quotes, clock_24h),
            (None, Some(raw), _) => {
                flatten(&parse_start(raw, TEXT_SOURCE_CHARS), quotes, clock_24h)
            }
        },
        description: start(&a.description),
        image_url: is(&a.image_url),
        video_url: is(&a.video_url),
        audio_url: is(&a.audio_url),
        ..MessageAttachment::default()
    }
}

/// One-line plain text of a thread root for the Threads panel, like the root
/// Rocket.Chat clamps to two lines there: mentions, emoji, links and inline
/// code as text, timestamps formatted, spoilers masked as "•••", code blocks,
/// quotes, lists and tables flattened into the same line, the blank-label
/// permalinks of quoted messages dropped, whitespace collapsed, at most
/// [`THREAD_PREVIEW_MAX_CHARS`] characters ending in "…". A root without
/// `md` is parsed from `msg`. `None` when nothing is left (an
/// attachment-only, quote-only or empty root, which the caller labels).
fn thread_preview_text(m: &RcMessage, clock_24h: bool) -> Option<String> {
    let quotes = m.attachments.as_deref().unwrap_or_default();
    match &m.md {
        Some(md) if !md.is_empty() => flatten(md, quotes, clock_24h),
        _ => flatten(&parse_start(&m.msg, TEXT_SOURCE_CHARS), quotes, clock_24h),
    }
}

/// [`thread_preview_text`] of an `md` tree whose message carries the
/// attachments `quotes` (their permalinks are dropped).
fn flatten(md: &[Block], quotes: &[MessageAttachment], clock_24h: bool) -> Option<String> {
    let mut w = Walk::new(quotes, clock_24h);
    w.each(md, Walk::block);
    w.finish()
}

/// The walk of [`flatten`]: it ends once it has one character more than it
/// shows, or has read [`TEXT_SOURCE_CHARS`] characters and nodes.
struct Walk<'a> {
    quotes: &'a [MessageAttachment],
    /// The permalinks of `quotes`, once one is asked for.
    links: OnceCell<HashSet<&'a str>>,
    clock_24h: bool,
    /// The text so far, on one line.
    out: String,
    /// Characters of `out`.
    len: usize,
    /// Whitespace was read since the last character of `out`.
    space: bool,
    /// Characters and nodes it may still read.
    left: usize,
}

impl<'a> Walk<'a> {
    fn new(quotes: &'a [MessageAttachment], clock_24h: bool) -> Self {
        Self {
            quotes,
            links: OnceCell::new(),
            clock_24h,
            out: String::new(),
            len: 0,
            space: false,
            left: TEXT_SOURCE_CHARS,
        }
    }

    fn done(&self) -> bool {
        self.left == 0 || self.len > THREAD_PREVIEW_MAX_CHARS
    }

    /// The text, `None` when there is none.
    fn finish(mut self) -> Option<String> {
        if self.len > THREAD_PREVIEW_MAX_CHARS {
            let kept = char_prefix(&self.out, THREAD_PREVIEW_MAX_CHARS - 1);
            self.out.truncate(kept.trim_end().len());
            self.out.push('…');
        }
        (!self.out.is_empty()).then_some(self.out)
    }

    /// Reads `s`, whitespace runs as one space.
    fn text(&mut self, s: &str) {
        for c in s.chars() {
            if self.done() {
                return;
            }
            self.left -= 1;
            if c.is_whitespace() {
                self.space = !self.out.is_empty();
                continue;
            }
            if std::mem::take(&mut self.space) {
                self.out.push(' ');
                self.len += 1;
            }
            self.out.push(c);
            self.len += 1;
        }
    }

    /// `read` of each of `items` until the walk is done.
    fn each<T>(&mut self, items: &[T], mut read: impl FnMut(&mut Self, &T)) {
        for x in items {
            if self.done() {
                return;
            }
            self.left -= 1;
            read(self, x);
        }
    }

    fn line(&mut self, v: &[Inline]) {
        self.each(v, Self::inline);
        self.text(" ");
    }

    fn block(&mut self, b: &Block) {
        match b {
            Block::Paragraph { value }
            | Block::BigEmoji { value }
            | Block::ListItem { value, .. }
            | Block::Heading { value, .. } => self.line(value),
            Block::Code { value, .. } => self.each(value, |w, l| {
                w.text(&l.value.value);
                w.text(" ");
            }),
            Block::SpoilerBlock { .. } => self.text("••• "),
            Block::Quote { value } | Block::Blockquote { value } => self.each(value, Self::block),
            Block::UnorderedList { value } | Block::OrderedList { value } => {
                self.each(value, |w, i| w.line(&i.value));
            }
            Block::Tasks { value } => self.each(value, |w, t| w.line(&t.value)),
            Block::Table { value, .. } => {
                self.each(&value.header, |w, c| w.line(&c.value));
                self.each(&value.rows, |w, r| {
                    w.each(&r.value, |w, c| w.line(&c.value))
                });
            }
            Block::Katex { value } => {
                self.text(value);
                self.text(" ");
            }
            Block::LineBreak | Block::HorizontalRule { .. } | Block::Unknown(_) => {}
        }
    }

    /// Emoji shortcodes become the Unicode emoji where Rocket.Chat has one
    /// (custom emoji stay `:name:`).
    fn inline(&mut self, i: &Inline) {
        match i {
            Inline::PlainText { value } | Inline::InlineKatex { value } => self.text(value),
            Inline::InlineCode { value } => self.text(&value.value),
            Inline::Bold { value } | Inline::Italic { value } | Inline::Strike { value } => {
                self.each(value, Self::inline);
            }
            Inline::Spoiler { .. } => self.text("•••"),
            Inline::Timestamp { value, .. } => {
                self.text(&crate::room::render::format_timestamp(
                    value,
                    self.clock_24h,
                ));
            }
            Inline::Link { value } => {
                let src = value.src.value.as_str();
                if !self.blank(value.label.as_slice()) {
                    self.each(value.label.as_slice(), Self::inline);
                } else if !self.quoted(src) {
                    self.text(src);
                }
            }
            Inline::Image { value } => self.each(value.label.as_slice(), Self::inline),
            Inline::MentionUser { value } => {
                self.text("@");
                self.text(&value.value);
            }
            Inline::MentionChannel { value } => {
                self.text("#");
                self.text(&value.value);
            }
            Inline::Emoji(e) => {
                let code = e
                    .short_code
                    .as_deref()
                    .or(e.value.as_ref().map(|v| v.value.as_str()));
                match (&e.unicode, code) {
                    (Some(u), _) => self.text(u),
                    (None, Some(code)) => match rustket_core::emoji::to_unicode(code) {
                        Some(u) => self.text(u),
                        None => {
                            self.text(":");
                            self.text(code.trim_matches(':'));
                            self.text(":");
                        }
                    },
                    (None, None) => {}
                }
            }
            Inline::Color { value } => {
                self.text(&format!("#{:02x}{:02x}{:02x}", value.r, value.g, value.b));
            }
            Inline::Unknown(_) => {}
        }
    }

    /// The `[ ](permalink)` Rocket.Chat puts in quote replies and forwards:
    /// a link without a label (the caller looks) to an attachment's
    /// `message_link`.
    fn quoted(&self, src: &str) -> bool {
        self.links
            .get_or_init(|| {
                self.quotes
                    .iter()
                    .filter_map(|a| a.message_link.as_deref())
                    .collect()
            })
            .contains(src)
    }

    /// Whether a link's label shows nothing, read up to its first character
    /// that is not whitespace (and no further than the walk may read).
    fn blank(&mut self, label: &[Inline]) -> bool {
        label.iter().all(|i| {
            self.left = self.left.saturating_sub(1);
            match i {
                Inline::PlainText { value } | Inline::InlineKatex { value } => self.empty(value),
                Inline::InlineCode { value } => self.empty(&value.value),
                Inline::Bold { value }
                | Inline::Italic { value }
                | Inline::Strike { value }
                | Inline::Spoiler { value } => self.blank(value),
                Inline::Link { value } => {
                    self.blank(value.label.as_slice()) && self.empty(&value.src.value)
                }
                Inline::Image { value } => self.blank(value.label.as_slice()),
                Inline::Emoji(e) => match (&e.unicode, &e.short_code) {
                    (Some(u), _) => self.empty(u),
                    (None, code) => code.is_none(),
                },
                Inline::Timestamp { value, .. } => self.empty(&value.timestamp),
                Inline::MentionUser { .. }
                | Inline::MentionChannel { .. }
                | Inline::Color { .. } => false,
                Inline::Unknown(_) => true,
            }
        })
    }

    fn empty(&mut self, s: &str) -> bool {
        for c in s.chars() {
            if self.left == 0 {
                break;
            }
            self.left -= 1;
            if !c.is_whitespace() {
                return false;
            }
        }
        true
    }
}

/// Follower avatars shown before "+N" in a Threads panel item.
const SHOWN_FOLLOWERS: usize = 2;

/// Size of a follower avatar in a Threads panel item.
const FOLLOWER_AVATAR: f32 = 16.0;

/// Size of the follow bell of a Threads panel item.
const BELL_SIZE: f32 = 28.0;

/// The "+N" after the shown follower avatars, if any are left.
fn more_followers(total: usize) -> Option<String> {
    (total > SHOWN_FOLLOWERS).then(|| format!("+{}", total - SHOWN_FOLLOWERS))
}

/// "N followers", the tooltip of the participants.
fn followers_tip(total: usize) -> String {
    t!(
        format!(
            "room_panel.followers_{}",
            crate::room::render::plural(total as u64)
        ),
        count = total
    )
    .into_owned()
}

/// Puts `me` into the thread's followers (`replies`) or takes it out.
fn set_following(m: &mut RcMessage, me: &str, on: bool) {
    let replies = m.replies.get_or_insert_with(Vec::new);
    replies.retain(|u| u != me);
    if on {
        replies.push(me.to_owned());
    }
}

/// A follow or unfollow from the Threads panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Toggle {
    /// Following after the toggle.
    want: bool,
    /// The call is in flight.
    busy: bool,
    /// A server copy showed the new state: later copies are trusted.
    confirmed: bool,
}

/// Brings a server copy of a thread in line with a toggle of it: until a
/// copy shows the toggled state, copies are older than the toggle and get
/// its state.
fn settle(toggles: &mut HashMap<String, Toggle>, m: &mut RcMessage, me: Option<&str>) {
    let (Some(me), Some(t)) = (me, toggles.get_mut(&m.id)) else {
        return;
    };
    if follows(m, Some(me)) == t.want {
        t.confirmed = true;
        if !t.busy {
            toggles.remove(&m.id);
        }
    } else if !t.confirmed {
        set_following(m, me, t.want);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Threads,
    List(MessageList),
    Search,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Query(String),
    /// The person agreed to readable text in the room
    /// ([`crate::e2e::room::search_note`]).
    Agree,
    Search(u64),
    Filter(ThreadFilter),
    Page(PageReq, Res<Paginated<RcMessage>>),
    More,
    Retry,
    View(ViewerMsg),
    OpenThread(String),
    OpenUser(String),
    /// A result was clicked: show it in its thread or in the timeline.
    Show(String),
    /// The bell of a Threads panel item: follow or unfollow the thread.
    ToggleFollow(String),
    /// A follow (`true`) or unfollow call of the thread finished.
    Followed(String, bool, Res<()>),
}

pub struct Messages {
    mode: Mode,
    query: String,
    query_seq: u64,
    filter: ThreadFilter,
    list: Paged<RcMessage>,
    viewer: Viewer,
    /// Follow toggles of threads in the list, by id.
    toggles: HashMap<String, Toggle>,
    /// Usernames of the followers shown as avatars, by user id.
    names: HashMap<String, String>,
}

impl Messages {
    pub fn new(mode: Mode) -> Self {
        Self {
            mode,
            query: String::new(),
            query_seq: 0,
            filter: ThreadFilter::All,
            list: Paged::default(),
            viewer: Viewer::new(),
            toggles: HashMap::new(),
            names: HashMap::new(),
        }
    }

    /// Workspace changes: threads take the server's newer copies (replies,
    /// followers), keeping a follow toggle's state until the server shows
    /// it; encrypted results that were not decrypted yet are tried again
    /// (keys may have arrived; processed ones are skipped).
    /// A room that turned encrypted loses the words typed ([`Self::forget_words`]).
    pub fn on_changes(&mut self, changes: &Changes, ctx: &UpdateCtx<'_>) -> Action<Msg> {
        if self.mode == Mode::Threads && !changes.parents.is_empty() {
            let me = ctx.workspace.user_id();
            for m in &mut self.list.items {
                let Some(copy) = changes.parents.get(&m.id) else {
                    continue;
                };
                let older = matches!((copy.updated_at, m.updated_at), (Some(c), Some(o)) if c < o);
                if copy.rid != m.rid || older {
                    continue;
                }
                *m = copy.clone();
                settle(&mut self.toggles, m, me);
            }
            self.learn_names(ctx.workspace);
        }
        crate::e2e::shown::process_list(ctx.workspace, ctx.server, &mut self.list.items);
        let mut a = Action::task(self.forget_words(ctx));
        let gone = |id: &str| changes.deleted.get(id).is_some_and(|d| d.rid == ctx.rid);
        if changes.deleted.keys().any(|id| gone(id)) {
            // A thread stays in the list of the server while its first message
            // stands there as removed; its row is brought up to date above.
            let erased = |id: &str| changes.deleted.get(id).is_some_and(|d| d.erased);
            let threads = self.mode == Mode::Threads;
            let ids = changes.deleted.keys().map(String::as_str);
            let leaves = ids.filter(|id| gone(id) && (!threads || erased(id)));
            self.list.remove(|m| &m.id, &leaves.collect());
            self.viewer.note_deleted(gone);
            a = a.and(self.serve_viewer(ctx));
        }
        a
    }

    /// Why the server gets no words typed here: they would search the messages
    /// of an encrypted room (the core's [`room_search_block`]).
    fn search_block(&self, ws: &Workspace, rid: &str) -> Option<SearchBlock> {
        match self.mode {
            Mode::Search | Mode::Threads => room_search_block(ws, rid),
            Mode::List(_) => None,
        }
    }

    /// Once the room is not searched any more its field is gone, and the words
    /// with it: what they found goes too, nobody could tell what it is, and a
    /// thread list is loaded without them.
    fn forget_words(&mut self, ctx: &UpdateCtx<'_>) -> Task<Msg> {
        if self.query.is_empty() || self.search_block(ctx.workspace, ctx.rid).is_none() {
            return Task::none();
        }
        self.query.clear();
        // A search that waits for the typing pause is over.
        self.query_seq += 1;
        self.reload(ctx).task
    }

    /// Usernames of the shown followers that are not known yet, from me,
    /// presence, and the authors and mentions of the list and the loaded
    /// messages (avatars by username).
    fn learn_names(&mut self, ws: &Workspace) {
        let mut wanted: HashSet<&str> = self
            .list
            .items
            .iter()
            .flat_map(|m| m.replies.iter().flatten().take(SHOWN_FOLLOWERS))
            .map(String::as_str)
            .filter(|uid| !self.names.contains_key(*uid))
            .collect();
        if wanted.is_empty() {
            return;
        }
        let mut found = Vec::new();
        if let (Some(id), Some(name)) = (ws.user_id(), ws.username())
            && wanted.remove(id)
        {
            found.push((id.to_owned(), name.to_owned()));
        }
        wanted.retain(
            |uid| match ws.presence().get(uid).and_then(|p| p.username.as_ref()) {
                Some(name) => {
                    found.push(((*uid).to_owned(), name.clone()));
                    false
                }
                None => true,
            },
        );
        let messages = || self.list.items.iter().chain(ws.loaded_messages());
        let authors = messages().map(|m| (m.u.id.as_str(), m.u.username.as_deref()));
        let mentioned = messages()
            .flat_map(|m| m.mentions.iter().flatten())
            .map(|u| (u.id.as_str(), u.username.as_deref()));
        for (id, name) in authors.chain(mentioned) {
            if wanted.is_empty() {
                break;
            }
            if let Some(name) = name
                && wanted.remove(id)
            {
                found.push((id.to_owned(), name.to_owned()));
            }
        }
        self.names.extend(found);
    }

    /// Whether [`Self::overlay`] shows something.
    pub fn has_overlay(&self) -> bool {
        self.viewer.image_open()
    }

    /// The image lightbox, if open, and the message that closes it.
    pub fn overlay<'a>(&'a self, ctx: &ViewCtx<'a>) -> Option<(Element<'a, Msg>, Msg)> {
        self.viewer
            .overlay(ctx)
            .map(|e| (e.map(Msg::View), Msg::View(ViewerMsg::CloseImage)))
    }

    pub fn activate(&mut self, ctx: &mut UpdateCtx<'_>) -> Action<Msg> {
        self.reload(ctx)
    }

    fn reload(&mut self, ctx: &UpdateCtx<'_>) -> Action<Msg> {
        if self.mode == Mode::Search && self.query.trim().is_empty() {
            self.list.clear();
            return Action::none();
        }
        let req = self.list.reset();
        self.fetch(req, ctx)
    }

    fn fetch(&self, req: PageReq, ctx: &UpdateCtx<'_>) -> Action<Msg> {
        let rid = ctx.rid.to_owned();
        let blocked = self.search_block(ctx.workspace, ctx.rid).is_some();
        let q = if blocked {
            String::new()
        } else {
            self.query.clone()
        };
        let map = move |r| Msg::Page(req, r);
        let (offset, count) = self.list.span(req);
        let task = match self.mode {
            Mode::Threads => {
                let f = self.filter;
                ctx.rest_task(
                    move |rest| api::threads(rest, rid, f, q, offset, count),
                    map,
                )
            }
            Mode::List(which) => ctx.rest_task(
                move |rest| api::message_list(rest, rid, which, offset, count),
                map,
            ),
            Mode::Search if blocked => return Action::none(),
            Mode::Search => {
                ctx.rest_task(move |rest| api::search(rest, rid, q, offset, count), map)
            }
        };
        Action::task(task)
    }

    pub fn update(&mut self, msg: Msg, ctx: &mut UpdateCtx<'_>) -> Action<Msg> {
        let forgotten = self.forget_words(ctx);
        let a = self.handle(msg, ctx);
        let viewer = self.serve_viewer(ctx);
        Action::task(forgotten).and(a).and(viewer)
    }

    /// Tells the open lightbox which pictures the list has, takes it off a
    /// deleted one and loads the next page when it asks for one.
    fn serve_viewer(&mut self, ctx: &UpdateCtx<'_>) -> Action<Msg> {
        let asked = self.load_for_viewer(ctx);
        if self.viewer.goes_along() && self.list.loaded {
            let mut messages: Vec<&RcMessage> = self.list.items.iter().rev().collect();
            messages.sort_by_key(|m| m.ts.map(|t| t.timestamp_millis()));
            let shown = &self.viewer.render;
            let row = Row {
                pictures: pictures::of_messages(messages, ctx.server, shown, |_| false),
                older: self.list.older(),
                ..Row::default()
            };
            self.viewer.follow(row, ctx);
        }
        let left = self.viewer.leave_deleted(ctx);
        let task = Task::batch([asked, self.load_for_viewer(ctx)]);
        left.into_iter().fold(Action::task(task), Action::with)
    }

    fn load_for_viewer(&mut self, ctx: &UpdateCtx<'_>) -> Task<Msg> {
        if !self.viewer.take_page() {
            return Task::none();
        }
        let more = self.list.begin_more();
        more.map_or_else(Task::none, |req| self.fetch(req, ctx).task)
    }

    fn handle(&mut self, msg: Msg, ctx: &mut UpdateCtx<'_>) -> Action<Msg> {
        match msg {
            Msg::Agree => {
                ctx.workspace.agree_to_readable(ctx.rid, Why::RoomOff);
                Action::none()
            }
            // The field was there when they were typed.
            Msg::Query(_) if self.search_block(ctx.workspace, ctx.rid).is_some() => Action::none(),
            Msg::Query(q) => {
                self.query = q;
                self.query_seq += 1;
                Action::task(debounce(Msg::Search(self.query_seq)))
            }
            Msg::Search(seq) if seq == self.query_seq => self.reload(ctx),
            Msg::Search(_) => Action::none(),
            Msg::Filter(f) => {
                self.filter = f;
                self.reload(ctx)
            }
            Msg::Page(req, r) => {
                // Encrypted results are decrypted before they are shown.
                let me = ctx.workspace.user_id();
                let toggles = &mut self.toggles;
                let r = r.map(|mut page| {
                    for m in &mut page.items {
                        settle(toggles, m, me);
                    }
                    crate::e2e::shown::process_list(ctx.workspace, ctx.server, &mut page.items);
                    page
                });
                let again = self.list.finish_new(req, r, |m| &m.id);
                if self.mode == Mode::Threads {
                    self.learn_names(ctx.workspace);
                }
                again.map_or_else(Action::none, |req| self.fetch(req, ctx))
            }
            Msg::More => match self.list.begin_more() {
                Some(req) => self.fetch(req, ctx),
                None => Action::none(),
            },
            Msg::Retry => self.reload(ctx),
            Msg::View(m) => self.viewer.update(m, ctx).map(Msg::View),
            Msg::Show(id) => match self.list.items.iter().find(|m| m.id == id) {
                Some(m) if self.mode == Mode::Threads => {
                    Action::effect(Effect::OpenPanel(Kind::Thread(m.id.clone())))
                }
                Some(m) => Action::effect(Effect::ShowMessage(Box::new(m.clone()))),
                None => Action::none(),
            },
            Msg::OpenThread(tmid) => Action::effect(Effect::OpenPanel(Kind::Thread(tmid))),
            Msg::OpenUser(u) => Action::effect(Effect::OpenPanel(Kind::UserInfo(u))),
            Msg::ToggleFollow(id) => {
                let busy = self.toggles.get(&id).is_some_and(|t| t.busy);
                let me = ctx.workspace.user_id();
                let (Some(me), Some(m), false) =
                    (me, self.list.items.iter_mut().find(|m| m.id == id), busy)
                else {
                    return Action::none();
                };
                let want = !follows(m, Some(me));
                set_following(m, me, want);
                self.toggles.insert(
                    id.clone(),
                    Toggle {
                        want,
                        busy: true,
                        confirmed: false,
                    },
                );
                self.learn_names(ctx.workspace);
                let tmid = id.clone();
                Action::task(ctx.rest_task(
                    move |rest| async move {
                        if want {
                            rest.follow_message(&tmid).await
                        } else {
                            rest.unfollow_message(&tmid).await
                        }
                    },
                    move |r| Msg::Followed(id, want, r),
                ))
            }
            Msg::Followed(id, want, r) => {
                let Some(t) = self.toggles.get_mut(&id) else {
                    return Action::none();
                };
                t.busy = false;
                match r {
                    Ok(()) => {
                        if t.confirmed {
                            self.toggles.remove(&id);
                        }
                        Action::none()
                    }
                    // A server copy already showed the new state: the call
                    // went through, only its answer was lost.
                    Err(_) if t.confirmed => {
                        self.toggles.remove(&id);
                        Action::none()
                    }
                    Err(e) => {
                        self.toggles.remove(&id);
                        if let Some(me) = ctx.workspace.user_id()
                            && let Some(m) = self.list.items.iter_mut().find(|m| m.id == id)
                        {
                            set_following(m, me, !want);
                        }
                        Action::effect(common::error_toast(
                            &t!("room_panel.thread_follow_failed"),
                            &e,
                        ))
                    }
                }
            }
        }
    }

    fn empty_text(&self) -> String {
        match self.mode {
            Mode::Threads => t!("room_panel.no_threads"),
            Mode::List(MessageList::Pinned) => t!("room_panel.no_pinned"),
            Mode::List(MessageList::Starred) => t!("room_panel.no_starred"),
            Mode::List(MessageList::Mentions) => t!("room_panel.no_mentions"),
            Mode::Search => t!("room_panel.no_results"),
        }
        .into_owned()
    }

    fn empty_icon(&self) -> Icon {
        match self.mode {
            Mode::Threads => Icon::MessageCircle,
            Mode::List(MessageList::Pinned) => Icon::Pin,
            Mode::List(MessageList::Starred) => Icon::Star,
            Mode::List(MessageList::Mentions) => Icon::AtSign,
            Mode::Search => Icon::Search,
        }
    }

    /// A compact line for system messages (topic changed, user joined, …),
    /// like the web's `SystemMessage` in these lists.
    fn system_row<'a>(&'a self, m: &'a RcMessage, ctx: &ViewCtx<'a>) -> Element<'a, Msg> {
        let ws = ctx.workspace;
        let use_real = common::use_real_names(ctx);
        let username = m.u.username.clone().unwrap_or_default();
        let name = common::user_display(ws, use_real, &username, m.u.name.as_deref());
        let line = row![
            icon::sized(Icon::Info, 13.0).style(style::text_hint),
            text(system_text(ws, m, use_real))
                .size(TEXT_CAPTION)
                .style(style::text_secondary)
                .width(Length::Fill),
            text(common::time_label(m.ts, ctx))
                .size(TEXT_CAPTION)
                .style(style::text_hint),
        ]
        .spacing(SPACE_2)
        .align_y(Alignment::Center);
        let line = column![
            mouse_area(text(name).size(TEXT_CAPTION).font(font_semibold()))
                .interaction(iced::mouse::Interaction::Pointer)
                .on_press(Msg::OpenUser(username)),
            line
        ]
        .spacing(2);
        container(line)
            .padding([SPACE_2, SPACE_4])
            .width(Length::Fill)
            .into()
    }

    /// A follower's avatar: by username when known (the picture or letter
    /// shared with the rest of the app); otherwise the `/avatar/uid/`
    /// picture, or a user icon while it loads or when the server only has
    /// a letter avatar for them (whose letter is not known here).
    fn follower_face<'a>(&self, uid: &str, ctx: &ViewCtx<'a>) -> Element<'a, Msg> {
        if let Some(username) = self.names.get(uid) {
            return common::user_avatar(ctx, username, username, FOLLOWER_AVATAR);
        }
        let src = ctx.images.avatar(
            ctx.server_id,
            ctx.server,
            &room_list::Avatar::UserId {
                uid: uid.to_owned(),
            },
            "",
        );
        if src.image.is_some() {
            return avatar(src, FOLLOWER_AVATAR, AvatarShape::Rounded).into();
        }
        container(icon::sized(Icon::User, FOLLOWER_AVATAR * 0.7).style(style::text_hint))
            .center(FOLLOWER_AVATAR)
            .style(|theme| {
                let t = rustket_ui::theme::tokens(theme);
                container::Style {
                    background: Some(t.border.into()),
                    border: iced::border::rounded(2),
                    ..container::Style::default()
                }
            })
            .into()
    }

    /// Followers (up to two avatars and "+N"), the replies and the last
    /// reply under a thread's preview, as in Rocket.Chat's thread list.
    fn thread_meta<'a>(&'a self, m: &RcMessage, ctx: &ViewCtx<'a>) -> Element<'a, Msg> {
        let mut foot = row![].spacing(SPACE_2).align_y(Alignment::Center);
        let followers = m.replies.as_deref().unwrap_or_default();
        if !followers.is_empty() {
            let total = followers.len();
            let mut shown = row![].spacing(2).align_y(Alignment::Center);
            for uid in followers.iter().take(SHOWN_FOLLOWERS) {
                shown = shown.push(self.follower_face(uid, ctx));
            }
            if let Some(more) = more_followers(total) {
                shown = shown.push(text(more).size(TEXT_CAPTION).style(style::text_hint));
            }
            foot = foot.push(tooltip(shown, followers_tip(total), TooltipPosition::Top));
        }
        foot = foot.push(
            row![
                icon::sized(Icon::MessageCircle, 13.0).style(style::text_link),
                text(t!("room_panel.replies", count = m.tcount.unwrap_or(0)).into_owned())
                    .size(TEXT_CAPTION)
                    .style(style::text_link),
            ]
            .spacing(SPACE_1)
            .align_y(Alignment::Center),
        );
        // Cut, not wrapped, in a narrow panel: the row stays one line.
        if let Some(tlm) = m.tlm {
            foot = foot.push(
                ellipsis(
                    t!(
                        "room_panel.last_reply",
                        time = common::time_label(Some(tlm), ctx)
                    )
                    .into_owned(),
                )
                .size(TEXT_CAPTION)
                .style(|t| style::text_hint(t).color),
            );
        }
        foot.into()
    }

    /// The right-hand column of a Threads panel item: the follow bell and,
    /// under it, the unread dot.
    fn thread_side<'a>(&'a self, m: &RcMessage, ctx: &ViewCtx<'a>) -> Element<'a, Msg> {
        let mut side = column![]
            .spacing(SPACE_2)
            .width(BELL_SIZE)
            .align_x(Alignment::Center);
        let me = ctx.workspace.user_id();
        if me.is_some() {
            let following = follows(m, me);
            // Pressable while a call is in flight too (`ToggleFollow`
            // ignores it): a click on the bell never opens the thread.
            side = side.push(icon_button_with(
                if following { Icon::Bell } else { Icon::BellOff },
                Some(Msg::ToggleFollow(m.id.clone())),
                if following {
                    t!("room_panel.thread_following").into_owned()
                } else {
                    t!("room_panel.thread_not_following").into_owned()
                },
                following,
                BELL_SIZE,
            ));
        }
        let unread = crate::room::timeline::parent_thread_kind(
            ctx.workspace.subscription(ctx.rid),
            &m.id,
            ctx.prefs.indicator_scheme,
        );
        if let Some(kind) = unread {
            let dot = dot_in(kind, 8.0, BadgePlace::Content);
            side = side.push(
                match crate::room::timeline::rc_thread_dot_tip(kind, ctx.prefs.indicator_scheme) {
                    Some(tip) => tooltip(dot, tip, TooltipPosition::Top),
                    None => dot,
                },
            );
        }
        side.into()
    }

    fn row<'a>(
        &'a self,
        m: &'a RcMessage,
        ctx: &ViewCtx<'a>,
        common: &crate::room::timeline::list::Common,
    ) -> Element<'a, Msg> {
        if m.is_system() {
            return self.system_row(m, ctx);
        }
        let ws = ctx.workspace;
        let use_real = common::use_real_names(ctx);
        let username = m.u.username.clone().unwrap_or_default();
        let name = m
            .alias
            .clone()
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| common::user_display(ws, use_real, &username, m.u.name.as_deref()));
        let unlocked = crate::e2e::view::open_lock(ws, ctx.rid, m)
            .then(|| rustket_ui::widget::open_lock(&t!("e2e.msg_not_encrypted")));
        let head = row![
            mouse_area(ellipsis(name.clone()).size(TEXT_BODY).font(font_semibold()))
                .interaction(iced::mouse::Interaction::Pointer)
                .on_press(Msg::OpenUser(username.clone())),
            text(common::time_label(m.ts, ctx))
                .size(TEXT_CAPTION)
                .style(style::text_hint),
        ]
        .push(unlocked)
        .spacing(SPACE_2)
        .align_y(Alignment::Center);
        let content = if self.mode == Mode::Threads {
            let preview = clamp(thread_preview(ws, m, use_real, ctx.prefs.clock_24h))
                .lines(THREAD_PREVIEW_LINES)
                .size(TEXT_BODY);
            column![head, preview, self.thread_meta(m, ctx)].spacing(2)
        } else {
            // Built again only when what it shows changes, not per view pass.
            let key = common.body_key(ctx, m, self.viewer.render.key(&m.id));
            let rc = self.viewer.rc(ctx);
            let body = iced::widget::lazy(key, move |_| {
                crate::room::render::message_body_with(m, &rc)
                    .map(ViewerMsg::Render)
                    .map(Msg::View)
            });
            column![head, body].spacing(2)
        };
        let mut line = row![
            common::user_avatar(ctx, &username, &name, 28.0),
            content.width(Length::Fill)
        ]
        .spacing(SPACE_3);
        if self.mode == Mode::Threads {
            line = line.push(self.thread_side(m, ctx));
        }
        let cell = container(line)
            .padding([SPACE_2, SPACE_4])
            .width(Length::Fill);
        let target = if self.mode == Mode::Threads {
            Msg::OpenThread(m.id.clone())
        } else {
            Msg::Show(m.id.clone())
        };
        // On click, not on press: a press in the body may start a text
        // selection, and links in it act on their own.
        rustket_ui::widget::selectable::click_area(cell, target)
    }

    pub fn view<'a>(&'a self, ctx: &ViewCtx<'a>) -> Element<'a, Msg> {
        let mut top = column![].spacing(SPACE_2).padding([SPACE_3, SPACE_4]);
        let blocked = self.search_block(ctx.workspace, ctx.rid);
        if let (Mode::Search, Some(why)) = (self.mode, blocked) {
            return container(crate::e2e::room::search_off(ctx, why, Msg::Agree))
                .padding(SPACE_4)
                .into();
        }
        match self.mode {
            Mode::Threads => {
                top = top
                    .push(match blocked {
                        Some(why) => {
                            crate::e2e::room::search_note(ctx, why, Searched::Texts, Msg::Agree)
                        }
                        None => common::search_field(
                            &self.query,
                            t!("room_panel.search_threads").into_owned(),
                            Msg::Query,
                        ),
                    })
                    .push(common::filter_pills(
                        &ThreadFilter::ALL.map(|f| {
                            (
                                f,
                                match f {
                                    ThreadFilter::All => t!("room_panel.all"),
                                    ThreadFilter::Following => t!("room_panel.following"),
                                    ThreadFilter::Unread => t!("room_panel.unread"),
                                }
                                .into_owned(),
                            )
                        }),
                        self.filter,
                        Msg::Filter,
                    ));
            }
            Mode::Search => {
                top = top.push(common::search_field(
                    &self.query,
                    t!("room_panel.search_placeholder").into_owned(),
                    Msg::Query,
                ));
            }
            Mode::List(_) => {}
        }
        let body: Element<'a, Msg> = match &self.list.state {
            LoadState::Loading => common::loading(),
            LoadState::Failed(e) if self.list.items.is_empty() => {
                common::error_state(e, Msg::Retry)
            }
            LoadState::Idle if self.mode == Mode::Search && !self.list.loaded => {
                common::empty(Icon::Search, t!("room_panel.search_hint").into_owned())
            }
            _ if self.list.loaded && self.list.items.is_empty() => {
                common::empty(self.empty_icon(), self.empty_text())
            }
            _ => {
                let mut col = column![].spacing(0);
                let common = crate::room::timeline::list::Common::new(ctx, ctx.rid);
                for (i, m) in self.list.items.iter().enumerate() {
                    if i > 0 {
                        col = col.push(container(divider()).padding([0.0, SPACE_4]));
                    }
                    col = col.push(self.row(m, ctx, &common));
                }
                col = col.push(common::load_more(
                    self.list.state == LoadState::LoadingMore,
                    self.list.has_more(),
                    Msg::More,
                ));
                scrollable(col)
                    .height(Length::Fill)
                    .style(style::scrollable)
                    .into()
            }
        };
        if matches!(self.mode, Mode::List(_)) {
            body
        } else {
            column![top, body].height(Length::Fill).into()
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn system_text_is_translated() {
        let ws = Workspace::new();
        let m: RcMessage = serde_json::from_value(serde_json::json!({
            "_id": "m", "rid": "r", "msg": "Release", "t": "room_changed_topic",
            "u": {"_id": "a", "username": "admin"}
        }))
        .unwrap();
        assert!(m.is_system());
        assert_eq!(system_text(&ws, &m, false), "Topic changed: Release");
        let m: RcMessage = serde_json::from_value(serde_json::json!({
            "_id": "m", "rid": "r", "msg": "", "t": "some-new-type",
            "u": {"_id": "a", "username": "admin"}
        }))
        .unwrap();
        assert_eq!(
            system_text(&ws, &m, false),
            t!("preview.system.generic").into_owned()
        );
        let m: RcMessage = serde_json::from_value(serde_json::json!({
            "_id": "m", "rid": "r", "msg": "", "t": "rm",
            "u": {"_id": "a", "username": "admin"}
        }))
        .unwrap();
        assert_eq!(system_text(&ws, &m, false), "Message removed");
        assert_eq!(thread_preview(&ws, &m, false, true), "Message removed");
    }

    fn root(v: serde_json::Value) -> RcMessage {
        let mut base = serde_json::json!({
            "_id": "T1", "rid": "R1", "msg": "", "ts": "2026-11-20T14:00:00.000Z",
            "u": {"_id": "b", "username": "bob"}, "tcount": 21,
            "tlm": "2026-11-20T14:48:00.000Z"
        });
        for (k, x) in v.as_object().unwrap() {
            base[k] = x.clone();
        }
        serde_json::from_value(base).unwrap()
    }

    #[test]
    fn thread_preview_labels_roots_without_text() {
        let ws = Workspace::new();
        let text = root(serde_json::json!({"msg": "Deploy\n\n**today**?"}));
        assert_eq!(thread_preview(&ws, &text, false, true), "Deploy today?");
        let image = root(serde_json::json!({
            "file": {"_id": "f", "name": "shot.png", "type": "image/png"},
            "files": [{"_id": "f", "name": "shot.png", "type": "image/png"}],
            "attachments": [{"title": "shot.png", "image_url": "/file-upload/f/shot.png"}]
        }));
        assert_eq!(thread_preview(&ws, &image, false, true), "Image: shot.png");
        let quote = root(serde_json::json!({
            "attachments": [{"text": "quoted text", "message_link": "http://chat.test/x"}]
        }));
        assert_eq!(
            thread_preview(&ws, &quote, false, true),
            "Attachment: quoted text"
        );
        assert_eq!(
            thread_preview(&ws, &root(serde_json::json!({})), false, true),
            "Message"
        );
        let encrypted = root(serde_json::json!({"t": "e2e", "msg": "AAAA", "e2e": "pending"}));
        assert_eq!(
            thread_preview(&ws, &encrypted, false, true),
            t!("preview.encrypted").into_owned()
        );
        // "You:" and author prefixes of the sidebar are not used here.
        let mut ws = Workspace::new();
        ws.apply_me(rocketchat::models::User {
            id: "b".into(),
            username: Some("bob".into()),
            ..Default::default()
        });
        assert_eq!(thread_preview(&ws, &image, false, true), "Image: shot.png");
    }

    const FORWARDED: &str =
        include_str!("../../../../rocketchat/tests/fixtures/message_forwarded.json");
    const SYNC: &str =
        include_str!("../../../../rocketchat/tests/fixtures/chat_sync_messages.json");

    /// Quote replies and forwards keep the quoted message's permalink in
    /// `msg` as `[ ](link)`: the preview drops it, as the timeline does.
    #[test]
    fn thread_preview_drops_quote_permalinks() {
        let ws = Workspace::new();
        let sync: serde_json::Value = serde_json::from_str(SYNC).unwrap();
        let quoting = sync["result"]["updated"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["_id"] == "TxqM7zbRF9puS6otS")
            .unwrap();
        let quoting: RcMessage = serde_json::from_value(quoting.clone()).unwrap();
        assert_eq!(thread_preview(&ws, &quoting, false, true), "quoting it");
        // The same text without `md` is parsed from `msg`.
        let mut raw = quoting.clone();
        raw.md = None;
        assert_eq!(thread_preview(&ws, &raw, false, true), "quoting it");
        // Nothing but permalinks: the attachment label, as in the sidebar.
        let forwarded: RcMessage = serde_json::from_str(FORWARDED).unwrap();
        assert_eq!(
            thread_preview(&ws, &forwarded, false, true),
            "Attachment: first forwarded"
        );
        // A blank-label link to elsewhere is not a quote and stays.
        let other = root(serde_json::json!({"msg": "[ ](https://example.com/x) see"}));
        assert_eq!(
            thread_preview(&ws, &other, false, true),
            "https://example.com/x see"
        );
    }

    /// A quote-only root is labelled from the quoted text: its spoilers stay
    /// masked and its markup is dropped, from `md` or from the raw text.
    #[test]
    fn thread_preview_masks_spoilers_in_quoted_text() {
        let ws = Workspace::new();
        let mut forwarded: RcMessage = serde_json::from_str(FORWARDED).unwrap();
        let a = &mut forwarded.attachments.as_mut().unwrap()[0];
        a.text = Some("**Answer:** ||the butler did it||".into());
        a.md = Some(
            serde_json::from_value(serde_json::json!([{"type": "PARAGRAPH", "value": [
                {"type": "BOLD", "value": [{"type": "PLAIN_TEXT", "value": "Answer:"}]},
                {"type": "PLAIN_TEXT", "value": " "},
                {"type": "SPOILER", "value": [
                    {"type": "PLAIN_TEXT", "value": "the butler did it"}
                ]}
            ]}]))
            .unwrap(),
        );
        assert_eq!(
            thread_preview(&ws, &forwarded, false, true),
            "Attachment: Answer: •••"
        );
        let a = &mut forwarded.attachments.as_mut().unwrap()[0];
        a.md = None;
        assert_eq!(
            thread_preview(&ws, &forwarded, false, true),
            "Attachment: Answer: •••"
        );
    }

    #[test]
    fn thread_preview_masks_spoilers_and_formats_timestamps() {
        let ws = Workspace::new();
        let spoiler = root(serde_json::json!({
            "msg": "Answer: ||the butler did it||",
            "md": [{"type": "PARAGRAPH", "value": [
                {"type": "PLAIN_TEXT", "value": "Answer: "},
                {"type": "SPOILER", "value": [{"type": "PLAIN_TEXT", "value": "the butler did it"}]}
            ]}]
        }));
        assert_eq!(thread_preview(&ws, &spoiler, false, true), "Answer: •••");
        let mut raw = spoiler.clone();
        raw.md = None;
        assert_eq!(thread_preview(&ws, &raw, false, true), "Answer: •••");
        let ts = root(serde_json::json!({"msg": "Freeze at <t:1767225600:f>"}));
        let p = thread_preview(&ws, &ts, false, true);
        assert!(p.starts_with("Freeze at "), "{p}");
        assert!(!p.contains("1767225600"), "{p}");
        assert!(p.contains("2026") || p.contains("2025"), "{p}");
    }

    #[test]
    fn thread_preview_flattens_markdown() {
        let m = root(serde_json::json!({
            "msg": "ignored when md is present",
            "md": [
                {"type": "HEADING", "level": 1, "value": [{"type": "PLAIN_TEXT", "value": "Release"}]},
                {"type": "PARAGRAPH", "value": [
                    {"type": "MENTION_USER", "value": {"type": "PLAIN_TEXT", "value": "bob"}},
                    {"type": "PLAIN_TEXT", "value": " see "},
                    {"type": "BOLD", "value": [{"type": "PLAIN_TEXT", "value": "this"}]},
                    {"type": "PLAIN_TEXT", "value": " "},
                    {"type": "EMOJI", "value": {"type": "PLAIN_TEXT", "value": "thumbsup"}, "shortCode": "thumbsup"},
                    {"type": "PLAIN_TEXT", "value": " "},
                    {"type": "EMOJI", "value": {"type": "PLAIN_TEXT", "value": "party_parrot"}, "shortCode": "party_parrot"},
                    {"type": "PLAIN_TEXT", "value": " "},
                    {"type": "EMOJI", "value": null, "unicode": "🎉"},
                    {"type": "PLAIN_TEXT", "value": " in "},
                    {"type": "MENTION_CHANNEL", "value": {"type": "PLAIN_TEXT", "value": "general"}},
                    {"type": "PLAIN_TEXT", "value": " "},
                    {"type": "LINK", "value": {"src": {"type": "PLAIN_TEXT", "value": "https://example.com"},
                     "label": [{"type": "PLAIN_TEXT", "value": "docs"}]}},
                    {"type": "PLAIN_TEXT", "value": " "},
                    {"type": "INLINE_CODE", "value": {"type": "PLAIN_TEXT", "value": "x = 1"}}
                ]},
                {"type": "CODE", "language": "rust", "value": [
                    {"type": "CODE_LINE", "value": {"type": "PLAIN_TEXT", "value": "fn main() {"}},
                    {"type": "CODE_LINE", "value": {"type": "PLAIN_TEXT", "value": "}"}}
                ]},
                {"type": "QUOTE", "value": [{"type": "PARAGRAPH", "value": [{"type": "PLAIN_TEXT", "value": "quoted\ntext"}]}]},
                {"type": "LINE_BREAK", "value": null},
                {"type": "UNORDERED_LIST", "value": [
                    {"type": "LIST_ITEM", "value": [{"type": "PLAIN_TEXT", "value": "one"}]},
                    {"type": "LIST_ITEM", "value": [{"type": "PLAIN_TEXT", "value": "two"}]}
                ]}
            ]
        }));
        assert_eq!(
            thread_preview_text(&m, true).unwrap(),
            "Release @bob see this 👍\u{fe0f} :party_parrot: 🎉 in #general docs x = 1 fn main() { } quoted text one two"
        );
    }

    #[test]
    fn thread_preview_without_md_parses_msg_and_caps_long_text() {
        let text = |msg: &str| thread_preview_text(&root(serde_json::json!({"msg": msg})), true);
        assert_eq!(
            text("  line one\n\n\tline two  ").unwrap(),
            "line one line two"
        );
        assert_eq!(
            text("**bold** _it_ ~strike~ `code` @bob").unwrap(),
            "bold it strike code @bob"
        );
        let p = text(&"word ".repeat(200)).unwrap();
        assert_eq!(p.chars().count(), THREAD_PREVIEW_MAX_CHARS);
        assert!(p.ends_with("word…"), "{p}");
        // A cut after a space drops it.
        let spaced = format!(
            "{} tail of the message",
            "x".repeat(THREAD_PREVIEW_MAX_CHARS - 2)
        );
        let p = text(&spaced).unwrap();
        assert!(p.ends_with("x…"), "{p}");
        assert_eq!(p.chars().count(), THREAD_PREVIEW_MAX_CHARS - 1);
        let exact = "x".repeat(THREAD_PREVIEW_MAX_CHARS);
        assert_eq!(text(&exact).unwrap(), exact);
    }

    /// The preview reads a root only as far as what it shows, whatever the
    /// tree, the text or the attachments hold.
    #[test]
    fn thread_preview_reads_what_it_shows() {
        let read = |md: serde_json::Value| {
            let md: rocketchat::models::md::Root = serde_json::from_value(md).unwrap();
            let mut w = Walk::new(&[], true);
            w.each(&md, Walk::block);
            let read = TEXT_SOURCE_CHARS - w.left;
            (read, w.finish())
        };
        let para = |v: &str| serde_json::json!({"type": "PARAGRAPH", "value": [{"type": "PLAIN_TEXT", "value": v}]});
        // 5,000 lines of text, and one very long one.
        for md in [
            vec![para("some words"); 5_000],
            vec![para(&"word ".repeat(100_000))],
        ] {
            let (n, text) = read(md.into());
            assert!(n < 2 * THREAD_PREVIEW_MAX_CHARS, "{n} read");
            let text = text.unwrap();
            assert!(text.ends_with('…') && text.chars().count() <= THREAD_PREVIEW_MAX_CHARS);
        }
        // Blocks without text end it as well.
        let (n, text) = read(vec![para(""); 20_000].into());
        assert_eq!((n, text), (TEXT_SOURCE_CHARS, None));

        // So do the labels of links.
        let link = |label: &str| {
            serde_json::json!({"type": "LINK", "value": {
                "src": {"type": "PLAIN_TEXT", "value": "https://x.org/q"},
                "label": [{"type": "PLAIN_TEXT", "value": label}]}})
        };
        let links = vec![link(&" ".repeat(8_000)); 100];
        let md: rocketchat::models::md::Root =
            serde_json::from_value(serde_json::json!([{"type": "PARAGRAPH", "value": links}]))
                .unwrap();
        let quotes = [MessageAttachment {
            message_link: Some("https://x.org/q".into()),
            ..Default::default()
        }];
        let mut w = Walk::new(&quotes, true);
        w.each(&md, Walk::block);
        assert_eq!((w.left, w.finish()), (0, None));

        // Without a tree the start of the text is parsed; a spoiler cut open
        // stays masked.
        assert!(parse_start(&"a\n".repeat(100_000), TEXT_SOURCE_CHARS).len() <= TEXT_SOURCE_CHARS);
        let long = format!("x\nsee ||{}|| end", "secret ".repeat(5_000));
        let m = root(serde_json::json!({"msg": long}));
        assert_eq!(thread_preview_text(&m, true).unwrap(), "x see •••");

        // The label of a quote is made from the start of the first one.
        let a = MessageAttachment {
            text: Some("quoted ".repeat(100_000)),
            description: Some("d".repeat(100_000)),
            image_preview: Some("i".repeat(1_000)),
            attachments: Some(vec![MessageAttachment::default(); 3]),
            ..Default::default()
        };
        let source = label_source(&a, true);
        assert!(source.text.unwrap().chars().count() <= THREAD_PREVIEW_MAX_CHARS);
        assert_eq!(source.description.unwrap().len(), TEXT_SOURCE_CHARS);
        assert!(source.image_preview.is_none() && source.attachments.is_none());
    }

    #[test]
    fn thread_preview_keeps_cjk_and_thai_whole() {
        let text = |msg: &str| thread_preview_text(&root(serde_json::json!({"msg": msg})), true);
        let p = text(&"这是一个很长的中文消息".repeat(60)).unwrap();
        assert_eq!(p.chars().count(), THREAD_PREVIEW_MAX_CHARS);
        assert!(p.ends_with('…'));
        let th = "ภาษาไทย ที่ยาวมาก";
        assert_eq!(text(th).unwrap(), th);
    }

    #[test]
    fn thread_preview_text_is_none_without_text() {
        let text = |v| thread_preview_text(&root(v), true);
        assert_eq!(text(serde_json::json!({})), None);
        assert_eq!(text(serde_json::json!({"msg": " \n "})), None);
        assert_eq!(
            text(serde_json::json!({
                "file": {"_id": "f", "name": "shot.png", "type": "image/png"},
                "attachments": [{"title": "shot.png", "image_url": "/file-upload/f/shot.png"}]
            })),
            None
        );
    }

    mod view {
        #![allow(clippy::unwrap_used)]
        use super::super::*;
        use super::root;
        use crate::images::Images;
        use crate::room::render::{FileRef, RenderMsg};
        use iced::advanced::widget::{Id, Operation};
        use iced::{Point, Rectangle, Size, mouse};
        use iced_runtime::user_interface::{Cache, UserInterface};
        use rocketchat::ServerUrl;
        use rocketchat::models::{Room, Subscription, User, UserRef};
        use rustket_core::ServerId;
        use rustket_core::config::UiPrefs;
        use rustket_core::sync::InitialData;

        struct Texts(Vec<(Rectangle, String)>);
        impl Operation for Texts {
            fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<()>)) {
                operate(self);
            }
            fn text(&mut self, _id: Option<&Id>, bounds: Rectangle, text: &str) {
                self.0.push((bounds, text.to_owned()));
            }
        }

        fn workspace() -> Workspace {
            let mut ws = Workspace::new();
            ws.apply_initial(InitialData {
                me: User {
                    id: "me".into(),
                    username: Some("me".into()),
                    ..Default::default()
                },
                subscriptions: vec![Subscription {
                    id: "s1".into(),
                    rid: "R1".into(),
                    name: "general".into(),
                    t: RoomType::Channel,
                    u: UserRef {
                        id: "me".into(),
                        username: Some("me".into()),
                        name: None,
                    },
                    open: true,
                    tunread: Some(vec!["T1".into()]),
                    ..Default::default()
                }],
                rooms: vec![Room {
                    id: "R1".into(),
                    t: RoomType::Channel,
                    name: Some("general".into()),
                    ..Default::default()
                }],
                ..Default::default()
            });
            ws
        }

        struct Harness {
            ws: Workspace,
            sid: ServerId,
            url: ServerUrl,
            images: Images,
            prefs: UiPrefs,
        }

        impl Harness {
            fn new() -> Self {
                Self {
                    ws: workspace(),
                    sid: ServerId("messages-tests".into()),
                    url: ServerUrl::parse("http://chat.test").unwrap(),
                    images: Images::new(None),
                    prefs: UiPrefs::default(),
                }
            }
            fn update(&mut self) -> UpdateCtx<'_> {
                UpdateCtx {
                    server_id: &self.sid,
                    server: &self.url,
                    rid: "R1",
                    workspace: &mut self.ws,
                    session: None,
                    images: &self.images,
                    prefs: &self.prefs,
                }
            }
            fn view(&self) -> ViewCtx<'_> {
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

        fn threads(items: Vec<RcMessage>) -> Messages {
            let mut panel = Messages::new(Mode::Threads);
            let req = panel.list.reset();
            let n = items.len();
            panel.list.finish(
                req,
                Ok(Paginated {
                    raw_len: n,
                    count: n as u64,
                    items,
                    offset: 0,
                    total: n as u64,
                    refused: 0,
                    dropped: 0,
                }),
            );
            panel
        }

        fn following(panel: &Messages, id: &str) -> bool {
            let m = panel.list.items.iter().find(|m| m.id == id).unwrap();
            follows(m, Some("me"))
        }

        fn parent_copy(replies: &[&str], updated: &str) -> RcMessage {
            root(serde_json::json!({"replies": replies, "_updatedAt": updated}))
        }

        fn changes_with(m: RcMessage) -> Changes {
            let mut c = Changes::default();
            c.parents.insert(m.id.clone(), m);
            c
        }

        fn failure() -> crate::error::Failure {
            crate::error::Failure::from(rocketchat::Error::Protocol("boom".into()))
        }

        /// The item follows when `replies` holds my id, as in Rocket.Chat.
        #[test]
        fn following_comes_from_replies() {
            let panel = threads(vec![
                root(serde_json::json!({"_id": "A", "replies": ["b", "me"]})),
                root(serde_json::json!({"_id": "B", "replies": ["b"]})),
                root(serde_json::json!({"_id": "C"})),
            ]);
            assert!(following(&panel, "A"));
            assert!(!following(&panel, "B"));
            assert!(!following(&panel, "C"));
        }

        /// A click shows the new state at once; a failure reverts it and
        /// toasts; clicks while the call is in flight are ignored.
        #[test]
        fn toggle_is_optimistic_and_reverts_on_error() {
            let mut h = Harness::new();
            let mut panel = threads(vec![parent_copy(&["b"], "2026-11-20T14:48:00.000Z")]);
            let a = panel.update(Msg::ToggleFollow("T1".into()), &mut h.update());
            assert!(a.effects.is_empty());
            assert!(following(&panel, "T1"));
            assert!(panel.toggles["T1"].busy);
            // A second click while busy changes nothing.
            let _ = panel.update(Msg::ToggleFollow("T1".into()), &mut h.update());
            assert!(following(&panel, "T1"));
            let a = panel.update(
                Msg::Followed("T1".into(), true, Err(failure())),
                &mut h.update(),
            );
            assert!(!following(&panel, "T1"));
            assert!(panel.toggles.is_empty());
            assert!(matches!(
                a.effects.as_slice(),
                [Effect::Toast(rustket_ui::widget::BannerKind::Error, title, _)]
                    if *title == t!("room_panel.thread_follow_failed")
            ));
            // Unfollowing works the same way.
            let mut panel = threads(vec![parent_copy(&["b", "me"], "2026-11-20T14:48:00.000Z")]);
            let _ = panel.update(Msg::ToggleFollow("T1".into()), &mut h.update());
            assert!(!following(&panel, "T1"));
            let a = panel.update(Msg::Followed("T1".into(), false, Ok(())), &mut h.update());
            assert!(a.effects.is_empty());
            assert!(!following(&panel, "T1"));
        }

        /// Server copies replace the item (newer ones only); a copy that
        /// does not show the toggle yet keeps the toggled state, and once a
        /// copy showed it, later copies are trusted again.
        #[test]
        fn server_copies_after_a_toggle_keep_the_right_state() {
            let mut h = Harness::new();
            let mut panel = threads(vec![parent_copy(&["b"], "2026-11-20T14:48:00.000Z")]);
            let _ = panel.update(Msg::ToggleFollow("T1".into()), &mut h.update());
            // A reply's broadcast sent before the follow was applied.
            let mut stale = parent_copy(&["b", "c"], "2026-11-20T14:49:00.000Z");
            stale.tcount = Some(22);
            panel.on_changes(&changes_with(stale), &h.update());
            assert!(following(&panel, "T1"));
            assert_eq!(panel.list.items[0].tcount, Some(22));
            let _ = panel.update(Msg::Followed("T1".into(), true, Ok(())), &mut h.update());
            assert!(following(&panel, "T1"), "kept until the server shows it");
            // The follow's own broadcast confirms it.
            panel.on_changes(
                &changes_with(parent_copy(&["b", "c", "me"], "2026-11-20T14:50:00.000Z")),
                &h.update(),
            );
            assert!(following(&panel, "T1"));
            assert!(panel.toggles.is_empty());
            // An older copy is ignored ...
            panel.on_changes(
                &changes_with(parent_copy(&["b"], "2026-11-20T14:40:00.000Z")),
                &h.update(),
            );
            assert!(following(&panel, "T1"));
            // ... a newer one decides (unfollowed elsewhere).
            panel.on_changes(
                &changes_with(parent_copy(&["b", "c"], "2026-11-20T14:55:00.000Z")),
                &h.update(),
            );
            assert!(!following(&panel, "T1"));
            // A copy of another room's message with the same id is not used.
            let mut other = parent_copy(&["b", "c", "me"], "2026-11-20T15:00:00.000Z");
            other.rid = "R2".into();
            panel.on_changes(&changes_with(other), &h.update());
            assert!(!following(&panel, "T1"));
        }

        /// The broadcast may come before the call returns: the toggle ends
        /// with the call and later copies are trusted.
        #[test]
        fn confirmation_before_the_response_ends_the_toggle() {
            let mut h = Harness::new();
            let mut panel = threads(vec![parent_copy(&["b"], "2026-11-20T14:48:00.000Z")]);
            let _ = panel.update(Msg::ToggleFollow("T1".into()), &mut h.update());
            panel.on_changes(
                &changes_with(parent_copy(&["b", "me"], "2026-11-20T14:50:00.000Z")),
                &h.update(),
            );
            assert!(panel.toggles["T1"].confirmed);
            let _ = panel.update(Msg::Followed("T1".into(), true, Ok(())), &mut h.update());
            assert!(panel.toggles.is_empty());
            assert!(following(&panel, "T1"));
        }

        /// Review: a failed call after a server copy already showed the new
        /// state keeps that state and does not toast.
        #[test]
        fn failure_after_confirmation_keeps_the_server_state() {
            let mut h = Harness::new();
            let mut panel = threads(vec![parent_copy(&["b"], "2026-11-20T14:48:00.000Z")]);
            let _ = panel.update(Msg::ToggleFollow("T1".into()), &mut h.update());
            panel.on_changes(
                &changes_with(parent_copy(&["b", "me"], "2026-11-20T14:50:00.000Z")),
                &h.update(),
            );
            let a = panel.update(
                Msg::Followed("T1".into(), true, Err(failure())),
                &mut h.update(),
            );
            assert!(a.effects.is_empty(), "{:?}", a.effects.len());
            assert!(following(&panel, "T1"));
            assert!(panel.toggles.is_empty());
        }

        /// Review: the list stashed behind a thread opened from it keeps
        /// taking the server's copies, so Back shows follow changes made
        /// meanwhile and a toggle still in flight gets confirmed.
        #[test]
        fn stashed_list_keeps_taking_server_copies() {
            use crate::room::panel::{Body, BodyMsg, Kind, Message as PanelMsg, Panel};
            let mut h = Harness::new();
            let mut p = Panel::new("R1");
            p.open(Kind::Threads);
            p.pending = None;
            p.body = Some(Body::Messages(threads(vec![parent_copy(
                &["b"],
                "2026-11-20T14:48:00.000Z",
            )])));
            let g_list = p.generation();
            let _ = p.update(
                PanelMsg::Body(g_list, BodyMsg::Messages(Msg::ToggleFollow("T1".into()))),
                &mut h.update(),
            );
            p.open(Kind::Thread("T1".into()));
            let _ = p.update(
                PanelMsg::Body(
                    g_list,
                    BodyMsg::Messages(Msg::Followed("T1".into(), true, Ok(()))),
                ),
                &mut h.update(),
            );
            // The follow's broadcast, then an unfollow from the thread view.
            for (replies, at) in [
                (&["b", "me"][..], "2026-11-20T14:50:00.000Z"),
                (&["b"][..], "2026-11-20T14:52:00.000Z"),
            ] {
                let _ = p.on_changes(&changes_with(parent_copy(replies, at)), &mut h.update());
            }
            let _ = p.update(PanelMsg::Back, &mut h.update());
            match &p.body {
                Some(Body::Messages(m)) => {
                    assert!(!following(m, "T1"));
                    assert!(m.toggles.is_empty());
                }
                _ => panic!("threads list expected"),
            }
        }

        #[test]
        fn followers_label_and_plurals() {
            assert_eq!(more_followers(0), None);
            assert_eq!(more_followers(2), None);
            assert_eq!(more_followers(3).as_deref(), Some("+1"));
            assert_eq!(more_followers(12).as_deref(), Some("+10"));
            assert_eq!(followers_tip(1), "1 follower");
            assert_eq!(followers_tip(5), "5 followers");
            for (n, key) in [(1, "one"), (3, "few"), (5, "many"), (21, "one")] {
                assert_eq!(crate::room::render::plural_for("ru", n), key);
                let ru = t!(
                    format!("room_panel.followers_{key}"),
                    locale = "ru",
                    count = n
                );
                assert!(ru.starts_with(&n.to_string()), "{ru}");
            }
            assert_eq!(
                t!("room_panel.followers_few", locale = "ru", count = 3),
                "3 подписчика"
            );
            assert_eq!(
                t!("room_panel.followers_many", locale = "ru", count = 5),
                "5 подписчиков"
            );
        }

        fn texts(panel: &Messages, ctx: &ViewCtx<'_>, width: f32) -> Vec<(Rectangle, String)> {
            let mut renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
                rustket_ui::theme::font_regular(),
                iced::Pixels(TEXT_BODY),
            ));
            let mut ui = UserInterface::build(
                panel.view(ctx),
                Size::new(width, 700.0),
                Cache::default(),
                &mut renderer,
            );
            let mut t = Texts(Vec::new());
            ui.operate(&renderer, &mut t);
            t.0
        }

        /// In an encrypted room, and in one that may have been, the search says
        /// why it finds nothing in place of its field, and what was found
        /// before goes with the words; the threads stay without a filter.
        #[test]
        fn an_encrypted_room_says_why_it_is_not_searched() {
            let inputs = |panel: &Messages, h: &Harness| {
                let view = panel.view(&h.view());
                let tree = iced::advanced::widget::Tree::new(view.as_widget());
                let tag = crate::tree_probe::text_input_tag();
                crate::tree_probe::states(&tree, tag).len()
            };
            for (mode, left) in [(Mode::Search, 0), (Mode::Threads, 1)] {
                let mut h = Harness::new();
                let mut panel = threads(vec![root(serde_json::json!({"msg": "a find"}))]);
                panel.mode = mode;
                panel.query = "find".into();
                assert_eq!(inputs(&panel, &h), 1);
                for (on, title, why) in [
                    (true, t!("e2e.search_hint"), t!("e2e.search_encrypted")),
                    (false, t!("e2e.search_not_yet"), t!("e2e.search_asks")),
                ] {
                    let mut r = h.ws.room("R1").unwrap().room.clone().unwrap();
                    r.encrypted = Some(on);
                    h.ws.apply_room(rustket_core::Change::Updated, r);
                    let _ = panel.on_changes(&Changes::default(), &h.update());
                    assert!(panel.query.is_empty() && panel.list.items.is_empty());
                    assert_eq!(panel.list.is_busy(), left == 1, "{mode:?}: loads again");
                    assert_eq!(inputs(&panel, &h), 0, "{mode:?} {on}");
                    let shown = texts(&panel, &h.view(), 360.0);
                    assert!(shown.iter().any(|(_, t)| *t == why), "{mode:?} {shown:?}");
                    let titled = shown.iter().any(|(_, t)| *t == title);
                    assert_eq!(titled, mode == Mode::Search, "{mode:?} {shown:?}");
                }
            }
        }

        /// "+N" after two avatars; none with two followers or fewer.
        #[test]
        fn followers_show_plus_n() {
            let h = Harness::new();
            let panel = threads(vec![root(
                serde_json::json!({"replies": ["b", "c", "d", "me", "e"]}),
            )]);
            let shown = texts(&panel, &h.view(), 420.0);
            assert!(shown.iter().any(|(_, t)| t == "+3"), "{shown:?}");
            assert!(!shown.iter().any(|(_, t)| t == "5"), "{shown:?}");
            let panel = threads(vec![root(serde_json::json!({"replies": ["b", "me"]}))]);
            let shown = texts(&panel, &h.view(), 420.0);
            assert!(!shown.iter().any(|(_, t)| t.starts_with('+')), "{shown:?}");
        }

        /// Review: a follower whose username is unknown was drawn with "?"
        /// initials. Usernames now also come from presence and mentions;
        /// still unknown ones show a user icon, never "?".
        #[test]
        fn unknown_followers_show_no_question_mark() {
            let mut h = Harness::new();
            h.ws.apply_user_status(
                "c",
                Some("carol"),
                rocketchat::models::UserStatus::Online,
                None,
            );
            let mut panel = threads(vec![
                root(serde_json::json!({"replies": ["c", "zz"]})),
                root(serde_json::json!({
                    "_id": "T2", "replies": ["d"],
                    "mentions": [{"_id": "d", "username": "dave"}]
                })),
            ]);
            panel.learn_names(&h.ws);
            assert_eq!(panel.names.get("c").map(String::as_str), Some("carol"));
            assert_eq!(panel.names.get("d").map(String::as_str), Some("dave"));
            assert!(!panel.names.contains_key("zz"));
            let shown = texts(&panel, &h.view(), 420.0);
            assert!(shown.iter().any(|(_, t)| t == "C"), "{shown:?}");
            assert!(shown.iter().any(|(_, t)| t == "D"), "{shown:?}");
            assert!(!shown.iter().any(|(_, t)| t == "?"), "{shown:?}");
        }

        /// A long root takes two lines, with the replies row (followers
        /// first) right under it and the bell column to the right of both,
        /// at narrow and wide panel widths; a click on it opens the thread,
        /// a click on the bell toggles following and does not.
        #[test]
        fn thread_item_is_two_lines_with_meta_under_it() {
            let ws = workspace();
            let (sid, url) = (
                ServerId("messages-tests".into()),
                ServerUrl::parse("http://chat.test").unwrap(),
            );
            let images = Images::new(None);
            let prefs = UiPrefs::default();
            let ctx = ViewCtx {
                server_id: &sid,
                server: &url,
                rid: "R1",
                workspace: &ws,
                images: &images,
                prefs: &prefs,
                connected: true,
                panel: None,
                uncovered: 0,
                now: std::time::Instant::now(),
            };
            let long = "A long root message that goes on and on. ".repeat(30);
            let mut panel = Messages::new(Mode::Threads);
            let req = panel.list.reset();
            let items = vec![root(
                serde_json::json!({"msg": long, "replies": ["b", "me", "c", "d"]}),
            )];
            panel.list.finish(
                req,
                Ok(Paginated {
                    raw_len: 1,
                    count: 1,
                    items,
                    offset: 0,
                    total: 1,
                    refused: 0,
                    dropped: 0,
                }),
            );
            let mut renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
                rustket_ui::theme::font_regular(),
                iced::Pixels(TEXT_BODY),
            ));
            let line = TEXT_BODY * 1.3;
            for width in [280.0, 420.0, 900.0] {
                let size = Size::new(width, 700.0);
                let mut ui =
                    UserInterface::build(panel.view(&ctx), size, Cache::default(), &mut renderer);
                let mut texts = Texts(Vec::new());
                ui.operate(&renderer, &mut texts);
                let find = |pred: &dyn Fn(&str) -> bool| {
                    texts
                        .0
                        .iter()
                        .find(|(_, t)| pred(t))
                        .map(|(b, _)| *b)
                        .unwrap()
                };
                let preview = find(&|t| t.starts_with("A long root"));
                let meta = find(&|t| t == "Replies: 21");
                let name = find(&|t| t == "bob");
                let more = find(&|t| t == "+2");
                assert!(
                    (more.center_y() - meta.center_y()).abs() < 1.0 && more.x < meta.x,
                    "{width}: {more:?} {meta:?}"
                );
                // The bell glyph: the only text right of the preview.
                let bell = texts
                    .0
                    .iter()
                    .find(|(b, _)| b.x >= preview.x + preview.width)
                    .map(|(b, _)| *b)
                    .unwrap();
                assert!(
                    bell.x + bell.width <= width - SPACE_4 + 0.5,
                    "{width}: {bell:?}"
                );
                assert!(bell.y < preview.y + preview.height, "{width}: {bell:?}");
                assert!(
                    (preview.height - 2.0 * line).abs() < 0.5,
                    "{width}: {preview:?}"
                );
                assert!(preview.y > name.y, "{width}");
                let gap = meta.y - (preview.y + preview.height);
                assert!(
                    (0.0..=SPACE_2).contains(&gap),
                    "{width}: {preview:?} {meta:?}"
                );

                let at = Point::new(preview.center_x(), preview.center_y());
                let events = [
                    iced::Event::Mouse(mouse::Event::CursorMoved { position: at }),
                    iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                    iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                ];
                let mut out = Vec::new();
                ui.update(
                    &events,
                    mouse::Cursor::Available(at),
                    &mut renderer,
                    &mut iced::advanced::clipboard::Null,
                    &mut out,
                );
                assert!(
                    out.iter()
                        .any(|m| matches!(m, Msg::OpenThread(id) if id == "T1")),
                    "{width}: {out:?}"
                );

                let at = Point::new(bell.center_x(), bell.center_y());
                let events = [
                    iced::Event::Mouse(mouse::Event::CursorMoved { position: at }),
                    iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                    iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                ];
                let mut out = Vec::new();
                ui.update(
                    &events,
                    mouse::Cursor::Available(at),
                    &mut renderer,
                    &mut iced::advanced::clipboard::Null,
                    &mut out,
                );
                assert!(
                    matches!(out.as_slice(), [Msg::ToggleFollow(id)] if id == "T1"),
                    "{width}: {out:?}"
                );
            }
        }

        fn picture(id: &str) -> RcMessage {
            root(serde_json::json!({"_id": id, "attachments": [{
                "type": "file", "title": format!("{id}.png"),
                "title_link": format!("/file-upload/{id}"),
                "image_url": format!("/thumb/{id}")
            }]}))
        }

        fn image(id: &str) -> crate::room::render::ImageRef {
            crate::room::render::ImageRef {
                mid: id.into(),
                url: format!("http://chat.test/file-upload/{id}"),
                preview: format!("http://chat.test/thumb/{id}"),
                title: format!("{id}.png"),
                mime: None,
            }
        }

        /// A list with those messages, newest first, of `total`.
        fn listed(mode: Mode, ids: &[&str], total: u64) -> Messages {
            let mut panel = Messages::new(mode);
            let req = panel.list.reset();
            panel.list.finish(req, Ok(page(ids, 0, total)));
            panel
        }

        fn page(ids: &[&str], offset: u64, total: u64) -> Paginated<RcMessage> {
            Paginated {
                raw_len: ids.len(),
                count: ids.len() as u64,
                items: ids.iter().map(|id| picture(id)).collect(),
                offset,
                total,
                refused: 0,
                dropped: 0,
            }
        }

        fn gone(a: &Action<Msg>) -> usize {
            let words = |e: &&Effect| matches!(e, Effect::Toast(_, t, _) if *t == t!("room_timeline.image_gone"));
            a.effects.iter().filter(words).count()
        }

        /// The viewer goes on from a deleted picture the way it was going, else
        /// to a newer one, else to an older one; after the last it closes.
        #[tokio::test]
        async fn the_viewer_leaves_a_deleted_picture() {
            let mut h = Harness::new();
            for mode in [
                Mode::List(MessageList::Pinned),
                Mode::List(MessageList::Starred),
            ] {
                let mut panel = listed(mode, &["d", "c", "b", "a"], 4);
                let open = Msg::View(ViewerMsg::Render(RenderMsg::OpenImage(image("c"))));
                let _ = panel.update(open, &mut h.update());
                let older = Msg::View(ViewerMsg::Go(pictures::Way::Older));
                let _ = panel.update(older, &mut h.update());
                assert_eq!(panel.viewer.shown_mid(), Some("b"));
                let mut delete = |panel: &mut Messages, rid: &str, id: &str| {
                    let ctx = h.update();
                    ctx.workspace.apply_message_deleted(rid, id);
                    let ch = ctx.workspace.take_changes();
                    gone(&panel.on_changes(&ch, &ctx))
                };
                // Another room's, and another picture of the list.
                assert_eq!(delete(&mut panel, "R2", "b"), 0);
                assert_eq!(delete(&mut panel, "R1", "d"), 0);
                assert_eq!(panel.viewer.shown_mid(), Some("b"));
                assert_eq!(delete(&mut panel, "R1", "b"), 1);
                assert_eq!(panel.viewer.shown_mid(), Some("a"));
                assert_eq!(delete(&mut panel, "R1", "a"), 1);
                assert_eq!(panel.viewer.shown_mid(), Some("c"));
                assert_eq!(delete(&mut panel, "R1", "c"), 1);
                assert!(!panel.viewer.image_open());
                assert!(panel.list.items.is_empty());
            }
        }

        /// With only pages that are not loaded left, the next one is asked for
        /// once. It counts from what the server has now.
        #[tokio::test]
        async fn the_viewer_waits_for_the_page_before_a_deleted_picture() {
            for fails in [false, true] {
                let mut h = Harness::new();
                let mut panel = listed(Mode::List(MessageList::Pinned), &["b"], 2);
                let open = Msg::View(ViewerMsg::Render(RenderMsg::OpenImage(image("b"))));
                let _ = panel.update(open, &mut h.update());
                let mut ctx = h.update();
                // By oneself: the answer to it comes first.
                ctx.workspace.note_deleted("R1", "b");
                let ch = ctx.workspace.take_changes();
                assert_eq!(gone(&panel.on_changes(&ch, &ctx)), 0);
                assert!(panel.viewer.image_open() && panel.list.is_busy());
                assert!(panel.list.items.is_empty());
                let req = PageReq { seq: 1, offset: 0 };
                let answer = if fails {
                    Err(failure())
                } else {
                    Ok(page(&["a"], 0, 1))
                };
                let a = panel.update(Msg::Page(req, answer), &mut ctx);
                if fails {
                    // The sign stays; no second request by itself.
                    assert_eq!(panel.viewer.shown_mid(), Some("b"));
                    assert!(!panel.list.is_busy());
                } else {
                    assert_eq!(gone(&a), 1);
                    assert_eq!(panel.viewer.shown_mid(), Some("a"));
                }
            }
        }

        /// Asked for an older one, whose page is on its way, it goes there also
        /// when the shown one is deleted meanwhile.
        #[tokio::test]
        async fn the_viewer_goes_the_way_it_was_asked() {
            let mut h = Harness::new();
            let mut panel = listed(Mode::List(MessageList::Pinned), &["d", "c"], 4);
            let mut ctx = h.update();
            let open = Msg::View(ViewerMsg::Render(RenderMsg::OpenImage(image("c"))));
            let _ = panel.update(open, &mut ctx);
            let older = Msg::View(ViewerMsg::Go(pictures::Way::Older));
            let _ = panel.update(older, &mut ctx);
            assert!(panel.list.is_busy());
            ctx.workspace.apply_message_deleted("R1", "c");
            let ch = ctx.workspace.take_changes();
            assert_eq!(gone(&panel.on_changes(&ch, &ctx)), 0);
            assert_eq!(panel.viewer.shown_mid(), Some("c"));
            // The server may have left "b" out of it; it is asked again.
            let req = PageReq { seq: 1, offset: 2 };
            let answer = Ok(page(&["a"], 2, 3));
            assert_eq!(gone(&panel.update(Msg::Page(req, answer), &mut ctx)), 0);
            assert_eq!(panel.viewer.shown_mid(), Some("c"));
            let req = PageReq { seq: 1, offset: 1 };
            let answer = Ok(page(&["b", "a"], 1, 3));
            assert_eq!(gone(&panel.update(Msg::Page(req, answer), &mut ctx)), 1);
            assert_eq!(panel.viewer.shown_mid(), Some("b"));
        }

        /// A long list without another picture is not loaded whole.
        #[tokio::test]
        async fn a_deletion_loads_one_page() {
            let mut h = Harness::new();
            let mut panel = listed(Mode::List(MessageList::Starred), &["p"], 500);
            let mut ctx = h.update();
            let open = Msg::View(ViewerMsg::Render(RenderMsg::OpenImage(image("p"))));
            let _ = panel.update(open, &mut ctx);
            ctx.workspace.apply_message_deleted("R1", "p");
            let ch = ctx.workspace.take_changes();
            let _ = panel.on_changes(&ch, &ctx);
            assert!(panel.list.is_busy());
            let words = |offset: u64, total: u64| {
                let id = format!("w{offset}");
                Ok(Paginated {
                    items: vec![root(serde_json::json!({"_id": id, "msg": "words"}))],
                    ..page(&["w"], offset, total)
                })
            };
            let req = PageReq { seq: 1, offset: 0 };
            let _ = panel.update(Msg::Page(req, words(0, 499)), &mut ctx);
            assert!(!panel.list.is_busy(), "no second page unasked");
            assert_eq!(panel.viewer.shown_mid(), Some("p"));
            // The person goes on.
            let older = Msg::View(ViewerMsg::Go(pictures::Way::Older));
            let _ = panel.update(older, &mut ctx);
            assert!(panel.list.is_busy());
            let req = PageReq { seq: 1, offset: 1 };
            let _ = panel.update(Msg::Page(req, words(1, 2)), &mut ctx);
            assert!(!panel.viewer.image_open(), "there is no other");
        }

        /// The server keeps the first message of a thread as removed and lists
        /// the thread as before.
        #[test]
        fn a_thread_outlives_its_first_message() {
            let mut h = Harness::new();
            let of = |id: &str| root(serde_json::json!({"_id": id, "msg": id}));
            let mut panel = threads(vec![of("A"), of("B")]);
            let ids = |panel: &Messages| -> Vec<String> {
                panel.list.items.iter().map(|m| m.id.clone()).collect()
            };
            let mut change = |panel: &mut Messages, f: &dyn Fn(&mut Workspace)| {
                let ctx = h.update();
                f(ctx.workspace);
                let ch = ctx.workspace.take_changes();
                let _ = panel.on_changes(&ch, &ctx);
            };
            let removed = |at: &str, replies: u64| {
                root(serde_json::json!({"_id": "A", "t": "rm", "_updatedAt": at,
                    "tcount": replies}))
            };
            // The answer to one's own deletion, the message, a later reply.
            change(&mut panel, &|ws| ws.note_deleted("R1", "A"));
            assert_eq!(ids(&panel), ["A", "B"]);
            for (at, replies) in [
                ("2026-11-20T15:00:00.000Z", 21),
                ("2026-11-20T15:01:00.000Z", 22),
            ] {
                change(&mut panel, &|ws| ws.apply_message(removed(at, replies)));
                assert_eq!(ids(&panel), ["A", "B"]);
                let row = &panel.list.items[0];
                assert_eq!((row.t.as_deref(), row.tcount), (Some("rm"), Some(replies)));
            }
            change(&mut panel, &|ws| ws.apply_message_deleted("R1", "A"));
            assert_eq!(ids(&panel), ["B"]);
        }

        /// The server's starred list still counts a message that it keeps as
        /// removed.
        #[test]
        fn a_page_after_a_removed_message_has_no_row_twice() {
            let mut h = Harness::new();
            let mut panel = listed(Mode::List(MessageList::Starred), &["d", "c", "b"], 4);
            let mut ctx = h.update();
            let left = root(serde_json::json!({"_id": "c", "t": "rm"}));
            ctx.workspace.apply_message(left);
            let ch = ctx.workspace.take_changes();
            let _ = panel.on_changes(&ch, &ctx);
            let _ = panel.update(Msg::More, &mut ctx);
            let req = PageReq { seq: 1, offset: 2 };
            let _ = panel.update(Msg::Page(req, Ok(page(&["b", "a"], 2, 4))), &mut ctx);
            let ids: Vec<&str> = panel.list.items.iter().map(|m| m.id.as_str()).collect();
            assert_eq!(ids, ["d", "b", "a"]);
        }

        /// A page read before a deletion does not bring the row back; one that may
        /// lack a row is asked for again.
        #[tokio::test]
        async fn a_page_under_way_keeps_to_the_deletions() {
            let mut h = Harness::new();
            for mode in [Mode::List(MessageList::Pinned), Mode::Threads] {
                let mut panel = listed(mode, &["f", "e"], 6);
                let mut ctx = h.update();
                let _ = panel.update(Msg::More, &mut ctx);
                let delete = |panel: &mut Messages, ctx: &mut UpdateCtx<'_>, id: &str| {
                    ctx.workspace.apply_message_deleted("R1", id);
                    let ch = ctx.workspace.take_changes();
                    let _ = panel.on_changes(&ch, ctx);
                };
                delete(&mut panel, &mut ctx, "c");
                let req = PageReq { seq: 1, offset: 2 };
                let answer = Ok(page(&["d", "c"], 2, 6));
                let _ = panel.update(Msg::Page(req, answer), &mut ctx);
                let _ = panel.update(Msg::More, &mut ctx);
                delete(&mut panel, &mut ctx, "e");
                let req = PageReq { seq: 1, offset: 3 };
                let _ = panel.update(Msg::Page(req, Ok(page(&["a"], 3, 4))), &mut ctx);
                assert!(panel.list.is_busy(), "asked again");
                let req = PageReq { seq: 1, offset: 2 };
                let answer = Ok(page(&["b", "a"], 2, 4));
                let _ = panel.update(Msg::Page(req, answer), &mut ctx);
                let ids: Vec<&str> = panel.list.items.iter().map(|m| m.id.as_str()).collect();
                assert_eq!(ids, ["f", "d", "b", "a"], "{mode:?}");
                assert!(!panel.list.is_busy());
            }
        }

        /// A "Save" under way ends as it would, under the name of its file.
        #[tokio::test]
        async fn a_save_outlives_its_picture() {
            use crate::room::timeline::transfer::DlEvent;
            rust_i18n::set_locale("en");
            let mut h = Harness::new();
            let mut panel = listed(Mode::List(MessageList::Pinned), &["b", "a"], 2);
            let open = Msg::View(ViewerMsg::Render(RenderMsg::OpenImage(image("b"))));
            let _ = panel.update(open, &mut h.update());
            let long = format!("{}\n{}.png", "x".repeat(40), "y".repeat(40));
            let file = FileRef {
                mid: "b".into(),
                url: "http://chat.test/file-upload/b".into(),
                name: long,
                size: None,
                mime: None,
            };
            let ended = |e: DlEvent| Msg::View(ViewerMsg::Transfer(file.clone(), e, false));
            let mut ctx = h.update();
            let _ = panel.update(ended(DlEvent::Progress(1, None)), &mut ctx);
            ctx.workspace.apply_message_deleted("R1", "b");
            let ch = ctx.workspace.take_changes();
            let _ = panel.on_changes(&ch, &ctx);
            assert_eq!(panel.viewer.shown_mid(), Some("a"));
            let a = panel.update(ended(DlEvent::Done("/x/b.png".into())), &mut ctx);
            assert!(matches!(&a.effects[..], [Effect::Downloaded(_)]));
            let a = panel.update(ended(DlEvent::Failed("cut off".into())), &mut ctx);
            let [Effect::Toast(_, title, body)] = &a.effects[..] else {
                panic!("{:?}", a.effects);
            };
            assert_eq!(body, "cut off");
            assert!(title.contains(&"x".repeat(40)), "{title}");
            assert!(title.contains('…') && !title.contains('\n'), "{title}");
        }
    }
}
