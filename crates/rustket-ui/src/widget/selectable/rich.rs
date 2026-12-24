//! The text block: renders spans exactly like `iced::widget::rich_text`
//! (fonts, colours, sizes, span backgrounds, underlines, links) and draws the
//! selection its [`Scope`](super::Scope) gives it.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Renderer as _};
use iced::advanced::text::{Paragraph as _, Renderer as _, Span};
use iced::advanced::widget::{Operation, Tree, Widget, tree};
use iced::advanced::{Clipboard, Shell};
use iced::alignment;
use iced::widget::text::{Alignment, LineHeight, Shaping, Wrapping};
use iced::{
    Color, Element, Event, Font, Length, Pixels, Point, Rectangle, Size, Theme, Vector, mouse,
};

use super::DRAG_THRESHOLD;
use super::core::{Core, Paragraph, normalize_breaks};
use crate::theme::tokens;

/// A selectable rich text block (see the module docs).
pub struct Rich<'a, Link, Message> {
    spans: Vec<Span<'static, Link, Font>>,
    size: Option<Pixels>,
    line_height: LineHeight,
    width: Length,
    height: Length,
    font: Option<Font>,
    color: Option<Color>,
    align_x: Alignment,
    align_y: alignment::Vertical,
    wrapping: Wrapping,
    prefix: Option<String>,
    joiner: &'static str,
    on_link_click: Option<Box<dyn Fn(Link) -> Message + 'a>>,
}

/// A selectable rich text block of `spans`. Line separators in the spans are
/// normalised to `\n`.
pub fn rich<'a, Link, Message>(spans: Vec<Span<'static, Link, Font>>) -> Rich<'a, Link, Message>
where
    Link: Clone + 'static,
{
    let spans = spans
        .into_iter()
        .map(|mut s| {
            if let std::borrow::Cow::Owned(t) = normalize_breaks(&s.text) {
                s.text = t.into();
            }
            s
        })
        .collect();
    Rich {
        spans,
        size: None,
        line_height: LineHeight::default(),
        width: Length::Shrink,
        height: Length::Shrink,
        font: None,
        color: None,
        align_x: Alignment::Default,
        align_y: alignment::Vertical::Top,
        wrapping: Wrapping::default(),
        prefix: None,
        joiner: "\n",
        on_link_click: None,
    }
}

impl<'a, Link: Clone + 'static, Message> Rich<'a, Link, Message> {
    pub fn size(mut self, size: impl Into<Pixels>) -> Self {
        self.size = Some(size.into());
        self
    }

    pub fn line_height(mut self, line_height: impl Into<LineHeight>) -> Self {
        self.line_height = line_height.into();
        self
    }

    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    /// Default font of spans without their own.
    pub fn font(mut self, font: Font) -> Self {
        self.font = Some(font);
        self
    }

    /// Default colour of spans without their own (else the theme's text colour).
    pub fn color(mut self, color: impl Into<Color>) -> Self {
        self.color = Some(color.into());
        self
    }

    pub fn align_x(mut self, alignment: impl Into<Alignment>) -> Self {
        self.align_x = alignment.into();
        self
    }

    pub fn align_y(mut self, alignment: impl Into<alignment::Vertical>) -> Self {
        self.align_y = alignment.into();
        self
    }

    pub fn wrapping(mut self, wrapping: Wrapping) -> Self {
        self.wrapping = wrapping;
        self
    }

    /// Text put before this block's copy when the selection includes its
    /// start (e.g. `"• "` for a list item).
    pub fn copy_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = Some(prefix.into());
        self
    }

    /// Separator between the previous block's copied text and this one
    /// (default `"\n"`; `"\t"` for table cells of one row).
    pub fn joiner(mut self, joiner: &'static str) -> Self {
        self.joiner = joiner;
        self
    }

    /// Message for a clicked link (a press and release on the same link
    /// without dragging).
    pub fn on_link_click(mut self, f: impl Fn(Link) -> Message + 'a) -> Self {
        self.on_link_click = Some(Box::new(f));
        self
    }

    fn origin(&self, core: &Core, bounds: Rectangle) -> Vector {
        let min = core.paragraph.min_bounds();
        bounds.anchor(min, core.paragraph.align_x(), core.paragraph.align_y()) - bounds.position()
    }
}

/// Byte ranges of the concealed spans: text drawn in the colour of its own
/// opaque background (hidden spoilers) is not selectable, so a selection
/// neither reveals nor copies it.
fn concealed_ranges<Link>(spans: &[Span<'static, Link, Font>]) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut at = 0;
    for s in spans {
        let len = s.text.len();
        let hidden = s.color.is_some_and(|c| {
            c.a > 0.0
                && s.highlight
                    .is_some_and(|h| h.background == iced::Background::Color(c))
        });
        if hidden && len > 0 {
            out.push(at..at + len);
        }
        at += len;
    }
    out
}

/// Where the text of each span is drawn, relative to the paragraph origin:
/// span index and rectangle, one per line and per run of adjacent glyphs, by
/// index. One pass over the glyphs, whatever the number of spans. The glyphs of
/// a right-to-left run come from the right.
fn span_regions(paragraph: &Paragraph) -> Vec<(usize, Rectangle)> {
    let mut out: Vec<(usize, Rectangle)> = Vec::new();
    for run in paragraph.buffer().layout_runs() {
        for g in run.glyphs {
            #[cfg(test)]
            tests::GLYPHS_READ.with(|n| n.set(n.get() + 1));
            let y = run.line_top + g.y;
            match out.last_mut() {
                Some((index, r)) if *index == g.metadata && r.y == y => {
                    let right = (r.x + r.width).max(g.x + g.w);
                    r.x = r.x.min(g.x);
                    r.width = right - r.x;
                }
                _ => out.push((
                    g.metadata,
                    Rectangle::new(
                        Point::new(g.x, y),
                        Size::new(g.w, g.line_height_opt.unwrap_or(run.line_height)),
                    ),
                )),
            }
        }
    }
    // Stable: the rectangles of one span stay in the order of its lines.
    out.sort_by_key(|(index, _)| *index);
    out
}

/// The rectangles of span `index` in `regions` ([`span_regions`]).
fn regions_of(regions: &[(usize, Rectangle)], index: usize) -> &[(usize, Rectangle)] {
    let from = regions.partition_point(|(i, _)| *i < index);
    let len = regions[from..].partition_point(|(i, _)| *i == index);
    &regions[from..from + len]
}

struct State<Link> {
    core: Core,
    spans: Vec<Span<'static, Link, Font>>,
    /// [`span_regions`] of the paragraph as it is laid out, once a span had a
    /// background or a line.
    regions: Option<Vec<(usize, Rectangle)>>,
    hovered: Option<usize>,
    /// Link span pressed and where (a drag cancels the click).
    pressed: Option<(usize, Point)>,
}

impl<Link: Clone + 'static, Message> Widget<Message, Theme, iced::Renderer>
    for Rich<'_, Link, Message>
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State<Link>>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::<Link> {
            core: Core {
                joiner: "\n",
                ..Core::default()
            },
            spans: Vec::new(),
            regions: None,
            hovered: None,
            pressed: None,
        })
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, self.height)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let state = tree.state.downcast_mut::<State<Link>>();
        state.core.prefix.clone_from(&self.prefix);
        state.core.joiner = self.joiner;
        let node = layout::sized(limits, self.width, self.height, |limits| {
            let bounds = limits.max();
            let size = self.size.unwrap_or_else(|| renderer.default_size());
            let font = self.font.unwrap_or_else(|| renderer.default_font());
            let text = iced::advanced::Text {
                content: (),
                bounds,
                size,
                line_height: self.line_height,
                font,
                align_x: self.align_x,
                align_y: self.align_y,
                shaping: Shaping::Advanced,
                wrapping: self.wrapping,
            };
            let mut changed = true;
            if state.spans != self.spans {
                state.core.paragraph =
                    Paragraph::with_spans(text.with_content(self.spans.as_slice()));
                state.spans.clone_from(&self.spans);
                state
                    .core
                    .set_text(self.spans.iter().map(|s| s.text.as_ref()).collect());
            } else {
                match state.core.paragraph.compare(text) {
                    iced::advanced::text::Difference::None => changed = false,
                    iced::advanced::text::Difference::Bounds => {
                        state.core.paragraph.resize(bounds);
                    }
                    iced::advanced::text::Difference::Shape => {
                        state.core.paragraph =
                            Paragraph::with_spans(text.with_content(self.spans.as_slice()));
                    }
                }
            }
            if changed {
                state.regions = None;
            }
            // Spans that differ only in their background, lines or link are
            // equal: these are read from the new ones. A link gets its line
            // when the pointer is on it.
            state.core.concealed = concealed_ranges(&self.spans);
            if state.regions.is_none()
                && self.spans.iter().any(|s| {
                    s.highlight.is_some() || s.underline || s.strikethrough || s.link.is_some()
                })
            {
                state.regions = Some(span_regions(&state.core.paragraph));
            }
            state.core.paragraph.min_bounds()
        });
        let bounds = Rectangle::new(Point::ORIGIN, node.size());
        state.core.size = node.size();
        state.core.origin = self.origin(&state.core, bounds);
        node
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        _renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        let state = tree.state.downcast_mut::<State<Link>>();
        operation.text(None, layout.bounds(), &state.core.text);
        operation.custom(None, layout.bounds(), &mut state.core);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        let Event::Mouse(mouse_event) = event else {
            return;
        };
        let state = tree.state.downcast_mut::<State<Link>>();
        if matches!(mouse_event, mouse::Event::ButtonPressed(_)) {
            state.core.link_press = false;
        }
        let bounds = layout.bounds();
        let origin = bounds.position() + state.core.origin;
        // Scopes read this to hit test the block, also outside its bounds.
        state.core.cursor = cursor
            .land()
            .position()
            .map(|p| p - (origin - Point::ORIGIN));
        if self.on_link_click.is_none() {
            return;
        }
        let was = state.hovered;
        state.hovered = cursor
            .position_over(bounds)
            .and_then(|p| state.core.paragraph.hit_span(p - (origin - Point::ORIGIN)))
            .filter(|&i| self.spans.get(i).is_some_and(|s| s.link.is_some()));
        if was != state.hovered {
            shell.request_redraw();
        }
        match mouse_event {
            mouse::Event::ButtonPressed(mouse::Button::Left) => {
                state.pressed = state.hovered.zip(cursor.position());
                state.core.link_press = state.pressed.is_some();
                if state.pressed.is_some() {
                    // Not a press on what is around the text (rows that open
                    // on press); the scope still starts a selection here.
                    shell.capture_event();
                }
            }
            mouse::Event::CursorMoved { .. } => {
                // The press point is in the cursor's (scroll-translated)
                // coordinates; the event's position is in window coordinates.
                if let (Some((_, at)), Some(now)) = (state.pressed, cursor.land().position())
                    && at.distance(now) > DRAG_THRESHOLD
                {
                    state.pressed = None;
                }
            }
            mouse::Event::ButtonReleased(mouse::Button::Left) => {
                if let Some((span, _)) = state.pressed.take()
                    && state.hovered == Some(span)
                    && let Some(link) = self.spans.get(span).and_then(|s| s.link.clone())
                    && let Some(on_click) = &self.on_link_click
                {
                    shell.publish(on_click(link));
                    shell.capture_event();
                }
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<State<Link>>();
        if state.hovered.is_some() && self.on_link_click.is_some() {
            return mouse::Interaction::Pointer;
        }
        let over_text = cursor.position_over(layout.bounds()).is_some_and(|p| {
            let local = p - (layout.position() + state.core.origin - Point::ORIGIN);
            let min = state.core.paragraph.min_bounds();
            local.x >= 0.0 && local.y >= 0.0 && local.x <= min.width && local.y <= min.height
        });
        if state.core.scoped && over_text {
            mouse::Interaction::Text
        } else {
            mouse::Interaction::None
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        defaults: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        if !bounds.intersects(viewport) {
            return;
        }
        let state = tree.state.downcast_ref::<State<Link>>();
        let core = &state.core;
        let translation = bounds.position() - Point::ORIGIN + core.origin;
        let text_color = self.color.unwrap_or(defaults.text_color);
        let default_size = self.size.unwrap_or_else(|| renderer.default_size());

        for (index, span) in self.spans.iter().enumerate() {
            let hovered = self.on_link_click.is_some() && state.hovered == Some(index);
            if span.highlight.is_none() && !span.underline && !span.strikethrough && !hovered {
                continue;
            }
            let regions = regions_of(state.regions.as_deref().unwrap_or_default(), index);
            if let Some(highlight) = span.highlight {
                for (_, r) in regions {
                    let r = Rectangle::new(
                        r.position() - Vector::new(span.padding.left, span.padding.top),
                        r.size() + Size::new(span.padding.x(), span.padding.y()),
                    );
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: r + translation,
                            border: highlight.border,
                            ..renderer::Quad::default()
                        },
                        highlight.background,
                    );
                }
            }
            if span.underline || span.strikethrough || hovered {
                let size = span.size.unwrap_or(default_size);
                let line_height = span
                    .line_height
                    .unwrap_or(self.line_height)
                    .to_absolute(size);
                let color = span.color.unwrap_or(text_color);
                let baseline =
                    translation + Vector::new(0.0, size.0 + (line_height.0 - size.0) / 2.0);
                let mut line = |dy: f32| {
                    for (_, r) in regions {
                        renderer.fill_quad(
                            renderer::Quad {
                                bounds: Rectangle::new(
                                    r.position() + baseline - Vector::new(0.0, dy),
                                    Size::new(r.width, 1.0),
                                ),
                                ..renderer::Quad::default()
                            },
                            color,
                        );
                    }
                };
                if span.underline || hovered {
                    line(size.0 * 0.08);
                }
                if span.strikethrough {
                    line(size.0 / 2.0);
                }
            }
        }

        if let Some(sel) = &core.selection {
            let color = tokens(theme).selection;
            for r in core.rects(sel) {
                renderer.fill_quad(
                    renderer::Quad {
                        bounds: r + translation,
                        ..renderer::Quad::default()
                    },
                    color,
                );
            }
        }

        renderer.fill_paragraph(
            &core.paragraph,
            bounds.position() + core.origin,
            text_color,
            *viewport,
        );
    }
}

impl<'a, Link, Message> From<Rich<'a, Link, Message>>
    for Element<'a, Message, Theme, iced::Renderer>
where
    Link: Clone + 'static,
    Message: 'a,
{
    fn from(r: Rich<'a, Link, Message>) -> Self {
        Element::new(r)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::cell::Cell;

    use iced::advanced::renderer::Style;
    use iced::widget::span;

    use super::*;

    thread_local! {
        /// Glyphs [`span_regions`] has read.
        pub(super) static GLYPHS_READ: Cell<usize> = const { Cell::new(0) };
    }

    type Block = Rich<'static, String, ()>;

    fn renderer() -> iced::Renderer {
        iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(Font::DEFAULT, Pixels(14.0)))
    }

    fn lay_out(
        block: &mut Block,
        tree: &mut Tree,
        renderer: &iced::Renderer,
        width: f32,
    ) -> layout::Node {
        let limits = layout::Limits::new(Size::ZERO, Size::new(width, f32::INFINITY));
        block.layout(tree, renderer, &limits)
    }

    fn state(tree: &Tree) -> &State<String> {
        tree.state.downcast_ref()
    }

    /// Drawing asks for the places of 2,000 highlighted spans; the glyphs are
    /// read for them once, at the layout.
    #[test]
    fn span_bounds_read_the_glyphs_once() {
        // A font that another test loads meanwhile shapes every text anew.
        let version = || {
            iced::advanced::graphics::text::font_system()
                .read()
                .unwrap()
                .version()
        };
        loop {
            let before = version();
            let (read, glyphs) = glyphs_read();
            if version() == before {
                assert_eq!(read, glyphs);
                break;
            }
        }
    }

    /// Glyphs read by four layouts and three drawings, and glyphs there are.
    fn glyphs_read() -> (usize, usize) {
        let mut renderer = renderer();
        let mut block: Block = rich(
            (0..2_000)
                .map(|i| span(format!("s{i} ")).background(Color::BLACK))
                .collect(),
        )
        .on_link_click(|_| ());
        let mut tree = Tree::new(&block as &dyn Widget<(), Theme, iced::Renderer>);
        GLYPHS_READ.with(|n| n.set(0));
        let node = lay_out(&mut block, &mut tree, &renderer, 400.0);
        let glyphs: usize = state(&tree)
            .core
            .paragraph
            .buffer()
            .layout_runs()
            .map(|r| r.glyphs.len())
            .sum();
        assert!(glyphs > 2_000, "{glyphs}");
        for _ in 0..3 {
            // Nothing changed: the layout keeps what it has.
            lay_out(&mut block, &mut tree, &renderer, 400.0);
            block.draw(
                &tree,
                &mut renderer,
                &Theme::Light,
                &Style {
                    text_color: Color::BLACK,
                },
                Layout::new(&node),
                mouse::Cursor::Unavailable,
                &Rectangle::with_size(Size::new(400.0, 1e6)),
            );
        }
        (GLYPHS_READ.with(Cell::get), glyphs)
    }

    /// A text whose words stay and whose decoration changes is drawn with the
    /// new one, and a cover put over it conceals it.
    #[test]
    fn a_new_decoration_is_drawn() {
        let renderer = renderer();
        let mut plain: Block = rich(vec![span("buy "), span("milk").color(Color::BLACK)]);
        let mut tree = Tree::new(&plain as &dyn Widget<(), Theme, iced::Renderer>);
        lay_out(&mut plain, &mut tree, &renderer, 300.0);
        assert!(state(&tree).regions.is_none());
        let milk = |s: Span<'static, String, Font>| -> Block { rich(vec![span("buy "), s]) };
        let word = || span("milk").color(Color::BLACK);
        for mut block in [
            milk(word().strikethrough(true)),
            milk(word().underline(true)),
            milk(word().link("https://x.org".to_owned())),
            milk(word().background(Color::BLACK)),
        ] {
            let mut tree = Tree::new(&plain as &dyn Widget<(), Theme, iced::Renderer>);
            lay_out(&mut plain, &mut tree, &renderer, 300.0);
            lay_out(&mut block, &mut tree, &renderer, 300.0);
            let regions = state(&tree).regions.as_deref().unwrap();
            assert_eq!(regions_of(regions, 1).len(), 1);
            let covered = block.spans[1].highlight.is_some();
            assert_eq!(!state(&tree).core.concealed.is_empty(), covered);
            // And the other way round.
            lay_out(&mut plain, &mut tree, &renderer, 300.0);
            assert!(state(&tree).core.concealed.is_empty());
        }
    }

    /// The place of a span in a right-to-left line holds its glyphs.
    #[test]
    fn right_to_left_spans_are_covered() {
        let renderer = renderer();
        let mut block: Block = rich(vec![
            span("שלום "),
            span("עולם טוב").background(Color::BLACK),
            span(" חברים"),
        ]);
        let mut tree = Tree::new(&block as &dyn Widget<(), Theme, iced::Renderer>);
        lay_out(&mut block, &mut tree, &renderer, 400.0);
        let s = state(&tree);
        let run = s.core.paragraph.buffer().layout_runs().next().unwrap();
        let glyphs = || run.glyphs.iter().filter(|g| g.metadata == 1);
        assert!(glyphs().next().unwrap().x > glyphs().next_back().unwrap().x);
        let left = glyphs().map(|g| g.x).fold(f32::MAX, f32::min);
        let right = glyphs().map(|g| g.x + g.w).fold(0.0, f32::max);
        let [(_, r)] = regions_of(s.regions.as_deref().unwrap(), 1) else {
            panic!("one place");
        };
        assert!((r.x - left).abs() < 0.01 && (r.x + r.width - right).abs() < 0.01);
    }

    /// The places are those the paragraph gives span by span, also after the
    /// text wrapped anew; a span without text has none.
    #[test]
    fn span_regions_are_the_bounds_of_the_spans() {
        let renderer = renderer();
        let mut spans: Vec<Span<'static, String, Font>> = Vec::new();
        for i in 0..40 {
            spans.push(span(format!("word{i} and more ")).underline(i % 2 == 0));
            spans.push(span("").background(Color::BLACK));
            spans.push(span("code\nline").size(20).background(Color::BLACK));
        }
        let count = spans.len();
        let mut block: Block = rich(spans);
        let mut tree = Tree::new(&block as &dyn Widget<(), Theme, iced::Renderer>);
        for width in [300.0, 90.0] {
            lay_out(&mut block, &mut tree, &renderer, width);
            let s = state(&tree);
            for i in 0..count {
                let ours: Vec<Rectangle> = regions_of(s.regions.as_deref().unwrap(), i)
                    .iter()
                    .map(|(_, r)| *r)
                    .collect();
                let theirs = s.core.paragraph.span_bounds(i);
                assert_eq!(ours.len(), theirs.len(), "span {i} at {width}");
                for (a, b) in ours.iter().zip(&theirs) {
                    assert_eq!((a.x, a.y, a.height), (b.x, b.y, b.height));
                    assert!((a.width - b.width).abs() < 0.1, "span {i}: {a:?} {b:?}");
                }
                assert_eq!(ours.is_empty(), i % 3 == 1, "span {i}");
            }
        }
        // Plain text needs no places.
        let mut block: Block = rich(vec![span("plain")]);
        let mut tree = Tree::new(&block as &dyn Widget<(), Theme, iced::Renderer>);
        lay_out(&mut block, &mut tree, &renderer, 300.0);
        assert!(state(&tree).regions.is_none());
    }
}
