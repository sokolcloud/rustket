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

/// Renders without interaction state (the omnichannel history) keep the
/// budget; their "Show more" is inert.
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
