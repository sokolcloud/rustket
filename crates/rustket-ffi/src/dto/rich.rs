//! Message text as a flat rich-text model: blocks of styled spans, without
//! recursion, so that it maps directly onto Swift `AttributedString` and
//! Compose `AnnotatedString`. Built from the message's `md` tree
//! (`@rocket.chat/message-parser`), or from `msg` when there is no usable tree.

use std::borrow::Cow;
use std::cell::{Cell, OnceCell, Ref, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use rocketchat::ServerUrl;
use rocketchat::models::Message;
use rocketchat::models::md::{self, Block, Inline, ListItem};
use rustket_core::emoji::{EmojiRegistry, ResolvedEmoji};
use rustket_core::links::{Covers, Home, Piece, hosts_to_name, stand_beside};

use super::text::{
    MAX_ID_LEN, MAX_LABEL, cut_at, is_blank_text, is_direction_control, label, shown_label,
    shown_text, trim_start_bounded,
};

/// The text of a message, top to bottom.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct RichText {
    pub blocks: Vec<TextBlock>,
}

/// One line-level element (a paragraph, a heading, one list item, one code
/// block, …). Nested structures are flattened: a quote raises `quote_depth`
/// of the blocks inside it, a list gives one block per item.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct TextBlock {
    pub kind: BlockKind,
    /// How many quotes this block sits in (0: not quoted); draw one bar per
    /// level.
    pub quote_depth: u8,
    /// The text, in order. Empty for a blank line (`Paragraph`) and a rule.
    pub spans: Vec<TextSpan>,
}

/// What a [`TextBlock`] is.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum BlockKind {
    /// Body text; with no spans, an empty line.
    Paragraph,
    /// A heading, level 1 (largest) to 4.
    Heading { level: u8 },
    /// Preformatted text in a monospace font, lines separated by `\n`, not
    /// wrapped. Also used for maths (KaTeX source) and for each row of a
    /// table (cells separated by ` | `). `language`: the one-line label the
    /// sender gave (`rust`), `None` when none.
    Code { language: Option<String> },
    /// One item of a list. `ordered`: draw `number` followed by a dot,
    /// otherwise a bullet. `level` is the nesting depth (always 0 today: the
    /// server's tree does not nest lists).
    ListItem {
        ordered: bool,
        number: Option<u64>,
        level: u8,
    },
    /// One item of a task list, with a read-only checkbox.
    Task { done: bool },
    /// A message of only emoji: draw it large.
    BigEmoji,
    /// A horizontal rule; no spans.
    Rule,
}

/// A run of text with one style. The flags combine (bold italic strike, …).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, uniffi::Record)]
pub struct TextSpan {
    /// The text to draw. For a mention it is `@name` / `#name`, for an emoji
    /// the Unicode emoji or `:shortcode:`, for a timestamp a fallback.
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    /// Monospace: inline code, inline maths and the text of a `Code` block.
    pub code: bool,
    /// Hidden until the user taps it.
    pub spoiler: bool,
    /// An `http`, `https` or `mailto` URL to open in the browser on tap, in
    /// the WHATWG URL parser's canonical form. Other schemes are never given.
    /// When the label reads as another place than the one it opens
    /// (`rustket_core::links`), a span with `names_host` follows it, or goes
    /// before a long one.
    pub link: Option<String>,
    /// The span is a mention: tap to open the user or room. A mention of a
    /// name longer than 255 bytes is plain text instead.
    pub mention: Option<MentionRef>,
    /// The span is an emoji; draw `EmojiRef.image_url` in its place when it
    /// has one. An emoji node with a value (Unicode, shortcode or text)
    /// longer than 255 bytes is plain text instead: its Unicode value, or
    /// its shortcode between colons (no closing colon when it was cut).
    pub emoji: Option<EmojiRef>,
    /// The span is a point in time (Unix milliseconds): format it in the
    /// user's time zone and locale; `text` is the fallback.
    pub timestamp_ms: Option<i64>,
    /// The span is ` (host)`, where the link right before it leads, or
    /// `(host) `, where the one right after it does: a space first or last
    /// tells which. It belongs to the link's label: never cut the text
    /// between the two or draw the label without it. Drawn like a hint, it
    /// opens nothing.
    #[uniffi(default = false)]
    pub names_host: bool,
}

/// What a mention span points at.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct MentionRef {
    pub kind: MentionKind,
    /// The user name (`User`), the room name as written (`Room`), `all` or
    /// `here`.
    pub target: String,
}

/// The kind of a mention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum MentionKind {
    User,
    Room,
    /// `@all`: everyone in the room.
    All,
    /// `@here`: everyone active in the room.
    Here,
}

/// An emoji in a message text.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct EmojiRef {
    /// The code without colons (`smile`, `party_parrot`); empty when the
    /// message gave only the Unicode form and it has no known code.
    pub shortcode: String,
    /// The Unicode emoji, when it is one.
    pub unicode: Option<String>,
    /// A custom emoji of the server: a same-origin image URL, loaded with
    /// `Account.fetch_asset`. Show the span's text until it is loaded.
    pub image_url: Option<String>,
}

/// What a message's text needs besides the message.
pub(crate) struct RichContext<'a> {
    pub emoji: &'a EmojiRegistry,
    pub url: &'a ServerUrl,
    /// The `Site_Url` setting, which the server's permalinks may name.
    pub site: Option<&'a str>,
    /// Show real names in user mentions the message resolves.
    pub real_names: bool,
}

/// The rich text of `m`: its `md` tree, or one paragraph per line of `msg`
/// when the tree is absent, empty or has a node this version does not know.
/// A body whose tree the gate dropped (`md_dropped`) is such plain text too:
/// the desktop parses it for its formatting, the facade does not (it would
/// parse every such row again on every publish).
/// Every span is cleaned ([`shown_text`]): no direction control, no paragraph
/// separator but `\n`. The `[ ](permalink)` link of a quote
/// or forward is left out: its attachment stands for it. The result weighs at
/// most `limit` (see [`weight`]; at least [`MIN_WEIGHT`]): a longer text is
/// cut and ends with a `…` span. Also what it is charged (see [`render`])
/// and whether it was cut.
pub(crate) fn rich_text_charged(
    m: &Message,
    cx: &RichContext<'_>,
    limit: usize,
) -> (RichText, usize, bool) {
    let tree =
        m.md.as_deref()
            .filter(|root| !root.is_empty() && !md::contains_unknown(root));
    let Some(root) = tree else {
        // A quote reply on its way has no tree yet: its quote links are not
        // shown (the echo's quote attachments show them).
        let msg = if m.temp == Some(true) {
            let msg = without_quote_lines(&m.msg);
            // A forwarded message sent without words: the address, as the
            // room list shows it.
            only_quote_link(msg).unwrap_or(msg)
        } else {
            &m.msg
        };
        return plain_cut(msg, limit);
    };
    let source = Source {
        msg: &m.msg,
        mentions: m.mentions.as_deref().unwrap_or_default(),
        links: Links::Attachments(m.attachments.as_deref().unwrap_or_default()),
    };
    render(root, &source, cx, limit)
}

/// [`rich_text_charged`] without the charge.
#[cfg(test)]
pub(crate) fn rich_text(m: &Message, cx: &RichContext<'_>, limit: usize) -> RichText {
    rich_text_charged(m, cx, limit).0
}

/// What a tree's nodes refer to besides the tree.
struct Source<'a> {
    /// The message text, which timestamp fallback ranges index.
    msg: &'a str,
    /// Resolved user mentions, for real names.
    mentions: &'a [rocketchat::models::Mention],
    /// Where the quote links to leave out come from.
    links: Links<'a>,
}

enum Links<'a> {
    /// The `message_link` of each attachment (a message's own).
    Attachments(&'a [rocketchat::models::MessageAttachment]),
    /// Given (an attachment's nested quotes).
    Given(&'a [String]),
}

/// The text of `root` and what it is charged: its weight and what its spans
/// cost beyond it (work that is not shown, see [`Meter::span_costing`]),
/// never more than `limit` (or its weight, when that is more); and whether
/// it was cut (it then ends with the mark).
fn render(
    root: &[Block],
    source: &Source<'_>,
    cx: &RichContext<'_>,
    limit: usize,
) -> (RichText, usize, bool) {
    let mut w = Walker::new(source, cx, limit);
    w.blocks(root, 0, false);
    charged(w.out, &w.meter, limit)
}

/// `blocks` as a text, what it is charged and whether it was cut, once
/// `meter` has weighed them within `limit`.
fn charged(blocks: Vec<TextBlock>, meter: &Meter, limit: usize) -> (RichText, usize, bool) {
    let text = RichText { blocks };
    let shown = weight(&text);
    let charged = shown.max(shown.saturating_add(meter.unshown.get()).min(limit));
    (text, charged, meter.is_cut())
}

/// The bytes UniFFI writes for a string: its length (4) and its UTF-8.
fn str_weight(s: &str) -> usize {
    4 + s.len()
}

fn opt_str_weight(s: Option<&str>) -> usize {
    1 + s.map_or(0, str_weight)
}

/// What a span weighs: the bytes UniFFI writes for it (strings with their
/// lengths, one per flag and option tag, 8 for a number).
pub(crate) fn span_weight(s: &TextSpan) -> usize {
    str_weight(&s.text)
        + 6
        + opt_str_weight(s.link.as_deref())
        + 1
        + s.mention.as_ref().map_or(0, |m| 4 + str_weight(&m.target))
        + 1
        + s.emoji.as_ref().map_or(0, |e| {
            str_weight(&e.shortcode)
                + opt_str_weight(e.unicode.as_deref())
                + opt_str_weight(e.image_url.as_deref())
        })
        + 1
        + s.timestamp_ms.map_or(0, |_| 8)
}

/// What a block weighs without its spans: its kind, depth and span count.
fn block_weight(kind: &BlockKind) -> usize {
    let fields = match kind {
        BlockKind::Paragraph | BlockKind::BigEmoji | BlockKind::Rule => 0,
        BlockKind::Heading { .. } | BlockKind::Task { .. } => 1,
        BlockKind::Code { language } => opt_str_weight(language.as_deref()),
        BlockKind::ListItem { number, .. } => 1 + 1 + number.map_or(0, |_| 8) + 1,
    };
    4 + fields + 1 + 4
}

/// What a rich text weighs: exactly the bytes UniFFI writes for it, which
/// the host's binding then turns into objects. Every renderer here keeps it
/// within its limit.
pub(crate) fn weight(r: &RichText) -> usize {
    4 + r
        .blocks
        .iter()
        .map(|b| block_weight(&b.kind) + b.spans.iter().map(span_weight).sum::<usize>())
        .sum::<usize>()
}

/// The mark that ends a cut text.
const MARK: &str = "…";

/// What a timestamp's range fallback leaves of the meter besides its span's
/// fixed weight: room for the second unit of a pair and for the first
/// character of its slice, so that a node that is read never shows only the
/// mark.
const RANGE_KEEP: usize = 4;

/// What the mark weighs as a paragraph of its own: the least a cut text
/// weighs, besides its block list.
const MARK_WEIGHT: usize = 4 + 1 + 4 + (4 + 3 + 6 + 4);

/// The least weight a text is given: an empty one, or the mark alone.
pub(crate) const MIN_WEIGHT: usize = 4 + MARK_WEIGHT;

/// The span that names `host` beside a link in `style`.
fn host_span(style: &TextSpan, text: String) -> TextSpan {
    TextSpan {
        text,
        bold: style.bold,
        italic: style.italic,
        strike: style.strike,
        spoiler: style.spoiler,
        names_host: true,
        ..TextSpan::default()
    }
}

fn mark_span() -> TextSpan {
    TextSpan {
        text: MARK.to_owned(),
        ..TextSpan::default()
    }
}

/// The weight a renderer may still produce. It keeps [`MARK_WEIGHT`] back,
/// so that a text cut anywhere still has room for its mark.
struct Meter {
    left: Cell<usize>,
    cut: Cell<bool>,
    /// What spans cost beyond what they weigh (work that is not shown).
    unshown: Cell<usize>,
    /// Text bytes of the spans taken that no timestamp range has used as
    /// credit yet ([`Walker::range`]): the characters a range encodes to
    /// reach its slice are mostly ones the text has shown and paid for.
    credit: Cell<usize>,
    /// Taken for the hosts to name in the line being read.
    hosts: Cell<usize>,
}

impl Meter {
    fn new(limit: usize) -> Self {
        Self {
            left: Cell::new(limit.saturating_sub(MIN_WEIGHT)),
            cut: Cell::new(false),
            unshown: Cell::new(0),
            credit: Cell::new(0),
            hosts: Cell::new(0),
        }
    }

    fn is_cut(&self) -> bool {
        self.cut.get()
    }

    /// Takes `cost` for what was read and is not shown.
    fn unshown(&self, cost: usize) {
        self.left.set(self.left.get().saturating_sub(cost));
        self.unshown.set(self.unshown.get().saturating_add(cost));
    }

    /// Takes the weight of a block of `kind`; false (and the text cut) when
    /// it does not fit, or the text is cut already.
    fn open(&self, kind: &BlockKind) -> bool {
        if self.cut.get() {
            return false;
        }
        let w = block_weight(kind);
        match self.left.get().checked_sub(w) {
            Some(left) => {
                self.left.set(left);
                true
            }
            None => {
                self.cut.set(true);
                false
            }
        }
    }

    /// Adds `span` to `out` when it fits; otherwise its text cut to what is
    /// left, then the mark (out of the weight kept back), and nothing after.
    fn span(&self, out: &mut Vec<TextSpan>, span: TextSpan) {
        self.span_costing(out, span, 0);
    }

    /// [`Meter::span`] for a span that costs at least `cost` besides what
    /// it weighs without its text (work that is not shown).
    fn span_costing(&self, out: &mut Vec<TextSpan>, mut span: TextSpan, cost: usize) {
        if self.cut.get() {
            return;
        }
        let shown = span_weight(&span);
        let w = shown.max(shown - span.text.len() + cost);
        self.unshown
            .set(self.unshown.get().saturating_add(w - shown));
        let left = self.left.get();
        if w <= left {
            self.left.set(left - w);
            self.credit.set(self.credit.get() + span.text.len());
            out.push(span);
            return;
        }
        self.cut.set(true);
        self.left.set(0);
        let fixed = w - span.text.len();
        if let Some(room) = left.checked_sub(fixed) {
            let keep = cut_at(&span.text, room).len();
            if keep > 0 {
                self.credit.set(self.credit.get() + keep);
                span.text.truncate(keep);
                out.push(span);
            }
        }
        out.push(mark_span());
    }
}

/// One paragraph of plain text per line of `text`, cleaned
/// ([`shown_text`]), weighing at most `limit` (at least [`MIN_WEIGHT`]);
/// what it is charged (its weight and what the cleaning took out) and
/// whether it was cut (it ends with the mark).
fn plain_cut(text: &str, limit: usize) -> (RichText, usize, bool) {
    let meter = Meter::new(limit);
    let mut blocks = Vec::new();
    if text.is_empty() {
        return charged(blocks, &meter, limit);
    }
    // Every byte costs at least a byte, a line break and what is taken out
    // too: the meter is out before `limit` bytes, so nothing past them is
    // scanned.
    let read = cut_at(text, limit);
    let text = shown_text(read);
    if let Cow::Owned(_) = text {
        let controls = read.matches(|c: char| {
            is_direction_control(c)
                || (c.is_control() && !matches!(c, '\t'..='\r' | '\u{1C}'..='\u{1E}' | '\u{85}'))
        });
        meter.unshown(controls.map(str::len).sum());
    }
    for line in text.split('\n') {
        // Not cut yet (the loop ends at a cut): the mark goes in a
        // paragraph of its own.
        if !meter.open(&BlockKind::Paragraph) {
            blocks.push(TextBlock {
                kind: BlockKind::Paragraph,
                quote_depth: 0,
                spans: vec![mark_span()],
            });
            break;
        }
        let mut spans = Vec::new();
        if !line.is_empty() {
            meter.span(
                &mut spans,
                TextSpan {
                    text: line.to_owned(),
                    ..TextSpan::default()
                },
            );
        }
        blocks.push(TextBlock {
            kind: BlockKind::Paragraph,
            quote_depth: 0,
            spans,
        });
        if meter.is_cut() {
            break;
        }
    }
    charged(blocks, &meter, limit)
}

/// `[ ](permalink)` of a quote or forward: a blank label and the target
/// of one of the message's attachments (as the desktop decides; `links`
/// gives them, [`quote_links_of`]). The target is looked up first: the
/// label is read only for a quote link. A link longer than [`MAX_URL_LEN`]
/// is never one, and is not hashed.
pub(crate) fn is_quote_link<'l>(
    src: &str,
    label: &[Inline],
    links: impl FnOnce() -> &'l HashSet<&'l str>,
) -> bool {
    if src.len() > MAX_URL_LEN {
        return false;
    }
    let links = links();
    !links.is_empty() && links.contains(src) && label.iter().all(is_blank)
}

/// The quote links of a message's attachments `a`: their `message_link`,
/// those not longer than [`MAX_URL_LEN`].
pub(crate) fn quote_links_of(a: &[rocketchat::models::MessageAttachment]) -> HashSet<&str> {
    a.iter()
        .filter_map(|a| a.message_link.as_deref())
        .filter(|l| l.len() <= MAX_URL_LEN)
        .collect()
}

/// `text` without the `[ ](link)` lines a quote reply starts with.
pub(crate) fn without_quote_lines(text: &str) -> &str {
    let mut rest = text;
    while let Some(line_end) = rest.strip_prefix("[ ](").and_then(|r| r.find(")\n")) {
        let line = &rest[4..4 + line_end];
        if line.contains(char::is_whitespace) {
            break;
        }
        rest = &rest[4 + line_end + 2..];
    }
    rest
}

/// The address of `text` that is one `[ ](link)` and nothing else.
pub(crate) fn only_quote_link(text: &str) -> Option<&str> {
    let link = text.strip_prefix("[ ](")?.strip_suffix(')')?;
    (!link.contains(char::is_whitespace)).then_some(link)
}

/// The heaviest one text may be ([`weight`]): a message's body, or one
/// attachment's text. A plain message at the server's default limit (5000
/// characters) weighs about its length; dense markup weighs more
/// (single-unit emoji one after another: `⚡` × 4900 weighs 161 713 bytes),
/// and with real names on, mentions of users with long names can reach
/// this bound.
pub(crate) const MAX_TEXT_WEIGHT: usize = 256 * 1024;

/// An attachment's text to render.
pub(crate) struct TextSource<'a> {
    /// Its `md` tree, when it has one.
    pub md: Option<&'a md::Root>,
    pub text: Option<&'a str>,
    /// Parse `text` as Rocket.Chat markdown when there is no tree.
    pub parse: bool,
    /// The quote links its own `[ ](link)` lines name (the nested quotes'
    /// `message_link`), left out as in a message.
    pub links: Vec<String>,
}

/// The rich text of an attachment's text: its `md` tree when usable, else
/// `text` parsed as Rocket.Chat markdown (`rustket_core::markdown`, as the
/// desktop parses a quote's text) when `parse`, else `text` as plain lines.
/// It weighs at most [`MAX_TEXT_WEIGHT`] and what is left of `budget`, which
/// it takes what it is charged from (its weight, or more for what it read
/// and did not show, see [`render`]): a longer one is cut and ends with `…`.
/// `None` when there is nothing to show, or no room left even for the mark.
pub(crate) fn attachment_text(
    src: &TextSource<'_>,
    cx: &RichContext<'_>,
    budget: &Cell<usize>,
) -> Option<RichText> {
    let limit = MAX_TEXT_WEIGHT.min(budget.get());
    if limit < MIN_WEIGHT {
        return None;
    }
    let text = src.text.unwrap_or_default();
    let usable = |root: &&md::Root| !root.is_empty() && !md::contains_unknown(root);
    let source = Source {
        msg: text,
        mentions: &[],
        links: Links::Given(&src.links),
    };
    let plain = |text: &str| {
        let (r, c, _) = plain_cut(text, limit);
        (r, c)
    };
    let (rich, charged) = match src.md {
        Some(root) if usable(&root) => {
            let (r, c, _) = render(root, &source, cx, limit);
            (r, c)
        }
        // A text longer than the limit is cut in any case: it is not parsed.
        None if src.parse && !text.is_empty() && text.len() <= limit => {
            let tree = rustket_core::markdown::parse(text);
            if usable(&&tree) {
                let (r, c, _) = render(&tree, &source, cx, limit);
                (r, c)
            } else {
                plain(text)
            }
        }
        _ => plain(text),
    };
    // What was read and not shown is charged in any case.
    let shown = weight(&rich);
    budget.set(budget.get() - (charged - shown));
    if rich.blocks.iter().all(|b| b.spans.is_empty()) {
        return None;
    }
    budget.set(budget.get() - shown);
    Some(rich)
}

/// One paragraph of plain text per line of `text`.
#[cfg(test)]
pub(crate) fn plain(text: &str) -> RichText {
    plain_cut(text, usize::MAX).0
}

/// The URL to open for a link target: `http`, `https` and `mailto` (any
/// case). A scheme-relative `//host` (the parser's form of a bare domain such
/// as `example.com`) and `www.…` open as `https`. Anything else
/// (`javascript:`, `file:`, `ftp:`, …), a target the URL parser refuses, and
/// any target with a control or bidi control character, is refused. The
/// result is the parser's canonical form, so the host app opens the host the
/// span beside it names.
pub(crate) fn safe_url(src: &str) -> Option<String> {
    parse_link(src).map(String::from)
}

/// The longest link target or address taken, in bytes (the desktop's
/// `find_links` limit). A longer target gives no link: its label shows
/// without one. Checked before anything reads the target, so that a
/// megabyte target costs no more than a short one.
pub(crate) const MAX_URL_LEN: usize = 8 * 1024;

/// `src` made absolute by its prefix (see [`safe_url`]) and parsed; `None`
/// for a target longer than [`MAX_URL_LEN`].
fn parse_link(src: &str) -> Option<url::Url> {
    if src.len() > MAX_URL_LEN {
        return None;
    }
    let src = src.trim();
    if src.is_empty()
        || src
            .chars()
            .any(|c| c.is_control() || is_direction_control(c))
    {
        return None;
    }
    let lower = src.to_ascii_lowercase();
    let absolute = if ["http://", "https://", "mailto:"]
        .into_iter()
        .any(|p| lower.starts_with(p) && src.len() > p.len())
    {
        src.to_owned()
    } else if let Some(rest) = src.strip_prefix("//") {
        if rest.is_empty() || rest.starts_with('/') {
            return None;
        }
        format!("https:{src}")
    } else if lower.starts_with("www.") && src.len() > 4 {
        format!("https://{src}")
    } else {
        return None;
    };
    url::Url::parse(&absolute).ok()
}

/// The style nested inlines inherit. Cloning it costs the same whatever
/// the link: every node under a link shares its target.
#[derive(Debug, Clone, Default)]
struct Style {
    bold: bool,
    italic: bool,
    strike: bool,
    spoiler: bool,
    link: Option<Rc<str>>,
}

impl Style {
    /// The span of `text`, cleaned: a control in one span would turn the
    /// ones after it, and a link would read as another address than the one
    /// it opens. A text a member can fill with what is taken out is charged
    /// for what was read ([`Walker::read_span`], [`Meter::span_costing`]).
    fn span(&self, text: &str) -> TextSpan {
        TextSpan {
            // What opens an address is a label: no mark in it turns it around.
            text: match self.link {
                Some(_) => shown_label(text),
                None => shown_text(text),
            }
            .into_owned(),
            bold: self.bold,
            italic: self.italic,
            strike: self.strike,
            spoiler: self.spoiler,
            link: self.link.as_deref().map(str::to_owned),
            ..TextSpan::default()
        }
    }
}

/// Whether `i`'s plain text (`Inline::plain_text`) is blank, without
/// building it.
fn is_blank(i: &Inline) -> bool {
    match i {
        Inline::PlainText { value } | Inline::InlineKatex { value } => is_blank_text(value),
        Inline::InlineCode { value } => is_blank_text(&value.value),
        Inline::Bold { value }
        | Inline::Italic { value }
        | Inline::Strike { value }
        | Inline::Spoiler { value } => value.iter().all(is_blank),
        // A blank label shows the target.
        Inline::Link { value } => {
            value.label.as_slice().iter().all(is_blank) && is_blank_text(&value.src.value)
        }
        Inline::Image { value } => value.label.as_slice().iter().all(is_blank),
        Inline::MentionUser { .. } | Inline::MentionChannel { .. } | Inline::Color { .. } => false,
        Inline::Emoji(e) => match (&e.unicode, &e.short_code) {
            (Some(u), _) => is_blank_text(u),
            (None, Some(_)) => false,
            (None, None) => true,
        },
        Inline::Timestamp { value, .. } => is_blank_text(&value.timestamp),
        Inline::Unknown(_) => true,
    }
}

struct Walker<'a, 'c> {
    source: &'a Source<'a>,
    cx: &'a RichContext<'c>,
    out: Vec<TextBlock>,
    /// A quote link was left out: the next plain text loses its leading
    /// whitespace.
    trim_next: Cell<bool>,
    /// The start of `msg` in UTF-16 units, for timestamp fallback ranges:
    /// encoded once, and only as far as a range has needed.
    utf16: RefCell<Vec<u16>>,
    /// How many bytes of `msg` are in `utf16`.
    utf16_read: Cell<usize>,
    /// The quote links to leave out; collected once.
    quote_links: OnceCell<HashSet<&'a str>>,
    /// The hosts of the account's server.
    home: OnceCell<Home>,
    /// [`mention_names`], collected once.
    names: OnceCell<HashMap<&'a str, Option<String>>>,
    /// The spoilers of the line being read, and how many the text had so far.
    covers: RefCell<Covers>,
    spoilers: Cell<usize>,
    /// What is left of the weight the result may have.
    meter: Meter,
    /// The mark that the text was cut is out.
    marked: bool,
}

/// The shown name of each user name of `mentions` (the first entry of a name
/// counts), a [`label`]; `None` for one without a name.
pub(super) fn mention_names(
    mentions: &[rocketchat::models::Mention],
) -> HashMap<&str, Option<String>> {
    let mut names = HashMap::new();
    for x in mentions {
        if let Some(u) = x.username.as_deref() {
            names.entry(u).or_insert_with(|| {
                x.name
                    .as_deref()
                    .map(|n| label(n, MAX_LABEL))
                    .filter(|n| !n.is_empty())
            });
        }
    }
    names
}

impl<'a, 'c> Walker<'a, 'c> {
    fn new(source: &'a Source<'a>, cx: &'a RichContext<'c>, limit: usize) -> Self {
        Walker {
            source,
            cx,
            out: Vec::new(),
            trim_next: Cell::new(false),
            utf16: RefCell::new(Vec::new()),
            utf16_read: Cell::new(0),
            quote_links: OnceCell::new(),
            home: OnceCell::new(),
            names: OnceCell::new(),
            covers: RefCell::default(),
            spoilers: Cell::new(0),
            meter: Meter::new(limit),
            marked: false,
        }
    }
}

impl Walker<'_, '_> {
    fn home(&self) -> &Home {
        self.home
            .get_or_init(|| Home::new(self.cx.url, self.cx.site))
    }

    /// `s` cut to what can still be kept: the rest would be cut anyway, so
    /// it is never copied.
    fn room<'s>(&self, s: &'s str) -> &'s str {
        cut_at(s, self.meter.left.get())
    }

    /// The span of `read` (what a node's text can still keep) in `style`,
    /// charged for the bytes read rather than for what the cleaning leaves
    /// of them.
    fn read_span(&self, out: &mut Vec<TextSpan>, style: &Style, read: &str, code: bool) {
        let span = TextSpan {
            code,
            ..style.span(read)
        };
        self.meter.span_costing(out, span, read.len());
    }

    /// A node shown as plain text: `prefix`, what can still be kept of
    /// `value`, and `suffix` when nothing of `value` was cut.
    fn as_text(
        &self,
        out: &mut Vec<TextSpan>,
        prefix: &str,
        value: &str,
        suffix: &str,
        style: &Style,
    ) {
        let kept = self.room(value);
        let mut text = String::with_capacity(prefix.len() + kept.len() + suffix.len());
        text.push_str(prefix);
        text.push_str(kept);
        if kept.len() == value.len() {
            text.push_str(suffix);
        }
        self.read_span(out, style, &text, false);
    }

    /// The UTF-16 units of `msg` encoded so far, after encoding in bulk from
    /// where the last call stopped until they hold at least the first `upto`
    /// (all of `msg` when it is shorter): the whole buffer, which may be
    /// longer, by the second unit of a pair that `upto` splits or by what an
    /// earlier call encoded.
    fn units(&self, upto: usize) -> Ref<'_, Vec<u16>> {
        {
            let mut units = self.utf16.borrow_mut();
            let msg = self.source.msg;
            let mut at = self.utf16_read.get();
            while units.len() < upto && at < msg.len() {
                // A byte is at most a unit: `want` bytes never give more
                // units than wanted.
                let want = upto - units.len();
                let mut chunk = cut_at(&msg[at..], want);
                if chunk.is_empty() {
                    // The next character is longer than what is wanted.
                    let next = msg[at..].chars().next().map_or(0, char::len_utf8);
                    chunk = &msg[at..at + next];
                }
                units.extend(chunk.encode_utf16());
                at += chunk.len();
            }
            self.utf16_read.set(at);
        }
        self.utf16.borrow()
    }

    /// The text of a `[start, end]` fallback range of `msg` (JavaScript
    /// string offsets) and what reading it costs, for a node whose span
    /// weighs `fixed` without its text. The node is read only when it can be
    /// paid for whole: what reading may cost (`pay`) is what the meter has
    /// left after `fixed` and [`RANGE_KEEP`]. The end is cut to the start
    /// plus `pay`. `None` when the range is not read: empty, or needing more
    /// units encoded than `pay` and the credit (text bytes the walker has
    /// taken for spans and no range used yet, [`Meter::credit`]). Otherwise
    /// the prefix grows to the range's end, and the cost is the larger of
    /// the units of the slice and the units this call encoded beyond the
    /// credit it used, whether or not the slice decodes (a range that splits
    /// a character, or lies past the text, gives no text).
    fn range(&self, start: u64, end: u64, fixed: usize) -> Option<(Option<String>, usize)> {
        let pay = self
            .meter
            .left
            .get()
            .saturating_sub(fixed.saturating_add(RANGE_KEEP));
        let credit = self.meter.credit.get();
        let room = u64::try_from(pay).unwrap_or(u64::MAX);
        // Bounded in `u64` first: 32-bit and 64-bit targets agree.
        let end = end.min(start.saturating_add(room));
        if start >= end {
            return None;
        }
        let encoded = self.utf16.borrow().len();
        let need = end.saturating_sub(u64::try_from(encoded).unwrap_or(u64::MAX));
        if need > room.saturating_add(u64::try_from(credit).unwrap_or(u64::MAX)) {
            return None;
        }
        // Both fit: `end` is at most `encoded + pay + credit`.
        let end = usize::try_from(end).ok()?;
        let start = usize::try_from(start).ok()?;
        let units = self.units(end);
        let added = units.len() - encoded;
        let covered = added.min(credit);
        self.meter.credit.set(credit - covered);
        let cost = added - covered;
        let Some(slice) = units.get(start..end) else {
            return Some((None, cost));
        };
        Some((String::from_utf16(slice).ok(), slice.len().max(cost)))
    }

    /// Takes the weight of a block of `kind`; when it does not fit, the
    /// text ends here with the mark in a paragraph of its own.
    fn open(&mut self, kind: &BlockKind, depth: u8) -> bool {
        if self.meter.open(kind) {
            return true;
        }
        if !self.marked {
            self.marked = true;
            self.out.push(TextBlock {
                kind: BlockKind::Paragraph,
                quote_depth: depth,
                spans: vec![mark_span()],
            });
        }
        false
    }

    /// Adds an opened block.
    fn push(&mut self, kind: BlockKind, depth: u8, spans: Vec<TextSpan>) {
        if self.meter.is_cut() {
            // The mark is the last span of this block.
            self.marked = true;
        }
        self.out.push(TextBlock {
            kind,
            quote_depth: depth,
            spans,
        });
    }

    /// Opens a block of `kind`, renders `value` into it and adds it.
    fn line_block(&mut self, kind: BlockKind, depth: u8, value: &[Inline], spoiler: bool) {
        if self.open(&kind, depth) {
            let spans = self.line(value, spoiler);
            self.push(kind, depth, spans);
        }
    }

    fn line(&self, value: &[Inline], spoiler: bool) -> Vec<TextSpan> {
        self.trim_next.set(false);
        let style = Style {
            spoiler,
            ..Style::default()
        };
        let mut spans = Vec::new();
        self.nested(value, &style, &mut spans);
        self.name_hosts(&mut spans);
        spans
    }

    /// Runs `label`, which adds the label of a link to `link`, and takes the
    /// weight of the host to name beside it (one for each part that a spoiler
    /// parts from the rest). Without room for both the label
    /// ends earlier and the text with it: a long label does not push the host
    /// out.
    fn linked(
        &self,
        out: &mut Vec<TextSpan>,
        link: Option<&str>,
        label: impl FnOnce(&mut Vec<TextSpan>),
    ) {
        let before = out.len();
        label(out);
        let Some(link) = link else {
            return;
        };
        let covers = self.covers.borrow();
        let parts = out.iter().enumerate().skip(before);
        let parts = parts.filter(|(_, s)| s.link.as_deref() == Some(link));
        let parts = parts.map(|(i, s)| Piece {
            text: &s.text,
            address: Some(link),
            spoiler: if s.spoiler { covers.at(i) } else { 0 },
        });
        let hosts = hosts_to_name(&parts.collect::<Vec<_>>(), self.home());
        let weight: usize = hosts
            .iter()
            .map(|h| span_weight(&host_span(&TextSpan::default(), h.text())))
            .sum();
        if weight == 0 {
            return;
        }
        let mut room = self.meter.left.get();
        if room < weight {
            if self.meter.cut.replace(true) {
                // The mark: it ends the shorter label.
                out.pop();
            }
            while room < weight && out.len() > before {
                let Some(last) = out.last_mut() else {
                    break;
                };
                let text = last.text.len();
                match text.checked_sub(weight - room).filter(|keep| *keep > 0) {
                    Some(keep) => {
                        let keep = cut_at(&last.text, keep).len();
                        last.text.truncate(keep);
                        room += text - keep;
                    }
                    None => {
                        room += span_weight(last);
                        out.pop();
                    }
                }
            }
            out.push(mark_span());
        }
        let taken = room.min(weight);
        self.meter.left.set(room - taken);
        self.meter.hosts.set(self.meter.hosts.get() + taken);
    }

    /// Names the host beside each link of a line whose words read as another
    /// place ([`hosts_to_name`]). One that finds no room (its label reads so
    /// only with what stands beside it) opens nothing.
    fn name_hosts(&self, spans: &mut Vec<TextSpan>) {
        let covers = self.covers.take();
        let pieces: Vec<Piece<'_>> = spans
            .iter()
            .enumerate()
            .map(|(i, s)| Piece {
                text: &s.text,
                address: s.link.as_deref(),
                // The mark of a cut text lies under none.
                spoiler: if s.spoiler { covers.at(i) } else { 0 },
            })
            .collect();
        let named = hosts_to_name(&pieces, self.home());
        let mut left = self.meter.left.get() + self.meter.hosts.take();
        let mut hints = Vec::new();
        for h in named.into_iter().rev() {
            let hint = host_span(&spans[h.last], h.text());
            match left.checked_sub(span_weight(&hint)) {
                Some(rest) => {
                    left = rest;
                    hints.push((h.at(), hint));
                }
                None => spans[h.first..=h.last]
                    .iter_mut()
                    .for_each(|s| s.link = None),
            }
        }
        stand_beside(spans, hints);
        self.meter.left.set(left);
    }

    /// A block of preformatted `text`.
    fn code_block(&mut self, kind: BlockKind, depth: u8, text: &str, spoiler: bool) {
        if !self.open(&kind, depth) {
            return;
        }
        let style = Style {
            spoiler,
            ..Style::default()
        };
        let mut spans = Vec::new();
        // Never more than can be kept: the rest is cut anyway.
        self.read_span(&mut spans, &style, self.room(text), true);
        self.push(kind, depth, spans);
    }

    fn blocks(&mut self, blocks: &[Block], depth: u8, spoiler: bool) {
        for b in blocks {
            if self.meter.is_cut() {
                return;
            }
            self.block(b, depth, spoiler);
        }
    }

    fn list(&mut self, items: &[ListItem], depth: u8, spoiler: bool, ordered: bool) {
        for (i, item) in items.iter().enumerate() {
            let number = ordered.then(|| item.number.unwrap_or(i as u64 + 1));
            let kind = BlockKind::ListItem {
                ordered,
                number,
                level: 0,
            };
            self.line_block(kind, depth, &item.value, spoiler);
        }
    }

    fn block(&mut self, b: &Block, depth: u8, spoiler: bool) {
        match b {
            Block::Paragraph { value } => {
                if !self.open(&BlockKind::Paragraph, depth) {
                    return;
                }
                let spans = self.line(value, spoiler);
                // Only a left-out quote link: no blank line.
                if spans.is_empty() && !value.is_empty() {
                    return;
                }
                self.push(BlockKind::Paragraph, depth, spans);
            }
            Block::BigEmoji { value } => {
                self.line_block(BlockKind::BigEmoji, depth, value, spoiler);
            }
            Block::Heading { level, value } => {
                let level = (*level).clamp(1, 4);
                self.line_block(BlockKind::Heading { level }, depth, value, spoiler);
            }
            Block::Code { language, value } => {
                // The parser writes `none` for a block without a language.
                let language = language
                    .as_deref()
                    .map(|l| label(l, MAX_LABEL))
                    .filter(|l| !l.is_empty() && !l.eq_ignore_ascii_case("none"));
                // No more lines than can be kept.
                let room = self.meter.left.get();
                let mut text = String::new();
                for (i, l) in value.iter().enumerate() {
                    if text.len() > room {
                        break;
                    }
                    if i > 0 {
                        text.push('\n');
                    }
                    // A line past the room is cut before it is copied (a
                    // character more than the room, so that the cut shows).
                    text.push_str(cut_at(&l.value.value, room.saturating_add(4) - text.len()));
                }
                self.code_block(BlockKind::Code { language }, depth, &text, spoiler);
            }
            Block::Quote { value } | Block::Blockquote { value } => {
                self.blocks(value, depth.saturating_add(1), spoiler);
            }
            Block::SpoilerBlock { value } => self.blocks(value, depth, true),
            Block::UnorderedList { value } => self.list(value, depth, spoiler, false),
            Block::OrderedList { value } => self.list(value, depth, spoiler, true),
            Block::ListItem { value, number } => {
                let kind = BlockKind::ListItem {
                    ordered: number.is_some(),
                    number: *number,
                    level: 0,
                };
                self.line_block(kind, depth, value, spoiler);
            }
            Block::Tasks { value } => {
                for task in value {
                    let kind = BlockKind::Task { done: task.status };
                    self.line_block(kind, depth, &task.value, spoiler);
                }
            }
            Block::LineBreak => {
                if self.open(&BlockKind::Paragraph, depth) {
                    self.push(BlockKind::Paragraph, depth, Vec::new());
                }
            }
            Block::HorizontalRule { .. } => {
                if self.open(&BlockKind::Rule, depth) {
                    self.push(BlockKind::Rule, depth, Vec::new());
                }
            }
            Block::Katex { value } => {
                self.code_block(BlockKind::Code { language: None }, depth, value, spoiler);
            }
            Block::Table { value, .. } => {
                let rows =
                    std::iter::once(&value.header).chain(value.rows.iter().map(|r| &r.value));
                for row in rows.filter(|r| !r.is_empty()) {
                    if self.meter.is_cut() {
                        return;
                    }
                    // Cells are appended only while the row is within what
                    // can be kept: the rest is cut anyway.
                    let room = self.meter.left.get();
                    let mut text = String::new();
                    'cells: for (i, cell) in row.iter().enumerate() {
                        if i > 0 {
                            text.push_str(" | ");
                        }
                        for node in &cell.value {
                            if text.len() > room {
                                break 'cells;
                            }
                            node.plain_text(&mut text);
                        }
                    }
                    self.code_block(BlockKind::Code { language: None }, depth, &text, spoiler);
                }
            }
            // Not reached: a tree with unknown nodes falls back to `msg`.
            Block::Unknown(_) => {}
        }
    }

    fn nested(&self, value: &[Inline], style: &Style, out: &mut Vec<TextSpan>) {
        for i in value {
            self.inline(i, style, out);
        }
    }

    fn inline(&self, i: &Inline, style: &Style, out: &mut Vec<TextSpan>) {
        if self.meter.is_cut() {
            return;
        }
        match i {
            Inline::PlainText { value } => {
                let value = if self.trim_next.replace(false) {
                    trim_start_bounded(value)
                } else {
                    value.as_str()
                };
                if !value.is_empty() {
                    self.read_span(out, style, self.room(value), false);
                }
            }
            Inline::Bold { value } => {
                let s = Style {
                    bold: true,
                    ..style.clone()
                };
                self.nested(value, &s, out);
            }
            Inline::Italic { value } => {
                let s = Style {
                    italic: true,
                    ..style.clone()
                };
                self.nested(value, &s, out);
            }
            Inline::Strike { value } => {
                let s = Style {
                    strike: true,
                    ..style.clone()
                };
                self.nested(value, &s, out);
            }
            Inline::Spoiler { value } => {
                let s = Style {
                    spoiler: true,
                    ..style.clone()
                };
                self.spoilers.set(self.spoilers.get() + 1);
                let outer = self.covers.borrow_mut().set(out.len(), self.spoilers.get());
                self.nested(value, &s, out);
                self.covers.borrow_mut().set(out.len(), outer);
            }
            Inline::InlineCode { value } => {
                self.read_span(out, style, self.room(&value.value), true);
            }
            Inline::InlineKatex { value } => self.read_span(out, style, self.room(value), true),
            Inline::Link { value } => {
                let src = value.src.value.as_str();
                let label = value.label.as_slice();
                if self.is_quote_link(src, label) {
                    self.trim_next.set(true);
                    return;
                }
                let inner = Style {
                    link: safe_url(src).map(Rc::from),
                    ..style.clone()
                };
                self.linked(out, inner.link.as_deref(), |out| {
                    self.label(label, src, &inner, out);
                });
            }
            Inline::Image { value } => {
                let src = value.src.value.as_str();
                let mut alt = String::new();
                value
                    .label
                    .as_slice()
                    .iter()
                    .for_each(|i| i.plain_text(&mut alt));
                let alt = shown_text(&alt).into_owned();
                let text = if is_blank_text(&alt) {
                    src
                } else {
                    alt.as_str()
                };
                let inner = Style {
                    link: safe_url(src).map(Rc::from),
                    ..style.clone()
                };
                self.linked(out, inner.link.as_deref(), |out| {
                    self.read_span(out, &inner, self.room(text), false);
                });
            }
            // A name longer than an id can be names nobody: plain text.
            Inline::MentionUser { value } if value.value.len() > MAX_ID_LEN => {
                self.as_text(out, "@", &value.value, "", style);
            }
            Inline::MentionUser { value } => self.mention_user(out, &value.value, style),
            Inline::MentionChannel { value } if value.value.len() > MAX_ID_LEN => {
                self.as_text(out, "#", &value.value, "", style);
            }
            Inline::MentionChannel { value } => {
                self.mention(out, MentionKind::Room, &value.value, &value.value, style);
            }
            Inline::Emoji(e) => self.emoji(out, e, style),
            Inline::Color { value } => self.meter.span(
                out,
                style.span(&format!("#{:02x}{:02x}{:02x}", value.r, value.g, value.b)),
            ),
            Inline::Timestamp { value, fallback } => {
                let date = value.date();
                let mut units_read = 0;
                // What its span weighs without its text: a range is read only
                // when the node can be paid for whole.
                let fixed = span_weight(&TextSpan {
                    timestamp_ms: date.map(|d| d.timestamp_millis()),
                    ..TextSpan::default()
                }) + style.link.as_deref().map_or(0, str_weight);
                // A `PLAIN_TEXT` node, or a `[start, end]` range of `msg`.
                let given = fallback.as_ref().and_then(|f| {
                    if let Some(v) = f.get("value").and_then(|v| v.as_str()) {
                        return Some(self.room(v).to_owned());
                    }
                    let range = f.as_array()?;
                    let start = range.first()?.as_u64()?;
                    let end = range.get(1)?.as_u64()?;
                    // A range that is not read, or splits a character, shows
                    // the date.
                    let (text, read) = self.range(start, end, fixed)?;
                    units_read = read;
                    text
                });
                // What was read is charged, shown or not (a blank or
                // undecodable fallback, the prefix encoded to reach a range
                // beyond what the text already paid for): many of them cannot
                // take unbounded work, and a tree never encodes more units
                // than its meter had and its text showed.
                let read = given.as_ref().map_or(0, String::len).max(units_read);
                let text = given
                    .filter(|t| !is_blank_text(t))
                    .or_else(|| date.map(|d| d.to_iso()))
                    .unwrap_or_else(|| self.room(&value.timestamp).to_owned());
                let read = read.max(text.len());
                let span = TextSpan {
                    timestamp_ms: date.map(|d| d.timestamp_millis()),
                    ..style.span(&text)
                };
                self.meter.span_costing(out, span, read);
            }
            // Not reached: a tree with unknown nodes falls back to `msg`.
            Inline::Unknown(_) => {}
        }
    }

    /// The label of the link to `src`; the address itself when the label is
    /// blank.
    fn label(&self, label: &[Inline], src: &str, inner: &Style, out: &mut Vec<TextSpan>) {
        let before = out.len();
        self.nested(label, inner, out);
        if out[before..].iter().all(|s| is_blank_text(&s.text)) {
            // Taken from the meter, then dropped: charged as unshown,
            // and their text is no credit for a range (never shown).
            let dropped: usize = out[before..].iter().map(span_weight).sum();
            self.meter
                .unshown
                .set(self.meter.unshown.get().saturating_add(dropped));
            let bytes: usize = out[before..].iter().map(|s| s.text.len()).sum();
            self.meter
                .credit
                .set(self.meter.credit.get().saturating_sub(bytes));
            out.truncate(before);
            self.covers.borrow_mut().cut(before);
            self.read_span(out, inner, self.room(src), false);
        }
    }

    /// [`is_quote_link`] against the message's attachments (or the given
    /// links), collected once.
    fn is_quote_link(&self, src: &str, label: &[Inline]) -> bool {
        is_quote_link(src, label, || {
            self.quote_links.get_or_init(|| match self.source.links {
                Links::Attachments(a) => quote_links_of(a),
                Links::Given(l) => l.iter().map(String::as_str).collect(),
            })
        })
    }

    /// A mention of `target`, shown as `shown` after its sign. In the label of
    /// a link it opens what it names, not the link.
    fn mention(
        &self,
        out: &mut Vec<TextSpan>,
        kind: MentionKind,
        target: &str,
        shown: &str,
        style: &Style,
    ) {
        let sign = if kind == MentionKind::Room { '#' } else { '@' };
        let text = format!("{sign}{shown}");
        let span = TextSpan {
            mention: Some(MentionRef {
                kind,
                target: target.to_owned(),
            }),
            link: None,
            ..style.span(&text)
        };
        self.meter.span_costing(out, span, text.len());
    }

    fn mention_user(&self, out: &mut Vec<TextSpan>, name: &str, style: &Style) {
        let kind = match name {
            "all" => MentionKind::All,
            "here" => MentionKind::Here,
            _ => MentionKind::User,
        };
        let resolved = (kind == MentionKind::User && self.cx.real_names)
            .then(|| {
                let names = self
                    .names
                    .get_or_init(|| mention_names(self.source.mentions));
                names.get(name).and_then(Option::as_deref)
            })
            .flatten();
        self.mention(out, kind, name, resolved.unwrap_or(name), style);
    }

    fn emoji(&self, out: &mut Vec<TextSpan>, e: &md::Emoji, style: &Style) {
        let value = e.value.as_ref().map(|v| v.value.as_str());
        let fields = [e.unicode.as_deref(), e.short_code.as_deref(), value];
        if fields.iter().flatten().any(|f| f.len() > MAX_ID_LEN) {
            // Longer than an id can be: what the node holds, as plain text;
            // a shortcode keeps its colons (the closing one unless it is cut).
            let unicode = e.unicode.as_deref().filter(|u| !u.is_empty());
            if let Some(u) = unicode {
                return self.as_text(out, "", u, "", style);
            }
            let code = [e.short_code.as_deref(), value]
                .into_iter()
                .flatten()
                .find(|f| !f.is_empty());
            if let Some(code) = code {
                self.as_text(out, ":", code, ":", style);
            }
            return;
        }
        let code = e
            .short_code
            .as_deref()
            .or(e.value.as_ref().map(|v| v.value.as_str()))
            .map(|c| c.trim().trim_matches(':'))
            .filter(|c| !c.is_empty());
        let given = e.unicode.as_deref().filter(|u| !is_blank_text(u));
        let (shortcode, unicode, image_url) = match (given, code) {
            (Some(u), code) => {
                let shortcode = match code {
                    Some(c) => c.to_owned(),
                    None => rustket_core::emoji::to_shortcode(u)
                        .map(|s| s.trim_matches(':').to_owned())
                        .unwrap_or_default(),
                };
                (shortcode, Some(u.to_owned()), None)
            }
            // A custom emoji of the server wins over a Unicode code of the
            // same name, as on the desktop.
            (None, Some(code)) => match self.cx.emoji.resolve(code) {
                Some(ResolvedEmoji::Unicode(u)) => (code.to_owned(), Some(u.to_owned()), None),
                Some(custom @ ResolvedEmoji::Custom { .. }) => {
                    (code.to_owned(), None, custom.custom_url(self.cx.url))
                }
                None => (code.to_owned(), None, None),
            },
            (None, None) => return,
        };
        let text = unicode.clone().unwrap_or_else(|| format!(":{shortcode}:"));
        // At most `MAX_ID_LEN` each: cleaned like the text they stand for.
        let span = TextSpan {
            emoji: Some(EmojiRef {
                shortcode: shown_text(&shortcode).into_owned(),
                unicode: unicode.map(|u| shown_text(&u).into_owned()),
                image_url,
            }),
            ..style.span(&text)
        };
        self.meter.span_costing(out, span, text.len());
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod tests {
    use super::*;
    use crate::dto::lowered;
    use rocketchat::models::CustomEmoji;
    use serde_json::{Value, json};

    fn server() -> ServerUrl {
        ServerUrl::parse("https://chat.example.com").unwrap()
    }

    fn message(md: Value) -> Message {
        serde_json::from_value(json!({
            "_id": "m", "rid": "r", "msg": "the msg text",
            "md": md,
            "mentions": [
                {"_id": "u2", "username": "bob", "name": "Bob \u{202E}Builder"},
                {"_id": "all", "username": "all"}
            ]
        }))
        .unwrap()
    }

    fn registry() -> EmojiRegistry {
        let mut r = EmojiRegistry::new();
        r.upsert(CustomEmoji {
            id: "e1".into(),
            name: "parrot".into(),
            aliases: vec!["party_parrot".into()],
            extension: "gif".into(),
            etag: Some("v2".into()),
            updated_at: None,
        });
        r
    }

    fn render_with(md: Value, real_names: bool) -> Vec<TextBlock> {
        let url = server();
        let emoji = registry();
        let cx = RichContext {
            emoji: &emoji,
            url: &url,
            site: None,
            real_names,
        };
        rich_text(&message(md), &cx, MAX_TEXT_WEIGHT).blocks
    }

    fn render(md: Value) -> Vec<TextBlock> {
        render_with(md, false)
    }

    /// [`message`] with `md` as given, without the protocol's
    /// `md::normalize` (which turns node values over its bounds into text
    /// first): for the facade's own bounds on a tree.
    fn raw_message(md: Value) -> Message {
        let mut m = message(Value::Null);
        m.md = Some(serde_json::from_value(md).unwrap());
        m
    }

    /// [`render`] of [`raw_message`].
    fn raw_render(md: Value) -> Vec<TextBlock> {
        let url = server();
        let emoji = registry();
        let cx = RichContext {
            emoji: &emoji,
            url: &url,
            site: None,
            real_names: false,
        };
        rich_text(&raw_message(md), &cx, MAX_TEXT_WEIGHT).blocks
    }

    fn plain(t: &str) -> Value {
        json!({"type": "PLAIN_TEXT", "value": t})
    }

    fn para(inlines: Value) -> Value {
        json!([{"type": "PARAGRAPH", "value": inlines}])
    }

    fn s(text: &str) -> TextSpan {
        TextSpan {
            text: text.into(),
            ..TextSpan::default()
        }
    }

    fn block(kind: BlockKind, depth: u8, spans: Vec<TextSpan>) -> TextBlock {
        TextBlock {
            kind,
            quote_depth: depth,
            spans,
        }
    }

    fn p(spans: Vec<TextSpan>) -> TextBlock {
        block(BlockKind::Paragraph, 0, spans)
    }

    fn code_block(language: Option<&str>, text: &str) -> TextBlock {
        block(
            BlockKind::Code {
                language: language.map(Into::into),
            },
            0,
            vec![TextSpan {
                code: true,
                ..s(text)
            }],
        )
    }

    fn item(ordered: bool, number: Option<u64>, text: &str) -> TextBlock {
        block(
            BlockKind::ListItem {
                ordered,
                number,
                level: 0,
            },
            0,
            vec![s(text)],
        )
    }

    #[test]
    fn markdown_flattening_table() {
        let bold = |t: &str| TextSpan { bold: true, ..s(t) };
        let cases: Vec<(&str, Value, Vec<TextBlock>)> = vec![
            (
                "paragraph",
                para(json!([plain("a")])),
                vec![p(vec![s("a")])],
            ),
            (
                "heading",
                json!([{"type": "HEADING", "level": 2, "value": [plain("h")]}]),
                vec![block(BlockKind::Heading { level: 2 }, 0, vec![s("h")])],
            ),
            (
                "heading levels are clamped to 1..=4",
                json!([
                    {"type": "HEADING", "level": 0, "value": [plain("low")]},
                    {"type": "HEADING", "level": 9, "value": [plain("high")]}
                ]),
                vec![
                    block(BlockKind::Heading { level: 1 }, 0, vec![s("low")]),
                    block(BlockKind::Heading { level: 4 }, 0, vec![s("high")]),
                ],
            ),
            (
                "flags nest and accumulate",
                para(json!([{"type": "BOLD", "value": [
                    plain("a"),
                    {"type": "ITALIC", "value": [
                        plain("b"),
                        {"type": "STRIKE", "value": [{"type": "SPOILER", "value": [plain("c")]}]}
                    ]}
                ]}, plain("d")])),
                vec![p(vec![
                    bold("a"),
                    TextSpan {
                        italic: true,
                        ..bold("b")
                    },
                    TextSpan {
                        italic: true,
                        strike: true,
                        spoiler: true,
                        ..bold("c")
                    },
                    s("d"),
                ])],
            ),
            (
                "inline code and maths",
                para(json!([
                    {"type": "BOLD", "value": [{"type": "INLINE_CODE", "value": plain("x()")}]},
                    {"type": "INLINE_KATEX", "value": "x^2"}
                ])),
                vec![p(vec![
                    TextSpan {
                        code: true,
                        ..bold("x()")
                    },
                    TextSpan {
                        code: true,
                        ..s("x^2")
                    },
                ])],
            ),
            (
                "code block",
                json!([{"type": "CODE", "language": "rust", "value": [
                    {"type": "CODE_LINE", "value": plain("fn a() {")},
                    {"type": "CODE_LINE", "value": plain("}")}
                ]}]),
                vec![code_block(Some("rust"), "fn a() {\n}")],
            ),
            (
                // What a server sends for a fence without a language.
                "code block without language",
                json!([{"type": "CODE", "language": "none", "value": [
                    {"type": "CODE_LINE", "value": plain("x")}
                ]}]),
                vec![code_block(None, "x")],
            ),
            (
                "code block language is a label",
                json!([{"type": "CODE", "language": "ru\u{202E}st", "value": [
                    {"type": "CODE_LINE", "value": plain("x")}
                ]}]),
                vec![code_block(Some("rust"), "x")],
            ),
            (
                "code block language is one line",
                json!([{"type": "CODE", "language": " rust\n\n Official\tnotice ", "value": [
                    {"type": "CODE_LINE", "value": plain("x")}
                ]}]),
                vec![code_block(Some("rust Official notice"), "x")],
            ),
            (
                "quotes nest",
                json!([{"type": "QUOTE", "value": [
                    {"type": "PARAGRAPH", "value": [plain("q1")]},
                    {"type": "BLOCKQUOTE", "value": [{"type": "PARAGRAPH", "value": [plain("q2")]}]}
                ]}, {"type": "PARAGRAPH", "value": [plain("after")]}]),
                vec![
                    block(BlockKind::Paragraph, 1, vec![s("q1")]),
                    block(BlockKind::Paragraph, 2, vec![s("q2")]),
                    p(vec![s("after")]),
                ],
            ),
            (
                "spoiler block",
                json!([{"type": "QUOTE", "value": [{"type": "SPOILER_BLOCK", "value": [
                    {"type": "PARAGRAPH", "value": [plain("a"), {"type": "BOLD", "value": [plain("b")]}]},
                    {"type": "CODE", "value": [{"type": "CODE_LINE", "value": plain("c")}]}
                ]}]}]),
                vec![
                    block(
                        BlockKind::Paragraph,
                        1,
                        vec![
                            TextSpan {
                                spoiler: true,
                                ..s("a")
                            },
                            TextSpan {
                                spoiler: true,
                                ..bold("b")
                            },
                        ],
                    ),
                    block(
                        BlockKind::Code { language: None },
                        1,
                        vec![TextSpan {
                            code: true,
                            spoiler: true,
                            ..s("c")
                        }],
                    ),
                ],
            ),
            (
                "lists",
                json!([
                    {"type": "UNORDERED_LIST", "value": [
                        {"type": "LIST_ITEM", "value": [plain("u1")]},
                        {"type": "LIST_ITEM", "value": [plain("u2")]}
                    ]},
                    {"type": "ORDERED_LIST", "value": [
                        {"type": "LIST_ITEM", "number": 3, "value": [plain("o3")]},
                        {"type": "LIST_ITEM", "value": [plain("o?")]}
                    ]},
                    {"type": "LIST_ITEM", "number": 7, "value": [plain("alone")]}
                ]),
                vec![
                    item(false, None, "u1"),
                    item(false, None, "u2"),
                    item(true, Some(3), "o3"),
                    item(true, Some(2), "o?"),
                    item(true, Some(7), "alone"),
                ],
            ),
            (
                "tasks",
                json!([{"type": "TASKS", "value": [
                    {"type": "TASK", "status": true, "value": [plain("done")]},
                    {"type": "TASK", "status": false, "value": [plain("todo")]}
                ]}]),
                vec![
                    block(BlockKind::Task { done: true }, 0, vec![s("done")]),
                    block(BlockKind::Task { done: false }, 0, vec![s("todo")]),
                ],
            ),
            (
                "line break and rule",
                json!([
                    {"type": "PARAGRAPH", "value": [plain("a")]},
                    {"type": "LINE_BREAK"},
                    {"type": "HORIZONTAL_RULE", "fallback": [0, 3]},
                    {"type": "PARAGRAPH", "value": [plain("b")]}
                ]),
                vec![
                    p(vec![s("a")]),
                    p(vec![]),
                    block(BlockKind::Rule, 0, vec![]),
                    p(vec![s("b")]),
                ],
            ),
            (
                "block maths",
                json!([{"type": "KATEX", "value": "\\frac{1}{2}"}]),
                vec![code_block(None, "\\frac{1}{2}")],
            ),
            (
                "table",
                json!([{"type": "TABLE", "value": {
                    "header": [
                        {"type": "TABLE_CELL", "value": [plain("h1")]},
                        {"type": "TABLE_CELL", "value": [{"type": "BOLD", "value": [plain("h2")]}]}
                    ],
                    "rows": [{"type": "TABLE_ROW", "value": [
                        {"type": "TABLE_CELL", "value": [plain("a")]},
                        {"type": "TABLE_CELL", "value": [plain("b")]}
                    ]}]
                }}]),
                vec![code_block(None, "h1 | h2"), code_block(None, "a | b")],
            ),
            (
                "big emoji",
                json!([{"type": "BIG_EMOJI", "value": [{"type": "EMOJI", "value": null, "unicode": "🎉"}]}]),
                vec![block(
                    BlockKind::BigEmoji,
                    0,
                    vec![TextSpan {
                        emoji: Some(EmojiRef {
                            shortcode: rustket_core::emoji::to_shortcode("🎉")
                                .unwrap()
                                .trim_matches(':')
                                .to_owned(),
                            unicode: Some("🎉".into()),
                            image_url: None,
                        }),
                        ..s("🎉")
                    }],
                )],
            ),
            (
                "colour",
                para(json!([{"type": "COLOR", "value": {"r": 255, "g": 0, "b": 16, "a": 1}}])),
                vec![p(vec![s("#ff0010")])],
            ),
            (
                "timestamps",
                para(json!([
                    {"type": "TIMESTAMP", "value": {"timestamp": "1794067677", "format": "f"},
                     "fallback": plain("<t:1794067677:f>")},
                    {"type": "TIMESTAMP", "value": {"timestamp": "1794067677"}, "fallback": [4, 7]},
                    {"type": "TIMESTAMP", "value": {"timestamp": "1794067677"}},
                    {"type": "TIMESTAMP", "value": {"timestamp": "soon"}}
                ])),
                vec![p(vec![
                    TextSpan {
                        timestamp_ms: Some(1_794_067_677_000),
                        ..s("<t:1794067677:f>")
                    },
                    // `msg[4..7]` of "the msg text".
                    TextSpan {
                        timestamp_ms: Some(1_794_067_677_000),
                        ..s("msg")
                    },
                    TextSpan {
                        timestamp_ms: Some(1_794_067_677_000),
                        ..s("2026-11-07T16:07:57.000Z")
                    },
                    s("soon"),
                ])],
            ),
        ];
        for (name, md, want) in cases {
            let got = render(md);
            assert_eq!(got, want, "{name}");
            let r = RichText { blocks: got };
            assert_eq!(weight(&r), lowered(r.clone()), "{name}: weight");
        }
    }

    /// The text of rich text, a line per block.
    fn flat(r: &RichText) -> String {
        r.blocks
            .iter()
            .map(|b| b.spans.iter().map(|s| s.text.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn cx_parts() -> (ServerUrl, EmojiRegistry) {
        (server(), registry())
    }

    fn body(m: &Message, limit: usize) -> RichText {
        let (url, emoji) = cx_parts();
        let cx = RichContext {
            emoji: &emoji,
            url: &url,
            site: None,
            real_names: true,
        };
        rich_text(m, &cx, limit)
    }

    /// `text` with `tree` rendered as a message body, without any limit.
    pub(crate) fn unlimited(text: &str, tree: Option<md::Root>) -> RichText {
        let m = Message {
            msg: text.to_owned(),
            md: tree,
            ..Message::default()
        };
        body(&m, usize::MAX)
    }

    /// An ordinary long message: as long as the server's default limit
    /// (5000 characters) allows, with the markup people use.
    pub(crate) fn ordinary_long_text() -> String {
        let chunk = "Release notes for **version 2.4**: see [the changelog](https://example.com/changelog), \
            ask @alice or #general, `cargo test` passes :tada: and the rest is plain prose about it.\n\
            > As the docs say, _keep it simple_ and ~~never~~ always test.\n\
            - an item with a link https://rust-lang.org/learn and more words\n\
            1. a numbered step, then <t:1794067677:f> as the deadline\n\n";
        let mut s = String::new();
        while s.chars().count() + chunk.chars().count() <= 5000 {
            s.push_str(chunk);
        }
        s
    }

    /// The densest message of 5000 UTF-16 units in spans: one emoji and
    /// one space after another, as the server's parser gives it.
    pub(crate) fn dense() -> (String, md::Root) {
        let n = 5000 / 3;
        let nodes: Vec<Value> = (0..n)
            .flat_map(|_| {
                [
                    json!({"type": "EMOJI", "value": null, "unicode": "🎉"}),
                    plain(" "),
                ]
            })
            .collect();
        let tree = serde_json::from_value(para(json!(nodes))).unwrap();
        ("🎉 ".repeat(n), tree)
    }

    /// The densest message of the server's default limit (checked live):
    /// 4900 single-unit emoji, one after another, as the server parses it
    /// (one `BIG_EMOJI`-free paragraph of emoji nodes).
    fn densest() -> (String, md::Root) {
        let nodes: Vec<Value> = (0..4900)
            .map(|_| json!({"type": "EMOJI", "value": null, "unicode": "⚡"}))
            .collect();
        let tree = serde_json::from_value(para(json!(nodes))).unwrap();
        ("⚡".repeat(4900), tree)
    }

    /// An ordinary long message, a dense one and a long plain one render
    /// as they did without a limit; the ordinary one fits a row's
    /// allowance.
    #[test]
    fn ordinary_long_messages_are_unchanged() {
        let parsed = |t: String| {
            let tree = rustket_core::markdown::parse(&t);
            (t, tree)
        };
        for (name, (text, tree)) in [
            ("ordinary", parsed(ordinary_long_text())),
            ("dense", dense()),
            ("densest", densest()),
            ("plain", parsed("Lorem ipsum dolor sit amet. ".repeat(178))),
        ] {
            let m = Message {
                msg: text.clone(),
                md: Some(tree.clone()),
                ..Message::default()
            };
            let got = body(&m, MAX_TEXT_WEIGHT);
            assert_eq!(got, unlimited(&text, Some(tree)), "{name}");
            assert!(!flat(&got).ends_with('…'), "{name}");
            let w = weight(&got);
            assert_eq!(w, lowered(got.clone()), "{name}");
            eprintln!("{name}: {} characters, {w} bytes", text.chars().count());
            if name == "densest" {
                assert_eq!(w, 161_713, "the figure of the docs");
            } else if name != "dense" {
                assert!(w < crate::dto::timeline::ROW_ALLOWANCE, "{name}: {w}");
            }
        }
    }

    /// Cut anywhere, a text weighs at most its limit, ends with the mark
    /// and is cut at a character; with the room of the mark besides it is whole.
    #[test]
    fn cuts_are_clean_at_every_limit() {
        let text = ordinary_long_text().replace("prose", "прозa 🎉");
        let tree = rustket_core::markdown::parse(&text);
        let whole = unlimited(&text, Some(tree.clone()));
        let full = weight(&whole);
        let m = Message {
            msg: text.clone(),
            md: Some(tree),
            ..Message::default()
        };
        let mut limit = 0;
        while limit <= full + 200 {
            let got = body(&m, limit);
            let w = weight(&got);
            assert!(w <= limit.max(MIN_WEIGHT), "limit {limit}: {w}");
            assert_eq!(w, lowered(got.clone()), "limit {limit}");
            // The room of the mark is kept back.
            if limit >= full + MIN_WEIGHT {
                assert_eq!(got, whole, "limit {limit}");
            } else if limit < full {
                let last = got.blocks.last().and_then(|b| b.spans.last());
                assert_eq!(last.map(|s| s.text.as_str()), Some(MARK), "limit {limit}");
            }
            limit += if limit < 2000 { 1 } else { 97 };
        }
        // Plain text: after its block (9) and a span's fixed part (14), 11
        // bytes are left, which end in the middle of the sixth `я`.
        let limit = MIN_WEIGHT + 9 + 14 + 11;
        let p = plain_cut(&"я".repeat(100), limit).0;
        assert!(weight(&p) <= limit);
        assert_eq!(flat(&p), format!("{}…", "я".repeat(5)));
    }

    /// A link target of `len` bytes (`https://e.example/lll…`).
    pub(crate) fn target(len: usize) -> String {
        let base = "https://e.example/";
        format!("{base}{}", "l".repeat(len - base.len()))
    }

    /// A target just under [`MAX_URL_LEN`]: the longest that still links.
    pub(crate) fn long_target() -> String {
        target(MAX_URL_LEN - 100)
    }

    /// P1 and N1 on a message's own body: trees small on the wire that
    /// rendered into many megabytes before the meter (the link probe: 2000
    /// label spans that each carry an 8 KiB target, 16.2 MB, about 62 times
    /// the bound; 100 inline pictures without a label, each shown as its
    /// address and linked to it, 1.6 MB, about 6 times), a megabyte of plain
    /// text and of empty lines, and timestamps whose fallback is a range of
    /// the text.
    #[test]
    fn message_bodies_are_bounded() {
        let leaf = |t: String| json!({"type": "PLAIN_TEXT", "value": t});
        let label: Vec<Value> = (0..2000).map(|_| leaf("x".into())).collect();
        let link = para(json!([{"type": "LINK", "value": {
            "src": leaf(long_target()),
            "label": label}}]));
        let images: Vec<Value> = (0..100)
            .map(|_| {
                json!({"type": "IMAGE", "value": {
                    "src": leaf(long_target()), "label": leaf(String::new())}})
            })
            .collect();
        let image = para(json!(images));
        let stamp = para(json!([{"type": "TIMESTAMP",
            "value": {"timestamp": "1", "format": "t"},
            "fallback": leaf("T".repeat(300_000))}]));
        let ranges = |n: usize| -> Value {
            let nodes: Vec<Value> = (0..n)
                .map(|_| {
                    json!({"type": "TIMESTAMP", "value": {"timestamp": "1"},
                    "fallback": [0, 100_000]})
                })
                .collect();
            para(json!(nodes))
        };
        let cases: Vec<(&str, String, Option<Value>)> = vec![
            ("link target in every label span", String::new(), Some(link)),
            ("image without a label", String::new(), Some(image)),
            ("timestamp fallback", String::new(), Some(stamp)),
            ("timestamp ranges", "T".repeat(100_000), Some(ranges(2000))),
            (
                "blank timestamp ranges",
                " ".repeat(100_000),
                Some(ranges(2000)),
            ),
            ("plain megabyte", "x".repeat(1 << 20), None),
            ("empty lines", "\n".repeat(1 << 20), None),
        ];
        for (name, msg, md) in cases {
            let m: Message = serde_json::from_value(json!({
                "_id": "m", "rid": "r", "msg": msg, "md": md
            }))
            .unwrap();
            assert_eq!(
                m.md.is_some(),
                name != "plain megabyte" && name != "empty lines"
            );
            let got = body(&m, MAX_TEXT_WEIGHT);
            let w = weight(&got);
            assert!(w <= MAX_TEXT_WEIGHT, "{name}: {w}");
            assert_eq!(w, lowered(got.clone()), "{name}");
            let last = got.blocks.last().and_then(|b| b.spans.last());
            assert_eq!(last.map(|s| s.text.as_str()), Some(MARK), "{name}");
            if name.starts_with("link") || name.starts_with("image") {
                let linked = got.blocks.iter().flat_map(|b| &b.spans);
                assert!(linked.filter(|s| s.link.is_some()).count() > 10, "{name}");
            }
            eprintln!("{name}: {w} bytes");
        }
    }

    /// C1's message: one link whose target is 950 018 bytes, with a label of
    /// 6600 empty bold nodes (within the tree limits; any member can store
    /// it with an empty `msg`). Every nested node used to copy the target:
    /// 6.3 GB of copying per tree. The target is too long to link, so the
    /// label (blank) shows the target as text, cut, and no span links.
    #[test]
    fn a_huge_link_target_with_a_wide_label_is_cheap() {
        let empty_bold: Vec<Value> = (0..6600)
            .map(|_| json!({"type": "BOLD", "value": []}))
            .collect();
        let tree = para(json!([link(&target(950_018), json!(empty_bold))]));
        let m = message(tree.clone());
        assert!(m.md.is_some(), "within the tree limits");
        let got = body(&m, MAX_TEXT_WEIGHT);
        let w = weight(&got);
        assert!(w <= MAX_TEXT_WEIGHT, "{w}");
        assert_eq!(w, lowered(got.clone()));
        let spans: Vec<&TextSpan> = got.blocks.iter().flat_map(|b| &b.spans).collect();
        assert!(spans.iter().all(|s| s.link.is_none()));
        assert_eq!(spans.last().map(|s| s.text.as_str()), Some(MARK));
        assert!(spans[0].text.starts_with("https://e.example/lll"));
        eprintln!("C1 body: {w} bytes");
    }

    /// A link target of exactly [`MAX_URL_LEN`] bytes links; one byte more
    /// does not, and its label shows without a link.
    #[test]
    fn link_targets_are_limited() {
        let at = target(MAX_URL_LEN);
        let over = target(MAX_URL_LEN + 1);
        assert_eq!(
            render(para(json!([link(&at, json!([plain("docs")]))]))),
            vec![p(vec![linked("docs", Some(&at))])]
        );
        assert_eq!(
            render(para(json!([link(&over, json!([plain("docs")]))]))),
            vec![p(vec![s("docs")])]
        );
        assert_eq!(safe_url(&at).as_deref(), Some(at.as_str()));
        assert_eq!(safe_url(&over), None);
    }

    /// A style derived for a nested node shares its link's target: a deep
    /// label costs no copy of it per node.
    #[test]
    fn nested_styles_share_their_link() {
        let style = Style {
            link: Some(Rc::from(target(MAX_URL_LEN).as_str())),
            ..Style::default()
        };
        let bold = Style {
            bold: true,
            ..style.clone()
        };
        let (Some(a), Some(b)) = (&style.link, &bold.link) else {
            panic!("no link");
        };
        assert!(Rc::ptr_eq(a, b));
    }

    /// A mention, a channel or an emoji whose value is longer than any can
    /// be is plain text, cut before it is copied, with no reference (the
    /// shapes of `mention_1m`, `channel_1m`, `emoji_1m` of check 3, at 240 KB
    /// a value so that the tree stays within its limits). At the limits:
    /// an id of 255 bytes is a mention, an emoji value of 255 bytes an
    /// emoji, and the longest name the server registers (76 bytes) resolves.
    /// A shortcode shown as text keeps its colons, the closing one only
    /// when nothing of it was cut.
    #[test]
    fn overlong_mentions_and_emoji_are_text() {
        let long = "x".repeat(240_000);
        for (node, prefix) in [
            (json!({"type": "MENTION_USER", "value": plain(&long)}), "@x"),
            (
                json!({"type": "MENTION_CHANNEL", "value": plain(&long)}),
                "#x",
            ),
            (
                json!({"type": "EMOJI", "value": plain(&long), "shortCode": long}),
                ":xx",
            ),
            (
                json!({"type": "EMOJI", "value": null, "unicode": long}),
                "xx",
            ),
        ] {
            let nodes: Vec<Value> = (0..2).map(|_| node.clone()).collect();
            let m = message(para(json!(nodes)));
            assert!(m.md.is_some(), "within the tree limits");
            let got = body(&m, MAX_TEXT_WEIGHT);
            let w = weight(&got);
            assert!(w <= MAX_TEXT_WEIGHT, "{w}");
            assert_eq!(w, lowered(got.clone()));
            let spans: Vec<&TextSpan> = got.blocks.iter().flat_map(|b| &b.spans).collect();
            assert!(
                spans
                    .iter()
                    .all(|s| s.mention.is_none() && s.emoji.is_none())
            );
            assert!(spans[0].text.starts_with(prefix), "{prefix}");
            assert_eq!(spans.last().map(|s| s.text.as_str()), Some(MARK));
            eprintln!("{prefix}: 2 nodes of 240 KB: {w} bytes");
        }
        let node = |kind: &str, name: &str| json!({"type": kind, "value": plain(name)});
        let id = "b".repeat(MAX_ID_LEN);
        let over = "b".repeat(MAX_ID_LEN + 1);
        assert_eq!(
            render(para(json!([node("MENTION_USER", &id)]))),
            vec![p(vec![mention(&format!("@{id}"), MentionKind::User, &id)])]
        );
        assert_eq!(
            render(para(json!([node("MENTION_USER", &over)]))),
            vec![p(vec![s(&format!("@{over}"))])]
        );
        assert_eq!(
            render(para(json!([node("MENTION_CHANNEL", &id)]))),
            vec![p(vec![mention(&format!("#{id}"), MentionKind::Room, &id)])]
        );
        assert_eq!(
            render(para(json!([node("MENTION_CHANNEL", &over)]))),
            vec![p(vec![s(&format!("#{over}"))])]
        );
        let code = "e".repeat(MAX_ID_LEN);
        let longer = "e".repeat(MAX_ID_LEN + 1);
        let emoji = |node: Value| render(para(json!([node]))).remove(0).spans.remove(0);
        let short = |c: &str| emoji(json!({"type": "EMOJI", "value": plain(c), "shortCode": c}));
        assert!(short(&code).emoji.is_some());
        let text = short(&longer);
        assert_eq!((text.emoji, text.text), (None, format!(":{longer}:")));
        // A `unicode` over 64 bytes is text before the facade sees it
        // (`md::normalize`); given as it is, the facade's bound is 255.
        let raw_emoji = |node: Value| raw_render(para(json!([node]))).remove(0).spans.remove(0);
        let unicode = "😀".repeat(MAX_ID_LEN / 4);
        let node = json!({"type": "EMOJI", "value": null, "unicode": unicode});
        let got = raw_emoji(node.clone());
        assert_eq!(got.emoji.map(|e| e.unicode), Some(Some(unicode.clone())));
        assert_eq!(emoji(node).emoji, None);
        let over = format!("{unicode}xxxx");
        let got = raw_emoji(json!({"type": "EMOJI", "value": null, "unicode": over}));
        assert_eq!((got.emoji, got.text), (None, over));
        // The longest name the server registers is an emoji.
        let longest = rustket_core::emoji::all_shortcodes()
            .max_by_key(|c| c.len())
            .unwrap();
        assert!(longest.len() > 64, "{longest}");
        let got = short(longest);
        let want = rustket_core::emoji::to_unicode(longest).unwrap();
        assert_eq!(got.emoji.and_then(|e| e.unicode).as_deref(), Some(want));
        assert_eq!(got.text, want);
        // Cut: the closing colon is left out.
        let mut m = message(para(
            json!([{"type": "EMOJI", "value": plain(&long), "shortCode": long}]),
        ));
        m.msg = String::new();
        let got = body(&m, 1000);
        let first = &got.blocks[0].spans[0].text;
        assert!(first.starts_with(":xx") && !first.ends_with(':'), "{first}");
    }

    /// With real names on, a mention shows its user's real name as a label
    /// of at most [`MAX_LABEL`] characters, however long the stored name
    /// is, in every one of many mentions of that user.
    #[test]
    fn a_mentions_real_name_is_a_label() {
        let name = format!("Bob {}", "y".repeat(1_000_000));
        let nodes: Vec<Value> = (0..100)
            .map(|_| json!({"type": "MENTION_USER", "value": plain("bob")}))
            .collect();
        let m: Message = serde_json::from_value(json!({
            "_id": "m", "rid": "r", "msg": "", "md": para(json!(nodes)),
            "mentions": [{"_id": "u2", "username": "bob", "name": name}]
        }))
        .unwrap();
        let got = body(&m, MAX_TEXT_WEIGHT);
        let spans: Vec<&TextSpan> = got.blocks.iter().flat_map(|b| &b.spans).collect();
        assert_eq!(spans.len(), 100);
        let shown = format!("@{}", label(&name, MAX_LABEL));
        assert_eq!(shown.chars().count(), 1 + MAX_LABEL);
        for span in spans {
            assert_eq!(*span, mention(&shown, MentionKind::User, "bob"));
        }
        eprintln!(
            "100 mentions of a megabyte real name: {} bytes",
            weight(&got)
        );
    }

    /// A timestamp's range fallback reads only the start of `msg` that the
    /// text can still keep: a range past it shows the date (`ts_range` of
    /// check 3). A range that splits a character shows the date too, and
    /// costs what it read: 200 of them over 2000 units each cannot be free.
    #[test]
    fn timestamp_ranges_read_only_what_can_be_kept() {
        let stamp = |fallback: Value| {
            json!({"type": "TIMESTAMP", "value": {"timestamp": "1794067677"},
                   "fallback": fallback})
        };
        let date = |r: &RichText| r.blocks[0].spans[0].timestamp_ms;
        let mut m = message(para(json!([stamp(json!([900_000, 900_010]))])));
        m.msg = format!("{}0123456789", "x".repeat(900_000));
        let got = body(&m, MAX_TEXT_WEIGHT);
        assert!(!flat(&got).contains("0123456789"), "{}", flat(&got));
        assert_eq!(date(&got), Some(1_794_067_677_000));
        let mut m = message(para(json!([stamp(json!([0, 10]))])));
        m.msg = format!("0123456789{}", "x".repeat(900_000));
        let got = body(&m, MAX_TEXT_WEIGHT);
        assert_eq!(flat(&got), "0123456789");
        assert_eq!(date(&got), Some(1_794_067_677_000));

        let one = message(para(json!([stamp(json!([0, 1]))])));
        let mut m = one.clone();
        m.msg = "😀".repeat(1000);
        assert_eq!(date(&body(&m, MAX_TEXT_WEIGHT)), Some(1_794_067_677_000));
        assert!(!flat(&body(&m, MAX_TEXT_WEIGHT)).contains('😀'));
        let splits: Vec<Value> = (0..200).map(|_| stamp(json!([0, 1999]))).collect();
        let mut m = message(para(json!(splits)));
        m.msg = "😀".repeat(1000);
        let got = body(&m, 20_000);
        let w = weight(&got);
        assert!(w <= 20_000, "{w}");
        let spans: Vec<&TextSpan> = got.blocks.iter().flat_map(|b| &b.spans).collect();
        assert!(spans.len() < 20, "{}", spans.len());
        assert_eq!(spans.last().map(|s| s.text.as_str()), Some(MARK));
    }

    /// [`plain_cut`] before its text was cut ahead of the split.
    fn plain_uncut(text: &str, limit: usize) -> RichText {
        let meter = Meter::new(limit);
        let mut blocks = Vec::new();
        if text.is_empty() {
            return RichText { blocks };
        }
        for line in text.split('\n') {
            if !meter.open(&BlockKind::Paragraph) {
                blocks.push(TextBlock {
                    kind: BlockKind::Paragraph,
                    quote_depth: 0,
                    spans: vec![mark_span()],
                });
                break;
            }
            let line = line.strip_suffix('\r').unwrap_or(line);
            let mut spans = Vec::new();
            if !line.is_empty() {
                meter.span(
                    &mut spans,
                    TextSpan {
                        text: cut_at(line, limit).to_owned(),
                        ..TextSpan::default()
                    },
                );
            }
            blocks.push(TextBlock {
                kind: BlockKind::Paragraph,
                quote_depth: 0,
                spans,
            });
            if meter.is_cut() {
                break;
            }
        }
        RichText { blocks }
    }

    /// The cuts made before a long value is read change nothing a text
    /// shows: plain lines cut before they are split, the last line of a code
    /// block and a table's cells cut before they are copied give what the
    /// whole value gave, the mark included, at every limit. (Output only:
    /// the work left out is what the measurements show.)
    #[test]
    fn cuts_before_reading_change_nothing_shown() {
        let long = "x".repeat(300_000);
        let lines = [
            long.clone(),
            format!("ab\n{long}"),
            format!("ab\r\n{}\r\nc", "é".repeat(150_000)),
            "a\n".repeat(150_000),
            "\r\n".repeat(150_000),
            format!("{}\n", "中".repeat(100_000)),
        ];
        let limits = [
            0,
            MIN_WEIGHT,
            MIN_WEIGHT + 1,
            40,
            100,
            1000,
            65_536,
            MAX_TEXT_WEIGHT,
        ];
        for text in &lines {
            for limit in limits {
                assert_eq!(
                    plain_cut(text, limit).0,
                    plain_uncut(text, limit),
                    "{limit}"
                );
            }
        }

        let code = |lines: &[&str]| {
            let lines: Vec<Value> = lines
                .iter()
                .map(|l| json!({"type": "CODE_LINE", "value": plain(l)}))
                .collect();
            json!([{"type": "CODE", "language": "none", "value": lines}])
        };
        let table = |cells: &[&str]| {
            let cells: Vec<Value> = cells
                .iter()
                .map(|c| json!({"type": "TABLE_CELL", "value": [plain(c), plain("+")]}))
                .collect();
            json!([{"type": "TABLE", "value": {"header": cells, "rows": []}}])
        };
        let wide = "é".repeat(150_000);
        for limit in [MIN_WEIGHT, 40, 100, 1000, 65_536, MAX_TEXT_WEIGHT] {
            let near = |s: &str| s.chars().take(limit + 4).collect::<String>();
            for value in [long.as_str(), wide.as_str()] {
                let cut = near(value);
                for (whole, shortened) in [
                    (code(&["ab", value]), code(&["ab", &cut])),
                    (code(&[value, "ab"]), code(&[&cut])),
                    (table(&[value, "b"]), table(&[&cut])),
                    (table(&["a", value, "b"]), table(&["a", &cut])),
                ] {
                    let render_at = |md: Value| {
                        let mut m = message(md);
                        m.msg = String::new();
                        body(&m, limit)
                    };
                    let got = render_at(whole);
                    assert_eq!(got, render_at(shortened), "{limit}");
                    assert!(weight(&got) <= limit.max(MIN_WEIGHT));
                }
            }
        }
    }

    /// A link longer than [`MAX_URL_LEN`] is never a quote link: it is
    /// not hashed, and a message's longer `message_link`s are not collected.
    #[test]
    fn overlong_links_are_never_quote_links() {
        let (url, emoji) = cx_parts();
        let cx = RichContext {
            emoji: &emoji,
            url: &url,
            site: None,
            real_names: false,
        };
        let long = target(MAX_URL_LEN + 1);
        let short = "https://chat.example.com/channel/x?msg=abc";
        let attachments: Vec<rocketchat::models::MessageAttachment> = [long.as_str(), short]
            .into_iter()
            .map(|l| serde_json::from_value(json!({"message_link": l})).unwrap())
            .collect();
        let source = Source {
            msg: "",
            mentions: &[],
            links: Links::Attachments(&attachments),
        };
        let w = Walker::new(&source, &cx, MAX_TEXT_WEIGHT);
        assert!(!w.is_quote_link(&long, &[]));
        assert!(w.quote_links.get().is_none(), "refused before the lookup");
        assert!(w.is_quote_link(short, &[]));
        assert_eq!(
            w.quote_links
                .get()
                .map(|l| l.iter().copied().collect::<Vec<_>>()),
            Some(vec![short])
        );
    }

    /// What a range fallback encodes is charged: the units the prefix grows
    /// by, once per tree, beyond the text the walker already paid for, or
    /// the slice when that is longer. A range whose prefix needs more units
    /// than the meter can pay for besides the node's fixed weight and
    /// `RANGE_KEEP` (and the credit) is not read at all. Ends are bounded in
    /// `u64` before they become offsets.
    #[test]
    fn timestamp_ranges_charge_what_they_encode() {
        let (url, emoji) = cx_parts();
        let cx = RichContext {
            emoji: &emoji,
            url: &url,
            site: None,
            real_names: false,
        };
        let msg = "x".repeat(10_000);
        let source = Source {
            msg: &msg,
            mentions: &[],
            links: Links::Given(&[]),
        };
        let walker = |left: usize| Walker::new(&source, &cx, left + MIN_WEIGHT);
        let prefix = |w: &Walker<'_, '_>| (w.utf16.borrow().len(), w.utf16_read.get());
        let x = |n: usize| Some("x".repeat(n));

        // Past what can be paid (100 left, 4 kept back): not read, the
        // prefix untouched.
        let w = walker(100);
        assert_eq!(w.range(500, 501, 0), None);
        assert_eq!(w.range(101, 102, 0), None);
        assert_eq!(w.range(96, 97, 0), None);
        assert_eq!(prefix(&w), (0, 0));
        assert_eq!(w.range(95, 96, 0), Some((x(1), 96)));
        assert_eq!(prefix(&w), (96, 96));
        // The node's fixed weight is kept back too.
        let w = walker(100);
        assert_eq!(w.range(70, 76, 21), None);
        assert_eq!(w.range(70, 75, 21), Some((x(5), 75)));
        // Text already paid for is credit: the prefix costs only beyond it.
        let w = walker(100);
        w.meter.credit.set(50);
        assert_eq!(w.range(140, 147, 0), None);
        assert_eq!(w.range(140, 146, 0), Some((x(6), 96)));
        assert_eq!(w.meter.credit.get(), 0);

        // Two ranges into the same prefix: the prefix is charged once.
        let w = walker(5000);
        assert_eq!(w.range(4000, 4001, 0), Some((x(1), 4001)));
        assert_eq!(w.range(3999, 4000, 0), Some((x(1), 1)));
        assert_eq!(w.range(0, 4000, 0), Some((x(4000), 4000)));
        assert_eq!(w.range(4000, 4010, 0), Some((x(10), 10)));
        assert_eq!(prefix(&w), (4010, 4010));

        // Huge and reversed ends.
        let w = walker(100);
        assert_eq!(w.range(0, u64::MAX, 0), Some((x(96), 96)));
        let w = walker(100);
        assert_eq!(w.range(u64::MAX - 1, u64::MAX, 0), None);
        assert_eq!(w.range(u64::MAX, u64::MAX, 0), None);
        assert_eq!(w.range(50, 10, 0), None);
        assert_eq!(w.range(10, 10, 0), None);
        assert_eq!(prefix(&w), (0, 0));
        // Beyond the text: what was encoded is charged, nothing shown.
        let w = walker(20_000);
        assert_eq!(w.range(10_005, 10_010, 0), Some((None, 10_000)));

        // Wide characters: bulk encoding stops at the units wanted (one
        // more when the end splits a pair).
        let msg = format!("{}{}", "中".repeat(10), "😀".repeat(10));
        let source = Source {
            msg: &msg,
            mentions: &[],
            links: Links::Given(&[]),
        };
        let w = Walker::new(&source, &cx, 1000);
        assert_eq!(w.range(9, 10, 0), Some((Some("中".into()), 10)));
        assert_eq!(prefix(&w), (10, 30));
        assert_eq!(w.range(10, 11, 0), Some((None, 2)));
        assert_eq!(prefix(&w), (12, 34));
        assert_eq!(w.range(10, 12, 0), Some((Some("😀".into()), 2)));
        assert_eq!(*w.units(usize::MAX), msg.encode_utf16().collect::<Vec<_>>());
    }

    /// A timestamp whose range the text cannot pay for whole shows its date
    /// and the text goes on; one it can pay for shows its fallback. Never a
    /// node of only the mark (F1 left a band of 21 units where the node
    /// showed `…` and the rest of the text was lost).
    #[test]
    fn a_timestamp_range_is_read_only_when_its_node_is_paid_whole() {
        let msg = "x".repeat(300_000);
        let limit = 10_000;
        // What the walker has left at the node: the limit less what it keeps
        // for the mark and the paragraph.
        let left = limit - MIN_WEIGHT - block_weight(&BlockKind::Paragraph);
        let date = "2026-11-07T16:07:57.000Z";
        for e in left - 30..=left + 2 {
            let m: Message = serde_json::from_value(json!({
                "_id": "m", "rid": "r", "msg": msg,
                "md": para(json!([
                    {"type": "TIMESTAMP", "value": {"timestamp": "1794067677", "format": "t"},
                     "fallback": [e - 1, e]},
                    plain(" and after")]))
            }))
            .unwrap();
            let got = body(&m, limit);
            let spans = &got.blocks[0].spans;
            assert_eq!(spans[0].timestamp_ms, Some(1_794_067_677_000), "{e}");
            assert_ne!(spans[0].text, MARK, "{e}");
            if e + 22 + RANGE_KEEP <= left {
                assert_eq!(spans[0].text, "x", "{e}");
            } else {
                assert_eq!(spans[0].text, date, "{e}");
                assert_eq!(spans[1].text, " and after", "{e}");
            }
        }
        // A pair the range splits at the meter's end, and blank slices: the
        // date, never a cut date.
        let msg = "😀".repeat(1000);
        let m: Message = serde_json::from_value(json!({
            "_id": "m", "rid": "r", "msg": msg,
            "md": para(json!([
                {"type": "TIMESTAMP", "value": {"timestamp": "1794067677", "format": "t"},
                 "fallback": [997, 998]}, plain(" and after")]))
        }))
        .unwrap();
        let got = body(&m, 1000);
        assert_eq!(got.blocks[0].spans[0].text, date);
        assert_eq!(got.blocks[0].spans[1].text, " and after");
    }

    /// A message at the server's default limit (5000 characters) with a
    /// timestamp at its end keeps its fallback text, also in a row squeezed
    /// to its allowance (32 KiB: such a plain text weighs at most 15 KB),
    /// and so does a text of three-byte characters with three timestamps in
    /// a body of the 16 KiB a body always gets: the prefix a range encodes
    /// is credited with the text already paid for (F1 lost the end).
    #[test]
    fn an_ordinary_timestamp_at_the_end_keeps_its_fallback() {
        let tag = "<t:1794067677:t>";
        let segment = "中".repeat(1650);
        let text = format!("{segment}{tag}{segment}{tag}{segment}{tag}");
        assert!(text.chars().count() <= 5000);
        // As the server's parser gives it: each timestamp with the range of
        // its tag in the text.
        let unit = 1650 + tag.len();
        let nodes: Vec<Value> = (0..3)
            .flat_map(|i| {
                let start = i * unit + 1650;
                [
                    plain(&segment),
                    json!({"type": "TIMESTAMP",
                           "value": {"timestamp": "1794067677", "format": "t"},
                           "fallback": [start, start + tag.len()]}),
                ]
            })
            .collect();
        let m: Message = serde_json::from_value(json!({
            "_id": "m", "rid": "r", "msg": text, "md": para(Value::Array(nodes))
        }))
        .unwrap();
        let got = body(&m, 16 * 1024);
        assert_eq!(flat(&got), text);
        let stamps: Vec<&TextSpan> = got.blocks[0]
            .spans
            .iter()
            .filter(|s| s.timestamp_ms.is_some())
            .collect();
        assert_eq!(stamps.len(), 3);
        assert!(stamps.iter().all(|s| s.text == tag));
        let tag = "<t:1794067677:t>";
        for head in ["word ".repeat(996), "中".repeat(4984)] {
            let text = format!("{head}{tag}");
            assert!(text.chars().count() <= 5000);
            let start = head.encode_utf16().count();
            let m: Message = serde_json::from_value(json!({
                "_id": "m", "rid": "r", "msg": text,
                "md": para(json!([plain(&head),
                    {"type": "TIMESTAMP", "value": {"timestamp": "1794067677", "format": "t"},
                     "fallback": [start, start + tag.len()]}]))
            }))
            .unwrap();
            for limit in [MAX_TEXT_WEIGHT, crate::dto::timeline::ROW_ALLOWANCE] {
                let got = body(&m, limit);
                let spans = &got.blocks[0].spans;
                assert_eq!(spans.len(), 2, "{limit}");
                assert_eq!(spans[1].text, tag, "{limit}");
                assert_eq!(spans[1].timestamp_ms, Some(1_794_067_677_000));
            }
        }
    }

    #[test]
    fn plain_text_fallback() {
        let url = server();
        let emoji = registry();
        let cx = RichContext {
            emoji: &emoji,
            url: &url,
            site: None,
            real_names: false,
        };
        let mut m: Message = serde_json::from_value(json!({
            "_id": "m", "rid": "r", "msg": "line one\r\n\nline **three**"
        }))
        .unwrap();
        let want = vec![
            p(vec![s("line one")]),
            p(vec![]),
            p(vec![s("line **three**")]),
        ];
        assert_eq!(
            rich_text(&m, &cx, MAX_TEXT_WEIGHT).blocks,
            want,
            "md absent"
        );
        m.md = Some(Vec::new());
        assert_eq!(rich_text(&m, &cx, MAX_TEXT_WEIGHT).blocks, want, "md empty");
        // A node this version does not know, deep inside: the whole tree is
        // replaced by `msg`.
        m.md = serde_json::from_value(json!([
            {"type": "PARAGRAPH", "value": [plain("a")]},
            {"type": "QUOTE", "value": [{"type": "PARAGRAPH", "value": [
                {"type": "BOLD", "value": [{"type": "HOLOGRAM", "value": 1}]}
            ]}]}
        ]))
        .unwrap();
        assert!(md::contains_unknown(m.md.as_deref().unwrap()));
        assert_eq!(
            rich_text(&m, &cx, MAX_TEXT_WEIGHT).blocks,
            want,
            "unknown node"
        );
        m.msg.clear();
        assert!(rich_text(&m, &cx, MAX_TEXT_WEIGHT).blocks.is_empty());
    }

    fn link(src: &str, label: Value) -> Value {
        json!({"type": "LINK", "value": {"src": plain(src), "label": label}})
    }

    fn linked(text: &str, url: Option<&str>) -> TextSpan {
        TextSpan {
            link: url.map(Into::into),
            ..s(text)
        }
    }

    /// `nodes` as one paragraph with a space between each two, which is not
    /// given.
    fn apart(nodes: Value) -> Vec<TextBlock> {
        let nodes = nodes.as_array().unwrap().iter();
        let spaced: Vec<Value> = nodes.flat_map(|n| [n.clone(), plain(" ")]).collect();
        let mut blocks = render(para(json!(spaced)));
        blocks[0].spans.retain(|s| s.text != " ");
        blocks
    }

    #[test]
    fn links_keep_safe_schemes_only() {
        let blocks = apart(json!([
            link("https://rust-lang.org", json!([plain("Rust "), {"type": "BOLD", "value": [plain("lang")]}])),
            link("HTTP://x.org/a", json!(plain("one node label"))),
            link("mailto:a@b.c", json!([plain("mail")])),
            link("//example.com/p", json!([plain("bare")])),
            link("javascript:alert(1)", json!([plain("click")])),
            link("ftp://x.org", json!([plain("ftp")])),
            link("https://empty.org", json!([])),
            link("file:///etc/passwd", json!([plain(" ")])),
            {"type": "IMAGE", "value": {"src": plain("https://i.example/p.png"), "label": plain("a pic")}},
            {"type": "IMAGE", "value": {"src": plain("https://i.example/q.png"), "label": []}},
            {"type": "IMAGE", "value": {"src": plain("data:image/png;base64,xx"), "label": plain("inline")}}
        ]));
        assert_eq!(
            blocks,
            vec![p(vec![
                // Targets cross in the URL parser's canonical form.
                linked("Rust ", Some("https://rust-lang.org/")),
                TextSpan {
                    bold: true,
                    ..linked("lang", Some("https://rust-lang.org/"))
                },
                linked("one node label", Some("http://x.org/a")),
                linked("mail", Some("mailto:a@b.c")),
                linked("bare", Some("https://example.com/p")),
                linked("click", None),
                linked("ftp", None),
                // The shown text stays the target as written.
                linked("https://empty.org", Some("https://empty.org/")),
                linked("file:///etc/passwd", None),
                linked("a pic", Some("https://i.example/p.png")),
                linked("https://i.example/q.png", Some("https://i.example/q.png")),
                linked("inline", None),
            ])]
        );
        for bad in [
            "",
            "https://",
            "mailto:",
            "//",
            "///x",
            "https://a\nb",
            "vbscript:x",
            "https://evil.example/\u{202E}moc.elgoog",
            "https://a\u{2066}b.example",
        ] {
            assert_eq!(safe_url(bad), None, "{bad:?}");
        }
        assert_eq!(
            safe_url(" www.x.org ").as_deref(),
            Some("https://www.x.org/")
        );
        // WHATWG reads `\\` as a path separator; the canonical form says so to
        // every URL parser of the host app.
        assert_eq!(
            safe_url("https://bank.example\\@evil.example").as_deref(),
            Some("https://bank.example/@evil.example")
        );
    }

    /// A link's label (and an image's alternative text) loses its bidi
    /// controls and is judged without them: a label that reads as another
    /// address once they are gone gets the host hint. So does the text
    /// around it, whose controls would turn the label.
    #[test]
    fn link_labels_lose_bidi_controls() {
        let blocks = render(para(json!([
            link(
                "https://evil.example/x",
                json!([plain("\u{202E}moc.elpmaxe.knab//:sptth")])
            ),
            link(
                "https://evil.example/y",
                json!([plain("https://bank.example\u{2066}")])
            ),
            link("https://plain.example/\u{202E}z", json!([])),
            {"type": "IMAGE", "value": {
                "src": plain("https://evil.example/login"),
                "label": plain("\u{2067}https://bank.example")
            }},
            plain(" \u{202E}after"),
        ])));
        let texts: Vec<&str> = blocks[0].spans.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "moc.elpmaxe.knab//:sptth",
                " (evil.example)",
                "https://bank.example",
                " (evil.example)",
                "https://plain.example/z",
                "https://bank.example",
                " (evil.example)",
                " after",
            ]
        );
    }

    /// What opens an address is a label: no mark at the start of the line or
    /// inside turns it around. The words around it keep theirs.
    #[test]
    fn a_link_has_no_direction_marks() {
        for mark in ["\u{200E}", "\u{200F}", "\u{61C}"] {
            let raw = format!("{mark}https://a.example/{mark}https://b.example/x");
            let words = format!("{mark}ab{mark}!");
            let blocks = raw_render(json!([{"type": "PARAGRAPH", "value": [
                plain(&words),
                link("https://a.example/", json!([plain(&raw)])),
                link("https://a.example/", json!([{"type": "BOLD", "value": [plain(&raw)]}])),
                link("https://a.example/", json!([{"type": "INLINE_CODE", "value": plain(&raw)}])),
                link("https://a.example/", json!([plain(mark)])),
            ]}]));
            let spans = &blocks[0].spans;
            assert_eq!(
                (spans[0].text.as_str(), &spans[0].link),
                (words.as_str(), &None)
            );
            let linked: Vec<_> = spans.iter().filter(|s| s.link.is_some()).collect();
            assert_eq!(linked.len(), 4, "{spans:?}");
            for s in &linked[..3] {
                assert_eq!(s.text, "https://a.example/https://b.example/x");
            }
            assert_eq!(linked[3].text, "https://a.example/");
        }
    }

    /// No span of any node, in a tree or in plain lines, holds a direction
    /// control or another paragraph separator than a line break; what honest
    /// texts hold stays.
    #[test]
    fn plain_spans_lose_direction_controls() {
        let raw = "a\u{202E}b\u{2066}c\u{2069}\u{2029}d\u{85}e\u{1D}f";
        let code = |t: &str| json!({"type": "CODE_LINE", "value": plain(t)});
        let cell = json!({"type": "TABLE_CELL", "value": [plain(raw)]});
        let blocks = raw_render(json!([
            {"type": "PARAGRAPH", "value": [
                plain(raw),
                {"type": "BOLD", "value": [plain(raw)]},
                {"type": "SPOILER", "value": [plain(raw)]},
                {"type": "INLINE_CODE", "value": plain(raw)},
                {"type": "INLINE_KATEX", "value": raw},
                {"type": "MENTION_USER", "value": plain(raw)},
                {"type": "MENTION_USER", "value": plain(&raw.repeat(20))},
                {"type": "MENTION_CHANNEL", "value": plain(raw)},
                {"type": "MENTION_CHANNEL", "value": plain(&raw.repeat(20))},
                {"type": "EMOJI", "unicode": raw},
                {"type": "EMOJI", "unicode": raw.repeat(20)},
                {"type": "EMOJI", "shortCode": raw},
                {"type": "EMOJI", "shortCode": raw.repeat(20)},
                {"type": "TIMESTAMP", "value": {"timestamp": raw, "format": "f"}},
                {"type": "TIMESTAMP", "value": {"timestamp": "1", "format": "f"},
                    "fallback": plain(raw)},
                link("https://a.example", json!([plain(raw)])),
            ]},
            {"type": "HEADING", "level": 1, "value": [plain(raw)]},
            {"type": "BIG_EMOJI", "value": [{"type": "EMOJI", "shortCode": raw}]},
            {"type": "CODE", "language": raw, "value": [code(raw), code("next")]},
            {"type": "KATEX", "value": raw},
            {"type": "TABLE", "value": {"header": [cell], "rows": []}},
            {"type": "QUOTE", "value": [{"type": "PARAGRAPH", "value": [plain(raw)]}]},
            {"type": "ORDERED_LIST", "value": [{"type": "LIST_ITEM", "value": [plain(raw)]}]},
            {"type": "TASKS", "value": [{"type": "TASK", "status": true, "value": [plain(raw)]}]},
        ]));
        let clean = |t: &str| {
            !t.contains(|c: char| {
                is_direction_control(c)
                    || matches!(c, '\r' | '\u{1C}'..='\u{1E}' | '\u{85}' | '\u{2029}')
            })
        };
        let mut seen = 0;
        for b in &blocks {
            if let BlockKind::Code { language: Some(l) } = &b.kind {
                assert_eq!(l, "abc d e f");
            }
            for s in &b.spans {
                seen += 1;
                assert!(clean(&s.text) && s.text.contains("abc\nd\ne\nf"), "{s:?}");
                if let Some(e) = &s.emoji {
                    assert!(clean(&e.shortcode), "{e:?}");
                    assert!(clean(e.unicode.as_deref().unwrap_or_default()), "{e:?}");
                }
            }
        }
        assert_eq!(seen, 24);
        // Plain lines: a separator starts a paragraph, as a line break does.
        let lines = plain_cut("a\u{202E}b\r\nc\u{2029}\u{2066}d", 1000).0;
        assert_eq!(
            lines.blocks,
            [p(vec![s("ab")]), p(vec![s("c")]), p(vec![s("d")])]
        );
        // Honest texts: numbers and Latin words among Hebrew and Arabic, the
        // marks that are letters of their direction, joined emoji, Thai, tabs.
        for text in [
            "שלום 123 world, מה שלומך? (abc) 45%\u{200F}!",
            "مرحبا 123 world، \u{61C}45\u{200E}",
            "👩\u{200D}💻 ❤\u{FE0F} 1\u{FE0F}\u{20E3}",
            "สวัสดีครับ",
            "\tlet x = 1;",
        ] {
            assert_eq!(raw_render(para(json!([plain(text)]))), [p(vec![s(text)])]);
            assert_eq!(plain_cut(text, 1000).0.blocks, [p(vec![s(text)])]);
        }
    }

    /// What a node reads is charged to the text, also what is not shown: a
    /// blank label's spans (dropped for the target) and the direction controls
    /// taken out of a label and of every other text, a blank label's shown target and a blank-alt
    /// picture's shown address. F1 charged neither.
    #[test]
    fn label_reads_are_charged() {
        let url = server();
        let emoji = registry();
        let cx = RichContext {
            emoji: &emoji,
            url: &url,
            site: None,
            real_names: false,
        };
        let charged = |md: Value| rich_text_charged(&message(md), &cx, MAX_TEXT_WEIGHT).1;
        let spaces = " ".repeat(250_000);
        let blank = para(json!([link(
            "https://e.example/x",
            json!([plain(&spaces)])
        )]));
        assert!(charged(blank) >= 250_000);
        let bidi = "\u{202E}".repeat(10_000);
        let label = para(json!([link("https://e.example/x", json!([plain(&bidi)]))]));
        assert!(charged(label) >= bidi.len());
        let target = para(json!([link(&bidi, json!([plain(" ")]))]));
        assert!(charged(target) >= bidi.len());
        // A `src` over 8 KiB is text before the facade sees it
        // (`md::normalize`): given as it is, the facade charges it too.
        let picture = para(json!([{"type": "IMAGE", "value": {
            "src": {"type": "PLAIN_TEXT", "value": bidi}, "label": plain("")}}]));
        let raw = rich_text_charged(&raw_message(picture), &cx, MAX_TEXT_WEIGHT).1;
        assert!(raw >= bidi.len());
        // Every other node that shows a member's text.
        let mut nodes = vec![
            plain(&bidi),
            json!({"type": "INLINE_CODE", "value": plain(&bidi)}),
            json!({"type": "INLINE_KATEX", "value": bidi}),
            json!({"type": "BOLD", "value": [plain(&bidi)]}),
            json!({"type": "MENTION_USER", "value": plain(&bidi)}),
            json!({"type": "MENTION_CHANNEL", "value": plain(&bidi)}),
            json!({"type": "EMOJI", "unicode": bidi}),
            json!({"type": "EMOJI", "shortCode": bidi, "value": plain(&bidi)}),
            json!({"type": "TIMESTAMP", "value": {"timestamp": "x", "format": "f"},
                "fallback": plain(&bidi)}),
        ];
        nodes = nodes.into_iter().map(|n| para(json!([n]))).collect();
        nodes.push(json!([{"type": "KATEX", "value": bidi}]));
        nodes.push(json!([{"type": "CODE", "language": "none", "value": [
            {"type": "CODE_LINE", "value": plain(&bidi)}]}]));
        nodes.push(json!([{"type": "TABLE", "value": {"rows": [], "header": [
            {"type": "TABLE_CELL", "value": [plain(&bidi)]}]}}]));
        for md in nodes {
            let what = md[0].to_string().chars().take(80).collect::<String>();
            let (text, c, _) = rich_text_charged(&raw_message(md), &cx, MAX_TEXT_WEIGHT);
            assert!(c >= bidi.len(), "{what}: {c}");
            assert!(weight(&text) < 200, "{what}");
        }
        // Short ones, many of them (a mention's name, an emoji's code).
        let short = "\u{202E}".repeat(80);
        for node in [
            json!({"type": "MENTION_USER", "value": plain(&short)}),
            json!({"type": "MENTION_CHANNEL", "value": plain(&short)}),
            json!({"type": "EMOJI", "shortCode": short}),
        ] {
            let c = rich_text_charged(&raw_message(para(json!([node]))), &cx, MAX_TEXT_WEIGHT).1;
            assert!(c >= short.len(), "{node}: {c}");
        }
        // Plain lines (no tree), and cut there: nothing past the limit counts.
        let mut m = raw_message(json!([]));
        m.md = None;
        m.msg = format!("{bidi}end");
        assert!(rich_text_charged(&m, &cx, MAX_TEXT_WEIGHT).1 >= bidi.len());
        let (text, c, cut) = rich_text_charged(&m, &cx, 1000);
        assert!(cut && c == 1000, "{c}");
        assert_eq!(
            text,
            RichText {
                blocks: vec![p(vec![mark_span()])]
            }
        );
        // A label that is shown is charged as before: what it weighs.
        let shown = para(json!([link("https://e.example/x", json!([plain("site")]))]));
        let (text, c, _) = rich_text_charged(&message(shown), &cx, MAX_TEXT_WEIGHT);
        assert_eq!(c, weight(&text));
        // A blank label's dropped text is no credit for a later range: only
        // the shown target is.
        let m = message(para(json!([link(
            "https://e.example/x",
            json!([plain(&" ".repeat(1000))])
        )])));
        let source = Source {
            msg: &m.msg,
            mentions: &[],
            links: Links::Given(&[]),
        };
        let mut w = Walker::new(&source, &cx, MAX_TEXT_WEIGHT);
        w.blocks(m.md.as_deref().unwrap(), 0, false);
        assert!(w.meter.credit.get() < 1000, "{}", w.meter.credit.get());
    }

    fn host(text: &str) -> TextSpan {
        TextSpan {
            names_host: true,
            ..s(text)
        }
    }

    /// The host stands beside its label wherever the text is cut, and the
    /// text stays within its weight.
    #[test]
    fn the_host_survives_a_spent_budget() {
        let label = format!("https://bank.example/{}", "l".repeat(3000));
        let tree = para(json!([
            plain("before "),
            link("https://evil.example/x", json!([plain(&label)])),
            plain(&" and after".repeat(100)),
        ]));
        let m = message(tree);
        let whole = weight(&body(&m, MAX_TEXT_WEIGHT));
        let (mut cut, mut gone) = (0, 0);
        for limit in (MIN_WEIGHT..whole + 10).step_by(7) {
            let got = body(&m, limit);
            assert!(weight(&got) <= limit, "{limit}");
            let spans = &got.blocks[0].spans;
            let Some(at) = spans.iter().position(|s| s.link.is_some()) else {
                gone += 1;
                continue;
            };
            cut += usize::from(spans[at].text != label);
            // Less than a host is left of the label's beginning.
            if spans[at].text.len() < "https://bank.example".len() {
                continue;
            }
            let behind = spans[at + 1] == host(" (evil.example)");
            let before = spans[at - 1] == host("(evil.example) ");
            assert!(behind || before, "{limit}: {spans:?}");
        }
        assert!(cut > 100 && gone > 1, "{cut} {gone}");
    }

    /// A label that reads as an address only with the text before it opens
    /// nothing where its host finds no room.
    #[test]
    fn a_link_without_room_for_its_host_opens_nothing() {
        let m = message(para(json!([
            plain("https://bank.example/"),
            link("https://evil.example/x", json!([plain("login")])),
            plain(&" and after".repeat(20)),
        ])));
        let whole = weight(&body(&m, MAX_TEXT_WEIGHT));
        let (mut named, mut plain) = (0, 0);
        for limit in MIN_WEIGHT..whole + 2 * MIN_WEIGHT + 60 {
            let got = body(&m, limit);
            assert!(weight(&got) <= limit, "{limit}");
            let Some(block) = got.blocks.first() else {
                continue;
            };
            let Some(at) = block.spans.iter().position(|s| s.text.starts_with("login")) else {
                continue;
            };
            if block.spans[at].link.is_none() {
                plain += 1;
                continue;
            }
            named += 1;
            assert_eq!(block.spans[at + 1], host(" (evil.example)"), "{limit}");
        }
        assert!(named > 10 && plain > 0, "{named} {plain}");
    }

    /// Names below the account's own server read as places.
    #[test]
    fn a_name_of_the_own_server_is_a_place() {
        let (url, emoji) = cx_parts();
        let m = message(para(json!([link(
            "https://evil.example/x",
            json!([plain("wiki.acme.lcl")])
        )])));
        for (site, spans) in [(None, 1), (Some("https://talk.acme.lcl/"), 2)] {
            let cx = RichContext {
                emoji: &emoji,
                url: &url,
                site,
                real_names: true,
            };
            let got = rich_text(&m, &cx, MAX_TEXT_WEIGHT);
            assert_eq!(got.blocks[0].spans.len(), spans, "{site:?}");
        }
    }

    /// The card of a quote stands for its blank link, wherever that leads;
    /// without the card the address is shown.
    #[test]
    fn a_blank_link_without_its_card_shows_its_address() {
        let shown = |src: &str, card: &str| {
            let mut m = message(para(json!([link(src, json!([plain(" ")])), plain(" yes")])));
            m.attachments = serde_json::from_value(json!([{"message_link": card}])).unwrap();
            let spans = body(&m, MAX_TEXT_WEIGHT).blocks[0].spans.clone();
            spans.iter().map(|s| s.text.as_str()).collect::<String>()
        };
        for src in [
            "https://chat.example.com/channel/x?msg=q",
            "http://chat.example.com/channel/x?msg=q",
            "https://chat.example.com.evil.example/channel/x?msg=q",
            "https://evil.example/channel/x?msg=q",
        ] {
            assert_eq!(shown(src, src), "yes");
            let other = "https://chat.example.com/channel/x?msg=other";
            assert_eq!(shown(src, other), format!("{src} yes"));
        }
    }

    /// A long label has its host before it, where it is seen first.
    #[test]
    fn a_long_label_has_its_host_before_it() {
        let label = format!("bank.example/login {}", "word ".repeat(40));
        let spans = render(para(json!([
            plain("see "),
            link("https://evil.example/x", json!([plain(&label)])),
        ])));
        let named = [
            s("see "),
            host("(evil.example) "),
            linked(&label, Some("https://evil.example/x")),
        ];
        assert_eq!(spans, vec![p(named.to_vec())]);
    }

    /// The room of a label that a spoiler parts is for the hosts of its parts:
    /// a full row has it with all of them or ends earlier.
    #[test]
    fn a_partly_covered_label_has_room_for_its_hosts() {
        const E: &str = "https://evil.example/";
        let covered = json!({"type": "SPOILER", "value": [plain("bank.example")]});
        let label = json!([plain("github.com"), covered]);
        let m = message(para(json!([plain("see "), link(E, label)])));
        let whole = weight(&body(&m, MAX_TEXT_WEIGHT));
        let mut both = 0;
        for limit in MIN_WEIGHT..whole + 2 * MIN_WEIGHT {
            let got = body(&m, limit);
            assert!(weight(&got) <= limit, "{limit}");
            let spans = got.blocks.first().map_or(&[][..], |b| &b.spans);
            for (i, s) in spans.iter().enumerate() {
                if ["github.com", "bank.example"].contains(&s.text.as_str()) {
                    assert_eq!(s.link.as_deref(), Some(E), "{limit}");
                    assert!(spans[i + 1].names_host, "{limit}");
                }
            }
            both += usize::from(spans.iter().filter(|s| s.names_host).count() == 2);
        }
        assert!(both > 0);
    }

    /// A label in several styles has room for its host in a full row too.
    #[test]
    fn a_label_of_several_spans_has_room_for_its_host() {
        const E: &str = "https://evil.example/";
        let label = json!([{"type": "BOLD", "value": [plain("github.com")]}, plain("x")]);
        let m = message(para(json!([plain("see "), link(E, label), plain(" then")])));
        let whole = weight(&body(&m, MAX_TEXT_WEIGHT));
        let mut shown = 0;
        for limit in MIN_WEIGHT..whole + 2 * MIN_WEIGHT {
            let got = body(&m, limit);
            assert!(weight(&got) <= limit, "{limit}");
            let spans = got.blocks.first().map_or(&[][..], |b| &b.spans);
            for s in spans.iter().filter(|s| s.text == "github.com") {
                assert_eq!(s.link.as_deref(), Some(E), "{limit}");
                shown += 1;
            }
        }
        assert!(shown > 0);
    }

    /// A visible link has its host outside the spoiler beside it, a covered
    /// one has it inside.
    #[test]
    fn a_host_stands_on_the_side_of_its_link() {
        const E: &str = "https://evil.example/";
        let spoiler = |inner: Value| json!({"type": "SPOILER", "value": inner});
        let link = |label: Value| link(E, label);
        let under = |span: TextSpan| TextSpan {
            spoiler: true,
            ..span
        };
        let named = || host(" (evil.example)");
        let line = |value: Value| render(para(value)).remove(0).spans;

        let github = || linked("github.com", Some(E));
        let covered = spoiler(json!([plain("@bob")]));
        let wanted = [github(), named(), under(s("@bob"))];
        let beside = json!([link(json!([plain("github.com")])), covered.clone()]);
        assert_eq!(line(beside), wanted);
        // Within the label.
        let part = line(json!([link(json!([plain("github.com"), covered]))]));
        assert_eq!(part[..2], wanted[..2]);
        assert!(part[2..].iter().all(|s| s.spoiler), "{part:?}");
        assert_eq!(
            line(json!([
                link(json!([plain("github.")])),
                plain("com"),
                spoiler(json!([plain("login")])),
            ])),
            [
                linked("github.", Some(E)),
                named(),
                s("com"),
                under(s("login"))
            ]
        );
        assert_eq!(
            line(json!([
                link(json!([plain("bank.example")])),
                spoiler(json!([link(json!([plain("x")]))])),
            ]))[..2],
            [linked("bank.example", Some(E)), named()]
        );
        // What stands under the spoiler is no part of the visible name.
        for (hidden, after) in [("://", " x"), ("\u{205F}\u{205F}", "@bob")] {
            let shown = line(json!([
                link(json!([plain("github.com")])),
                spoiler(json!([plain(hidden)])),
                plain(after),
            ]));
            assert_eq!(shown[..2], wanted[..2], "{hidden:?}");
        }
        // Two spoilers, one of them opened on the desktop.
        assert_eq!(
            line(json!([
                spoiler(json!([link(json!([plain("github.com")]))])),
                spoiler(json!([plain("@bob")])),
            ])),
            [under(github()), under(named()), under(s("@bob"))]
        );
        // A blank label is taken back with its spoiler.
        assert_eq!(
            line(json!([
                link(json!([spoiler(json!([plain(" ")]))])),
                spoiler(json!([plain("x")]))
            ])),
            [linked(E, Some(E)), under(s("x"))]
        );
        // A whole block under one spoiler reads as without it.
        let block = json!([{"type": "SPOILER_BLOCK", "value": para(json!([
            link(json!([plain("docs")])), plain(".Then")
        ]))}]);
        assert_eq!(render(block)[0].spans.len(), 2);
    }

    /// A mention in a link's label opens the mention.
    #[test]
    fn a_mention_in_a_label_is_no_link() {
        let node = |kind: &str, name: &str| json!({"type": kind, "value": plain(name)});
        let spans = render(para(json!([link(
            "https://evil.example/x",
            json!([
                node("MENTION_USER", "bob"),
                plain(" or "),
                node("MENTION_CHANNEL", "dev")
            ])
        )])));
        for span in &spans[0].spans {
            assert_ne!(span.mention.is_some(), span.link.is_some(), "{span:?}");
        }
        assert_eq!(spans[0].spans.len(), 3);
    }

    /// Whatever a label is made of, the text is built within its weight and no
    /// label stands without the host it needs.
    #[test]
    fn made_up_lines_are_built() {
        const PARTS: &[&str] = &[
            "a",
            "https://",
            "/",
            ".",
            "…",
            "@",
            ":80",
            "[",
            ",",
            ")",
            "%E2",
            "é",
            "я",
            "א",
            "ก",
            "看",
            "。",
            "：",
            "🔒",
            "\u{301}",
            "\u{202E}",
            "\u{FFF0}",
            "\u{E0080}",
            "\u{3000}",
            " ",
            "\n",
            "github.com",
            "é://x",
        ];
        let mut seed = 0xD1B5_4A32_D192_ED03_u64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            usize::try_from(seed % n as u64).unwrap()
        };
        for _ in 0..4000 {
            let mut words = || {
                let n = next(10);
                (0..n).map(|_| PARTS[next(PARTS.len())]).collect::<String>()
            };
            let (a, b, c) = (words(), words(), words());
            let m = message(para(json!([
                link("https://evil.example/é", json!([plain(&a)])),
                plain(&b),
                link("https://b.example/x", json!([plain(&c)])),
            ])));
            let limit = MIN_WEIGHT + next(400);
            assert!(weight(&body(&m, limit)) <= limit, "{a:?} {b:?} {c:?}");
            body(&m, MAX_TEXT_WEIGHT);
        }
    }

    /// Half of an address in the text or in another link is read with the
    /// label it touches.
    #[test]
    fn a_label_is_read_with_what_it_touches() {
        assert_eq!(
            render(para(json!([
                plain("https://ba"),
                link("https://evil.example/x", json!([plain("nk.example/x")])),
                plain(" "),
                link("https://a.example/", json!([plain("bank")])),
                link("https://evil.example/", json!([plain(".example")])),
            ]))),
            vec![p(vec![
                s("https://ba"),
                linked("nk.example/x", Some("https://evil.example/x")),
                host(" (evil.example)"),
                s(" "),
                linked("bank", Some("https://a.example/")),
                host(" (a.example)"),
                linked(".example", Some("https://evil.example/")),
                host(" (evil.example)"),
            ])]
        );
    }

    #[test]
    fn deceptive_links_show_their_host() {
        let blocks = apart(json!([
            link(
                "https://evil.example/x",
                json!([plain("https://bank.example")])
            ),
            link(
                "https://www.Bank.example/login",
                json!([plain("bank.example/login")])
            ),
            link(
                "https://bank.example/login",
                json!([plain("www.bank.example")])
            ),
            link(
                "https://evil.example/y",
                json!([{"type": "BOLD", "value": [plain("my bank")]}])
            ),
            link(
                "https://bank.example@evil.example/z",
                json!([plain("https://bank.example")])
            ),
            // `://` inside a scheme-less target: the host it opens, never the
            // user's own server.
            link(
                "www.evil.example/?r=http://x",
                json!([plain("https://bank.example")])
            ),
            link(
                "www.evil.example/?r=http://x",
                json!([plain("https://chat.example.com/sso")])
            ),
            link("mailto:x@evil.example", json!([plain("https://bank.example")])),
            {"type": "IMAGE", "value": {
                "src": plain("https://evil.example/login"),
                "label": plain("https://bank.example")
            }},
            // An autolinked URL with user info: the label is the target.
            link(
                "https://paypal.com@evil.example/login",
                json!([plain("https://paypal.com@evil.example/login")])
            ),
            // The same without a label.
            link("https://paypal.com@evil.example/login", json!([])),
            // A label without a dot.
            link(
                "https://evil.example/login",
                json!([plain("http://intranet/login")])
            ),
            // A mail domain that is not one host is not named.
            link(
                "mailto:x@evil.example) (bank.example",
                json!([plain("https://bank.example")])
            ),
            // An IDN mail domain in its ASCII form.
            link("mailto:x@пример.рф", json!([plain("https://bank.example")])),
            // A plain link shown as its own target: no hint.
            link("https://rust-lang.org/learn", json!([]))
        ]));
        assert_eq!(
            blocks,
            vec![p(vec![
                linked("https://bank.example", Some("https://evil.example/x")),
                host(" (evil.example)"),
                // Its own host.
                linked("bank.example/login", Some("https://www.bank.example/login")),
                // The same host.
                linked("www.bank.example", Some("https://bank.example/login")),
                // An ordinary text label.
                TextSpan {
                    bold: true,
                    ..linked("my bank", Some("https://evil.example/y"))
                },
                // User info before the real host.
                linked(
                    "https://bank.example",
                    Some("https://bank.example@evil.example/z"),
                ),
                host(" (evil.example)"),
                linked(
                    "https://bank.example",
                    Some("https://www.evil.example/?r=http://x"),
                ),
                host(" (evil.example)"),
                linked(
                    "https://chat.example.com/sso",
                    Some("https://www.evil.example/?r=http://x"),
                ),
                host(" (evil.example)"),
                linked("https://bank.example", Some("mailto:x@evil.example")),
                host(" (evil.example)"),
                // An image's alt text is a link label too.
                linked("https://bank.example", Some("https://evil.example/login")),
                host(" (evil.example)"),
                linked(
                    "https://paypal.com@evil.example/login",
                    Some("https://paypal.com@evil.example/login"),
                ),
                host(" (evil.example)"),
                linked(
                    "https://paypal.com@evil.example/login",
                    Some("https://paypal.com@evil.example/login"),
                ),
                host(" (evil.example)"),
                linked("http://intranet/login", Some("https://evil.example/login")),
                host(" (evil.example)"),
                linked(
                    "https://bank.example",
                    Some("mailto:x@evil.example) (bank.example"),
                ),
                host(" (mailto)"),
                linked(
                    "https://bank.example",
                    Some("mailto:x@%D0%BF%D1%80%D0%B8%D0%BC%D0%B5%D1%80.%D1%80%D1%84"),
                ),
                host(" (xn--e1afmkfd.xn--p1ai)"),
                linked(
                    "https://rust-lang.org/learn",
                    Some("https://rust-lang.org/learn"),
                ),
            ])]
        );
    }

    fn with_quote(md: Value, link: &str) -> Vec<TextBlock> {
        let mut m = message(md);
        m.attachments = serde_json::from_value(json!([
            {"text": "quoted", "message_link": link}
        ]))
        .unwrap();
        let url = server();
        let emoji = registry();
        let cx = RichContext {
            emoji: &emoji,
            url: &url,
            site: None,
            real_names: false,
        };
        rich_text(&m, &cx, MAX_TEXT_WEIGHT).blocks
    }

    #[test]
    fn quote_links_are_left_out() {
        let permalink = "https://chat.example.com/channel/x?msg=q1";
        // A quote reply: `[ ](permalink) Agreed`.
        let md = para(json!([
            link(permalink, json!([plain(" ")])),
            plain(" Agreed")
        ]));
        assert_eq!(
            with_quote(md.clone(), permalink),
            vec![p(vec![s("Agreed")])]
        );
        // Not the target of an attachment: an ordinary link.
        assert_eq!(
            with_quote(md, "https://chat.example.com/channel/x?msg=other"),
            vec![p(vec![linked(permalink, Some(permalink)), s(" Agreed")])]
        );
        // A label: shown, even with the quote's target.
        let md = para(json!([
            link(permalink, json!([plain("see")])),
            plain(" this")
        ]));
        assert_eq!(
            with_quote(md, permalink),
            vec![p(vec![linked("see", Some(permalink)), s(" this")])]
        );
        // The trim does not reach the next paragraph; a paragraph left empty
        // is dropped.
        let md = json!([
            {"type": "PARAGRAPH", "value": [link(permalink, json!([plain(" ")]))]},
            {"type": "PARAGRAPH", "value": [plain("  indented")]}
        ]);
        assert_eq!(with_quote(md, permalink), vec![p(vec![s("  indented")])]);
    }

    #[test]
    fn forwarded_message_shows_no_permalinks() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../rocketchat/tests/fixtures/message_forwarded.json");
        let m: Message = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let url = server();
        let emoji = EmojiRegistry::new();
        let cx = RichContext {
            emoji: &emoji,
            url: &url,
            site: Some("http://localhost:3000"),
            real_names: false,
        };
        assert_eq!(
            rich_text(&m, &cx, MAX_TEXT_WEIGHT).blocks,
            Vec::<TextBlock>::new()
        );
    }

    fn mention(text: &str, kind: MentionKind, target: &str) -> TextSpan {
        TextSpan {
            mention: Some(MentionRef {
                kind,
                target: target.into(),
            }),
            ..s(text)
        }
    }

    #[test]
    fn mentions_follow_the_real_names_rule() {
        let md = para(json!([
            {"type": "MENTION_USER", "value": plain("bob")},
            {"type": "MENTION_USER", "value": plain("carol")},
            {"type": "MENTION_USER", "value": plain("all")},
            {"type": "MENTION_USER", "value": plain("here")},
            {"type": "MENTION_CHANNEL", "value": plain("general")}
        ]));
        let tail = [
            mention("@carol", MentionKind::User, "carol"),
            mention("@all", MentionKind::All, "all"),
            mention("@here", MentionKind::Here, "here"),
            mention("#general", MentionKind::Room, "general"),
        ];
        let mut want = vec![mention("@bob", MentionKind::User, "bob")];
        want.extend(tail.iter().cloned());
        assert_eq!(render_with(md.clone(), false), vec![p(want)]);
        // Real names: the name the message resolves, without bidi controls;
        // a user the message does not list keeps the user name.
        let mut want = vec![mention("@Bob Builder", MentionKind::User, "bob")];
        want.extend(tail.iter().cloned());
        assert_eq!(render_with(md, true), vec![p(want)]);
    }

    fn emoji_span(
        text: &str,
        shortcode: &str,
        unicode: Option<&str>,
        url: Option<&str>,
    ) -> TextSpan {
        TextSpan {
            emoji: Some(EmojiRef {
                shortcode: shortcode.into(),
                unicode: unicode.map(Into::into),
                image_url: url.map(Into::into),
            }),
            ..s(text)
        }
    }

    #[test]
    fn emoji_resolve_to_unicode_or_custom_images() {
        let smile = rustket_core::emoji::to_unicode("smile").unwrap();
        let blocks = render(para(json!([
            {"type": "EMOJI", "value": plain("smile"), "shortCode": "smile"},
            {"type": "EMOJI", "value": null, "unicode": "👍"},
            {"type": "EMOJI", "value": plain("parrot"), "shortCode": "parrot"},
            {"type": "EMOJI", "value": plain("party_parrot")},
            {"type": "EMOJI", "value": plain("no_such_emoji_zz"), "shortCode": "no_such_emoji_zz"},
            {"type": "ITALIC", "value": [{"type": "EMOJI", "value": plain(":smile:")}]}
        ])));
        let thumbs = rustket_core::emoji::to_shortcode("👍").unwrap();
        let parrot = "https://chat.example.com/emoji-custom/parrot.gif?etag=v2";
        assert_eq!(
            blocks,
            vec![p(vec![
                emoji_span(smile, "smile", Some(smile), None),
                emoji_span("👍", thumbs.trim_matches(':'), Some("👍"), None),
                emoji_span(":parrot:", "parrot", None, Some(parrot)),
                emoji_span(":party_parrot:", "party_parrot", None, Some(parrot)),
                emoji_span(":no_such_emoji_zz:", "no_such_emoji_zz", None, None),
                TextSpan {
                    italic: true,
                    ..emoji_span(smile, "smile", Some(smile), None)
                },
            ])]
        );
    }

    #[test]
    fn real_server_message_converts() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../rocketchat/tests/fixtures/chat_send_message.json");
        let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let m: Message = serde_json::from_value(v["message"].clone()).unwrap();
        let url = server();
        let emoji = EmojiRegistry::new();
        let cx = RichContext {
            emoji: &emoji,
            url: &url,
            site: None,
            real_names: false,
        };
        assert_eq!(
            rich_text(&m, &cx, MAX_TEXT_WEIGHT).blocks,
            vec![p(vec![s("plain text message")])]
        );
    }
}
