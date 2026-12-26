//! What the text engine (`vendor/cosmic-text`) owes the client: texts of many
//! kinds are shaped, laid out and drawn, whatever their directions, separators
//! and syllables, at a price that follows from their length.
//!
//! A panic below the global font lock poisons it for the whole process, so
//! every case that draws runs in a process of its own ([`run_cases`]).

use std::process::Command;

use iced::advanced::graphics::text::cosmic_text as engine;
use iced::advanced::renderer::{self as adv_renderer, Headless};
use iced::advanced::text::{self as adv_text, Renderer as _};
use iced::advanced::{Clipboard, clipboard};
use iced::advanced::{InputMethod, input_method, widget};
use iced::keyboard::{Modifiers, key::Named};
use iced::widget::{container, scrollable, text, text_editor, text_input};
use iced::{
    Color, Element, Event, Font, Length, Pixels, Point, Rectangle, Size, Theme, alignment,
    keyboard, mouse, window,
};
use iced_runtime::user_interface::{Cache, State, UserInterface};

use rustket_ui::widget::{clamp, ellipsis, multiline};

use engine::{
    Align, Attrs, AttrsList, Fallback as _, FontSystem, PlatformFallback, ShapeLine, Shaping, Wrap,
    fontdb,
};

const SIZE: Size = Size::new(260.0, 160.0);
const TEXT_SIZE: f32 = 14.0;

// ---- texts ----

/// The characters that end a paragraph of the bidirectional algorithm and
/// that the plain text widgets keep inside one line.
const SEPARATORS: [char; 5] = ['\u{1c}', '\u{1d}', '\u{1e}', '\u{85}', '\u{2029}'];

/// Lines whose paragraphs start in different directions.
fn mixed_directions() -> Vec<String> {
    let mut all = Vec::new();
    for s in SEPARATORS {
        all.push(format!("abc{s}אבג"));
        all.push(format!("אבג{s}abc"));
        all.push(format!("{s}אבג def{s}{s} 12 ghi{s}سلام"));
    }
    all
}

/// Every pair of nesting characters, as deep as the algorithm allows and
/// deeper, before a text long enough to wrap.
fn deep_nesting() -> Vec<String> {
    let mut all = Vec::new();
    for marks in [
        "\u{202b}",
        "\u{202a}",
        "\u{202e}",
        "\u{202d}",
        "\u{2067}",
        "\u{2066}",
        "\u{2068}",
        "\u{202b}\u{202a}",
        "\u{2067}\u{2066}",
        "\u{202e}\u{202d}",
    ] {
        for depth in [1, 62, 63, 125] {
            for words in ["plain words ", "אבג דהו ", "ab אב 12 "] {
                all.push(format!("{}{}", marks.repeat(depth), words.repeat(12)));
            }
        }
    }
    all
}

/// Right-to-left lines, alone and with numbers or Latin words in them.
fn right_to_left() -> Vec<String> {
    [
        "שלום עולם",
        "سلام عليكم",
        "שלום 123",
        "\u{200f}abc שלום def",
        "\u{200f}abc",
        "שלום\tעולם\t12",
        "fn main() {}\nשלום עולם\nabc",
        "אבג\n\nדהו 123",
    ]
    .map(String::from)
    .to_vec()
}

/// Letters joined to one syllable, far longer than any language has them.
fn long_syllables() -> Vec<String> {
    let mut all = Vec::new();
    for unit in [
        "क\u{94d}",
        "क\u{94d}\u{200d}",
        "\u{200d}\u{9c3}",
        "\u{bcb}",
        // Digits and signs that belong to a syllable.
        "\u{b2}\u{a40}",
        "\u{a40}\u{c3c}",
        "\u{a40}\u{cf3}",
        // Thai and Lao vowels that are drawn on the letter before them.
        "\u{e33}",
        "\u{eb3}",
        // Balinese, Tibetan and Siddham signs that are drawn before their letter.
        "\u{1b3e}",
        "\u{f3f}",
        "\u{115b8}",
    ] {
        for times in [64, 129, 3_000] {
            all.push(unit.repeat(times));
        }
    }
    // A Khmer letter with invisible joiners.
    all.push(format!("\u{1780}{}", "\u{200c}".repeat(3_000)));
    // A Tamil sign outside the block of the script.
    all.push(format!("\u{11fd0}{}\u{11fd0}", "\u{1cd0}".repeat(300)));
    all
}

/// Syllables of several scripts: a font without rules for them may get their
/// characters in another order.
const OTHER_ORDER: [&str; 5] = [
    "\u{bc8}\u{2084}\u{1cd0}",
    "\u{d48}\u{b2}\u{d01}",
    "\u{a75}\u{ac5}\u{200c}\u{ccb}",
    "\u{a75}\u{b4b}\u{200c}\u{ccb}\u{a75}",
    "\u{a75}\u{9cb}\u{200c}\u{ccb}",
];

/// Lines that do not start with the glyph drawn first, or do not end with the
/// one drawn last.
fn numbers_among_letters() -> Vec<String> {
    let mut all: Vec<String> = [
        "123 שלום",
        "12",
        "שלום 123",
        "שלום 123 עולם 45",
        "123 سلام ٤٥٦",
        "abc אבג",
        "אבג abc",
        "אבג abc 12 דהו",
        "שלום\n4567 שלום\n\n89",
        "(12) שלום",
        "\u{200f}123",
    ]
    .map(String::from)
    .to_vec();
    // Wrapped, with numbers at the starts of several lines.
    all.push("12345 שלום 67890 ".repeat(6));
    all.push("1234567890".repeat(6) + " שלום");
    all
}

fn all_texts() -> Vec<String> {
    let mut all = mixed_directions();
    all.extend(OTHER_ORDER.map(String::from));
    all.extend(deep_nesting());
    all.extend(long_syllables());
    all.extend(right_to_left());
    all.extend(
        [
            "\u{200b}",
            "\u{feff}\u{fffe}\u{ffff}",
            "\u{301}\u{302}",
            "\t",
            "\u{1f}א\u{1f}b",
        ]
        .map(String::from),
    );
    all.extend(numbers_among_letters());
    all
}

// ---- cases in a process of their own ----

const CASE: &str = "RUSTKET_TEXT_ENGINE_CASE";

type View = fn(&str);

/// The ways a text reaches the screen.
const VIEWS: &[(&str, View)] = &[
    ("plain", |s| draw(plain(s).width(200.0).into())),
    ("centred", |s| {
        draw(plain(s).width(200.0).align_x(iced::Center).into())
    }),
    ("right", |s| {
        draw(plain(s).width(200.0).align_x(iced::Right).into())
    }),
    ("justified", |s| {
        draw(
            plain(s)
                .width(200.0)
                .align_x(adv_text::Alignment::Justified)
                .into(),
        )
    }),
    ("rich", |s| draw(rich(s).width(200.0).into())),
    ("rich-pointed", pointed),
    ("clamped", |s| draw(clamp(s).lines(2).into())),
    ("ellipsis", |s| draw(ellipsis(s).into())),
    ("sideways", |s| draw(sideways(plain(s).into()))),
    ("sideways-unwrapped", |s| {
        draw(sideways(plain(s).wrapping(adv_text::Wrapping::None).into()))
    }),
    ("sideways-centred", |s| {
        draw(sideways(plain(s).align_x(iced::Center).into()))
    }),
    ("sideways-right", |s| {
        draw(sideways(plain(s).align_x(iced::Right).into()))
    }),
    ("sideways-rich", |s| {
        draw(sideways(rich(s).wrapping(adv_text::Wrapping::None).into()))
    }),
    ("sideways-rich-centred", |s| {
        draw(sideways(rich(s).align_x(iced::Center).into()))
    }),
    ("sideways-rich-right", |s| {
        draw(sideways(rich(s).align_x(iced::Right).into()))
    }),
    ("filled", filled),
    ("input-set", |s| drop(input(s, None))),
    ("input-placeholder", |s| draw(text_input(s, "").into())),
    ("input-pasted", |s| {
        let pasted = input("", Some(s)).expect("the paste reaches the input");
        drop(input(&pasted, None));
    }),
    ("editor-set", |s| {
        editor(&mut text_editor::Content::with_text(s));
    }),
    ("editor-pasted", |s| {
        let mut content = text_editor::Content::with_text("one\ntwo");
        editor(&mut content);
        content.perform(text_editor::Action::Edit(text_editor::Edit::Paste(
            std::sync::Arc::new(s.to_owned()),
        )));
        editor(&mut content);
    }),
    ("editor-walked", walked),
];

/// The child half of [`run_cases`]: draws one text in one view.
#[test]
fn one_case() {
    let Ok(case) = std::env::var(CASE) else {
        return;
    };
    let (view, texts) = case.split_once(' ').expect("a view and texts");
    let (_, show) = VIEWS.iter().find(|(name, _)| *name == view).expect("view");
    for index in texts.split(',') {
        show(&all_texts()[index.parse::<usize>().expect("a number")]);
        println!("drawn {index}");
    }
}

/// Draws every text of `texts` in every view of `views` in child processes and
/// names each pair whose process did not end well.
fn run_cases(views: &[&str], texts: &[String]) {
    let all = all_texts();
    let indices: Vec<usize> = texts
        .iter()
        .map(|t| all.iter().position(|a| a == t).expect("a known text"))
        .collect();
    let mut failed = Vec::new();
    for view in views {
        assert!(VIEWS.iter().any(|(name, _)| name == view), "{view}");
        // One process as long as nothing fails, a new one after each failure.
        let mut left = &indices[..];
        while !left.is_empty() {
            let list: Vec<String> = left.iter().map(usize::to_string).collect();
            let out = Command::new(std::env::current_exe().expect("test program"))
                .args(["one_case", "--exact", "--nocapture", "--test-threads=1"])
                .env(CASE, format!("{view} {}", list.join(",")))
                .output()
                .expect("child process");
            let stdout = String::from_utf8_lossy(&out.stdout);
            let drawn = stdout.matches("drawn ").count();
            if out.status.success() {
                assert_eq!(drawn, left.len(), "{view}: {stdout}");
                break;
            }
            let stderr = String::from_utf8_lossy(&out.stderr);
            let why = stderr
                .lines()
                .skip_while(|l| !l.contains("panicked at"))
                .take(2)
                .collect::<Vec<_>>()
                .join(" ");
            failed.push(format!(
                "{view}: {:?}: {} {why}",
                all[left[drawn]].chars().take(80).collect::<String>(),
                out.status
            ));
            left = &left[drawn + 1..];
        }
    }
    assert!(
        failed.is_empty(),
        "{} of {} ended the program:\n{}",
        failed.len(),
        views.len() * texts.len(),
        failed.join("\n")
    );
}

#[derive(Debug, Clone)]
enum M {
    Input(String),
    Edit,
    Link,
}

type El<'a> = Element<'a, M, Theme, iced::Renderer>;

fn plain<'a>(s: &str) -> text::Text<'a, Theme, iced::Renderer> {
    text(s.to_owned()).size(TEXT_SIZE)
}

fn rich<'a>(s: &str) -> rustket_ui::widget::selectable::Rich<'a, (), M> {
    rustket_ui::widget::selectable::rich(vec![adv_text::Span::new(s.to_owned())])
        .size(TEXT_SIZE)
        .on_link_click(|()| M::Link)
}

/// `content` in a scroller that gives it no width limit.
fn sideways<'a>(content: El<'a>) -> El<'a> {
    scrollable(content)
        .direction(scrollable::Direction::Both {
            vertical: scrollable::Scrollbar::default(),
            horizontal: scrollable::Scrollbar::default(),
        })
        .into()
}

struct Clip(Option<String>);

impl Clipboard for Clip {
    fn read(&self, _kind: clipboard::Kind) -> Option<String> {
        self.0.clone()
    }

    fn write(&mut self, _kind: clipboard::Kind, _contents: String) {}
}

fn renderer() -> iced::Renderer {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let mut fonts = iced::advanced::graphics::text::font_system()
            .write()
            .expect("font system");
        for f in rustket_ui::fonts() {
            fonts.load_font(f);
        }
        // This machine may have no font for the script.
        fonts.load_font(indic_font().into());
    });
    iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
        rustket_ui::theme::font_regular(),
        Pixels(TEXT_SIZE),
    ))
}

fn screenshot(r: &mut iced::Renderer) {
    let _ = r.screenshot(
        Size::new(SIZE.width as u32, SIZE.height as u32),
        1.0,
        Color::WHITE,
    );
}

/// Lays `content` out, sends it `events` one after the other and draws it.
fn drive(content: El<'_>, events: &[Event], clip: Option<String>) -> Vec<M> {
    let mut r = renderer();
    let content = container(content).width(Length::Fill).height(Length::Fill);
    let mut ui = UserInterface::build(content, SIZE, Cache::new(), &mut r);
    let mut messages = Vec::new();
    let mut clip = Clip(clip);
    let theme = rustket_ui::theme(rustket_ui::Mode::Light);
    let mut cursor = mouse::Cursor::Available(Point::new(20.0, 10.0));
    for batch in std::iter::once(&[][..]).chain(events.chunks(1)) {
        if let [Event::Mouse(mouse::Event::CursorMoved { position })] = batch {
            cursor = mouse::Cursor::Available(*position);
        }
        let _ = ui.update(batch, cursor, &mut r, &mut clip, &mut messages);
        ui.draw(
            &mut r,
            &theme,
            &adv_renderer::Style {
                text_color: Color::BLACK,
            },
            cursor,
        );
    }
    screenshot(&mut r);
    messages
}

fn draw(content: El<'_>) {
    drive(content, &[], None);
}

/// A message's text under a mouse that passes over its first lines, then
/// selects them and copies.
fn pointed(s: &str) {
    let moves = || {
        [8.0, 26.0].into_iter().flat_map(|y| {
            (0..100).map(move |x| {
                Event::Mouse(mouse::Event::CursorMoved {
                    position: Point::new(x as f32 * 2.0 + 0.5, y),
                })
            })
        })
    };
    let [press, release] = click();
    let mut events: Vec<Event> = moves().collect();
    events.push(Event::Mouse(mouse::Event::CursorMoved {
        position: Point::new(0.5, 8.0),
    }));
    events.push(press);
    events.extend(moves());
    events.push(release);
    events.push(key(
        "c",
        keyboard::key::Code::KeyC,
        keyboard::Modifiers::COMMAND,
    ));
    drive(rich(s).width(200.0).into(), &events, None);
}

/// Text painted without a widget of its own, as the lists of a menu do.
fn filled(s: &str) {
    let mut r = renderer();
    for align_x in [
        adv_text::Alignment::Default,
        adv_text::Alignment::Center,
        adv_text::Alignment::Right,
    ] {
        r.fill_text(
            adv_text::Text {
                content: s.to_owned(),
                bounds: Size::new(f32::INFINITY, 40.0),
                size: Pixels(TEXT_SIZE),
                line_height: adv_text::LineHeight::default(),
                font: Font::DEFAULT,
                align_x,
                align_y: alignment::Vertical::Center,
                shaping: adv_text::Shaping::Advanced,
                wrapping: adv_text::Wrapping::default(),
            },
            Point::new(20.0, 20.0),
            Color::BLACK,
            Rectangle::with_size(SIZE),
        );
    }
    screenshot(&mut r);
}

fn click() -> [Event; 2] {
    [
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
    ]
}

fn key(c: &str, code: keyboard::key::Code, modifiers: keyboard::Modifiers) -> Event {
    Event::Keyboard(keyboard::Event::KeyPressed {
        key: keyboard::Key::Character(c.into()),
        modified_key: keyboard::Key::Character(c.into()),
        physical_key: keyboard::key::Physical::Code(code),
        location: keyboard::Location::Standard,
        modifiers,
        text: None,
        repeat: false,
    })
}

/// An input with `value`: clicked, `paste` pasted, everything selected.
/// Returns the value it asked for.
fn input(value: &str, paste: Option<&str>) -> Option<String> {
    let mut events = click().to_vec();
    let command = keyboard::Modifiers::COMMAND;
    events.push(Event::Keyboard(keyboard::Event::ModifiersChanged(command)));
    if paste.is_some() {
        events.push(key("v", keyboard::key::Code::KeyV, command));
    }
    events.push(key("a", keyboard::key::Code::KeyA, command));
    let field = text_input("", value).on_input(M::Input).width(200.0);
    drive(field.into(), &events, paste.map(String::from))
        .into_iter()
        .filter_map(|m| match m {
            M::Input(s) => Some(s),
            _ => None,
        })
        .next_back()
}

/// An editor with `content`: drawn as it is, then focused, with the cursor in
/// several places and with parts of the text selected.
fn editor(content: &mut text_editor::Content) {
    use text_editor::{Action, Motion};
    let show = |content: &text_editor::Content| {
        let field = text_editor(content).on_action(|_| M::Edit).width(200.0);
        drive(field.into(), &click(), None);
    };
    show(content);
    for motion in [
        Motion::DocumentStart,
        Motion::Right,
        Motion::WordRight,
        Motion::End,
        Motion::Down,
        Motion::DocumentEnd,
        Motion::Left,
        Motion::Up,
        Motion::Home,
    ] {
        content.perform(Action::Move(motion));
        show(content);
    }
    for motion in [Motion::Right, Motion::End, Motion::DocumentEnd] {
        content.perform(Action::Select(motion));
        show(content);
    }
    content.perform(Action::SelectAll);
    show(content);
}

/// An editor with the cursor at every place of `s`, alone, with text of an
/// input method and as the end of a selection from three other places.
fn walked(s: &str) {
    use text_editor::{Cursor, Position};
    let mut content = text_editor::Content::with_text(s);
    let places: Vec<Position> = s
        .split('\n')
        .enumerate()
        .flat_map(|(line, text)| {
            let ends = text.char_indices().map(|(i, _)| i).chain([text.len()]);
            ends.map(move |column| Position { line, column })
        })
        .collect();
    let mut compose = click().to_vec();
    compose.push(Event::InputMethod(input_method::Event::Opened));
    compose.push(Event::InputMethod(input_method::Event::Preedit(
        "3 של".into(),
        Some(1..2),
    )));
    for position in &places {
        for from in [
            None,
            Some(0),
            Some(places.len() / 2),
            Some(places.len() - 1),
        ] {
            content.move_to(Cursor {
                position: *position,
                selection: from.map(|i: usize| places[i]),
            });
            let field = text_editor(&content).on_action(|_| M::Edit).width(150.0);
            drive(field.into(), &compose, None);
        }
    }
}

const PLAIN_VIEWS: [&str; 7] = [
    "plain",
    "centred",
    "right",
    "justified",
    "rich",
    "rich-pointed",
    "filled",
];

/// One line may hold paragraphs of both directions.
#[test]
fn mixed_directions_in_one_line_are_drawn() {
    run_cases(&PLAIN_VIEWS, &mixed_directions());
}

/// Direction marks nested to the limit of the algorithm, in lines that wrap.
#[test]
fn deep_nesting_wraps() {
    run_cases(&PLAIN_VIEWS, &deep_nesting());
}

/// A syllable may have any length, wherever it is shown.
#[test]
fn long_syllables_are_drawn() {
    let views = [
        "plain",
        "rich",
        "clamped",
        "ellipsis",
        "input-set",
        "input-pasted",
        "editor-set",
        "editor-pasted",
    ];
    run_cases(&views, &long_syllables());
}

/// Code blocks, formulas and tables scroll sideways: their text has no width
/// limit.
#[test]
fn right_to_left_without_a_width() {
    let views: Vec<&str> = VIEWS
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| name.starts_with("sideways") || *name == "filled")
        .collect();
    let mut texts = right_to_left();
    texts.push("123 שלום".into());
    run_cases(&views, &texts);
}

/// Fields filled with a text and fields it is pasted into.
#[test]
fn inputs_and_editors_take_any_text() {
    let views: Vec<&str> = VIEWS
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| name.starts_with("input") || name.starts_with("editor"))
        .collect();
    let mut texts = mixed_directions();
    texts.extend(right_to_left());
    texts.extend(deep_nesting().into_iter().step_by(7));
    run_cases(&views, &texts);
}

/// The cursor may stand anywhere in a line of both directions.
#[test]
fn a_cursor_among_numbers_and_letters() {
    run_cases(
        &["editor-set", "editor-pasted", "editor-walked"],
        &numbers_among_letters(),
    );
}

/// In a right-to-left line the cursor stands where its text is drawn, and what
/// is selected is marked, no more.
#[test]
fn the_cursor_stands_at_its_letter() {
    use adv_text::Editor as _;
    use adv_text::editor::{Cursor, Position, Selection};
    let _ = renderer();
    let selection = |text: &str, from: Option<usize>, to: usize| {
        let mut editor = <iced::Renderer as adv_text::Renderer>::Editor::with_text(text);
        editor.update(
            Size::new(300.0, 100.0),
            rustket_ui::theme::font_regular(),
            Pixels(TEXT_SIZE),
            adv_text::LineHeight::default(),
            adv_text::Wrapping::Word,
            &mut adv_text::highlighter::PlainText,
        );
        let at = |column| Position { line: 0, column };
        editor.move_to(Cursor {
            position: at(to),
            selection: from.map(at),
        });
        editor.selection()
    };
    let caret = |text, index| match selection(text, None, index) {
        Selection::Caret(point) => point.x,
        Selection::Range(_) => panic!("a selection"),
    };
    let marked = |text, from, to| match selection(text, Some(from), to) {
        Selection::Range(parts) => parts,
        Selection::Caret(_) => panic!("no selection"),
    };
    let near = |a: f32, b: f32| (a - b).abs() < 0.2;

    // Drawn as "ABC 123" at the right edge of the field, each letter to the
    // left of the one before it.
    let text = "123 אבג";
    let digits: Vec<f32> = (0..=3).map(|i| caret(text, i)).collect();
    assert!(digits.windows(2).all(|w| w[0] < w[1]), "{digits:?}");
    // At the start of the line, inside the field.
    assert!(near(digits[3], 299.0), "{digits:?}");
    let letters: Vec<f32> = [4, 6, 8, 10].map(|i| caret(text, i)).to_vec();
    assert!(letters[0] < digits[0], "{letters:?} {digits:?}");
    assert!(letters.windows(2).all(|w| w[0] > w[1]), "{letters:?}");

    let number = marked(text, 0, 3);
    assert_eq!(number.len(), 1);
    assert!(near(number[0].x, digits[0]) && near(number[0].width, 300.0 - digits[0]));
    // The last digit and the first letter do not touch.
    let both = marked(text, 2, 6);
    assert_eq!(both.len(), 2, "{both:?}");
    let all = marked(text, 0, text.len());
    assert_eq!(all.len(), 1, "{all:?}");
    assert!(near(all[0].x, letters[3]) && near(all[0].width, 300.0 - letters[3]));

    // Left to right nothing is new.
    let plain: Vec<f32> = (0..=7).map(|i| caret("abc def", i)).collect();
    assert!(plain[0] == 0.0 && plain.windows(2).all(|w| w[0] < w[1]));
    let word = marked("abc def", 4, 7);
    assert!(
        word.len() == 1 && near(word[0].x, plain[4]) && near(word[0].width, plain[7] - plain[4])
    );
}

/// Pixels of the cursor that are seen in a focused editor 300 pixels wide.
fn cursor_pixels(text: &str, column: usize) -> usize {
    let size = Size::new(300.0, 80.0);
    let picture = |focus: bool| {
        let mut renderer = renderer();
        let mut content = text_editor::Content::with_text(text);
        content.move_to(text_editor::Cursor {
            position: text_editor::Position { line: 0, column },
            selection: None,
        });
        // The frame tells the focus too: it is left out.
        let plain = |theme: &Theme, _| text_editor::Style {
            background: Color::WHITE.into(),
            border: iced::Border::default(),
            placeholder: Color::WHITE,
            value: Color::BLACK,
            selection: theme.palette().primary,
        };
        let field = text_editor(&content)
            .on_action(|_| M::Edit)
            .padding(0)
            .style(plain);
        let element: Element<'_, M> = field.into();
        let mut ui = UserInterface::build(element, size, Cache::new(), &mut renderer);
        let mut events = Vec::new();
        if focus {
            events.extend(click());
        }
        events.push(Event::Window(window::Event::RedrawRequested(
            std::time::Instant::now(),
        )));
        let at = mouse::Cursor::Available(Point::new(20.0, 10.0));
        let _ = ui.update(&events, at, &mut renderer, &mut Clip(None), &mut Vec::new());
        let style = adv_renderer::Style {
            text_color: Color::BLACK,
        };
        ui.draw(
            &mut renderer,
            &rustket_ui::theme(rustket_ui::Mode::Light),
            &style,
            at,
        );
        renderer.screenshot(Size::new(300, 80), 1.0, Color::WHITE)
    };
    let (with, without) = (picture(true), picture(false));
    with.chunks(4)
        .zip(without.chunks(4))
        .filter(|(a, b)| a != b)
        .count()
}

/// The cursor is seen wherever it stands, also at the start of a right-to-left
/// line, which is the edge of the field.
#[test]
fn the_cursor_is_seen_everywhere() {
    for text in ["abc def", "שלום עולם", "سلام عليكم", "123 שלום", "שלום 123"]
    {
        for column in text.char_indices().map(|(i, _)| i).chain([text.len()]) {
            let seen = cursor_pixels(text, column);
            assert!(seen >= 10, "{text:?} at {column}: {seen} pixels");
        }
    }
}

/// Home, End and a click beside the line or under it go to the ends of the
/// text, not to those of the glyph drawn first or last.
#[test]
fn the_ends_of_a_line_of_both_directions() {
    use adv_text::Editor as _;
    use adv_text::editor::{Action, Cursor, Motion, Position};
    let _ = renderer();
    for (text, rtl) in [
        ("123 שלום", true),
        ("שלום 123", true),
        ("שלום עולם", true),
        ("(12) שלום 34", true),
        ("abc אבג", false),
        ("abc 12", false),
        ("", false),
    ] {
        let after = |action: Action| {
            let mut editor = <iced::Renderer as adv_text::Renderer>::Editor::with_text(text);
            editor.update(
                Size::new(300.0, 100.0),
                rustket_ui::theme::font_regular(),
                Pixels(TEXT_SIZE),
                adv_text::LineHeight::default(),
                adv_text::Wrapping::Word,
                &mut adv_text::highlighter::PlainText,
            );
            let middle = text.char_indices().nth(2).map_or(0, |(i, _)| i);
            editor.move_to(Cursor {
                position: Position {
                    line: 0,
                    column: middle,
                },
                selection: None,
            });
            editor.perform(action);
            editor.cursor().position.column
        };
        assert_eq!(after(Action::Move(Motion::Home)), 0, "Home in {text:?}");
        assert_eq!(
            after(Action::Move(Motion::End)),
            text.len(),
            "End in {text:?}"
        );
        let (start, end) = if rtl { (310.0, 1.0) } else { (-5.0, 290.0) };
        let click = |x, y| after(Action::Click(Point::new(x, y)));
        assert_eq!(click(start, 8.0), 0, "before {text:?}");
        assert_eq!(click(end, 8.0), text.len(), "after {text:?}");
        assert_eq!(click(150.0, 90.0), text.len(), "under {text:?}");
    }

    // In a wrapped line they are those of the line on the screen.
    let text = "12345 שלום 67890 ".repeat(6);
    let mut editor = <iced::Renderer as adv_text::Renderer>::Editor::with_text(&text);
    editor.update(
        Size::new(150.0, 400.0),
        rustket_ui::theme::font_regular(),
        Pixels(TEXT_SIZE),
        adv_text::LineHeight::default(),
        adv_text::Wrapping::Word,
        &mut adv_text::highlighter::PlainText,
    );
    // Inside of a number.
    let middle = text.len() / 2 + 2;
    let mut ends = Vec::new();
    for motion in [Motion::Home, Motion::End] {
        editor.move_to(Cursor {
            position: Position {
                line: 0,
                column: middle,
            },
            selection: None,
        });
        editor.perform(Action::Move(motion));
        ends.push(editor.cursor().position.column);
    }
    let [home, end] = ends[..] else {
        unreachable!()
    };
    assert!(0 < home && home < middle, "{ends:?}");
    assert!(middle < end && end < text.len(), "{ends:?}");
}

/// A long text in a low editor: the wheel turns it away from the cursor, then
/// a key changes it.
#[test]
fn a_cursor_out_of_view_is_no_trouble() {
    use text_editor::{Action, Edit, Motion};
    let show = |content: &text_editor::Content| {
        let field = text_editor(content).on_action(|_| M::Edit).height(100.0);
        drive(field.into(), &click(), None);
    };
    let texts = [format!("a{}b", "\n".repeat(40)), "line\n".repeat(40)];
    for text in &texts {
        for (motion, lines) in [(Motion::DocumentStart, 8), (Motion::DocumentEnd, -8)] {
            for key in [
                Edit::Delete,
                Edit::Backspace,
                Edit::Insert('x'),
                Edit::Enter,
            ] {
                let mut content = text_editor::Content::with_text(text);
                show(&content);
                content.perform(Action::Move(motion));
                show(&content);
                for _ in 0..4 {
                    content.perform(Action::Scroll { lines });
                    show(&content);
                }
                content.perform(Action::Edit(key));
                show(&content);
            }
        }
    }
}

/// A field for several lines, used through the events of a window.
struct Typing {
    content: text_editor::Content,
    cache: Cache,
    renderer: iced::Renderer,
    width: f32,
    /// Of the window; the field takes what it needs of it.
    height: f32,
    mouse: Point,
}

/// The insets and the largest height of the message field.
const INSET: Point = Point::new(12.0, 10.0);
const TALLEST: f32 = 204.0;
const LINE: f32 = 14.0 * 1.3;

impl Typing {
    /// An empty field, clicked.
    fn new(width: f32) -> Self {
        let mut field = Self {
            content: text_editor::Content::new(),
            cache: Cache::new(),
            renderer: renderer(),
            width,
            height: 240.0,
            mouse: INSET,
        };
        for event in click() {
            field.send(event);
        }
        field
    }

    fn size(&self) -> Size {
        Size::new(self.width, self.height)
    }

    /// Sends `event`, then draws the next frame. Returns where the cursor is
    /// (of a selection its first line) from the corner of the text, and the
    /// height of the field.
    fn send(&mut self, event: Event) -> (Point, f32) {
        let mut messages = Vec::new();
        self.frame(event, &mut messages);
        for action in messages {
            self.content.perform(action);
        }
        let now = Event::Window(window::Event::RedrawRequested(std::time::Instant::now()));
        self.frame(now, &mut Vec::new())
    }

    /// The next frame, with nothing new but perhaps the width.
    fn settle(&mut self) -> (Point, f32) {
        self.send(Event::Window(window::Event::Focused))
    }

    /// Turns the wheel by so many lines, towards the start of the text or away
    /// from it.
    fn turn(&mut self, lines: f32) -> (Point, f32) {
        self.mouse = Point::new(INSET.x + 1.0, INSET.y + 1.0);
        let delta = mouse::ScrollDelta::Lines { x: 0.0, y: lines };
        self.send(Event::Mouse(mouse::Event::WheelScrolled { delta }));
        self.settle()
    }

    fn frame(&mut self, event: Event, messages: &mut Vec<text_editor::Action>) -> (Point, f32) {
        /// The bounds of the one field.
        struct Height(f32);
        impl widget::Operation for Height {
            fn traverse(&mut self, inside: &mut dyn FnMut(&mut dyn widget::Operation)) {
                inside(self);
            }
            fn focusable(
                &mut self,
                _: Option<&widget::Id>,
                bounds: Rectangle,
                _: &mut dyn widget::operation::Focusable,
            ) {
                self.0 = bounds.height;
            }
        }
        let size = self.size();
        let field = multiline(&self.content)
            .on_action(|action| action)
            .padding([INSET.y, INSET.x])
            .size(TEXT_SIZE)
            .max_height(TALLEST);
        let element: Element<'_, text_editor::Action> = container(field).into();
        let r = &mut self.renderer;
        let mut ui = UserInterface::build(element, size, std::mem::take(&mut self.cache), r);
        let at = mouse::Cursor::Available(self.mouse);
        let (state, _) = ui.update(&[event], at, r, &mut Clip(None), messages);
        let style = adv_renderer::Style {
            text_color: Color::BLACK,
        };
        ui.draw(r, &rustket_ui::theme(rustket_ui::Mode::Light), &style, at);
        let mut height = Height(0.0);
        ui.operate(r, &mut height);
        self.cache = ui.into_cache();
        let cursor = match state {
            State::Updated {
                input_method: InputMethod::Enabled { cursor, .. },
                ..
            } => Point::new(cursor.x - INSET.x, cursor.y - INSET.y),
            _ => Point::ORIGIN,
        };
        (cursor, height.0)
    }

    fn letter(&mut self, c: char) -> (Point, f32) {
        let mut text = [0; 4];
        let text: &str = c.encode_utf8(&mut text);
        let key = match c {
            ' ' => keyboard::Key::Named(Named::Space),
            _ => keyboard::Key::Character(text.into()),
        };
        self.send(pressed(key, Modifiers::empty(), Some(text)))
    }

    fn write(&mut self, text: &str) -> (Point, f32) {
        text.chars().map(|c| self.letter(c)).last().expect("a text")
    }

    fn key(&mut self, key: Named) -> Point {
        let key = keyboard::Key::Named(key);
        self.send(pressed(key, Modifiers::empty(), None)).0
    }

    fn select(&mut self, key: Named) -> Option<String> {
        let key = keyboard::Key::Named(key);
        self.send(pressed(key, Modifiers::SHIFT, None));
        self.content.selection()
    }

    fn click(&mut self, at: Point) -> Point {
        self.mouse = Point::new(INSET.x + at.x, INSET.y + at.y);
        // Far from the last click, or it would be a double one.
        let [press, release] = click();
        self.send(press);
        self.send(release).0
    }

    fn column(&self) -> usize {
        self.content.cursor().position.column
    }

    /// The cursor is inside the part of the field that shows text.
    fn sees(&self, at: Point) -> bool {
        let right = self.width - 2.0 * INSET.x;
        let bottom = TALLEST - 2.0 * INSET.y - LINE;
        (0.0..right).contains(&at.x) && (-0.1..bottom + 0.1).contains(&at.y)
    }
}

fn pressed(key: keyboard::Key, modifiers: Modifiers, text: Option<&str>) -> Event {
    Event::Keyboard(keyboard::Event::KeyPressed {
        key: key.clone(),
        modified_key: key,
        physical_key: keyboard::key::Physical::Code(keyboard::key::Code::KeyA),
        location: keyboard::Location::Standard,
        modifiers,
        text: text.map(Into::into),
        repeat: false,
    })
}

const LINK: &str = "https://example.org/files/2026/reports/";

/// Texts without a place to break and one with many, longer than the field
/// can show at once.
fn long_texts() -> [String; 5] {
    let sentence = "Проверяем длинное сообщение, которое не помещается в строку, ".repeat(9);
    [
        "щ".repeat(400),
        LINK.repeat(12),
        sentence.replace(' ', "\u{a0}"),
        format!("{} {}", &sentence[..60], LINK.repeat(12)),
        sentence,
    ]
}

/// Behind each typed character stands the cursor, inside the field, which
/// grows with the lines and then turns to the last one.
#[test]
fn what_is_typed_is_seen() {
    for text in long_texts() {
        let mut field = Typing::new(300.0);
        let mut last = Point::new(-1.0, 0.0);
        let mut lines = 1;
        for (i, c) in text.chars().enumerate() {
            let (at, height) = field.letter(c);
            let place = format!("{i} ({c:?}) of {:.40}", text);
            assert!(field.sees(at), "{place}: {at:?}");
            // A line further, or in the lowest one of a full field.
            if at.x < last.x {
                lines += 1;
            } else if c != ' ' {
                assert!(at.x > last.x, "{place}: {last:?} {at:?}");
            }
            let full = TALLEST - 2.0 * INSET.y;
            let shown = (lines as f32 * LINE).min(full);
            // iced lets the text of a full field stand in its insets too.
            let more = if shown < full { 0.1 } else { 2.0 * INSET.y };
            let text_height = height - 2.0 * INSET.y;
            assert!(
                (shown - 0.1..=shown + more).contains(&text_height),
                "{place}: {height}"
            );
            assert!((at.y - (shown - LINE)).abs() < 0.1, "{place}: {at:?}");
            last = at;
        }
        assert!(lines > 11, "{lines}");
        assert_eq!(field.content.text(), text);
    }
}

/// The same after a letter was taken back, and after the cursor came to the
/// end from the left.
#[test]
fn typing_goes_on_in_sight() {
    let steps: [&[Named]; 4] = [
        &[Named::Backspace],
        &[Named::ArrowLeft, Named::Delete],
        &[Named::ArrowLeft, Named::ArrowRight],
        &[Named::Home, Named::End],
    ];
    for text in long_texts() {
        for keys in steps {
            let mut field = Typing::new(300.0);
            field.write(&text);
            let mut places: Vec<Point> = keys.iter().map(|key| field.key(*key)).collect();
            places.extend("abc".chars().map(|c| field.letter(c).0));
            for at in places {
                assert!(
                    field.sees(at) && at.y > 100.0,
                    "{keys:?} in {text:.40}: {at:?}"
                );
            }
        }
    }
}

/// Spaces at the end of a full line are not drawn. The cursor stays in sight
/// among them and the text keeps them.
#[test]
fn spaces_at_the_end_of_a_line() {
    for text in ["щ".repeat(400), "слово ".repeat(80)] {
        let mut field = Typing::new(300.0);
        let mut typed = text.clone();
        field.write(&text);
        // To the end of a line, wherever that is.
        for _ in 0..60 {
            typed.push(' ');
            let (at, _) = field.letter(' ');
            assert!(field.sees(at) && at.y > 100.0, "{at:?}");
        }
        for key in [Named::ArrowLeft, Named::ArrowRight] {
            for _ in 0..60 {
                let at = field.key(key);
                assert!(field.sees(at) && at.y > 100.0, "{key:?}: {at:?}");
            }
        }
        assert_eq!(field.content.text(), typed);
    }
}

/// Keys, clicks and selections across a break inside of a word.
#[test]
fn a_break_inside_a_word() {
    let mut field = Typing::new(300.0);
    let text: String = ('a'..='z').cycle().take(130).collect();
    field.write(&text);
    let near = |a: f32, b: f32| (a - b).abs() < 0.1;

    let end = field.key(Named::Home);
    let start = field.column();
    assert!(near(end.x, 0.0) && start > 60, "{end:?} {start}");
    let line = end.y;
    // Over the break to the left the cursor is behind the letter before it.
    let left = field.key(Named::ArrowLeft);
    assert!(near(left.y, line - LINE) && left.x > 200.0, "{left:?}");
    assert_eq!(field.column(), start - 1);
    field.key(Named::ArrowRight);
    assert_eq!(field.column(), start);
    let right = field.key(Named::ArrowRight);
    assert!(near(right.y, line) && right.x > 0.0, "{right:?}");

    // The same place of the text is seen at the end of the line before.
    let up = field.key(Named::ArrowUp);
    assert!(near(up.y, line - LINE), "{up:?}");
    let ended = field.key(Named::End);
    assert!(near(ended.y, line - LINE) && ended.x > 200.0, "{ended:?}");
    assert_eq!(field.column(), start);
    let home = field.key(Named::Home);
    assert!(near(home.y, line - LINE) && near(home.x, 0.0), "{home:?}");
    let down = field.key(Named::ArrowDown);
    assert!(near(down.y, line) && near(down.x, 0.0), "{down:?}");
    assert_eq!(field.column(), start);

    // Selected over the break, and marked on both lines.
    field.key(Named::ArrowLeft);
    field.key(Named::ArrowLeft);
    let mut marked = None;
    for _ in 0..4 {
        marked = field.select(Named::ArrowRight);
    }
    assert_eq!(marked.as_deref(), Some(&text[start - 2..start + 2]));

    // Clicked beside the end of the upper line, then at the lower one.
    let at = field.click(Point::new(275.0, line - LINE / 2.0));
    assert!(near(at.y, line - LINE) && field.column() == start, "{at:?}");
    field.letter('!');
    assert_eq!(field.content.text().find('!'), Some(start));
    field.key(Named::Backspace);
    let at = field.click(Point::new(1.0, line + LINE / 2.0));
    assert!(near(at.y, line) && field.column() == start, "{at:?}");
}

/// Between two edits of the text: `field`, as wide as it is, looks like a new
/// one in which the same text stands, its end in sight.
fn assert_like_new(field: &mut Typing, place: &str) {
    let (at, height) = field.settle();
    let mut new = Typing::new(field.width);
    new.content
        .perform(text_editor::Action::Edit(text_editor::Edit::Paste(
            std::sync::Arc::new(field.content.text()),
        )));
    let (new_at, new_height) = new.settle();
    assert!(field.sees(at), "{place}: {at:?}");
    assert!(
        (height - new_height).abs() < 0.1 && at.distance(new_at) < 0.1,
        "{place}: {at:?} in {height}, not {new_at:?} in {new_height}"
    );
}

/// A field that showed the end of a long text shows all of it once there is
/// room: after it got wider, and while the text gets shorter.
#[test]
fn a_text_that_has_room_is_shown_whole() {
    let mut texts = long_texts().to_vec();
    texts.push(texts[4].replacen(", ", "\n", 3));
    for text in texts {
        let mut field = Typing::new(300.0);
        let (_, full) = field.write(&text);
        field.width = 900.0;
        assert_like_new(&mut field, "wider");
        let (_, height) = field.settle();
        // Fewer lines than have room.
        assert!(height < full - LINE, "{height} {full}");
        field.width = 300.0;
        assert_like_new(&mut field, "as before");

        field.select(Named::ArrowLeft);
        for _ in 0..text.chars().count() / 2 {
            field.select(Named::ArrowLeft);
        }
        field.key(Named::Delete);
        assert_like_new(&mut field, "half of it");
        field.write("abc");
        assert_like_new(&mut field, "typed on");
        let mut left = field.content.text().chars().count();
        while left > 0 {
            field.key(Named::Backspace);
            left -= 1;
            if left.is_multiple_of(20) {
                assert_like_new(&mut field, &format!("{left} left of {text:.40}"));
            }
        }
        assert!(field.content.text().is_empty());
    }
}

/// A window that gets narrower and wider while a message is typed.
#[test]
fn typing_in_a_field_that_changes_its_width() {
    for text in long_texts() {
        let mut field = Typing::new(300.0);
        let mut widths = [900.0, 420.0, 1500.0, 250.0, 700.0, 300.0]
            .into_iter()
            .cycle();
        for (i, c) in text.chars().enumerate() {
            if i % 25 == 24 {
                field.width = widths.next().expect("a width");
                assert_like_new(&mut field, &format!("{i} of {text:.40}"));
            }
            let (at, _) = field.letter(c);
            assert!(field.sees(at), "{i} of {text:.40}: {at:?}");
        }
        assert_eq!(field.content.text(), text);
    }
}

/// The field changes its width: a cursor in sight stays in sight, wherever in
/// the text. Once the wheel has turned it away the view stays where it is,
/// until something is typed.
#[test]
fn a_change_of_the_width_keeps_the_view() {
    let widths = [250.0, 330.0, 280.0, 420.0, 260.0, 300.0];
    let [letters, .., sentences] = long_texts();
    for text in [letters.repeat(3), sentences.repeat(3)] {
        let mut field = Typing::new(300.0);
        field.write(&text);
        for _ in 0..12 {
            field.key(Named::ArrowUp);
        }
        let column = field.column();
        for width in widths {
            field.width = width;
            let (at, _) = field.settle();
            assert!(field.sees(at), "{width}: {at:?} in {text:.40}");
        }
        assert_eq!(field.column(), column);

        // To the first line, and never past it.
        let (at, _) = field.turn(200.0);
        assert!(at.y > TALLEST, "{at:?}");
        // Clicked by turns at two places, or it would be a double click.
        for (width, x) in widths.into_iter().zip([1.0, 60.0].into_iter().cycle()) {
            field.width = width;
            let (at, height) = field.settle();
            assert!(at.y > TALLEST && height > TALLEST - LINE, "{width}: {at:?}");
            let first = field.click(Point::new(x, 1.0));
            assert!(first.y.abs() < 0.1 && field.column() < 50, "{first:?}");
            // Back to the end of the text, then away from it.
            field
                .content
                .perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
            let (at, _) = field.settle();
            assert!(field.sees(at), "{width}: {at:?}");
            field.turn(200.0);
        }
        let (at, _) = field.letter('a');
        assert!(field.sees(at), "{at:?}");
        // Nor past the last one.
        assert_eq!(field.turn(-200.0).0, at);
    }
}

/// A minimized window has no size on Windows. Once it is back the text stands
/// as before, wherever in it the cursor is.
#[test]
fn a_window_without_a_size_keeps_the_view() {
    let [letters, .., sentences] = long_texts();
    for text in [letters, sentences] {
        let mut field = Typing::new(300.0);
        field.write(&text);
        for up in 0..24 {
            let (before, height) = field.settle();
            assert!(field.sees(before), "{up}: {before:?} in {text:.40}");
            let was = (field.width, field.height);
            (field.width, field.height) = (0.0, 0.0);
            field.settle();
            field.settle();
            (field.width, field.height) = was;
            assert_eq!(field.settle(), (before, height), "{up} in {text:.40}");
            field.key(Named::ArrowUp);
        }
    }
}

type Editor = iced::advanced::graphics::text::Editor;

/// Lays `editor` out as wide as `width` and as high as the message field.
fn lay_out(editor: &mut Editor, width: f32) {
    use adv_text::Editor as _;
    editor.update(
        Size::new(width, TALLEST - 2.0 * INSET.y),
        rustket_ui::theme::font_regular(),
        Pixels(TEXT_SIZE),
        adv_text::LineHeight::default(),
        adv_text::Wrapping::WordOrGlyph,
        &mut adv_text::highlighter::PlainText,
    );
}

/// The visual lines of a one-line text: where each starts and ends in it.
fn visual_lines(buffer: &engine::Buffer) -> Vec<(usize, usize)> {
    let layout = buffer.lines[0].layout_opt().expect("a layout");
    let ends = layout.iter().map(|line| {
        let start = line.glyphs.iter().map(|glyph| glyph.start).min();
        let end = line.glyphs.iter().map(|glyph| glyph.end).max();
        (start.expect("a glyph"), end.expect("a glyph"))
    });
    ends.collect()
}

/// Languages that write without spaces, or whose words are longer than a
/// narrow field, with letters and syllables made of several glyphs.
const SYLLABLES: [(&str, &str); 7] = [
    ("Thai", "น้ำใจของคนไทยทำให้ประเทศน่าอยู่และสำคัญมากสำหรับคำถาม"),
    ("Lao", "ພາສາລາວເປັນພາສາທາງການຂອງນ້ຳລາວຄຳ"),
    ("Khmer", "ភាសាខ្មែរគឺជាភាសាកំណើតរបស់ជនជាតិខ្មែរនិងជាភាសាផ្លូវការ"),
    ("Burmese", "မြန်မာဘာသာစကားသည်မြန်မာနိုင်ငံ၏ရုံးသုံးဘာသာစကားဖြစ်သည်"),
    ("Tamil", "தமிழ்மொழிகொண்டுவரும்போதுசொல்லப்பட்டது"),
    ("Bengali", "বাংলাভাষাকেনিয়েকোনোকথাবলা"),
    ("Hindi", "अंतर्राष्ट्रीयकरणकीविधिसेहिन्दीमें"),
];

/// A break never parts the glyphs of one letter, nor of one cluster of a
/// syllable, in an editor and in a shown message alike, and nothing goes out of
/// the field.
#[test]
fn a_break_never_falls_inside_a_letter() {
    use adv_text::{Editor as _, Paragraph as _};
    let _ = renderer();
    for (name, unit) in SYLLABLES {
        let word = unit.repeat(5);
        // Alone, and in a paragraph of the other direction.
        for text in [word.clone(), format!("שלום {word}")] {
            let mut editor = Editor::with_text(&text);
            for width in (60..500).step_by(11).map(|width| width as f32) {
                lay_out(&mut editor, width);
                let lines = visual_lines(editor.buffer());
                assert!(lines.len() > 1, "{name} {width}");
                for pair in lines.windows(2) {
                    let ((_, end), (start, _)) = (pair[0], pair[1]);
                    let blank = end < start && &text[end..start] == " ";
                    assert!(
                        end == start || blank,
                        "{name} {width}: {end} {start} {:?}",
                        text.get(start..end)
                    );
                }
                assert_eq!(lines[0].0, 0);
                assert_eq!(lines[lines.len() - 1].1, text.len());
                let layout = editor.buffer().lines[0].layout_opt().expect("a layout");
                assert!(layout.iter().all(|line| line.w <= width), "{name} {width}");

                let message =
                    iced::advanced::graphics::text::Paragraph::with_text(adv_text::Text {
                        content: &text,
                        bounds: Size::new(width, f32::INFINITY),
                        size: Pixels(TEXT_SIZE),
                        line_height: adv_text::LineHeight::default(),
                        font: rustket_ui::theme::font_regular(),
                        align_x: adv_text::Alignment::Default,
                        align_y: alignment::Vertical::Top,
                        shaping: adv_text::Shaping::Advanced,
                        wrapping: adv_text::Wrapping::WordOrGlyph,
                    });
                assert_eq!(visual_lines(message.buffer()), lines, "{name} {width}");
            }
        }
    }
}

/// Down and Up go through all the lines of such a text, and the cursor stands
/// in the line of the letter just typed.
#[test]
fn the_cursor_goes_through_syllables() {
    use adv_text::Editor as _;
    use text_editor::{Action, Edit, Motion};
    let _ = renderer();
    let row = |editor: &Editor| match editor.selection() {
        adv_text::editor::Selection::Caret(at) => {
            ((at.y + editor.buffer().scroll().vertical) / LINE).round() as usize
        }
        adv_text::editor::Selection::Range(_) => panic!("a selection"),
    };
    for (name, unit) in SYLLABLES {
        let mut editor = Editor::with_text(&unit.repeat(5));
        for width in (60..500).step_by(20).map(|width| width as f32) {
            lay_out(&mut editor, width);
            let mut act = |motion| {
                editor.perform(Action::Move(motion));
                lay_out(&mut editor, width);
                (row(&editor), visual_lines(editor.buffer()).len() - 1)
            };
            let (first, last) = act(Motion::DocumentStart);
            assert_eq!(first, 0);
            for i in 1..=last {
                assert_eq!(act(Motion::Down).0, i, "{name} {width}: down");
            }
            for i in (0..last).rev() {
                assert_eq!(act(Motion::Up).0, i, "{name} {width}: up");
            }
        }
        for clicked in [false, true] {
            for width in [120.0, 276.0] {
                let mut editor = Editor::with_text("");
                lay_out(&mut editor, width);
                if clicked {
                    editor.perform(Action::Click(Point::ORIGIN));
                }
                for (i, c) in unit.repeat(3).chars().enumerate() {
                    editor.perform(Action::Edit(Edit::Insert(c)));
                    lay_out(&mut editor, width);
                    let last = visual_lines(editor.buffer()).len() - 1;
                    assert_eq!(row(&editor), last, "{name} {width}: {i} {c:?}");
                }
            }
        }
    }
}

// ---- the engine alone, with fonts of the test ----

/// A font system with Noto Sans and `fonts`, and nothing of this machine.
fn font_system(mut fonts: Vec<Vec<u8>>) -> FontSystem {
    fonts.splice(
        0..0,
        rustket_ui::fonts().into_iter().map(|f| f.into_owned()),
    );
    only_these_fonts(fonts)
}

fn only_these_fonts(fonts: Vec<Vec<u8>>) -> FontSystem {
    let mut db = fontdb::Database::new();
    for f in fonts {
        db.load_font_data(f);
    }
    db.set_sans_serif_family("Noto Sans");
    FontSystem::new_with_locale_and_db("en-US".into(), db)
}

fn shape(fonts: &mut FontSystem, line: &str) -> ShapeLine {
    let attrs = Attrs::new().family(engine::Family::Name("Noto Sans"));
    ShapeLine::new(fonts, line, &AttrsList::new(&attrs), Shaping::Advanced, 8)
}

/// More looks for a fallback font than the engine takes one font after the
/// other: from then on it goes by an index over all fonts.
const MANY_LOOKS: usize = 20_000;

fn look_often(fonts: &mut FontSystem) {
    let line: String = ('\u{f0000}'..).take(MANY_LOOKS).collect();
    shape(fonts, &line);
}

/// Without a limit a line is as wide as its text, in both directions.
#[test]
fn a_line_without_a_limit_is_as_wide_as_its_text() {
    let mut fonts = font_system(Vec::new());
    // Noto Sans has no Hebrew: the glyph of an unknown character has a width.
    for line in ["abc def", "אבג דהו", "אבג abc 12"] {
        let shaped = shape(&mut fonts, line);
        for align in [
            None,
            Some(Align::Left),
            Some(Align::Right),
            Some(Align::Center),
            Some(Align::Justified),
            Some(Align::End),
        ] {
            for wrap in [Wrap::None, Wrap::Word, Wrap::WordOrGlyph, Wrap::Glyph] {
                let lay = |width| shaped.layout(14.0, width, wrap, align, None);
                let (unlimited, endless) = (lay(None), lay(Some(f32::INFINITY)));
                assert_eq!(endless.len(), 1, "{line:?} {align:?} {wrap:?}");
                let width = unlimited[0].w;
                assert!(width.is_finite() && width > 0.0);
                assert!((endless[0].w - width).abs() < 0.01);
                for (a, b) in unlimited[0].glyphs.iter().zip(&endless[0].glyphs) {
                    assert!(
                        b.x >= -0.01 && b.x + b.w <= width + 0.01,
                        "{line:?} {align:?} {wrap:?}: a glyph at {} of {width}",
                        b.x
                    );
                    assert_eq!((a.start, a.x), (b.start, b.x));
                }
            }
        }
    }
}

/// A paragraph costs its own length, not that of the whole line.
#[test]
fn fifty_thousand_separators_are_linear() {
    let mut fonts = font_system(Vec::new());
    for separators in [1_000, 50_000] {
        for line in [
            "\u{2029}".repeat(separators),
            "a\u{2029}א\u{85}".repeat(separators / 2),
        ] {
            let before = fonts.shape_work().levels;
            let shaped = shape(&mut fonts, &line);
            assert!(shaped.spans.len() >= separators);
            assert_eq!(fonts.shape_work().levels - before, line.len());
        }
    }
}

/// A font with a glyph for each of `chars`, numbered from 1 in their order and
/// all `advance` thousandths of the size wide. The glyphs have no outlines.
fn font(family: &str, italic: bool, chars: &str, advance: u16) -> Vec<u8> {
    font_with(family, italic, chars, advance, None)
}

/// A font that has rules for Devanagari, though they do nothing.
fn indic_font() -> Vec<u8> {
    font_with(
        "Indic",
        false,
        "\u{25cc}\u{200d}क\u{94d}ষ\u{9c3}\u{bc7}\u{bbe}",
        500,
        Some(substitutions(b"deva", None)),
    )
}

/// A `GSUB` table for `script`. With `pair` its two glyphs become the third.
fn substitutions(script: &[u8; 4], pair: Option<[u16; 3]>) -> Vec<u8> {
    let mut words = vec![1, 0, 10, 30, 44];
    // Scripts: one, with a default language that has the feature.
    words.extend([1]);
    words.extend(script.chunks(2).map(|b| u16::from_be_bytes([b[0], b[1]])));
    words.extend([8, 4, 0, 0, 0xffff, u16::from(pair.is_some()), 0]);
    // Features: `ccmp` with the lookup.
    let tag = [u16::from_be_bytes(*b"cc"), u16::from_be_bytes(*b"mp")];
    words.extend([1, tag[0], tag[1], 8, 0, 1, 0]);
    // Lookups: one ligature.
    let [first, second, whole] = pair.unwrap_or_default();
    words.extend([1, 4, 4, 0, 1, 8]);
    words.extend([1, 8, 1, 14, 1, 1, first]);
    words.extend([1, 4, whole, 2, second]);
    words.into_iter().flat_map(u16::to_be_bytes).collect()
}

fn font_with(
    family: &str,
    italic: bool,
    chars: &str,
    advance: u16,
    gsub: Option<Vec<u8>>,
) -> Vec<u8> {
    let be16 =
        |values: &[u16]| -> Vec<u8> { values.iter().flat_map(|v| v.to_be_bytes()).collect() };
    let be32 =
        |values: &[u32]| -> Vec<u8> { values.iter().flat_map(|v| v.to_be_bytes()).collect() };
    let mut chars: Vec<(u32, u32)> = chars.chars().map(u32::from).zip(1..).collect();
    chars.sort_unstable();
    let glyphs = chars.len() as u16 + 1;

    let mut cmap = be16(&[0, 1, 3, 10]);
    cmap.extend(be32(&[12]));
    cmap.extend(be16(&[12, 0]));
    cmap.extend(be32(&[16 + 12 * chars.len() as u32, 0, chars.len() as u32]));
    for (c, glyph) in &chars {
        cmap.extend(be32(&[*c, *c, *glyph]));
    }

    let mut head = be32(&[0x0001_0000, 0x0001_0000, 0, 0x5f0f_3cf5]);
    head.extend(be16(&[0, 1000, 0, 0, 0, 0, 0, 0, 0, 0]));
    head.extend(be16(&[0, 0, 1000, 1000, 0, 8, 2, 0, 0]));

    let mut hhea = be32(&[0x0001_0000]);
    hhea.extend(be16(&[800, 200u16.wrapping_neg(), 0, advance]));
    hhea.extend(be16(&[0, 0, advance, 1, 0, 0, 0, 0, 0, 0, 0, glyphs]));

    let mut maxp = be32(&[0x0000_5000]);
    maxp.extend(be16(&[glyphs]));

    let text = be16(&family.encode_utf16().collect::<Vec<_>>());
    let mut name = be16(&[0, 2, 6 + 2 * 12]);
    for id in [1, 6] {
        name.extend(be16(&[3, 1, 0x409, id, text.len() as u16, 0]));
    }
    name.extend(&text);

    let mut post = be32(&[0x0003_0000, if italic { 0xfff4_0000 } else { 0 }]);
    post.extend([0; 24]);

    let hmtx = be16(&[advance, 0]).repeat(glyphs.into());
    let mut tables: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"cmap", cmap),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", hmtx),
        (b"maxp", maxp),
        (b"name", name),
        (b"post", post),
    ];
    tables.extend(gsub.map(|gsub| (b"GSUB", gsub)));
    tables.sort_unstable_by_key(|(tag, _)| *tag);
    let headers = 12 + 16 * tables.len() as u32;
    let mut directory = be32(&[0x0001_0000]);
    directory.extend(be16(&[tables.len() as u16, 64, 2, 48]));
    let mut data = Vec::new();
    for (tag, table) in tables {
        directory.extend(tag);
        let offset = headers + data.len() as u32;
        directory.extend(be32(&[0, offset, table.len() as u32]));
        data.extend(table);
        data.resize(data.len().next_multiple_of(4), 0);
    }
    directory.extend(data);
    directory
}

/// The glyphs of `line` as `family` shows them: the first letter of the font's
/// name (small for Noto Sans), the glyph and where it starts.
fn glyphs(fonts: &mut FontSystem, attrs: &Attrs<'_>, line: &str) -> String {
    let shaped = ShapeLine::new(fonts, line, &AttrsList::new(attrs), Shaping::Advanced, 8);
    let lines = shaped.layout(10.0, None, Wrap::None, None, None);
    let mut out = Vec::new();
    for glyph in &lines[0].glyphs {
        let name = &fonts.db().face(glyph.font_id).expect("face").families[0].0;
        let letter = match name.as_str() {
            "Noto Sans" => "n",
            name => &name[..1],
        };
        out.push(format!("{letter}{}@{:.1}", glyph.glyph_id, glyph.x));
    }
    out.join(" ")
}

/// Six scripts and what is mixed into them, in Noto Sans with fallback fonts.
/// The glyphs are those of cosmic-text 0.15.0 as published.
#[test]
fn ordinary_text_keeps_its_glyphs() {
    let mut fonts = font_system(vec![
        font("Alef", false, " אבגדהושםל\u{5bc}", 500),
        font("Bidaya", false, " سلامعيك،", 450),
        font("Chalk", false, "กขคงาสวัดี", 400),
        font("Dynasty", false, "你好世界，。漢字", 1000),
        font("Emoticon", false, "😀❤👍🏽\u{fe0f}\u{200d}🚀", 1200),
        font("Fold", false, "你好e\u{301}\u{31b}ᄒ", 700),
        // Fonts that have a text only in another form of the same characters.
        font("Gana", false, "\u{1112}\u{1161}\u{11ab}豈⟧", 900),
        font("Hana", false, "글\u{fb2a}\u{e4d}\u{e32}", 800),
    ]);
    let attrs = Attrs::new().family(engine::Family::Name("Noto Sans"));
    for _ in 0..2 {
        for (line, expected) in ORDINARY {
            assert_eq!(glyphs(&mut fonts, &attrs, line), expected, "{line}");
        }
        look_often(&mut fonts);
    }
}

const ORDINARY: [(&str, &str); 20] = [
    (
        "Hello, file",
        "n43@0.0 n72@7.4 n79@13.1 n79@15.6 n82@18.2 n15@24.3 n3@26.9 n1654@29.5 n79@35.6 n72@38.1",
    ),
    (
        "Zażółć e\u{301} o\u{31b}\u{323}",
        "n61@0.0 n68@5.7 n317@11.3 n181@16.0 n259@22.1 n201@24.7 n3@29.5 n171@32.1 n3@37.7 n825@40.3",
    ),
    (
        "Привет, мир",
        "n439@0.0 n472@7.3 n464@13.4 n458@19.6 n461@25.3 n474@30.7 n15@34.9 n3@37.6 n468@40.2 n464@47.9 n472@54.1",
    ),
    (
        "Καλημέρα ᾧ",
        "n359@0.0 n381@6.2 n391@12.4 n387@17.6 n392@23.7 n377@29.8 n397@34.5 n381@40.5 n3@46.7 n3258@49.3",
    ),
    (
        "שלום (גדול) 12",
        "A8@57.6 A10@52.6 A7@47.6 A9@42.6 n3@40.0 n12@37.0 A4@32.0 A5@27.0 A7@22.0 A10@17.0 n11@14.0 n3@11.4 n21@5.7 n20@0.0",
    ),
    (
        "ab שלום cd",
        "n68@0.0 n69@5.6 n3@11.8 A9@14.4 A7@19.4 A10@24.4 A8@29.4 n3@34.4 n70@37.0 n71@41.8",
    ),
    (
        "سلام، عليكم",
        "B2@43.1 B3@38.6 B4@34.1 B5@29.6 B9@25.1 n3@22.5 B6@18.0 B3@13.5 B7@9.0 B8@4.5 B5@-0.0",
    ),
    (
        "สวัดี ก",
        "C6@0.0 C7@4.0 C8@8.0 C9@8.0 C10@12.0 n3@12.0 C1@14.6",
    ),
    (
        "你好，世界。",
        "D1@0.0 D2@10.0 D5@20.0 D3@30.0 D4@40.0 D6@50.0",
    ),
    (
        "漢字 and 你好",
        "D7@0.0 D8@10.0 n3@20.0 n68@22.6 n81@28.2 n71@34.4 n3@40.5 D1@43.1 D2@53.1",
    ),
    (
        "ok 👍🏽 ❤\u{fe0f}🚀",
        "n82@0.0 n78@6.1 n3@11.4 E3@14.0 E4@26.0 n3@38.0 E2@40.6 E7@52.6",
    ),
    (
        "שּׁ א\u{5bc}ב",
        "n0@12.6 n0@12.6 n0@12.6 n3@10.0 A2@5.0 A11@5.0 A3@0.0",
    ),
    (
        "a\u{10fffd}b 你\u{10fffd}好",
        "n68@0.0 n0@5.6 n69@11.6 n3@17.8 D1@20.4 n0@30.4 D2@36.4",
    ),
    ("नमस्ते", "n0@0.0 n0@6.0 n0@12.0 n0@18.0 n0@24.0 n0@30.0"),
    ("한", "G1@0.0 G2@9.0 G3@18.0"),
    ("\u{1100}\u{1173}\u{11af}", "H1@0.0"),
    ("\u{f900}", "G4@0.0"),
    ("\u{e33}", "H3@0.0 H4@0.0"),
    ("\u{5e9}\u{5c1}", "H2@0.0"),
    ("א ⟦ ב", "A2@19.2 n3@16.6 G5@7.6 n3@5.0 A3@0.0"),
];

/// `count` fonts, each with one character of its own, and those characters.
fn one_character_fonts(count: u32) -> (Vec<Vec<u8>>, String) {
    let chars: Vec<char> = (0..count)
        .map(|i| char::from_u32(0x10_0000 + i).expect("a character"))
        .collect();
    let fonts = chars
        .iter()
        .enumerate()
        .map(|(i, c)| font(&format!("Only{i}"), false, &c.to_string(), 500))
        .collect();
    (fonts, chars.into_iter().collect())
}

/// Characters no font has cost one look each, however many fonts there are.
#[test]
fn each_font_is_tried_once() {
    let (only, theirs) = one_character_fonts(30);
    let mut fonts = font_system(only);
    let unknown = |i: u32| char::from_u32(0xf_0000 + i).expect("a character");

    // One run without a break: shaped with its own font and no other.
    let joined: String = (0..5_000).map(unknown).collect();
    let spaced: String = (0..5_000).flat_map(|i| [unknown(i), ' ']).collect();
    // Beside a character that has a font, and under one.
    let beside: String = (0..5_000).flat_map(|i| [unknown(i), 'a']).collect();
    let under: String = (0..5_000).flat_map(|_| ['ש', '\u{1abf}', ' ']).collect();
    for (line, runs) in [
        (&joined, 1),
        (&spaced, 10_000),
        (&beside, 1),
        (&under, 10_000),
    ] {
        let clusters = line.chars().filter(|c| *c != ' ').count();
        for limit in [clusters + MANY_LOOKS, clusters] {
            let before = fonts.shape_work();
            shape(&mut fonts, line);
            let after = fonts.shape_work();
            assert_eq!(after.shapes - before.shapes, runs);
            let lookups = after.lookups - before.lookups;
            assert!(lookups <= limit, "{lookups} lookups");
        }
    }

    // Every font draws its character, however many there are.
    let line = format!("{theirs}{joined}{theirs}");
    for _ in 0..2 {
        let before = fonts.shape_work().shapes;
        let shaped = shape(&mut fonts, &line);
        assert_eq!(fonts.shape_work().shapes - before, 1 + 30);
        let drawn = shaped.spans[0]
            .words
            .iter()
            .flat_map(|word| &word.glyphs)
            .filter(|glyph| glyph.glyph_id != 0);
        assert_eq!(drawn.count(), 60);
    }
}

/// The price of a search does not grow with the number of different scripts or
/// with the length of the clusters, and it is the same each time.
#[test]
fn odd_clusters_cost_one_look_each() {
    let letters: Vec<char> = "אبऄঅਅઅଅஅఅಅഅඅกກཀကᎠកᠠ".chars().collect();
    let marks: Vec<char> = "\u{5bc}\u{64b}\u{94d}\u{e31}\u{f71}\u{1037}\u{17d2}\u{1abf}"
        .chars()
        .collect();
    let mut own: Vec<_> = letters
        .iter()
        .chain(&marks)
        .enumerate()
        .map(|(i, c)| font(&format!("Own{i}"), false, &c.to_string(), 500))
        .collect();
    own.extend(one_character_fonts(40).0);
    let mut fonts = font_system(own);
    let tags = "\u{e0061}\u{e0062}\u{e0063}\u{e0064}\u{e007f}";

    // Each word has another list of scripts, or a cluster no short memory holds.
    let mut lists = String::new();
    let mut long = String::new();
    let mut words = 0;
    for a in &letters {
        for b in &letters {
            for mark in &marks {
                lists.extend([*a, *mark, *b, *mark, ' ']);
                long.extend([*a, *mark, '\u{1dc4}']);
                long.push_str(tags);
                long.push(' ');
                words += 1;
            }
        }
    }
    for line in [&lists, &long] {
        for limit in [MANY_LOOKS + 2 * words, 2 * words] {
            let before = fonts.shape_work();
            shape(&mut fonts, line);
            let after = fonts.shape_work();
            let lookups = after.lookups - before.lookups;
            assert!(lookups <= limit, "{lookups} lookups for {words} words");
            // A word with its own font, two that draw and eight in vain; a space.
            assert!(after.shapes - before.shapes <= words * 12);
        }
    }
}

/// A look costs by the length of the cluster: one very long cluster is enough
/// to bring the index, with which each cluster takes one look.
#[test]
fn a_long_cluster_brings_the_index() {
    let mut fonts = font_system(one_character_fonts(30).0);
    let line = format!("ש{}\u{1abf}", "\u{301}".repeat(MANY_LOOKS * 8));
    for limit in [2, 1] {
        let before = fonts.shape_work().lookups;
        shape(&mut fonts, &line);
        let lookups = fonts.shape_work().lookups - before;
        assert!(lookups <= limit, "{lookups} lookups");
    }
}

/// A font that two lists of fallbacks name is shaped once, before the index
/// and with it.
#[test]
fn a_font_named_twice_is_tried_once() {
    // The system's own list of fallbacks names it, and so does the list of all.
    let listed = PlatformFallback.common_fallback();
    let family = listed.last().expect("a fallback font");
    let mut fonts = font_system(vec![font(family, false, "\u{e4d}\u{e32}", 500)]);
    for _ in 0..2 {
        let before = fonts.shape_work().shapes;
        shape(&mut fonts, "a\u{e33}");
        assert_eq!(fonts.shape_work().shapes - before, 2);
        look_often(&mut fonts);
    }
}

/// Fonts that seem to have a character and do not draw it end the search, for
/// this word only.
#[test]
fn fonts_tried_in_vain_are_limited() {
    // The parts of a Thai vowel, which the shaper uses for it only in Thai text.
    let mut fonts: Vec<_> = (0..40)
        .map(|i| font(&format!("Parts{i}"), false, "\u{e4d}\u{e32}", 500))
        .collect();
    fonts.push(font("Bet", false, "ב", 500));
    let mut fonts = font_system(fonts);
    let line = "a\u{e33} ".repeat(500) + "ב";
    let attrs = Attrs::new().family(engine::Family::Name("Noto Sans"));
    for _ in 0..2 {
        let before = fonts.shape_work().shapes;
        let drawn = glyphs(&mut fonts, &attrs, &line);
        let shapes = fonts.shape_work().shapes - before;
        assert!((1_000..=5_002).contains(&shapes), "{shapes} runs");
        assert!(drawn.contains("B1@"));
        look_often(&mut fonts);
    }
}

/// A syllable longer than the shaper can count is shaped in pieces, and what
/// belongs to a language in one.
#[test]
fn long_syllables_are_shaped() {
    let mut fonts = font_system(vec![indic_font()]);
    for text in long_syllables() {
        let shaped = shape(&mut fonts, &text);
        let glyphs = shaped.spans.iter().flat_map(|s| &s.words);
        let glyphs: Vec<_> = glyphs.flat_map(|word| &word.glyphs).collect();
        assert!(!glyphs.is_empty());
        // No piece is longer than 64 characters, so no price grows with their square.
        for g in &glyphs {
            let own = text.get(g.start..g.end).expect("characters");
            assert!(own.chars().count() <= 64, "{} of {text:.20}", own.len());
        }
    }
    // One run with its own font and one with the fallback, however long.
    for text in ["क\u{94d}".repeat(20) + "क", "क\u{94d}कक".repeat(500)] {
        let before = fonts.shape_work().shapes;
        shape(&mut fonts, &text);
        assert_eq!(fonts.shape_work().shapes - before, 2);
    }
    // Words of other scripts are shaped whole.
    for text in [
        "ក\u{17d2}ក\u{17b6}",
        "ก\u{e33}ก",
        "က\u{1039}က\u{102d}",
        "\u{f40}\u{f90}\u{f72}",
    ] {
        let before = fonts.shape_work().shapes;
        shape(&mut fonts, &text.repeat(500));
        assert_eq!(fonts.shape_work().shapes - before, 1, "{text}");
    }
}

/// A long word in a paragraph of the other direction, broken over several
/// lines, keeps all its letters.
#[test]
fn a_long_word_keeps_its_letters_in_the_other_direction() {
    let mut fonts = font_system(Vec::new());
    let link = "https://example.com/abcdefghijklmnopqrstuvwxyz/0123456789";
    for text in [format!("אבג {link}"), format!("אבג {link} דהו {link} ab")] {
        let shaped = shape(&mut fonts, &text);
        for wrap in [Wrap::WordOrGlyph, Wrap::Glyph] {
            for width in [60.0, 100.0, 150.0, 200.0, 300.0, 700.0] {
                let mut shown = vec![false; text.len()];
                for line in shaped.layout(14.0, Some(width), wrap, None, None) {
                    for glyph in &line.glyphs {
                        shown[glyph.start..glyph.end].fill(true);
                    }
                }
                let lost: String = text
                    .char_indices()
                    .filter(|&(i, c)| c != ' ' && !shown[i])
                    .map(|(_, c)| c)
                    .collect();
                assert_eq!(lost, "", "{wrap:?} {width}");
            }
        }
    }
}

/// Letters joined to one cluster, each as wide as `size` / 2 with this font.
const JOINED: &str = "🚗\u{200d}";

/// The glyphs of a cluster stay in one line if any line can hold them. A wider
/// one is broken inside, and nothing goes out of the field.
#[test]
fn a_cluster_wider_than_the_line_is_broken_inside() {
    let mut fonts = font_system(vec![font("Joined", false, JOINED, 500)]);
    let cluster = |n: usize| JOINED.repeat(n - 1) + "🚗";
    // Before it a letter, in a paragraph of either direction.
    for before in ["a", "א"] {
        for n in [1, 4, 5, 300] {
            let text = format!("{before}{}{before}", cluster(n));
            let shaped = shape(&mut fonts, &text);
            let all: usize = shaped.spans[0].words.iter().map(|w| w.glyphs.len()).sum();
            for wrap in [Wrap::WordOrGlyph, Wrap::Glyph] {
                for width in [1.0, 6.9, 10.0, 28.0, 33.0, 34.0, 35.0, 200.0] {
                    let lines = shaped.layout(14.0, Some(width), wrap, None, None);
                    let place = format!("{before} {n} {wrap:?} {width}");
                    assert_eq!(
                        lines.iter().map(|line| line.glyphs.len()).sum::<usize>(),
                        all,
                        "{place}"
                    );
                    let own = |line: &engine::LayoutLine| {
                        let inside = line.glyphs.iter().filter(|g| g.start == before.len());
                        inside.map(|g| g.w).sum::<f32>()
                    };
                    let held = lines.iter().filter(|line| own(line) > 0.0).count();
                    if n as f32 * 7.0 <= width {
                        assert_eq!(held, 1, "{place}");
                    } else {
                        // As many as fit in a line of the field.
                        let most = (width / 7.0).floor().max(1.0);
                        assert!(held as f32 >= n as f32 / most, "{place}: {held}");
                    }
                    for line in &lines {
                        // Only a single letter may be wider than the field.
                        let wide = line.glyphs.iter().filter(|g| g.w > 0.0).count();
                        assert!(line.w <= width || wide == 1, "{place}: {}", line.w);
                    }
                }
            }
        }
    }
}

/// Four times the length of a cluster costs four times the price, not sixteen
/// times, whether its glyphs have a width or not.
#[test]
fn a_long_cluster_is_laid_out_in_linear_time() {
    let mut fonts = font_system(vec![font("Joined", false, JOINED, 500)]);
    for (letter, more) in [("e", "\u{301}"), ("🚗", "\u{200d}🚗")] {
        let mut shaped = |n| shape(&mut fonts, &format!("{letter}{}", more.repeat(n)));
        let (short, long) = (shaped(5_000), shaped(20_000));
        for width in [1.0, 40.0] {
            let price = |shaped: &ShapeLine| {
                let start = std::time::Instant::now();
                let lines = shaped.layout(14.0, Some(width), Wrap::WordOrGlyph, None, None);
                assert!(!lines.is_empty());
                start.elapsed().as_secs_f64()
            };
            // Another program may have the processor during one of them.
            let mut ratios = std::iter::repeat_with(|| price(&long) / price(&short)).take(8);
            assert!(ratios.any(|ratio| ratio < 8.0), "{letter:?} {width}");
        }
    }
}

/// How a word looks does not depend on the texts before it: not with fonts of
/// the test, one of which joins two characters, and not with this machine's.
#[test]
fn texts_before_change_nothing() {
    let attrs = Attrs::new().family(engine::Family::Name("Noto Sans"));
    let joining = font_with(
        "Joins",
        false,
        "ა\u{1abf}\u{e000}",
        500,
        Some(substitutions(b"DFLT", Some([2, 1, 3]))),
    );
    let mut fonts = font_system(vec![joining]);
    for _ in 0..2 {
        glyphs(&mut fonts, &attrs, "\u{f0000}\u{1abf}ა");
        assert_eq!(glyphs(&mut fonts, &attrs, "ა"), "J1@0.0");
        look_often(&mut fonts);
    }

    let mut fonts = FontSystem::new();
    for f in rustket_ui::fonts() {
        fonts.db_mut().load_font_data(f.into_owned());
    }
    // A joiner of the script, what comes after it, and words with both.
    for (joiner, letters, words) in [
        ("\u{94d}", "षयत", "क्या क्षत्रिय नमस्ते"),
        ("\u{9cd}", "ষযক", "বাংলা ক্ষমা বাক্য"),
        ("\u{b4d}", "ଣପର", "ଗଣନା ପ୍ରଣାମ"),
        ("\u{bcd}", "ஷகர", "வணக்கம் ஸ்ரீ"),
        ("\u{c4d}", "షగర", "తెలుగు క్షమ"),
        ("\u{ccd}", "ಷಗನ", "ಕನ್ನಡ ಕ್ಷಮೆ"),
        ("\u{17d2}", "គមរ", "មង្គល សង្គម ខ្មែរ"),
        ("\u{1039}", "ဂလဘ", "မင်္ဂလာပါ ကမ္ဘာ"),
    ] {
        let mut odd = Vec::new();
        for letter in letters.chars() {
            for stranger in ['\u{2022}', '1', '\u{f0000}'] {
                odd.push(format!("{stranger}{joiner}{letter}"));
            }
            odd.push(format!("{letter}{joiner}{letter}\u{1abf}"));
        }
        // Forgets what was found out so far.
        fonts.db_mut();
        let alone = glyphs(&mut fonts, &attrs, words);
        fonts.db_mut();
        for text in &odd {
            glyphs(&mut fonts, &attrs, text);
        }
        assert_eq!(glyphs(&mut fonts, &attrs, words), alone, "{words}");
        look_often(&mut fonts);
        assert_eq!(glyphs(&mut fonts, &attrs, words), alone, "{words}, index");
    }
}

/// A font without rules for a script may get the characters of a syllable in
/// another order: they are drawn, with the unknown glyph or a fallback font.
#[test]
fn unknown_syllables_in_another_order_are_drawn() {
    let attrs = Attrs::new().family(engine::Family::Name("Plain"));
    for text in OTHER_ORDER {
        for chars in ["x", text] {
            let mut fonts = only_these_fonts(vec![
                font("Plain", false, "abc", 500),
                font("Other", false, chars, 600),
            ]);
            for _ in 0..2 {
                assert!(!glyphs(&mut fonts, &attrs, text).is_empty());
                let mut buffer = engine::Buffer::new(&mut fonts, engine::Metrics::new(14.0, 18.0));
                buffer.set_text(&mut fonts, text, &attrs, Shaping::Advanced, None);
                buffer.shape_until_scroll(&mut fonts, false);
                for run in buffer.layout_runs() {
                    for glyph in run.glyphs {
                        let own = run.text.get(glyph.start..glyph.end);
                        assert!(own.is_some_and(|c| !c.is_empty()), "{text:?}: {glyph:?}");
                    }
                }
                // Where the mouse is in the text.
                for x in 0..100 {
                    buffer.hit(x as f32 + 0.5, 9.0);
                }
                look_often(&mut fonts);
            }
        }
    }
}

/// Such syllables are drawn in every view, and a mouse finds its place in them.
#[test]
fn syllables_in_another_order_are_drawn() {
    run_cases(
        &["plain", "rich", "rich-pointed", "input-set", "input-pasted"],
        &OTHER_ORDER.map(String::from),
    );
}

/// The marks of a letter are put in order before a font is looked for.
#[test]
fn marks_are_drawn_in_any_order() {
    let mut fonts = only_these_fonts(vec![
        font("Plain", false, "abc", 500),
        font("Over", false, "o\u{1a1}\u{1ee3}\u{323}", 600),
    ]);
    let attrs = Attrs::new().family(engine::Family::Name("Plain"));
    for _ in 0..2 {
        for text in ["\u{1ecd}\u{31b}", "o\u{323}\u{31b}", "o\u{31b}\u{323}"] {
            assert_eq!(glyphs(&mut fonts, &attrs, text), "O3@0.0", "{text:?}");
        }
        look_often(&mut fonts);
    }

    // The same with a font that has the whole letter and not each mark.
    let mut fonts = only_these_fonts(vec![
        font("Plain", false, "abc", 500),
        font("Over", false, "o\u{1a1}\u{1ee3}", 600),
    ]);
    for _ in 0..2 {
        for text in ["o\u{323}\u{31b}", "o\u{31b}\u{323}"] {
            assert_eq!(glyphs(&mut fonts, &attrs, text), "O3@0.0", "{text:?}");
        }
        look_often(&mut fonts);
    }
}

/// Which font drew a character says nothing about another style, about the
/// character under a mark, or about fonts that are loaded later.
#[test]
fn styles_and_marks_are_kept_apart() {
    let make = || {
        font_system(vec![
            font("Leaning", true, "קר", 500),
            font("Standing", false, "רש", 600),
        ])
    };
    let upright = Attrs::new().family(engine::Family::Name("Noto Sans"));
    let italic = upright.clone().style(engine::Style::Italic);
    let steps = [
        (&italic, "ק"),
        (&upright, "ק"),
        (&upright, "ש"),
        (&italic, "ש"),
        (&italic, "ר"),
        (&upright, "ר"),
        // A mark no font has, then its letter alone, and the other way round.
        (&upright, "ש\u{1abf}"),
        (&upright, "ש"),
        (&upright, "ר\u{1abf}ש"),
    ];
    let mut fonts = make();
    for round in 0..3 {
        if round == 2 {
            look_often(&mut fonts);
        }
        for (attrs, line) in steps {
            assert_eq!(
                glyphs(&mut fonts, attrs, line),
                glyphs(&mut make(), attrs, line),
                "{line:?} {:?}, round {round}",
                attrs.style
            );
        }
    }
    assert_eq!(glyphs(&mut fonts, &italic, "ק"), "L1@0.0");
    assert_eq!(glyphs(&mut fonts, &upright, "ש"), "S2@0.0");
    assert_eq!(glyphs(&mut fonts, &upright, "ק"), "n0@0.0");
    fonts
        .db_mut()
        .load_font_data(font("Tardy", false, "ק\u{1abf}ש", 700));
    assert_eq!(glyphs(&mut fonts, &upright, "ק"), "T1@0.0");
    assert_eq!(glyphs(&mut fonts, &upright, "ש"), "S2@0.0");
    assert!(!glyphs(&mut fonts, &upright, "ש\u{1abf}").contains("n0"));
}
