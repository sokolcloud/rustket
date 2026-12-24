//! Client-side parser for UIKit `mrkdwn` text objects (docs/uikit.md §2.1):
//! the server never sends an `md` tree for block text, so the text is turned
//! into the `@rocket.chat/message-parser` AST here and rendered by the shared
//! message renderer. A practical subset of the grammar: one paragraph per
//! line, fenced code, `>` quotes, `-`/`*`/`1.` lists, `*bold*`/`**bold**`,
//! `_italic_`/`__italic__`, `~strike~`/`~~strike~~`, `` `code` ``,
//! `[label](url)`, `<url|label>`, bare URLs, `:emoji:`, `@user` and
//! `#channel`.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use rocketchat::models::md::{
    Block, CodeLine, Emoji, Inline, LinkValue, ListItem, OneOrMany, Plain,
};

use crate::room::render::find_links;

/// Deepest nesting of inline formatting.
const MAX_DEPTH: usize = 6;
/// Longest text parsed where the reader has no way to ask for more (views;
/// this only bounds the work per text object); the rest is dropped.
pub const MAX_LEN: usize = 20_000;

fn plain(s: &str) -> Plain {
    Plain {
        value: s.to_owned(),
    }
}

/// Parsed texts kept; the oldest go first.
const CACHE_CAPACITY: usize = 1024;
/// What the kept texts and trees may hold ([`Cached::bytes`]), as in
/// [`super::cache`]; the oldest go first, the newest always stays.
const CACHE_BYTES: usize = 16 * 1024 * 1024;

/// A parsed text.
struct Cached {
    text: String,
    blocks: Rc<Vec<Block>>,
    /// The text and what its tree allocates.
    bytes: usize,
}

/// By the hash of the text, in insertion order, with the running total of
/// the entries' bytes.
#[derive(Default)]
struct Cache {
    entries: HashMap<u64, Cached>,
    order: VecDeque<u64>,
    bytes: usize,
}

impl Cache {
    fn get(&self, key: u64, text: &str) -> Option<Rc<Vec<Block>>> {
        let e = self.entries.get(&key)?;
        (e.text == text).then(|| e.blocks.clone())
    }

    fn insert(&mut self, key: u64, text: &str, blocks: Rc<Vec<Block>>) {
        let bytes =
            size_of::<Cached>() + text.len() + blocks.iter().map(block_bytes).sum::<usize>();
        self.bytes += bytes;
        let e = Cached {
            text: text.to_owned(),
            blocks,
            bytes,
        };
        match self.entries.insert(key, e) {
            // Another text with this hash: its place in the order stays.
            Some(old) => self.bytes -= old.bytes,
            None => self.order.push_back(key),
        }
        while self.entries.len() > CACHE_CAPACITY
            || (self.bytes > CACHE_BYTES && self.entries.len() > 1)
        {
            let Some(old) = self.order.pop_front() else {
                break;
            };
            if let Some(e) = self.entries.remove(&old) {
                self.bytes -= e.bytes;
            }
        }
    }
}

/// What a block [`parse`] makes takes in memory: every node and its texts.
fn block_bytes(b: &Block) -> usize {
    let items = |v: &[ListItem]| {
        v.iter()
            .map(|i| size_of::<ListItem>() + inline_bytes(&i.value))
            .sum::<usize>()
    };
    size_of::<Block>()
        + match b {
            Block::Paragraph { value } => inline_bytes(value),
            Block::Quote { value } => value.iter().map(block_bytes).sum(),
            Block::UnorderedList { value } | Block::OrderedList { value } => items(value),
            Block::Code { language, value } => {
                language.as_ref().map_or(0, String::len)
                    + value
                        .iter()
                        .map(|l| size_of::<CodeLine>() + l.value.value.len())
                        .sum::<usize>()
            }
            _ => 0,
        }
}

fn inline_bytes(v: &[Inline]) -> usize {
    v.iter()
        .map(|i| {
            size_of::<Inline>()
                + match i {
                    Inline::PlainText { value } => value.len(),
                    Inline::Bold { value }
                    | Inline::Italic { value }
                    | Inline::Strike { value } => inline_bytes(value),
                    Inline::InlineCode { value }
                    | Inline::MentionUser { value }
                    | Inline::MentionChannel { value } => value.value.len(),
                    Inline::Link { value } => {
                        value.src.value.len() + inline_bytes(value.label.as_slice())
                    }
                    Inline::Emoji(e) => {
                        e.value.as_ref().map_or(0, |v| v.value.len())
                            + e.short_code.as_ref().map_or(0, String::len)
                    }
                    _ => 0,
                }
        })
        .sum()
}

thread_local! {
    static CACHE: RefCell<Cache> = RefCell::new(Cache::default());
}

/// The first `max` characters of `text`, without a link, a mention or a
/// channel that does not end among them: half of it would lead elsewhere.
fn whole_part(text: &str, max: usize) -> &str {
    let start = crate::room::render::char_prefix(text, max);
    if start.len() == text.len() {
        return text;
    }
    let start = without_open_code(start, &text[start.len()..]);
    let word = start
        .char_indices()
        .rfind(|(_, c)| c.is_whitespace())
        .map_or(0, |(i, c)| i + c.len_utf8());
    let tail = &start[word..];
    let start = if tail.contains("](") || tail.contains('<') || !find_links(tail).is_empty() {
        &start[..word]
    } else {
        start
    };
    // A name may go on where the text is cut.
    let start = match start.trim_end_matches(is_name_char) {
        s if s.ends_with(['@', '#']) => &s[..s.len() - 1],
        _ => start,
    };
    // `<url|a label` cut in the label.
    match start.rfind('<') {
        Some(at) if start[at..].contains('|') && !start[at..].contains(['>', '\n']) => &start[..at],
        _ => start,
    }
}

/// `start` before a code span that is only closed in `rest`, what follows
/// where the text is cut: without its end it would be read as text.
fn without_open_code<'a>(start: &'a str, rest: &str) -> &'a str {
    let line = start.rfind('\n').map_or(0, |i| i + 1);
    let last = &start[line..];
    let closed_later = rest.split('\n').next().is_some_and(|r| r.contains('`'));
    match last.rfind('`') {
        Some(at)
            if closed_later
                && last.matches('`').count() % 2 == 1
                && !last.trim_start().starts_with("```") =>
        {
            &start[..line + at]
        }
        _ => start,
    }
}

/// [`parse`] of the start of `text`, about `max` characters, and whether that
/// was all of it.
pub fn parse_upto(text: &str, max: usize) -> (Rc<Vec<Block>>, bool) {
    let part = whole_part(text, max);
    (parse_cached(part), part.len() == text.len())
}

/// [`parse`] through a per-thread cache: views re-render often and block
/// texts rarely change.
fn parse_cached(text: &str) -> Rc<Vec<Block>> {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    let key = h.finish();
    CACHE.with(|c| {
        if let Some(b) = c.borrow().get(key, text) {
            return b;
        }
        let parsed = Rc::new(parse(text));
        c.borrow_mut().insert(key, text, parsed.clone());
        parsed
    })
}

/// Parses `text` into `md` blocks.
pub fn parse(text: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("```") {
            let language = Some(rest.trim().to_owned()).filter(|l| !l.is_empty());
            let mut code = Vec::new();
            for l in lines.by_ref() {
                if l.trim_start().starts_with("```") {
                    break;
                }
                code.push(CodeLine { value: plain(l) });
            }
            out.push(Block::Code {
                language,
                value: code,
            });
        } else if let Some(q) = quote_line(line) {
            let mut value = vec![paragraph(q)];
            while let Some(q) = lines.peek().and_then(|l| quote_line(l)) {
                value.push(paragraph(q));
                lines.next();
            }
            out.push(Block::Quote { value });
        } else if let Some(item) = bullet(line) {
            let mut value = vec![list_item(item, None)];
            while let Some(item) = lines.peek().and_then(|l| bullet(l)) {
                value.push(list_item(item, None));
                lines.next();
            }
            out.push(Block::UnorderedList { value });
        } else if let Some((n, item)) = numbered(line) {
            let mut value = vec![list_item(item, Some(n))];
            while let Some((n, item)) = lines.peek().and_then(|l| numbered(l)) {
                value.push(list_item(item, Some(n)));
                lines.next();
            }
            out.push(Block::OrderedList { value });
        } else if line.trim().is_empty() {
            out.push(Block::LineBreak);
        } else {
            out.push(paragraph(line));
        }
    }
    // A trailing break renders as an empty line.
    while matches!(out.last(), Some(Block::LineBreak)) {
        out.pop();
    }
    out
}

fn quote_line(line: &str) -> Option<&str> {
    let rest = line.strip_prefix('>')?;
    Some(rest.strip_prefix(' ').unwrap_or(rest))
}

fn bullet(line: &str) -> Option<&str> {
    line.strip_prefix("- ").or_else(|| line.strip_prefix("* "))
}

fn numbered(line: &str) -> Option<(u64, &str)> {
    let dot = line.find(". ")?;
    let n = line[..dot].parse().ok().filter(|_| dot <= 9)?;
    Some((n, &line[dot + 2..]))
}

fn list_item(text: &str, number: Option<u64>) -> ListItem {
    ListItem {
        value: inlines(text, 0),
        number,
    }
}

fn paragraph(text: &str) -> Block {
    Block::Paragraph {
        value: inlines(text, 0),
    }
}

/// Memo of one `inlines` pass that keeps the scan linear: a failed search
/// for a closing delimiter (or for the next `pattern`) fails for every later
/// start as well, and a found position stays valid while it lies ahead.
#[derive(Default)]
struct Memo {
    /// Per delimiter: the smallest start whose closing search failed.
    failed: Vec<(&'static str, usize)>,
    /// Per pattern: (search start, first match at or after it).
    next: Vec<(&'static str, usize, Option<usize>)>,
    /// Position of a `](` whose link source was rejected.
    bad_src: Option<usize>,
}

impl Memo {
    /// Byte index of the first `pat` in `text` at or after `from`.
    fn find(&mut self, text: &str, pat: &'static str, from: usize) -> Option<usize> {
        if let Some((_, start, hit)) = self.next.iter().find(|(p, ..)| *p == pat)
            && from >= *start
            && hit.is_none_or(|h| h >= from)
        {
            return *hit;
        }
        let hit = text.get(from..)?.find(pat).map(|o| from + o);
        self.next.retain(|(p, ..)| *p != pat);
        self.next.push((pat, from, hit));
        hit
    }

    /// Byte index of the closing `delim` for an opening one ending at `from`:
    /// non-empty content on one line that does not start or end with a space;
    /// `_` must not be followed by a word character. Whether a candidate
    /// closes depends only on its position, so a failed search from `from`
    /// fails from any later start too.
    fn closing(&mut self, text: &str, from: usize, delim: &'static str) -> Option<usize> {
        let rest = &text[from..];
        if rest.starts_with(char::is_whitespace) || rest.starts_with(delim) {
            return None;
        }
        if self.failed.iter().any(|(d, at)| *d == delim && from >= *at) {
            return None;
        }
        let mut search = 0;
        while let Some(off) = rest[search..].find(delim) {
            let at = search + off;
            let end = from + at;
            let before_ok = at > 0 && !rest[..at].ends_with(char::is_whitespace);
            let after = &text[end + delim.len()..];
            let after_ok = !delim.starts_with('_') || !after.starts_with(char::is_alphanumeric);
            let doubled = delim.len() == 1 && after.starts_with(delim);
            if before_ok && after_ok && !doubled {
                return Some(end);
            }
            search = at + delim.len();
        }
        self.failed.retain(|(d, _)| *d != delim);
        self.failed.push((delim, from));
        None
    }
}

fn is_name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '.')
}

/// Plain text with bare URLs turned into links.
fn push_plain(out: &mut Vec<Inline>, text: &str) {
    let mut at = 0;
    for (s, e) in find_links(text) {
        if s > at {
            out.push(Inline::PlainText {
                value: text[at..s].to_owned(),
            });
        }
        let url = &text[s..e];
        out.push(link(
            url,
            vec![Inline::PlainText {
                value: url.to_owned(),
            }],
        ));
        at = e;
    }
    if at < text.len() {
        out.push(Inline::PlainText {
            value: text[at..].to_owned(),
        });
    }
}

fn link(src: &str, label: Vec<Inline>) -> Inline {
    let src = if src.starts_with("www.") {
        format!("https://{src}")
    } else {
        src.to_owned()
    };
    Inline::Link {
        value: LinkValue {
            src: plain(&src),
            label: OneOrMany::Many(label),
        },
    }
}

/// Inline nodes of one line.
fn inlines(text: &str, depth: usize) -> Vec<Inline> {
    let mut out = Vec::new();
    if depth > MAX_DEPTH {
        push_plain(&mut out, text);
        return out;
    }
    let mut memo = Memo::default();
    let mut plain_from = 0;
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        let prev = text[..i].chars().next_back();
        let prev_word = prev.is_some_and(char::is_alphanumeric);
        let mut matched: Option<(usize, Inline)> = None;
        if let Some(after) = rest.strip_prefix('`') {
            if let Some(len) = memo
                .find(text, "`", i + 1)
                .map(|at| at - i - 1)
                .filter(|l| *l > 0)
            {
                matched = Some((
                    len + 2,
                    Inline::InlineCode {
                        value: plain(&after[..len]),
                    },
                ));
            }
        } else if rest.starts_with('[') {
            if let Some(mid) = memo.find(text, "](", i).map(|at| at - i)
                && memo.bad_src != Some(i + mid)
                && let Some(close) = memo.find(text, ")", i + mid + 2).map(|at| at - i - mid - 2)
            {
                let label = &rest[1..mid];
                let src = &rest[mid + 2..mid + 2 + close];
                // Every later `[` before this `](` gets the same source.
                if src.is_empty() || src.contains(char::is_whitespace) {
                    memo.bad_src = Some(i + mid);
                } else {
                    let label = if label.trim().is_empty() {
                        vec![Inline::PlainText {
                            value: src.to_owned(),
                        }]
                    } else {
                        inlines(label, depth + 1)
                    };
                    matched = Some((mid + 3 + close, link(src, label)));
                }
            }
        } else if rest.starts_with('<') {
            // Only the last `<` before a `>` can open a link, so each
            // candidate's content is looked at once.
            if let Some(close) = memo.find(text, ">", i).map(|at| at - i)
                && memo
                    .find(text, "<", i + 1)
                    .is_none_or(|next| next > i + close)
            {
                let inner = &rest[1..close];
                let (src, label) = inner.split_once('|').unwrap_or((inner, inner));
                if !src.is_empty()
                    && !src.contains(char::is_whitespace)
                    && (src.contains("://") || src.starts_with("mailto:"))
                {
                    let label = vec![Inline::PlainText {
                        value: label.to_owned(),
                    }];
                    matched = Some((close + 1, link(src, label)));
                }
            }
        } else if rest.starts_with(':') && !prev_word {
            let body = &rest[1..];
            if let Some(end) = memo.find(text, ":", i + 1).map(|at| at - i - 1)
                && end > 0
                && end <= 64
                && body[..end]
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '+'))
            {
                let code = &body[..end];
                matched = Some((
                    end + 2,
                    Inline::Emoji(Emoji {
                        value: Some(plain(code)),
                        short_code: Some(code.to_owned()),
                        unicode: None,
                    }),
                ));
            }
        } else if (rest.starts_with('@') || rest.starts_with('#'))
            && !prev.is_some_and(|c| c.is_alphanumeric() || c == '@' || c == '#')
        {
            let name: String = rest[1..].chars().take_while(|c| is_name_char(*c)).collect();
            let name = name.trim_end_matches('.');
            if !name.is_empty() {
                let node = if rest.starts_with('@') {
                    Inline::MentionUser { value: plain(name) }
                } else {
                    Inline::MentionChannel { value: plain(name) }
                };
                matched = Some((name.len() + 1, node));
            }
        } else if !prev_word {
            for delim in ["**", "__", "~~", "*", "_", "~"] {
                if !rest.starts_with(delim) {
                    continue;
                }
                if let Some(end) = memo.closing(text, i + delim.len(), delim) {
                    let inner = inlines(&text[i + delim.len()..end], depth + 1);
                    let node = match delim.as_bytes()[0] {
                        b'*' => Inline::Bold { value: inner },
                        b'_' => Inline::Italic { value: inner },
                        _ => Inline::Strike { value: inner },
                    };
                    matched = Some((end + delim.len() - i, node));
                }
                break;
            }
        }
        match matched {
            Some((len, node)) => {
                if plain_from < i {
                    push_plain(&mut out, &text[plain_from..i]);
                }
                out.push(node);
                i += len;
                plain_from = i;
            }
            None => i += rest.chars().next().map_or(1, char::len_utf8),
        }
    }
    if plain_from < text.len() {
        push_plain(&mut out, &text[plain_from..]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(v: &[Inline]) -> Vec<String> {
        v.iter()
            .map(|i| {
                let mut s = String::new();
                i.plain_text(&mut s);
                s
            })
            .collect()
    }

    fn para(b: &Block) -> &[Inline] {
        match b {
            Block::Paragraph { value } => value,
            other => panic!("paragraph expected, got {other:?}"),
        }
    }

    #[test]
    fn inline_formatting() {
        let blocks = parse("*Bold* section with `code` and :smile: _it_ ~gone~");
        let p = para(&blocks[0]);
        assert!(matches!(&p[0], Inline::Bold { value } if texts(value) == ["Bold"]));
        assert!(matches!(&p[2], Inline::InlineCode { value } if value.value == "code"));
        assert!(
            p.iter()
                .any(|i| matches!(i, Inline::Emoji(e) if e.short_code.as_deref() == Some("smile")))
        );
        assert!(p.iter().any(|i| matches!(i, Inline::Italic { .. })));
        assert!(p.iter().any(|i| matches!(i, Inline::Strike { .. })));
    }

    #[test]
    fn no_formatting_inside_words_or_with_spaces() {
        let p = parse("snake_case_name and * not bold * 2*3*4");
        assert!(
            para(&p[0])
                .iter()
                .all(|i| matches!(i, Inline::PlainText { .. }))
        );
    }

    #[test]
    fn links_mentions_and_urls() {
        let p = parse(
            "see <https://a.example|A>, [B](https://b.example) or https://c.example @bob #dev",
        );
        let p = para(&p[0]);
        let links: Vec<String> = p
            .iter()
            .filter_map(|i| match i {
                Inline::Link { value } => Some(value.src.value.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            links,
            [
                "https://a.example",
                "https://b.example",
                "https://c.example"
            ]
        );
        assert!(
            p.iter()
                .any(|i| matches!(i, Inline::MentionUser { value } if value.value == "bob"))
        );
        assert!(
            p.iter()
                .any(|i| matches!(i, Inline::MentionChannel { value } if value.value == "dev"))
        );
        // An e-mail address is not a mention.
        let p = parse("mail a@b.example");
        assert!(
            !para(&p[0])
                .iter()
                .any(|i| matches!(i, Inline::MentionUser { .. }))
        );
    }

    #[test]
    fn blocks() {
        let b =
            parse("line one\n\n> quoted\n> more\n- a\n- b\n1. x\n```rust\nlet a = 1;\n```\nend\n");
        assert!(matches!(b[0], Block::Paragraph { .. }));
        assert!(matches!(b[1], Block::LineBreak));
        assert!(matches!(&b[2], Block::Quote { value } if value.len() == 2));
        assert!(matches!(&b[3], Block::UnorderedList { value } if value.len() == 2));
        assert!(matches!(&b[4], Block::OrderedList { value } if value[0].number == Some(1)));
        assert!(
            matches!(&b[5], Block::Code { language, value } if language.as_deref() == Some("rust") && value.len() == 1)
        );
        assert!(matches!(b[6], Block::Paragraph { .. }));
        assert_eq!(b.len(), 7);
    }

    #[test]
    fn hostile_input_parses_quickly() {
        // Each of these was quadratic: every opener searched the whole rest.
        for s in [
            "*a ".repeat(6666),
            " _a".repeat(6666),
            "[".repeat(20_000),
            "<".repeat(20_000),
            "`a ".repeat(6666),
            ":a ".repeat(6666),
            "~~a ".repeat(5000),
            "[a](".repeat(5000),
            "<".repeat(19_990) + "a b>",
            "<".repeat(19_990) + "a|b>",
            "[".repeat(10_000) + "](" + &"a".repeat(9_990) + " )",
            "[".repeat(10_000) + "](" + &"a ".repeat(4_990) + ")",
        ] {
            let started = std::time::Instant::now();
            let b = parse(&s);
            assert_eq!(b.len(), 1);
            // A linear parse takes about 10 ms in a debug build; this catches a quadratic one.
            assert!(
                started.elapsed() < std::time::Duration::from_secs(1),
                "{:?} took {:?}",
                &s[..8],
                started.elapsed()
            );
        }
    }

    #[test]
    fn memo_keeps_results() {
        let p = parse("`a` and `b`, [x](https://x.example) [y](https://y.example) :a: :b:");
        let p = para(&p[0]);
        let codes = p
            .iter()
            .filter(|i| matches!(i, Inline::InlineCode { .. }))
            .count();
        let links = p
            .iter()
            .filter(|i| matches!(i, Inline::Link { .. }))
            .count();
        let emoji = p.iter().filter(|i| matches!(i, Inline::Emoji(_))).count();
        assert_eq!((codes, links, emoji), (2, 2, 2));
        let p = parse("*a *b* c*");
        assert!(matches!(&para(&p[0])[0], Inline::Bold { .. }));
    }

    /// Wherever a text is cut, its links, mentions and channels lead where the
    /// whole text's do.
    #[test]
    fn a_cut_text_has_no_half_links() {
        let url = "https://a.example/browse/ABC-1234?tab=history";
        let text = format!("see [AB 1](<x>) [A B]({url}), <{url}|A B> or {url} and {url}");
        for max in 0..=text.chars().count() {
            let (blocks, whole) = parse_upto(&text, max);
            assert_eq!(whole, max == text.chars().count());
            for i in blocks.first().map(para).unwrap_or_default() {
                if let Inline::Link { value } = i {
                    assert!(
                        [url, "<x>"].contains(&value.src.value.as_str()),
                        "{max}: {i:?}"
                    );
                }
            }
        }
        let text = "hi @bob.smith, (#dev-ops) and *@bob.smith* or @bob.smith";
        for max in 0..=text.chars().count() {
            for i in parse_upto(text, max)
                .0
                .first()
                .map(para)
                .unwrap_or_default()
            {
                let inner = match i {
                    Inline::Bold { value } => value,
                    i => std::slice::from_ref(i),
                };
                for i in inner {
                    match i {
                        Inline::MentionUser { value } => assert_eq!(value.value, "bob.smith"),
                        Inline::MentionChannel { value } => assert_eq!(value.value, "dev-ops"),
                        _ => {}
                    }
                }
            }
        }
        // What stands in code stays there; a lone backtick opens none.
        let text = "@al `x @bob.smith #dev-ops https://a.example/x y` `z` it`s";
        for max in 0..=text.chars().count() {
            let (blocks, _) = parse_upto(text, max);
            for i in blocks.first().map(para).unwrap_or_default() {
                match i {
                    Inline::MentionUser { value } => assert_eq!(value.value, "al", "{max}"),
                    Inline::MentionChannel { .. } | Inline::Link { .. } => {
                        panic!("{max}: {i:?}")
                    }
                    _ => {}
                }
            }
        }
        assert_eq!(whole_part("it`s @al and more", 12), "it`s @al and");
        // A long word that is no link is cut where it has to be.
        let (blocks, whole) = parse_upto(&"x".repeat(50), 20);
        assert_eq!(
            (texts(para(&blocks[0])), whole),
            (vec!["x".repeat(20)], false)
        );
    }

    /// The cache counts texts and trees in bytes; the oldest go first.
    #[test]
    fn the_text_cache_has_a_byte_limit() {
        // Ten thousand one-character lines: a tree far larger than the text.
        let text = |n: usize| format!("{n}\n{}", "x\n".repeat(9_000));
        parse_cached("first");
        for n in 0..CACHE_CAPACITY / 4 {
            parse_cached(&text(n));
        }
        CACHE.with(|c| {
            let c = c.borrow();
            assert!(c.bytes <= CACHE_BYTES, "{}", c.bytes);
            assert!(c.entries.len() > 1 && c.entries.len() < CACHE_CAPACITY / 4);
            assert_eq!(c.bytes, c.entries.values().map(|e| e.bytes).sum::<usize>());
            assert_eq!(c.order.len(), c.entries.len());
            let one = c.entries.values().next().map_or(0, |e| e.bytes);
            assert!(one > 9_000 * size_of::<Block>(), "{one}");
        });
        // The newest is still served from it, and gives what `parse` gives.
        let last = text(CACHE_CAPACITY / 4 - 1);
        assert!(Rc::ptr_eq(&parse_cached(&last), &parse_cached(&last)));
        assert_eq!(*parse_cached(&last), parse(&last));
    }

    #[test]
    fn deep_nesting_is_bounded() {
        let s = "*_~".repeat(50) + "x" + &"~_*".repeat(50);
        let b = parse(&s);
        assert_eq!(b.len(), 1);
    }
}
