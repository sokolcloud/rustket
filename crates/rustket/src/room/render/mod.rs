//! Message rendering shared by the timeline and the right panel (threads,
//! pinned, search results …). Owner: timeline agent; other components only
//! call [`message_body`] (or [`message_body_with`] when they keep a
//! [`RenderState`]) and handle [`RenderMsg`]. [`message_body`] has no state,
//! so it renders spoilers revealed and file/image/collapse controls inert;
//! only `OpenUrl`, `OpenRoom`, `OpenUser` and `Copy` come out of it.
//! Strings: `locales/room_render.yml` (`room_render.*`).
//!
//! Everything built here is `'static` (owned strings), so callers can wrap
//! rows in `iced::widget::lazy`.

mod attachments;
pub(crate) mod fold;
mod linkify;
mod marks;
mod md;
#[cfg(test)]
pub(crate) use md::overflow_shot as md_overflow_shot;
mod preview;
pub mod system;

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use iced::Element;
use iced::widget::{Column, column};
use rocketchat::ServerUrl;
use rocketchat::models::Message;
use rustket_core::links::Link;
use rustket_core::{ServerId, Workspace};
use rustket_ui::Tokens;
use rustket_ui::theme::{Mode, SPACE_1};

use super::ViewCtx;
use crate::images::Images;

pub(crate) use attachments::{file_label, pictures};
pub use linkify::{MAX_URL_LEN, find_links, safe_url};
pub(crate) use md::mention_is_mine;
pub use md::{EmojiPiece, emoji_element, emoji_piece, format_timestamp};
pub use preview::preview_handle;

/// Interactions inside a rendered message body.
#[derive(Debug, Clone, PartialEq)]
pub enum RenderMsg {
    /// Shared by every span of one link (a label of many spans holds one
    /// copy of the address). Its type asks who draws it to name the host
    /// ([`rustket_core::links`]).
    OpenUrl(Link),
    /// A `#channel` mention (room name).
    OpenRoom(String),
    /// A `@user` mention (username).
    OpenUser(String),
    /// Reveal/hide a spoiler: message id and spoiler index.
    ToggleSpoiler(String, usize),
    /// Copy text (code block) to the clipboard.
    Copy(String),
    /// Collapse/expand an attachment or link preview: message id and index.
    ToggleCollapsed(String, usize),
    /// Unfold/fold a long body ([`fold::EXPAND_BODY`]) or a big code block
    /// (its index): message id and index. Folds a part expanded by
    /// [`RenderMsg::ShowMore`] again.
    ToggleExpanded(String, usize),
    /// "Show more" of a part of a row ([`fold`] keys): one more
    /// [`fold::EXPAND_STEP`] of characters. Message id and part key.
    ShowMore(String, usize),
    /// Show an image attachment in the lightbox.
    OpenImage(ImageRef),
    /// Save a file attachment (asks where).
    Download(FileRef),
    /// Download an audio/video attachment and open it with the system player.
    Play(FileRef),
    /// Open a file that was downloaded before.
    OpenFile(PathBuf),
    /// A `video_conf` block action (`crate::videoconf::block`).
    Call(crate::videoconf::CallAction),
    /// An interaction with UIKit blocks (`crate::uikit`); the owner turns it
    /// into `Effect::UiKit`.
    UiKit(Box<crate::uikit::UiKitMsg>),
}

/// An image attachment to show full size.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ImageRef {
    pub mid: String,
    /// Absolute URL.
    pub url: String,
    /// Absolute URL of the picture the message shows, which may be a smaller one.
    pub preview: String,
    pub title: String,
    /// `image_type` of the attachment.
    pub mime: Option<String>,
}

/// A picture that opens in the viewer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Picture {
    pub image: ImageRef,
    /// Bytes of its file, when known.
    pub size: Option<u64>,
    /// The time (ms) of its message.
    pub ts: Option<i64>,
}

impl Picture {
    /// Whether it is the one that `image` opens.
    pub fn is(&self, image: &ImageRef) -> bool {
        (&self.image.url, &self.image.mid) == (&image.url, &image.mid)
    }

    /// What [`Self::is`] compares.
    pub fn key(&self) -> (&str, &str) {
        (&self.image.url, &self.image.mid)
    }
}

/// The picture file `f` of a files list opens in the viewer.
pub(crate) fn file_picture(
    f: &rocketchat::models::FileItem,
    server: &rocketchat::ServerUrl,
) -> Option<Picture> {
    if f.type_group.as_deref() != Some("image") {
        return None;
    }
    let url = server.absolute(f.download_path()?);
    Some(Picture {
        image: ImageRef {
            mid: f.id.clone(),
            preview: url.clone(),
            url,
            title: f.name.clone(),
            mime: f.mime.clone(),
        },
        size: Some(f.size),
        ts: None,
    })
}

/// A file attachment to download.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FileRef {
    pub mid: String,
    /// Absolute URL.
    pub url: String,
    pub name: String,
    pub size: Option<u64>,
    /// Declared MIME type (`audio_type`, `video_type`, file type).
    pub mime: Option<String>,
}

/// Progress of a download started from a message.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Transfer {
    Running { received: u64, total: Option<u64> },
    Done(PathBuf),
    Failed(String),
}

/// Per-view interaction state of rendered bodies: revealed spoilers, toggled
/// attachments, unfolded bodies/code blocks and the expand levels of a row's
/// parts, and downloads. Keep one per list of messages (timeline, panel).
#[derive(Debug, Clone, Default)]
pub struct RenderState {
    revealed: BTreeSet<(String, usize)>,
    toggled: BTreeSet<(String, usize)>,
    expanded: BTreeMap<(String, usize), u32>,
    downloads: BTreeMap<(String, String), Transfer>,
    /// The owner of a render that is not [`RenderCtx::interactive`] handles
    /// "Show more" and "Show less" all the same.
    expands: bool,
}

static EMPTY_STATE: RenderState = RenderState::new();

impl RenderState {
    pub const fn new() -> Self {
        Self {
            revealed: BTreeSet::new(),
            toggled: BTreeSet::new(),
            expanded: BTreeMap::new(),
            downloads: BTreeMap::new(),
            expands: false,
        }
    }

    /// The state of a view that only reads: its parts expand, all else is
    /// inert.
    pub const fn reading() -> Self {
        let mut s = Self::new();
        s.expands = true;
        s
    }

    /// Applies the toggles of `msg`; returns whether it was one.
    pub fn handle(&mut self, msg: &RenderMsg) -> bool {
        let (set, key) = match msg {
            RenderMsg::ToggleSpoiler(mid, i) => (&mut self.revealed, (mid.clone(), *i)),
            RenderMsg::ToggleCollapsed(mid, i) => (&mut self.toggled, (mid.clone(), *i)),
            RenderMsg::ToggleExpanded(mid, i) => {
                let key = (mid.clone(), *i);
                if self.expanded.remove(&key).is_none() {
                    self.expanded.insert(key, 1);
                }
                return true;
            }
            RenderMsg::ShowMore(mid, i) => {
                let level = self.expanded.entry((mid.clone(), *i)).or_insert(0);
                *level = level.saturating_add(1);
                return true;
            }
            _ => return false,
        };
        if !set.remove(&key) {
            set.insert(key);
        }
        true
    }

    pub fn is_revealed(&self, mid: &str, i: usize) -> bool {
        self.revealed.contains(&(mid.to_owned(), i))
    }

    pub fn is_toggled(&self, mid: &str, i: usize) -> bool {
        self.toggled.contains(&(mid.to_owned(), i))
    }

    pub fn is_expanded(&self, mid: &str, i: usize) -> bool {
        self.level(mid, i) > 0
    }

    /// How many times part `i` of `mid` was expanded (0: folded).
    pub fn level(&self, mid: &str, i: usize) -> u32 {
        self.expanded
            .get(&(mid.to_owned(), i))
            .copied()
            .unwrap_or(0)
    }

    pub fn set_transfer(&mut self, mid: &str, url: &str, t: Transfer) {
        self.downloads.insert((mid.to_owned(), url.to_owned()), t);
    }

    pub fn clear_transfer(&mut self, mid: &str, url: &str) {
        self.downloads.remove(&(mid.to_owned(), url.to_owned()));
    }

    pub fn transfer(&self, mid: &str, url: &str) -> Option<&Transfer> {
        self.downloads.get(&(mid.to_owned(), url.to_owned()))
    }

    /// Forgets everything about `mid` (message deleted).
    pub fn forget(&mut self, mid: &str) {
        self.revealed.retain(|(m, _)| m != mid);
        self.toggled.retain(|(m, _)| m != mid);
        self.expanded.retain(|(m, _), _| m != mid);
        self.downloads.retain(|(m, _), _| m != mid);
    }

    /// Hash of everything that affects how `mid` renders (for `lazy` keys).
    pub fn key(&self, mid: &str) -> u64 {
        let mut h = DefaultHasher::new();
        let lo = (mid.to_owned(), 0usize);
        let hi = (mid.to_owned(), usize::MAX);
        for k in self.revealed.range(lo.clone()..=hi.clone()) {
            k.1.hash(&mut h);
        }
        0xffu8.hash(&mut h);
        for k in self.toggled.range(lo.clone()..=hi.clone()) {
            k.1.hash(&mut h);
        }
        0xfeu8.hash(&mut h);
        for (k, level) in self.expanded.range(lo..=hi) {
            k.1.hash(&mut h);
            level.hash(&mut h);
        }
        0xfdu8.hash(&mut h);
        for ((m, url), t) in &self.downloads {
            if m == mid {
                url.hash(&mut h);
                t.hash(&mut h);
            }
        }
        h.finish()
    }
}

static DARK: AtomicBool = AtomicBool::new(false);

/// Sets the appearance used for colours baked into rich text spans (links,
/// mentions, inline code). The app calls it before building any view.
pub fn set_mode(mode: Mode) {
    DARK.store(mode == Mode::Dark, Ordering::Relaxed);
}

pub fn mode() -> Mode {
    if DARK.load(Ordering::Relaxed) {
        Mode::Dark
    } else {
        Mode::Light
    }
}

pub(crate) fn tokens() -> &'static Tokens {
    mode().tokens()
}

/// What the renderer needs from the view context (also buildable without a
/// room, e.g. by the panel).
#[derive(Clone, Copy)]
pub struct RenderCtx<'a> {
    pub server_id: &'a ServerId,
    pub server: &'a ServerUrl,
    pub workspace: &'a Workspace,
    pub images: &'a Images,
    pub state: &'a RenderState,
    pub clock_24h: bool,
    pub use_real_names: bool,
    /// Stateful caller that handles every [`RenderMsg`]: spoilers can be
    /// revealed, images/files/collapse toggles are clickable. Without it
    /// spoilers render revealed and those controls are inert.
    pub interactive: bool,
}

impl<'a> RenderCtx<'a> {
    pub fn from_view(ctx: &ViewCtx<'a>, state: &'a RenderState) -> Self {
        Self {
            server_id: ctx.server_id,
            server: ctx.server,
            workspace: ctx.workspace,
            images: ctx.images,
            state,
            clock_24h: ctx.prefs.clock_24h,
            use_real_names: ctx.workspace.use_real_names(ctx.prefs.use_real_names),
            interactive: true,
        }
    }
}

/// The body of `msg` (markdown, attachments, …) without author/time.
pub fn message_body(msg: &Message, ctx: &ViewCtx<'_>) -> Element<'static, RenderMsg> {
    message_body_with(msg, &stateless(ctx))
}

/// The render context of [`message_body`]: no interaction state.
pub fn stateless<'a>(ctx: &ViewCtx<'a>) -> RenderCtx<'a> {
    reading(ctx, &EMPTY_STATE)
}

/// Like [`stateless`], with the expand levels of `state`
/// ([`RenderState::reading`]).
pub fn reading<'a>(ctx: &ViewCtx<'a>, state: &'a RenderState) -> RenderCtx<'a> {
    RenderCtx {
        interactive: false,
        ..RenderCtx::from_view(ctx, state)
    }
}

/// What follows a message's body when the caller drew the text in place of
/// the body (a poll card): the body's cut note, link previews, the E2E note
/// about plaintext the server copy also carried and the note that a
/// displayed part was dropped.
pub fn body_trailer(msg: &Message, rc: &RenderCtx<'_>) -> Vec<Element<'static, RenderMsg>> {
    let mut budget = fold::Budget::new(rc.state.level(&msg.id, fold::EXPAND_REST));
    // The caller drew the text in place of the body: its cut note goes first.
    let mut out: Vec<_> = marks::text_cut(msg).into_iter().collect();
    out.extend(trailer(msg, rc, &mut budget));
    out
}

fn trailer(
    msg: &Message,
    rc: &RenderCtx<'_>,
    budget: &mut fold::Budget,
) -> Vec<Element<'static, RenderMsg>> {
    let mut out = attachments::link_previews(msg, rc, budget);
    out.extend(crate::e2e::view::plaintext_note(msg));
    out.extend(marks::part_hidden(msg));
    out
}

/// Like [`message_body`] with interaction state (spoilers, collapsed
/// attachments, downloads). The body, each attachment and the link previews
/// share the row text budget ([`fold::Budget`]).
pub fn message_body_with(msg: &Message, rc: &RenderCtx<'_>) -> Element<'static, RenderMsg> {
    let stub = marks::too_large_stub(msg);
    // Encrypted messages that are not shown decrypted (pending, failed). A
    // stub is never decrypted: its lock line says why, whatever the keys.
    if let Some(p) = crate::e2e::view::placeholder(msg) {
        return stub.unwrap_or(p);
    }
    let mut col: Column<'static, RenderMsg> = column![].spacing(SPACE_1);
    // A stub shown as decrypted (nothing to decrypt): the lock line, then
    // the server's attachments as before.
    if let Some(s) = stub {
        col = col.push(s);
    }
    let rest = rc.state.level(&msg.id, fold::EXPAND_REST);
    let mut budget = fold::Budget::new(rest);
    // UIKit blocks hide the markdown body (docs/uikit.md §3.1). They have a
    // budget of their own, as large as the row's.
    let mut own = fold::Budget::new(rest);
    let (blocks, blocks_hidden) = crate::uikit::message_blocks(msg, rc, &mut own).unzip();
    if blocks.is_none()
        && let Some(text) = body_part(msg, rc, &mut budget)
    {
        col = col.push(text);
        if let Some(n) = marks::text_cut(msg) {
            col = col.push(n);
        }
    }
    for a in attachments::attachments(msg, rc, &mut budget) {
        col = col.push(a);
    }
    if let Some(n) = marks::attachments_hidden(msg) {
        col = col.push(n);
    }
    if let Some(b) = blocks {
        col = col.push(b);
    }
    for e in trailer(msg, rc, &mut budget) {
        col = col.push(e);
    }
    let hidden = budget.hidden() || blocks_hidden == Some(true);
    if hidden || rest > 0 {
        col = col.push(more_less(&msg.id, fold::EXPAND_REST, hidden, rest > 0, rc));
    }
    // One text selection over the whole body (text, attachments, blocks).
    rustket_ui::widget::selectable::scope(col)
        .copy_label(crate::i18n::t!("room_render.copy"))
        .into()
}

/// The text part of `msg` as the first part of the row `budget`: folded
/// (leading blocks, clipped to [`fold::BODY_FOLD_HEIGHT`]) when it is long
/// and not expanded, cut where the budget ends.
fn body_part(
    msg: &Message,
    rc: &RenderCtx<'_>,
    budget: &mut fold::Budget,
) -> Option<Element<'static, RenderMsg>> {
    let root = msg.md.as_deref().filter(|r| !r.is_empty());
    if root.is_none() && msg.msg.trim().is_empty() {
        return None;
    }
    let level = rc.state.level(&msg.id, fold::EXPAND_BODY);
    let fold::Shown::Upto(chars) = budget.next(level) else {
        return None;
    };
    let height = rc.interactive && level == 0 && fold::body_folds(msg, rc.use_real_names);
    let parsed = root.is_none().then(|| dropped_md(msg, chars)).flatten();
    let (text, spent) = match root.or(parsed.as_ref().map(|(t, _)| t.as_slice())) {
        Some(root) => {
            let shown = if height {
                &root[..fold::folded_blocks(root, msg, rc.use_real_names)]
            } else {
                root
            };
            let (el, mut spent) = md::blocks(shown, msg, rc, chars, level == 0, height);
            spent.cut |= parsed.as_ref().is_some_and(|(_, left_out)| *left_out);
            (el, spent)
        }
        None => md::plain_paragraph(msg, rc, chars),
    };
    budget.spend(spent.used);
    Some(part_controls(
        text,
        &msg.id,
        fold::EXPAND_BODY,
        level,
        height,
        spent.cut,
        rc,
    ))
}

/// The tree of a body whose server `md` the gate dropped (`md_dropped`):
/// its first `chars` characters parsed as Rocket.Chat markdown, as a quote's
/// text is, and whether characters were left out. `None` otherwise, and for
/// a body over [`rustket_core::markdown::MAX_PARSE_BYTES`] (shown plain).
fn dropped_md(msg: &Message, chars: usize) -> Option<(rocketchat::models::md::Root, bool)> {
    if !msg.bounded.md_dropped || msg.msg.len() > rustket_core::markdown::MAX_PARSE_BYTES {
        return None;
    }
    let tree = crate::e2e::markdown::parse_start(&msg.msg, chars);
    let left_out = char_prefix(&msg.msg, chars).len() < msg.msg.len();
    (!tree.is_empty()).then_some((tree, left_out))
}

/// `el`, a part of a row, with its "Show more" (it was cut, or `height`:
/// clipped to [`fold::BODY_FOLD_HEIGHT`]) and "Show less" (it was
/// expanded) links.
fn part_controls(
    el: Element<'static, RenderMsg>,
    mid: &str,
    key: usize,
    level: u32,
    height: bool,
    cut: bool,
    rc: &RenderCtx<'_>,
) -> Element<'static, RenderMsg> {
    use iced::widget::container;
    let Some(links) = part_controls_line(mid, key, level, cut || height, rc) else {
        return el;
    };
    let el = if height {
        container(el)
            .max_height(fold::BODY_FOLD_HEIGHT)
            .clip(true)
            .into()
    } else {
        el
    };
    column![el, links].spacing(SPACE_1).into()
}

/// The "Show more" / "Show less" links of a part, if it has either.
fn part_controls_line(
    mid: &str,
    key: usize,
    level: u32,
    more: bool,
    rc: &RenderCtx<'_>,
) -> Option<Element<'static, RenderMsg>> {
    (more || level > 0).then(|| more_less(mid, key, more, level > 0, rc))
}

/// "Show more" (one more step of part `key`) and "Show less" (fold it
/// again) links; "Show more" is inert unless the caller is interactive or its
/// state expands ([`RenderState::reading`]).
fn more_less(
    mid: &str,
    key: usize,
    more: bool,
    less: bool,
    rc: &RenderCtx<'_>,
) -> Element<'static, RenderMsg> {
    use iced::widget::{button, row};
    let active = rc.interactive || rc.state.expands;
    let link = |label: std::borrow::Cow<'_, str>, on: Option<RenderMsg>| {
        button(
            rustket_ui::widget::text(label.into_owned())
                .size(rustket_ui::theme::TEXT_SMALL)
                .font(rustket_ui::theme::font_semibold()),
        )
        .padding(0)
        .style(rustket_ui::style::button_link)
        .on_press_maybe(on)
    };
    let mut r = row![].spacing(rustket_ui::theme::SPACE_3);
    if more {
        r = r.push(link(
            crate::i18n::t!("room_render.show_more"),
            active.then(|| RenderMsg::ShowMore(mid.to_owned(), key)),
        ));
    }
    if less && active {
        r = r.push(link(
            crate::i18n::t!("room_render.show_less"),
            Some(RenderMsg::ToggleExpanded(mid.to_owned(), key)),
        ));
    }
    r.into()
}

/// The `video_conf` block of a `videoconf` message (`crate::videoconf`).
pub fn video_conf(msg: &Message, rc: &RenderCtx<'_>) -> Option<Element<'static, RenderMsg>> {
    crate::videoconf::block::view(msg, rc)
}

/// The account's highlight words (`highlights` preference of `/me`, blank
/// ones dropped).
pub(crate) fn highlight_words(ws: &Workspace) -> Vec<String> {
    crate::desktop::user_pref(ws, "highlights")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// An `md` tree that is not a message's own (UIKit `mrkdwn` text objects,
/// parsed by `crate::uikit`); `mid` keys spoilers. It lays out at most
/// `chars` characters (what is left of the row; `usize::MAX`: no budget)
/// and says how many it used and whether something was cut.
pub fn md_tree(
    root: &[rocketchat::models::md::Block],
    mid: &str,
    rc: &RenderCtx<'_>,
    chars: usize,
) -> (Element<'static, RenderMsg>, fold::Spent) {
    let cx = md::Cx::new(rc, mid, None);
    cx.start_part(chars, false);
    let el = md::blocks_for(root, &cx);
    (el, cx.spent_of(chars))
}

/// An `md` tree at `size` (UIKit context items): a single paragraph keeps
/// the size, anything else renders like [`md_tree`].
pub fn md_tree_sized(
    root: &[rocketchat::models::md::Block],
    mid: &str,
    rc: &RenderCtx<'_>,
    size: f32,
    chars: usize,
) -> (Element<'static, RenderMsg>, fold::Spent) {
    let cx = md::Cx::new(rc, mid, None);
    cx.start_part(chars, false);
    let el = match root {
        [rocketchat::models::md::Block::Paragraph { value }] => {
            md::inline_paragraph(value, &cx, size)
        }
        _ => md::blocks_for(root, &cx),
    };
    (el, cx.spent_of(chars))
}

/// Room id for a `#channel` mention ([`RenderMsg::OpenRoom`]): a joined
/// room with that name (or display name); a room id is accepted as well.
pub fn resolve_room(ws: &Workspace, target: &str) -> Option<String> {
    let target = target.trim().trim_start_matches('#');
    if ws.room(target).is_some() {
        return Some(target.to_owned());
    }
    ws.rooms()
        .values()
        .find(|e| e.name() == target)
        .or_else(|| ws.rooms().values().find(|e| e.fname() == Some(target)))
        .map(|e| e.rid().to_owned())
}

/// Image URLs the link previews of `urls` show (at most one per preview,
/// of the previews [`attachments::link_previews`] shows).
pub fn preview_images(
    urls: &[rocketchat::models::MessageUrl],
) -> impl Iterator<Item = String> + '_ {
    urls.iter()
        .filter(|u| u.ignore_parse != Some(true))
        .filter_map(attachments::preview_data)
        .take(attachments::MAX_LINK_PREVIEWS)
        .filter_map(|d| d.image.as_deref().and_then(safe_url))
}

/// Plural category of `n` in the current locale for keys with
/// `_one`/`_few`/`_many` forms (English `few` texts equal `many`).
pub fn plural(n: u64) -> &'static str {
    plural_for(&rust_i18n::locale(), n)
}

/// [`plural`] for `locale`, by its plural rule ([`crate::i18n::plural_rule`]).
pub fn plural_for(locale: &str, n: u64) -> &'static str {
    crate::i18n::plural_rule(locale).category(n)
}

/// The first `max_chars` characters of `s`.
pub fn char_prefix(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((cut, _)) => &s[..cut],
        None => s,
    }
}

/// The first `max_chars` characters of [`plain_text`], read only as far
/// as they go.
pub fn plain_text_prefix(msg: &Message, max_chars: usize) -> String {
    or_attachment(msg, msg.plain_text_prefix(max_chars), max_chars)
}

/// [`plain_text_prefix`] without the links of quoted messages
/// ([`Message::preview_text`]), also those in the source of a quoted message
/// that quotes: excerpts and titles.
pub fn excerpt(msg: &Message, max_chars: usize) -> String {
    let s = msg.preview_text(max_chars);
    if !s.trim().is_empty() {
        return s;
    }
    let quoted = or_attachment(msg, s, max_chars);
    rocketchat::models::without_quote_links(&quoted).into_owned()
}

/// What one line says of a message whose text is nothing but quote links (it
/// was forwarded without a comment): the start of the quoted text, else the
/// address of the quoted message. `None` for any other message, and for an
/// encrypted one that is not shown decrypted: its attachments are not to be
/// trusted.
pub fn quoted_line(msg: &Message, max_chars: usize) -> Option<String> {
    let address = rocketchat::models::lone_quote_address(char_prefix(&msg.msg, max_chars))?;
    if crate::e2e::shown::undecrypted(msg) {
        return None;
    }
    let quoted = excerpt(msg, max_chars);
    Some(if quoted.trim().is_empty() {
        address.to_owned()
    } else {
        quoted
    })
}

/// `s`, or when it is blank the start of the first attachment's text.
fn or_attachment(msg: &Message, s: String, max_chars: usize) -> String {
    if s.trim().is_empty()
        && let Some(a) = msg.attachments.as_ref().and_then(|a| a.first())
    {
        return a
            .description
            .as_deref()
            .or(a.text.as_deref())
            .or(a.title.as_deref())
            .map(|t| char_prefix(t, max_chars).to_owned())
            .unwrap_or_default();
    }
    s
}

/// Copy of `msg` as plain text (for "Copy text").
pub fn plain_text(msg: &Message) -> String {
    let mut s = msg.plain_text();
    if s.trim().is_empty()
        && let Some(a) = msg.attachments.as_ref().and_then(|a| a.first())
    {
        s = a
            .description
            .clone()
            .or_else(|| a.text.clone())
            .or_else(|| a.title.clone())
            .unwrap_or_default();
    }
    // Copied as it is shown.
    rustket_ui::widget::text::shown_cow(s.into()).into_owned()
}

/// Whether [`plain_text`] of `msg` is only a beginning: its body was cut,
/// or (an empty body) a text of the first attachment.
pub fn plain_text_cut(msg: &Message) -> bool {
    if msg.plain_text().trim().is_empty() {
        msg.bounded.cut_attachments.contains(&0)
    } else {
        msg.bounded.text_cut.is_some()
    }
}

/// Bytes of a text a row key reads: its length and both ends.
const KEY_WINDOW: usize = 1024;

/// Hashes the length and both ends of `s` ([`KEY_WINDOW`] bytes each).
fn hash_window(s: &str, h: &mut impl Hasher) {
    let b = s.as_bytes();
    b.len().hash(h);
    if b.len() <= 2 * KEY_WINDOW {
        b.hash(h);
    } else {
        b[..KEY_WINDOW].hash(h);
        b[b.len() - KEY_WINDOW..].hash(h);
    }
}

/// Key for `lazy` rows: what in a message changes its rendering, read in
/// bounded parts. `updated_at` changes with every edit, reaction, thread
/// reply and pin on the server; the text stands in by its length and
/// ends, the reactions by their counts and whether `me` (username) is
/// among them, the followers by their count, the first three (the
/// avatars shown) and whether `me_id` follows.
pub fn message_key(msg: &Message, me: Option<&str>, me_id: Option<&str>) -> u64 {
    let mut h = DefaultHasher::new();
    hash_window(&msg.id, &mut h);
    msg.updated_at.map(|d| d.timestamp_millis()).hash(&mut h);
    hash_window(&msg.msg, &mut h);
    // E2E state marker (pending, decrypted by this process, …).
    msg.e2e
        .as_deref()
        .map(|e| hash_window(e, &mut h))
        .hash(&mut h);
    msg.tcount.hash(&mut h);
    msg.tlm.map(|d| d.timestamp_millis()).hash(&mut h);
    msg.dcount.hash(&mut h);
    msg.pinned.hash(&mut h);
    msg.starred.as_ref().map(Vec::len).hash(&mut h);
    msg.temp.hash(&mut h);
    if let Some(r) = &msg.reactions {
        r.len().hash(&mut h);
        for (k, v) in r {
            hash_window(k, &mut h);
            rustket_core::own_state::reaction_count(msg, k).hash(&mut h);
            me.is_some_and(|me| v.usernames.iter().any(|u| u == me))
                .hash(&mut h);
        }
    }
    if let Some(r) = &msg.replies {
        r.len().hash(&mut h);
        for uid in r.iter().take(3) {
            hash_window(uid, &mut h);
        }
        me_id
            .is_some_and(|me| r.iter().any(|u| u == me))
            .hash(&mut h);
    } else {
        0xffu8.hash(&mut h);
    }
    hash_drawn_marks(msg, &mut h);
    h.finish()
}

/// The marks that change what a row draws: its notes and the "+N" chip
/// (reaction totals go in through the counts).
fn hash_drawn_marks(msg: &Message, h: &mut impl Hasher) {
    let b = &msg.bounded;
    b.text_cut.is_some().hash(h);
    b.cut_attachments.hash(h);
    b.more_attachments.hash(h);
    b.more_reactions.hash(h);
    b.part_hidden.hash(h);
    b.encrypted_too_large.hash(h);
}

#[cfg(test)]
mod budget_tests;
#[cfg(test)]
mod marks_tests;
#[cfg(test)]
mod selection_tests;

#[cfg(test)]
mod state_tests {
    use super::{RenderMsg, RenderState, fold};

    #[test]
    fn expanded_toggles_change_the_key_and_are_forgotten() {
        let mut st = RenderState::new();
        let k0 = st.key("m");
        assert!(st.handle(&RenderMsg::ToggleExpanded("m".into(), 0)));
        assert!(st.is_expanded("m", 0));
        let k1 = st.key("m");
        assert_ne!(k0, k1);
        assert!(st.handle(&RenderMsg::ToggleExpanded("m".into(), fold::EXPAND_BODY)));
        assert_ne!(st.key("m"), k1);
        // Another message's key is unaffected.
        assert_eq!(st.key("n"), RenderState::new().key("n"));
        st.forget("m");
        assert!(!st.is_expanded("m", 0));
        assert_eq!(st.key("m"), k0);
    }

    /// "Show more" raises a part's level, each level its own key; "Show
    /// less" (the toggle) and forgetting the message fold it again.
    #[test]
    fn show_more_levels() {
        let mut st = RenderState::new();
        let k0 = st.key("m");
        assert!(st.handle(&RenderMsg::ShowMore("m".into(), fold::EXPAND_REST)));
        let k1 = st.key("m");
        assert!(st.handle(&RenderMsg::ShowMore("m".into(), fold::EXPAND_REST)));
        assert_eq!(st.level("m", fold::EXPAND_REST), 2);
        assert!(st.key("m") != k1 && k1 != k0);
        assert!(st.handle(&RenderMsg::ToggleExpanded("m".into(), fold::EXPAND_REST)));
        assert_eq!(st.level("m", fold::EXPAND_REST), 0);
        assert_eq!(st.key("m"), k0);
        assert!(st.handle(&RenderMsg::ShowMore("m".into(), fold::expand_attachment(3))));
        st.forget("m");
        assert_eq!(st.key("m"), k0);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod key_tests {
    use super::message_key;
    use rocketchat::RcDate;
    use rocketchat::models::{Message, Reaction};

    fn msg(text: String, users: &[&str]) -> Message {
        Message {
            id: "m1".into(),
            msg: text,
            updated_at: RcDate::from_millis(1_000),
            reactions: Some(
                [(
                    ":tada:".to_owned(),
                    Reaction {
                        usernames: users.iter().map(|u| (*u).to_owned()).collect(),
                        names: None,
                    },
                )]
                .into(),
            ),
            ..Default::default()
        }
    }

    /// The row key reads what stands for the text and the reactors, not all
    /// of them: other reactors with the same count and own flag, or text
    /// past its window, do not change it; `updated_at`, the length, the
    /// window, a count and the own flag do.
    #[test]
    fn message_key_reads_a_bounded_part() {
        let long = "a".repeat(100_000);
        let mut edited = long.clone();
        edited.replace_range(50_000..50_001, "b");
        let k = |m: &Message| message_key(m, Some("me"), Some("u-me"));
        let base = msg(long.clone(), &["me", "bob", "carol"]);
        assert_eq!(k(&base), k(&msg(edited, &["me", "bob", "carol"])));
        assert_eq!(k(&base), k(&msg(long.clone(), &["me", "dave", "erin"])));
        assert_ne!(k(&base), k(&msg(long.clone(), &["me", "bob"])));
        assert_ne!(
            k(&base),
            k(&msg(format!("{long}a"), &["me", "bob", "carol"]))
        );
        assert_ne!(
            k(&base),
            k(&msg(format!("b{}", &long[1..]), &["me", "bob", "carol"]))
        );
        let later = Message {
            updated_at: RcDate::from_millis(2_000),
            ..base.clone()
        };
        assert_ne!(k(&base), k(&later));
        // The own flag: the same count without the user.
        assert_ne!(k(&base), k(&msg(long.clone(), &["ann", "bob", "carol"])));
        // Followers: a count, the first three and the own flag.
        let follow = |ids: &[&str]| Message {
            replies: Some(ids.iter().map(|u| (*u).to_owned()).collect()),
            ..base.clone()
        };
        let many = ["a", "b", "c", "d", "e"];
        assert_eq!(k(&follow(&many)), k(&follow(&["a", "b", "c", "x", "y"])));
        assert_ne!(k(&follow(&many)), k(&follow(&["a", "b", "z", "d", "e"])));
        assert_ne!(k(&follow(&many)), k(&follow(&["a", "b", "c", "d", "u-me"])));
        assert_ne!(k(&follow(&many)), k(&follow(&many[..4])));
        assert_ne!(k(&base), k(&follow(&[])));
    }
    /// Excerpts read a prefix: an ordinary message gives its whole plain
    /// text, an attachment stands in for an empty text as before.
    #[test]
    fn plain_text_prefix_matches_plain_text() {
        use super::{plain_text, plain_text_prefix};
        let text = Message {
            msg: "Hello *there*\nsecond line".into(),
            ..Default::default()
        };
        assert_eq!(plain_text_prefix(&text, 4096), plain_text(&text));
        assert_eq!(plain_text_prefix(&text, 5), "Hello");
        let with_att = Message {
            msg: "  ".into(),
            attachments: Some(vec![rocketchat::models::MessageAttachment {
                text: Some("card text".into()),
                title: Some("title".into()),
                ..Default::default()
            }]),
            ..Default::default()
        };
        assert_eq!(plain_text_prefix(&with_att, 4096), plain_text(&with_att));
        assert_eq!(plain_text_prefix(&with_att, 4), "card");
        let long = Message {
            msg: "x".repeat(100_000),
            ..Default::default()
        };
        assert_eq!(plain_text_prefix(&long, 4096).len(), 4096);
    }

    /// An excerpt of a quote reply is its text, of a reply without one the
    /// quoted text; `plain_text_prefix` (a reported message) shows the link.
    #[test]
    fn excerpts_leave_quote_links_out() {
        use super::{excerpt, plain_text_prefix};
        let link = "https://chat.example.com/channel/x?msg=abc";
        let quoting = |msg: String, md: serde_json::Value| -> Message {
            serde_json::from_value(serde_json::json!({
                "_id": "m", "rid": "r", "msg": msg, "md": md,
                "attachments": [{"text": "quoted", "message_link": link}],
            }))
            .unwrap()
        };
        let quote = serde_json::json!({"type": "LINK", "value": {
            "src": {"type": "PLAIN_TEXT", "value": link},
            "label": [{"type": "PLAIN_TEXT", "value": " "}]}});
        let m = quoting(
            format!("[ ]({link}) agreed"),
            serde_json::json!([{"type": "PARAGRAPH", "value": [
                quote.clone(), {"type": "PLAIN_TEXT", "value": " agreed"}]}]),
        );
        assert_eq!(excerpt(&m, 4096), "agreed");
        assert_eq!(plain_text_prefix(&m, 4096), format!("{link} agreed"));
        let raw = Message { md: None, ..m };
        assert_eq!(excerpt(&raw, 4096), "agreed");
        assert_eq!(plain_text_prefix(&raw, 4096), raw.msg);
        let only = quoting(
            format!("[ ]({link})"),
            serde_json::json!([{"type": "PARAGRAPH", "value": [quote]}]),
        );
        assert_eq!(excerpt(&only, 4096), "quoted");
        // The quoted message quotes as well: its source is the attachment's
        // text.
        let mut nested = only;
        nested.attachments.as_mut().unwrap()[0].text = Some(format!("[ ]({link}2)\nagreed"));
        assert_eq!(excerpt(&nested, 4096), "agreed");
    }
}

#[cfg(test)]
mod link_tests;
