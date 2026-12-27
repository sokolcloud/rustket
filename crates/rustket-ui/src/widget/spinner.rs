//! Loading indicators and empty states.

use std::cell::Cell;
use std::time::Duration;

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{self, Widget, tree};
use iced::advanced::{Clipboard, Shell};
use iced::time::Instant;
use iced::widget::{Column, column, container, scrollable};
use iced::{
    Alignment, Color, Element, Event, Length, Rectangle, Size, Theme, border, mouse, window,
};

use crate::icon::{self, Icon};
use crate::style;
use crate::theme::{SPACE_2, SPACE_3, TEXT_BODY, TEXT_SUBTITLE, font_semibold};
use crate::widget::text;

thread_local! {
    /// The window is hidden (the widgets run on its thread).
    static RESTING: Cell<bool> = const { Cell::new(false) };
}

/// Stops the spinners while the window is hidden, as each of their frames
/// draws it whole. Showing the window draws it, and they go on.
pub fn rest_spinners(resting: bool) {
    RESTING.set(resting);
}

/// Animated ring of dots; takes the surrounding text colour.
pub fn spinner<'a, Message: 'a>(size: f32) -> Element<'a, Message> {
    Element::new(Spinner { size, color: None })
}

/// Spinner with an explicit colour.
pub fn spinner_colored<'a, Message: 'a>(size: f32, color: Color) -> Element<'a, Message> {
    Element::new(Spinner {
        size,
        color: Some(color),
    })
}

const DOTS: usize = 8;
const PERIOD: Duration = Duration::from_millis(900);
/// How long the ring stands still: nothing between two steps is drawn.
const STEP: Duration = Duration::from_micros(PERIOD.as_micros() as u64 / DOTS as u64);

struct Spinner {
    size: f32,
    color: Option<Color>,
}

struct SpinnerState {
    start: Instant,
    now: Instant,
}

impl SpinnerState {
    /// The steps made so far.
    fn steps(&self) -> u32 {
        let elapsed = self.now.saturating_duration_since(self.start);
        (elapsed.as_micros() / STEP.as_micros()) as u32
    }

    fn next_step(&self) -> Instant {
        self.start + STEP * (self.steps() + 1)
    }
}

impl<Message> Widget<Message, Theme, iced::Renderer> for Spinner {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.size), Length::Fixed(self.size))
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<SpinnerState>()
    }

    fn state(&self) -> tree::State {
        let now = Instant::now();
        tree::State::new(SpinnerState { start: now, now })
    }

    fn layout(
        &mut self,
        _tree: &mut widget::Tree,
        _renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, self.size, self.size)
    }

    fn update(
        &mut self,
        tree: &mut widget::Tree,
        event: &Event,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _renderer: &iced::Renderer,
        _clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            let state = tree.state.downcast_mut::<SpinnerState>();
            state.now = *now;
            // Animate only while visible; scrolling it back into view redraws anyway.
            if !RESTING.get() && layout.bounds().intersects(viewport) {
                shell.request_redraw_at(window::RedrawRequest::At(state.next_step()));
            }
        }
    }

    fn draw(
        &self,
        tree: &widget::Tree,
        renderer: &mut iced::Renderer,
        _theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
        _viewport: &Rectangle,
    ) {
        use iced::advanced::Renderer as _;
        let state = tree.state.downcast_ref::<SpinnerState>();
        let head = state.steps() as usize % DOTS;
        let color = self.color.unwrap_or(style.text_color);
        let bounds = layout.bounds();
        let center = bounds.center();
        let dot = (self.size / 5.0).max(2.0);
        let radius = self.size / 2.0 - dot / 2.0;
        for i in 0..DOTS {
            let angle =
                i as f32 / DOTS as f32 * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
            let age = (head + DOTS - i) % DOTS;
            let alpha = 1.0 - age as f32 / DOTS as f32 * 0.85;
            renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle {
                        x: center.x + radius * angle.cos() - dot / 2.0,
                        y: center.y + radius * angle.sin() - dot / 2.0,
                        width: dot,
                        height: dot,
                    },
                    border: border::rounded(dot / 2.0),
                    snap: false,
                    ..renderer::Quad::default()
                },
                color.scale_alpha(alpha),
            );
        }
    }
}

/// Centred spinner with an optional caption, filling the available space.
pub fn loading_placeholder<'a, Message: 'a>(caption: Option<String>) -> Element<'a, Message> {
    let mut content = column![spinner(28.0)]
        .spacing(SPACE_3)
        .align_x(Alignment::Center);
    if let Some(caption) = caption {
        content = content.push(text(caption).size(TEXT_BODY).style(style::text_secondary));
    }
    container(content).center(Length::Fill).into()
}

/// Large icon, title and subtitle, centred.
pub fn empty_state<'a, Message: 'a>(
    icon: Icon,
    title: impl Into<String>,
    subtitle: impl Into<String>,
) -> Element<'a, Message> {
    let content = empty_content(icon, title.into(), subtitle.into());
    container(content)
        .center(Length::Fill)
        .padding(SPACE_3)
        .into()
}

/// [`empty_state`] with a control under the subtitle; where it is higher than
/// the space it scrolls, so that the control is within reach.
pub fn empty_state_with<'a, Message: 'a>(
    icon: Icon,
    title: impl Into<String>,
    subtitle: impl Into<String>,
    action: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let content = empty_content(icon, title.into(), subtitle.into()).push(action);
    container(scrollable(content).style(style::scrollable))
        .center(Length::Fill)
        .padding(SPACE_3)
        .into()
}

fn empty_content<'a, Message: 'a>(
    icon: Icon,
    title: String,
    subtitle: String,
) -> Column<'a, Message> {
    let centre = iced::alignment::Horizontal::Center;
    let subtitle = (!subtitle.is_empty()).then(|| {
        text(subtitle)
            .size(TEXT_BODY)
            .style(style::text_secondary)
            .align_x(centre)
            .wrapping(text::Wrapping::WordOrGlyph)
    });
    column![
        icon::sized(icon, 48.0).style(style::text_hint),
        // A title of several lines is centred line by line.
        text(title)
            .size(TEXT_SUBTITLE)
            .font(font_semibold())
            .align_x(centre),
    ]
    .push(subtitle)
    .spacing(SPACE_2)
    .align_x(Alignment::Center)
    .max_width(360)
}

#[cfg(test)]
mod tests {
    use iced_runtime::user_interface::{Cache, State, UserInterface};

    use super::*;

    /// The next frame is asked for at the next step, however late the frames
    /// come: drawn then the ring stands one step further, and not a moment
    /// earlier.
    #[test]
    fn the_next_frame_is_the_next_step() {
        let start = Instant::now();
        let mut state = SpinnerState { start, now: start };
        let mut renderer = crate::probe::renderer();
        let mut ui = UserInterface::build(
            spinner::<()>(20.0),
            Size::new(100.0, 100.0),
            Cache::new(),
            &mut renderer,
        );
        let mut asked = |now| {
            let (state, _) = ui.update(
                &[Event::Window(window::Event::RedrawRequested(now))],
                mouse::Cursor::Unavailable,
                &mut renderer,
                &mut iced::advanced::clipboard::Null,
                &mut Vec::new(),
            );
            match state {
                State::Updated {
                    redraw_request: window::RedrawRequest::At(at),
                    ..
                } => at,
                _ => panic!("stands still"),
            }
        };
        let first = asked(Instant::now());
        assert_eq!(asked(first - Duration::from_millis(1)), first);
        assert_eq!(asked(first), first + STEP);
        for late in [0, 1, 40, 112, 300, 2_000] {
            let (steps, next) = (state.steps(), state.next_step());
            state.now = next - Duration::from_micros(1);
            assert_eq!(state.steps(), steps);
            state.now = next;
            assert_eq!(state.steps(), steps + 1);
            state.now += Duration::from_millis(late);
        }
        assert_eq!(STEP * DOTS as u32, PERIOD);
    }

    /// A title that needs a second line stands in the middle, as the subtitle
    /// does.
    #[test]
    fn a_title_of_two_lines_is_centred() {
        use iced::advanced::renderer::Headless as _;
        crate::probe::load_fonts();
        let (w, h) = (300_u32, 300_u32);
        let mut renderer = crate::probe::renderer();
        // A long first line and a short second one.
        let title = "Nothing can be searched here for now";
        let mut ui = UserInterface::build(
            empty_state::<()>(Icon::Lock, title, String::new()),
            Size::new(w as f32, h as f32),
            Cache::new(),
            &mut renderer,
        );
        let theme = crate::theme::theme(crate::theme::Mode::Light);
        let style = renderer::Style {
            text_color: Color::BLACK,
        };
        ui.draw(&mut renderer, &theme, &style, mouse::Cursor::Unavailable);
        let rgba = renderer.screenshot(Size::new(w, h), 1.0, Color::WHITE);
        // The ink of each row; the lowest one with some is of the last line.
        let ink = |y: u32| -> Vec<u32> {
            let dark = |x: &u32| rgba[((y * w + x) * 4) as usize] < 128;
            (0..w).filter(dark).collect()
        };
        let Some(last) = (0..h).rev().find(|y| !ink(*y).is_empty()) else {
            panic!("nothing drawn");
        };
        let line = || (last - 10..=last).flat_map(ink);
        let (left, right) = (line().min().unwrap_or(0), line().max().unwrap_or(0));
        assert!(right - left < w / 2, "a short last line: {left}..{right}");
        let middle = (left + right) / 2;
        assert!(middle.abs_diff(w / 2) <= 4, "{left}..{right}");
    }

    /// A spinner asks for its next frame only while the window is shown.
    #[test]
    fn a_hidden_window_draws_no_frames() {
        let mut renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
            crate::theme::font_regular(),
            iced::Pixels(TEXT_BODY),
        ));
        let mut next = || {
            let mut ui = UserInterface::build(
                spinner::<()>(20.0),
                Size::new(100.0, 100.0),
                Cache::new(),
                &mut renderer,
            );
            let frame = Event::Window(window::Event::RedrawRequested(Instant::now()));
            let (state, _) = ui.update(
                &[frame],
                mouse::Cursor::Unavailable,
                &mut renderer,
                &mut iced::advanced::clipboard::Null,
                &mut Vec::new(),
            );
            match state {
                State::Updated { redraw_request, .. } => redraw_request,
                State::Outdated => panic!("outdated"),
            }
        };
        assert!(matches!(next(), window::RedrawRequest::At(_)));
        rest_spinners(true);
        assert_eq!(next(), window::RedrawRequest::Wait);
        rest_spinners(false);
        assert!(matches!(next(), window::RedrawRequest::At(_)));
    }
}
