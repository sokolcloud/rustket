//! The `md` AST produced by `@rocket.chat/message-parser`.
//!
//! Every node enum has an `Unknown(Value)` fallback, so a node type added by a newer
//! server (or a malformed known node) never breaks deserialisation of a message.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::quote::{names_a_message, space_to_drop};

/// `md` root: a list of blocks (or a single `BIG_EMOJI`).
pub type Root = Vec<Block>;

/// Deepest JSON nesting accepted for an `md` tree. Real messages stay far below.
pub const MAX_MD_DEPTH: usize = 32;
/// Most JSON values accepted in one `md` tree (an ordinary message of
/// 5,000 emoji has about 20,000).
pub const MAX_MD_NODES: usize = 24_576;
/// Most string bytes accepted in one `md` tree.
pub const MAX_MD_TEXT_BYTES: usize = 1 << 20;

/// Whether an `md` value is small enough to decode. Any user can send a message
/// with an empty `msg` and an arbitrary `md`, which the server stores and relays
/// verbatim, and decoding the node enums costs memory proportional to depth
/// times size, so oversized trees are dropped (the text in `msg` stays).
/// Read only: [`normalize`] also bounds the values of single nodes. UIKit
/// `blocks` use it as their size guard.
pub fn within_limits(v: &Value) -> bool {
    let mut stack = vec![(v, 1usize)];
    let (mut nodes, mut bytes) = (0usize, 0usize);
    while let Some((v, depth)) = stack.pop() {
        nodes += 1;
        if depth > MAX_MD_DEPTH || nodes > MAX_MD_NODES {
            return false;
        }
        match v {
            Value::String(s) => bytes += s.len(),
            Value::Array(a) => stack.extend(a.iter().map(|c| (c, depth + 1))),
            Value::Object(o) => {
                for (k, c) in o {
                    bytes += k.len();
                    stack.push((c, depth + 1));
                }
            }
            _ => {}
        }
        if bytes > MAX_MD_TEXT_BYTES {
            return false;
        }
    }
    true
}

/// Longest LINK or IMAGE `src` kept as a link (`bound::MAX_URL`).
pub const MAX_MD_SRC: usize = 8 * 1024;
/// Longest mention value kept as a mention (`bound::MAX_ID`).
pub const MAX_MD_MENTION: usize = 255;
/// Longest EMOJI `unicode` kept as an emoji (the grammar's longest is about 35 bytes).
pub const MAX_MD_EMOJI_UNICODE: usize = 64;
/// Longest EMOJI `shortCode` kept as an emoji.
pub const MAX_MD_EMOJI_SHORTCODE: usize = 255;
/// Longest CODE `language` kept.
pub const MAX_MD_CODE_LANGUAGE: usize = 255;

/// Bounds an `md` tree in place. A tree outside [`within_limits`] gives
/// `false` and is left untouched: the caller drops it (the text in `msg`
/// stays). Inside them, nodes whose values are over their bounds are
/// rewritten: a LINK or IMAGE with an over-long `src` becomes its label as
/// plain text, an over-long mention `@…`/`#…` text, an over-long emoji the
/// text the plain-text rendering writes for it; an over-long CODE language
/// is removed. Idempotent; ordinary trees are left byte-equal.
pub fn normalize(v: &mut Value) -> bool {
    if !within_limits(v) {
        return false;
    }
    let mut stack = vec![v];
    while let Some(v) = stack.pop() {
        if let Some(text) = node_as_text(v) {
            *v = serde_json::json!({"type": "PLAIN_TEXT", "value": text});
            continue;
        }
        match v {
            Value::Array(a) => stack.extend(a.iter_mut()),
            Value::Object(o) => {
                if o.get("type").and_then(Value::as_str) == Some("CODE")
                    && o.get("language")
                        .and_then(Value::as_str)
                        .is_some_and(|l| l.len() > MAX_MD_CODE_LANGUAGE)
                {
                    o.remove("language");
                }
                stack.extend(o.values_mut());
            }
            _ => {}
        }
    }
    true
}

/// A copy of `v` bounded by [`normalize`], or `None` for a tree outside
/// [`within_limits`] (checked before anything is copied).
pub fn normalized(v: &Value) -> Option<Value> {
    if !within_limits(v) {
        return None;
    }
    let mut v = v.clone();
    normalize(&mut v).then_some(v)
}

/// The plain text that replaces node `v`, when a value of it is over its bound.
fn node_as_text(v: &Value) -> Option<String> {
    let o = v.as_object()?;
    let str_at = |path: &[&str]| -> Option<&str> {
        let mut at = v;
        for p in path {
            at = at.get(p)?;
        }
        at.as_str()
    };
    match o.get("type")?.as_str()? {
        "LINK" | "IMAGE" => {
            if str_at(&["value", "src", "value"])?.len() <= MAX_MD_SRC {
                return None;
            }
            let mut text = String::new();
            if let Some(label) = v.get("value").and_then(|x| x.get("label")) {
                let label: OneOrMany<Inline> =
                    super::lenient::try_convert(label.clone()).unwrap_or_default();
                for i in label.as_slice() {
                    i.plain_text(&mut text);
                }
            }
            // A blank LINK label shows its target, as the row renders it.
            if o.get("type").and_then(Value::as_str) == Some("LINK") && text.trim().is_empty() {
                text = str_at(&["value", "src", "value"])?.to_owned();
            }
            Some(text)
        }
        ty @ ("MENTION_USER" | "MENTION_CHANNEL") => {
            let name = str_at(&["value", "value"])?;
            (name.len() > MAX_MD_MENTION).then(|| {
                let sigil = if ty == "MENTION_USER" { '@' } else { '#' };
                format!("{sigil}{name}")
            })
        }
        "EMOJI" => {
            // An empty `unicode` is absent, as the row renders it.
            let unicode = str_at(&["unicode"]).filter(|u| !u.is_empty());
            let short = str_at(&["shortCode"]);
            let over = unicode.is_some_and(|u| u.len() > MAX_MD_EMOJI_UNICODE)
                || short.is_some_and(|s| s.len() > MAX_MD_EMOJI_SHORTCODE);
            if !over {
                return None;
            }
            // As `write_inline` renders it.
            Some(match (unicode, short) {
                (Some(u), _) => u.to_owned(),
                (None, Some(s)) => format!(":{s}:"),
                (None, None) => String::new(),
            })
        }
        _ => None,
    }
}

/// Lenient `Option<Root>` field deserialiser that bounds the tree with
/// [`normalize`] before decoding it and drops a tree outside the limits.
pub fn opt_root<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Root>, D::Error> {
    let Some(mut v) = Option::<Value>::deserialize(d)? else {
        return Ok(None);
    };
    if !normalize(&mut v) {
        tracing::debug!("dropping oversized md tree");
        return Ok(None);
    }
    Ok(super::lenient::try_convert(v))
}

/// `{"type": "PLAIN_TEXT", "value": ".."}` used as a leaf inside other nodes.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(tag = "type", rename = "PLAIN_TEXT")]
pub struct Plain {
    #[serde(default)]
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Block {
    Paragraph {
        #[serde(default)]
        value: Vec<Inline>,
    },
    BigEmoji {
        #[serde(default)]
        value: Vec<Inline>,
    },
    Code {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        language: Option<String>,
        #[serde(default)]
        value: Vec<CodeLine>,
    },
    Heading {
        #[serde(default = "one")]
        level: u8,
        #[serde(default)]
        value: Vec<Inline>,
    },
    /// `> text` — a list of paragraphs.
    Quote {
        #[serde(default)]
        value: Vec<Block>,
    },
    /// Legacy name of `QUOTE`.
    Blockquote {
        #[serde(default)]
        value: Vec<Block>,
    },
    SpoilerBlock {
        #[serde(default)]
        value: Vec<Block>,
    },
    UnorderedList {
        #[serde(default)]
        value: Vec<ListItem>,
    },
    OrderedList {
        #[serde(default)]
        value: Vec<ListItem>,
    },
    Tasks {
        #[serde(default)]
        value: Vec<Task>,
    },
    /// A standalone list item (appears in `Blocks` in the typings).
    ListItem {
        #[serde(default)]
        value: Vec<Inline>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        number: Option<u64>,
    },
    LineBreak,
    HorizontalRule {
        /// `[start, end]` source span (or a legacy `Plain`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback: Option<Value>,
    },
    Katex {
        #[serde(default)]
        value: String,
    },
    Table {
        value: TableValue,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback: Option<Value>,
    },
    #[serde(untagged)]
    Unknown(Value),
}

fn one() -> u8 {
    1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Inline {
    PlainText {
        #[serde(default)]
        value: String,
    },
    Bold {
        #[serde(default)]
        value: Vec<Inline>,
    },
    Italic {
        #[serde(default)]
        value: Vec<Inline>,
    },
    Strike {
        #[serde(default)]
        value: Vec<Inline>,
    },
    Spoiler {
        #[serde(default)]
        value: Vec<Inline>,
    },
    InlineCode {
        value: Plain,
    },
    Link {
        value: LinkValue,
    },
    Image {
        value: ImageValue,
    },
    MentionUser {
        value: Plain,
    },
    MentionChannel {
        value: Plain,
    },
    Emoji(Emoji),
    Color {
        value: Rgba,
    },
    InlineKatex {
        #[serde(default)]
        value: String,
    },
    Timestamp {
        value: TimestampValue,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback: Option<Value>,
    },
    #[serde(untagged)]
    Unknown(Value),
}

/// `EMOJI`: either `{value: Plain, shortCode}` or `{value: null, unicode}`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Emoji {
    #[serde(default)]
    pub value: Option<Plain>,
    #[serde(rename = "shortCode", default, skip_serializing_if = "Option::is_none")]
    pub short_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unicode: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinkValue {
    pub src: Plain,
    #[serde(default)]
    pub label: OneOrMany<Inline>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageValue {
    pub src: Plain,
    #[serde(default)]
    pub label: OneOrMany<Inline>,
}

/// A node or list of nodes (`LINK.label` is `Markup | Markup[]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum OneOrMany<T> {
    Many(Vec<T>),
    One(Box<T>),
}

impl<T> Default for OneOrMany<T> {
    fn default() -> Self {
        Self::Many(Vec::new())
    }
}

impl<T> OneOrMany<T> {
    pub fn as_slice(&self) -> &[T] {
        match self {
            Self::Many(v) => v,
            Self::One(b) => std::slice::from_ref(b),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    #[serde(default)]
    pub a: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimestampValue {
    /// Unix seconds as a string.
    pub timestamp: String,
    /// `t T d D f F R`; absent means the default format.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
}

impl TimestampValue {
    pub fn date(&self) -> Option<crate::RcDate> {
        let secs: i64 = self.timestamp.trim().parse().ok()?;
        crate::RcDate::from_millis(secs.checked_mul(1000)?)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename = "CODE_LINE")]
pub struct CodeLine {
    pub value: Plain,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename = "LIST_ITEM")]
pub struct ListItem {
    #[serde(default)]
    pub value: Vec<Inline>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename = "TASK")]
pub struct Task {
    #[serde(default)]
    pub status: bool,
    #[serde(default)]
    pub value: Vec<Inline>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TableValue {
    #[serde(default)]
    pub header: Vec<TableCell>,
    #[serde(default)]
    pub rows: Vec<TableRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename = "TABLE_ROW")]
pub struct TableRow {
    #[serde(default)]
    pub value: Vec<TableCell>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename = "TABLE_CELL")]
pub struct TableCell {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<String>,
    #[serde(default)]
    pub value: Vec<Inline>,
}

/// Where the plain-text walk writes: everything, or the first `left`
/// characters (the walk stops once they are written).
struct TextOut<'a> {
    out: &'a mut String,
    /// Characters still taken; `None`: no limit.
    left: Option<usize>,
    /// Nodes written so far.
    visited: usize,
    /// Links (by their target and label) that are not written.
    skip: Option<&'a SkipLink<'a>>,
    /// Leave out quote links (`super::quote`). Their addresses count as
    /// written, so the walk goes no further than with them.
    no_quotes: bool,
    /// A quote link was left out: the white space character that follows it
    /// goes too, as `space_to_drop` tells.
    drop_space: bool,
    /// Write the address of a link or an image after its label, where the
    /// label does not name it.
    targets: bool,
    /// The names shown for mentioned users.
    names: Option<&'a MentionNames<'a>>,
}

/// Whether a link (its target, its label) is left out of the plain text.
pub type SkipLink<'a> = dyn Fn(&str, &[Inline]) -> bool + 'a;

/// The names shown for mentioned user names; `None`, or no entry: the user
/// name itself.
pub type MentionNames<'a> = std::collections::HashMap<&'a str, Option<String>>;

impl<'a> TextOut<'a> {
    fn all(out: &'a mut String) -> Self {
        Self {
            out,
            left: None,
            visited: 0,
            skip: None,
            no_quotes: false,
            drop_space: false,
            targets: false,
            names: None,
        }
    }

    /// The first `max_chars` characters.
    fn first(out: &'a mut String, max_chars: usize) -> Self {
        Self {
            left: Some(max_chars),
            ..Self::all(out)
        }
    }

    fn full(&self) -> bool {
        self.left == Some(0)
    }

    fn push_str(&mut self, mut s: &str) {
        if self.drop_space && !s.is_empty() {
            self.drop_space = false;
            s = &s[space_to_drop(self.out, s)..];
        }
        match &mut self.left {
            None => self.out.push_str(s),
            Some(0) => {}
            Some(left) => match s.char_indices().nth(*left) {
                Some((cut, _)) => {
                    self.out.push_str(&s[..cut]);
                    *left = 0;
                }
                None => {
                    self.out.push_str(s);
                    *left -= s.chars().count();
                }
            },
        }
    }

    fn push(&mut self, c: char) {
        self.push_str(c.encode_utf8(&mut [0; 4]));
    }

    /// `src` after the label written from byte `before` on, when the walk
    /// writes targets and the label is not that address.
    fn push_target(&mut self, before: usize, src: &str) {
        if self.targets && !src.trim().is_empty() && !names_target(&self.out[before..], src) {
            self.push_str(" (");
            self.push_str(src);
            self.push(')');
        }
    }
}

/// Whether a link's label is its address, as it is or without the scheme.
fn names_target(label: &str, src: &str) -> bool {
    let label = label.trim();
    label == src
        || ["https://", "http://", "//", "mailto:"]
            .iter()
            .any(|scheme| src.strip_prefix(scheme) == Some(label))
}

/// Whether the plain text of `i` has a character that is not whitespace,
/// read only as far as the first one.
fn has_text(i: &Inline) -> bool {
    match i {
        Inline::PlainText { value } | Inline::InlineKatex { value } => !value.trim().is_empty(),
        Inline::Bold { value }
        | Inline::Italic { value }
        | Inline::Strike { value }
        | Inline::Spoiler { value } => value.iter().any(has_text),
        Inline::InlineCode { value } => !value.value.trim().is_empty(),
        Inline::Link { value } => {
            value.label.as_slice().iter().any(has_text) || !value.src.value.trim().is_empty()
        }
        Inline::Image { value } => value.label.as_slice().iter().any(has_text),
        Inline::MentionUser { .. } | Inline::MentionChannel { .. } | Inline::Color { .. } => true,
        Inline::Emoji(e) => match &e.unicode {
            Some(u) => !u.trim().is_empty(),
            None => e.short_code.is_some(),
        },
        Inline::Timestamp { value, .. } => !value.timestamp.trim().is_empty(),
        Inline::Unknown(_) => false,
    }
}

fn write_inlines(v: &[Inline], o: &mut TextOut<'_>) {
    for i in v {
        if o.full() {
            return;
        }
        write_inline(i, o);
    }
}

fn write_inline(i: &Inline, o: &mut TextOut<'_>) {
    o.visited += 1;
    match i {
        Inline::PlainText { value } | Inline::InlineKatex { value } => o.push_str(value),
        Inline::Bold { value }
        | Inline::Italic { value }
        | Inline::Strike { value }
        | Inline::Spoiler { value } => write_inlines(value, o),
        Inline::InlineCode { value } => o.push_str(&value.value),
        Inline::Link { value } => {
            let (before, left) = (o.out.len(), o.left);
            let label = value.label.as_slice();
            if o.skip.is_some_and(|skip| skip(&value.src.value, label)) {
                return;
            }
            write_inlines(label, o);
            // A label cut short is blank only if the rest of it is.
            if o.out[before..].trim().is_empty() && (!o.full() || !label.iter().any(has_text)) {
                o.out.truncate(before);
                o.left = left;
                let src = value.src.value.as_str();
                if o.no_quotes && names_a_message(src) {
                    o.left = left.map(|n| n.saturating_sub(src.chars().count()));
                    o.drop_space = true;
                    return;
                }
                o.push_str(src);
            } else {
                o.push_target(before, &value.src.value);
            }
        }
        Inline::Image { value } => {
            let before = o.out.len();
            write_inlines(value.label.as_slice(), o);
            o.push_target(before, &value.src.value);
        }
        Inline::MentionUser { value } => {
            let name = o
                .names
                .and_then(|names| names.get(value.value.as_str())?.as_deref());
            o.push('@');
            o.push_str(name.unwrap_or(&value.value));
        }
        Inline::MentionChannel { value } => {
            o.push('#');
            o.push_str(&value.value);
        }
        Inline::Emoji(e) => {
            if let Some(u) = &e.unicode {
                o.push_str(u);
            } else if let Some(s) = &e.short_code {
                o.push(':');
                o.push_str(s);
                o.push(':');
            }
        }
        Inline::Color { value } => {
            o.push_str(&format!("#{:02x}{:02x}{:02x}", value.r, value.g, value.b));
        }
        Inline::Timestamp { value, .. } => o.push_str(&value.timestamp),
        Inline::Unknown(_) => {}
    }
}

/// `items`, each written by `write`, separated by `sep`.
fn write_joined<T>(
    items: &[T],
    sep: char,
    o: &mut TextOut<'_>,
    mut write: impl FnMut(&T, &mut TextOut<'_>),
) {
    for (i, x) in items.iter().enumerate() {
        if o.full() {
            return;
        }
        if i > 0 {
            o.push(sep);
        }
        write(x, o);
    }
}

fn write_block(b: &Block, o: &mut TextOut<'_>) {
    o.visited += 1;
    match b {
        Block::Paragraph { value }
        | Block::BigEmoji { value }
        | Block::Heading { value, .. }
        | Block::ListItem { value, .. } => write_inlines(value, o),
        Block::Code { value, .. } => {
            write_joined(value, '\n', o, |l, o| o.push_str(&l.value.value))
        }
        Block::Quote { value } | Block::Blockquote { value } | Block::SpoilerBlock { value } => {
            write_joined(value, '\n', o, write_block)
        }
        Block::UnorderedList { value } | Block::OrderedList { value } => {
            write_joined(value, '\n', o, |item, o| write_inlines(&item.value, o));
        }
        Block::Tasks { value } => write_joined(value, '\n', o, |t, o| write_inlines(&t.value, o)),
        Block::Katex { value } => o.push_str(value),
        Block::Table { value, .. } => {
            for row in std::iter::once(&value.header).chain(value.rows.iter().map(|r| &r.value)) {
                if o.full() {
                    return;
                }
                for (i, c) in row.iter().enumerate() {
                    if i > 0 {
                        o.push('\t');
                    }
                    write_inlines(&c.value, o);
                }
                o.push('\n');
            }
        }
        Block::LineBreak | Block::HorizontalRule { .. } | Block::Unknown(_) => {}
    }
}

fn write_root(root: &[Block], o: &mut TextOut<'_>) {
    write_joined(root, '\n', o, write_block);
}

impl Inline {
    /// Plain-text rendering of the node (for previews/notifications).
    pub fn plain_text(&self, out: &mut String) {
        write_inline(self, &mut TextOut::all(out));
    }
}

impl Block {
    pub fn plain_text(&self, out: &mut String) {
        write_block(self, &mut TextOut::all(out));
    }
}

impl Inline {
    /// Whether this node or any descendant is [`Inline::Unknown`].
    pub fn has_unknown(&self) -> bool {
        match self {
            Inline::Unknown(_) => true,
            Inline::Bold { value }
            | Inline::Italic { value }
            | Inline::Strike { value }
            | Inline::Spoiler { value } => value.iter().any(Inline::has_unknown),
            Inline::Link { value } => value.label.as_slice().iter().any(Inline::has_unknown),
            Inline::Image { value } => value.label.as_slice().iter().any(Inline::has_unknown),
            _ => false,
        }
    }
}

impl Block {
    /// Whether this block or any descendant is an `Unknown` node.
    pub fn has_unknown(&self) -> bool {
        let inl = |v: &[Inline]| v.iter().any(Inline::has_unknown);
        match self {
            Block::Unknown(_) => true,
            Block::Paragraph { value }
            | Block::BigEmoji { value }
            | Block::Heading { value, .. }
            | Block::ListItem { value, .. } => inl(value),
            Block::Quote { value }
            | Block::Blockquote { value }
            | Block::SpoilerBlock { value } => value.iter().any(Block::has_unknown),
            Block::UnorderedList { value } | Block::OrderedList { value } => {
                value.iter().any(|i| inl(&i.value))
            }
            Block::Tasks { value } => value.iter().any(|t| inl(&t.value)),
            Block::Table { value, .. } => value
                .header
                .iter()
                .chain(value.rows.iter().flat_map(|r| r.value.iter()))
                .any(|c| inl(&c.value)),
            Block::Code { .. }
            | Block::LineBreak
            | Block::HorizontalRule { .. }
            | Block::Katex { .. } => false,
        }
    }
}

/// Whether any node of `root` is unknown to this crate.
pub fn contains_unknown(root: &[Block]) -> bool {
    root.iter().any(Block::has_unknown)
}

/// Plain-text rendering of a whole `md` root, one line per block.
pub fn to_plain_text(root: &[Block]) -> String {
    let mut out = String::new();
    write_root(root, &mut TextOut::all(&mut out));
    out
}

/// The first `max_chars` characters of [`to_plain_text`], walking the
/// tree only until they are written.
pub fn to_plain_text_prefix(root: &[Block], max_chars: usize) -> String {
    let mut out = String::new();
    write_root(root, &mut TextOut::first(&mut out, max_chars));
    out
}

/// [`to_plain_text_prefix`] with the address of every link and image behind
/// its label (`label (address)`), unless the label is that address: for a
/// reader who judges the text and cannot follow its links.
pub fn to_plain_text_prefix_with_targets(root: &[Block], max_chars: usize) -> String {
    let mut out = String::new();
    write_root(
        root,
        &mut TextOut {
            targets: true,
            ..TextOut::first(&mut out, max_chars)
        },
    );
    out
}

/// [`to_plain_text_prefix`] without the links `skip` names (it is asked
/// with each link's target and label before the label is written), its
/// mentioned users by `names`.
pub fn to_plain_text_prefix_without(
    root: &[Block],
    max_chars: usize,
    skip: &SkipLink<'_>,
    names: Option<&MentionNames<'_>>,
) -> String {
    let mut out = String::new();
    write_root(
        root,
        &mut TextOut {
            skip: Some(skip),
            names,
            ..TextOut::first(&mut out, max_chars)
        },
    );
    out
}

/// [`to_plain_text_prefix`] without its quote links (blank links to a
/// message, see `super::quote`) and the white space character after each:
/// the text of a preview. It reads no further than that prefix.
pub fn to_preview_text(root: &[Block], max_chars: usize) -> String {
    let mut out = String::new();
    write_root(
        root,
        &mut TextOut {
            no_quotes: true,
            ..TextOut::first(&mut out, max_chars)
        },
    );
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn message_with_md(md: Value) -> crate::models::Message {
        serde_json::from_value(serde_json::json!({"_id": "m", "rid": "r", "msg": "", "md": md}))
            .unwrap()
    }

    #[test]
    fn hostile_md_is_dropped_on_every_path() {
        // Too deep.
        let mut node = serde_json::json!({"type": "PLAIN_TEXT", "value": "x"});
        for _ in 0..20 {
            node = serde_json::json!({"type": "BOLD", "value": [node]});
        }
        let deep = serde_json::json!([{"type": "PARAGRAPH", "value": [node]}]);
        assert!(!within_limits(&deep));
        assert!(message_with_md(deep).md.is_none());
        // Too much text.
        let big = serde_json::json!([{"type": "PARAGRAPH", "value": [
            {"type": "PLAIN_TEXT", "value": "x".repeat(MAX_MD_TEXT_BYTES + 1)}
        ]}]);
        assert!(message_with_md(big).md.is_none());
        // Too many nodes.
        let wide: Vec<Value> = (0..MAX_MD_NODES)
            .map(|_| serde_json::json!({"type": "PLAIN_TEXT", "value": "x"}))
            .collect();
        let many = serde_json::json!([{"type": "PARAGRAPH", "value": wide}]);
        assert!(message_with_md(many).md.is_none());
        // Realistic nesting is kept (quote > list > item > paragraph > bold > italic > link).
        let ok = serde_json::json!([{"type": "QUOTE", "value": [{"type": "UNORDERED_LIST", "value": [
            {"type": "LIST_ITEM", "value": [{"type": "BOLD", "value": [{"type": "ITALIC", "value": [
                {"type": "LINK", "value": {"src": {"type": "PLAIN_TEXT", "value": "https://x"},
                 "label": [{"type": "PLAIN_TEXT", "value": "x"}]}}
            ]}]}]}
        ]}]}]);
        assert!(within_limits(&ok));
        assert!(message_with_md(ok).md.is_some());
        // Attachments use the same guard.
        let m: crate::models::Message = serde_json::from_value(serde_json::json!({
            "_id": "m", "rid": "r", "msg": "",
            "attachments": [{"descriptionMd": [{"type": "PARAGRAPH", "value": [
                {"type": "PLAIN_TEXT", "value": "x".repeat(MAX_MD_TEXT_BYTES + 1)}]}]}]
        }))
        .unwrap();
        assert!(m.attachments.unwrap()[0].description_md.is_none());
    }

    fn emoji_wall(n: usize) -> Value {
        let wall: Vec<Value> = (0..n)
            .map(|_| serde_json::json!({"type": "EMOJI", "value": null, "unicode": "⚡"}))
            .collect();
        serde_json::json!([{"type": "BIG_EMOJI", "value": wall}])
    }

    fn values_in(v: &Value) -> usize {
        let mut stack = vec![v];
        let mut n = 0;
        while let Some(v) = stack.pop() {
            n += 1;
            match v {
                Value::Array(a) => stack.extend(a),
                Value::Object(o) => stack.extend(o.values()),
                _ => {}
            }
        }
        n
    }

    fn paragraph(inlines: Vec<Value>) -> Value {
        serde_json::json!([{"type": "PARAGRAPH", "value": inlines}])
    }

    fn first_inline(m: &crate::models::Message) -> &Inline {
        let Some(Block::Paragraph { value }) = m.md.as_ref().and_then(|r| r.first()) else {
            panic!("no paragraph")
        };
        &value[0]
    }

    /// An ordinary message of 5,000 ⚡ (20,004 values) keeps its `md`; a
    /// tree one value over the node limit is still dropped.
    #[test]
    fn wide_ordinary_tree_is_kept() {
        let wall = emoji_wall(5_000);
        assert_eq!(values_in(&wall), 20_004);
        assert!(message_with_md(wall).md.is_some());
        // 6,143 nodes of 4 values plus 4 is 24,576: at the limit.
        let at = emoji_wall(6_143);
        assert_eq!(values_in(&at), 24_576);
        assert!(message_with_md(at).md.is_some());
        let mut over = emoji_wall(6_143);
        over[0]["value"][0]["x"] = Value::Null;
        assert_eq!(values_in(&over), 24_577);
        assert!(message_with_md(over).md.is_none());
    }

    /// A LINK or IMAGE whose `src` is over 8 KiB keeps its label as plain
    /// text; at 8 KiB it stays a link.
    #[test]
    fn overlong_link_keeps_its_label_as_text() {
        let link = |ty: &str, n: usize| {
            serde_json::json!({"type": ty, "value": {
                "src": plain(&format!("https://e.org/{}", "a".repeat(n - 14))),
                "label": [plain("see "), {"type": "BOLD", "value": [plain("this")]}]
            }})
        };
        let m = message_with_md(paragraph(vec![link("LINK", 8 * 1024)]));
        assert!(matches!(first_inline(&m), Inline::Link { .. }));
        let m = message_with_md(paragraph(vec![link("IMAGE", 8 * 1024)]));
        assert!(matches!(first_inline(&m), Inline::Image { .. }));
        for ty in ["LINK", "IMAGE"] {
            let m = message_with_md(paragraph(vec![link(ty, 8 * 1024 + 1), plain(" end")]));
            assert_eq!(
                first_inline(&m),
                &Inline::PlainText {
                    value: "see this".into()
                },
                "{ty}"
            );
            assert_eq!(m.plain_text(), "see this end");
        }
        // A blank label gives the `src`, as the row renders it.
        let src = format!("https://e.org/{}", "a".repeat(8 * 1024));
        let blank = serde_json::json!({"type": "LINK", "value": {
            "src": plain(&src), "label": [plain(" ")]}});
        let m = message_with_md(paragraph(vec![blank]));
        assert_eq!(first_inline(&m), &Inline::PlainText { value: src });
    }

    /// An EMOJI with an empty `unicode` and an over-long `shortCode` gives
    /// the shortcode, as the row renders it.
    #[test]
    fn emoji_with_empty_unicode_gives_its_shortcode() {
        let e = serde_json::json!({"type": "EMOJI", "value": plain("s"), "unicode": "",
            "shortCode": "s".repeat(256)});
        let m = message_with_md(paragraph(vec![e]));
        assert_eq!(
            first_inline(&m),
            &Inline::PlainText {
                value: format!(":{}:", "s".repeat(256))
            }
        );
    }

    /// Mentions over 255 bytes, emoji over 64 bytes of `unicode` or 255 of
    /// `shortCode` become plain text; a CODE language over 255 bytes is
    /// dropped. At the bounds they stay.
    #[test]
    fn overlong_node_values_become_text() {
        let mention =
            |ty: &str, n: usize| serde_json::json!({"type": ty, "value": plain(&"u".repeat(n))});
        for (ty, sigil) in [("MENTION_USER", '@'), ("MENTION_CHANNEL", '#')] {
            let m = message_with_md(paragraph(vec![mention(ty, 255)]));
            assert!(
                matches!(
                    first_inline(&m),
                    Inline::MentionUser { .. } | Inline::MentionChannel { .. }
                ),
                "{ty}"
            );
            let m = message_with_md(paragraph(vec![mention(ty, 256)]));
            assert_eq!(
                first_inline(&m),
                &Inline::PlainText {
                    value: format!("{sigil}{}", "u".repeat(256))
                }
            );
        }
        let uni = |s: String| serde_json::json!({"type": "EMOJI", "value": null, "unicode": s});
        let m = message_with_md(paragraph(vec![uni("é".repeat(32))]));
        assert!(matches!(first_inline(&m), Inline::Emoji(_)));
        let m = message_with_md(paragraph(vec![uni(format!("{}x", "é".repeat(32)))]));
        assert_eq!(
            first_inline(&m),
            &Inline::PlainText {
                value: format!("{}x", "é".repeat(32))
            }
        );
        let short = |n: usize| serde_json::json!({"type": "EMOJI", "value": plain("s"), "shortCode": "s".repeat(n)});
        let m = message_with_md(paragraph(vec![short(255)]));
        assert!(matches!(first_inline(&m), Inline::Emoji(_)));
        let m = message_with_md(paragraph(vec![short(256)]));
        assert_eq!(
            first_inline(&m),
            &Inline::PlainText {
                value: format!(":{}:", "s".repeat(256))
            }
        );
        let code = |n: usize| {
            serde_json::json!([{"type": "CODE", "language": "l".repeat(n), "value": [
                {"type": "CODE_LINE", "value": plain("x")}]}])
        };
        let lang = |m: crate::models::Message| match m.md.as_ref().map(|r| &r[0]) {
            Some(Block::Code { language, .. }) => language.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(lang(message_with_md(code(255))), Some("l".repeat(255)));
        assert_eq!(lang(message_with_md(code(256))), None);
        // Attachments take the same path.
        let m: crate::models::Message = serde_json::from_value(serde_json::json!({
            "_id": "m", "rid": "r", "msg": "",
            "attachments": [{"md": paragraph(vec![mention("MENTION_USER", 300)])}]
        }))
        .unwrap();
        let md = m.attachments.unwrap()[0].md.clone().unwrap();
        assert!(
            matches!(&md[0], Block::Paragraph { value } if matches!(value[0], Inline::PlainText { .. }))
        );
    }

    /// Every `md` and `descriptionMd` of the captured fixtures is left
    /// byte-equal by `normalize`.
    #[test]
    fn fixtures_are_unchanged_by_normalize() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
        let mut trees = 0;
        let mut dirs = vec![dir];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    dirs.push(p);
                    continue;
                }
                if p.extension().is_none_or(|x| x != "json") {
                    continue;
                }
                let Ok(v) = serde_json::from_str::<Value>(&std::fs::read_to_string(&p).unwrap())
                else {
                    continue;
                };
                let mut stack = vec![&v];
                while let Some(v) = stack.pop() {
                    match v {
                        Value::Array(a) => stack.extend(a),
                        Value::Object(o) => {
                            for (k, c) in o {
                                if (k == "md" || k == "descriptionMd") && c.is_array() {
                                    let mut n = c.clone();
                                    if within_limits(c) {
                                        trees += 1;
                                        assert!(normalize(&mut n), "{}", p.display());
                                        assert_eq!(&n, c, "{}", p.display());
                                    }
                                }
                                stack.push(c);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        assert!(trees > 20, "{trees}");
    }

    #[test]
    fn unknown_nodes_are_tolerated() {
        let json = r#"[
            {"type":"PARAGRAPH","value":[
                {"type":"PLAIN_TEXT","value":"a"},
                {"type":"FANCY_NEW_INLINE","value":42},
                {"type":"LINK","value":{"src":"not-a-plain"}}
            ]},
            {"type":"HOLOGRAM","value":[1,2,3]},
            {"type":"LINE_BREAK","value":null}
        ]"#;
        let root: Root = serde_json::from_str(json).unwrap();
        assert_eq!(root.len(), 3);
        let Block::Paragraph { value } = &root[0] else {
            panic!()
        };
        assert!(matches!(value[1], Inline::Unknown(_)));
        assert!(matches!(value[2], Inline::Unknown(_)));
        assert!(matches!(root[1], Block::Unknown(_)));
        assert!(matches!(root[2], Block::LineBreak));
        assert!(root[0].has_unknown());
        assert!(contains_unknown(&root));
        let nested: Root = serde_json::from_str(
            r#"[{"type":"QUOTE","value":[{"type":"PARAGRAPH","value":[{"type":"BOLD","value":[{"type":"NEW_THING"}]}]}]}]"#,
        )
        .unwrap();
        assert!(contains_unknown(&nested));
    }

    #[test]
    fn round_trip() {
        let json = r#"[{"type":"PARAGRAPH","value":[{"type":"EMOJI","value":{"type":"PLAIN_TEXT","value":"smile"},"shortCode":"smile"},{"type":"INLINE_CODE","value":{"type":"PLAIN_TEXT","value":"x"}}]}]"#;
        let root: Root = serde_json::from_str(json).unwrap();
        let back = serde_json::to_value(&root).unwrap();
        assert_eq!(back, serde_json::from_str::<Value>(json).unwrap());
        assert_eq!(to_plain_text(&root), ":smile:x");
    }

    fn plain(v: &str) -> Value {
        serde_json::json!({"type": "PLAIN_TEXT", "value": v})
    }

    /// A root with every node kind, links with blank labels included.
    fn every_node() -> Root {
        serde_json::from_value(serde_json::json!([
            {"type": "PARAGRAPH", "value": [
                plain("a "),
                {"type": "BOLD", "value": [plain("b"), {"type": "ITALIC", "value": [plain("bi")]}]},
                {"type": "STRIKE", "value": [plain("s")]},
                {"type": "SPOILER", "value": [plain("secret")]},
                {"type": "INLINE_CODE", "value": plain("x()")},
                {"type": "LINK", "value": {"src": plain("https://rust-lang.org"), "label": [plain("Rust")]}},
                {"type": "LINK", "value": {"src": plain("https://example.org/x"), "label": []}},
                {"type": "LINK", "value": {"src": plain("https://e.org/blank"), "label": [plain("   "), {"type": "BOLD", "value": [plain("  ")]}]}},
                {"type": "LINK", "value": {"src": plain("https://e.org/late"), "label": [plain("    "), plain("late")]}},
                {"type": "MENTION_USER", "value": plain("bob")},
                {"type": "MENTION_CHANNEL", "value": plain("general")},
                {"type": "EMOJI", "value": plain("smile"), "shortCode": "smile"},
                {"type": "EMOJI", "value": null, "unicode": "🎉"},
                {"type": "INLINE_KATEX", "value": "x^2"},
                {"type": "TIMESTAMP", "value": {"timestamp": "1700000000", "format": "d"}},
                {"type": "COLOR", "value": {"r": 255, "g": 0, "b": 0, "a": 255}},
                {"type": "IMAGE", "value": {"src": plain("https://i.example/p.png"), "label": plain("pic")}},
                {"type": "MYSTERY", "value": [plain("unknown")]},
                plain("Привет 👩🏽‍💻"),
            ]},
            {"type": "HEADING", "level": 1, "value": [plain("Title")]},
            {"type": "CODE", "language": "rust", "value": [
                {"type": "CODE_LINE", "value": plain("fn main() {")},
                {"type": "CODE_LINE", "value": plain("}")}
            ]},
            {"type": "QUOTE", "value": [{"type": "PARAGRAPH", "value": [plain("quoted")]}, {"type": "PARAGRAPH", "value": [plain("q2")]}]},
            {"type": "BLOCKQUOTE", "value": [{"type": "PARAGRAPH", "value": [plain("legacy")]}]},
            {"type": "UNORDERED_LIST", "value": [{"type": "LIST_ITEM", "value": [plain("u1")]}, {"type": "LIST_ITEM", "value": [plain("u2")]}]},
            {"type": "ORDERED_LIST", "value": [{"type": "LIST_ITEM", "number": 3, "value": [plain("o3")]}]},
            {"type": "TASKS", "value": [{"type": "TASK", "status": true, "value": [plain("done")]}, {"type": "TASK", "status": false, "value": [plain("todo")]}]},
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
        ]))
        .unwrap()
    }

    /// The prefix is the start of the whole plain text, at every length,
    /// for every node kind (also a blank link label cut short).
    #[test]
    fn plain_text_prefix_is_the_start_of_plain_text() {
        let root = every_node();
        let whole = to_plain_text(&root);
        assert!(whole.contains("https://example.org/x"));
        assert!(whole.contains("https://e.org/blank"));
        assert!(!whole.contains("https://e.org/late"));
        let chars = whole.chars().count();
        for n in 0..=chars + 2 {
            let want: String = whole.chars().take(n).collect();
            assert_eq!(to_plain_text_prefix(&root, n), want, "{n}");
        }
        // Every node on its own, each block as a root.
        for b in &root {
            let one = std::slice::from_ref(b);
            let whole = to_plain_text(one);
            for n in 0..=whole.chars().count() + 1 {
                let want: String = whole.chars().take(n).collect();
                assert_eq!(to_plain_text_prefix(one, n), want, "{b:?} {n}");
            }
        }
        // The message falls back to `msg` without `md`.
        let m = crate::models::Message {
            msg: "héllo wörld".into(),
            ..Default::default()
        };
        assert_eq!(m.plain_text_prefix(4), "héll");
        assert_eq!(m.plain_text_prefix(100), m.plain_text());
        let m = message_with_md(serde_json::to_value(&root).unwrap());
        assert_eq!(m.plain_text_prefix(chars + 5), m.plain_text());
    }

    /// A link `skip` names is not written (neither its label nor its
    /// target); others are, and `skip` is asked about links only.
    #[test]
    fn plain_text_prefix_without_skips_links() {
        let link = |src: &str, label: &str| {
            serde_json::json!({"type": "LINK", "value": {
                "src": plain(src), "label": [plain(label)]}})
        };
        let root: Root = serde_json::from_value(serde_json::json!([
            {"type": "PARAGRAPH", "value": [link("q", " "), plain(" a "), link("o", " ")]},
            {"type": "PARAGRAPH", "value": [link("q", "see")]},
        ]))
        .unwrap();
        let asked = std::cell::Cell::new(0);
        let skip = |src: &str, label: &[Inline]| {
            asked.set(asked.get() + 1);
            src == "q" && label.iter().all(|i| !has_text(i))
        };
        assert_eq!(
            to_plain_text_prefix_without(&root, 100, &skip, None),
            " a o\nsee"
        );
        assert_eq!(asked.get(), 3);
        assert_eq!(to_plain_text_prefix_without(&root, 2, &skip, None), " a");
    }

    /// A preview's text leaves out blank links to a message, wherever they
    /// stand, and nothing else.
    #[test]
    fn preview_text_leaves_quote_links_out() {
        const Q: &str = "https://chat.example.com/channel/x?msg=abc";
        let link = |src: &str, label: Value| serde_json::json!({"type": "LINK", "value": {"src": plain(src), "label": label}});
        let quote = || link(Q, serde_json::json!([plain(" ")]));
        let text = |md: Value| {
            let root: Root = serde_json::from_value(md).unwrap();
            to_preview_text(&root, 1_000)
        };
        assert_eq!(
            text(paragraph(vec![quote(), plain(" the text")])),
            "the text"
        );
        assert_eq!(
            text(paragraph(vec![
                quote(),
                plain(" "),
                quote(),
                plain(" both")
            ])),
            "both"
        );
        assert_eq!(
            text(paragraph(vec![plain("one "), quote(), plain(" two")])),
            "one two"
        );
        assert_eq!(
            text(paragraph(vec![plain("one"), quote(), plain(" two")])),
            "one two"
        );
        // The text on the next line, and a link inside other nodes.
        assert_eq!(
            text(serde_json::json!([
                {"type": "PARAGRAPH", "value": [link(Q, serde_json::json!([]))]},
                {"type": "PARAGRAPH", "value": [plain("next")]},
                {"type": "QUOTE", "value": [{"type": "PARAGRAPH", "value": [
                    {"type": "BOLD", "value": [quote(), plain(" bold")]}]}]},
            ])),
            "next\nbold"
        );
        assert_eq!(text(paragraph(vec![quote()])), "");
        // A line that ends with the link stays a line.
        assert_eq!(
            text(serde_json::json!([
                {"type": "PARAGRAPH", "value": [plain("first "), quote()]},
                {"type": "PARAGRAPH", "value": [plain("second")]},
            ])),
            "first \nsecond"
        );
        // A visible label, another address, `msg=` in a path.
        for (src, label, want) in [
            (Q, "see", "see it"),
            ("https://e.org/x", " ", "https://e.org/x it"),
            ("https://e.org/msg=abc", " ", "https://e.org/msg=abc it"),
        ] {
            let md = paragraph(vec![
                link(src, serde_json::json!([plain(label)])),
                plain(" it"),
            ]);
            assert_eq!(text(md), want);
        }
    }

    /// Quote links count as written: a wall of them is not walked past what
    /// the prefix would have read with them.
    #[test]
    fn preview_text_stops_where_the_prefix_does() {
        let src = "https://chat.example.com/channel/x?msg=abc";
        let wall: Vec<Value> = (0..1_000)
            .map(|_| {
                serde_json::json!({"type": "LINK", "value": {
                    "src": plain(src), "label": [plain(" ")]}})
            })
            .collect();
        let root: Root = serde_json::from_value(paragraph(wall)).unwrap();
        let mut out = String::new();
        let mut o = TextOut {
            no_quotes: true,
            ..TextOut::first(&mut out, 10 * src.len())
        };
        write_root(&root, &mut o);
        // The paragraph, ten links and their labels.
        assert_eq!(o.visited, 21);
        assert_eq!(out, "");
    }

    /// The walk stops when the prefix is written: a long tree is not read
    /// to its end.
    #[test]
    fn plain_text_prefix_stops_early() {
        let wide: Vec<Value> = (0..10_000)
            .map(|i| serde_json::json!({"type": "BOLD", "value": [plain(&format!("w{i} "))]}))
            .collect();
        let root: Root = serde_json::from_value(serde_json::json!([
            {"type": "PARAGRAPH", "value": wide},
            {"type": "PARAGRAPH", "value": [plain("tail")]},
        ]))
        .unwrap();
        let mut out = String::new();
        let mut o = TextOut::first(&mut out, 20);
        write_root(&root, &mut o);
        assert!(o.visited < 20, "{}", o.visited);
        assert_eq!(out, "w0 w1 w2 w3 w4 w5 w6");
        let mut all = String::new();
        let mut o = TextOut::all(&mut all);
        write_root(&root, &mut o);
        assert_eq!(o.visited, 20_003);
    }

    /// A link's or an image's address stands behind its label unless the
    /// label is that address; the other plain texts stay as they were.
    #[test]
    fn plain_text_names_targets() {
        let link = |label: &str, src: &str| {
            serde_json::json!({"type": "LINK", "value": {
                "src": {"type": "PLAIN_TEXT", "value": src},
                "label": [{"type": "PLAIN_TEXT", "value": label}]}})
        };
        let text = |inline: Value| {
            let root: Root = serde_json::from_value(paragraph(vec![inline])).unwrap();
            let plain = to_plain_text_prefix(&root, 4096);
            assert_eq!(plain, to_plain_text(&root));
            (to_plain_text_prefix_with_targets(&root, 4096), plain)
        };
        for (label, src, shown) in [
            (
                "https://bank.example/login",
                "https://other.example/login",
                "https://bank.example/login (https://other.example/login)",
            ),
            ("docs", "https://a.example", "docs (https://a.example)"),
            (
                "https://a.example",
                "https://a.example",
                "https://a.example",
            ),
            ("a.example", "//a.example", "a.example"),
            ("a.example", "https://a.example", "a.example"),
            (
                "http://a.example",
                "https://a.example",
                "http://a.example (https://a.example)",
            ),
            ("me@a.example", "mailto:me@a.example", "me@a.example"),
        ] {
            let (with, plain) = text(link(label, src));
            assert_eq!(with, shown);
            assert_eq!(plain, label, "the other texts name no target");
        }
        assert_eq!(text(link(" ", "https://a.example")).0, "https://a.example");
        let mut image = link("a cat", "https://a.example/x.png");
        image["type"] = "IMAGE".into();
        let (with, plain) = text(image);
        assert_eq!(with, "a cat (https://a.example/x.png)");
        assert_eq!(plain, "a cat");
        let mut blank = link("", "https://a.example/x.png");
        blank["type"] = "IMAGE".into();
        let (with, plain) = text(blank);
        assert_eq!(with.trim(), "(https://a.example/x.png)");
        assert_eq!(plain, "");
        // The walk ends where the text does, also inside an address.
        let root: Root =
            serde_json::from_value(paragraph(vec![link("docs", "https://a.example")])).unwrap();
        assert_eq!(to_plain_text_prefix_with_targets(&root, 9), "docs (htt");
    }
}
