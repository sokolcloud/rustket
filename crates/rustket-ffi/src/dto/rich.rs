//! Message text as a flat rich-text model: blocks of styled spans, without
//! recursion, so that it maps directly onto Swift `AttributedString` and
//! Compose `AnnotatedString`. Built from the message's `md` tree
//! (`@rocket.chat/message-parser`), or from `msg` when there is no usable tree.

use std::borrow::Cow;
use std::cell::{Cell, OnceCell};
use std::collections::HashSet;

use rocketchat::ServerUrl;
use rocketchat::models::Message;
use rocketchat::models::md::{self, Block, Inline, ListItem};
use rustket_core::emoji::{EmojiRegistry, ResolvedEmoji};

use super::text::{is_bidi_control, sanitize_bidi};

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
    /// When the label looks like a URL of another host, or the shown URL
    /// carries user info before its host, a plain span ` (real-host)` follows
    /// the label.
    pub link: Option<String>,
    /// The span is a mention: tap to open the user or room.
    pub mention: Option<MentionRef>,
    /// The span is an emoji; draw `EmojiRef.image_url` in its place when it
    /// has one.
    pub emoji: Option<EmojiRef>,
    /// The span is a point in time (Unix milliseconds): format it in the
    /// user's time zone and locale; `text` is the fallback.
    pub timestamp_ms: Option<i64>,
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
    /// Show real names in user mentions the message resolves.
    pub real_names: bool,
}

/// The rich text of `m`: its `md` tree, or one paragraph per line of `msg`
/// when the tree is absent, empty or has a node this version does not know.
/// Message text is multi-line user text: bidi controls are kept (names in
/// mentions are labels and lose them). The `[ ](permalink)` link of a quote
/// or forward is left out: its attachment shows it.
pub(crate) fn rich_text(m: &Message, cx: &RichContext<'_>) -> RichText {
    let tree =
        m.md.as_deref()
            .filter(|root| !root.is_empty() && !md::contains_unknown(root));
    let Some(root) = tree else {
        return plain(&m.msg);
    };
    let mut w = Walker {
        m,
        cx,
        out: Vec::new(),
        trim_next: Cell::new(false),
        utf16: OnceCell::new(),
        quote_links: OnceCell::new(),
    };
    w.blocks(root, 0, false);
    RichText { blocks: w.out }
}

/// One paragraph of plain text per line of `text`.
pub(crate) fn plain(text: &str) -> RichText {
    if text.is_empty() {
        return RichText { blocks: Vec::new() };
    }
    let blocks = text
        .split('\n')
        .map(|line| {
            let line = line.strip_suffix('\r').unwrap_or(line);
            TextBlock {
                kind: BlockKind::Paragraph,
                quote_depth: 0,
                spans: if line.is_empty() {
                    Vec::new()
                } else {
                    vec![TextSpan {
                        text: line.to_owned(),
                        ..TextSpan::default()
                    }]
                },
            }
        })
        .collect();
    RichText { blocks }
}

/// The URL to open for a link target: `http`, `https` and `mailto` (any
/// case). A scheme-relative `//host` (the parser's form of a bare domain such
/// as `example.com`) and `www.…` open as `https`. Anything else
/// (`javascript:`, `file:`, `ftp:`, …), a target the URL parser refuses, and
/// any target with a control or bidi control character, is refused. The
/// result is the parser's canonical form, so the host app opens the host the
/// link-host hint names.
pub(crate) fn safe_url(src: &str) -> Option<String> {
    parse_link(src).map(String::from)
}

/// `src` made absolute by its prefix (see [`safe_url`]) and parsed.
fn parse_link(src: &str) -> Option<url::Url> {
    let src = src.trim();
    if src.is_empty() || src.chars().any(|c| c.is_control() || is_bidi_control(c)) {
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

/// The host a link-host hint names: lowercase, without `www.`; for `mailto:`
/// the domain of the (last) address, when it is a valid host.
fn link_host(u: &url::Url) -> Option<String> {
    let host = match u.host_str() {
        Some(h) => h.to_owned(),
        None if u.scheme() == "mailto" => mail_domain(u.path().rsplit_once('@')?.1)?,
        None => return None,
    };
    let host = host.to_ascii_lowercase();
    let host = host.trim_start_matches("www.");
    (!host.is_empty()).then(|| host.to_owned())
}

/// `domain` of a mail address as the URL parser reads a host (percent-decoded,
/// IDN in its ASCII form); `None` when it is not one host.
fn mail_domain(domain: &str) -> Option<String> {
    if domain
        .contains(|c: char| c.is_whitespace() || matches!(c, '/' | '\\' | '?' | '#' | ':' | '@'))
    {
        return None;
    }
    let parsed = url::Url::parse(&format!("https://{domain}/")).ok()?;
    parsed.host_str().map(str::to_owned)
}

/// The style nested inlines inherit.
#[derive(Debug, Clone, Default)]
struct Style {
    bold: bool,
    italic: bool,
    strike: bool,
    spoiler: bool,
    link: Option<String>,
}

impl Style {
    fn span(&self, text: impl Into<String>) -> TextSpan {
        TextSpan {
            text: text.into(),
            bold: self.bold,
            italic: self.italic,
            strike: self.strike,
            spoiler: self.spoiler,
            link: self.link.clone(),
            ..TextSpan::default()
        }
    }
}

struct Walker<'a, 'c> {
    m: &'a Message,
    cx: &'a RichContext<'c>,
    out: Vec<TextBlock>,
    /// A quote link was left out: the next plain text loses its leading
    /// whitespace.
    trim_next: Cell<bool>,
    /// `m.msg` in UTF-16 units, for timestamp fallback ranges; encoded once.
    utf16: OnceCell<Vec<u16>>,
    /// The attachments' `message_link` values; collected once.
    quote_links: OnceCell<HashSet<&'a str>>,
}

impl Walker<'_, '_> {
    fn push(&mut self, kind: BlockKind, depth: u8, spans: Vec<TextSpan>) {
        self.out.push(TextBlock {
            kind,
            quote_depth: depth,
            spans,
        });
    }

    fn line(&self, value: &[Inline], spoiler: bool) -> Vec<TextSpan> {
        self.trim_next.set(false);
        let style = Style {
            spoiler,
            ..Style::default()
        };
        let mut spans = Vec::new();
        self.nested(value, &style, &mut spans);
        spans
    }

    fn code(text: String, spoiler: bool) -> Vec<TextSpan> {
        vec![TextSpan {
            text,
            code: true,
            spoiler,
            ..TextSpan::default()
        }]
    }

    fn blocks(&mut self, blocks: &[Block], depth: u8, spoiler: bool) {
        for b in blocks {
            self.block(b, depth, spoiler);
        }
    }

    fn list(&mut self, items: &[ListItem], depth: u8, spoiler: bool, ordered: bool) {
        for (i, item) in items.iter().enumerate() {
            let number = ordered.then(|| item.number.unwrap_or(i as u64 + 1));
            let spans = self.line(&item.value, spoiler);
            let kind = BlockKind::ListItem {
                ordered,
                number,
                level: 0,
            };
            self.push(kind, depth, spans);
        }
    }

    fn block(&mut self, b: &Block, depth: u8, spoiler: bool) {
        match b {
            Block::Paragraph { value } => {
                let spans = self.line(value, spoiler);
                // Only a left-out quote link: no blank line.
                if spans.is_empty() && !value.is_empty() {
                    return;
                }
                self.push(BlockKind::Paragraph, depth, spans);
            }
            Block::BigEmoji { value } => {
                let spans = self.line(value, spoiler);
                self.push(BlockKind::BigEmoji, depth, spans);
            }
            Block::Heading { level, value } => {
                let spans = self.line(value, spoiler);
                let level = (*level).clamp(1, 4);
                self.push(BlockKind::Heading { level }, depth, spans);
            }
            Block::Code { language, value } => {
                let text = value
                    .iter()
                    .map(|l| l.value.value.as_str())
                    .collect::<Vec<_>>()
                    .join("\n");
                // The parser writes `none` for a block without a language.
                let language = language
                    .as_deref()
                    .map(|l| {
                        sanitize_bidi(l)
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .filter(|l| !l.is_empty() && !l.eq_ignore_ascii_case("none"));
                self.push(
                    BlockKind::Code { language },
                    depth,
                    Self::code(text, spoiler),
                );
            }
            Block::Quote { value } | Block::Blockquote { value } => {
                self.blocks(value, depth.saturating_add(1), spoiler);
            }
            Block::SpoilerBlock { value } => self.blocks(value, depth, true),
            Block::UnorderedList { value } => self.list(value, depth, spoiler, false),
            Block::OrderedList { value } => self.list(value, depth, spoiler, true),
            Block::ListItem { value, number } => {
                let spans = self.line(value, spoiler);
                let kind = BlockKind::ListItem {
                    ordered: number.is_some(),
                    number: *number,
                    level: 0,
                };
                self.push(kind, depth, spans);
            }
            Block::Tasks { value } => {
                for task in value {
                    let spans = self.line(&task.value, spoiler);
                    self.push(BlockKind::Task { done: task.status }, depth, spans);
                }
            }
            Block::LineBreak => self.push(BlockKind::Paragraph, depth, Vec::new()),
            Block::HorizontalRule { .. } => self.push(BlockKind::Rule, depth, Vec::new()),
            Block::Katex { value } => self.push(
                BlockKind::Code { language: None },
                depth,
                Self::code(value.clone(), spoiler),
            ),
            Block::Table { value, .. } => {
                let rows =
                    std::iter::once(&value.header).chain(value.rows.iter().map(|r| &r.value));
                for row in rows.filter(|r| !r.is_empty()) {
                    let text = row
                        .iter()
                        .map(|cell| {
                            let mut s = String::new();
                            cell.value.iter().for_each(|i| i.plain_text(&mut s));
                            s
                        })
                        .collect::<Vec<_>>()
                        .join(" | ");
                    self.push(
                        BlockKind::Code { language: None },
                        depth,
                        Self::code(text, spoiler),
                    );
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
        match i {
            Inline::PlainText { value } => {
                let value = if self.trim_next.replace(false) {
                    value.trim_start()
                } else {
                    value.as_str()
                };
                if !value.is_empty() {
                    out.push(style.span(value));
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
                self.nested(value, &s, out);
            }
            Inline::InlineCode { value } => out.push(TextSpan {
                code: true,
                ..style.span(value.value.as_str())
            }),
            Inline::InlineKatex { value } => out.push(TextSpan {
                code: true,
                ..style.span(value.as_str())
            }),
            Inline::Link { value } => {
                let src = value.src.value.as_str();
                let label = value.label.as_slice();
                if self.is_quote_link(src, label) {
                    self.trim_next.set(true);
                    return;
                }
                let inner = Style {
                    link: safe_url(src),
                    ..style.clone()
                };
                let before = out.len();
                self.nested(label, &inner, out);
                // A link's label is judged and shown without bidi controls,
                // as names are: an override could make it read as another
                // address than the one it opens.
                for span in &mut out[before..] {
                    if let Cow::Owned(clean) = sanitize_bidi(&span.text) {
                        span.text = clean;
                    }
                }
                if out[before..].iter().all(|s| s.text.trim().is_empty()) {
                    out.truncate(before);
                    out.push(inner.span(sanitize_bidi(src)));
                    // The target itself is shown: user info can pose as its host.
                    if let Some(real) = deceptive_host(src, src) {
                        out.push(style.span(format!(" ({real})")));
                    }
                } else {
                    let shown: String = out[before..].iter().map(|s| s.text.as_str()).collect();
                    if let Some(real) = deceptive_host(&shown, src) {
                        out.push(style.span(format!(" ({real})")));
                    }
                }
            }
            Inline::Image { value } => {
                let src = value.src.value.as_str();
                let mut alt = String::new();
                value
                    .label
                    .as_slice()
                    .iter()
                    .for_each(|i| i.plain_text(&mut alt));
                let alt = sanitize_bidi(&alt).into_owned();
                let hint = if alt.trim().is_empty() {
                    None
                } else {
                    deceptive_host(&alt, src)
                };
                let text = if alt.trim().is_empty() {
                    sanitize_bidi(src).into_owned()
                } else {
                    alt
                };
                let inner = Style {
                    link: safe_url(src),
                    ..style.clone()
                };
                out.push(inner.span(text));
                if let Some(real) = hint {
                    out.push(style.span(format!(" ({real})")));
                }
            }
            Inline::MentionUser { value } => out.push(self.mention_user(&value.value, style)),
            Inline::MentionChannel { value } => out.push(TextSpan {
                mention: Some(MentionRef {
                    kind: MentionKind::Room,
                    target: value.value.clone(),
                }),
                ..style.span(format!("#{}", sanitize_bidi(&value.value)))
            }),
            Inline::Emoji(e) => {
                if let Some(span) = self.emoji(e, style) {
                    out.push(span);
                }
            }
            Inline::Color { value } => {
                out.push(style.span(format!("#{:02x}{:02x}{:02x}", value.r, value.g, value.b)))
            }
            Inline::Timestamp { value, fallback } => {
                let date = value.date();
                // A `PLAIN_TEXT` node, or a `[start, end]` range of `msg`.
                let given = fallback.as_ref().and_then(|f| {
                    if let Some(v) = f.get("value").and_then(|v| v.as_str()) {
                        return Some(v.to_owned());
                    }
                    let range = f.as_array()?;
                    let units = self
                        .utf16
                        .get_or_init(|| self.m.msg.encode_utf16().collect());
                    utf16_slice(units, range.first()?.as_u64()?, range.get(1)?.as_u64()?)
                });
                let text = given
                    .filter(|t| !t.trim().is_empty())
                    .or_else(|| date.map(|d| d.to_iso()))
                    .unwrap_or_else(|| value.timestamp.clone());
                out.push(TextSpan {
                    timestamp_ms: date.map(|d| d.timestamp_millis()),
                    ..style.span(text)
                });
            }
            // Not reached: a tree with unknown nodes falls back to `msg`.
            Inline::Unknown(_) => {}
        }
    }

    /// `[ ](permalink)` of a quote or forward: a blank label and the target
    /// of one of the message's attachments (as the desktop decides).
    fn is_quote_link(&self, src: &str, label: &[Inline]) -> bool {
        let blank = label.iter().all(|i| {
            let mut s = String::new();
            i.plain_text(&mut s);
            s.trim().is_empty()
        });
        blank
            && self
                .quote_links
                .get_or_init(|| {
                    self.m
                        .attachments
                        .iter()
                        .flatten()
                        .filter_map(|a| a.message_link.as_deref())
                        .collect()
                })
                .contains(src)
    }

    fn mention_user(&self, name: &str, style: &Style) -> TextSpan {
        let kind = match name {
            "all" => MentionKind::All,
            "here" => MentionKind::Here,
            _ => MentionKind::User,
        };
        let resolved = (kind == MentionKind::User && self.cx.real_names)
            .then(|| {
                self.m
                    .mentions
                    .iter()
                    .flatten()
                    .find(|x| x.username.as_deref() == Some(name))
                    .and_then(|x| x.name.as_deref())
                    .filter(|n| !n.trim().is_empty())
            })
            .flatten();
        let shown = resolved.unwrap_or(name);
        TextSpan {
            mention: Some(MentionRef {
                kind,
                target: name.to_owned(),
            }),
            ..style.span(format!("@{}", sanitize_bidi(shown)))
        }
    }

    fn emoji(&self, e: &md::Emoji, style: &Style) -> Option<TextSpan> {
        let code = e
            .short_code
            .as_deref()
            .or(e.value.as_ref().map(|v| v.value.as_str()))
            .map(|c| c.trim().trim_matches(':'))
            .filter(|c| !c.is_empty());
        let given = e.unicode.as_deref().filter(|u| !u.is_empty());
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
            (None, None) => return None,
        };
        let text = unicode.clone().unwrap_or_else(|| format!(":{shortcode}:"));
        Some(TextSpan {
            emoji: Some(EmojiRef {
                shortcode,
                unicode,
                image_url,
            }),
            ..style.span(text)
        })
    }
}

/// `units[start..end]` of a message in UTF-16 units (JavaScript string
/// offsets).
fn utf16_slice(units: &[u16], start: u64, end: u64) -> Option<String> {
    let start = usize::try_from(start).ok()?;
    let end = usize::try_from(end).ok()?;
    if start >= end {
        return None;
    }
    String::from_utf16(units.get(start..end)?).ok()
}

/// The real host of `src` when the shown `label` is a whole URL of another
/// host (the desktop's `push_link_host`). Both are made absolute and parsed as
/// [`safe_url`] does, so the host named is the one the link opens. A label
/// with user info (`https://bank.example@evil.example`) reads as another host
/// than the one it has, so it always gets the hint.
fn deceptive_host(label: &str, src: &str) -> Option<String> {
    let label = label.trim();
    if !looks_like_url(label) {
        return None;
    }
    let real = link_host(&parse_link(src)?)?;
    let shown = parse_link(label)
        .filter(|u| u.username().is_empty() && u.password().is_none())
        .and_then(|u| link_host(&u));
    (shown.as_deref() != Some(real.as_str())).then_some(real)
}

/// `label` is one whole URL as the desktop's `find_links` sees one: an
/// `http(s)://`, `mailto:` or `www.` prefix, no whitespace or `<>"`, and no
/// trailing punctuation or unbalanced closing bracket. A `mailto:` or `www.`
/// label also needs a dot; an `http(s)://` one does not (`http://intranet`).
fn looks_like_url(label: &str) -> bool {
    const MAX_URL_LEN: usize = 8 * 1024;
    let lower = label.to_ascii_lowercase();
    let Some(prefix) = ["https://", "http://", "mailto:", "www."]
        .into_iter()
        .find(|p| lower.starts_with(p))
    else {
        return false;
    };
    let count = |c: char| label.chars().filter(|x| *x == c).count();
    let trailing = match label.chars().last() {
        Some('.' | ',' | ':' | ';' | '!' | '?' | '\'' | '*' | '_') => true,
        Some(')') => count('(') < count(')'),
        Some(']') => count('[') < count(']'),
        _ => false,
    };
    label.len() > prefix.len()
        && label.len() <= MAX_URL_LEN
        && (prefix.ends_with("://") || label.contains('.'))
        && !label.contains(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"'))
        && !trailing
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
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
            real_names,
        };
        rich_text(&message(md), &cx).blocks
    }

    fn render(md: Value) -> Vec<TextBlock> {
        render_with(md, false)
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
            assert_eq!(render(md), want, "{name}");
        }
    }

    #[test]
    fn plain_text_fallback() {
        let url = server();
        let emoji = registry();
        let cx = RichContext {
            emoji: &emoji,
            url: &url,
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
        assert_eq!(rich_text(&m, &cx).blocks, want, "md absent");
        m.md = Some(Vec::new());
        assert_eq!(rich_text(&m, &cx).blocks, want, "md empty");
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
        assert_eq!(rich_text(&m, &cx).blocks, want, "unknown node");
        m.msg.clear();
        assert!(rich_text(&m, &cx).blocks.is_empty());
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

    #[test]
    fn links_keep_safe_schemes_only() {
        let blocks = render(para(json!([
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
        ])));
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
    /// controls, as names do, and is judged without them: a label that an
    /// override makes read as another address gets the host hint. Plain
    /// text keeps them. Seen to catch: the label kept as given (A-17).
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
            plain(" \u{202E}kept"),
        ])));
        let texts: Vec<&str> = blocks[0].spans.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "moc.elpmaxe.knab//:sptth",
                "https://bank.example",
                " (evil.example)",
                "https://plain.example/z",
                "https://bank.example",
                " (evil.example)",
                " \u{202E}kept",
            ]
        );
    }

    #[test]
    fn deceptive_links_show_their_host() {
        let blocks = render(para(json!([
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
            // A mail domain that is not one host names nothing.
            link(
                "mailto:x@evil.example) (bank.example",
                json!([plain("https://bank.example")])
            ),
            // An IDN mail domain in its ASCII form.
            link("mailto:x@пример.рф", json!([plain("https://bank.example")])),
            // A plain link shown as its own target: no hint.
            link("https://rust-lang.org/learn", json!([]))
        ])));
        assert_eq!(
            blocks,
            vec![p(vec![
                linked("https://bank.example", Some("https://evil.example/x")),
                s(" (evil.example)"),
                // No URL prefix: not a URL to the desktop's link finder.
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
                s(" (evil.example)"),
                linked(
                    "https://bank.example",
                    Some("https://www.evil.example/?r=http://x"),
                ),
                s(" (evil.example)"),
                linked(
                    "https://chat.example.com/sso",
                    Some("https://www.evil.example/?r=http://x"),
                ),
                s(" (evil.example)"),
                linked("https://bank.example", Some("mailto:x@evil.example")),
                s(" (evil.example)"),
                // An image's alt text is a link label too.
                linked("https://bank.example", Some("https://evil.example/login")),
                s(" (evil.example)"),
                linked(
                    "https://paypal.com@evil.example/login",
                    Some("https://paypal.com@evil.example/login"),
                ),
                s(" (evil.example)"),
                linked(
                    "https://paypal.com@evil.example/login",
                    Some("https://paypal.com@evil.example/login"),
                ),
                s(" (evil.example)"),
                linked("http://intranet/login", Some("https://evil.example/login")),
                s(" (evil.example)"),
                // The parser keeps a space in a mail address; no hint follows.
                linked(
                    "https://bank.example",
                    Some("mailto:x@evil.example) (bank.example"),
                ),
                linked(
                    "https://bank.example",
                    Some("mailto:x@%D0%BF%D1%80%D0%B8%D0%BC%D0%B5%D1%80.%D1%80%D1%84"),
                ),
                s(" (xn--e1afmkfd.xn--p1ai)"),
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
            real_names: false,
        };
        rich_text(&m, &cx).blocks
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
            real_names: false,
        };
        assert_eq!(rich_text(&m, &cx).blocks, Vec::<TextBlock>::new());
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
            real_names: false,
        };
        assert_eq!(
            rich_text(&m, &cx).blocks,
            vec![p(vec![s("plain text message")])]
        );
    }
}
