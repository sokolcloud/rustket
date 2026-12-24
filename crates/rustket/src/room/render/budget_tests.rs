//! The row text budget as the renderer applies it: what a body with its
//! attachments and link previews lays out while folded, and that ordinary
//! messages render whole as before.

#![allow(clippy::unwrap_used)]

use iced::Element;
use iced_runtime::user_interface::{Cache, UserInterface};
use rocketchat::ServerUrl;
use rocketchat::models::{Message, MessageAttachment, MessageUrl};
use rustket_core::{ServerId, Workspace};
use rustket_ui::widget::selectable::{Copied, SelectAll};

use super::{RenderCtx, RenderMsg, RenderState, message_body_with};
use crate::images::Images;

pub(super) struct Fx {
    server_id: ServerId,
    server: ServerUrl,
    ws: Workspace,
    images: Images,
    state: RenderState,
    interactive: bool,
}

impl Fx {
    pub(super) fn new() -> Self {
        Self {
            server_id: ServerId("s".into()),
            server: ServerUrl::parse("https://chat.example.com").unwrap(),
            ws: Workspace::new(),
            images: Images::new(None),
            state: RenderState::new(),
            interactive: true,
        }
    }

    /// The server's `Site_Url` is `site`.
    pub(super) fn with_site(site: &str) -> Self {
        let mut fx = Self::new();
        fx.ws.apply_setting(
            rustket_core::Change::Updated,
            rocketchat::models::Setting {
                id: "Site_Url".into(),
                value: site.into(),
                ..Default::default()
            },
        );
        fx
    }

    pub(super) fn rc(&self) -> RenderCtx<'_> {
        RenderCtx {
            server_id: &self.server_id,
            server: &self.server,
            workspace: &self.ws,
            images: &self.images,
            state: &self.state,
            clock_24h: true,
            use_real_names: false,
            interactive: self.interactive,
        }
    }
}

fn ui(
    el: Element<'_, RenderMsg>,
) -> (
    UserInterface<'_, RenderMsg, iced::Theme, iced::Renderer>,
    iced::Renderer,
) {
    let mut renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
        iced::Font::DEFAULT,
        iced::Pixels(14.0),
    ));
    let ui = UserInterface::build(
        el,
        iced::Size::new(600.0, 4000.0),
        Cache::default(),
        &mut renderer,
    );
    (ui, renderer)
}

/// What "select all, copy" gives for a rendered body.
pub(super) fn copied(msg: &Message, fx: &Fx) -> String {
    rust_i18n::set_locale("en");
    let (mut ui, renderer) = ui(message_body_with(msg, &fx.rc()));
    ui.operate(&renderer, &mut SelectAll);
    let mut c = Copied::default();
    ui.operate(&renderer, &mut c);
    c.texts.concat()
}

/// Every plain `text` widget's content (button labels, titles).
pub(super) fn labels(msg: &Message, fx: &Fx) -> Vec<String> {
    use iced::advanced::widget::{Id, Operation};
    struct Texts(Vec<String>);
    impl Operation for Texts {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }
        fn text(&mut self, _id: Option<&Id>, _bounds: iced::Rectangle, text: &str) {
            self.0.push(text.to_owned());
        }
    }
    rust_i18n::set_locale("en");
    let (mut ui, renderer) = ui(message_body_with(msg, &fx.rc()));
    let mut t = Texts(Vec::new());
    ui.operate(&renderer, &mut t);
    t.0
}

fn count(s: &str, c: char) -> usize {
    s.chars().filter(|x| *x == c).count()
}

fn with_md(md: serde_json::Value) -> Message {
    Message {
        id: "m1".into(),
        md: Some(serde_json::from_value(md).unwrap()),
        ..Message::default()
    }
}

fn plain(v: &str) -> serde_json::Value {
    serde_json::json!({"type": "PLAIN_TEXT", "value": v})
}

fn para(v: &str) -> serde_json::Value {
    serde_json::json!({"type": "PARAGRAPH", "value": [plain(v)]})
}

fn table(cells: &[&str]) -> serde_json::Value {
    let cell = |v: &str| serde_json::json!({"type": "TABLE_CELL", "value": [plain(v)]});
    serde_json::json!({"type": "TABLE", "value": {
        "header": [cell("H1"), cell("H2")],
        "rows": cells.chunks(2).map(|r| serde_json::json!({
            "type": "TABLE_ROW", "value": r.iter().map(|v| cell(v)).collect::<Vec<_>>()
        })).collect::<Vec<_>>(),
    }})
}

fn card(text: String) -> MessageAttachment {
    MessageAttachment {
        text: Some(text),
        ..Default::default()
    }
}

fn quote(text: String) -> MessageAttachment {
    MessageAttachment {
        text: Some(text),
        author_name: Some("alice".into()),
        message_link: Some("https://chat.example.com/channel/general?msg=q".into()),
        ..Default::default()
    }
}

fn preview(title: String) -> MessageUrl {
    serde_json::from_value(serde_json::json!({
        "url": "https://example.org/page",
        "meta": {"pageTitle": title},
    }))
    .unwrap()
}

/// A table cell of 1 MiB lays out at most 1,024 characters while folded,
/// and the body offers "Show more".
#[test]
fn table_cell_is_clipped_while_folded() {
    let fx = Fx::new();
    let big = "x".repeat(1 << 20);
    let msg = with_md(serde_json::json!([table(&["a", &big])]));
    let shown = copied(&msg, &fx);
    assert!(count(&shown, 'x') <= 1024, "{} x shown", count(&shown, 'x'));
    assert!(labels(&msg, &fx).iter().any(|l| l == "Show more"));
}

/// Code lines and KaTeX sources are clipped while folded.
#[test]
fn code_lines_and_katex_are_clipped_while_folded() {
    let fx = Fx::new();
    let line = "c".repeat(100_000);
    let msg = with_md(serde_json::json!([
        {"type": "CODE", "language": "text", "value": [
            {"type": "CODE_LINE", "value": plain(&line)},
            {"type": "CODE_LINE", "value": plain("short")},
        ]},
        {"type": "KATEX", "value": "k".repeat(100_000)},
    ]));
    let shown = copied(&msg, &fx);
    assert!(count(&shown, 'c') <= 1024, "{} c shown", count(&shown, 'c'));
    assert!(count(&shown, 'k') <= 4096, "{} k shown", count(&shown, 'k'));
}

/// Body, attachment texts and link previews share one budget of 16,384
/// characters; what does not fit is behind "Show more".
#[test]
fn body_attachments_and_previews_share_the_row_budget() {
    let fx = Fx::new();
    let msg = Message {
        msg: "a".repeat(10_000),
        attachments: Some((0..3).map(|_| card("b".repeat(10_000))).collect()),
        urls: Some(vec![preview("c".repeat(10_000))]),
        ..with_md(serde_json::json!([para(&"a".repeat(10_000))]))
    };
    let shown = copied(&msg, &fx);
    let labels = labels(&msg, &fx);
    let titles: usize = labels.iter().map(|l| count(l, 'c')).sum();
    let total = count(&shown, 'a') + count(&shown, 'b') + titles;
    assert!(total <= 16_384, "{total} characters shown");
    assert!(labels.iter().any(|l| l == "Show more"), "{labels:?}");
}

/// 56 quotes of 5,000 characters (the legitimate maximum) lay out at most
/// the budget.
#[test]
fn many_long_quotes_stay_within_the_budget() {
    let fx = Fx::new();
    let msg = Message {
        id: "m1".into(),
        attachments: Some((0..56).map(|_| quote("q".repeat(5_000))).collect()),
        ..Message::default()
    };
    let shown = copied(&msg, &fx);
    assert!(count(&shown, 'q') <= 16_384, "{}", count(&shown, 'q'));
}

/// Ordinary messages render whole, with the toggles they had before.
#[test]
fn ordinary_messages_are_whole() {
    let fx = Fx::new();
    // Plain text without `md`.
    let text = "Hello there, this is an ordinary message. ".repeat(8);
    let msg = Message {
        id: "m1".into(),
        msg: text.clone(),
        ..Message::default()
    };
    assert_eq!(copied(&msg, &fx).trim(), text.trim());
    assert!(!labels(&msg, &fx).iter().any(|l| l.starts_with("Show")));
    // A code block of 30 lines folds itself to 10, not the body.
    let lines: Vec<_> = (0..30)
        .map(|i| serde_json::json!({"type": "CODE_LINE", "value": plain(&format!("line {i}"))}))
        .collect();
    let msg = with_md(serde_json::json!([{"type": "CODE", "language": "rust", "value": lines}]));
    let shown = copied(&msg, &fx);
    assert!(
        shown.contains("line 9") && !shown.contains("line 10"),
        "{shown}"
    );
    let l = labels(&msg, &fx);
    assert!(l.iter().any(|l| l == "Show 20 more lines"), "{l:?}");
    assert!(!l.iter().any(|l| l == "Show more"), "{l:?}");
    // A table.
    let msg = with_md(serde_json::json!([table(&[
        "alpha", "beta", "gamma", "delta", "epsilon", "zeta"
    ])]));
    let shown = copied(&msg, &fx);
    for w in [
        "H1", "H2", "alpha", "beta", "gamma", "delta", "epsilon", "zeta",
    ] {
        assert!(shown.contains(w), "{w} missing: {shown}");
    }
    assert!(!labels(&msg, &fx).iter().any(|l| l.starts_with("Show")));
    // Three quotes.
    let msg = Message {
        id: "m1".into(),
        msg: "see these".into(),
        attachments: Some(
            ["first", "second", "third"]
                .iter()
                .map(|w| quote(format!("{w} {}", "word ".repeat(40))))
                .collect(),
        ),
        ..with_md(serde_json::json!([para("see these")]))
    };
    let shown = copied(&msg, &fx);
    for w in ["see these", "first", "second", "third"] {
        assert!(shown.contains(w), "{w} missing: {shown}");
    }
    assert_eq!(count(&shown, 'w'), 3 * 40);
    assert!(!labels(&msg, &fx).iter().any(|l| l.starts_with("Show")));
}

/// "Show more" on a body cut by the budget lays out one more step, then
/// offers both links; "Show less" folds it again.
#[test]
fn show_more_adds_one_step() {
    use super::fold::{EXPAND_BODY, EXPAND_STEP, ROW_FOLDED_CHARS};
    let mut fx = Fx::new();
    let msg = with_md(serde_json::json!([para(&"a".repeat(200_000))]));
    let folded = count(&copied(&msg, &fx), 'a');
    assert!(folded <= ROW_FOLDED_CHARS, "{folded}");
    let l = labels(&msg, &fx);
    assert!(l.iter().any(|l| l == "Show more") && !l.iter().any(|l| l == "Show less"));
    assert!(
        fx.state
            .handle(&RenderMsg::ShowMore("m1".into(), EXPAND_BODY))
    );
    let once = count(&copied(&msg, &fx), 'a');
    assert!(once > folded && once - folded <= EXPAND_STEP, "{once}");
    let l = labels(&msg, &fx);
    assert!(l.iter().any(|l| l == "Show more") && l.iter().any(|l| l == "Show less"));
    assert!(
        fx.state
            .handle(&RenderMsg::ToggleExpanded("m1".into(), EXPAND_BODY))
    );
    assert_eq!(fx.state.level("m1", EXPAND_BODY), 0);
    assert_eq!(count(&copied(&msg, &fx), 'a'), folded);
}

/// Attachments past the budget are behind one "Show more" line; each click
/// shows one more step of them.
#[test]
fn the_hidden_rest_expands_in_steps() {
    use super::fold::{EXPAND_REST, EXPAND_STEP, ROW_FOLDED_CHARS};
    let mut fx = Fx::new();
    let msg = Message {
        id: "m1".into(),
        attachments: Some((0..56).map(|_| quote("q".repeat(5_000))).collect()),
        ..Message::default()
    };
    let before = count(&copied(&msg, &fx), 'q');
    // Three whole, the fourth cut ("Show more"), the rest behind one line.
    let more = |fx: &Fx| {
        labels(&msg, fx)
            .iter()
            .filter(|l| *l == "Show more")
            .count()
    };
    assert_eq!(more(&fx), 2);
    assert!(
        fx.state
            .handle(&RenderMsg::ShowMore("m1".into(), EXPAND_REST))
    );
    let after = count(&copied(&msg, &fx), 'q');
    assert!(
        after > before && after - before <= EXPAND_STEP,
        "{before} {after}"
    );
    assert!(after <= ROW_FOLDED_CHARS + EXPAND_STEP);
    assert!(labels(&msg, &fx).iter().any(|l| l == "Show less"));
}

/// Renders that are not interactive keep the budget; their "Show more" is
/// inert unless the state expands ([`RenderState::reading`]).
#[test]
fn stateless_renders_keep_the_budget() {
    let fx = Fx::new();
    let msg = with_md(serde_json::json!([para(&"a".repeat(100_000))]));
    let rc = RenderCtx {
        interactive: false,
        ..fx.rc()
    };
    rust_i18n::set_locale("en");
    let (mut ui, renderer) = ui(message_body_with(&msg, &rc));
    ui.operate(&renderer, &mut SelectAll);
    let mut c = Copied::default();
    ui.operate(&renderer, &mut c);
    assert!(count(&c.texts.concat(), 'a') <= super::fold::ROW_FOLDED_CHARS);
}

fn inline_code(v: &str) -> serde_json::Value {
    serde_json::json!({"type": "INLINE_CODE", "value": plain(v)})
}

fn show_more(labels: &[String]) -> usize {
    labels.iter().filter(|l| *l == "Show more").count()
}

/// Inline code is charged to the budget once: a table cell of 600
/// characters of inline code is whole while folded.
#[test]
fn inline_code_in_a_cell_is_whole() {
    let fx = Fx::new();
    let cell = |v: serde_json::Value| serde_json::json!({"type": "TABLE_CELL", "value": [v]});
    let msg = with_md(serde_json::json!([{"type": "TABLE", "value": {
        "header": [cell(plain("H1")), cell(plain("H2"))],
        "rows": [{"type": "TABLE_ROW", "value": [cell(plain("a")), cell(inline_code(&"ж".repeat(600)))]}],
    }}]));
    assert_eq!(count(&copied(&msg, &fx), 'ж'), 600);
    assert_eq!(show_more(&labels(&msg, &fx)), 0);
}

/// A body of 4,000 characters of inline code and quotes of 5,000 and 4,000
/// characters (13,000 in all) are whole; nothing but the body's own fold
/// offers "Show more".
#[test]
fn inline_code_body_and_quotes_are_whole() {
    let fx = Fx::new();
    let body = with_md(
        serde_json::json!([{"type": "PARAGRAPH", "value": [inline_code(&"ж".repeat(4_000))]}]),
    );
    let msg = Message {
        attachments: Some(vec![quote("q".repeat(5_000)), quote("z".repeat(4_000))]),
        ..body.clone()
    };
    let shown = copied(&msg, &fx);
    assert_eq!(count(&shown, 'ж'), 4_000);
    assert_eq!(count(&shown, 'q'), 5_000);
    assert_eq!(count(&shown, 'z'), 4_000);
    assert_eq!(
        show_more(&labels(&msg, &fx)),
        show_more(&labels(&body, &fx))
    );
}

/// A table of 50 rows shows them all; of 51 rows, 50 while folded.
#[test]
fn tables_show_at_most_50_rows_while_folded() {
    let fx = Fx::new();
    let rows = |n: usize| {
        let cells: Vec<String> = (1..=n)
            .flat_map(|i| [format!("r{i}x"), String::new()])
            .collect();
        let cells: Vec<&str> = cells.iter().map(String::as_str).collect();
        with_md(serde_json::json!([table(&cells)]))
    };
    let shown = copied(&rows(50), &fx);
    for i in 1..=50 {
        assert!(shown.contains(&format!("r{i}x")), "row {i}: {shown}");
    }
    let shown = copied(&rows(51), &fx);
    assert!(shown.contains("r50x") && !shown.contains("r51x"), "{shown}");
    // The 51st row is behind "Show more" in addition to the body's fold.
    assert!(show_more(&labels(&rows(51), &fx)) >= show_more(&labels(&rows(50), &fx)));
}

/// A KaTeX source of 4,096 characters and a code line of 1,024 characters
/// are whole, without "Show more"; one character more is clipped.
#[test]
fn katex_and_code_lines_at_their_limits_are_whole() {
    use super::fold::{CODE_LINE_CHARS, KATEX_CHARS};
    let fx = Fx::new();
    let katex = |n: usize| with_md(serde_json::json!([{"type": "KATEX", "value": "k".repeat(n)}]));
    let code = |n: usize| {
        with_md(
            serde_json::json!([{"type": "CODE", "language": "text", "value": [
                {"type": "CODE_LINE", "value": plain(&"c".repeat(n))},
            ]}]),
        )
    };
    assert_eq!(count(&copied(&katex(KATEX_CHARS), &fx), 'k'), KATEX_CHARS);
    assert_eq!(show_more(&labels(&katex(KATEX_CHARS), &fx)), 0);
    assert_eq!(
        count(&copied(&katex(KATEX_CHARS + 1), &fx), 'k'),
        KATEX_CHARS
    );
    assert_eq!(
        count(&copied(&code(CODE_LINE_CHARS), &fx), 'c'),
        CODE_LINE_CHARS
    );
    assert_eq!(show_more(&labels(&code(CODE_LINE_CHARS), &fx)), 0);
    assert_eq!(
        count(&copied(&code(CODE_LINE_CHARS + 1), &fx), 'c'),
        CODE_LINE_CHARS
    );
}

/// A body whose server tree the gate dropped (`md_dropped`) shows its
/// formatting parsed from its text; without the mark the same text shows
/// as it is, and so does a marked text over the parser's 64 KiB.
#[test]
fn md_dropped_body_renders_markdown() {
    let fx = Fx::new();
    let mut msg = Message {
        id: "m1".into(),
        msg: "**b** and ~~s~~".into(),
        ..Message::default()
    };
    assert_eq!(copied(&msg, &fx).trim(), "**b** and ~~s~~");
    msg.bounded.md_dropped = true;
    assert_eq!(copied(&msg, &fx).trim(), "b and s");
    msg.msg = format!(
        "**b**\n{}",
        "a".repeat(rustket_core::markdown::MAX_PARSE_BYTES)
    );
    assert!(copied(&msg, &fx).starts_with("**b**"));
}

/// The parse of a dropped tree reads what the row shows: a long body is
/// cut while folded and offers "Show more", which shows the rest.
#[test]
fn md_dropped_body_is_cut_and_expands() {
    use super::fold::{EXPAND_BODY, ROW_FOLDED_CHARS};
    let mut fx = Fx::new();
    let mut msg = Message {
        id: "m1".into(),
        msg: format!("**b** {}", "a".repeat(30_000)),
        ..Message::default()
    };
    msg.bounded.md_dropped = true;
    let folded = copied(&msg, &fx);
    assert!(folded.starts_with("b a"), "{}", &folded[..10]);
    assert!(count(&folded, 'a') <= ROW_FOLDED_CHARS);
    assert_eq!(show_more(&labels(&msg, &fx)), 1);
    assert!(
        fx.state
            .handle(&RenderMsg::ShowMore("m1".into(), EXPAND_BODY))
    );
    assert_eq!(count(&copied(&msg, &fx), 'a'), 30_000);
    assert_eq!(show_more(&labels(&msg, &fx)), 0);
    // Without interaction nothing folds by height: the cut alone offers
    // the (inert) "Show more".
    let fx = Fx {
        interactive: false,
        ..Fx::new()
    };
    assert!(count(&copied(&msg, &fx), 'a') <= ROW_FOLDED_CHARS);
    assert_eq!(show_more(&labels(&msg, &fx)), 1);
}

/// P3 (run by hand, `--ignored --nocapture`): building and laying out 50
/// rows whose 64 KiB body of `**x** ` the gate left without its tree, with
/// the mark (parsed in the view), without it (plain) and with the tree the
/// server would have sent, folded; and one marked row expanded.
#[test]
#[ignore = "probe"]
fn probe_p3_md_dropped_render() {
    use std::time::Instant;
    let fx = Fx::new();
    let body = "**x** ".repeat(rustket_core::markdown::MAX_PARSE_BYTES / 6);
    assert!(body.len() <= rustket_core::markdown::MAX_PARSE_BYTES);
    let tree = rustket_core::markdown::parse(&body);
    let rows = |marked: bool, md: Option<&rocketchat::models::md::Root>| -> Vec<Message> {
        (0..50)
            .map(|i| {
                let mut m = Message {
                    id: format!("m{i}"),
                    msg: body.clone(),
                    md: md.cloned(),
                    ..Message::default()
                };
                m.bounded.md_dropped = marked;
                m
            })
            .collect()
    };
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    for (mode, marked, md) in [
        ("plain", false, None),
        ("marked", true, None),
        ("server tree", false, Some(&tree)),
    ] {
        let msgs = rows(marked, md);
        let (mut build, mut layout) = (Vec::new(), Vec::new());
        for _ in 0..5 {
            let t = Instant::now();
            let els: Vec<_> = msgs
                .iter()
                .map(|m| message_body_with(m, &fx.rc()))
                .collect();
            build.push(t.elapsed().as_secs_f64() * 1e3);
            let t = Instant::now();
            for el in els {
                drop(ui(el));
            }
            layout.push(t.elapsed().as_secs_f64() * 1e3);
        }
        println!(
            "P3 desktop {mode}: 50 rows build {:.1} ms, layout {:.1} ms (median of 5)",
            median(build),
            median(layout)
        );
    }
    let mut fx = Fx::new();
    let mut one = rows(true, None).swap_remove(0);
    one.id = "m1".into();
    assert!(
        fx.state
            .handle(&RenderMsg::ShowMore("m1".into(), super::fold::EXPAND_BODY))
    );
    let mut build = Vec::new();
    for _ in 0..5 {
        let t = Instant::now();
        drop(message_body_with(&one, &fx.rc()));
        build.push(t.elapsed().as_secs_f64() * 1e3);
    }
    println!(
        "P3 desktop one expanded marked row: build {:.1} ms (median of 5)",
        median(build)
    );
}

/// Blocks, list items, tasks and big emoji cost what a widget costs, also
/// without text: a tree of 50,000 of them ends early, folded and after a
/// "Show more".
#[test]
fn empty_blocks_are_charged() {
    use super::fold::{BLOCK_COST, EXPAND_BODY, EXPAND_STEP, ROW_FOLDED_CHARS};
    const N: usize = 50_000;
    // An icon missing from the loaded fonts is looked for in all of them.
    rustket_ui::probe::load_fonts();
    let many = |v: serde_json::Value| vec![v; N];
    let empty = serde_json::json!({"type": "PARAGRAPH", "value": []});
    let item = serde_json::json!({"type": "LIST_ITEM", "value": []});
    let trees = [
        (
            "quote",
            serde_json::json!([{"type": "QUOTE", "value": many(empty.clone())}]),
        ),
        (
            "spoiler",
            serde_json::json!([{"type": "SPOILER_BLOCK", "value": many(empty.clone())}]),
        ),
        (
            "list",
            serde_json::json!([{"type": "UNORDERED_LIST", "value": many(item.clone())}]),
        ),
        (
            "numbers",
            serde_json::json!([{"type": "ORDERED_LIST", "value": many(item)}]),
        ),
        (
            "tasks",
            serde_json::json!([{"type": "TASKS", "value": many(
            serde_json::json!({"type": "TASK", "status": true, "value": []}))}]),
        ),
        (
            "emoji",
            serde_json::json!([{"type": "BIG_EMOJI", "value": many(
            serde_json::json!({"type": "EMOJI", "value": null, "unicode": "🎉"}))}]),
        ),
        (
            "quotes",
            serde_json::Value::Array(many(serde_json::json!({"type": "QUOTE", "value": [empty]}))),
        ),
    ];
    for (name, md) in trees {
        let msg = with_md(md);
        // Without interaction nothing folds by height.
        let mut fx = Fx {
            interactive: false,
            ..Fx::new()
        };
        for (level, chars) in [(0, ROW_FOLDED_CHARS), (1, ROW_FOLDED_CHARS + EXPAND_STEP)] {
            if level == 1 {
                fx.state
                    .handle(&RenderMsg::ShowMore("m1".into(), EXPAND_BODY));
            }
            let l = labels(&msg, &fx);
            // At most three texts for each (icon, marker, text).
            assert!(
                l.len() <= 3 * chars / BLOCK_COST + 10,
                "{name} at {level}: {} texts",
                l.len()
            );
            assert_eq!(show_more(&l), 1, "{name} at {level}");
        }
    }
    // Lines and breaks have no text at all: what comes after them is left
    // out.
    for ty in ["LINE_BREAK", "HORIZONTAL_RULE"] {
        let mut md = many(serde_json::json!({"type": ty}));
        md.push(para("zz"));
        let msg = with_md(md.into());
        let fx = Fx {
            interactive: false,
            ..Fx::new()
        };
        assert!(!copied(&msg, &fx).contains('z'), "{ty}");
        assert_eq!(show_more(&labels(&msg, &fx)), 1, "{ty}");
    }
}

/// A table shows 50 columns while folded; a row of cells without text costs
/// what its cells cost, also expanded.
#[test]
fn wide_tables_fold() {
    use super::fold::{CELL_COST, EXPAND_BODY, EXPAND_STEP, ROW_FOLDED_CHARS, TABLE_COLUMNS};
    let mut fx = Fx::new();
    let cell = |v: &str| serde_json::json!({"type": "TABLE_CELL", "value": [plain(v)]});
    let wide = |cells: Vec<serde_json::Value>, rows: Vec<serde_json::Value>| {
        with_md(serde_json::json!([{"type": "TABLE", "value": {"header": cells, "rows": rows}}]))
    };
    // 60 named columns: the first 50, then "Show more" and all of them.
    let names: Vec<_> = (1..=60).map(|i| cell(&format!("c{i}x"))).collect();
    let row = serde_json::json!({"type": "TABLE_ROW", "value": names});
    let msg = wide(names.clone(), vec![row]);
    let shown = copied(&msg, &fx);
    assert_eq!(shown.matches("c50x").count(), 2, "{shown}");
    assert!(!shown.contains("c51x"), "{shown}");
    assert_eq!(show_more(&labels(&msg, &fx)), 1);
    let more = RenderMsg::ShowMore("m1".into(), EXPAND_BODY);
    fx.state.handle(&more);
    assert_eq!(copied(&msg, &fx).matches("c60x").count(), 2);
    // 100,000 empty cells.
    let mut fx = Fx::new();
    let msg = wide(vec![cell(""); 100_000], Vec::new());
    assert!(labels(&msg, &fx).len() <= TABLE_COLUMNS + 10);
    fx.state.handle(&more);
    let n = labels(&msg, &fx).len();
    assert!(
        n <= (ROW_FOLDED_CHARS + EXPAND_STEP) / CELL_COST + 10,
        "{n}"
    );
}

fn picture(name: &str, preview: Option<String>) -> MessageAttachment {
    MessageAttachment {
        kind: Some("file".into()),
        title: Some(name.into()),
        image_url: Some(format!("/file-upload/{name}")),
        image_preview: preview,
        ..Default::default()
    }
}

/// 32 pictures with names of 32 characters fill a folded row; the others are
/// not even asked for until "Show more".
#[test]
fn a_row_shows_32_pictures() {
    use super::fold::EXPAND_REST;
    let mut fx = Fx::new();
    let msg = Message {
        id: "m1".into(),
        attachments: Some(
            (0..40)
                .map(|i| picture(&format!("{i:0>28}.png"), None))
                .collect(),
        ),
        ..Message::default()
    };
    let names = |l: &[String]| l.iter().filter(|l| l.ends_with(".png")).count();
    let l = labels(&msg, &fx);
    assert_eq!(names(&l), 32);
    assert_eq!(fx.images.queued(), 32);
    assert_eq!(show_more(&l), 1);
    fx.state
        .handle(&RenderMsg::ShowMore("m1".into(), EXPAND_REST));
    let l = labels(&msg, &fx);
    assert_eq!((names(&l), show_more(&l)), (40, 0));
}

/// A picture's preview is decoded only while the picture is not there.
#[test]
fn a_loaded_picture_needs_no_preview() {
    use crate::images::{Fetched, Loaded};
    let mut fx = Fx::new();
    // Not a picture: the answer is kept all the same.
    let preview = "bm8gcGljdHVyZSBhdCBhbGw";
    let msg = Message {
        id: "m1".into(),
        attachments: Some(vec![picture("a.png", Some(preview.into()))]),
        ..Message::default()
    };
    let url = fx.server.absolute("/file-upload/a.png");
    let _ = fx.images.get(&fx.server_id, &url);
    fx.images.take_wanted(|_| true);
    let loaded = Loaded {
        handle: iced::widget::image::Handle::from_rgba(1, 1, vec![0; 4]),
        width: 1,
        height: 1,
    };
    fx.images
        .finish(&fx.server_id, 0, url, Ok(Fetched::Image(loaded)));
    let _ = labels(&msg, &fx);
    assert!(!super::preview::is_cached(preview));
    fx.images = Images::new(None);
    let _ = labels(&msg, &fx);
    assert!(super::preview::is_cached(preview));
}

fn file(name: &str) -> MessageAttachment {
    MessageAttachment {
        kind: Some("file".into()),
        title: Some(name.into()),
        title_link: Some("/file-upload/x".into()),
        ..Default::default()
    }
}

/// A name is shown whole or its card is behind "Show more", wherever the
/// budget ends.
#[test]
fn names_are_whole_or_hidden() {
    use super::fold::{BLOCK_COST, CARD_COST, PICTURE_COST, ROW_FOLDED_CHARS};
    let fx = Fx {
        interactive: false,
        ..Fx::new()
    };
    let name = "invoice.pdf.exe";
    let named = MessageAttachment {
        author_name: Some(name.into()),
        ..quote("q".into())
    };
    let bot = MessageAttachment {
        author_name: Some(name.into()),
        ..card("t".into())
    };
    for (what, last, cost) in [
        ("file", file(name), CARD_COST),
        ("picture", picture(name, None), PICTURE_COST),
        ("quote", named, CARD_COST),
        ("card", bot, CARD_COST),
    ] {
        let mut seen = [false; 2];
        for left in cost - 1..cost + name.len() + 5 {
            let body = "a".repeat(ROW_FOLDED_CHARS - BLOCK_COST - left);
            let msg = Message {
                attachments: Some(vec![last.clone()]),
                ..with_md(serde_json::json!([para(&body)]))
            };
            let l = labels(&msg, &fx);
            let whole = l.iter().any(|l| l == name);
            assert_eq!(whole, left >= cost + name.len(), "{what} with {left}");
            assert!(
                !l.iter().any(|l| l != name && l.starts_with("inv")),
                "{l:?}"
            );
            assert!(whole || show_more(&l) == 1, "{what} with {left}");
            if whole && what == "file" {
                assert!(l.iter().any(|l| l == "EXE"), "{l:?}");
            }
            seen[usize::from(whole)] = true;
        }
        assert_eq!(seen, [true; 2]);
    }
}

/// An author's picture from another host costs what a picture costs; the
/// server's own avatars, which are small, do not.
#[test]
fn author_pictures_are_charged() {
    use super::fold::{PICTURE_COST, ROW_FOLDED_CHARS};
    // An icon missing from the loaded fonts is looked for in all of them.
    rustket_ui::probe::load_fonts();
    let ask = |icon: &dyn Fn(usize) -> String| {
        let fx = Fx::new();
        let one = |i: usize| MessageAttachment {
            author_name: Some("bot".into()),
            author_icon: Some(icon(i)),
            ..if i.is_multiple_of(2) {
                quote("q".into())
            } else {
                card("t".into())
            }
        };
        let msg = Message {
            id: "m1".into(),
            attachments: Some(
                (0..4)
                    .map(|i| MessageAttachment {
                        attachments: Some((0..100).map(|k| one(100 * i + k)).collect()),
                        ..one(1_000 + i)
                    })
                    .collect(),
            ),
            ..Message::default()
        };
        let l = labels(&msg, &fx);
        assert!(show_more(&l) >= 1);
        fx.images.queued()
    };
    let foreign = ask(&|i| format!("https://pics.example.org/{i}.png"));
    assert!(
        foreign > 0 && foreign <= ROW_FOLDED_CHARS / PICTURE_COST,
        "{foreign}"
    );
    assert!(ask(&|i| format!("/avatar/user{i}")) > foreign);
    // One picture for all cards is one fetch: the row pays for it once, and a
    // digest of 40 alerts is whole.
    let digest = |same: &dyn Fn(usize) -> MessageAttachment| Message {
        id: "m1".into(),
        attachments: Some((0..40).map(same).collect()),
        ..Message::default()
    };
    let icon = Some("https://pics.example.org/logo.png".to_owned());
    for (what, msg) in [
        ("icon", digest(&|i| alert(i, icon.as_deref()))),
        (
            "thumbnail",
            digest(&|i| MessageAttachment {
                thumb_url: icon.clone(),
                ..alert(i, None)
            }),
        ),
    ] {
        let fx = Fx::new();
        let l = labels(&msg, &fx);
        assert_eq!((alerts(&l), show_more(&l)), (40, 0), "{what}");
        assert_eq!(fx.images.queued(), 1, "{what}");
    }
}

/// The same picture shown again costs a card; one with a preview of its own
/// costs a picture.
#[test]
fn a_repeated_picture_costs_a_card() {
    // An icon missing from the loaded fonts is looked for in all of them.
    rustket_ui::probe::load_fonts();
    let shown = |preview: Option<&str>| {
        let fx = Fx::new();
        let msg = Message {
            id: "m1".into(),
            attachments: Some(vec![picture("logo.png", preview.map(Into::into)); 40]),
            ..Message::default()
        };
        let l = labels(&msg, &fx);
        assert_eq!(fx.images.queued(), 1);
        l.iter().filter(|l| *l == "logo.png").count()
    };
    assert_eq!(shown(None), 40);
    assert!(shown(Some("bm8gcGljdHVyZQ")) <= 34);
}

/// An alert as monitoring bots send them.
fn alert(i: usize, icon: Option<&str>) -> MessageAttachment {
    let field = |t: &str, v: &str| serde_json::json!({"title": t, "value": v, "short": true});
    serde_json::from_value(serde_json::json!({
        "author_name": "Alertmanager",
        "author_icon": icon,
        "title": format!("[FIRING] HighLatency on api-{i}"),
        "title_link": "https://alerts.example.org/1",
        "text": "p99 latency of the api is above 2 s for 10 minutes, see the runbook.",
        "color": "danger",
        "fields": [
            field("Severity", "critical"),
            field("Cluster", "eu-1"),
            field("Instance", &format!("api-{i}")),
            field("Since", "12:30"),
        ],
    }))
    .unwrap()
}

fn alerts(labels: &[String]) -> usize {
    labels.iter().filter(|l| l.starts_with("[FIRING]")).count()
}

/// A spoiler that ends behind what a folded row reads of a quote or of a
/// body without its tree stays a spoiler, and the row says it was cut.
#[test]
fn a_cut_spoiler_stays_hidden() {
    let fx = Fx::new();
    let text = format!("start {}||{}||", "a ".repeat(8_000), "secret ".repeat(400));
    let mut body = Message {
        id: "m1".into(),
        msg: text.clone(),
        ..Message::default()
    };
    body.bounded.md_dropped = true;
    let quoted = Message {
        id: "m1".into(),
        attachments: Some(vec![quote(text)]),
        ..Message::default()
    };
    let mut leaks = Vec::new();
    for (what, msg) in [("body", body), ("quote", quoted)] {
        let shown = copied(&msg, &fx);
        assert!(shown.contains("start"), "{what}");
        if shown.contains("secret") {
            leaks.push(what);
        }
        assert_eq!(show_more(&labels(&msg, &fx)), 1, "{what}");
    }
    assert!(leaks.is_empty(), "{leaks:?}");
}

/// A text that is mostly marks and is cut before the row is full says so too.
#[test]
fn a_cut_text_of_marks_says_so() {
    let fx = Fx::new();
    let text = "**b** ".repeat(6_000);
    let mut body = Message {
        id: "m1".into(),
        msg: text.clone(),
        ..Message::default()
    };
    body.bounded.md_dropped = true;
    let quoted = Message {
        id: "m1".into(),
        attachments: Some(vec![quote(text)]),
        ..Message::default()
    };
    for (what, msg) in [("body", body), ("quote", quoted)] {
        assert_eq!(show_more(&labels(&msg, &fx)), 1, "{what}");
    }
}

/// A spoiler keeps its index when parts left out before it are shown: the
/// one that was revealed stays revealed, and no other one is.
#[test]
fn spoilers_keep_their_index() {
    use super::fold::EXPAND_BODY;
    let hidden = |v: &str| serde_json::json!({"type": "SPOILER", "value": [plain(v)]});
    let cell = |v: serde_json::Value| serde_json::json!({"type": "TABLE_CELL", "value": [v]});
    let row = |v: Vec<serde_json::Value>| serde_json::json!({"type": "TABLE_ROW", "value": v});
    let table = |header: Vec<serde_json::Value>, rows: Vec<serde_json::Value>| serde_json::json!({"type": "TABLE", "value": {"header": header, "rows": rows}});
    // In a column, a row, the end of a cell and a list that are left out.
    let mut wide = vec![cell(plain("h")); 60];
    wide[55] = cell(hidden("SECRET"));
    let mut long = vec![row(vec![cell(plain("r"))]); 60];
    long[55] = row(vec![cell(hidden("SECRET"))]);
    let deep = serde_json::json!({"type": "TABLE_CELL",
        "value": [plain(&"x".repeat(2_000)), hidden("SECRET")]});
    let item = |v: serde_json::Value| serde_json::json!({"type": "LIST_ITEM", "value": [v]});
    let mut items = vec![item(plain("i")); 150];
    items[140] = item(hidden("SECRET"));
    let after = serde_json::json!({"type": "PARAGRAPH", "value": [hidden("harmless")]});
    for (name, md) in [
        (
            "columns",
            serde_json::json!([table(wide, vec![row(vec![cell(hidden("harmless"))])])]),
        ),
        (
            "rows",
            serde_json::json!([{"type": "QUOTE", "value": [table(vec![], long), after]}]),
        ),
        (
            "cell",
            serde_json::json!([table(vec![deep, cell(hidden("harmless"))], vec![])]),
        ),
        (
            "list",
            serde_json::json!([{"type": "QUOTE", "value": [
            {"type": "UNORDERED_LIST", "value": items}, after]}]),
        ),
    ] {
        let mut fx = Fx::new();
        let msg = with_md(md);
        fx.state.handle(&RenderMsg::ToggleSpoiler("m1".into(), 1));
        // A spoiler that is not revealed is not copied.
        let folded = copied(&msg, &fx);
        assert!(
            folded.contains("harmless") && !folded.contains("SECRET"),
            "{name}"
        );
        fx.state
            .handle(&RenderMsg::ShowMore("m1".into(), EXPAND_BODY));
        let shown = copied(&msg, &fx);
        assert!(
            shown.contains("harmless") && !shown.contains("SECRET"),
            "{name}"
        );
    }
    // Inside a spoiler that is revealed later.
    let mut fx = Fx::new();
    let inner = serde_json::json!({"type": "PARAGRAPH", "value": [hidden("SECRET")]});
    let msg = with_md(serde_json::json!([{"type": "SPOILER_BLOCK", "value": [inner]}, after]));
    fx.state.handle(&RenderMsg::ToggleSpoiler("m1".into(), 2));
    assert!(copied(&msg, &fx).contains("harmless"));
    fx.state.handle(&RenderMsg::ToggleSpoiler("m1".into(), 0));
    let shown = copied(&msg, &fx);
    assert!(
        shown.contains("harmless") && !shown.contains("SECRET"),
        "{shown}"
    );
    // In a card that is collapsed.
    let mut fx = Fx::new();
    let of = |v: serde_json::Value| MessageAttachment {
        title: Some("title".into()),
        md: Some(serde_json::from_value(serde_json::json!([v])).unwrap()),
        ..Default::default()
    };
    let nest = MessageAttachment {
        attachments: Some(vec![of(inner.clone())]),
        ..of(inner)
    };
    let msg = Message {
        id: "m1".into(),
        attachments: Some(vec![nest, of(after)]),
        ..Message::default()
    };
    fx.state
        .handle(&RenderMsg::ToggleSpoiler("m1".into(), 300_000));
    for _ in 0..2 {
        let shown = copied(&msg, &fx);
        assert!(
            shown.contains("harmless") && !shown.contains("SECRET"),
            "{shown}"
        );
        fx.state.handle(&RenderMsg::ToggleCollapsed("m1".into(), 0));
    }
}

/// The last table row before the budget ends has all its cells.
#[test]
fn a_cut_table_has_whole_rows() {
    let fx = Fx {
        interactive: false,
        ..Fx::new()
    };
    let cell = || serde_json::json!({"type": "TABLE_CELL", "value": []});
    // Columns that do not divide what is left of the budget.
    for columns in [7, 10, 33] {
        let row = serde_json::json!({"type": "TABLE_ROW", "value": vec![cell(); columns]});
        let table =
            serde_json::json!({"type": "TABLE", "value": {"header": [], "rows": vec![row; 50]}});
        let l = labels(&with_md(vec![table; 10].into()), &fx);
        assert_eq!(show_more(&l), 1);
        assert_eq!((l.len() - 1) % columns, 0, "{columns}");
    }
}

/// A long list folded by its height leaves the budget to what comes after it.
#[test]
fn a_long_list_leaves_the_attachments() {
    use super::fold::{EXPAND_BODY, FOLDED_ITEMS};
    let item = |i: usize| serde_json::json!({"type": "LIST_ITEM", "value": [plain(&format!("item{i:<12}"))]});
    let task = |i: usize| serde_json::json!({"type": "TASK", "status": false, "value": [plain(&format!("item{i:<12}"))]});
    let para = |i: usize| para(&format!("item{i:<12}"));
    for (ty, items) in [
        ("UNORDERED_LIST", (0..330).map(item).collect::<Vec<_>>()),
        ("TASKS", (0..330).map(task).collect()),
        ("QUOTE", (0..330).map(para).collect()),
    ] {
        let mut fx = Fx::new();
        let msg = Message {
            attachments: Some(vec![quote("quoted".into()), picture("shot.png", None)]),
            ..with_md(serde_json::json!([{"type": ty, "value": items}]))
        };
        let shown = copied(&msg, &fx);
        assert_eq!(shown.matches("item").count(), FOLDED_ITEMS, "{ty}");
        assert!(shown.contains("quoted"), "{ty}");
        let l = labels(&msg, &fx);
        assert!(l.iter().any(|l| l == "shot.png"), "{ty}");
        assert_eq!(show_more(&l), 1, "{ty}");
        fx.state
            .handle(&RenderMsg::ShowMore("m1".into(), EXPAND_BODY));
        assert_eq!(copied(&msg, &fx).matches("item").count(), 330, "{ty}");
        assert_eq!(show_more(&labels(&msg, &fx)), 0, "{ty}");
    }
}

/// A file card costs a card and its name; what stands after the last dot is
/// shown only when it is an extension.
#[test]
fn file_cards_are_charged() {
    use super::fold::{CARD_COST, ROW_FOLDED_CHARS};
    let fx = Fx::new();
    let msg = |files: Vec<MessageAttachment>| Message {
        id: "m1".into(),
        attachments: Some(files),
        ..Message::default()
    };
    let l = labels(
        &msg(vec![file(&format!("a.{}", "x".repeat(990))); 400]),
        &fx,
    );
    let shown: usize = l.iter().map(|l| count(l, 'x') + count(l, 'X')).sum();
    assert!(shown <= ROW_FOLDED_CHARS, "{shown}");
    assert!(show_more(&l) >= 1);
    // Cards with next to no name.
    let l = labels(&msg(vec![file("n"); 512]), &fx);
    let cards = l.iter().filter(|l| *l == "n").count();
    assert_eq!(cards, ROW_FOLDED_CHARS / (CARD_COST + 1));
    assert!(cards <= 240, "{cards}");
    // An ordinary one.
    let l = labels(&msg(vec![file("report.pdf")]), &fx);
    assert!(l.iter().any(|l| l == "report.pdf") && l.iter().any(|l| l == "PDF"));
    assert_eq!(show_more(&l), 0);
}

/// Fields, nested cards and quotes' names take from the row as well.
#[test]
fn the_parts_of_a_card_are_charged() {
    use super::fold::{BLOCK_COST, ROW_FOLDED_CHARS};
    let fx = Fx::new();
    let one = |a: MessageAttachment| Message {
        id: "m1".into(),
        attachments: Some(vec![a]),
        ..Message::default()
    };
    let fields: Vec<_> = (0..5_000)
        .map(|_| serde_json::json!({"title": "", "value": "", "short": true}))
        .collect();
    let card: MessageAttachment =
        serde_json::from_value(serde_json::json!({"fields": fields})).unwrap();
    let l = labels(&one(card), &fx);
    // Two texts a field.
    assert!(
        l.len() <= 2 * ROW_FOLDED_CHARS / BLOCK_COST + 10,
        "{}",
        l.len()
    );
    let named = MessageAttachment {
        author_name: Some("n".repeat(1_000)),
        ..quote(String::new())
    };
    let nest = MessageAttachment {
        attachments: Some(vec![named; 128]),
        ..quote("outer".into())
    };
    let l = labels(&one(nest), &fx);
    let shown: usize = l.iter().map(|l| count(l, 'n')).sum();
    assert!(shown <= ROW_FOLDED_CHARS + 200, "{shown}");
}

/// The language of a code block is part of the row's text.
#[test]
fn a_code_language_is_charged() {
    let fx = Fx {
        interactive: false,
        ..Fx::new()
    };
    let code = serde_json::json!({"type": "CODE", "language": "w".repeat(255), "value": []});
    let l = labels(&with_md(vec![code; 400].into()), &fx);
    let shown: usize = l.iter().map(|l| count(l, 'w')).sum();
    assert!(shown <= super::fold::ROW_FOLDED_CHARS, "{shown}");
}

/// Expanding a body of many short lines does not hide what stands after it.
#[test]
fn an_expanded_body_leaves_the_attachments() {
    use super::fold::EXPAND_BODY;
    let mut fx = Fx::new();
    let lines: Vec<_> = (0..450).map(|i| para(&format!("host{i}"))).collect();
    let msg = Message {
        attachments: Some(vec![quote("quoted".into())]),
        ..with_md(lines.into())
    };
    assert!(copied(&msg, &fx).contains("quoted"));
    fx.state
        .handle(&RenderMsg::ShowMore("m1".into(), EXPAND_BODY));
    let shown = copied(&msg, &fx);
    assert!(shown.contains("host449") && shown.contains("quoted"));
}

/// Messages as large as people send them (5,000 characters of text, the
/// server's default limit) are whole; what folded by its height is whole
/// after one "Show more".
#[test]
fn large_ordinary_messages_are_whole() {
    use super::fold::EXPAND_BODY;
    let words = |n: usize| "word ".repeat(n);
    let mut fx = Fx::new();
    // Ten pictures (the web client's limit), 5,000 characters, three quotes.
    let mut attachments: Vec<_> = (0..10)
        .map(|i| picture(&format!("photo-{i}.png"), None))
        .collect();
    attachments.extend((0..3).map(|_| quote(words(200))));
    let msg = Message {
        attachments: Some(attachments),
        ..with_md(serde_json::json!([para(&words(1_000))]))
    };
    let l = labels(&msg, &fx);
    assert_eq!(l.iter().filter(|l| l.starts_with("photo-")).count(), 10);
    assert_eq!(count(&copied(&msg, &fx), 'w'), 1_000 + 3 * 200);
    // Only the body's own fold.
    assert_eq!(show_more(&l), 1);
    // A table of 50 rows and 10 columns.
    let cell = |v: &str| serde_json::json!({"type": "TABLE_CELL", "value": [plain(v)]});
    let row = serde_json::json!({"type": "TABLE_ROW", "value": vec![cell("12345678"); 10]});
    let msg = with_md(serde_json::json!([{"type": "TABLE", "value": {
        "header": vec![cell("name"); 10], "rows": vec![row; 50]}}]));
    assert_eq!(copied(&msg, &fx).matches("12345678").count(), 500);
    // A list of 280 items of 17 characters.
    let item = |i: usize| serde_json::json!({"type": "LIST_ITEM", "value": [plain(&format!("item {i:<12}"))]});
    let msg = with_md(serde_json::json!([{"type": "UNORDERED_LIST",
        "value": (0..280).map(item).collect::<Vec<_>>()}]));
    fx.state
        .handle(&RenderMsg::ShowMore("m1".into(), EXPAND_BODY));
    assert_eq!(copied(&msg, &fx).matches("item").count(), 280);
    fx.state
        .handle(&RenderMsg::ToggleExpanded("m1".into(), EXPAND_BODY));
    // 1,600 lines of three characters: folded, then whole.
    let msg = with_md((0..1_600).map(|_| para("abc")).collect::<Vec<_>>().into());
    fx.state
        .handle(&RenderMsg::ShowMore("m1".into(), EXPAND_BODY));
    assert_eq!(copied(&msg, &fx).matches("abc").count(), 1_600);
    assert_eq!(show_more(&labels(&msg, &fx)), 0);
    // An app's card with 20 fields.
    let fields: Vec<_> = (0..20)
        .map(|i| serde_json::json!({"title": format!("Field {i}"), "value": words(10), "short": true}))
        .collect();
    let card: MessageAttachment = serde_json::from_value(
        serde_json::json!({"title": "Build", "text": words(400), "fields": fields}),
    )
    .unwrap();
    let msg = Message {
        id: "m2".into(),
        attachments: Some(vec![card]),
        ..Message::default()
    };
    assert_eq!(count(&copied(&msg, &fx), 'w'), 400 + 200);
    assert_eq!(show_more(&labels(&msg, &fx)), 0);
}

/// "Copy" of a code block gives the characters that are shown: no direction
/// control, line ends and tabs as written.
#[test]
fn copied_code_is_the_shown_code() {
    let line = |t: &str| {
        serde_json::json!({
            "type": "CODE_LINE", "value": {"type": "PLAIN_TEXT", "value": t}
        })
    };
    let m = with_md(serde_json::json!([{
        "type": "CODE", "language": "ru\u{202E}st",
        "value": [line("a\u{202E} = \u{2066}b\u{2069};"), line("\tif c {\u{200F}"), line("x\u{2029}y")],
    }]));
    let fx = Fx::new();
    let shown = copied(&m, &fx);
    rust_i18n::set_locale("en");
    let label = crate::i18n::t!("room_render.copy").into_owned();
    let messages = crate::tree_probe::click_text(message_body_with(&m, &fx.rc()), &label).unwrap();
    let [RenderMsg::Copy(code)] = &messages[..] else {
        panic!("{} messages", messages.len());
    };
    assert_eq!(code, "a = b;\n\tif c {\u{200F}\nx\ny");
    assert_eq!(shown.trim_end(), code);
    assert!(labels(&m, &fx).contains(&"rust".to_owned()));
}
