#![allow(clippy::unwrap_used)]

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use iced::advanced::widget::operation::{self, Focusable};
use iced::keyboard;
use iced::widget::{column, scrollable};
use iced::{Pixels, Point};
use iced_runtime::user_interface::{Cache, UserInterface};

use super::*;
use crate::widget::keyed_list;

const ROWS: usize = 40;
const ROW: f32 = 40.0;
/// Shows five rows.
const WINDOW: Size = Size::new(300.0, 200.0);

/// What reached the row's content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Got {
    Redraw,
    Move,
    Press,
    Release,
    Wheel,
    Key,
    Asked,
    /// Asked for an overlay.
    Overlay,
    Laid,
}

/// The log of all rows, and the height and next wishes of each.
#[derive(Clone)]
struct Rows {
    log: Rc<RefCell<Vec<(usize, Got)>>>,
    keys: Rc<RefCell<Vec<u64>>>,
    heights: Rc<RefCell<Vec<f32>>>,
    /// The row that says its layout is not valid any more at its next event.
    invalidates: Rc<Cell<Option<usize>>>,
    /// The row that has an overlay.
    open: Rc<Cell<Option<usize>>>,
}

impl Rows {
    fn new() -> Self {
        Self {
            log: Rc::default(),
            keys: Rc::new(RefCell::new(vec![0; ROWS])),
            heights: Rc::new(RefCell::new(vec![ROW; ROWS])),
            invalidates: Rc::default(),
            open: Rc::default(),
        }
    }

    /// The rows that got `got` since the last call, each time it did.
    fn take(&self, got: Got) -> Vec<usize> {
        let rows = self.log.borrow();
        let rows = rows.iter().filter(|(_, g)| *g == got);
        rows.map(|(row, _)| *row).collect()
    }

    fn clear(&self) {
        self.log.borrow_mut().clear();
    }

    fn view(&self) -> Element<'static, ()> {
        let mut list = keyed_list().width(Length::Fill);
        for row in 0..ROWS {
            let probe = Element::new(Probe {
                row,
                rows: self.clone(),
            });
            list = list.push(row, off_screen(probe, self.keys.borrow()[row]));
        }
        scrollable(list)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }
}

struct Probe {
    row: usize,
    rows: Rows,
}

#[derive(Default)]
struct Focus(bool);

impl Focusable for Focus {
    fn is_focused(&self) -> bool {
        self.0
    }
    fn focus(&mut self) {
        self.0 = true;
    }
    fn unfocus(&mut self) {
        self.0 = false;
    }
}

impl Probe {
    fn note(&self, got: Got) {
        self.rows.log.borrow_mut().push((self.row, got));
    }
}

impl Widget<(), Theme, iced::Renderer> for Probe {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Focus>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Focus::default())
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(
        &mut self,
        _tree: &mut Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.note(Got::Laid);
        layout::atomic(limits, Length::Fill, self.rows.heights.borrow()[self.row])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        _renderer: &iced::Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.focusable(None, layout.bounds(), tree.state.downcast_mut::<Focus>());
    }

    fn update(
        &mut self,
        _tree: &mut Tree,
        event: &Event,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, ()>,
        _viewport: &Rectangle,
    ) {
        self.note(match event {
            Event::Window(window::Event::RedrawRequested(_)) => Got::Redraw,
            Event::Mouse(mouse::Event::CursorMoved { .. }) => Got::Move,
            Event::Mouse(mouse::Event::ButtonPressed(_)) => Got::Press,
            Event::Mouse(mouse::Event::ButtonReleased(_)) => Got::Release,
            Event::Mouse(mouse::Event::WheelScrolled { .. }) => Got::Wheel,
            Event::Keyboard(_) => Got::Key,
            _ => return,
        });
        if self.rows.invalidates.get() == Some(self.row) {
            self.rows.invalidates.set(None);
            shell.invalidate_layout();
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.note(Got::Asked);
        mouse::Interaction::None
    }

    fn draw(
        &self,
        _tree: &Tree,
        _renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
    }

    fn overlay<'b>(
        &'b mut self,
        _tree: &'b mut Tree,
        _layout: Layout<'b>,
        _renderer: &iced::Renderer,
        _viewport: &Rectangle,
        _translation: Vector,
    ) -> Option<overlay::Element<'b, (), Theme, iced::Renderer>> {
        self.note(Got::Overlay);
        let open = self.rows.open.get() == Some(self.row);
        open.then(|| overlay::Element::new(Box::new(Panel)))
    }
}

struct Panel;

impl overlay::Overlay<(), Theme, iced::Renderer> for Panel {
    fn layout(&mut self, _renderer: &iced::Renderer, _bounds: Size) -> layout::Node {
        layout::Node::new(Size::new(10.0, 10.0)).move_to(Point::new(280.0, 180.0))
    }

    fn draw(
        &self,
        _renderer: &mut iced::Renderer,
        _theme: &Theme,
        _style: &renderer::Style,
        _layout: Layout<'_>,
        _cursor: mouse::Cursor,
    ) {
    }
}

/// A window of `size` that keeps its widget state between the calls.
struct Page {
    cache: Cache,
    renderer: iced::Renderer,
    size: Size,
}

impl Page {
    fn new() -> Self {
        Self {
            cache: Cache::new(),
            renderer: iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
                crate::theme::font_regular(),
                Pixels(crate::theme::TEXT_BODY),
            )),
            size: WINDOW,
        }
    }

    fn with<T>(
        &mut self,
        view: Element<'_, ()>,
        f: impl FnOnce(&mut UserInterface<'_, (), Theme, iced::Renderer>, &mut iced::Renderer) -> T,
    ) -> T {
        let cache = std::mem::take(&mut self.cache);
        let mut ui = UserInterface::build(view, self.size, cache, &mut self.renderer);
        let out = f(&mut ui, &mut self.renderer);
        self.cache = ui.into_cache();
        out
    }

    fn send(&mut self, view: Element<'_, ()>, events: &[Event]) {
        let cursor = mouse::Cursor::Available(Point::new(20.0, 20.0));
        self.with(view, |ui, renderer| {
            let mut out = Vec::new();
            let clipboard = &mut iced::advanced::clipboard::Null;
            let _ = ui.update(events, cursor, renderer, clipboard, &mut out);
        });
    }

    fn focus(&mut self, view: Element<'_, ()>, row: usize) {
        self.with(view, |ui, renderer| {
            for _ in 0..=row {
                let mut op = operation::focusable::focus_next::<()>();
                ui.operate(renderer, &mut op);
                if let operation::Outcome::Chain(mut next) = op.finish() {
                    ui.operate(renderer, &mut *next);
                }
            }
        });
    }
}

fn redraw() -> Event {
    Event::Window(window::Event::RedrawRequested(Instant::now()))
}

fn moved() -> Event {
    Event::Mouse(mouse::Event::CursorMoved {
        position: Point::new(20.0, 20.0),
    })
}

fn wheel(rows: f32) -> Event {
    Event::Mouse(mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Pixels {
            x: 0.0,
            y: -rows * ROW,
        },
    })
}

fn left(pressed: bool) -> Event {
    let button = mouse::Button::Left;
    Event::Mouse(match pressed {
        true => mouse::Event::ButtonPressed(button),
        false => mouse::Event::ButtonReleased(button),
    })
}

fn key() -> Event {
    let key = keyboard::Key::Named(keyboard::key::Named::Enter);
    Event::Keyboard(keyboard::Event::KeyPressed {
        key: key.clone(),
        modified_key: key,
        physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Enter),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::empty(),
        text: None,
        repeat: false,
    })
}

fn all() -> Vec<usize> {
    (0..ROWS).collect()
}

/// Rows out of sight get neither the redraws nor the mouse moves and are not
/// asked for the pointer; a row of which a part shows does. The first redraw
/// after a row was built reaches it anywhere, and so do keys, presses,
/// releases and the wheel.
#[test]
fn a_row_out_of_sight_rests() {
    let (rows, mut page) = (Rows::new(), Page::new());
    page.send(rows.view(), &[redraw()]);
    assert_eq!(rows.take(Got::Redraw), all(), "the first one");
    assert_eq!(rows.take(Got::Asked), [0, 1, 2, 3, 4]);
    // Half a row down: six rows show.
    page.send(rows.view(), &[wheel(0.5)]);
    assert_eq!(rows.take(Got::Wheel), all());
    rows.clear();
    for _ in 0..3 {
        page.send(rows.view(), &[redraw(), moved()]);
        let seen = [0, 1, 2, 3, 4, 5];
        assert_eq!(rows.take(Got::Redraw), seen);
        assert_eq!(rows.take(Got::Move), seen);
        assert_eq!(rows.take(Got::Asked), seen);
        rows.clear();
    }
    page.send(rows.view(), &[key(), left(true), left(false)]);
    for got in [Got::Key, Got::Press, Got::Release] {
        assert_eq!(rows.take(got), all(), "{got:?}");
    }
    // Built anew out of sight: its first redraw, once.
    rows.keys.borrow_mut()[30] = 1;
    rows.clear();
    page.send(rows.view(), &[redraw()]);
    page.send(rows.view(), &[redraw()]);
    let got = rows.take(Got::Redraw);
    assert_eq!(got.iter().filter(|r| **r == 30).count(), 1, "{got:?}");
}

/// A row that leaves gets one more redraw and one more mouse move, whichever
/// comes first, so what it showed for the pointer ends.
#[test]
fn a_row_that_leaves_is_told_once() {
    let (rows, mut page) = (Rows::new(), Page::new());
    page.send(rows.view(), &[redraw(), moved()]);
    page.send(rows.view(), &[wheel(10.0)]);
    rows.clear();
    let gone = |got| {
        let all = rows.take(got);
        all.into_iter().filter(|r| *r < 5).collect::<Vec<_>>()
    };
    for _ in 0..3 {
        page.send(rows.view(), &[redraw()]);
    }
    assert_eq!(gone(Got::Redraw), [0, 1, 2, 3, 4]);
    assert!(gone(Got::Move).is_empty());
    for _ in 0..3 {
        page.send(rows.view(), &[moved(), redraw()]);
    }
    assert_eq!(gone(Got::Redraw), [0, 1, 2, 3, 4], "no second one");
    assert_eq!(gone(Got::Move), [0, 1, 2, 3, 4]);
    assert!(gone(Got::Asked).is_empty());
}

/// The row a mouse button was pressed on gets every move until it is
/// released, wherever it is by then; the others rest.
#[test]
fn a_drag_goes_on_when_its_row_leaves() {
    let (rows, mut page) = (Rows::new(), Page::new());
    page.send(rows.view(), &[redraw(), moved(), left(true)]);
    page.send(rows.view(), &[wheel(10.0)]);
    page.send(rows.view(), &[redraw(), moved()]);
    rows.clear();
    let first = |got| {
        rows.take(got)
            .into_iter()
            .filter(|r| *r < 5)
            .collect::<Vec<_>>()
    };
    page.send(rows.view(), &[moved(), redraw(), moved()]);
    assert_eq!(first(Got::Move), [0, 0]);
    assert_eq!(first(Got::Redraw), [0]);
    page.send(rows.view(), &[left(false)]);
    page.send(rows.view(), &[moved(), redraw()]);
    rows.clear();
    page.send(rows.view(), &[moved(), redraw()]);
    assert!(first(Got::Move).is_empty(), "released");
    assert!(first(Got::Redraw).is_empty(), "released");
}

/// A row with the keyboard focus keeps its redraws out of sight, until the
/// focus goes elsewhere.
#[test]
fn a_focused_row_keeps_its_redraws() {
    let (rows, mut page) = (Rows::new(), Page::new());
    page.send(rows.view(), &[redraw()]);
    page.focus(rows.view(), 2);
    page.send(rows.view(), &[redraw(), wheel(10.0)]);
    page.send(rows.view(), &[redraw()]);
    let first = |got| {
        rows.take(got)
            .into_iter()
            .filter(|r| *r < 5)
            .collect::<Vec<_>>()
    };
    rows.clear();
    page.send(rows.view(), &[redraw()]);
    page.send(rows.view(), &[redraw()]);
    assert_eq!(first(Got::Redraw), [2, 2]);
    page.focus(rows.view(), 0);
    page.send(rows.view(), &[redraw()]);
    rows.clear();
    page.send(rows.view(), &[redraw()]);
    assert!(first(Got::Redraw).is_empty());
}

/// In a list inside another scrollable a row that shows is never taken for
/// one out of sight.
#[test]
fn a_list_inside_another_scrollable() {
    let (rows, mut page) = (Rows::new(), Page::new());
    let view = || -> Element<'static, ()> {
        let inner = iced::widget::container(rows.view()).height(WINDOW.height);
        let gap = || iced::widget::space().height(100.0);
        scrollable(column![gap(), inner, gap()]).into()
    };
    page.send(view(), &[redraw()]);
    let outer = Event::Mouse(mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -100.0 },
    });
    page.send(view(), &[outer]);
    rows.clear();
    page.send(view(), &[redraw(), moved()]);
    assert_eq!(rows.take(Got::Redraw), [0, 1, 2, 3, 4]);
    assert_eq!(rows.take(Got::Move), [0, 1, 2, 3, 4]);
}

/// A row out of sight without an overlay is not asked for one in every pass,
/// but again after everything that can open one: an event it got, a widget
/// operation, another key. One that has an overlay keeps it.
#[test]
fn an_overlay_out_of_sight() {
    let (rows, mut page) = (Rows::new(), Page::new());
    page.send(rows.view(), &[redraw(), moved()]);
    page.send(rows.view(), &[]);
    let asked = |page: &mut Page, events: &[Event]| {
        rows.clear();
        page.send(rows.view(), events);
        rows.clear();
        page.send(rows.view(), &[redraw(), moved()]);
        rows.take(Got::Overlay).contains(&30)
    };
    assert!(!asked(&mut page, &[redraw(), moved()]));
    rows.clear();
    page.send(rows.view(), &[key()]);
    page.send(rows.view(), &[]);
    assert!(rows.take(Got::Overlay).contains(&30), "after an event");
    rows.clear();
    page.focus(rows.view(), 0);
    assert!(rows.take(Got::Overlay).contains(&30), "after an operation");
    rows.clear();
    rows.keys.borrow_mut()[30] = 1;
    page.send(rows.view(), &[]);
    assert!(rows.take(Got::Overlay).contains(&30), "with another key");

    rows.open.set(Some(30));
    page.send(rows.view(), &[key()]);
    page.send(rows.view(), &[]);
    for _ in 0..3 {
        assert!(asked(&mut page, &[redraw(), moved()]), "it is open");
    }
    rows.open.set(None);
    page.send(rows.view(), &[]);
    assert!(!asked(&mut page, &[]));
}

/// One test at a time may load a font: it is read by every layout.
static FONTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The layout of a row is kept while its key and its limits stay; another
/// key, another width and a loaded font each lay it out again, off screen
/// too, and with a new height the rows below move.
#[test]
fn a_kept_layout_goes_with_what_it_was_made_for() {
    let _fonts = FONTS.lock().unwrap_or_else(|e| e.into_inner());
    crate::probe::load_fonts();
    let (rows, mut page) = (Rows::new(), Page::new());
    page.send(rows.view(), &[redraw(), moved()]);
    assert_eq!(rows.take(Got::Laid), all());
    rows.clear();
    for _ in 0..3 {
        page.send(rows.view(), &[redraw(), moved(), key(), wheel(1.0)]);
    }
    assert!(rows.take(Got::Laid).is_empty());

    let content = |page: &mut Page| {
        let mut op = Content(0.0);
        page.with(rows.view(), |ui, renderer| ui.operate(renderer, &mut op));
        op.0
    };
    assert_eq!(content(&mut page), ROW * ROWS as f32);
    for row in [2, 30] {
        rows.heights.borrow_mut()[row] = ROW * 2.0;
        rows.keys.borrow_mut()[row] = 1;
    }
    rows.clear();
    assert_eq!(content(&mut page), ROW * (ROWS + 2) as f32);
    assert_eq!(rows.take(Got::Laid), [2, 30], "another key");

    rows.clear();
    page.size.width -= 10.0;
    page.send(rows.view(), &[]);
    assert_eq!(rows.take(Got::Laid), all(), "another width");

    rows.clear();
    let font = crate::fonts().into_iter().next().unwrap().into_owned();
    iced::advanced::graphics::text::font_system()
        .write()
        .unwrap()
        .load_font(font.into());
    page.send(rows.view(), &[]);
    assert_eq!(rows.take(Got::Laid), all(), "another font");

    rows.clear();
    page.send(rows.view(), &[Event::Window(window::Event::Rescaled(2.0))]);
    page.send(rows.view(), &[]);
    assert_eq!(rows.take(Got::Laid), all(), "another scale");
}

/// The height of the scrolled content.
struct Content(f32);

impl Operation for Content {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn scrollable(
        &mut self,
        _id: Option<&iced::advanced::widget::Id>,
        _bounds: Rectangle,
        content: Rectangle,
        _translation: Vector,
        _state: &mut dyn operation::Scrollable,
    ) {
        self.0 = content.height;
    }
}

/// A widget that says its layout is not valid any more is laid out again at
/// once, its row alone.
#[test]
fn a_row_that_changes_its_size_itself_is_laid_out_again() {
    let _fonts = FONTS.lock().unwrap_or_else(|e| e.into_inner());
    crate::probe::load_fonts();
    let (rows, mut page) = (Rows::new(), Page::new());
    page.send(rows.view(), &[redraw()]);
    for row in [3, 30] {
        rows.clear();
        rows.heights.borrow_mut()[row] = ROW * 3.0;
        rows.invalidates.set(Some(row));
        page.send(rows.view(), &[key()]);
        assert_eq!(rows.take(Got::Laid), [row]);
        page.send(rows.view(), &[key()]);
        assert_eq!(rows.take(Got::Laid), [row], "once");
    }
}

/// The events of an open overlay do not come through its row, which is
/// therefore laid out in every pass, and once more after it closed.
#[test]
fn a_row_with_an_overlay_is_laid_out_again() {
    let _fonts = FONTS.lock().unwrap_or_else(|e| e.into_inner());
    crate::probe::load_fonts();
    let (rows, mut page) = (Rows::new(), Page::new());
    page.send(rows.view(), &[redraw()]);
    rows.open.set(Some(30));
    page.send(rows.view(), &[key()]);
    page.send(rows.view(), &[]);
    let laid = |page: &mut Page| {
        rows.clear();
        page.send(rows.view(), &[redraw(), moved()]);
        rows.take(Got::Laid)
    };
    assert_eq!(laid(&mut page), [30]);
    assert_eq!(laid(&mut page), [30]);
    rows.open.set(None);
    assert_eq!(laid(&mut page), [30]);
    assert!(laid(&mut page).is_empty());
}

/// A kept layout is where its row is: after a row above it grew, and in a
/// scrolled list.
#[test]
fn a_kept_layout_moves_with_its_row() {
    let _fonts = FONTS.lock().unwrap_or_else(|e| e.into_inner());
    crate::probe::load_fonts();
    let (rows, mut page) = (Rows::new(), Page::new());
    page.send(rows.view(), &[redraw()]);
    let places = |page: &mut Page| {
        let mut op = Places(Vec::new());
        page.with(rows.view(), |ui, renderer| ui.operate(renderer, &mut op));
        op.0
    };
    let before = places(&mut page);
    rows.heights.borrow_mut()[1] += 15.0;
    rows.keys.borrow_mut()[1] = 1;
    let after = places(&mut page);
    assert_eq!(before.len(), ROWS);
    for row in 0..ROWS {
        let moved = if row > 1 { 15.0 } else { 0.0 };
        assert_eq!(before[row], row as f32 * ROW);
        assert_eq!(after[row], before[row] + moved, "row {row}");
    }
}

struct Places(Vec<f32>);

impl Operation for Places {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn focusable(
        &mut self,
        _id: Option<&iced::advanced::widget::Id>,
        bounds: Rectangle,
        _state: &mut dyn Focusable,
    ) {
        self.0.push(bounds.y);
    }
}
