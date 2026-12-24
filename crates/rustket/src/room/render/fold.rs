//! Folding of long message bodies and big code blocks: thresholds and the
//! rendered-height estimate; and the row budget that bounds what one row lays
//! out, in characters: its text, and a fixed number of them for each widget.
//! The toggles live in [`super::RenderState`] (`expanded`, a level per
//! message and part), keyed by message id and [`EXPAND_BODY`], another part
//! key ([`EXPAND_REST`], [`EXPAND_PREVIEWS`], [`expand_attachment`]) or the code block's index in document order
//! (blocks in hidden spoilers count too).

use std::collections::HashMap;

use rocketchat::models::Message;
use rocketchat::models::md::{Block, Inline};

/// Code blocks with more lines than this fold.
pub const CODE_FOLD_MIN: usize = 15;
/// Lines a folded code block keeps.
pub const CODE_FOLD_KEEP: usize = 10;
/// Bodies estimated taller than this many lines fold.
pub const BODY_FOLD_MIN_LINES: usize = 24;
/// Height of a folded body's text part (about 16 lines).
pub const BODY_FOLD_HEIGHT: f32 = 320.0;
/// Estimated lines a folded body renders before the clip: whole blocks
/// up to about this many, so that a column of many short paragraphs is not
/// squeezed into [`BODY_FOLD_HEIGHT`] (its spacing alone would fill it).
pub const BODY_FOLD_KEEP_LINES: usize = 14;
/// `expanded` key of the body itself (code blocks count from 0).
pub const EXPAND_BODY: usize = usize::MAX;
/// `expanded` key of the row's parts the budget left hidden.
pub const EXPAND_REST: usize = usize::MAX - 1;
/// `expanded` key of the link previews.
pub const EXPAND_PREVIEWS: usize = usize::MAX - 2;
/// Characters per wrapped line in the estimate.
const CHARS_PER_LINE: usize = 90;

/// `expanded` key of the top-level attachment `i`.
pub const fn expand_attachment(i: usize) -> usize {
    usize::MAX - 3 - i
}

/// Characters one row lays out while nothing in it is expanded, shared in
/// order by the body, each attachment and the link previews.
pub const ROW_FOLDED_CHARS: usize = 16_384;
/// Items of a list, tasks or blocks of a quote that a body folded by its
/// height builds: more than the clip shows, and few enough to leave the
/// budget to the attachments.
pub const FOLDED_ITEMS: usize = 100;
/// What a block, a list item, a task or an attachment's field takes from the
/// budget besides its text: about 400 of them in a folded row.
pub const BLOCK_COST: usize = 40;
/// What a table cell takes besides its text.
pub const CELL_COST: usize = 4;
/// What the card of a file, a quote or an integration takes besides its
/// texts: it is built of a dozen widgets. About 230 in a folded row, which lay
/// out no slower than its text or a table; 40 alerts of a bot fit whole.
pub const CARD_COST: usize = 70;
/// What a picture takes, its card included, besides its name: with a name of
/// 32 characters 512 in all, 32 pictures in a folded row.
pub const PICTURE_COST: usize = 480;
/// Characters each "Show more" adds to its part.
pub const EXPAND_STEP: usize = 65_536;
/// While folded: characters of a table cell.
pub const TABLE_CELL_CHARS: usize = 1_024;
/// While folded: rows of a table.
pub const TABLE_ROWS: usize = 50;
/// While folded: columns of a table.
pub const TABLE_COLUMNS: usize = 50;
/// While folded: characters of a code line.
pub const CODE_LINE_CHARS: usize = 1_024;
/// While folded: characters of a KaTeX source.
pub const KATEX_CHARS: usize = 4_096;

/// What one part of a row shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    /// At most this many characters (the renderer cuts past them).
    Upto(usize),
    /// Behind the row's one "Show more" line ([`EXPAND_REST`]).
    Hidden,
}

/// What a part of a row laid out: characters, and whether the budget or a
/// folded clip cut something.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Spent {
    pub used: usize,
    pub cut: bool,
}

/// A part of a row for [`plan`]: its characters and expand level.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Part {
    pub chars: usize,
    pub level: u32,
}

/// What a part expanded `level` times shows when `pool` of the row's shared
/// characters are left (`hidden`: a part before it was hidden): what is left
/// plus its own steps. A part at level 0 after the shared characters ran
/// out is hidden, and so is every one after it.
pub fn visible(pool: usize, hidden: bool, level: u32) -> Shown {
    if level == 0 && (pool == 0 || hidden) {
        Shown::Hidden
    } else {
        Shown::Upto(pool.saturating_add(step(level)))
    }
}

/// The row text budget, part after part ([`visible`]): the renderer asks
/// [`Budget::next`] before a part and reports what it laid out with
/// [`Budget::spend`].
#[derive(Debug, Clone)]
pub struct Budget {
    pool: usize,
    hidden: bool,
    /// The characters the part's own "Show more" steps gave it.
    own: usize,
}

fn step(level: u32) -> usize {
    (level as usize).saturating_mul(EXPAND_STEP)
}

impl Budget {
    /// A row whose hidden rest was expanded `rest` times.
    pub fn new(rest: u32) -> Self {
        Self {
            pool: ROW_FOLDED_CHARS.saturating_add(step(rest)),
            hidden: false,
            own: 0,
        }
    }

    /// What the next part, expanded `level` times, shows ([`visible`]).
    pub fn next(&mut self, level: u32) -> Shown {
        let shown = visible(self.pool, self.hidden, level);
        self.hidden |= shown == Shown::Hidden;
        self.own = step(level);
        shown
    }

    /// The part laid out `used` characters: they come from its own steps
    /// first, so expanding a part never takes from those after it.
    pub fn spend(&mut self, used: usize) {
        self.pool -= used.saturating_sub(self.own).min(self.pool);
    }

    /// What is left is too little for the next part: it is hidden, and so is
    /// every one after it that was not expanded.
    pub fn hide(&mut self) {
        self.pool = 0;
        self.hidden = true;
    }

    /// Whether a part was hidden.
    pub fn hidden(&self) -> bool {
        self.hidden
    }
}

/// What each part shows when the parts have `chars` characters each and the
/// hidden rest was expanded `rest` times: [`Budget`] run over them.
#[cfg(test)]
pub fn plan(parts: &[Part], rest: u32) -> Vec<Shown> {
    let mut b = Budget::new(rest);
    parts
        .iter()
        .map(|p| {
            let shown = b.next(p.level);
            if let Shown::Upto(n) = shown {
                b.spend(p.chars.min(n));
            }
            shown
        })
        .collect()
}

/// Characters [`plan`] lets `parts` lay out in all.
#[cfg(test)]
pub fn shown_chars(parts: &[Part], rest: u32) -> usize {
    parts
        .iter()
        .zip(plan(parts, rest))
        .map(|(p, s)| match s {
            Shown::Upto(n) => p.chars.min(n),
            Shown::Hidden => 0,
        })
        .sum()
}

/// Whether a code block of `lines` lines folds.
pub fn code_folds(lines: usize) -> bool {
    lines > CODE_FOLD_MIN
}

/// Lines a code block shows folded (its lines plus the footer row).
fn folded_code_lines(lines: usize) -> usize {
    if code_folds(lines) {
        CODE_FOLD_KEEP + 1
    } else {
        lines
    }
}

/// Estimated rendered height, in text lines, of the text part of `msg`
/// (big code blocks counted folded). `real_names`: mentions show real
/// names, which count instead of the usernames.
pub fn estimated_lines(msg: &Message, real_names: bool) -> usize {
    let names = Names::of(msg, real_names);
    match &msg.md {
        Some(root) if !root.is_empty() => root.iter().map(|b| block_lines(b, &names)).sum(),
        _ => text_lines(&msg.msg),
    }
}

/// Leading top-level blocks of `msg`'s `root` a folded body renders: whole
/// blocks until [`BODY_FOLD_KEEP_LINES`] is reached, at least one (the
/// clip and the budget cut a long last one).
pub fn folded_blocks(root: &[Block], msg: &Message, real_names: bool) -> usize {
    let names = Names::of(msg, real_names);
    let mut lines = 0;
    for (i, b) in root.iter().enumerate() {
        if lines >= BODY_FOLD_KEEP_LINES {
            return i.max(1);
        }
        lines += block_lines(b, &names);
    }
    root.len()
}

/// Whether the text part of `msg` folds.
pub fn body_folds(msg: &Message, real_names: bool) -> bool {
    estimated_lines(msg, real_names) > BODY_FOLD_MIN_LINES
}

/// Characters a mention's name shows at most ("…" included).
const MENTION_NAME_CHARS: usize = 65;

/// Shown names of mentioned users by username, when real names are shown:
/// only those the chip cuts, so that ordinary names count as before.
struct Names<'m>(Option<HashMap<&'m str, usize>>);

impl<'m> Names<'m> {
    fn of(msg: &'m Message, real_names: bool) -> Self {
        let has = |m: &&rocketchat::models::Mention| m.username.is_some() && m.name.is_some();
        Self(
            msg.mentions
                .as_deref()
                .filter(|l| real_names && !l.is_empty())
                .map(|list| {
                    let mut map = HashMap::new();
                    for m in list.iter().filter(has) {
                        if let (Some(u), Some(n)) = (m.username.as_deref(), m.name.as_deref())
                            && n.chars().nth(MENTION_NAME_CHARS - 1).is_some()
                        {
                            map.entry(u)
                                .or_insert_with(|| n.chars().take(MENTION_NAME_CHARS).count());
                        }
                    }
                    map
                }),
        )
    }

    /// Characters the shown names of the mentions in `v` add to their
    /// usernames.
    fn extra(&self, v: &[Inline]) -> usize {
        let Some(map) = &self.0 else {
            return 0;
        };
        let mut n = 0;
        let mut stack: Vec<&[Inline]> = vec![v];
        while let Some(list) = stack.pop() {
            for i in list {
                match i {
                    Inline::MentionUser { value } => {
                        if let Some(shown) = map.get(value.value.as_str()) {
                            n += shown.saturating_sub(value.value.chars().count());
                        }
                    }
                    Inline::Bold { value }
                    | Inline::Italic { value }
                    | Inline::Strike { value }
                    | Inline::Spoiler { value } => stack.push(value),
                    Inline::Link { value } => stack.push(value.label.as_slice()),
                    _ => {}
                }
            }
        }
        n
    }
}

fn text_lines(s: &str) -> usize {
    if s.trim().is_empty() {
        return 0;
    }
    s.split('\n')
        .map(|l| l.chars().count().div_ceil(CHARS_PER_LINE).max(1))
        .sum()
}

fn inline_lines(v: &[Inline], names: &Names<'_>) -> usize {
    let mut s = String::new();
    v.iter().for_each(|i| i.plain_text(&mut s));
    text_lines(&s).max(1) + names.extra(v) / CHARS_PER_LINE
}

fn inline_chars(v: &[Inline]) -> usize {
    let mut s = String::new();
    v.iter().for_each(|i| i.plain_text(&mut s));
    s.chars().count()
}

/// Lines of a table row: one, plus the text of its longest cell past what
/// a folded cell shows, wrapped.
fn row_lines(cells: &[rocketchat::models::md::TableCell]) -> usize {
    let longest = cells.iter().map(|c| inline_chars(&c.value)).max();
    1 + longest.unwrap_or(0).saturating_sub(TABLE_CELL_CHARS) / CHARS_PER_LINE
}

fn block_lines(b: &Block, names: &Names<'_>) -> usize {
    match b {
        Block::Paragraph { value }
        | Block::Heading { value, .. }
        | Block::ListItem { value, .. } => inline_lines(value, names),
        Block::BigEmoji { .. } => 2,
        // The language/copy header takes a line; a line past what a folded
        // block shows counts as wrapped.
        Block::Code { value, .. } => {
            let longest = value
                .iter()
                .map(|l| l.value.value.chars().count())
                .max()
                .unwrap_or(0);
            folded_code_lines(value.len())
                + 1
                + longest.saturating_sub(CODE_LINE_CHARS) / CHARS_PER_LINE
        }
        Block::Quote { value } | Block::Blockquote { value } | Block::SpoilerBlock { value } => {
            value.iter().map(|b| block_lines(b, names)).sum()
        }
        Block::UnorderedList { value } | Block::OrderedList { value } => {
            value.iter().map(|i| inline_lines(&i.value, names)).sum()
        }
        Block::Tasks { value } => value.iter().map(|t| inline_lines(&t.value, names)).sum(),
        Block::LineBreak | Block::HorizontalRule { .. } => 1,
        Block::Katex { value } => {
            value.lines().count().max(1)
                + value.chars().count().saturating_sub(KATEX_CHARS) / CHARS_PER_LINE
        }
        Block::Table { value, .. } => {
            row_lines(&value.header)
                + value
                    .rows
                    .iter()
                    .map(|r| row_lines(&r.value))
                    .sum::<usize>()
        }
        Block::Unknown(_) => {
            let mut s = String::new();
            b.plain_text(&mut s);
            text_lines(&s)
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn msg(md: serde_json::Value) -> Message {
        Message {
            id: "m1".into(),
            md: Some(serde_json::from_value(md).unwrap()),
            ..Message::default()
        }
    }

    fn para(s: &str) -> serde_json::Value {
        serde_json::json!({"type": "PARAGRAPH", "value": [{"type": "PLAIN_TEXT", "value": s}]})
    }

    fn code(lines: usize) -> serde_json::Value {
        let value: Vec<_> = (0..lines)
            .map(|i| {
                serde_json::json!({"type": "CODE_LINE", "value": {"type": "PLAIN_TEXT", "value": format!("line {i}")}})
            })
            .collect();
        serde_json::json!({"type": "CODE", "language": "rust", "value": value})
    }

    #[test]
    fn estimates() {
        assert_eq!(
            estimated_lines(&msg(serde_json::json!([para("a"), para("b")])), false),
            2
        );
        // 200 characters wrap to three lines.
        let long = "x".repeat(200);
        assert_eq!(
            estimated_lines(&msg(serde_json::json!([para(&long)])), false),
            3
        );
        // A 40-line block counts folded: 10 lines, the footer and the header.
        assert_eq!(
            estimated_lines(&msg(serde_json::json!([code(40)])), false),
            12
        );
        assert_eq!(
            estimated_lines(&msg(serde_json::json!([code(15)])), false),
            16
        );
        // Without `md`, the raw text lines (wrapped).
        let plain = Message {
            msg: format!("a\n```\nb\n```\n{long}"),
            ..Message::default()
        };
        assert_eq!(estimated_lines(&plain, false), 7);
        assert_eq!(estimated_lines(&Message::default(), false), 0);
    }

    #[test]
    fn thresholds() {
        assert!(!code_folds(15));
        assert!(code_folds(16));
        let rows = |n: usize| {
            msg(serde_json::Value::Array(
                (0..n).map(|_| para("p")).collect(),
            ))
        };
        assert!(!body_folds(&rows(BODY_FOLD_MIN_LINES), false));
        assert!(body_folds(&rows(BODY_FOLD_MIN_LINES + 1), false));
        // One big code block alone folds itself, not the body.
        assert!(!body_folds(&msg(serde_json::json!([code(200)])), false));
    }

    /// A folded body of many one-line paragraphs renders only the first
    /// ones (a column of all of them would be squeezed into the fold's
    /// height, down to nothing past ~80 paragraphs).
    #[test]
    fn folded_bodies_keep_leading_blocks() {
        let rows = |n: usize| -> Vec<Block> {
            serde_json::from_value(serde_json::Value::Array(
                (0..n).map(|_| para("p")).collect(),
            ))
            .unwrap()
        };
        let many = rows(100);
        assert!(body_folds(
            &msg(serde_json::to_value(&many).unwrap()),
            false
        ));
        assert_eq!(
            folded_blocks(&many, &Message::default(), false),
            BODY_FOLD_KEEP_LINES
        );
        // Spacing included, what is kept fits the fold's height.
        let row = rustket_ui::theme::TEXT_BODY * 1.4 + 4.0;
        assert!(BODY_FOLD_KEEP_LINES as f32 * row <= BODY_FOLD_HEIGHT + row);
        assert_eq!(folded_blocks(&rows(3), &Message::default(), false), 3);
        let long = "x".repeat(90 * 40);
        let big: Vec<Block> =
            serde_json::from_value(serde_json::json!([para(&long), para("b")])).unwrap();
        assert_eq!(
            folded_blocks(&big, &Message::default(), false),
            1,
            "one long block, cut by the clip"
        );
    }

    fn parts(sizes: &[usize]) -> Vec<Part> {
        sizes
            .iter()
            .map(|&chars| Part { chars, level: 0 })
            .collect()
    }

    /// Body, attachments and previews together show at most
    /// [`ROW_FOLDED_CHARS`] while nothing is expanded; what is left after
    /// the budget is hidden, the part it ends in is cut.
    #[test]
    fn the_row_budget_bounds_all_parts() {
        let cases: Vec<Vec<usize>> = vec![
            vec![1 << 20],
            vec![10_000, 10_000, 10_000, 10_000],
            vec![0; 3],
            vec![5_000; 56],
            vec![100, 1 << 20, 1 << 20, 50],
            vec![ROW_FOLDED_CHARS, 0, 10],
        ];
        for sizes in cases {
            let p = parts(&sizes);
            assert!(shown_chars(&p, 0) <= ROW_FOLDED_CHARS, "{sizes:?}");
        }
        let shown = plan(&parts(&[5_000; 56]), 0);
        assert_eq!(shown[0], Shown::Upto(ROW_FOLDED_CHARS));
        // Three whole, the fourth cut at what is left, the rest hidden.
        assert_eq!(shown[3], Shown::Upto(ROW_FOLDED_CHARS - 15_000));
        assert!(shown[4..].iter().all(|s| *s == Shown::Hidden));
        // Nothing after a hidden part shows unless it was expanded.
        let mut p = parts(&[ROW_FOLDED_CHARS, 0, 10]);
        assert_eq!(plan(&p, 0)[1..], [Shown::Hidden, Shown::Hidden]);
        p[2].level = 1;
        assert_eq!(plan(&p, 0)[2], Shown::Upto(EXPAND_STEP));
    }

    /// Ordinary rows fit: every part shows whole.
    #[test]
    fn ordinary_rows_show_every_part_whole() {
        for sizes in [
            vec![300],
            vec![5_000, 200, 200, 200],
            vec![2_000, 0, 0, 1_500],
            vec![ROW_FOLDED_CHARS],
        ] {
            let p = parts(&sizes);
            for (part, shown) in p.iter().zip(plan(&p, 0)) {
                assert!(
                    matches!(shown, Shown::Upto(n) if n >= part.chars),
                    "{sizes:?}"
                );
            }
            assert_eq!(shown_chars(&p, 0), sizes.iter().sum::<usize>());
        }
    }

    /// One "Show more" (on a part or on the hidden rest) adds at most
    /// [`EXPAND_STEP`] characters to the row, and never takes from the parts
    /// after it.
    #[test]
    fn one_step_adds_at_most_one_step() {
        let cases: Vec<Vec<usize>> = vec![
            vec![1 << 20, 1 << 20, 1 << 20],
            vec![5_000; 56],
            vec![20_000, 3_000, 70_000, 0, 1 << 20],
        ];
        for sizes in cases {
            let base = parts(&sizes);
            for levels in 0..3u32 {
                let mut p = base.clone();
                p.iter_mut().for_each(|x| x.level = levels);
                let before = shown_chars(&p, levels);
                assert!(shown_chars(&p, levels + 1) - before <= EXPAND_STEP);
                for i in 0..p.len() {
                    let mut q = p.clone();
                    q[i].level += 1;
                    let after = shown_chars(&q, levels);
                    assert!(after >= before && after - before <= EXPAND_STEP);
                    let (old, new) = (plan(&p, levels), plan(&q, levels));
                    let least = |s: &Shown| match s {
                        Shown::Upto(n) => *n,
                        Shown::Hidden => 0,
                    };
                    for (old, new) in old.iter().zip(&new).skip(i + 1) {
                        assert!(least(new) >= least(old), "{sizes:?} part {i}");
                    }
                }
            }
        }
    }

    /// The estimate counts what a folded body hides inside lines: long table
    /// cells, a code line or KaTeX past their clips, and real names longer
    /// than the usernames of the mentions; short ones count as before.
    #[test]
    fn estimates_count_text_inside_lines() {
        let cell = |v: &str| serde_json::json!({"type": "TABLE_CELL", "value": [{"type": "PLAIN_TEXT", "value": v}]});
        let table = |v: &str| {
            msg(serde_json::json!([{"type": "TABLE", "value": {
                "header": [cell("h")],
                "rows": [{"type": "TABLE_ROW", "value": [cell(v), cell("x")]}],
            }}]))
        };
        assert_eq!(estimated_lines(&table("short"), false), 2);
        assert_eq!(
            estimated_lines(&table(&"x".repeat(TABLE_CELL_CHARS)), false),
            2
        );
        // Header, the row and the text past the cell clip.
        assert_eq!(estimated_lines(&table(&"x".repeat(9_000)), false), 90);
        assert!(body_folds(&table(&"x".repeat(9_000)), false));
        let line = |n: usize| {
            msg(
                serde_json::json!([{"type": "CODE", "language": "", "value": [
                    {"type": "CODE_LINE", "value": {"type": "PLAIN_TEXT", "value": "x".repeat(n)}}
                ]}]),
            )
        };
        assert_eq!(estimated_lines(&line(CODE_LINE_CHARS), false), 2);
        assert!(body_folds(&line(1 << 20), false));
        let katex = |n: usize| msg(serde_json::json!([{"type": "KATEX", "value": "k".repeat(n)}]));
        assert_eq!(estimated_lines(&katex(KATEX_CHARS), false), 1);
        assert!(body_folds(&katex(1 << 20), false));
        // 500 mentions of a user whose real name of 1,000 characters is
        // shown cut to 65.
        let mention = serde_json::json!({"type": "MENTION_USER", "value": {"type": "PLAIN_TEXT", "value": "ab"}});
        let mut m =
            msg(serde_json::json!([{"type": "PARAGRAPH", "value": vec![mention.clone(); 500]}]));
        m.mentions = Some(vec![rocketchat::models::Mention {
            id: "u1".into(),
            username: Some("ab".into()),
            name: Some("N".repeat(1_000)),
            ..Default::default()
        }]);
        assert!(!body_folds(&m, false));
        assert!(body_folds(&m, true));
        // An ordinary paragraph with a few mentions counts as before.
        let mut few = msg(serde_json::json!([{"type": "PARAGRAPH", "value": vec![mention; 3]}]));
        few.mentions = m.mentions.clone();
        few.mentions.as_mut().unwrap()[0].name = Some("Ann Bee".into());
        assert_eq!(estimated_lines(&few, true), estimated_lines(&few, false));
    }

    /// The estimate counts cell text and real names only past what the
    /// render clips: ordinary tables and mentions fold as before.
    #[test]
    fn ordinary_tables_and_names_fold_as_before() {
        let cell = |v: &str| serde_json::json!({"type": "TABLE_CELL", "value": [{"type": "PLAIN_TEXT", "value": v}]});
        let row =
            serde_json::json!({"type": "TABLE_ROW", "value": [cell("a"), cell(&"d".repeat(200))]});
        let table = msg(serde_json::json!([{"type": "TABLE", "value": {
            "header": [cell("h"), cell("description")],
            "rows": vec![row; 12],
        }}]));
        assert_eq!(estimated_lines(&table, false), 13);
        assert!(!body_folds(&table, false));
        // Six mentions whose real names are 20 characters longer than the
        // usernames, in a paragraph of 24 estimated lines.
        let mention = serde_json::json!({"type": "MENTION_USER", "value": {"type": "PLAIN_TEXT", "value": "ab"}});
        let mut value = vec![mention; 6];
        value.push(serde_json::json!({"type": "PLAIN_TEXT", "value": "w".repeat(90 * 24 - 20)}));
        let mut m = msg(serde_json::json!([{"type": "PARAGRAPH", "value": value}]));
        m.mentions = Some(vec![rocketchat::models::Mention {
            id: "u1".into(),
            username: Some("ab".into()),
            name: Some("N".repeat(22)),
            ..Default::default()
        }]);
        assert_eq!(estimated_lines(&m, true), estimated_lines(&m, false));
        assert!(!body_folds(&m, true));
    }
}
