//! `md` AST (`@rocket.chat/message-parser`) → iced widgets. Paragraph-level
//! content becomes spans of selectable text blocks
//! (`rustket_ui::widget::selectable::rich`, a drop-in for `rich_text`); blocks
//! become containers. The message body around them is a selection scope
//! (`super::message_body_with`).

use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};

use crate::i18n::t;
use chrono::{DateTime, Local, TimeZone};
use iced::advanced::text::Highlight;
use iced::font::Style as FontStyle;
use iced::widget::scrollable::{Direction, Scrollbar};
use iced::widget::{Column, Row, button, column, container, image, row, scrollable, space, span};
use iced::{Alignment, Color, Element, Font, Length, Padding, border};
use rocketchat::RcDate;
use rocketchat::models::md::{Block, CodeLine, Inline, ListItem, Root, TableCell, TimestampValue};
use rocketchat::models::{ChannelRef, Mention, Message};
use rustket_core::emoji::ResolvedEmoji;
use rustket_ui::Tokens;
use rustket_ui::emoji::{EMOJI_FONT, segments};
use rustket_ui::icon::{self, Icon};
use rustket_ui::style;
use rustket_ui::theme::{
    IndicatorLook, SPACE_1, SPACE_2, SPACE_3, TEXT_BODY, TEXT_CAPTION, TEXT_EMOJI_LARGE,
    TEXT_HEADLINE, TEXT_SMALL, TEXT_SUBTITLE, TEXT_TITLE, font_bold, font_medium, font_mono,
    font_regular, font_semibold, indicator_look, radius_sm,
};
use rustket_ui::widget::selectable::rich;
use rustket_ui::widget::text::{Span, Wrapping, is_blank, label_cow, shown_cow};
use rustket_ui::widget::{
    TooltipPosition, divider, shown_label, shown_name, shown_text, text, tooltip,
};
use serde_json::Value;

use super::fold::{BLOCK_COST, CELL_COST, Spent};
use super::linkify::{find_links, safe_url};
use super::{RenderCtx, RenderMsg, tokens};
use rustket_core::links::{Covers, Hint, Home, Link, Piece, hosts_to_name, stand_beside};

type El = Element<'static, RenderMsg>;
type Sp = Span<'static, RenderMsg>;

/// Deepest block nesting rendered (quotes in quotes …); deeper content is
/// flattened to text.
const MAX_DEPTH: usize = 8;

pub(super) struct Cx<'r, 'a> {
    pub rc: &'r RenderCtx<'a>,
    pub mid: &'r str,
    pub msg: Option<&'r Message>,
    pub me: Option<&'r str>,
    pub t: &'static Tokens,
    /// The indicator look: mention chips and highlight words follow it.
    look: IndicatorLook,
    spoiler: Cell<usize>,
    /// The spoilers of the line being read: one more than their index.
    covers: RefCell<Covers>,
    /// Index of the next code block (fold toggles).
    code: Cell<usize>,
    /// A dropped quote link left whitespace behind: trim the next text.
    trim_next: Cell<bool>,
    /// Highlight words marked in plain text ([`Cx::with_highlights`]).
    words: rustket_core::highlight::Highlights,
    /// Lookups into `msg`, built on first use: one pass over its lists per
    /// tree instead of one per node.
    quote_links: OnceCell<HashSet<&'r str>>,
    home: OnceCell<Home>,
    mentions: OnceCell<Mentions<'r>>,
    channels: OnceCell<HashMap<&'r str, &'r ChannelRef>>,
    /// Characters the current part of the row may still lay out
    /// ([`super::fold::Budget`]); `usize::MAX`: no budget.
    left: Cell<usize>,
    /// Something was cut by the budget or a folded clip.
    cut: Cell<bool>,
    /// The part is folded: tables, code lines and KaTeX are clipped.
    clips: Cell<bool>,
    /// Items one list builds: fewer while the body is folded by its height.
    max_items: Cell<usize>,
    /// Addresses of the pictures the row has paid for ([`Cx::charge_picture`]).
    pictures: RefCell<HashSet<String>>,
}

/// The mentions of a message by what each look looks them up by.
#[derive(Default)]
struct Mentions<'r> {
    /// The first entry per username (the Rustket look).
    exact: HashMap<&'r str, &'r Mention>,
    /// The first user per ASCII-folded username and the first team per
    /// name, with their positions (the Rocket.Chat look takes the earlier).
    folded: HashMap<String, (usize, &'r Mention)>,
    teams: HashMap<&'r str, (usize, &'r Mention)>,
}

impl<'r> Mentions<'r> {
    fn new(list: &'r [Mention]) -> Self {
        let mut m = Self::default();
        for (i, x) in list.iter().enumerate() {
            if let Some(u) = x.username.as_deref() {
                m.exact.entry(u).or_insert(x);
            }
            if x.kind.as_deref() == Some("team") {
                if let Some(n) = x.name.as_deref() {
                    m.teams.entry(n).or_insert((i, x));
                }
            } else if let Some(u) = x.username.as_deref() {
                m.folded.entry(u.to_ascii_lowercase()).or_insert((i, x));
            }
        }
        m
    }

    /// The first entry the Rocket.Chat look resolves `name` to: a team
    /// of that name or a user of that username (ASCII case ignored).
    fn resolve(&self, name: &str) -> Option<&'r Mention> {
        let team = self.teams.get(name);
        let user = self
            .folded
            .get(&name.trim_start_matches('@').to_ascii_lowercase());
        match (team, user) {
            (Some(t), Some(u)) => Some(if t.0 < u.0 { t.1 } else { u.1 }),
            (Some(x), None) | (None, Some(x)) => Some(x.1),
            (None, None) => None,
        }
    }
}

/// Most characters of a name a mention span shows.
const MENTION_NAME_CHARS: usize = 64;

/// `name` cut to [`MENTION_NAME_CHARS`] characters plus "…".
fn mention_name(name: &str) -> Cow<'_, str> {
    match name.char_indices().nth(MENTION_NAME_CHARS) {
        Some((cut, _)) => Cow::Owned(format!("{}…", &name[..cut])),
        None => Cow::Borrowed(name),
    }
}

impl<'r, 'a> Cx<'r, 'a> {
    pub fn new(rc: &'r RenderCtx<'a>, mid: &'r str, msg: Option<&'r Message>) -> Self {
        Self {
            rc,
            mid,
            msg,
            me: rc.workspace.username(),
            t: tokens(),
            look: indicator_look(),
            spoiler: Cell::new(0),
            covers: RefCell::default(),
            code: Cell::new(0),
            trim_next: Cell::new(false),
            words: Default::default(),
            quote_links: OnceCell::new(),
            home: OnceCell::new(),
            mentions: OnceCell::new(),
            channels: OnceCell::new(),
            left: Cell::new(usize::MAX),
            cut: Cell::new(false),
            clips: Cell::new(false),
            max_items: Cell::new(usize::MAX),
            pictures: RefCell::default(),
        }
    }

    /// Starts a part of the row that may lay out `chars` characters;
    /// `clips`: it is folded.
    pub fn start_part(&self, chars: usize, clips: bool) {
        self.left.set(chars);
        self.cut.set(false);
        self.clips.set(clips);
    }

    /// Characters the part has laid out since [`Cx::start_part`] gave it
    /// `chars`.
    pub fn used(&self, chars: usize) -> usize {
        chars.saturating_sub(self.left.get())
    }

    /// Whether the part was cut (by the budget or a folded clip).
    pub fn was_cut(&self) -> bool {
        self.cut.get()
    }

    /// Whether the budget is spent; marks the part cut, since something
    /// is left out.
    fn spent(&self) -> bool {
        let spent = self.left.get() == 0;
        if spent {
            self.cut.set(true);
        }
        spent
    }

    /// Takes `n` characters for a widget; `false` when the budget does not
    /// have them: the widget and what comes after it are left out.
    pub fn charge(&self, n: usize) -> bool {
        let left = self.left.get();
        if left == usize::MAX {
            return true;
        }
        if left < n {
            self.left.set(0);
            self.cut.set(true);
            return false;
        }
        self.left.set(left - n);
        true
    }

    /// Whether the budget has `n` characters for a widget, not taken from it;
    /// when it has not, it is spent.
    pub fn fits(&self, n: usize) -> bool {
        self.left.get() >= n || self.charge(n)
    }

    /// The hosts of the account's server.
    pub fn home(&self) -> &Home {
        self.home.get_or_init(|| {
            let site = self.rc.workspace.settings().str("Site_Url");
            Home::new(self.rc.server, site)
        })
    }

    /// [`Cx::charge`] of the picture at `url` and `n` characters more; what
    /// shows the same address after it has it already.
    pub fn charge_picture(&self, url: String, n: usize) -> bool {
        let paid = self.charge(super::fold::PICTURE_COST + n);
        if paid {
            self.pictures.borrow_mut().insert(url);
        }
        paid
    }

    /// Whether the row has paid for the picture at `url`.
    pub fn has_picture(&self, url: &str) -> bool {
        self.pictures.borrow().contains(url)
    }

    /// The tree of what the budget still allows of `s`, not taken from it.
    pub fn parse(&self, s: &str) -> Root {
        let left = self.left.get();
        if super::char_prefix(s, left).len() < s.len() {
            self.cut.set(true);
        }
        crate::e2e::markdown::parse_start(s, left)
    }

    /// The part of `s` the budget still allows, taken from it.
    pub fn take<'s>(&self, s: &'s str) -> &'s str {
        let left = self.left.get();
        if left == usize::MAX {
            return s;
        }
        let p = super::char_prefix(s, left);
        if p.len() < s.len() {
            self.cut.set(true);
        }
        self.left.set(left - p.chars().count());
        p
    }

    /// [`Cx::take`] of `s` as it is shown: what looks for links and words in
    /// a text, or compares it with an address, sees what the reader sees.
    /// Charged for what was read.
    fn shown<'s>(&self, s: &'s str) -> Cow<'s, str> {
        shown_text(self.take(s))
    }

    /// `s` cut to `max` characters while the part is folded.
    fn clip<'s>(&self, s: &'s str, max: usize) -> &'s str {
        if !self.clips.get() {
            return s;
        }
        let p = super::char_prefix(s, max);
        if p.len() < s.len() {
            self.cut.set(true);
        }
        p
    }

    /// Runs `f` with at most `max` characters of the budget while folded
    /// (table cells).
    fn within<R>(&self, max: usize, f: impl FnOnce() -> R) -> R {
        if !self.clips.get() {
            return f();
        }
        let outer = self.left.get();
        let inner = outer.min(max);
        self.left.set(inner);
        let r = f();
        let used = inner - self.left.get();
        if outer != usize::MAX {
            self.left.set(outer - used);
        } else {
            self.left.set(usize::MAX);
        }
        r
    }

    /// Pushes `s` cut to what the budget allows: nothing once it is spent,
    /// and never a span without text, which would cost nothing.
    fn push(&self, out: &mut Vec<Sp>, mut s: Sp) {
        let full = s.text.len();
        let n = self.take(&s.text).len();
        if n == 0 {
            return;
        }
        if n < full {
            s.text = Cow::Owned(s.text[..n].to_owned());
        }
        s.text = shown_cow(std::mem::take(&mut s.text));
        if let Some(RenderMsg::OpenUrl(_)) = s.link {
            s.text = label_cow(s.text);
        }
        if !s.text.is_empty() {
            out.push(s);
        }
    }

    /// Whether `src` is the address of one of the message's quotes: its card
    /// stands for it and names where it leads.
    fn is_quote_link(&self, src: &str) -> bool {
        self.quote_links
            .get_or_init(|| {
                self.msg
                    .and_then(|m| m.attachments.as_ref())
                    .into_iter()
                    .flatten()
                    .filter_map(|a| a.message_link.as_deref())
                    .collect()
            })
            .contains(src)
    }

    fn mentions(&self) -> &Mentions<'r> {
        self.mentions.get_or_init(|| {
            Mentions::new(
                self.msg
                    .and_then(|m| m.mentions.as_deref())
                    .unwrap_or_default(),
            )
        })
    }

    /// The first channel of the message named `name`.
    fn channel(&self, name: &str) -> Option<&'r ChannelRef> {
        self.channels
            .get_or_init(|| {
                let mut map = HashMap::new();
                for c in self
                    .msg
                    .and_then(|m| m.channels.as_deref())
                    .unwrap_or_default()
                {
                    if let Some(n) = c.name.as_deref() {
                        map.entry(n).or_insert(c);
                    }
                }
                map
            })
            .get(name)
            .copied()
    }

    /// Marks the user's highlight words in the text of `msg` when someone
    /// else sent it (the row gets the mention highlight too,
    /// `crate::room::timeline::row::highlights_row`). Only words the raw
    /// text matches, as the server and the row see it: `_word_` (italic)
    /// does not count there, so it is not marked either. The Rocket.Chat
    /// look marks the user's own messages too.
    pub fn with_highlights(mut self, msg: &Message) -> Self {
        let own = self.rc.workspace.user_id().is_some_and(|id| id == msg.u.id)
            && self.look == IndicatorLook::Rustket;
        if !own && !msg.is_system() {
            let words = super::highlight_words(self.rc.workspace);
            if !words.is_empty() {
                self.words = rustket_core::highlight::Highlights::cached(&words).matching(&msg.msg);
            }
        }
        self
    }

    /// Spoiler and code block indices go on from `base` (each card has its
    /// own range, apart from the message text's).
    pub fn number_from(&self, base: usize) {
        self.spoiler.set(base);
        self.code.set(base);
    }

    /// Leaves out `list` (at `depth`): what comes after it keeps its indices.
    fn pass(&self, list: &[Block], depth: usize) {
        let (code, spoilers) = numbered(list, depth);
        self.code.set(self.code.get() + code);
        self.pass_spoilers(spoilers);
    }

    fn pass_spoilers(&self, n: usize) {
        self.spoiler.set(self.spoiler.get() + n);
    }

    /// Whether item `i` of a list is one too many for a folded body.
    fn folds_item(&self, i: usize) -> bool {
        let folds = i >= self.max_items.get();
        if folds {
            self.cut.set(true);
        }
        folds
    }

    fn next_code(&self) -> usize {
        let i = self.code.get();
        self.code.set(i + 1);
        i
    }

    fn spoiler_shown(&self, idx: usize) -> bool {
        !self.rc.interactive || self.rc.state.is_revealed(self.mid, idx)
    }

    fn spoiler_toggle(&self, idx: usize) -> Option<RenderMsg> {
        self.rc
            .interactive
            .then(|| RenderMsg::ToggleSpoiler(self.mid.to_owned(), idx))
    }

    /// The index of `spoiler` (of [`Cx::covers`]) when it is covered.
    fn covered(&self, spoiler: usize) -> Option<usize> {
        let idx = spoiler.checked_sub(1)?;
        (!self.spoiler_shown(idx)).then_some(idx)
    }

    fn next_spoiler(&self) -> usize {
        let i = self.spoiler.get();
        self.spoiler.set(i + 1);
        i
    }
}

/// Inherited inline formatting.
#[derive(Clone, Default)]
struct Fmt {
    bold: bool,
    italic: bool,
    strike: bool,
    link: Option<RenderMsg>,
    color: Option<Color>,
    background: Option<Color>,
    size: Option<f32>,
}

/// `cover` composited onto `room`: opaque, so glyphs drawn in it on a
/// background of it stay hidden even when the theme gives it alpha.
fn spoiler_cover(cover: Color, room: Color) -> Color {
    if cover.a >= 1.0 {
        return cover;
    }
    Color {
        a: 1.0,
        ..rustket_ui::palette::mix(room, cover, cover.a)
    }
}

impl Fmt {
    fn font(&self) -> Font {
        self.styled(if self.bold {
            font_bold()
        } else {
            font_regular()
        })
    }

    /// The theme's semibold face, italic when this span is.
    fn semibold(&self) -> Font {
        self.styled(font_semibold())
    }

    fn styled(&self, font: Font) -> Font {
        Font {
            style: if self.italic {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            },
            ..font
        }
    }
}

impl Cx<'_, '_> {
    /// What the part started with `chars` laid out.
    pub fn spent_of(&self, chars: usize) -> Spent {
        Spent {
            used: self.used(chars),
            cut: self.was_cut(),
        }
    }
}

/// Renders a whole `md` root as a part of the row that may lay out `chars`
/// characters (`clips`: folded; `height`: also clipped to
/// [`super::fold::BODY_FOLD_HEIGHT`]).
pub(super) fn blocks(
    root: &[Block],
    msg: &Message,
    rc: &RenderCtx<'_>,
    chars: usize,
    clips: bool,
    height: bool,
) -> (El, Spent) {
    let cx = Cx::new(rc, &msg.id, Some(msg)).with_highlights(msg);
    cx.start_part(chars, clips);
    if height {
        cx.max_items.set(super::fold::FOLDED_ITEMS);
    }
    let el = block_list(root, &cx, 0);
    (el, cx.spent_of(chars))
}

/// Renders an `md` root that is not the message's own (attachment text).
pub(super) fn blocks_for(root: &[Block], cx: &Cx<'_, '_>) -> El {
    block_list(root, cx, 0)
}

/// One paragraph of inline nodes at `size`, as wide as its text (UIKit
/// context items, which share a row).
pub(super) fn inline_paragraph(value: &[Inline], cx: &Cx<'_, '_>, size: f32) -> El {
    rich(inline_spans(value, cx))
        .on_link_click(|m: RenderMsg| m)
        .size(size)
        .wrapping(Wrapping::WordOrGlyph)
        .into()
}

/// The text of `msg` with clickable URLs (messages without `md`), as a
/// part of the row that may lay out `chars` characters.
pub(super) fn plain_paragraph(msg: &Message, rc: &RenderCtx<'_>, chars: usize) -> (El, Spent) {
    let cx = Cx::new(rc, &msg.id, None).with_highlights(msg);
    cx.start_part(chars, false);
    let mut spans = Vec::new();
    push_linkified(&mut spans, &cx.shown(&msg.msg), &Fmt::default(), &cx);
    name_hosts(&mut spans, &cx);
    (paragraph(spans, TEXT_BODY), cx.spent_of(chars))
}

/// Markdown text without an `md` AST (attachment text, pretext, fields,
/// upload descriptions), rendered with [`mrkdwn_spans`].
pub(super) fn mrkdwn_paragraph(text: &str, cx: &Cx<'_, '_>, size: f32, bold: bool) -> El {
    let mut spans = Vec::new();
    let fmt = Fmt {
        bold,
        ..Fmt::default()
    };
    mrkdwn_spans(&mut spans, &cx.shown(text), &fmt, cx, 0);
    name_hosts(&mut spans, cx);
    paragraph(spans, size)
}

/// Longest text parsed for markup; longer texts are shown plain (linkified).
const MRKDWN_MAX_BYTES: usize = 64 * 1024;

/// Emphasis delimiters, longest first.
const DELIMS: [&str; 6] = ["**", "__", "~~", "*", "_", "~"];

/// The first of the sorted positions `v` at or after `from`.
fn first_from(v: &[usize], from: usize) -> Option<usize> {
    v.get(v.partition_point(|p| *p < from)).copied()
}

/// Whether one of the sorted positions `v` lies in `a..b`.
fn any_in(v: &[usize], a: usize, b: usize) -> bool {
    first_from(v, a).is_some_and(|p| p < b)
}

/// Positions of everything [`mrkdwn_spans`] looks for, computed once per
/// text so each candidate is checked in logarithmic time: the whole parse
/// stays linear whatever the input (hostile attachment texts must not
/// freeze the UI thread).
struct Marks {
    newlines: Vec<usize>,
    spaces: Vec<usize>,
    ticks: Vec<usize>,
    link_mids: Vec<usize>,
    parens: Vec<usize>,
    lts: Vec<usize>,
    gts: Vec<usize>,
    /// Per [`DELIMS`] entry: where it can close a span (no space right
    /// before it; for `_` no word character right after it; a single
    /// delimiter not doubled).
    closers: [Vec<usize>; 6],
}

impl Marks {
    fn new(text: &str) -> Self {
        let at = |pat: &str| text.match_indices(pat).map(|(i, _)| i).collect::<Vec<_>>();
        let closers = DELIMS.map(|d| {
            text.match_indices(d)
                .map(|(p, _)| p)
                .filter(|&p| {
                    let before_ok = text[..p]
                        .chars()
                        .next_back()
                        .is_some_and(|c| !c.is_whitespace());
                    let after = &text[p + d.len()..];
                    let after_ok = !d.starts_with('_') || !after.starts_with(char::is_alphanumeric);
                    let doubled = d.len() == 1 && after.starts_with(d);
                    before_ok && after_ok && !doubled
                })
                .collect()
        });
        Self {
            newlines: at("\n"),
            spaces: text
                .char_indices()
                .filter(|(_, c)| c.is_whitespace())
                .map(|(i, _)| i)
                .collect(),
            ticks: at("`"),
            link_mids: at("]("),
            parens: at(")"),
            lts: at("<"),
            gts: at(">"),
            closers,
        }
    }

    /// Byte index of the closing `DELIMS[d]` for an opening one ending at
    /// `from`: non-empty content on one line that does not start or end
    /// with a space, and (for `_`) no word character right after it.
    fn closing(&self, text: &str, from: usize, d: usize) -> Option<usize> {
        let rest = &text[from..];
        if rest.starts_with(char::is_whitespace) || rest.starts_with(DELIMS[d]) {
            return None;
        }
        let end = first_from(&self.closers[d], from + 1)?;
        (!any_in(&self.newlines, from, end)).then_some(end)
    }
}

/// A small markdown subset like the web's `MarkdownText` for attachments:
/// `**b**`/`*b*`, `__i__`/`_i_`, `~~s~~`/`~s~`, `` `code` ``,
/// `[label](url)`, `<url|label>`, bare URLs and line breaks.
fn mrkdwn_spans(out: &mut Vec<Sp>, text: &str, fmt: &Fmt, cx: &Cx<'_, '_>, depth: usize) {
    if depth > 4 || text.len() > MRKDWN_MAX_BYTES {
        push_linkified(out, text, fmt, cx);
        return;
    }
    let marks = Marks::new(text);
    let mut plain = 0;
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        let prev_word = text[..i]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric);
        type Emit<'e> = Box<dyn FnOnce(&mut Vec<Sp>) + 'e>;
        let mut matched: Option<(usize, Emit<'_>)> = None;
        if rest.starts_with('`') {
            if let Some(end) = first_from(&marks.ticks, i + 1).filter(|e| *e > i + 1) {
                let code = text[i + 1..end].to_owned();
                let f = fmt.clone();
                let t = cx.t;
                matched = Some((
                    end + 1 - i,
                    Box::new(move |o| o.push(code_span(&code, t, &f))),
                ));
            }
        } else if rest.starts_with('[') {
            if let Some(mid) = first_from(&marks.link_mids, i)
                && let Some(close) = first_from(&marks.parens, mid + 2)
                && !any_in(&marks.newlines, i + 1, mid)
                && !any_in(&marks.spaces, mid + 2, close)
            {
                let label = &text[i + 1..mid];
                let src = &text[mid + 2..close];
                let target = safe_url(src);
                let f = Fmt {
                    color: target.is_some().then_some(cx.t.link).or(fmt.color),
                    link: target.map(opens),
                    ..fmt.clone()
                };
                let (label, src) = (label.to_owned(), src.to_owned());
                matched = Some((
                    close + 1 - i,
                    Box::new(move |o| {
                        if label.trim().is_empty() {
                            push_text(o, &src, &f);
                        } else {
                            mrkdwn_spans(o, &label, &f, cx, depth + 1);
                        }
                    }),
                ));
            }
        } else if rest.starts_with('<') {
            // A target never contains `<`: each `>` closes at most one
            // candidate, which keeps the scan linear.
            if let Some(close) = first_from(&marks.gts, i)
                && !any_in(&marks.lts, i + 1, close)
            {
                let inner = &text[i + 1..close];
                let (src, label) = inner.split_once('|').unwrap_or((inner, inner));
                if let Some(target) = safe_url(src).filter(|_| !src.contains(char::is_whitespace)) {
                    let f = Fmt {
                        link: Some(opens(target)),
                        color: Some(cx.t.link),
                        ..fmt.clone()
                    };
                    let label = label.to_owned();
                    matched = Some((close + 1 - i, Box::new(move |o| push_text(o, &label, &f))));
                }
            }
        } else if !prev_word {
            for (d, delim) in DELIMS.into_iter().enumerate() {
                if !rest.starts_with(delim) {
                    continue;
                }
                if let Some(end) = marks.closing(text, i + delim.len(), d) {
                    let inner = text[i + delim.len()..end].to_owned();
                    let f = match delim.as_bytes()[0] {
                        b'*' => Fmt {
                            bold: true,
                            ..fmt.clone()
                        },
                        b'_' => Fmt {
                            italic: true,
                            ..fmt.clone()
                        },
                        _ => Fmt {
                            strike: true,
                            ..fmt.clone()
                        },
                    };
                    matched = Some((
                        end + delim.len() - i,
                        Box::new(move |o| mrkdwn_spans(o, &inner, &f, cx, depth + 1)),
                    ));
                }
                break;
            }
        }
        match matched {
            Some((len, emit)) => {
                if plain < i {
                    push_linkified(out, &text[plain..i], fmt, cx);
                }
                emit(out);
                i += len;
                plain = i;
            }
            None => i += rest.chars().next().map_or(1, char::len_utf8),
        }
    }
    if plain < text.len() {
        push_linkified(out, &text[plain..], fmt, cx);
    }
}

/// How often a line is shortened to make room for its hosts. No line is known
/// that needs as many; each round reads the whole line again.
const MAX_ROUNDS: usize = 8;

/// Names the host beside each link whose words read as another place
/// ([`hosts_to_name`]), in the size of its label. The hosts are paid for from
/// the budget of the row: without room for all of them the line ends earlier,
/// so that no label stands without its host.
///
/// What lies under a covered spoiler is covered here, its links and their
/// hosts too.
fn name_hosts(spans: &mut Vec<Sp>, cx: &Cx<'_, '_>) {
    let covers = cx.covers.take();
    let mut hints = hints_of(spans, &covers, cx);
    let cost = |hints: &[Hint]| {
        hints
            .iter()
            .map(|h| h.text().chars().count())
            .sum::<usize>()
    };
    let mut wanted = cost(&hints);
    let mut left = cx.left.get();
    if left < wanted {
        cx.cut.set(true);
        // A shorter line is judged again, by what is left of it.
        for round in 0.. {
            if left >= wanted {
                break;
            }
            if round == MAX_ROUNDS {
                spans.clear();
            }
            while left < wanted
                && let Some(last) = spans.last_mut()
            {
                let chars = last.text.chars().count();
                match chars.checked_sub(wanted - left).filter(|keep| *keep > 0) {
                    Some(keep) => {
                        let text = super::char_prefix(&last.text, keep).to_owned();
                        last.text = Cow::Owned(text);
                        left += chars - keep;
                    }
                    None => {
                        spans.pop();
                        left += chars;
                        if let Some(h) = hints.pop_if(|h| h.first >= spans.len()) {
                            wanted -= cost(&[h]);
                        }
                    }
                }
            }
            hints = hints_of(spans, &covers, cx);
            wanted = cost(&hints);
        }
        // What follows the line is left out.
        left = wanted;
    }
    if left != usize::MAX {
        cx.left.set(left - wanted);
    }
    let hints = hints.into_iter().rev().map(|h| {
        let mut hint = span(h.text()).font(font_regular()).color(cx.t.text_hint);
        hint.size = spans[h.first].size;
        if let Some(idx) = cx.covered(covers.at(h.last)) {
            cover(&mut hint, idx, cx);
        }
        (h.at(), hint)
    });
    let hints = hints.collect();
    let mut last = (0, None);
    for (i, s) in spans.iter_mut().enumerate() {
        let spoiler = covers.at(i);
        if spoiler != last.0 {
            last = (spoiler, cx.covered(spoiler));
        }
        if let Some(idx) = last.1 {
            cover(s, idx, cx);
        }
    }
    stand_beside(spans, hints);
}

/// Draws `s` as a part of the covered spoiler `idx`, which a click opens. A
/// colour emoji takes no colour: a block stands for it.
fn cover(s: &mut Sp, idx: usize, cx: &Cx<'_, '_>) {
    // Dimmer in dark mode, where a light block would glare.
    let cover = if cx.t.mode == rustket_ui::theme::Mode::Dark {
        cx.t.border_strong
    } else {
        cx.t.text_secondary
    };
    let cover = spoiler_cover(cover, cx.t.surface_room);
    if s.font == Some(EMOJI_FONT) {
        s.text = "██".into();
        s.font = Some(font_regular());
    }
    s.color = Some(cover);
    s.highlight = Some(Highlight {
        background: cover.into(),
        border: border::rounded(0),
    });
    s.underline = false;
    s.link = cx.spoiler_toggle(idx);
}

fn address(s: &Sp) -> Option<&str> {
    match &s.link {
        Some(RenderMsg::OpenUrl(l)) => Some(l.address()),
        _ => None,
    }
}

fn hints_of(spans: &[Sp], covers: &Covers, cx: &Cx<'_, '_>) -> Vec<Hint> {
    let pieces: Vec<Piece<'_>> = spans
        .iter()
        .enumerate()
        .map(|(i, s)| Piece {
            text: &s.text,
            address: address(s),
            spoiler: covers.at(i),
        })
        .collect();
    hosts_to_name(&pieces, cx.home())
}

fn block_list(list: &[Block], cx: &Cx<'_, '_>, depth: usize) -> El {
    let mut col: Column<'static, RenderMsg> = column![].spacing(SPACE_1).width(Length::Fill);
    for (i, b) in list.iter().enumerate() {
        if cx.folds_item(i) {
            cx.pass(&list[i..], depth);
            break;
        }
        if !cx.charge(BLOCK_COST) {
            break;
        }
        col = col.push(block(b, cx, depth));
    }
    col.into()
}

/// Code blocks and spoilers [`block_list`] would number for `list` at `depth`
/// (each code block takes a fold index).
fn numbered(list: &[Block], depth: usize) -> (usize, usize) {
    if depth > MAX_DEPTH {
        return (0, 0);
    }
    let cells = |r: &[TableCell]| r.iter().map(|c| spoilers(&c.value)).sum::<usize>();
    let (mut code, mut hidden) = (0, 0);
    for b in list {
        match b {
            Block::Code { .. } => code += 1,
            Block::Quote { value }
            | Block::Blockquote { value }
            | Block::SpoilerBlock { value } => {
                let inner = numbered(value, depth + 1);
                code += inner.0;
                hidden += inner.1 + usize::from(matches!(b, Block::SpoilerBlock { .. }));
            }
            Block::Paragraph { value }
            | Block::BigEmoji { value }
            | Block::Heading { value, .. }
            | Block::ListItem { value, .. } => hidden += spoilers(value),
            Block::UnorderedList { value } | Block::OrderedList { value } => {
                hidden += value.iter().map(|i| spoilers(&i.value)).sum::<usize>();
            }
            Block::Tasks { value } => {
                hidden += value.iter().map(|t| spoilers(&t.value)).sum::<usize>();
            }
            Block::Table { value, .. } => {
                hidden += cells(&value.header);
                hidden += value.rows.iter().map(|r| cells(&r.value)).sum::<usize>();
            }
            Block::LineBreak
            | Block::HorizontalRule { .. }
            | Block::Katex { .. }
            | Block::Unknown(_) => {}
        }
    }
    (code, hidden)
}

/// Spoilers [`push_inline`] numbers in `list`.
fn spoilers(list: &[Inline]) -> usize {
    list.iter()
        .map(|i| match i {
            Inline::Spoiler { value } => 1 + spoilers(value),
            Inline::Bold { value } | Inline::Italic { value } | Inline::Strike { value } => {
                spoilers(value)
            }
            Inline::Link { value } => spoilers(value.label.as_slice()),
            _ => 0,
        })
        .sum()
}

fn block(b: &Block, cx: &Cx<'_, '_>, depth: usize) -> El {
    if depth > MAX_DEPTH {
        let mut s = String::new();
        b.plain_text(&mut s);
        return paragraph(vec![span(cx.take(&s).to_owned())], TEXT_BODY);
    }
    match b {
        Block::Paragraph { value } => {
            cx.trim_next.set(false);
            paragraph(inline_spans(value, cx), TEXT_BODY)
        }
        Block::BigEmoji { value } => big_emoji(value, cx),
        Block::Code { language, value } => {
            code_block(language.as_deref(), value, cx, cx.next_code())
        }
        Block::Heading { level, value } => {
            let size = match level {
                1 => TEXT_HEADLINE,
                2 => TEXT_TITLE,
                3 => TEXT_SUBTITLE,
                _ => TEXT_BODY,
            };
            let fmt = Fmt {
                bold: true,
                size: Some(size),
                ..Fmt::default()
            };
            paragraph(styled_spans(value, &fmt, cx), size)
        }
        Block::Quote { value } | Block::Blockquote { value } => {
            quote(block_list(value, cx, depth + 1))
        }
        Block::SpoilerBlock { value } => {
            let idx = cx.next_spoiler();
            if cx.spoiler_shown(idx) {
                let inner = block_list(value, cx, depth + 1);
                container(inner)
                    .padding([SPACE_1, SPACE_2])
                    .style(style::container_inline_code)
                    .width(Length::Fill)
                    .into()
            } else {
                // Code blocks and spoilers inside keep their indices, so
                // revealing this one does not shift the state of later ones.
                cx.pass(value, depth + 1);
                hidden_spoiler(cx.mid, idx)
            }
        }
        Block::UnorderedList { value } => list(value, cx, false),
        Block::OrderedList { value } => list(value, cx, true),
        Block::Tasks { value } => {
            let mut col = column![].spacing(2);
            for (i, task) in value.iter().enumerate() {
                if cx.folds_item(i) {
                    cx.pass_spoilers(value[i..].iter().map(|t| spoilers(&t.value)).sum());
                    break;
                }
                if !cx.charge(BLOCK_COST) {
                    break;
                }
                let mark = if task.status {
                    icon::sized(Icon::SquareCheckBig, 16.0).style(style::text_success)
                } else {
                    icon::sized(Icon::Square, 16.0).style(style::text_hint)
                };
                col = col.push(
                    row![
                        container(mark).padding(Padding::ZERO.top(2)),
                        paragraph(inline_spans(&task.value, cx), TEXT_BODY)
                    ]
                    .spacing(SPACE_2)
                    .align_y(Alignment::Start),
                );
            }
            col.into()
        }
        Block::ListItem { value, number } => {
            let marker = number.map_or_else(|| "•".to_owned(), |n| format!("{n}."));
            list_row(marker, inline_spans(value, cx))
        }
        Block::LineBreak => space().height(SPACE_1).into(),
        Block::HorizontalRule { .. } => container(divider()).padding([SPACE_1, 0.0]).into(),
        Block::Katex { value } => katex_block(cx.take(cx.clip(value, super::fold::KATEX_CHARS))),
        Block::Table { value, .. } => {
            table(&value.header, value.rows.iter().map(|r| &r.value[..]), cx)
        }
        Block::Unknown(v) => {
            let mut s = String::new();
            unknown_text(v, &mut s, 0);
            let s = cx.take(&s);
            if s.is_empty() {
                space().height(0).into()
            } else {
                paragraph(vec![span(s.to_owned())], TEXT_BODY)
            }
        }
    }
}

/// A paragraph of spans that wraps to the available width; a word wider
/// than that breaks inside.
fn paragraph(spans: Vec<Sp>, size: f32) -> El {
    rich(spans)
        .on_link_click(|m: RenderMsg| m)
        .size(size)
        .width(Length::Fill)
        .wrapping(Wrapping::WordOrGlyph)
        .into()
}

/// Unstyled selectable text (code and formula blocks): one line per source
/// line, scrolled horizontally instead of wrapped.
fn code_text(code: String) -> El {
    rich::<RenderMsg, RenderMsg>(vec![span(code)])
        .font(font_mono())
        .size(TEXT_SMALL)
        .wrapping(Wrapping::None)
        .into()
}

fn inline_spans(list: &[Inline], cx: &Cx<'_, '_>) -> Vec<Sp> {
    styled_spans(list, &Fmt::default(), cx)
}

/// A line of `list` in the style `fmt`, with the hosts of its links.
fn styled_spans(list: &[Inline], fmt: &Fmt, cx: &Cx<'_, '_>) -> Vec<Sp> {
    let mut out = Vec::new();
    for i in list {
        push_inline(&mut out, i, fmt, cx);
    }
    name_hosts(&mut out, cx);
    out
}

/// What a span of a link opens; its paragraph names the host
/// ([`name_hosts`]).
fn opens(address: String) -> RenderMsg {
    RenderMsg::OpenUrl(Link::beside_its_host(address))
}

fn styled(text: String, fmt: &Fmt, emoji: bool) -> Sp {
    let mut s = span(text)
        .font(if emoji { EMOJI_FONT } else { fmt.font() })
        .strikethrough(fmt.strike)
        .underline(fmt.link.is_some() && fmt.background.is_none())
        .color_maybe(fmt.color)
        .link_maybe(fmt.link.clone());
    if let Some(size) = fmt.size {
        s = s.size(size);
    }
    if let Some(bg) = fmt.background {
        s = s.background(bg);
    }
    s
}

/// `text` as `fmt` shows it: what opens an address is a label, and no mark in
/// it turns the address around.
fn link_text<'t>(text: &'t str, fmt: &Fmt) -> Cow<'t, str> {
    match fmt.link {
        Some(RenderMsg::OpenUrl(_)) => shown_label(text),
        _ => Cow::Borrowed(text),
    }
}

/// Text with emoji runs in the colour emoji font.
fn push_text(out: &mut Vec<Sp>, text: &str, fmt: &Fmt) {
    let text = &*link_text(text, fmt);
    if text.is_empty() {
        return;
    }
    for (emoji, run) in segments(text) {
        out.push(styled(run.to_owned(), fmt, emoji));
    }
}

fn push_linkified(out: &mut Vec<Sp>, text: &str, fmt: &Fmt, cx: &Cx<'_, '_>) {
    let mut last = 0;
    for (a, b) in find_links(text) {
        if a > last {
            push_marked(out, &text[last..a], fmt, cx);
        }
        let url = &text[a..b];
        match safe_url(url) {
            Some(target) => {
                let f = Fmt {
                    link: Some(opens(target)),
                    color: Some(cx.t.link),
                    ..fmt.clone()
                };
                push_text(out, url, &f);
            }
            None => push_text(out, url, fmt),
        }
        last = b;
    }
    if last < text.len() {
        push_marked(out, &text[last..], fmt, cx);
    }
}

/// Text with the highlight words of `cx` marked like a mention of the user
/// (link text stays a link, unmarked; the Rocket.Chat look marks it).
fn push_marked(out: &mut Vec<Sp>, text: &str, fmt: &Fmt, cx: &Cx<'_, '_>) {
    let rc = cx.look == IndicatorLook::RocketChat;
    if cx.words.is_empty() || (fmt.link.is_some() && !rc) {
        return push_text(out, text, fmt);
    }
    let mut last = 0;
    for r in cx.words.ranges(text) {
        push_text(out, &text[last..r.start], fmt);
        let word = &text[r.clone()];
        out.push(if rc {
            rc_highlight_word(&link_text(word, fmt), cx.t, fmt)
        } else {
            highlight_word(word, cx.t, fmt)
        });
        last = r.end;
    }
    push_text(out, &text[last..], fmt);
}

/// Rocket.Chat's highlight-word mark (`.highlight-text`): white on the
/// danger colour, square, the weight of the text around it; inside a link
/// it stays the link, underlined like the rest of its label.
fn rc_highlight_word(word: &str, t: &Tokens, fmt: &Fmt) -> Sp {
    let mut s = span(word.to_owned())
        .font(fmt.font())
        .color(t.rc_badge_fg)
        .background(t.rc_danger)
        .padding([0, 2])
        .underline(fmt.link.is_some())
        .strikethrough(fmt.strike)
        .link_maybe(fmt.link.clone());
    if let Some(size) = fmt.size {
        s = s.size(size);
    }
    s
}

/// A matched highlight word: the colours of a mention of the user.
fn highlight_word(word: &str, t: &Tokens, fmt: &Fmt) -> Sp {
    let mut s = span(word.to_owned())
        .font(fmt.semibold())
        .color(t.mention_me_fg)
        .background(t.mention_me_bg)
        .border(border::rounded(radius_sm()))
        .strikethrough(fmt.strike);
    if let Some(size) = fmt.size {
        s = s.size(size);
    }
    s
}

fn push_inline(out: &mut Vec<Sp>, node: &Inline, fmt: &Fmt, cx: &Cx<'_, '_>) {
    if cx.spent() {
        return;
    }
    let t = cx.t;
    match node {
        Inline::PlainText { value } => {
            if cx.trim_next.replace(false) {
                push_marked(out, &cx.shown(value.trim_start()), fmt, cx);
            } else {
                push_marked(out, &cx.shown(value), fmt, cx);
            }
        }
        Inline::Bold { value } => {
            let f = Fmt {
                bold: true,
                ..fmt.clone()
            };
            value.iter().for_each(|i| push_inline(out, i, &f, cx));
        }
        Inline::Italic { value } => {
            let f = Fmt {
                italic: true,
                ..fmt.clone()
            };
            value.iter().for_each(|i| push_inline(out, i, &f, cx));
        }
        Inline::Strike { value } => {
            let f = Fmt {
                strike: true,
                ..fmt.clone()
            };
            value.iter().for_each(|i| push_inline(out, i, &f, cx));
        }
        Inline::Spoiler { value } => {
            let idx = cx.next_spoiler();
            let f = if cx.spoiler_shown(idx) {
                Fmt {
                    background: Some(t.surface_sunken),
                    link: cx.spoiler_toggle(idx),
                    ..fmt.clone()
                }
            } else {
                // Covered with its line ([`name_hosts`]).
                Fmt {
                    link: cx.spoiler_toggle(idx),
                    ..fmt.clone()
                }
            };
            let outer = cx.covers.borrow_mut().set(out.len(), idx + 1);
            value.iter().for_each(|i| push_inline(out, i, &f, cx));
            cx.covers.borrow_mut().set(out.len(), outer);
        }
        Inline::InlineCode {
            value: rocketchat::models::md::Plain { value },
        }
        | Inline::InlineKatex { value } => {
            let code = cx.shown(value);
            let code = link_text(&code, fmt);
            if !code.is_empty() {
                out.push(code_span(&code, t, fmt));
            }
        }
        Inline::Link { value } => {
            let src = &value.src.value;
            let label = value.label.as_slice();
            // `[ ](permalink)` of a quote: the quote attachment shows it.
            let blank = || {
                label.iter().all(|i| {
                    let mut s = String::new();
                    i.plain_text(&mut s);
                    is_blank(&s)
                })
            };
            if blank() && cx.is_quote_link(src) {
                cx.trim_next.set(true);
                return;
            }
            // One copy of the target for every span of the label.
            let target = safe_url(src);
            let f = Fmt {
                color: target.is_some().then_some(t.link).or(fmt.color),
                link: target.map(opens),
                ..fmt.clone()
            };
            let before = out.len();
            for i in label {
                push_inline(out, i, &f, cx);
            }
            let empty = out[before..].iter().all(|s| is_blank(&s.text));
            if empty {
                out.truncate(before);
                cx.covers.borrow_mut().cut(before);
                push_text(out, &cx.shown(src), &f);
            }
        }
        Inline::Image { value } => {
            let src = &value.src.value;
            let target = safe_url(src);
            let f = Fmt {
                color: target.is_some().then_some(t.link).or(fmt.color),
                link: target.map(opens),
                ..fmt.clone()
            };
            let mut label = String::new();
            value
                .label
                .as_slice()
                .iter()
                .for_each(|i| i.plain_text(&mut label));
            let shown = if is_blank(&label) { src.clone() } else { label };
            push_text(out, &cx.shown(&format!("🖼 {shown}")), &f);
        }
        Inline::MentionUser { value } => cx.push(out, mention_user(&value.value, cx, fmt)),
        Inline::MentionChannel { value } => {
            let name = value.value.as_str();
            if cx.look == IndicatorLook::RocketChat {
                cx.push(out, rc_mention_channel(name, cx, fmt));
            } else {
                cx.push(
                    out,
                    span(format!("#{}", shown_name(&mention_name(name))))
                        .font(fmt.semibold())
                        .color(t.link)
                        .link(RenderMsg::OpenRoom(name.to_owned())),
                );
            }
        }
        Inline::Emoji(e) => {
            let code = e
                .short_code
                .clone()
                .or_else(|| e.value.as_ref().map(|v| v.value.clone()));
            match (&e.unicode, code) {
                (Some(u), _) if !u.is_empty() => {
                    if is_grammar_emoji(u) {
                        cx.push(out, styled(u.clone(), fmt, true));
                    } else {
                        push_text(out, &cx.shown(u), fmt);
                    }
                }
                (_, Some(code)) => match emoji_piece(&code, cx.rc) {
                    EmojiPiece::Unicode(u) => cx.push(out, styled(u, fmt, true)),
                    EmojiPiece::Image(_, name) | EmojiPiece::Text(name) => {
                        cx.push(out, styled(name, fmt, false));
                    }
                },
                _ => {}
            }
        }
        Inline::Color { value } => {
            let c = Color::from_rgba8(
                value.r,
                value.g,
                value.b,
                if value.a > 0.0 { value.a as f32 } else { 1.0 },
            );
            cx.push(out, span("■ ".to_owned()).color(c));
            push_text(
                out,
                cx.take(&format!("#{:02x}{:02x}{:02x}", value.r, value.g, value.b)),
                fmt,
            );
        }
        Inline::Timestamp { value, .. } => {
            let label = format_timestamp(value, cx.rc.clock_24h);
            cx.push(
                out,
                span(label)
                    .font(font_semibold())
                    .background(t.surface_sunken)
                    .border(border::rounded(radius_sm()))
                    .padding([0, 3]),
            );
        }
        Inline::Unknown(v) => {
            let mut s = String::new();
            unknown_text(v, &mut s, 0);
            push_text(out, &cx.shown(&s), fmt);
        }
    }
}

fn code_span(code: &str, t: &Tokens, fmt: &Fmt) -> Sp {
    let mut s = span(code.to_owned())
        .font(font_mono())
        .color(t.code_fg)
        .background(t.code_bg)
        .border(border::rounded(radius_sm()))
        .padding([0, 3])
        .strikethrough(fmt.strike)
        .link_maybe(fmt.link.clone());
    if let Some(size) = fmt.size {
        s = s.size(size);
    }
    s
}

/// A mention chip of `name` takes the "me" colours: the user `me`, `@all`
/// or `@here`.
pub(crate) fn mention_is_mine(name: &str, me: Option<&str>) -> bool {
    name == "all" || name == "here" || me == Some(name)
}

fn mention_user(name: &str, cx: &Cx<'_, '_>, fmt: &Fmt) -> Sp {
    if cx.look == IndicatorLook::RocketChat {
        return rc_mention_user(name, cx, fmt);
    }
    let t = cx.t;
    let special = name == "all" || name == "here";
    let me = mention_is_mine(name, cx.me);
    let shown = if cx.rc.use_real_names && !special {
        cx.mentions()
            .exact
            .get(name)
            .and_then(|m| m.name.as_deref())
            .filter(|n| !is_blank(n))
            .unwrap_or(name)
    } else {
        name
    };
    let (bg, fg) = if me {
        (t.mention_me_bg, t.mention_me_fg)
    } else {
        (t.mention_bg, t.mention_fg)
    };
    let mut s = span(format!("@{}", shown_name(&mention_name(shown))))
        .font(fmt.semibold())
        .color(fg)
        .background(bg)
        .border(border::rounded(radius_sm()))
        .padding([0, 2]);
    if !special {
        s = s.link(RenderMsg::OpenUser(name.to_owned()));
    }
    s
}

/// Rocket.Chat's user mention (`UserMentionElement`): coloured text in
/// the medium weight, no background, "@" only with the account's
/// `mentionsWithSymbol`. `@all` / `@here` in the "relevant" colour (not
/// clickable); a user (or team) the message resolves in `mentions`: the
/// user's own in the "critical" colour, others in "other", real names per
/// the room's setting; an unresolved name stays plain "@name".
fn rc_mention_user(name: &str, cx: &Cx<'_, '_>, fmt: &Fmt) -> Sp {
    let t = cx.t;
    let symbol = if cx.rc.workspace.mentions_with_symbol() {
        "@"
    } else {
        ""
    };
    let chip = |shown: &str, color: Color| {
        span(format!("{symbol}{}", shown_name(&mention_name(shown))))
            .font(fmt.styled(font_medium()))
            .color(color)
            .strikethrough(fmt.strike)
    };
    if name == "all" || name == "here" {
        return chip(name, t.rc_mention_all);
    }
    let Some(m) = cx.mentions().resolve(name) else {
        return styled(format!("@{}", shown_name(&mention_name(name))), fmt, false);
    };
    let mine = cx.rc.workspace.user_id().is_some_and(|id| id == m.id);
    let shown = if cx.rc.use_real_names {
        m.name.as_deref().filter(|n| !is_blank(n))
    } else {
        m.username.as_deref()
    }
    .unwrap_or(name);
    let s = chip(
        shown,
        if mine {
            t.rc_mention_me
        } else {
            t.rc_mention_other
        },
    );
    match m.username.as_deref() {
        Some(u) if m.kind.as_deref() != Some("team") => s.link(RenderMsg::OpenUser(u.to_owned())),
        _ => s,
    }
}

/// Rocket.Chat's channel mention (`ChannelMentionElement`): a channel the
/// message resolves in `channels` as link-coloured text with its `fname`,
/// "#" only with `mentionsWithSymbol`; otherwise plain "#name".
fn rc_mention_channel(name: &str, cx: &Cx<'_, '_>, fmt: &Fmt) -> Sp {
    let Some(c) = cx.channel(name) else {
        return styled(format!("#{}", shown_name(&mention_name(name))), fmt, false);
    };
    let symbol = if cx.rc.workspace.mentions_with_symbol() {
        "#"
    } else {
        ""
    };
    let shown = c.fname.as_deref().filter(|n| !is_blank(n)).unwrap_or(name);
    span(format!("{symbol}{}", shown_name(&mention_name(shown))))
        .font(fmt.styled(font_medium()))
        .color(cx.t.rc_mention_channel)
        .strikethrough(fmt.strike)
        .link(RenderMsg::OpenRoom(name.to_owned()))
}

/// Longest `unicode` of an emoji node set in the emoji font.
const GRAMMAR_EMOJI_BYTES: usize = 64;

/// Whether `s` is one emoji of the message-parser grammar's `UnicodeEmoji`
/// (`packages/message-parser/src/grammar.pegjs`): a tag sequence, a keycap,
/// a ZWJ chain of pictographs (each with an optional skin tone), one of the
/// symbol blocks, a text-presentation character with VS16 or a flag; at
/// most [`GRAMMAR_EMOJI_BYTES`]. Shaping other text in the emoji font is
/// quadratic.
fn is_grammar_emoji(s: &str) -> bool {
    if s.is_empty() || s.len() > GRAMMAR_EMOJI_BYTES {
        return false;
    }
    let c: Vec<char> = s.chars().collect();
    let whole = |end: Option<usize>| end == Some(c.len());
    whole(emoji_tag_sequence(&c))
        || whole(emoji_keycap(&c))
        || whole(emoji_zwj_chain(&c))
        || whole(emoji_symbol(&c, 0))
        || whole(emoji_text_presentation(&c))
        || whole(emoji_flag(&c))
}

/// An optional variation selector (U+FE00–U+FE0F) at `i`.
fn variation(c: &[char], i: usize) -> usize {
    match c.get(i) {
        Some('\u{FE00}'..='\u{FE0F}') => i + 1,
        _ => i,
    }
}

/// `UnicodeEmojiTagSequence`: black flag, tag characters, cancel tag.
fn emoji_tag_sequence(c: &[char]) -> Option<usize> {
    if c.first() != Some(&'\u{1F3F4}') {
        return None;
    }
    let tags = c[1..]
        .iter()
        .take_while(|x| ('\u{E0020}'..='\u{E007E}').contains(*x))
        .count();
    (tags > 0 && c.get(1 + tags) == Some(&'\u{E007F}')).then_some(2 + tags)
}

/// `UnicodeEmojiKeycapSequence`: `[0-9#*]`, VS16 optional, U+20E3.
fn emoji_keycap(c: &[char]) -> Option<usize> {
    if !matches!(c.first(), Some('0'..='9' | '#' | '*')) {
        return None;
    }
    let i = if c.get(1) == Some(&'\u{FE0F}') { 2 } else { 1 };
    (c.get(i) == Some(&'\u{20E3}')).then_some(i + 1)
}

/// `UnicodeEmojiZwjComponent`, then joiners each followed by another.
fn emoji_zwj_chain(c: &[char]) -> Option<usize> {
    let mut i = emoji_zwj_component(c, 0)?;
    while c.get(i) == Some(&'\u{200D}') {
        i = emoji_zwj_component(c, i + 1)?;
    }
    Some(i)
}

/// A pictograph of the ZWJ component classes at `i` with an optional skin
/// tone (U+1F3FB–U+1F3FF).
fn emoji_zwj_component(c: &[char], i: usize) -> Option<usize> {
    let x = *c.get(i)?;
    let end = match x {
        // Supplemental Symbols and Pictographs (no selector).
        '\u{1F900}'..='\u{1FBFF}' => i + 1,
        '\u{1F300}'..='\u{1F5FF}'
        | '\u{1F600}'..='\u{1F64F}'
        | '\u{1F680}'..='\u{1F6FF}'
        | '\u{2700}'..='\u{27BF}'
        | '\u{2600}'..='\u{26FF}'
        | '\u{2194}'..='\u{2195}'
        | '\u{2B1B}'..='\u{2B1C}'
        | '\u{1F7E0}'..='\u{1F7EB}'
        | '\u{1F7F0}' => variation(c, i + 1),
        _ => return None,
    };
    Some(match c.get(end) {
        Some('\u{1F3FB}'..='\u{1F3FF}') => end + 1,
        _ => end,
    })
}

/// One character of the symbol blocks at `i` (emoticons, transport,
/// miscellaneous technical and symbols, dingbats, squares, enclosed
/// badges), optionally with a variation selector.
fn emoji_symbol(c: &[char], i: usize) -> Option<usize> {
    match *c.get(i)? {
        '\u{1F600}'..='\u{1F64F}'
        | '\u{1F680}'..='\u{1F6FF}'
        | '\u{2300}'..='\u{23FF}'
        | '\u{2600}'..='\u{26FF}'
        | '\u{2700}'..='\u{27BF}'
        | '\u{2B1B}'..='\u{2B1C}'
        | '\u{1F7E0}'..='\u{1F7EB}'
        | '\u{1F7F0}'
        | '\u{1F0CF}'
        | '\u{1F18E}'
        | '\u{1F191}'..='\u{1F19A}'
        | '\u{1F201}'
        | '\u{1F232}'..='\u{1F23A}'
        | '\u{1F250}'..='\u{1F251}' => Some(variation(c, i + 1)),
        _ => None,
    }
}

/// `UnicodeEmojiTextPresentation`: a text-default character that VS16
/// makes an emoji (the selector is required).
fn emoji_text_presentation(c: &[char]) -> Option<usize> {
    let base = matches!(
        *c.first()?,
        '\u{00A9}'
            | '\u{00AE}'
            | '\u{203C}'
            | '\u{2049}'
            | '\u{2122}'
            | '\u{2139}'
            | '\u{2196}'..='\u{2199}'
            | '\u{21A9}'..='\u{21AA}'
            | '\u{24C2}'
            | '\u{25AA}'..='\u{25AB}'
            | '\u{25B6}'
            | '\u{25C0}'
            | '\u{25FB}'..='\u{25FE}'
            | '\u{2934}'..='\u{2935}'
            | '\u{2B05}'..='\u{2B07}'
            | '\u{2B50}'
            | '\u{2B55}'
            | '\u{3030}'
            | '\u{303D}'
            | '\u{3297}'
            | '\u{3299}'
            | '\u{1F004}'
            | '\u{1F170}'..='\u{1F171}'
            | '\u{1F17E}'..='\u{1F17F}'
            | '\u{1F202}'
            | '\u{1F21A}'
            | '\u{1F22F}'
    );
    (base && c.get(1) == Some(&'\u{FE0F}')).then_some(2)
}

/// `UnicodeEmojiFlags`: two regional indicators.
fn emoji_flag(c: &[char]) -> Option<usize> {
    let ri = |i: usize| matches!(c.get(i), Some('\u{1F1E6}'..='\u{1F1FF}'));
    (ri(0) && ri(1)).then_some(2)
}

/// How to show an emoji code (`smile`, `:smile:`, custom names).
#[derive(Debug, Clone)]
pub enum EmojiPiece {
    Unicode(String),
    /// Custom emoji image (loaded) and its `:name:` fallback text.
    Image(image::Handle, String),
    /// Unknown or not yet loaded: `:name:`.
    Text(String),
}

pub fn emoji_piece(code: &str, rc: &RenderCtx<'_>) -> EmojiPiece {
    let code = code.trim().trim_matches(':');
    let fallback = format!(":{code}:");
    match rc.workspace.emoji().resolve(code) {
        Some(ResolvedEmoji::Unicode(u)) => EmojiPiece::Unicode(u.to_owned()),
        Some(custom @ ResolvedEmoji::Custom { .. }) => {
            let url = custom.custom_url(rc.server).unwrap_or_default();
            match rc.images.get(rc.server_id, &url) {
                Some(l) => EmojiPiece::Image(l.handle.clone(), fallback),
                None => EmojiPiece::Text(fallback),
            }
        }
        None => match rustket_core::emoji::to_unicode(code) {
            Some(u) => EmojiPiece::Unicode(u.to_owned()),
            None => EmojiPiece::Text(fallback),
        },
    }
}

/// An emoji piece as a widget of `size` px.
pub fn emoji_element<M: 'static>(piece: EmojiPiece, size: f32) -> Element<'static, M> {
    match piece {
        EmojiPiece::Unicode(u) => rustket_ui::widget::emoji_text(u, size).into(),
        EmojiPiece::Image(h, name) => tooltip(
            image(h)
                .width(size)
                .height(size)
                .content_fit(iced::ContentFit::Contain),
            name,
            TooltipPosition::Top,
        ),
        EmojiPiece::Text(name) => text(name).size(size * 0.6).into(),
    }
}

fn big_emoji(list: &[Inline], cx: &Cx<'_, '_>) -> El {
    let mut r: Row<'static, RenderMsg> = row![].spacing(SPACE_1).align_y(Alignment::Center);
    // Copied on one line: only the first block starts a new line.
    let mut joiner = "\n";
    for i in list {
        // Each is a widget of its own.
        if !cx.charge(BLOCK_COST) {
            break;
        }
        match i {
            Inline::Emoji(e) => {
                let piece = match (&e.unicode, &e.short_code, &e.value) {
                    (Some(u), _, _) if !u.is_empty() && !is_grammar_emoji(u) => {
                        // Not an emoji of the grammar: as text, like the
                        // inline arm.
                        let spans = inline_spans(std::slice::from_ref(i), cx);
                        r = r.push(
                            rich(spans)
                                .on_link_click(|m: RenderMsg| m)
                                .size(TEXT_EMOJI_LARGE)
                                .joiner(std::mem::take(&mut joiner)),
                        );
                        continue;
                    }
                    (Some(u), _, _) if !u.is_empty() => EmojiPiece::Unicode(u.clone()),
                    (_, Some(c), _) => emoji_piece(c, cx.rc),
                    (_, _, Some(v)) => emoji_piece(&v.value, cx.rc),
                    _ => continue,
                };
                r = r.push(match piece {
                    // Selectable like the rest of the body, on one line.
                    EmojiPiece::Unicode(u) => {
                        rich::<RenderMsg, RenderMsg>(vec![span(u).font(EMOJI_FONT)])
                            .size(TEXT_EMOJI_LARGE)
                            .line_height(text::LineHeight::Relative(1.2))
                            .wrapping(Wrapping::None)
                            .joiner(std::mem::take(&mut joiner))
                            .into()
                    }
                    piece => emoji_element(piece, TEXT_EMOJI_LARGE),
                });
            }
            Inline::PlainText { value } if value.trim().is_empty() => {}
            other => {
                let spans = inline_spans(std::slice::from_ref(other), cx);
                r = r.push(
                    rich(spans)
                        .on_link_click(|m: RenderMsg| m)
                        .size(TEXT_EMOJI_LARGE)
                        .joiner(std::mem::take(&mut joiner)),
                );
            }
        }
    }
    r.into()
}

fn code_block(language: Option<&str>, lines: &[CodeLine], cx: &Cx<'_, '_>, idx: usize) -> El {
    // Cleaned here and not only where it is drawn: Copy gives what is shown.
    let all: Vec<Cow<'_, str>> = lines.iter().map(|l| shown_text(&l.value.value)).collect();
    let code = all.join("\n");
    // Big blocks fold to their first lines; Copy still copies everything.
    let foldable = cx.rc.interactive && super::fold::code_folds(all.len());
    let expanded = foldable && cx.rc.state.is_expanded(cx.mid, idx);
    let kept = if foldable && !expanded {
        &all[..super::fold::CODE_FOLD_KEEP]
    } else {
        &all[..]
    };
    let shown: Vec<&str> = kept
        .iter()
        .map(|l| cx.clip(l, super::fold::CODE_LINE_CHARS))
        .collect();
    let lang = cx.take(
        language
            .filter(|l| !l.is_empty() && *l != "none")
            .unwrap_or_default(),
    );
    let shown = cx.take(&shown.join("\n")).to_owned();
    let header = row![
        text(lang.to_owned())
            .size(TEXT_CAPTION)
            .font(font_mono())
            .style(style::text_hint)
            .width(Length::Fill),
        tooltip(
            button(
                row![
                    icon::sized(Icon::Copy, 12.0),
                    text(t!("room_render.copy").into_owned()).size(TEXT_CAPTION)
                ]
                .spacing(SPACE_1)
                .align_y(Alignment::Center)
            )
            .padding([2, 6])
            .style(style::button_ghost)
            .on_press(RenderMsg::Copy(code.clone())),
            t!("room_render.copy_code").into_owned(),
            TooltipPosition::Left,
        ),
    ]
    .align_y(Alignment::Center);
    let body = scrollable(container(code_text(shown)).padding(Padding::ZERO.bottom(SPACE_2)))
        .direction(Direction::Horizontal(
            Scrollbar::new().width(4).scroller_width(4),
        ))
        .style(style::scrollable)
        .width(Length::Fill);
    let mut col = column![header, body].spacing(SPACE_1);
    if foldable {
        let hidden = (all.len() - super::fold::CODE_FOLD_KEEP) as u64;
        let (glyph, label) = if expanded {
            (Icon::ChevronUp, t!("room_render.show_less").into_owned())
        } else {
            (
                Icon::ChevronDown,
                t!(
                    format!("room_render.code_more_{}", super::plural(hidden)),
                    count = hidden
                )
                .into_owned(),
            )
        };
        col = col.push(
            button(
                row![
                    icon::sized(glyph, 12.0),
                    text(label).size(TEXT_CAPTION).font(font_semibold())
                ]
                .spacing(SPACE_1)
                .align_y(Alignment::Center),
            )
            .padding(0)
            .style(style::button_link)
            .on_press(RenderMsg::ToggleExpanded(cx.mid.to_owned(), idx)),
        );
    }
    container(col)
        .padding([SPACE_2, SPACE_3])
        .width(Length::Fill)
        .style(style::container_code_block)
        .into()
}

fn katex_block(value: &str) -> El {
    container(
        scrollable(code_text(value.to_owned()))
            .direction(Direction::Horizontal(
                Scrollbar::new().width(4).scroller_width(4),
            ))
            .width(Length::Fill),
    )
    .padding([SPACE_2, SPACE_3])
    .width(Length::Fill)
    .style(style::container_code_block)
    .into()
}

pub(super) fn quote(inner: El) -> El {
    row![
        container(space().width(3))
            .width(3)
            .height(Length::Fill)
            .style(style::container_quote_bar),
        container(inner)
            .padding([SPACE_1, SPACE_2])
            .width(Length::Fill)
            .style(style::container_quote),
    ]
    .height(Length::Shrink)
    .into()
}

fn hidden_spoiler(mid: &str, idx: usize) -> El {
    button(
        row![
            icon::sized(Icon::EyeOff, 14.0),
            text(t!("room_render.spoiler").into_owned()).size(TEXT_SMALL)
        ]
        .spacing(SPACE_2)
        .align_y(Alignment::Center),
    )
    .padding([SPACE_1, SPACE_2])
    .style(style::button_secondary)
    .on_press(RenderMsg::ToggleSpoiler(mid.to_owned(), idx))
    .into()
}

fn list(items: &[ListItem], cx: &Cx<'_, '_>, ordered: bool) -> El {
    let mut col = column![].spacing(2);
    for (i, item) in items.iter().enumerate() {
        if cx.folds_item(i) {
            cx.pass_spoilers(items[i..].iter().map(|x| spoilers(&x.value)).sum());
            break;
        }
        if !cx.charge(BLOCK_COST) {
            break;
        }
        let marker = if ordered {
            format!("{}.", item.number.unwrap_or(i as u64 + 1))
        } else {
            "•".to_owned()
        };
        col = col.push(list_row(marker, inline_spans(&item.value, cx)));
    }
    col.into()
}

fn list_row(marker: String, spans: Vec<Sp>) -> El {
    let item = rich(spans)
        .on_link_click(|m: RenderMsg| m)
        .size(TEXT_BODY)
        .width(Length::Fill)
        .wrapping(Wrapping::WordOrGlyph)
        .copy_prefix(format!("{marker} "));
    row![
        container(text(marker).size(TEXT_BODY))
            .width(24)
            .align_x(Alignment::End),
        item
    ]
    .spacing(SPACE_2)
    .into()
}

fn table<'t>(
    header: &'t [TableCell],
    rows: impl Iterator<Item = &'t [TableCell]>,
    cx: &Cx<'_, '_>,
) -> El {
    let cell = |(i, c): (usize, &TableCell), head: bool| -> El {
        let fmt = Fmt {
            bold: head,
            ..Fmt::default()
        };
        let spans = cx.within(super::fold::TABLE_CELL_CHARS, || {
            styled_spans(&c.value, &fmt, cx)
        });
        let align = match c.align.as_deref() {
            Some("center") => Alignment::Center,
            Some("right") => Alignment::End,
            _ => Alignment::Start,
        };
        container(
            rich(spans)
                .on_link_click(|m: RenderMsg| m)
                .size(TEXT_SMALL)
                .align_x(align)
                .width(Length::Fill)
                .wrapping(Wrapping::WordOrGlyph)
                .joiner(if i == 0 { "\n" } else { "\t" }),
        )
        .padding([SPACE_1, SPACE_2])
        .width(Length::FillPortion(1))
        .into()
    };
    let max_columns = if cx.clips.get() {
        super::fold::TABLE_COLUMNS
    } else {
        usize::MAX
    };
    // A row with all its cells, or none: the cells share its width, so those
    // of a shorter one would stand under other headings.
    let line = |cells: &[TableCell], head: bool| -> Option<Row<'static, RenderMsg>> {
        let own = if head { 0 } else { BLOCK_COST };
        if !cx.charge(own + CELL_COST * cells.len().min(max_columns)) {
            return None;
        }
        let mut r = Row::new();
        for (i, c) in cells.iter().enumerate() {
            // What a cell leaves out keeps its spoiler indices.
            let first = cx.spoiler.get();
            if i < max_columns {
                r = r.push(cell((i, c), head));
            } else {
                cx.cut.set(true);
            }
            cx.spoiler.set(first + spoilers(&c.value));
        }
        Some(r)
    };
    let mut col = column![].spacing(0);
    if !header.is_empty()
        && let Some(line) = line(header, true)
    {
        col = col.push(
            container(line).style(|theme: &iced::Theme| container::Style {
                background: Some(rustket_ui::tokens(theme).surface_sunken.into()),
                ..container::Style::default()
            }),
        );
    }
    let max_rows = if cx.clips.get() {
        super::fold::TABLE_ROWS
    } else {
        usize::MAX
    };
    for (n, r) in rows.enumerate() {
        if n >= max_rows {
            cx.cut.set(true);
            cx.pass_spoilers(r.iter().map(|c| spoilers(&c.value)).sum());
            continue;
        }
        let Some(line) = line(r, false) else {
            break;
        };
        col = col.push(divider());
        col = col.push(line);
    }
    container(col)
        .width(Length::Fill)
        .style(|theme: &iced::Theme| {
            let t = rustket_ui::tokens(theme);
            container::Style {
                border: border::rounded(radius_sm()).width(1).color(t.border),
                ..container::Style::default()
            }
        })
        .into()
}

/// Best-effort text of an unknown node: its string `value`s, depth-limited.
pub(super) fn unknown_text(v: &Value, out: &mut String, depth: usize) {
    if depth > 6 || out.len() > 4096 {
        return;
    }
    match v {
        Value::String(s) => out.push_str(s),
        Value::Array(a) => a.iter().for_each(|c| unknown_text(c, out, depth + 1)),
        Value::Object(o) => {
            if let Some(c) = o.get("value") {
                unknown_text(c, out, depth + 1);
            }
        }
        _ => {}
    }
}

/// `<t:… :f>` timestamps in local time (`t T d D f F R`).
pub fn format_timestamp(v: &TimestampValue, clock_24h: bool) -> String {
    let Some(date) = v.date() else {
        return v.timestamp.clone();
    };
    format_date_with(
        date,
        v.format.as_deref().unwrap_or("f"),
        clock_24h,
        Local::now(),
    )
}

pub(super) fn format_date_with(
    date: RcDate,
    fmt: &str,
    clock_24h: bool,
    now: DateTime<Local>,
) -> String {
    let Some(local) = Local.timestamp_millis_opt(date.timestamp_millis()).single() else {
        return String::new();
    };
    let time = if clock_24h { "%H:%M" } else { "%-I:%M %p" };
    let time_long = if clock_24h {
        "%H:%M:%S"
    } else {
        "%-I:%M:%S %p"
    };
    match fmt {
        "t" => local.format(time).to_string(),
        "T" => local.format(time_long).to_string(),
        "d" => crate::format::full_date(&local),
        "D" => long_date(&local),
        "F" => format!(
            "{}, {} {}",
            weekday(&local),
            long_date(&local),
            local.format(time)
        ),
        "R" => relative(local, now),
        _ => format!("{} {}", long_date(&local), local.format(time)),
    }
}

fn long_date(d: &DateTime<Local>) -> String {
    use chrono::Datelike;
    let month = t!(format!("room_render.month_{}", d.month0())).into_owned();
    t!(
        "room_render.long_date",
        day = d.day(),
        month = month,
        year = d.year()
    )
    .into_owned()
}

fn weekday(d: &DateTime<Local>) -> String {
    use chrono::Datelike;
    t!(format!(
        "room_render.weekday_{}",
        d.weekday().num_days_from_monday()
    ))
    .into_owned()
}

fn relative(d: DateTime<Local>, now: DateTime<Local>) -> String {
    let secs = (d - now).num_seconds();
    let (n, unit) = match secs.unsigned_abs() {
        s if s < 60 => return t!("room_render.rel_now").into_owned(),
        s if s < 3600 => (s / 60, "minutes"),
        s if s < 86_400 => (s / 3600, "hours"),
        s => (s / 86_400, "days"),
    };
    let dir = if secs > 0 { "in" } else { "ago" };
    t!(
        format!("room_render.rel_{dir}_{unit}_{}", super::plural(n)),
        n = n
    )
    .into_owned()
}

#[cfg(test)]
pub(crate) use tests::overflow_shot;

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::images::Images;
    use crate::room::render::RenderState;
    use chrono::Duration;
    use iced::font::Weight;
    use rocketchat::ServerUrl;
    use rocketchat::models::md::Root;
    use rustket_core::{ServerId, Workspace};

    struct Fx {
        server_id: ServerId,
        server: ServerUrl,
        ws: Workspace,
        images: Images,
        state: RenderState,
    }

    impl Fx {
        fn new() -> Self {
            Self {
                server_id: ServerId("s".into()),
                server: ServerUrl::parse("https://chat.example.com").unwrap(),
                ws: Workspace::new(),
                images: Images::new(None),
                state: RenderState::new(),
            }
        }

        fn rc(&self) -> RenderCtx<'_> {
            RenderCtx {
                server_id: &self.server_id,
                server: &self.server,
                workspace: &self.ws,
                images: &self.images,
                state: &self.state,
                clock_24h: true,
                use_real_names: false,
                interactive: true,
            }
        }
    }

    fn root(json: serde_json::Value) -> Root {
        serde_json::from_value(json).unwrap()
    }

    fn para(json: serde_json::Value) -> Vec<Inline> {
        match root(serde_json::json!([{"type": "PARAGRAPH", "value": json}])).remove(0) {
            Block::Paragraph { value } => value,
            _ => unreachable!(),
        }
    }

    fn plain(v: &str) -> serde_json::Value {
        serde_json::json!({"type": "PLAIN_TEXT", "value": v})
    }

    /// Code and formula nodes without text are no spans: drawing would look
    /// for the place of each.
    #[test]
    fn empty_code_spans_are_not_drawn() {
        let fx = Fx::new();
        let rc = fx.rc();
        let cx = Cx::new(&rc, "m", None);
        let mut nodes = vec![plain("a")];
        for _ in 0..500 {
            nodes.push(serde_json::json!({"type": "INLINE_KATEX"}));
            nodes.push(serde_json::json!({"type": "INLINE_CODE", "value": plain("")}));
        }
        nodes.push(serde_json::json!({"type": "INLINE_CODE", "value": plain("x")}));
        let spans = inline_spans(&para(nodes.into()), &cx);
        let texts: Vec<&str> = spans.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(texts, ["a", "x"]);
    }

    /// Someone else's message marks the user's highlight words (not in
    /// links); the user's own message does not.
    #[test]
    fn highlight_words_are_marked() {
        let mut fx = Fx::new();
        fx.ws.apply_me(
            serde_json::from_value(serde_json::json!({
                "_id": "me", "username": "me",
                "settings": {"preferences": {"highlights": ["deploy", " "]}}
            }))
            .unwrap(),
        );
        let rc = fx.rc();
        let msg = |uid: &str| Message {
            id: "m1".into(),
            msg: "Deploy now, no deployment [deploy](https://x.org)".into(),
            u: rocketchat::models::UserRef {
                id: uid.into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let value = para(serde_json::json!([
            plain("Deploy now, no deployment "),
            {"type": "LINK", "value": {"src": {"type": "PLAIN_TEXT", "value": "https://x.org"}, "label": [plain("deploy")]}},
        ]));
        let bob = msg("bob");
        let cx = Cx::new(&rc, "m1", Some(&bob)).with_highlights(&bob);
        let spans = inline_spans(&value, &cx);
        let texts: Vec<&str> = spans.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(texts, ["Deploy", " now, no deployment ", "deploy"]);
        let t = tokens();
        assert_eq!(
            spans[0].highlight.map(|h| h.background),
            Some(t.mention_me_bg.into())
        );
        assert_eq!(spans[0].color, Some(t.mention_me_fg));
        assert!(spans[1].highlight.is_none());
        assert!(spans[2].link.is_some() && spans[2].highlight.is_none());
        let own = msg("me");
        let cx = Cx::new(&rc, "m1", Some(&own)).with_highlights(&own);
        let spans = inline_spans(&value, &cx);
        assert!(spans.iter().all(|s| s.highlight.is_none()));
        // `_deploy_` is italic text: the raw text has `_` around the word,
        // which the server does not count, so it is not marked.
        let italic = Message {
            msg: "_deploy_ is tomorrow".into(),
            ..msg("bob")
        };
        let value = para(serde_json::json!([
            {"type": "ITALIC", "value": [plain("deploy")]},
            plain(" is tomorrow"),
        ]));
        let cx = Cx::new(&rc, "m1", Some(&italic)).with_highlights(&italic);
        let spans = inline_spans(&value, &cx);
        assert!(spans.iter().all(|s| s.highlight.is_none()), "{spans:?}");
    }

    /// Messages without `md` (`plain_paragraph`) mark exactly when the Help
    /// page says so (`help::model`'s `word_marked`: someone else's,
    /// non-system text that `rustket_core::highlight` matches).
    #[test]
    fn plain_messages_mark_like_the_help_page() {
        let mut fx = Fx::new();
        fx.ws.apply_me(
            serde_json::from_value(serde_json::json!({
                "_id": "me", "username": "me",
                "settings": {"preferences": {"highlights": ["deploy"]}}
            }))
            .unwrap(),
        );
        let rc = fx.rc();
        let words = vec!["deploy".to_owned()];
        for (uid, t, text) in [
            ("bob", None, "Hello deploy"),
            ("bob", None, "Hello deployment"),
            ("bob", None, "see https://x.org/deploy and deploy"),
            ("me", None, "Hello deploy"),
            ("bob", Some("uj"), "deploy"),
        ] {
            let m = Message {
                id: "m1".into(),
                msg: text.into(),
                t: t.map(str::to_owned),
                u: rocketchat::models::UserRef {
                    id: uid.into(),
                    ..Default::default()
                },
                ..Default::default()
            };
            let cx = Cx::new(&rc, "m1", None).with_highlights(&m);
            let mut spans = Vec::new();
            push_linkified(&mut spans, &m.msg, &Fmt::default(), &cx);
            let marked = spans.iter().any(|s| s.highlight.is_some());
            let help =
                uid != "me" && !m.is_system() && rustket_core::highlight::contains(&m.msg, &words);
            assert_eq!(marked, help, "{uid} {t:?} {text}");
        }
    }

    #[test]
    fn spoiler_cover_is_opaque() {
        let room = Color::WHITE;
        let c = spoiler_cover(Color::from_rgba(0.0, 0.0, 0.0, 0.25), room);
        assert_eq!(c.a, 1.0);
        assert!((c.r - 0.75).abs() < 1e-6, "{c:?}");
        let solid = Color::from_rgb(0.2, 0.3, 0.4);
        assert_eq!(spoiler_cover(solid, room), solid);
    }

    #[test]
    fn inline_formatting_becomes_spans() {
        let fx = Fx::new();
        let rc = fx.rc();
        let cx = Cx::new(&rc, "m1", None);
        let value = para(serde_json::json!([
            plain("a "),
            {"type": "BOLD", "value": [plain("b"), {"type": "ITALIC", "value": [plain("bi")]}]},
            {"type": "STRIKE", "value": [plain("s")]},
            {"type": "INLINE_CODE", "value": plain("x()")},
            {"type": "LINK", "value": {"src": plain("https://rust-lang.org"), "label": [plain("Rust")]}},
            {"type": "LINK", "value": {"src": plain("javascript:alert(1)"), "label": [plain("evil")]}},
            {"type": "EMOJI", "value": plain("smile"), "shortCode": "smile"},
            {"type": "INLINE_KATEX", "value": "x^2"},
        ]));
        let spans = inline_spans(&value, &cx);
        let texts: Vec<&str> = spans.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(
            texts,
            ["a ", "b", "bi", "s", "x()", "Rust", "evil", "😄", "x^2"]
        );
        assert_eq!(spans[1].font.unwrap().weight, Weight::Bold);
        assert_eq!(spans[2].font.unwrap().style, FontStyle::Italic);
        assert_eq!(spans[2].font.unwrap().weight, Weight::Bold);
        assert!(spans[3].strikethrough);
        assert_eq!(spans[4].font, Some(font_mono()));
        assert!(spans[4].highlight.is_some(), "inline code has a background");
        assert_eq!(spans[5].link, Some(opens("https://rust-lang.org".into())));
        assert!(spans[5].underline);
        assert_eq!(spans[6].link, None, "unsafe schemes are not clickable");
        assert_eq!(spans[7].font, Some(EMOJI_FONT));
        assert_eq!(spans[8].font, Some(font_mono()));
    }

    #[test]
    fn mentions_and_spoilers() {
        let mut fx = Fx::new();
        let rc = fx.rc();
        let cx = Cx::new(&rc, "m1", None);
        let value = para(serde_json::json!([
            {"type": "MENTION_USER", "value": plain("bob")},
            {"type": "MENTION_USER", "value": plain("all")},
            {"type": "MENTION_CHANNEL", "value": plain("general")},
            {"type": "SPOILER", "value": [plain("secret")]},
            {"type": "SPOILER", "value": [plain("second")]},
        ]));
        let spans = inline_spans(&value, &cx);
        assert_eq!(spans[0].text.as_ref(), "@bob");
        assert_eq!(spans[0].link, Some(RenderMsg::OpenUser("bob".into())));
        assert_eq!(spans[1].text.as_ref(), "@all");
        assert_eq!(spans[1].link, None, "group mentions are not links");
        assert_eq!(spans[2].text.as_ref(), "#general");
        assert_eq!(spans[2].link, Some(RenderMsg::OpenRoom("general".into())));
        assert_eq!(
            spans[3].link,
            Some(RenderMsg::ToggleSpoiler("m1".into(), 0))
        );
        assert_eq!(
            spans[4].link,
            Some(RenderMsg::ToggleSpoiler("m1".into(), 1))
        );
        // Hidden: text drawn in its background colour.
        assert_eq!(spans[3].color, Some(tokens().text_secondary));
        fx.state.handle(&RenderMsg::ToggleSpoiler("m1".into(), 0));
        let rc = fx.rc();
        let cx = Cx::new(&rc, "m1", None);
        let spans = inline_spans(&value, &cx);
        assert_eq!(
            spans[3].color, None,
            "revealed spoiler uses the text colour"
        );
        assert_eq!(spans[4].color, Some(tokens().text_secondary));
    }

    #[test]
    fn mrkdwn_hostile_input_renders_quickly() {
        let fx = Fx::new();
        let rc = fx.rc();
        let cx = Cx::new(&rc, "m1", None);
        let inputs = [
            "*a ".repeat(20_000),
            " _a".repeat(20_000),
            "~~a ".repeat(15_000),
            "**a ".repeat(15_000),
            "*a _b ~c ".repeat(6_000),
            "[".repeat(60_000) + "](http://a)",
            "[a](".repeat(15_000),
            "<".repeat(60_000) + ">",
            "<http://a".repeat(6_000) + ">",
            "`".repeat(60_000),
            format!("*{}", "a\n".repeat(30_000)),
            format!("[{}](http://a b)", "x".repeat(60_000)),
        ];
        let start = std::time::Instant::now();
        for text in &inputs {
            let mut spans = Vec::new();
            mrkdwn_spans(&mut spans, text, &Fmt::default(), &cx, 0);
        }
        // A linear pass takes about half a second on a developer machine and
        // two seconds on the slowest CI runner seen; the old per-opener scans
        // took minutes.
        assert!(
            start.elapsed() < std::time::Duration::from_secs(60),
            "{:?}",
            start.elapsed()
        );
        // Past the size cap the text is still shown, unformatted.
        let big = "*b* ".repeat(20_000);
        let mut spans = Vec::new();
        mrkdwn_spans(&mut spans, &big, &Fmt::default(), &cx, 0);
        let shown: String = spans.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(shown, big);
    }

    #[test]
    fn mrkdwn_subset() {
        let fx = Fx::new();
        let rc = fx.rc();
        let cx = Cx::new(&rc, "m1", None);
        let mut spans = Vec::new();
        mrkdwn_spans(
            &mut spans,
            "All **checks** _ok_ ~no~ `make` [log](https://ci.example/1) <https://x.example/mr|MR> snake_case 2*3*4",
            &Fmt::default(),
            &cx,
            0,
        );
        let texts: Vec<&str> = spans.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(
            texts,
            [
                "All ",
                "checks",
                " ",
                "ok",
                " ",
                "no",
                " ",
                "make",
                " ",
                "log",
                " ",
                "MR",
                " snake_case 2*3*4"
            ]
        );
        assert_eq!(spans[1].font.unwrap().weight, Weight::Bold);
        assert_eq!(spans[3].font.unwrap().style, FontStyle::Italic);
        assert!(spans[5].strikethrough);
        assert_eq!(spans[7].font, Some(font_mono()));
        assert_eq!(spans[9].link, Some(opens("https://ci.example/1".into())));
        assert_eq!(spans[11].link, Some(opens("https://x.example/mr".into())));
    }

    #[test]
    fn deceptive_links_show_their_host() {
        let fx = Fx::new();
        let rc = fx.rc();
        let cx = Cx::new(&rc, "m1", None);
        let value = para(serde_json::json!([
            {"type": "LINK", "value": {"src": plain("https://evil.example/x"), "label": [plain("https://bank.example")]}},
            plain(" "),
            {"type": "LINK", "value": {"src": plain("https://www.rust-lang.org/learn"), "label": [plain("rust-lang.org")]}},
            plain(" "),
            {"type": "LINK", "value": {"src": plain("https://evil.example"), "label": [plain("Docs")]}},
        ]));
        let texts: Vec<String> = inline_spans(&value, &cx)
            .iter()
            .map(|s| s.text.to_string())
            .collect();
        assert_eq!(
            texts,
            [
                "https://bank.example",
                " (evil.example)",
                " ",
                "rust-lang.org",
                " ",
                "Docs"
            ]
        );
    }

    #[test]
    fn quote_link_space_is_trimmed() {
        let fx = Fx::new();
        let rc = fx.rc();
        let link = "https://chat.example.com/channel/x?msg=q1";
        let msg: Message = serde_json::from_value(serde_json::json!({
            "_id": "m1", "rid": "r", "msg": "", "u": {"_id": "u"},
            "attachments": [{"message_link": link, "text": "quoted"}]
        }))
        .unwrap();
        let cx = Cx::new(&rc, "m1", Some(&msg));
        let value = para(serde_json::json!([
            {"type": "LINK", "value": {"src": plain(link), "label": [plain(" ")]}},
            plain(" Agreed"),
        ]));
        let texts: Vec<String> = inline_spans(&value, &cx)
            .iter()
            .map(|s| s.text.to_string())
            .collect();
        assert_eq!(texts, ["Agreed"]);
    }

    #[test]
    fn stateless_bodies_reveal_spoilers() {
        let fx = Fx::new();
        let rc = RenderCtx {
            interactive: false,
            ..fx.rc()
        };
        let cx = Cx::new(&rc, "m1", None);
        let value = para(serde_json::json!([{"type": "SPOILER", "value": [plain("s")]}]));
        let spans = inline_spans(&value, &cx);
        assert_eq!(spans[0].link, None, "nobody would handle the toggle");
        assert_eq!(spans[0].color, None, "shown in the text colour");
        // Attachment spoilers have their own index range.
        let rc = fx.rc();
        let cx = Cx::new(&rc, "m1", None);
        cx.number_from(100);
        let spans = inline_spans(&value, &cx);
        assert_eq!(
            spans[0].link,
            Some(RenderMsg::ToggleSpoiler("m1".into(), 100))
        );
    }

    /// Big code blocks show their first lines until unfolded; stateless
    /// renders show everything.
    #[test]
    fn big_code_blocks_fold() {
        let lines: Vec<_> = (0..20)
            .map(|i| serde_json::json!({"type": "CODE_LINE", "value": plain(&format!("l{i}"))}))
            .collect();
        let md = serde_json::json!([{"type": "CODE", "language": "rust", "value": lines}]);
        let mut fx = Fx::new();
        let folded = body(md.clone(), &fx);
        assert!(folded.contains("l9") && !folded.contains("l10"), "{folded}");
        assert!(fx.state.handle(&RenderMsg::ToggleExpanded("m1".into(), 0)));
        let unfolded = body(md.clone(), &fx);
        assert!(unfolded.contains("l19"), "{unfolded}");
        let fx = Fx::new();
        let msg = Message {
            id: "m1".into(),
            md: Some(root(md)),
            ..Message::default()
        };
        let rc = RenderCtx {
            interactive: false,
            ..fx.rc()
        };
        let stateless = copied(crate::room::render::message_body_with(&msg, &rc));
        assert!(stateless.contains("l19"), "{stateless}");
        let shown = labels(crate::room::render::message_body_with(&msg, &rc));
        assert!(!shown.iter().any(|l| l.starts_with("Show")), "{shown:?}");
    }

    /// The fold footer names the hidden lines, then offers to fold again.
    #[test]
    fn code_fold_footer() {
        let lines: Vec<_> = (0..20)
            .map(|i| serde_json::json!({"type": "CODE_LINE", "value": plain(&format!("l{i}"))}))
            .collect();
        let md = serde_json::json!([{"type": "CODE", "language": "rust", "value": lines}]);
        let mut fx = Fx::new();
        let folded = body_labels(md.clone(), &fx);
        assert!(
            folded.iter().any(|l| l == "Show 10 more lines"),
            "{folded:?}"
        );
        assert!(fx.state.handle(&RenderMsg::ToggleExpanded("m1".into(), 0)));
        let unfolded = body_labels(md, &fx);
        assert!(unfolded.iter().any(|l| l == "Show less"), "{unfolded:?}");
    }

    /// Code blocks inside a hidden spoiler keep their fold indices: revealing
    /// the spoiler leaves an unfolded block after it unfolded.
    #[test]
    fn spoiler_keeps_code_fold_indices() {
        let code = |tag: &str| {
            let lines: Vec<_> = (0..20)
                .map(|i| {
                    serde_json::json!({"type": "CODE_LINE", "value": plain(&format!("{tag}{i}"))})
                })
                .collect();
            serde_json::json!({"type": "CODE", "language": "rust", "value": lines})
        };
        let md = serde_json::json!([
            {"type": "SPOILER_BLOCK", "value": [code("a")]},
            code("b"),
        ]);
        let mut fx = Fx::new();
        assert!(fx.state.handle(&RenderMsg::ToggleExpanded("m1".into(), 1)));
        let hidden = body(md.clone(), &fx);
        assert!(hidden.contains("b19") && !hidden.contains("a0"), "{hidden}");
        assert!(fx.state.handle(&RenderMsg::ToggleSpoiler("m1".into(), 0)));
        let shown = body(md, &fx);
        assert!(shown.contains("b19"), "{shown}");
        assert!(shown.contains("a9") && !shown.contains("a10"), "{shown}");
    }

    /// A long body is clipped behind "Show more" (interactive renders only)
    /// and offers "Show less" once expanded.
    #[test]
    fn long_body_folds() {
        let paras: Vec<_> = (0..30)
            .map(|i| serde_json::json!({"type": "PARAGRAPH", "value": [plain(&format!("p{i}"))]}))
            .collect();
        let md = serde_json::json!(paras);
        let mut fx = Fx::new();
        let folded = body_labels(md.clone(), &fx);
        assert!(folded.iter().any(|l| l == "Show more"), "{folded:?}");
        assert!(!folded.iter().any(|l| l == "Show less"), "{folded:?}");
        assert!(fx.state.handle(&RenderMsg::ToggleExpanded(
            "m1".into(),
            crate::room::render::fold::EXPAND_BODY
        )));
        let unfolded = body_labels(md.clone(), &fx);
        assert!(unfolded.iter().any(|l| l == "Show less"), "{unfolded:?}");
        assert!(!unfolded.iter().any(|l| l == "Show more"), "{unfolded:?}");
        let fx = Fx::new();
        let msg = Message {
            id: "m1".into(),
            md: Some(root(md)),
            ..Message::default()
        };
        let rc = RenderCtx {
            interactive: false,
            ..fx.rc()
        };
        let stateless = labels(crate::room::render::message_body_with(&msg, &rc));
        assert!(
            !stateless.iter().any(|l| l.starts_with("Show")),
            "{stateless:?}"
        );
        // A short body has no toggle.
        let short = body_labels(
            serde_json::json!([{"type": "PARAGRAPH", "value": [plain("hi")]}]),
            &fx,
        );
        assert!(!short.iter().any(|l| l.starts_with("Show")), "{short:?}");
    }

    #[test]
    fn plain_fallback_linkifies() {
        let fx = Fx::new();
        let rc = fx.rc();
        let cx = Cx::new(&rc, "m1", None);
        let mut spans = Vec::new();
        push_linkified(
            &mut spans,
            "see www.example.org, or 👍",
            &Fmt::default(),
            &cx,
        );
        let texts: Vec<&str> = spans.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(texts, ["see ", "www.example.org", ", or ", "👍"]);
        assert_eq!(spans[1].link, Some(opens("https://www.example.org".into())));
        assert_eq!(spans[3].font, Some(EMOJI_FONT));
    }

    /// Every block kind (and unknown nodes) renders and lays out.
    #[test]
    fn every_block_renders() {
        use iced::advanced::renderer::Headless;
        use iced_runtime::user_interface::{Cache, UserInterface};
        let fx = Fx::new();
        let rc = fx.rc();
        let md = root(serde_json::json!([
            {"type": "PARAGRAPH", "value": [plain("p")]},
            {"type": "HEADING", "level": 2, "value": [plain("h")]},
            {"type": "CODE", "language": "rust", "value": [{"type": "CODE_LINE", "value": plain("fn main() {}")}]},
            {"type": "QUOTE", "value": [{"type": "PARAGRAPH", "value": [plain("q")]}]},
            {"type": "UNORDERED_LIST", "value": [{"type": "LIST_ITEM", "value": [plain("u")]}]},
            {"type": "ORDERED_LIST", "value": [{"type": "LIST_ITEM", "number": 3, "value": [plain("o")]}]},
            {"type": "TASKS", "value": [{"type": "TASK", "status": true, "value": [plain("t")]}]},
            {"type": "SPOILER_BLOCK", "value": [{"type": "PARAGRAPH", "value": [plain("s")]}]},
            {"type": "BIG_EMOJI", "value": [{"type": "EMOJI", "value": null, "unicode": "🎉"}]},
            {"type": "LINE_BREAK", "value": null},
            {"type": "HORIZONTAL_RULE"},
            {"type": "KATEX", "value": "e^{i\\pi}"},
            {"type": "TABLE", "value": {"header": [{"type": "TABLE_CELL", "value": [plain("H")]}],
                "rows": [{"type": "TABLE_ROW", "value": [{"type": "TABLE_CELL", "value": [plain("c")]}]}]}},
            {"type": "HOLOGRAM", "value": [plain("fallback")]},
        ]));
        assert_eq!(md.len(), 14);
        let msg = Message {
            id: "m1".into(),
            ..Message::default()
        };
        let el = blocks(&md, &msg, &rc, usize::MAX, false, false).0;
        let mut renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
            iced::Font::DEFAULT,
            iced::Pixels(14.0),
        ));
        let ui = UserInterface::build(
            el,
            iced::Size::new(600.0, 2000.0),
            Cache::default(),
            &mut renderer,
        );
        drop(ui);
        let _ = renderer.screenshot(iced::Size::new(1, 1), 1.0, iced::Color::WHITE);
    }

    /// What "select all, copy" gives for `el` (a message body with its scope).
    fn copied(el: Element<'_, RenderMsg>) -> String {
        use iced_runtime::user_interface::{Cache, UserInterface};
        use rustket_ui::widget::selectable::{Copied, SelectAll};
        let mut renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
            iced::Font::DEFAULT,
            iced::Pixels(14.0),
        ));
        let mut ui = UserInterface::build(
            el,
            iced::Size::new(600.0, 4000.0),
            Cache::default(),
            &mut renderer,
        );
        ui.operate(&renderer, &mut SelectAll);
        let mut c = Copied::default();
        ui.operate(&renderer, &mut c);
        assert_eq!(c.texts.len(), 1, "one scope per body");
        c.texts.remove(0)
    }

    /// Every plain `text` widget's content (button labels, …) of `el`.
    fn labels(el: Element<'_, RenderMsg>) -> Vec<String> {
        use iced::advanced::widget::{Id, Operation};
        use iced_runtime::user_interface::{Cache, UserInterface};
        struct Texts(Vec<String>);
        impl Operation for Texts {
            fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
                operate(self);
            }
            fn text(&mut self, _id: Option<&Id>, _bounds: iced::Rectangle, text: &str) {
                self.0.push(text.to_owned());
            }
        }
        let mut renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
            iced::Font::DEFAULT,
            iced::Pixels(14.0),
        ));
        let mut ui = UserInterface::build(
            el,
            iced::Size::new(600.0, 4000.0),
            Cache::default(),
            &mut renderer,
        );
        let mut t = Texts(Vec::new());
        ui.operate(&renderer, &mut t);
        t.0
    }

    fn body_labels(md: serde_json::Value, fx: &Fx) -> Vec<String> {
        rust_i18n::set_locale("en");
        let msg = Message {
            id: "m1".into(),
            md: Some(root(md)),
            ..Message::default()
        };
        labels(crate::room::render::message_body_with(&msg, &fx.rc()))
    }

    fn body(md: serde_json::Value, fx: &Fx) -> String {
        rust_i18n::set_locale("en");
        let msg = Message {
            id: "m1".into(),
            md: Some(root(md)),
            ..Message::default()
        };
        copied(crate::room::render::message_body_with(&msg, &fx.rc()))
    }

    /// A line with spoilers as it is drawn: each span's text, what a click on
    /// it does, and whether it is covered.
    fn drawn_line(value: serde_json::Value, open: &[usize]) -> Vec<(String, &'static str, bool)> {
        let mut fx = Fx::new();
        for i in open {
            fx.state.handle(&RenderMsg::ToggleSpoiler("m1".into(), *i));
        }
        let rc = fx.rc();
        let cx = Cx::new(&rc, "m1", None);
        let spans = inline_spans(&para(value), &cx);
        let spans = spans.iter().map(|s| {
            let does = match &s.link {
                Some(RenderMsg::OpenUrl(_)) => "opens",
                Some(RenderMsg::ToggleSpoiler(..)) => "shows",
                _ => "",
            };
            let ground = s.highlight.map(|h| h.background);
            let covered = s.color.is_some_and(|c| ground == Some(c.into()));
            (s.text.to_string(), does, covered)
        });
        spans.collect()
    }

    /// A visible link has its host beside it, outside the spoiler, whatever
    /// is covered; the host of a covered link is covered with it.
    #[test]
    fn a_host_stands_on_the_side_of_its_link() {
        const E: &str = "https://evil.example/";
        let link = |label: serde_json::Value| serde_json::json!({"type": "LINK", "value": {"src": plain(E), "label": label}});
        let spoiler =
            |inner: serde_json::Value| serde_json::json!({"type": "SPOILER", "value": inner});
        let at = |text: &str, does: &'static str, covered| (text.to_owned(), does, covered);
        let host = " (evil.example)";

        let value = serde_json::json!([
            link(serde_json::json!([plain("github.com")])),
            spoiler(serde_json::json!([plain("@bob")])),
        ]);
        let visible = [at("github.com", "opens", false), at(host, "", false)];
        let shown = drawn_line(value.clone(), &[]);
        assert_eq!(shown[..2], visible);
        assert_eq!(shown[2..], [at("@bob", "shows", true)]);
        let shown = drawn_line(value, &[0]);
        assert_eq!(shown[..2], visible);
        assert_eq!(shown[2..], [at("@bob", "shows", false)]);

        let value = serde_json::json!([
            link(serde_json::json!([plain("bank.example")])),
            spoiler(serde_json::json!([link(serde_json::json!([plain("x")]))])),
        ]);
        let shown = drawn_line(value, &[]);
        let visible = [at("bank.example", "opens", false), at(host, "", false)];
        assert_eq!(shown[..2], visible);
        assert!(shown[2..].iter().all(|s| s.2), "{shown:?}");

        let value = serde_json::json!([
            plain("a "),
            spoiler(serde_json::json!([link(serde_json::json!([plain(
                "github.com"
            )]))])),
        ]);
        assert_eq!(
            drawn_line(value.clone(), &[]),
            [
                at("a ", "", false),
                at("github.com", "shows", true),
                at(host, "shows", true),
            ]
        );
        assert_eq!(
            drawn_line(value, &[0]),
            [
                at("a ", "", false),
                at("github.com", "opens", false),
                at(host, "", false),
            ]
        );

        // What stands under the spoiler is no part of the visible name.
        for (hidden, after) in [("://", " x"), ("\u{205F}\u{205F}", "@bob")] {
            let value = serde_json::json!([
                link(serde_json::json!([plain("github.com")])),
                spoiler(serde_json::json!([plain(hidden)])),
                plain(after),
            ]);
            for open in [&[][..], &[0]] {
                let shown = drawn_line(value.clone(), open);
                let visible = [at("github.com", "opens", false), at(host, "", false)];
                assert_eq!(shown[..2], visible, "{hidden:?} {open:?}");
            }
        }

        // The first of two spoilers alone.
        let value = serde_json::json!([
            spoiler(serde_json::json!([link(serde_json::json!([plain(
                "github.com"
            )]))])),
            spoiler(serde_json::json!([plain("@bob")])),
        ]);
        assert_eq!(drawn_line(value, &[0])[1], at(host, "", false));

        // A label that is partly covered.
        let value = serde_json::json!([link(serde_json::json!([
            plain("github.com"),
            spoiler(serde_json::json!([plain("@bob")])),
        ]))]);
        let shown = drawn_line(value, &[]);
        assert_eq!(
            shown[..2],
            [at("github.com", "opens", false), at(host, "", false)]
        );
        assert_eq!(shown[2..], [at("@bob", "shows", true)]);
    }

    /// Under a covered spoiler links, mentions and emoji are covered, and a
    /// click on them opens it.
    #[test]
    fn a_covered_spoiler_covers_all_it_holds() {
        let value = serde_json::json!([plain("a "), {"type": "SPOILER", "value": [
            {"type": "LINK", "value": {"src": plain("https://a.example/"), "label": [plain("docs")]}},
            {"type": "MENTION_USER", "value": plain("bob")},
            {"type": "EMOJI", "value": null, "unicode": "🎉"},
            plain("b 👍"),
        ]}]);
        let shown = drawn_line(value.clone(), &[]);
        assert_eq!(shown[0], ("a ".to_owned(), "", false));
        assert!(shown.len() > 5, "{shown:?}");
        for (text, does, covered) in &shown[1..] {
            assert_eq!((*does, *covered), ("shows", true), "{text}");
            assert!(!text.contains(['🎉', '👍']), "{text}");
        }
        let shown = drawn_line(value, &[0]);
        assert_eq!(shown[1], ("docs".to_owned(), "opens", false));
        assert!(shown.iter().all(|s| !s.2), "{shown:?}");
        let text: String = shown.iter().map(|s| s.0.as_str()).collect();
        assert!(text.contains("🎉") && text.contains("👍"), "{text}");
    }

    /// Copied text of every `md` node: markdown rendered to plain text, emoji
    /// as unicode, mentions as `@name`, links as their label (like a browser
    /// selection in the web client), list markers kept, table cells tabbed,
    /// hidden spoilers left out.
    #[test]
    fn copy_text_of_every_node() {
        let mut fx = Fx::new();
        let inline = body(
            serde_json::json!([{"type": "PARAGRAPH", "value": [
                plain("a "),
                {"type": "BOLD", "value": [plain("b"), {"type": "ITALIC", "value": [plain("bi")]}]},
                plain(" "),
                {"type": "STRIKE", "value": [plain("s")]},
                plain(" "),
                {"type": "INLINE_CODE", "value": plain("x()")},
                plain(" "),
                {"type": "LINK", "value": {"src": plain("https://rust-lang.org"), "label": [plain("Rust")]}},
                plain(" "),
                {"type": "LINK", "value": {"src": plain("https://example.org/x"), "label": []}},
                plain(" "),
                {"type": "MENTION_USER", "value": plain("bob")},
                plain(" "),
                {"type": "MENTION_CHANNEL", "value": plain("general")},
                plain(" "),
                {"type": "EMOJI", "value": plain("smile"), "shortCode": "smile"},
                {"type": "EMOJI", "value": null, "unicode": "🎉"},
                plain(" "),
                // Hidden: neither highlighted nor copied.
                {"type": "SPOILER", "value": [plain("secret")]},
                plain(" "),
                {"type": "INLINE_KATEX", "value": "x^2"},
                plain(" "),
                {"type": "TIMESTAMP", "value": {"timestamp": "1700000000", "format": "d"}},
                plain(" "),
                {"type": "COLOR", "value": {"r": 255, "g": 0, "b": 0, "a": 255}},
                plain(" "),
                {"type": "IMAGE", "value": {"src": plain("https://i.example/p.png"), "label": plain("pic")}},
                plain(" "),
                {"type": "MYSTERY", "value": [plain("unknown")]},
            ]}]),
            &fx,
        );
        let ts = format_timestamp(
            &TimestampValue {
                timestamp: "1700000000".into(),
                format: Some("d".into()),
            },
            true,
        );
        assert_eq!(
            inline,
            format!(
                "a bbi s x() Rust https://example.org/x @bob #general 😄🎉  x^2 {ts} ■ #ff0000 🖼 pic unknown"
            )
        );
        let blocks = body(
            serde_json::json!([
                {"type": "HEADING", "level": 1, "value": [plain("Title")]},
                {"type": "PARAGRAPH", "value": [plain("para")]},
                {"type": "CODE", "language": "rust", "value": [
                    {"type": "CODE_LINE", "value": plain("fn main() {")},
                    {"type": "CODE_LINE", "value": plain("}")}
                ]},
                {"type": "QUOTE", "value": [{"type": "PARAGRAPH", "value": [plain("quoted")]}]},
                {"type": "BLOCKQUOTE", "value": [{"type": "PARAGRAPH", "value": [plain("legacy")]}]},
                {"type": "UNORDERED_LIST", "value": [{"type": "LIST_ITEM", "value": [plain("u1")]}, {"type": "LIST_ITEM", "value": [plain("u2")]}]},
                {"type": "ORDERED_LIST", "value": [{"type": "LIST_ITEM", "number": 3, "value": [plain("o3")]}]},
                {"type": "TASKS", "value": [{"type": "TASK", "status": true, "value": [plain("done")]}]},
                // Hidden behind its button: not copied.
                {"type": "SPOILER_BLOCK", "value": [{"type": "PARAGRAPH", "value": [plain("hidden")]}]},
                {"type": "LINE_BREAK", "value": null},
                {"type": "HORIZONTAL_RULE"},
                {"type": "KATEX", "value": "e^{i\\pi}"},
                {"type": "TABLE", "value": {"header": [
                        {"type": "TABLE_CELL", "value": [plain("H1")]},
                        {"type": "TABLE_CELL", "value": [plain("H2")]}],
                    "rows": [{"type": "TABLE_ROW", "value": [
                        {"type": "TABLE_CELL", "value": [plain("c1")]},
                        {"type": "TABLE_CELL", "value": [plain("c2")]}]}]}},
                {"type": "BIG_EMOJI", "value": [
                    {"type": "EMOJI", "value": null, "unicode": "🎉"},
                    {"type": "EMOJI", "value": null, "unicode": "👍"}]},
                {"type": "HOLOGRAM", "value": [plain("fallback")]},
            ]),
            &fx,
        );
        assert_eq!(
            blocks,
            "Title\npara\nfn main() {\n}\nquoted\nlegacy\n• u1\n• u2\n3. o3\ndone\ne^{i\\pi}\nH1\tH2\nc1\tc2\n🎉👍\nfallback"
        );
        // Revealed, the spoiler is ordinary text.
        fx.state.handle(&RenderMsg::ToggleSpoiler("m1".into(), 0));
        let revealed = body(
            serde_json::json!([{"type": "PARAGRAPH", "value": [
                plain("a "), {"type": "SPOILER", "value": [plain("secret")]}, plain(" b")
            ]}]),
            &fx,
        );
        assert_eq!(revealed, "a secret b");
        // Messages without `md` and attachment text are selectable too.
        let msg: Message = serde_json::from_value(serde_json::json!({
            "_id": "m2", "rid": "r", "msg": "plain www.example.org\nnext line", "u": {"_id": "u"},
            "attachments": [{"text": "*bold* and `code`", "title": "T"}]
        }))
        .unwrap();
        let rc = fx.rc();
        assert_eq!(
            copied(crate::room::render::message_body_with(&msg, &rc)),
            "plain www.example.org\nnext line\nbold and code"
        );
    }

    #[test]
    fn timestamps() {
        rust_i18n::set_locale("en");
        let now = Local.with_ymd_and_hms(2026, 3, 12, 14, 5, 9).unwrap();
        let d = RcDate::from_millis(now.timestamp_millis()).unwrap();
        assert_eq!(format_date_with(d, "t", true, now), "14:05");
        assert_eq!(format_date_with(d, "t", false, now), "2:05 PM");
        assert_eq!(format_date_with(d, "T", true, now), "14:05:09");
        assert_eq!(format_date_with(d, "d", true, now), "Mar 12, 2026");
        assert_eq!(format_date_with(d, "D", true, now), "March 12, 2026");
        assert_eq!(format_date_with(d, "f", true, now), "March 12, 2026 14:05");
        assert_eq!(
            format_date_with(d, "F", true, now),
            "Thursday, March 12, 2026 14:05"
        );
        let later = RcDate::from_millis((now + Duration::hours(3)).timestamp_millis()).unwrap();
        assert_eq!(format_date_with(later, "R", true, now), "in 3 hours");
        let before = RcDate::from_millis((now - Duration::minutes(5)).timestamp_millis()).unwrap();
        assert_eq!(format_date_with(before, "R", true, now), "5 minutes ago");
        let one = RcDate::from_millis((now - Duration::minutes(1)).timestamp_millis()).unwrap();
        assert_eq!(format_date_with(one, "R", true, now), "1 minute ago");
    }

    #[test]
    fn unknown_text_extracts_values() {
        let v = serde_json::json!({"type": "NEW", "value": [{"type": "PLAIN_TEXT", "value": "a"}, {"value": "b"}, 3]});
        let mut s = String::new();
        unknown_text(&v, &mut s, 0);
        assert_eq!(s, "ab");
    }

    /// H4 under the Rocket.Chat look: text-only chips in the medium weight,
    /// "@" / "#" only with `mentionsWithSymbol`, unresolved mentions plain,
    /// channels by `fname`.
    #[test]
    fn rocketchat_mentions_are_coloured_text() {
        use rustket_ui::theme::with_indicator_look;
        let mut fx = Fx::new();
        fx.ws.apply_me(
            serde_json::from_value(serde_json::json!({"_id": "me", "username": "me"})).unwrap(),
        );
        let mention = |id: &str, username: &str, name: &str| rocketchat::models::Mention {
            id: id.into(),
            username: Some(username.into()),
            name: Some(name.into()),
            ..Default::default()
        };
        let msg = Message {
            id: "m1".into(),
            u: rocketchat::models::UserRef {
                id: "bob".into(),
                ..Default::default()
            },
            mentions: Some(vec![
                mention("me", "me", "Me Myself"),
                mention("bob", "bob", "Bob Builder"),
                mention("all", "all", ""),
            ]),
            channels: Some(vec![rocketchat::models::ChannelRef {
                id: "g".into(),
                name: Some("general".into()),
                fname: Some("General Talk".into()),
            }]),
            ..Default::default()
        };
        let value = para(serde_json::json!([
            {"type": "MENTION_USER", "value": plain("me")},
            {"type": "MENTION_USER", "value": plain("bob")},
            {"type": "MENTION_USER", "value": plain("all")},
            {"type": "MENTION_USER", "value": plain("here")},
            {"type": "MENTION_USER", "value": plain("ghost")},
            {"type": "MENTION_CHANNEL", "value": plain("general")},
            {"type": "MENTION_CHANNEL", "value": plain("nowhere")},
        ]));
        let t = tokens();
        with_indicator_look(IndicatorLook::RocketChat, || {
            let rc = fx.rc();
            let cx = Cx::new(&rc, "m1", Some(&msg));
            let spans = inline_spans(&value, &cx);
            let texts: Vec<&str> = spans.iter().map(|s| s.text.as_ref()).collect();
            assert_eq!(
                texts,
                [
                    "me",
                    "bob",
                    "all",
                    "here",
                    "@ghost",
                    "General Talk",
                    "#nowhere"
                ]
            );
            assert_eq!(spans[0].color, Some(t.rc_mention_me));
            assert_eq!(spans[1].color, Some(t.rc_mention_other));
            assert_eq!(spans[2].color, Some(t.rc_mention_all));
            assert_eq!(spans[3].color, Some(t.rc_mention_all));
            assert_eq!(spans[5].color, Some(t.rc_mention_channel));
            for i in [0, 1, 2, 3, 5] {
                assert!(spans[i].highlight.is_none(), "no chip background: {i}");
                assert_eq!(spans[i].font, Some(font_medium()), "{i}");
            }
            assert_eq!(spans[1].link, Some(RenderMsg::OpenUser("bob".into())));
            assert_eq!(spans[2].link, None, "group mentions are not links");
            assert_eq!(spans[5].link, Some(RenderMsg::OpenRoom("general".into())));
            // Unresolved: plain text, not clickable.
            assert!(spans[4].link.is_none() && spans[4].color.is_none());
            assert!(spans[6].link.is_none() && spans[6].color.is_none());
        });
        // Real names and the account's "mentions with symbol".
        fx.ws.apply_me(
            serde_json::from_value(serde_json::json!({
                "_id": "me", "username": "me",
                "settings": {"preferences": {"mentionsWithSymbol": true}}
            }))
            .unwrap(),
        );
        with_indicator_look(IndicatorLook::RocketChat, || {
            let rc = RenderCtx {
                use_real_names: true,
                ..fx.rc()
            };
            let cx = Cx::new(&rc, "m1", Some(&msg));
            let spans = inline_spans(&value, &cx);
            let texts: Vec<&str> = spans.iter().map(|s| s.text.as_ref()).collect();
            assert_eq!(
                texts,
                [
                    "@Me Myself",
                    "@Bob Builder",
                    "@all",
                    "@here",
                    "@ghost",
                    "#General Talk",
                    "#nowhere"
                ]
            );
        });
        // The Rustket look keeps its chips.
        with_indicator_look(IndicatorLook::Rustket, || {
            let rc = fx.rc();
            let cx = Cx::new(&rc, "m1", Some(&msg));
            let spans = inline_spans(&value, &cx);
            assert_eq!(spans[0].text.as_ref(), "@me");
            assert_eq!(spans[0].color, Some(t.mention_me_fg));
            assert_eq!(spans[4].text.as_ref(), "@ghost");
            assert_eq!(spans[4].color, Some(t.mention_fg));
            assert_eq!(spans[6].text.as_ref(), "#nowhere");
        });
    }

    /// H5 under the Rocket.Chat look: white on `rc_danger`, square, the
    /// surrounding weight, also in link labels (still links) and in the
    /// user's own messages.
    #[test]
    fn rocketchat_marks_highlight_words_everywhere() {
        use rustket_ui::theme::with_indicator_look;
        let mut fx = Fx::new();
        fx.ws.apply_me(
            serde_json::from_value(serde_json::json!({
                "_id": "me", "username": "me",
                "settings": {"preferences": {"highlights": ["deploy"]}}
            }))
            .unwrap(),
        );
        let msg = |uid: &str| Message {
            id: "m1".into(),
            msg: "Deploy now [deploy](https://x.org)".into(),
            u: rocketchat::models::UserRef {
                id: uid.into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let value = para(serde_json::json!([
            plain("Deploy now "),
            {"type": "LINK", "value": {"src": {"type": "PLAIN_TEXT", "value": "https://x.org"}, "label": [plain("deploy")]}},
        ]));
        let t = tokens();
        with_indicator_look(IndicatorLook::RocketChat, || {
            for uid in ["bob", "me"] {
                let m = msg(uid);
                let rc = fx.rc();
                let cx = Cx::new(&rc, "m1", Some(&m)).with_highlights(&m);
                let spans = inline_spans(&value, &cx);
                let texts: Vec<&str> = spans.iter().map(|s| s.text.as_ref()).collect();
                assert_eq!(texts, ["Deploy", " now ", "deploy"], "{uid}");
                for i in [0, 2] {
                    let h = spans[i].highlight.unwrap();
                    assert_eq!(h.background, t.rc_danger.into(), "{uid} {i}");
                    assert_eq!(h.border.radius, border::Radius::default());
                    assert_eq!(spans[i].color, Some(t.rc_badge_fg));
                    assert_eq!(spans[i].font, Some(font_regular()));
                }
                assert!(spans[1].highlight.is_none());
                assert_eq!(spans[2].link, Some(opens("https://x.org".into())));
                assert!(spans[2].underline && !spans[0].underline);
            }
            // System messages stay unmarked.
            let sys = Message {
                t: Some("uj".into()),
                ..msg("bob")
            };
            let rc = fx.rc();
            let cx = Cx::new(&rc, "m1", Some(&sys)).with_highlights(&sys);
            let spans = inline_spans(&value, &cx);
            assert!(spans.iter().all(|s| s.highlight.is_none()));
        });
    }

    /// The address of a target, wherever a span keeps it.
    fn target_ptr(s: &Sp) -> Option<*const u8> {
        match &s.link {
            Some(RenderMsg::OpenUrl(u)) => Some(u.address().as_ptr()),
            _ => None,
        }
    }

    /// Every span of one LINK holds the same target, not a copy each: a
    /// long target with many labels made a row hold gigabytes.
    #[test]
    fn link_spans_share_one_target() {
        let fx = Fx::new();
        let rc = fx.rc();
        let cx = Cx::new(&rc, "m1", None);
        let src = format!("https://example.org/{}", "a".repeat(4000));
        let value = para(serde_json::json!([
            {"type": "LINK", "value": {"src": plain(&src), "label": [
                plain("one "),
                {"type": "BOLD", "value": [plain("two ")]},
                {"type": "ITALIC", "value": [plain("three "), {"type": "STRIKE", "value": [plain("four")]}]},
                {"type": "INLINE_CODE", "value": plain("five")},
            ]}},
        ]));
        let spans = inline_spans(&value, &cx);
        let ptrs: Vec<*const u8> = spans.iter().filter_map(target_ptr).collect();
        assert_eq!(ptrs.len(), 5, "{spans:?}");
        assert!(ptrs.iter().all(|p| *p == ptrs[0]), "one shared target");
        assert_eq!(
            spans[0].link,
            Some(opens(src.clone())),
            "the target itself is unchanged"
        );
    }

    /// A mention span shows at most 64 characters of a name, then "…"; a
    /// shorter name is shown whole.
    #[test]
    fn mention_spans_show_at_most_64_characters() {
        use rustket_ui::theme::with_indicator_look;
        let long = "n".repeat(1000);
        let msg = Message {
            id: "m1".into(),
            mentions: Some(vec![
                rocketchat::models::Mention {
                    id: "u1".into(),
                    username: Some("bob".into()),
                    name: Some(long.clone()),
                    ..Default::default()
                },
                rocketchat::models::Mention {
                    id: "u2".into(),
                    username: Some("ann".into()),
                    name: Some("Ann Smith".into()),
                    ..Default::default()
                },
            ]),
            channels: Some(vec![rocketchat::models::ChannelRef {
                id: "g".into(),
                name: Some("general".into()),
                fname: Some(long.clone()),
            }]),
            ..Default::default()
        };
        let value = para(serde_json::json!([
            {"type": "MENTION_USER", "value": plain("bob")},
            {"type": "MENTION_USER", "value": plain("ann")},
            {"type": "MENTION_CHANNEL", "value": plain("general")},
            {"type": "MENTION_USER", "value": plain(&long)},
        ]));
        let fx = Fx::new();
        let cut = format!("{}…", "n".repeat(64));
        for look in [IndicatorLook::Rustket, IndicatorLook::RocketChat] {
            with_indicator_look(look, || {
                let rc = RenderCtx {
                    use_real_names: true,
                    ..fx.rc()
                };
                let cx = Cx::new(&rc, "m1", Some(&msg));
                let spans = inline_spans(&value, &cx);
                for s in &spans {
                    assert!(s.text.chars().count() <= 66, "{look:?}: {}", s.text.len());
                }
                let texts: Vec<&str> = spans.iter().map(|s| s.text.as_ref()).collect();
                match look {
                    IndicatorLook::Rustket => assert_eq!(
                        texts,
                        [
                            format!("@{cut}").as_str(),
                            "@Ann Smith",
                            "#general",
                            &format!("@{cut}")
                        ]
                    ),
                    IndicatorLook::RocketChat => {
                        assert_eq!(texts, [cut.as_str(), "Ann Smith", &cut, &format!("@{cut}")])
                    }
                }
                // The link still names the whole user.
                assert_eq!(spans[0].link, Some(RenderMsg::OpenUser("bob".into())));
            });
        }
    }

    /// The emoji font only for text of the message-parser grammar's emoji
    /// classes: shaping other text in it is quadratic.
    #[test]
    fn emoji_font_only_for_grammar_emoji() {
        let fx = Fx::new();
        let rc = fx.rc();
        let cx = Cx::new(&rc, "m1", None);
        let emoji = |u: &str| {
            para(serde_json::json!([
                {"type": "EMOJI", "unicode": u, "value": plain(u)},
            ]))
        };
        for u in [
            "1\u{FE0F}\u{20E3}",
            "#\u{20E3}",
            "\u{00A9}\u{FE0F}",
            "\u{1F1FA}\u{1F1F8}",
            "\u{1F3F4}\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}",
            "\u{1F469}\u{1F3FD}\u{200D}\u{1F4BB}",
            "\u{1F600}",
            "\u{26A1}",
        ] {
            let spans = inline_spans(&emoji(u), &cx);
            assert_eq!(spans.len(), 1, "{u:?}");
            assert_eq!(spans[0].text.as_ref(), u);
            assert_eq!(spans[0].font, Some(EMOJI_FONT), "{u:?}");
        }
        for u in ["u".repeat(10), "u".repeat(100_000)] {
            let spans = inline_spans(&emoji(&u), &cx);
            let text: String = spans.iter().map(|s| s.text.as_ref()).collect();
            assert_eq!(text, u);
            assert!(
                spans.iter().all(|s| s.font != Some(EMOJI_FONT)),
                "{spans:?}"
            );
        }
    }

    /// The classifier by grammar class: one emoji of a class, at most 64
    /// bytes; partial sequences, bare text-default characters and text are
    /// not.
    #[test]
    fn grammar_emoji_classes() {
        for (class, yes) in [
            ("keycap", "1\u{FE0F}\u{20E3}"),
            ("keycap without VS16", "*\u{20E3}"),
            ("VS16", "\u{2122}\u{FE0F}"),
            ("VS16 astral", "\u{1F170}\u{FE0F}"),
            ("flag", "\u{1F1E9}\u{1F1EA}"),
            (
                "tag sequence",
                "\u{1F3F4}\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}",
            ),
            (
                "ZWJ with skin tone",
                "\u{1F9D1}\u{1F3FF}\u{200D}\u{1F91D}\u{200D}\u{1F9D1}\u{1F3FB}",
            ),
            ("pictograph with VS16", "\u{2764}\u{FE0F}"),
            ("emoticon", "\u{1F602}"),
            ("transport", "\u{1F680}"),
            ("technical", "\u{231A}"),
            ("square", "\u{1F7E9}"),
            ("badge", "\u{1F201}"),
        ] {
            assert!(is_grammar_emoji(yes), "{class}: {yes:?}");
        }
        for (what, no) in [
            ("text", "u".repeat(10)),
            ("empty", String::new()),
            ("bare text-default", "\u{00A9}".to_owned()),
            ("one regional indicator", "\u{1F1E9}".to_owned()),
            ("keycap base only", "1".to_owned()),
            ("trailing joiner", "\u{1F469}\u{200D}".to_owned()),
            (
                "tag sequence without cancel",
                "\u{1F3F4}\u{E0067}".to_owned(),
            ),
            ("two emoji", "\u{1F602}\u{1F602}".to_owned()),
            (
                "over 64 bytes",
                "\u{1F469}\u{200D}".repeat(10) + "\u{1F469}",
            ),
            ("emoji then text", "\u{1F602}u".to_owned()),
        ] {
            assert!(!is_grammar_emoji(&no), "{what}: {no:?}");
        }
    }

    /// At most ten link previews per row; fewer are all shown.
    #[test]
    fn at_most_ten_link_previews() {
        let fx = Fx::new();
        let rc = fx.rc();
        let msg = |n: usize| Message {
            id: "m1".into(),
            urls: Some(
                (0..n)
                    .map(|i| {
                        serde_json::from_value(serde_json::json!({
                            "url": format!("https://example.org/{i}"),
                            "meta": {"pageTitle": format!("Page {i}")}
                        }))
                        .unwrap()
                    })
                    .collect(),
            ),
            ..Default::default()
        };
        assert_eq!(
            super::super::attachments::link_previews(
                &msg(3),
                &rc,
                &mut super::super::fold::Budget::new(0)
            )
            .len(),
            3
        );
        assert_eq!(
            super::super::attachments::link_previews(
                &msg(15),
                &rc,
                &mut super::super::fold::Budget::new(0)
            )
            .len(),
            10
        );
    }

    /// The four kinds of text block, each holding `c`.
    fn text_blocks(c: &str, cx: &Cx<'_, '_>) -> Vec<(&'static str, El)> {
        let cells = vec![
            serde_json::from_value::<TableCell>(
                serde_json::json!({"type": "TABLE_CELL", "value": [plain(c)]}),
            )
            .unwrap(),
        ];
        vec![
            ("paragraph", paragraph(vec![span(c.to_owned())], TEXT_BODY)),
            ("list", list_row("•".into(), vec![span(c.to_owned())])),
            (
                "table",
                table(&cells, std::iter::once(cells.as_slice()), cx),
            ),
            (
                "inline",
                inline_paragraph(&para(serde_json::json!([plain(c)])), cx, TEXT_SMALL),
            ),
        ]
    }

    // One unbreakable word (a path, a class name, an id) ran past the body
    // column.
    #[test]
    fn long_word_stays_in_the_body() {
        let fx = Fx::new();
        let rc = fx.rc();
        for (name, c) in crate::tree_probe::wrapping_contents() {
            // cosmic-text does not wrap a line that holds a bidi override or
            // isolate, in any wrapping mode: a defect of its own, left here.
            if name == "controls" {
                continue;
            }
            for width in [212.0, 272.0, 352.0] {
                let cx = Cx::new(&rc, "m1", None);
                for (kind, el) in text_blocks(&c, &cx) {
                    let o = crate::tree_probe::overflow(el, width, 4000.0);
                    assert_eq!(o.ink_beyond, 0, "{kind} {name} at {width}");
                }
            }
        }
    }

    /// `c1-ordinary.png` and `c1-long.png` for the overflow pictures.
    pub(crate) fn overflow_shot(dir: &std::path::Path) {
        let latin = crate::tree_probe::long_contents()[0].1.clone();
        for (file, c) in [
            (
                "c1-ordinary.png",
                "The report is in the shared folder, see the link in the channel topic.",
            ),
            ("c1-long.png", latin.as_str()),
        ] {
            crate::tree_probe::shoot(
                paragraph(vec![span(c.to_owned())], TEXT_BODY),
                272.0,
                200.0,
                dir,
                file,
            );
        }
    }
}
