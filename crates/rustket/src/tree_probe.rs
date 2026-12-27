//! Test helpers that look into iced widget trees: whether a view change kept
//! the widget state of the scrollables and editors in it.

use iced::Element;
use iced::advanced::widget::Tree;
use iced::advanced::widget::operation::Focusable;
use iced::advanced::widget::tree::{State, Tag};

type EditorState = iced::widget::text_editor::State<iced::advanced::text::highlighter::PlainText>;
type InputState =
    iced::widget::text_input::State<<iced::Renderer as iced::advanced::text::Renderer>::Paragraph>;

/// Tree tag of a `scrollable`.
pub fn scrollable_tag() -> Tag {
    let e: Element<'_, ()> = iced::widget::scrollable(iced::widget::space()).into();
    e.as_widget().tag()
}

/// Tree tag of a `text_editor` (plain text).
pub fn text_editor_tag() -> Tag {
    let content = iced::widget::text_editor::Content::new();
    let e: Element<'_, ()> = rustket_ui::widget::multiline(&content).into();
    e.as_widget().tag()
}

/// Tree tag of a `text_input`.
pub fn text_input_tag() -> Tag {
    let e: Element<'_, ()> = iced::widget::text_input("", "").into();
    e.as_widget().tag()
}

/// Addresses of the state objects of the trees tagged `tag` in `tree`,
/// depth first.
pub fn states(tree: &Tree, tag: Tag) -> Vec<usize> {
    let mut out = Vec::new();
    collect(tree, tag, &mut out);
    out
}

fn collect(tree: &Tree, tag: Tag, out: &mut Vec<usize>) {
    if tree.tag == tag
        && let State::Some(s) = &tree.state
    {
        out.push((&raw const **s).cast::<()>() as usize);
    }
    for c in &tree.children {
        collect(c, tag, out);
    }
}

/// The focusable state of `tree` when it is a text editor or a text input.
fn focusable(tree: &mut Tree) -> Option<&mut dyn Focusable> {
    if tree.tag == Tag::of::<EditorState>() {
        return Some(tree.state.downcast_mut::<EditorState>());
    }
    if tree.tag == Tag::of::<InputState>() {
        return Some(tree.state.downcast_mut::<InputState>());
    }
    None
}

/// Focuses every editor and input tagged `tag` in `tree`. A freed state's
/// memory can be reused by its replacement, so the address alone may miss a
/// rebuild; a rebuilt state is not focused.
fn focus_all(tree: &mut Tree, tag: Tag) {
    if tree.tag == tag
        && let Some(f) = focusable(tree)
    {
        f.focus();
    }
    for c in &mut tree.children {
        focus_all(c, tag);
    }
}

/// How many editors and inputs tagged `tag` in `tree` have focus, and how
/// many there are.
fn focused(tree: &mut Tree, tag: Tag) -> (usize, usize) {
    let mut n = (0, 0);
    if tree.tag == tag
        && let Some(f) = focusable(tree)
    {
        n = (usize::from(f.is_focused()), 1);
    }
    for c in &mut tree.children {
        let (a, b) = focused(c, tag);
        n = (n.0 + a, n.1 + b);
    }
    n
}

/// `tree` has the shape and widget types of `fresh`.
pub fn tags_match(tree: &Tree, fresh: &Tree) -> bool {
    tree.tag == fresh.tag
        && tree.children.len() == fresh.children.len()
        && tree
            .children
            .iter()
            .zip(&fresh.children)
            .all(|(a, b)| tags_match(a, b))
}

/// Diffs `view` into `tree` and asserts that the result is what a fresh
/// tree of `view` would be and that every widget tagged `tag` before the
/// diff (there must be one) kept its own state object.
pub fn assert_kept<M>(tree: &mut Tree, view: &Element<'_, M>, tag: Tag, step: &str) {
    assert_first_kept(tree, view, tag, usize::MAX, step);
}

/// [`assert_kept`] for the first `n` widgets tagged `tag` (depth first), for
/// changes that legitimately drop later ones (another panel).
pub fn assert_first_kept<M>(
    tree: &mut Tree,
    view: &Element<'_, M>,
    tag: Tag,
    n: usize,
    step: &str,
) {
    let mut before = states(tree, tag);
    before.truncate(n);
    assert!(!before.is_empty(), "{step}: nothing to keep");
    focus_all(tree, tag);
    let (_, inputs) = focused(tree, tag);
    tree.diff(view.as_widget());
    assert!(
        tags_match(tree, &Tree::new(view.as_widget())),
        "{step}: tree does not match the view"
    );
    let after = states(tree, tag);
    // Each widget kept its own state (in the same order: not swapped with
    // another widget of the same type).
    let kept: Vec<usize> = after
        .iter()
        .copied()
        .filter(|s| before.contains(s))
        .collect();
    assert_eq!(
        kept, before,
        "{step}: widget state rebuilt or moved ({before:x?} -> {after:x?})"
    );
    if inputs > 0 {
        let (focused, _) = focused(tree, tag);
        assert!(
            focused >= inputs.min(before.len()),
            "{step}: an editor or input lost its focus (rebuilt)"
        );
    }
}

/// Runs the widget operations of `task` on `ui`, as the runtime does.
pub fn run_operations<M: Send + 'static>(
    ui: &mut iced_runtime::user_interface::UserInterface<'_, M, iced::Theme, iced::Renderer>,
    renderer: &iced::Renderer,
    task: iced::Task<M>,
) {
    use iced::futures::{FutureExt as _, StreamExt as _};
    if let Some(mut stream) = iced_runtime::task::into_stream(task) {
        while let Some(Some(action)) = stream.next().now_or_never() {
            if let iced_runtime::Action::Widget(op) = action {
                // Like the runtime: run chained stages (`focus_next` counts first).
                let mut current = Some(op);
                while let Some(mut op) = current.take() {
                    ui.operate(renderer, op.as_mut());
                    if let iced::advanced::widget::operation::Outcome::Chain(next) = op.finish() {
                        current = Some(next);
                    }
                }
            }
        }
    }
}

/// Enter is pressed.
pub fn enter() -> iced::Event {
    use iced::keyboard::{Event, Key, Location, Modifiers, key};
    let key = Key::Named(key::Named::Enter);
    iced::Event::Keyboard(Event::KeyPressed {
        modified_key: key.clone(),
        key,
        physical_key: key::Physical::Code(key::Code::Enter),
        location: Location::Standard,
        modifiers: Modifiers::empty(),
        text: None,
        repeat: false,
    })
}

/// Lays `view` out at 1280x800, focuses `focused` (when given), runs the
/// widget operations of `task` on it (`focus`, `focus_next`…) and returns the
/// ids of the focused widgets afterwards.
pub fn focus_after<M: Send + 'static>(
    view: Element<'_, M>,
    focused: Option<&'static str>,
    task: iced::Task<M>,
) -> Vec<Option<iced::advanced::widget::Id>> {
    use iced::advanced::widget::{Id, Operation};
    use iced::{Pixels, Rectangle, Size};
    use iced_runtime::user_interface::{Cache, UserInterface};

    struct Ids(Vec<Option<Id>>);
    impl Operation for Ids {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }
        fn focusable(&mut self, id: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
            if state.is_focused() {
                self.0.push(id.cloned());
            }
        }
    }

    let mut renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
        rustket_ui::theme::font_regular(),
        Pixels(rustket_ui::theme::TEXT_BODY),
    ));
    let mut ui = UserInterface::build(
        view,
        Size::new(1280.0, 800.0),
        Cache::default(),
        &mut renderer,
    );
    if let Some(id) = focused {
        let mut op = iced::advanced::widget::operation::focusable::focus::<()>(Id::new(id));
        ui.operate(&renderer, &mut op);
    }
    run_operations(&mut ui, &renderer, task);
    let mut ids = Ids(Vec::new());
    ui.operate(&renderer, &mut ids);
    ids.0
}

const PROBE_SIZE: iced::Size = iced::Size::new(1280.0, 800.0);

fn probe_ui<'a, M>(
    view: Element<'a, M>,
) -> (
    iced_runtime::user_interface::UserInterface<'a, M, iced::Theme, iced::Renderer>,
    iced::Renderer,
) {
    use iced::Pixels;
    use iced_runtime::user_interface::{Cache, UserInterface};
    let mut renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
        rustket_ui::theme::font_regular(),
        Pixels(rustket_ui::theme::TEXT_BODY),
    ));
    let ui = UserInterface::build(view, PROBE_SIZE, Cache::default(), &mut renderer);
    (ui, renderer)
}

/// The texts of the text widgets of `view` laid out at 1280x800.
pub fn texts<M>(view: Element<'_, M>) -> Vec<String> {
    use iced::Rectangle;
    use iced::advanced::widget::{Id, Operation};

    struct Texts(Vec<String>);
    impl Operation for Texts {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }
        fn text(&mut self, _: Option<&Id>, _: Rectangle, text: &str) {
            self.0.push(text.to_owned());
        }
    }

    let (mut ui, renderer) = probe_ui(view);
    let mut texts = Texts(Vec::new());
    ui.operate(&renderer, &mut texts);
    texts.0
}

/// Whether `view`, drawn once, asks for no further frame.
pub fn at_rest<M>(view: Element<'_, M>) -> bool {
    use iced::{Event, mouse, window};
    use iced_runtime::user_interface::State;

    let (mut ui, mut renderer) = probe_ui(view);
    let mut frame = || {
        let now = std::time::Instant::now();
        let (state, _) = ui.update(
            &[Event::Window(window::Event::RedrawRequested(now))],
            mouse::Cursor::Unavailable,
            &mut renderer,
            &mut iced::advanced::clipboard::Null,
            &mut Vec::new(),
        );
        matches!(
            state,
            State::Updated {
                redraw_request: window::RedrawRequest::Wait,
                ..
            }
        )
    };
    // The first frame may ask for one more (a button learns its state).
    frame();
    frame()
}

/// Everything `view`, laid out at 600x4000, holds to draw: the plain texts,
/// the labels iced draws itself, and what a selection of all would copy.
pub fn drawn<M>(mut view: Element<'_, M>) -> Vec<String> {
    use iced::advanced::layout::{Layout, Limits};
    use iced::advanced::widget::{Id, Operation};
    use iced::{Rectangle, Size};
    use rustket_ui::widget::selectable::{Copied, SelectAll};
    type Plain = iced::advanced::text::paragraph::Plain<
        <iced::Renderer as iced::advanced::text::Renderer>::Paragraph,
    >;

    struct Texts(Vec<String>);
    impl Operation for Texts {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }
        fn text(&mut self, _: Option<&Id>, _: Rectangle, text: &str) {
            self.0.push(text.to_owned());
        }
    }
    fn walk(tree: &Tree, out: &mut Vec<String>) {
        if tree.tag == Tag::of::<Plain>() {
            out.push(tree.state.downcast_ref::<Plain>().content().to_owned());
        }
        for c in &tree.children {
            walk(c, out);
        }
    }

    let renderer = renderer();
    let mut tree = Tree::new(&view);
    let limits = Limits::new(Size::ZERO, Size::new(600.0, 4000.0));
    let node = view.as_widget_mut().layout(&mut tree, &renderer, &limits);
    let mut texts = Texts(Vec::new());
    let mut copied = Copied::default();
    let ops: [&mut dyn Operation; 3] = [&mut texts, &mut SelectAll, &mut copied];
    for op in ops {
        view.as_widget_mut()
            .operate(&mut tree, Layout::new(&node), &renderer, op);
    }
    let mut out = texts.0;
    out.extend(copied.texts);
    walk(&tree, &mut out);
    out
}

/// No text of `drawn` holds a direction control or a paragraph separator,
/// and each of `words` stands in one of them.
pub fn assert_shown(what: &str, drawn: &[String], words: &[&str]) {
    for t in drawn {
        assert_eq!(rustket_ui::widget::shown_text(t), t.as_str(), "{what}");
    }
    for w in words {
        assert!(drawn.iter().any(|t| t.contains(w)), "{what}: {w} {drawn:?}");
    }
}

/// [`texts`] of each of `views`, built one after the other on the cache of
/// the one before, as the app rebuilds its view: a `lazy` whose key did not
/// change keeps what it built before.
pub fn texts_in_turn<'a, M: 'a>(
    views: impl IntoIterator<Item = Element<'a, M>>,
) -> Vec<Vec<String>> {
    use iced::advanced::widget::{Id, Operation};
    use iced::{Pixels, Rectangle, Size};
    use iced_runtime::user_interface::{Cache, UserInterface};

    struct Texts(Vec<String>);
    impl Operation for Texts {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }
        fn text(&mut self, _: Option<&Id>, _: Rectangle, text: &str) {
            self.0.push(text.to_owned());
        }
    }

    let mut renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
        rustket_ui::theme::font_regular(),
        Pixels(rustket_ui::theme::TEXT_BODY),
    ));
    let mut cache = Cache::default();
    let mut out = Vec::new();
    for view in views {
        let mut ui = UserInterface::build(view, Size::new(1280.0, 800.0), cache, &mut renderer);
        let mut texts = Texts(Vec::new());
        ui.operate(&renderer, &mut texts);
        out.push(texts.0);
        cache = ui.into_cache();
    }
    out
}

/// The messages a left click on the first text widget showing `label` in
/// `view` (laid out at 1280x800) publishes; `None` when no such text is
/// laid out. The view was in sight for a while
/// (`rustket_ui::widget::settle`).
pub fn click_text<M>(view: Element<'_, M>, label: &str) -> Option<Vec<M>> {
    click_text_after(view, label, rustket_ui::widget::SETTLE)
}

/// [`click_text`] on a view that is in sight since `seen`.
pub fn click_text_after<M>(
    view: Element<'_, M>,
    label: &str,
    seen: std::time::Duration,
) -> Option<Vec<M>> {
    let (ui, renderer) = probe_ui(view);
    click_in(ui, renderer, label, std::time::Instant::now(), seen)
}

fn click_in<M>(
    mut ui: iced_runtime::user_interface::UserInterface<'_, M, iced::Theme, iced::Renderer>,
    mut renderer: iced::Renderer,
    label: &str,
    first: std::time::Instant,
    seen: std::time::Duration,
) -> Option<Vec<M>> {
    use iced::advanced::widget::{Id, Operation};
    use iced::{Rectangle, mouse};

    struct Find<'l>(&'l str, Option<Rectangle>);
    impl Operation for Find<'_> {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }
        fn text(&mut self, _: Option<&Id>, bounds: Rectangle, text: &str) {
            if self.1.is_none() && text == self.0 {
                self.1 = Some(bounds);
            }
        }
    }

    let mut find = Find(label, None);
    ui.operate(&renderer, &mut find);
    let at = find.1?.center();
    let redraw = |at| iced::Event::Window(iced::window::Event::RedrawRequested(at));
    let events = [
        redraw(first),
        redraw(first + seen),
        iced::Event::Mouse(mouse::Event::CursorMoved { position: at }),
        iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
    ];
    let mut messages = Vec::new();
    let _ = ui.update(
        &events,
        mouse::Cursor::Available(at),
        &mut renderer,
        &mut iced::advanced::clipboard::Null,
        &mut messages,
    );
    Some(messages)
}

/// What stays of a view that was in sight long enough for every button of it.
pub struct Seen {
    cache: iced_runtime::user_interface::Cache,
    renderer: iced::Renderer,
    at: std::time::Instant,
}

pub fn seen_long<M>(view: Element<'_, M>) -> Seen {
    let (mut ui, mut renderer) = probe_ui(view);
    let first = std::time::Instant::now();
    let at = first + rustket_ui::widget::SETTLE * 3;
    let events =
        [first, at].map(|at| iced::Event::Window(iced::window::Event::RedrawRequested(at)));
    let _ = ui.update(
        &events,
        iced::mouse::Cursor::Unavailable,
        &mut renderer,
        &mut iced::advanced::clipboard::Null,
        &mut Vec::new(),
    );
    Seen {
        cache: ui.into_cache(),
        renderer,
        at,
    }
}

impl Seen {
    /// [`click_text_after`] on `view` that takes the place of the seen one.
    pub fn click<M>(
        mut self,
        view: Element<'_, M>,
        label: &str,
        seen: std::time::Duration,
    ) -> Option<Vec<M>> {
        let ui = iced_runtime::user_interface::UserInterface::build(
            view,
            PROBE_SIZE,
            self.cache,
            &mut self.renderer,
        );
        click_in(ui, self.renderer, label, self.at, seen)
    }
}

/// The texts of the overlays (tooltips) that `view`, laid out `width` x
/// `height`, opens once the mouse moves to `at`.
pub fn hover_texts<M>(
    mut view: Element<'_, M>,
    width: f32,
    height: f32,
    at: iced::Point,
) -> Vec<String> {
    use iced::advanced::layout::{Layout, Limits};
    use iced::advanced::{Shell, clipboard};
    use iced::{Rectangle, Size, Vector, mouse};
    type Plain = iced::advanced::text::paragraph::Plain<
        <iced::Renderer as iced::advanced::text::Renderer>::Paragraph,
    >;
    fn walk(tree: &Tree, out: &mut Vec<String>) {
        if tree.tag == Tag::of::<Plain>() {
            out.push(tree.state.downcast_ref::<Plain>().content().to_owned());
        }
        for c in &tree.children {
            walk(c, out);
        }
    }
    let renderer = renderer();
    let mut tree = Tree::new(&view);
    let size = Size::new(width, height);
    let node = view
        .as_widget_mut()
        .layout(&mut tree, &renderer, &Limits::new(Size::ZERO, size));
    let mut before = Vec::new();
    walk(&tree, &mut before);
    let viewport = Rectangle::with_size(size);
    let mut messages = Vec::new();
    let mut shell = Shell::new(&mut messages);
    view.as_widget_mut().update(
        &mut tree,
        &iced::Event::Mouse(mouse::Event::CursorMoved { position: at }),
        Layout::new(&node),
        mouse::Cursor::Available(at),
        &renderer,
        &mut clipboard::Null,
        &mut shell,
        &viewport,
    );
    if let Some(mut overlay) = view.as_widget_mut().overlay(
        &mut tree,
        Layout::new(&node),
        &renderer,
        &viewport,
        Vector::ZERO,
    ) {
        let _ = overlay.as_overlay_mut().layout(&renderer, size);
    }
    let mut after = Vec::new();
    walk(&tree, &mut after);
    // Only what the overlays laid out.
    after
        .into_iter()
        .filter(|t| !t.is_empty() && !before.contains(t))
        .collect()
}

pub use rustket_ui::probe::{Overflow, bounds_at, long_contents, wrapping_contents};

/// The CPU renderer of the headless tests, the bundled fonts loaded.
pub fn renderer() -> iced::Renderer {
    rustket_ui::probe::load_fonts();
    iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
        rustket_ui::theme::font_regular(),
        iced::Pixels(rustket_ui::theme::TEXT_BODY),
    ))
}

/// [`rustket_ui::probe::check`] with the test thread's renderer (made once:
/// a renderer per call costs more than the check).
pub fn overflow<'a, M>(view: impl Into<Element<'a, M>>, width: f32, height: f32) -> Overflow {
    thread_local! {
        static RENDERER: std::cell::RefCell<iced::Renderer> = std::cell::RefCell::new(renderer());
    }
    RENDERER.with_borrow_mut(|r| rustket_ui::probe::check(r, view, width, height))
}

/// Draws `view` laid out `width` x `height` on the room surface, in a picture
/// up to `MARGIN` wider (at most 640) on the rail colour, so what runs past
/// `width` shows; writes it as PNG to `dir/name`.
pub fn shoot<'a, M: 'a>(
    view: impl Into<Element<'a, M>>,
    width: f32,
    height: f32,
    dir: &std::path::Path,
    name: &str,
) {
    shoot_in(
        view,
        width,
        height,
        dir,
        name,
        rustket_ui::theme::Mode::Light,
        None,
    );
}

/// [`shoot`] in `mode`, with the mouse at `cursor` (hover states) when given.
pub fn shoot_in<'a, M: 'a>(
    view: impl Into<Element<'a, M>>,
    width: f32,
    height: f32,
    dir: &std::path::Path,
    name: &str,
    mode: rustket_ui::theme::Mode,
    cursor: Option<iced::Point>,
) {
    use iced::advanced::renderer::{Headless, Style};
    use iced::{Length, Size, mouse};
    use iced_runtime::user_interface::{Cache, UserInterface};
    let cursor = cursor.map_or(mouse::Cursor::Unavailable, mouse::Cursor::Available);
    let tokens = rustket_ui::theme::active_tokens(mode);
    let room = tokens.surface_room;
    let framed: Element<'a, M> = iced::widget::container(view)
        .width(Length::Fixed(width))
        .height(Length::Fixed(height))
        .style(move |_: &iced::Theme| iced::widget::container::Style {
            background: Some(room.into()),
            ..iced::widget::container::Style::default()
        })
        .into();
    let w = (width + rustket_ui::probe::MARGIN).min(640.0).ceil() as u32;
    let h = height.ceil() as u32;
    let mut renderer = renderer();
    let mut ui = UserInterface::build(
        framed,
        Size::new(w as f32, h as f32),
        Cache::default(),
        &mut renderer,
    );
    // Buttons take their status on the first redraw.
    let mut events = Vec::new();
    if let mouse::Cursor::Available(at) = cursor {
        events.push(iced::Event::Mouse(mouse::Event::CursorMoved {
            position: at,
        }));
    }
    events.push(iced::Event::Window(iced::window::Event::RedrawRequested(
        std::time::Instant::now(),
    )));
    let _ = ui.update(
        &events,
        cursor,
        &mut renderer,
        &mut iced::advanced::clipboard::Null,
        &mut Vec::new(),
    );
    ui.draw(
        &mut renderer,
        &rustket_ui::theme(mode),
        &Style {
            text_color: tokens.text_primary,
        },
        cursor,
    );
    let rgba = renderer.screenshot(Size::new(w, h), 1.0, tokens.surface_rail);
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut wr = enc.write_header().expect("png header");
        wr.write_image_data(&rgba).expect("png data");
    }
    std::fs::write(dir.join(name), out).expect("png file");
}

/// Whether a press of `key` (no modifiers) is captured by `view` once the
/// widget `focused` has the focus: an uncaptured key reaches the app's
/// `keyboard::listen()`.
pub fn key_captured<M>(
    view: Element<'_, M>,
    focused: &'static str,
    key: iced::keyboard::Key,
) -> bool {
    use iced::advanced::widget::Id;
    use iced::keyboard;

    struct NoClip;
    impl iced::advanced::Clipboard for NoClip {
        fn read(&self, _: iced::advanced::clipboard::Kind) -> Option<String> {
            None
        }
        fn write(&mut self, _: iced::advanced::clipboard::Kind, _: String) {}
    }

    let (mut ui, mut renderer) = probe_ui(view);
    let mut op = iced::advanced::widget::operation::focusable::focus::<()>(Id::new(focused));
    ui.operate(&renderer, &mut op);
    let event = iced::Event::Keyboard(keyboard::Event::KeyPressed {
        key: key.clone(),
        modified_key: key.clone(),
        physical_key: keyboard::key::Physical::Unidentified(
            keyboard::key::NativeCode::Unidentified,
        ),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::empty(),
        text: None,
        repeat: false,
    });
    let mut out = Vec::new();
    let (_, status) = ui.update(
        &[event],
        iced::mouse::Cursor::Unavailable,
        &mut renderer,
        &mut NoClip,
        &mut out,
    );
    status.first() == Some(&iced::event::Status::Captured)
}
