//! Helpers of the overflow tests here and in `rustket`: long contents, a
//! layout check for plain texts and a pixel check for any widget. Built for
//! tests and the `testing` feature only.

use iced::advanced::Renderer as _;
use iced::advanced::layout::{Layout, Limits, Node};
use iced::advanced::renderer::{Headless as _, Style};
use iced::advanced::text::Paragraph as _;
use iced::advanced::widget::Tree;
use iced::advanced::widget::tree::Tag;
use iced::{Element, Rectangle, Size, Vector, mouse};

use crate::theme::{Mode, active_tokens};

/// Width right of the view that [`check`] looks at.
pub const MARGIN: f32 = 120.0;

/// The long contents every overflow test lays out, with a name for the
/// failure message.
pub fn long_contents() -> Vec<(&'static str, String)> {
    vec![
        (
            "latin word",
            "Konstantinopolsky".repeat(18).chars().take(300).collect(),
        ),
        (
            "cyrillic words",
            "Константин Константинопольский "
                .repeat(10)
                .chars()
                .take(300)
                .collect(),
        ),
        ("hebrew", "שלום עולם ".repeat(10)),
        (
            "controls",
            "Alpha\nBeta\tGamma \u{202E}gnp.exe\u{202C} \u{2066}isolate\u{2069}\r\nend".to_owned(),
        ),
        ("emoji", "😀🎉👍🏽👩‍💻🇷🇺".repeat(10)),
        ("huge", "Long text ".repeat(1000)),
        ("empty", String::new()),
    ]
}

/// [`long_contents`] without the 10,000 characters, for plain wrapping
/// texts, which shape everything they hold.
pub fn wrapping_contents() -> Vec<(&'static str, String)> {
    long_contents()
        .into_iter()
        .filter(|(n, _)| *n != "huge")
        .collect()
}

/// Registers the bundled fonts once, as the app does at startup: widths
/// must not depend on the machine's fonts.
pub fn load_fonts() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if let Ok(mut fonts) = iced::advanced::graphics::text::font_system().write() {
            for f in crate::fonts() {
                fonts.load_font(f);
            }
        }
    });
}

type Plain = iced::advanced::text::paragraph::Plain<
    <iced::Renderer as iced::advanced::text::Renderer>::Paragraph,
>;

/// Contents of the plain texts under `tree` laid out narrower than their
/// content (an unwrapped line, an unbreakable word, a squeezed icon): such a
/// text is drawn past its bounds, unclipped.
pub fn overdrawn(tree: &Tree) -> Vec<String> {
    fn walk(tree: &Tree, out: &mut Vec<String>) {
        if tree.tag == Tag::of::<Plain>() {
            let p = tree.state.downcast_ref::<Plain>();
            if drawn_width(p.raw().buffer()) > p.raw().bounds().width + 0.5 {
                out.push(p.content().to_owned());
            }
        }
        for c in &tree.children {
            walk(c, out);
        }
    }
    let mut out = Vec::new();
    walk(tree, &mut out);
    out
}

/// Width of the widest line without the blanks at its ends: after a word that
/// just fits, the blank can stand past the bounds, and nothing of it is seen.
fn drawn_width(buffer: &iced::advanced::graphics::text::cosmic_text::Buffer) -> f32 {
    buffer
        .layout_runs()
        .map(|run| {
            let (left, right) = run
                .glyphs
                .iter()
                .filter(|g| {
                    run.text
                        .get(g.start..g.end)
                        .is_none_or(|t| !t.trim().is_empty())
                })
                .fold((f32::MAX, f32::MIN), |(left, right), g| {
                    (left.min(g.x), right.max(g.x + g.w))
                });
            (right - left).max(0.0)
        })
        .fold(0.0, f32::max)
}

/// Absolute bounds of the node reached from `node` through the child
/// indices `path`.
pub fn bounds_at(node: &Node, path: &[usize]) -> Option<Rectangle> {
    let mut n = node;
    let mut bounds = node.bounds();
    for &i in path {
        let child = n.children().get(i)?;
        bounds = child.bounds() + Vector::new(bounds.x, bounds.y);
        n = child;
    }
    Some(bounds)
}

/// What [`check`] found.
pub struct Overflow {
    /// The view's layout in a box `width` wide.
    pub node: Node,
    /// See [`overdrawn`].
    pub overdrawn: Vec<String>,
    /// Pixels right of `width` (past one column of anti-aliasing) that differ
    /// from an empty picture.
    pub ink_beyond: usize,
}

/// Lays `view` out at most `width` x `height`, then draws it (light theme)
/// in a picture [`MARGIN`] wider. The pixel check works for every widget
/// kind; a shadow (`style::container_popover`) counts as ink, so views
/// with one are checked with `overdrawn` and bounds only.
pub fn check<'a, M>(
    renderer: &mut iced::Renderer,
    view: impl Into<Element<'a, M>>,
    width: f32,
    height: f32,
) -> Overflow {
    load_fonts();
    let mut el = view.into();
    let mut tree = Tree::new(&el);
    let node = el.as_widget_mut().layout(
        &mut tree,
        renderer,
        &Limits::new(Size::ZERO, Size::new(width, height)),
    );
    let overdrawn = overdrawn(&tree);
    let size = Size::new(
        (width + MARGIN).ceil() as u32,
        node.size().height.ceil().max(1.0) as u32,
    );
    let mode = Mode::Light;
    let theme = crate::theme(mode);
    let style = Style {
        text_color: active_tokens(mode).text_primary,
    };
    // A blank picture is all clear colour: one pixel of it is enough.
    let blank = picture(renderer, Size::new(1, 1), |_, _| {});
    let drawn = picture(renderer, size, |r, viewport| {
        el.as_widget().draw(
            &tree,
            r,
            &theme,
            &style,
            Layout::new(&node),
            mouse::Cursor::Unavailable,
            viewport,
        );
    });
    let from = width.ceil() as usize + 1;
    let row = size.width as usize;
    let ink_beyond = drawn
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .filter(|(i, px)| i % row >= from && Some(&px[..]) != blank.get(..4))
        .count();
    Overflow {
        node,
        overdrawn,
        ink_beyond,
    }
}

fn picture(
    renderer: &mut iced::Renderer,
    size: Size<u32>,
    draw: impl FnOnce(&mut iced::Renderer, &Rectangle),
) -> Vec<u8> {
    let viewport = Rectangle::with_size(Size::new(size.width as f32, size.height as f32));
    renderer.reset(viewport);
    draw(renderer, &viewport);
    renderer.screenshot(size, 1.0, active_tokens(Mode::Light).surface_room)
}

/// The CPU renderer of this crate's tests.
#[cfg(test)]
pub(crate) fn renderer() -> iced::Renderer {
    load_fonts();
    iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
        crate::theme::font_regular(),
        iced::Pixels(crate::theme::TEXT_BODY),
    ))
}

#[cfg(test)]
mod tests {
    use iced::widget::{container, text};

    use super::*;

    // The two checks see the defect they exist for: an unwrapped line wider
    // than its box.
    #[test]
    fn an_unclipped_long_line_is_seen() {
        let r = &mut renderer();
        let line = || -> Element<'static, ()> {
            container(text("W".repeat(60)).wrapping(text::Wrapping::None)).into()
        };
        let o = check(r, line(), 120.0, 60.0);
        assert_eq!(o.overdrawn.len(), 1);
        assert!(o.ink_beyond > 0);
        let clipped: Element<'static, ()> = container(line()).clip(true).into();
        let o = check(r, clipped, 120.0, 60.0);
        assert_eq!(o.ink_beyond, 0);
    }

    /// Thai has no blanks between words: the one after a sentence is often
    /// past the width that its last word still fits.
    #[test]
    fn a_blank_past_the_width_is_not_drawn() {
        let r = &mut renderer();
        let mut past = 0;
        for half in 200..500 {
            let width = half as f32 / 2.0;
            let view: Element<'static, ()> =
                text("ยังโหลดรายละเอียดของห้องนี้ไม่เสร็จ การส่งจะหยุดไว้ชั่วคราว")
                    .wrapping(text::Wrapping::WordOrGlyph)
                    .into();
            let mut view = view;
            let mut tree = Tree::new(&view);
            let limits = Limits::new(Size::ZERO, Size::new(width, 200.0));
            let node = view.as_widget_mut().layout(&mut tree, r, &limits);
            let p = tree.state.downcast_ref::<Plain>();
            if p.min_width() > node.size().width + 0.5 {
                past += 1;
                let o = check(r, view, width, 200.0);
                assert!(o.overdrawn.is_empty(), "at {width}");
                assert_eq!(o.ink_beyond, 0, "at {width}");
            }
        }
        assert!(past > 0, "no blank stood past the width");
    }
}
