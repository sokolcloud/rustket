//! The software renderer (`vendor/iced_tiny_skia`) repaints only what changed.
//! What is on the screen afterwards has to be what a repaint of the whole
//! window would show, and a small change has to stay a small repaint.

use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::advanced::graphics::{Viewport, geometry};
use iced::advanced::image as raster;
use iced::advanced::image::Renderer as _;
use iced::advanced::renderer::{Quad, Style};
use iced::advanced::text::{self as adv_text, Paragraph as _, Renderer as _};
use iced::advanced::{Clipboard, Renderer as _, clipboard};
use iced::widget::{column, container, row, scrollable, text, text_input};
use iced::{
    Color, Element, Event, Font, Length, Pixels, Point, Radians, Rectangle, Shadow, Size, Vector,
    alignment, border, keyboard, mouse, window,
};
use iced_runtime::user_interface::{Cache, UserInterface};
use iced_tiny_skia::window::compositor::History;

use rustket_ui::Mode;
use rustket_ui::widget as w;

type Paragraph = <iced::Renderer as adv_text::Renderer>::Paragraph;

/// A window's surface: `buffers` of them take turns, as on Wayland (2) or
/// X11 (1).
struct Screen {
    renderer: iced::Renderer,
    buffers: Vec<tiny_skia::Pixmap>,
    mask: tiny_skia::Mask,
    history: History,
    viewport: Viewport,
    frames: usize,
}

struct Frame {
    /// Physical pixels cleared and drawn again.
    repainted: f32,
    /// Pixels that a repaint of the whole window would show otherwise.
    wrong: usize,
    /// The largest difference of a colour, and its pixel.
    worst: (u8, usize, usize),
}

impl Screen {
    fn new(logical: Size, scale: f32, buffers: usize) -> Self {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let mut fonts = iced::advanced::graphics::text::font_system()
                .write()
                .expect("font system");
            for f in rustket_ui::fonts() {
                fonts.load_font(f);
            }
        });
        let size = Size::new(
            (logical.width * scale) as u32,
            (logical.height * scale) as u32,
        );
        let pixels = tiny_skia::Pixmap::new(size.width, size.height).expect("pixels");
        Self {
            renderer: iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
                rustket_ui::theme::font_regular(),
                Pixels(14.0),
            )),
            buffers: vec![pixels; buffers],
            mask: tiny_skia::Mask::new(size.width, size.height).expect("mask"),
            history: History::default(),
            viewport: Viewport::with_physical_size(size, scale),
            frames: 0,
        }
    }

    /// Shows what was drawn, as `iced_tiny_skia`'s `present` does, and compares
    /// it with a repaint of everything.
    fn present(&mut self, background: Color) -> Frame {
        let iced::Renderer::Secondary(renderer) = &mut self.renderer else {
            unreachable!()
        };
        let count = self.buffers.len();
        let age = if self.frames < count { 0 } else { count as u8 };
        let buffer = &mut self.buffers[self.frames % count];
        self.frames += 1;
        let damage = self
            .history
            .record(age, renderer.layers(), &self.viewport, background);
        let whole = [Rectangle::with_size(self.viewport.logical_size())];
        let mut fresh = tiny_skia::Pixmap::new(buffer.width(), buffer.height()).expect("pixels");
        for (pixels, damage) in [(&mut *buffer, &damage[..]), (&mut fresh, &whole[..])] {
            if !damage.is_empty() {
                renderer.draw(
                    &mut pixels.as_mut(),
                    &mut self.mask,
                    &self.viewport,
                    damage,
                    background,
                );
            }
        }
        let scale = self.viewport.scale_factor();
        let row = buffer.width() as usize;
        let worst = buffer
            .pixels()
            .iter()
            .zip(fresh.pixels())
            .enumerate()
            .map(|(i, (a, b))| (difference(a, b), i % row, i / row))
            .max_by_key(|(d, ..)| *d)
            .unwrap_or_default();
        Frame {
            worst,
            repainted: damage.iter().map(|r| r.area() * scale * scale).sum(),
            wrong: buffer
                .pixels()
                .iter()
                .zip(fresh.pixels())
                .filter(|(a, b)| differ(a, b))
                .count(),
        }
    }
}

/// A colour drawn through a mask is rounded once more than one without, for
/// each translucent layer.
const ROUNDING: u8 = 4;

fn differ(a: &tiny_skia::PremultipliedColorU8, b: &tiny_skia::PremultipliedColorU8) -> bool {
    difference(a, b) > ROUNDING
}

fn difference(a: &tiny_skia::PremultipliedColorU8, b: &tiny_skia::PremultipliedColorU8) -> u8 {
    a.red()
        .abs_diff(b.red())
        .max(a.green().abs_diff(b.green()))
        .max(a.blue().abs_diff(b.blue()))
}

/// Numbers that look random and are the same in every run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u32) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 20) % u64::from(sides)) as u32
    }

    fn range(&mut self, from: f32, to: f32) -> f32 {
        from + (to - from) * self.roll(10_000) as f32 / 10_000.0
    }

    fn color(&mut self) -> Color {
        let alpha = [1.0, 1.0, 0.5, 0.2][self.roll(4) as usize];
        Color::from_rgba(
            self.range(0.0, 1.0),
            self.range(0.0, 1.0),
            self.range(0.0, 1.0),
            alpha,
        )
    }

    fn bounds(&mut self) -> Rectangle {
        Rectangle::new(
            Point::new(self.range(-20.0, 280.0), self.range(-20.0, 180.0)),
            Size::new(self.range(1.0, 90.0), self.range(1.0, 60.0)),
        )
    }
}

/// Everything the renderer can draw.
#[derive(Clone)]
enum Item {
    Quad(Quad, Color),
    Paragraph(Arc<Paragraph>, Point, Color),
    Filled(adv_text::Text, Point, Color, Rectangle),
    Image(raster::Handle, Rectangle, Radians, f32),
    Lines(geometry::Path, f32, Color, Rectangle),
}

const TEXTS: [&str; 7] = [
    "fjord ÅÅ",
    "Ẫ́ yj ỗ",
    "two lines\nof fluff",
    "12:31",
    "12:37",
    // Marks piled up far over and under the line.
    "ha\u{308}\u{308}\u{308}\u{308}\u{308}\u{308}\u{308}\u{308}t",
    "o\u{323}\u{323}\u{323}\u{323}\u{323}\u{323}\u{323}\u{323}\u{301}\u{301}\u{301}\u{301}\u{301}",
];

fn item(dice: &mut Dice) -> Item {
    let bounds = dice.bounds();
    let color = dice.color();
    let words = |dice: &mut Dice, x, y| adv_text::Text {
        content: TEXTS[dice.roll(TEXTS.len() as u32) as usize].to_owned(),
        bounds: Size::new(120.0, 60.0),
        size: Pixels(dice.range(9.0, 24.0).round()),
        line_height: adv_text::LineHeight::default(),
        font: [Font::DEFAULT, rustket_ui::theme::font_semibold()][dice.roll(2) as usize],
        align_x: x,
        align_y: y,
        shaping: adv_text::Shaping::Advanced,
        wrapping: adv_text::Wrapping::default(),
    };
    match dice.roll(6) {
        0 | 1 => {
            let shadow = if dice.roll(2) == 0 {
                Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.4),
                    offset: Vector::new(dice.range(-6.0, 6.0), dice.range(-6.0, 6.0)),
                    blur_radius: dice.range(0.0, 20.0),
                }
            } else {
                Shadow::default()
            };
            let edge = dice.color();
            Item::Quad(
                Quad {
                    bounds,
                    border: border::rounded(dice.range(0.0, 12.0))
                        .width([0, 1, 2, 7][dice.roll(4) as usize])
                        .color(edge),
                    shadow,
                    snap: false,
                },
                color,
            )
        }
        2 => {
            let t = words(dice, adv_text::Alignment::Default, alignment::Vertical::Top);
            let paragraph = Paragraph::with_text(adv_text::Text {
                content: t.content.as_str(),
                bounds: t.bounds,
                size: t.size,
                line_height: t.line_height,
                font: t.font,
                align_x: t.align_x,
                align_y: t.align_y,
                shaping: t.shaping,
                wrapping: t.wrapping,
            });
            Item::Paragraph(Arc::new(paragraph), bounds.position(), color)
        }
        3 => {
            let x = [
                adv_text::Alignment::Default,
                adv_text::Alignment::Center,
                adv_text::Alignment::Right,
            ][dice.roll(3) as usize];
            let y = [
                alignment::Vertical::Top,
                alignment::Vertical::Center,
                alignment::Vertical::Bottom,
            ][dice.roll(3) as usize];
            let clip = if dice.roll(2) == 0 {
                Rectangle::with_size(Size::new(300.0, 200.0))
            } else {
                dice.bounds()
            };
            Item::Filled(words(dice, x, y), bounds.position(), color, clip)
        }
        4 => {
            let size = [3, 16, 200][dice.roll(3) as usize];
            let pixels: Vec<u8> = (0..size * size)
                .flat_map(|i| [i as u8, (i / size) as u8, 90, 160])
                .collect();
            let turn = [0.0, 0.0, 0.5][dice.roll(3) as usize];
            Item::Image(
                raster::Handle::from_rgba(size, size, pixels),
                bounds,
                Radians(turn),
                dice.range(0.3, 1.0),
            )
        }
        _ => {
            let path = geometry::Path::new(|p| {
                p.move_to(Point::new(4.0, 4.0));
                p.line_to(Point::new(bounds.width, 7.0));
                p.line_to(Point::new(5.0, 10.0));
            });
            Item::Lines(path, dice.range(0.5, 5.0), color, bounds)
        }
    }
}

fn paint(renderer: &mut iced::Renderer, item: &Item) {
    match item {
        Item::Quad(quad, color) => renderer.fill_quad(*quad, *color),
        Item::Paragraph(paragraph, at, color) => {
            renderer.fill_paragraph(paragraph, *at, *color, Rectangle::INFINITE);
        }
        Item::Filled(text, at, color, clip) => {
            renderer.fill_text(text.clone(), *at, *color, *clip);
        }
        Item::Image(handle, bounds, rotation, opacity) => renderer.draw_image(
            raster::Image {
                rotation: *rotation,
                opacity: *opacity,
                ..raster::Image::new(handle.clone())
            },
            *bounds,
            *bounds,
        ),
        Item::Lines(path, width, color, bounds) => {
            use geometry::Renderer as _;
            use geometry::frame::Backend as _;
            let mut frame = renderer.new_frame(Rectangle::with_size(Size::new(300.0, 200.0)));
            frame.stroke(
                path,
                geometry::Stroke::default()
                    .with_width(*width)
                    .with_color(*color),
            );
            renderer.with_translation(bounds.position() - Point::ORIGIN, |renderer| {
                renderer.draw_geometry(frame.into_geometry());
            });
        }
    }
}

/// Runs of small changes to a pile of everything the renderer can draw, in
/// layers that begin and end between pixels.
#[test]
fn a_partial_repaint_is_a_whole_one() {
    let mut wrong = Vec::new();
    for seed in 1..=24 {
        let mut dice = Dice(0x9e37_79b9_7f4a_7c15_u64.wrapping_mul(seed));
        let scale = [1.0, 1.25, 1.5, 2.0][dice.roll(4) as usize];
        let buffers = 1 + dice.roll(2) as usize;
        let mut screen = Screen::new(Size::new(300.0, 200.0), scale, buffers);
        let mut background = Color::WHITE;
        let mut layers: Vec<(Rectangle, Vec<Item>)> = (0..3)
            .map(|_| {
                let clip = Rectangle::new(
                    Point::new(dice.range(-10.0, 60.0), dice.range(-10.0, 60.0)),
                    Size::new(dice.range(150.0, 300.0), dice.range(80.0, 200.0)),
                );
                (clip, (0..4).map(|_| item(&mut dice)).collect())
            })
            .collect();
        for frame in 0..25 {
            let layer = dice.roll(3) as usize;
            let (clip, items) = &mut layers[layer];
            let place = dice.roll(items.len() as u32) as usize;
            match dice.roll(8) {
                0 => items.push(item(&mut dice)),
                1 if items.len() > 1 => drop(items.remove(place)),
                2 => items.swap(0, place),
                3 => {}
                4 if dice.roll(4) == 0 => clip.y += dice.range(-3.0, 3.0),
                5 if dice.roll(4) == 0 => background = dice.color().scale_alpha(1.0),
                _ => items[place] = item(&mut dice),
            }
            let size = screen.viewport.logical_size();
            screen.renderer.reset(Rectangle::with_size(size));
            for (clip, items) in &layers {
                screen.renderer.with_layer(*clip, |renderer| {
                    for item in items {
                        paint(renderer, item);
                    }
                });
            }
            let shown = screen.present(Color {
                a: 1.0,
                ..background
            });
            if shown.wrong > 0 {
                wrong.push(format!(
                    "seed {seed}, frame {frame}, scale {scale}, buffers {buffers}: {} pixels, \
                     by up to {} at ({}, {})",
                    shown.wrong, shown.worst.0, shown.worst.1, shown.worst.2
                ));
                break;
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} runs:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// What the window's upper and left edges cut stands as it would in a larger
/// window: its last row and column are not drawn twice.
#[test]
fn the_edge_of_the_window_only_cuts() {
    const INSET: f32 = 40.0;
    let pixels = |size: Size, by: f32, at: Point, words: &'static str| {
        let mut screen = Screen::new(size, 1.0, 1);
        screen.renderer.reset(Rectangle::with_size(size));
        let text = adv_text::Text {
            content: words.to_owned(),
            bounds: Size::new(120.0, 60.0),
            size: Pixels(16.0),
            line_height: adv_text::LineHeight::default(),
            font: rustket_ui::theme::font_regular(),
            align_x: adv_text::Alignment::Default,
            align_y: alignment::Vertical::Top,
            shaping: adv_text::Shaping::Advanced,
            wrapping: adv_text::Wrapping::default(),
        };
        let everywhere = Rectangle::with_size(size);
        let at = at + Vector::new(by, by);
        screen
            .renderer
            .fill_text(text, at, Color::BLACK, everywhere);
        screen.present(Color::WHITE);
        screen.buffers.remove(0)
    };
    let (mut cut, small) = (0, Size::new(60.0, 30.0));
    let large = Size::new(small.width + INSET, small.height + INSET);
    for step in 0..40 {
        // A text's height is rounded towards the edge, so it is whole here.
        let at = Point::new(-step as f32 * 0.5, -(step / 2) as f32);
        for (at, words) in [
            (Point::new(5.0, at.y), "=:;,j\"_"),
            (Point::new(at.x, 5.0), "=:;,j\"_"),
            (at, "HE_="),
        ] {
            let window = pixels(small, 0.0, at, words);
            let larger = pixels(large, INSET, at, words);
            let inset = INSET as u32;
            for y in 0..window.height() {
                for x in 0..window.width() {
                    assert_eq!(
                        window.pixel(x, y),
                        larger.pixel(x + inset, y + inset),
                        "{words} at {at:?}, pixel ({x}, {y})"
                    );
                }
            }
            let ink = |p: &tiny_skia::Pixmap| p.pixels().iter().filter(|p| p.red() < 255).count();
            cut += usize::from(ink(&window) < ink(&larger));
        }
    }
    assert!(cut > 60, "the edge cut {cut} of 120 texts");
}

/// Texts of one size that change places, as the times of two messages do when
/// a list is sorted anew.
#[test]
fn texts_of_one_size_change_places() {
    let time = |content| {
        Paragraph::with_text(adv_text::Text {
            content,
            bounds: Size::INFINITE,
            size: Pixels(14.0),
            line_height: adv_text::LineHeight::default(),
            font: rustket_ui::theme::font_regular(),
            align_x: adv_text::Alignment::Default,
            align_y: alignment::Vertical::Top,
            shaping: adv_text::Shaping::Advanced,
            wrapping: adv_text::Wrapping::default(),
        })
    };
    let mut screen = Screen::new(Size::new(100.0, 60.0), 1.0, 1);
    let mut times = [time("12:31"), time("12:37")];
    assert_eq!(times[0].min_bounds(), times[1].min_bounds());
    for _ in 0..2 {
        screen
            .renderer
            .reset(Rectangle::with_size(Size::new(100.0, 60.0)));
        for (line, time) in times.iter().enumerate() {
            let at = Point::new(10.0, 10.0 + 20.0 * line as f32);
            screen
                .renderer
                .fill_paragraph(time, at, Color::BLACK, Rectangle::INFINITE);
        }
        assert_eq!(screen.present(Color::WHITE).wrong, 0);
        times.swap(0, 1);
    }
}

/// Marks piled up on a letter stay under the dialog above them, however often
/// their line is repainted, and go with it.
#[test]
fn piled_marks_stay_in_their_layer() {
    let size = Size::new(300.0, 200.0);
    let window = Rectangle::with_size(size);
    for (scale, cached) in [(1.0, false), (1.25, false), (1.0, true)] {
        let mut screen = Screen::new(size, scale, 1);
        let words = adv_text::Text {
            content: format!("a{} hello", "\u{308}".repeat(20)),
            bounds: Size::new(200.0, 20.0),
            size: Pixels(14.0),
            line_height: adv_text::LineHeight::default(),
            font: rustket_ui::theme::font_regular(),
            align_x: adv_text::Alignment::Default,
            align_y: alignment::Vertical::Top,
            shaping: adv_text::Shaping::Advanced,
            wrapping: adv_text::Wrapping::default(),
        };
        let line = Paragraph::with_text(adv_text::Text {
            content: words.content.as_str(),
            bounds: words.bounds,
            size: words.size,
            line_height: words.line_height,
            font: words.font,
            align_x: words.align_x,
            align_y: words.align_y,
            shaping: words.shaping,
            wrapping: words.wrapping,
        });
        let fill = |bounds, color, renderer: &mut iced::Renderer| {
            let quad = Quad {
                bounds,
                ..Quad::default()
            };
            renderer.fill_quad(quad, color);
        };
        for frame in 0..6 {
            screen.renderer.reset(window);
            screen.renderer.with_layer(window, |renderer| {
                let hovered = Color::from_rgb(0.9, 0.9, 0.5 + 0.1 * (frame % 2) as f32);
                let row = Rectangle::new(Point::new(0.0, 90.0), Size::new(300.0, 40.0));
                fill(row, hovered, renderer);
                let at = Point::new(20.0, 100.0);
                if frame == 5 {
                    // The text is gone.
                } else if cached {
                    renderer.fill_text(words.clone(), at, Color::BLACK, window);
                } else {
                    renderer.fill_paragraph(&line, at, Color::BLACK, window);
                }
            });
            let dialog = Rectangle::new(Point::new(0.0, 60.0), Size::new(300.0, 30.0));
            screen.renderer.with_layer(dialog, |renderer| {
                fill(dialog, Color::from_rgb(0.2, 0.4, 0.8), renderer);
            });
            let shown = screen.present(Color::WHITE);
            assert_eq!(
                shown.wrong, 0,
                "scale {scale}, cached {cached}, frame {frame}"
            );
        }
    }
}

/// A border much wider than the radius of its corners goes round its quad, on
/// a dense screen too.
#[test]
fn a_wide_border_goes_round() {
    let size = Size::new(100.0, 60.0);
    for scale in [1.0, 2.0] {
        let mut screen = Screen::new(size, scale, 1);
        screen.renderer.reset(Rectangle::with_size(size));
        let quad = Quad {
            bounds: Rectangle::new(Point::new(10.0, 10.0), Size::new(80.0, 40.0)),
            border: border::rounded(3.0).width(8).color(Color::BLACK),
            ..Quad::default()
        };
        let red = Color::from_rgb(1.0, 0.0, 0.0);
        screen.renderer.fill_quad(quad, red);
        let _ = screen.present(Color::WHITE);
        let at = |x: f32, y: f32| {
            let pixel = screen.buffers[0]
                .pixel((x * scale) as u32, (y * scale) as u32)
                .expect("a pixel of the window");
            // The renderer writes blue first.
            (pixel.blue(), pixel.green(), pixel.red())
        };
        for (x, y) in [(14.0, 30.0), (86.0, 30.0), (50.0, 14.0), (50.0, 46.0)] {
            assert_eq!(at(x, y), (0, 0, 0), "scale {scale}, border at {x} {y}");
        }
        assert_eq!(at(50.0, 30.0), (255, 0, 0), "scale {scale}, inside");
        for (x, y) in [(5.0, 30.0), (95.0, 30.0), (50.0, 5.0), (50.0, 55.0)] {
            assert_eq!(at(x, y), (255, 255, 255), "scale {scale}, at {x} {y}");
        }
    }
}

/// The edge of a clipped list between two pixels is the same one whichever way
/// it is reckoned.
#[test]
fn the_last_line_of_a_list_is_repainted() {
    let size = Size::new(300.0, 200.0);
    let mut dice = Dice(0x1234_5678_9abc_def1);
    let mut wrong = Vec::new();
    for scale in [1.1, 1.25, 1.75] {
        let mut screen = Screen::new(size, scale, 1);
        for _ in 0..200 {
            // Ends at a whole physical pixel, but for the rounding.
            let mut edge = |from: f32, to: f32| (dice.range(from, to) * scale).round() / scale;
            let start = Point::new(edge(5.0, 60.0) + 0.36, edge(5.0, 60.0) + 0.36);
            let end = Point::new(edge(150.0, 290.0), edge(100.0, 190.0));
            let list = Rectangle::new(start, Size::new(end.x - start.x, end.y - start.y));
            for color in [Color::BLACK, Color::from_rgb(1.0, 0.0, 0.0)] {
                screen.renderer.reset(Rectangle::with_size(size));
                screen.renderer.with_layer(list, |renderer| {
                    let quad = Quad {
                        bounds: Rectangle::with_size(size),
                        ..Quad::default()
                    };
                    renderer.fill_quad(quad, color);
                });
                let shown = screen.present(Color::WHITE);
                if shown.wrong > 0 {
                    wrong.push((scale, list, shown.wrong));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} lists: {:?}", wrong.len(), wrong[0]);
}

/// A shape narrower than a logical pixel is still seen, on a dense screen as
/// one whole pixel.
#[test]
fn a_narrow_bar_is_repainted() {
    use geometry::Renderer as _;
    use geometry::frame::Backend as _;
    let size = Size::new(100.0, 60.0);
    let mut screen = Screen::new(size, 2.0, 1);
    for left in [20.0, 60.0] {
        screen.renderer.reset(Rectangle::with_size(size));
        let mut frame = screen.renderer.new_frame(Rectangle::with_size(size));
        frame.fill_rectangle(Point::new(left, 10.0), Size::new(0.5, 40.0), Color::BLACK);
        screen.renderer.draw_geometry(frame.into_geometry());
        assert_eq!(screen.present(Color::WHITE).wrong, 0);
    }
}

#[derive(Debug, Clone, PartialEq)]
enum M {
    None,
    Input(String),
}

struct NoClip;

impl Clipboard for NoClip {
    fn read(&self, _kind: clipboard::Kind) -> Option<String> {
        None
    }

    fn write(&mut self, _kind: clipboard::Kind, _contents: String) {}
}

struct App {
    dialog: bool,
    value: String,
    toasts: Vec<w::Toast<M>>,
}

const SIZE: Size = Size::new(800.0, 500.0);
/// Where the spinner behind the dialog turns.
const SPINNER: Size = Size::new(210.0, 175.0);

impl App {
    fn view(&self) -> Element<'_, M> {
        let base = container(column![w::spinner(20.0), text("behind the dialog")])
            .padding([SPINNER.height, SPINNER.width])
            .width(Length::Fill)
            .height(Length::Fill);
        let dialog = self.dialog.then(|| {
            let lines = (0..12).map(|i| text(format!("line {i}")).into());
            w::dialog(
                "Confirm sign-in",
                column![
                    text_input("", &self.value).on_input(M::Input),
                    scrollable(column(lines)).height(60),
                    row![w::spinner(16.0), text("Sign in to this account?")],
                ],
                vec![w::primary_button("Sign in", Some(M::None)).into()],
                Some(M::None),
            )
        });
        w::toasts(w::modal(base, dialog, None), &self.toasts, |_| M::None)
    }
}

/// The dialogs and toasts of the client over an animation, with a cursor that
/// blinks in them, a pointer that passes over them and a change of the theme.
/// Returns the pixels repainted by the frames in which only time passed.
fn dialogs(scale: f32, buffers: usize, blink_only: bool) -> Vec<f32> {
    let mut screen = Screen::new(SIZE, scale, buffers);
    let mut app = App {
        dialog: false,
        value: "abc".to_owned(),
        toasts: Vec::new(),
    };
    let mut cache = Cache::new();
    let mut at = Point::new(400.0, 250.0);
    let mut mode = Mode::Light;
    let start = Instant::now();
    let press = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
    let typed = |c: &str| {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Character(c.into()),
            modified_key: keyboard::Key::Character(c.into()),
            physical_key: keyboard::key::Physical::Code(keyboard::key::Code::KeyJ),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::default(),
            text: Some(c.into()),
            repeat: false,
        })
    };
    let mut idle = Vec::new();
    for frame in 0..60_u32 {
        let mut events = Vec::new();
        let mut quiet = false;
        match frame {
            2 => app.dialog = true,
            4 => events.extend([press.clone(), release.clone()]),
            _ if blink_only && frame > 4 => quiet = true,
            12 | 14 => events.push(typed("j")),
            18 => app.toasts.push(w::Toast::new(
                1,
                w::BannerKind::Warning,
                "Secrets stored in an unencrypted file",
                "The system keyring is unavailable.",
            )),
            20..32 => {
                at = Point::new(
                    330.0 + 30.0 * (frame - 20) as f32,
                    170.0 + 12.0 * (frame - 20) as f32,
                );
            }
            34 => events.push(Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Lines { x: 0.0, y: -1.3 },
            })),
            38 => mode = Mode::Dark,
            44 => app.toasts.clear(),
            50 => app.dialog = false,
            _ => quiet = frame > 0,
        }
        if frame == 4 {
            at = Point::new(400.0, 204.0);
        }
        events.push(Event::Mouse(mouse::Event::CursorMoved { position: at }));
        events.push(Event::Window(window::Event::RedrawRequested(
            start + Duration::from_millis(130) * frame,
        )));
        let mut messages = Vec::new();
        let theme = rustket_ui::theme(mode);
        let mut ui = UserInterface::build(app.view(), SIZE, cache, &mut screen.renderer);
        let cursor = mouse::Cursor::Available(at);
        let _ = ui.update(
            &events,
            cursor,
            &mut screen.renderer,
            &mut NoClip,
            &mut messages,
        );
        let style = Style {
            text_color: Color::BLACK,
        };
        ui.draw(&mut screen.renderer, &theme, &style, cursor);
        let shown = screen.present(theme.palette().background);
        cache = ui.into_cache();
        assert_eq!(
            shown.wrong, 0,
            "scale {scale}, buffers {buffers}, frame {frame}"
        );
        if quiet {
            idle.push(shown.repainted);
        }
        for message in messages {
            if let M::Input(value) = message {
                app.value = value;
            }
        }
    }
    idle
}

#[test]
fn dialogs_and_toasts_keep_their_colours() {
    for (scale, buffers) in [(1.0, 1), (1.0, 2), (1.25, 1), (1.5, 2)] {
        dialogs(scale, buffers, false);
    }
}

/// Two spinners and a cursor under and in an open dialog cost their own
/// places, not the dialog with its shadow.
#[test]
fn a_blinking_cursor_repaints_little() {
    let idle = dialogs(1.0, 1, true);
    assert!(idle.len() > 40);
    let most = idle.iter().copied().fold(0.0, f32::max);
    println!(
        "repainted at most {most} of {} pixels",
        SIZE.width * SIZE.height
    );
    assert!(most > 0.0, "nothing moved");
    assert!(most <= 10_000.0, "{idle:?}");
}
