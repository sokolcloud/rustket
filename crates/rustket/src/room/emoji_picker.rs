//! Emoji picker popover: search, recent, custom and the Unicode categories of
//! `rustket-core`, with a skin tone selector. Reusable: the owner keeps an
//! [`EmojiPicker`], forwards its [`Message`]s to [`EmojiPicker::update`] and
//! acts on the returned [`Event`] (insert the key or react with it, then
//! return `Effect::RecentEmoji(key)` so the app records and saves it).
//! Strings: `locales/room_composer.yml` (`room_composer.emoji.*`).

use std::cell::RefCell;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, RwLock};

use crate::i18n::t;
use iced::widget::{button, column, container, row, scrollable, space, text_input};
use iced::{Alignment, Element, Length, Task};
use rocketchat::ServerUrl;
use rustket_core::emoji::{self, CategoryKind, EmojiCategory, ResolvedEmoji};
use rustket_core::{Dirty, ServerId, Workspace};
use rustket_ui::theme::{SPACE_1, SPACE_2, TEXT_CAPTION};
use rustket_ui::widget::{TooltipPosition, emoji_text, keyed_list, text, tooltip};
use rustket_ui::{Icon, icon, style};

use crate::images::{ImageRequest, Images};
use crate::room::composer::autocomplete::emoji_glyph_with;

/// Search input id (focused when the picker opens).
pub const SEARCH_ID: &str = "emoji-picker-search";
/// Emoji per grid row.
const COLUMNS: usize = 9;
const CELL: f32 = 36.0;
/// Rows of the grid in sight.
const VISIBLE_ROWS: usize = 7;
/// Rows built above and below them.
const SPARE_ROWS: usize = 4;
/// Room for the grid's scrollbar next to the last column.
const SCROLLBAR_WIDTH: f32 = 10.0;
const SCROLLBAR_GAP: f32 = 4.0;
const SEARCH_LIMIT: usize = 90;

/// Recently used emoji keys (most recent first), shared by every picker. The
/// app seeds it from `AppConfig::recent_emoji` and persists changes.
static RECENT: LazyLock<RwLock<Vec<String>>> = LazyLock::new(|| RwLock::new(Vec::new()));
/// Selected skin tone (0 = default), shared by every picker.
static TONE: LazyLock<RwLock<u8>> = LazyLock::new(|| RwLock::new(0));

/// Replaces the shared recent list (from the persisted config).
pub fn set_recent(list: &[String]) {
    if let Ok(mut r) = RECENT.write() {
        *r = list.to_vec();
    }
}

pub fn recent() -> Vec<String> {
    RECENT.read().map(|r| r.clone()).unwrap_or_default()
}

/// Records a used emoji in the shared list (the config copy is updated by
/// the app through `Effect::RecentEmoji`).
pub fn record(key: &str) {
    if let Ok(mut r) = RECENT.write() {
        emoji::push_recent(&mut r, key, rustket_core::config::MAX_RECENT_EMOJI);
    }
}

fn tone() -> u8 {
    TONE.read().map(|t| *t).unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tab {
    Recent,
    Custom,
    Unicode(EmojiCategory),
}

impl Tab {
    fn kind(self) -> CategoryKind {
        match self {
            Self::Recent => CategoryKind::Recent,
            Self::Custom => CategoryKind::Custom,
            Self::Unicode(c) => CategoryKind::Unicode(c),
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Query(String),
    Tab(Tab),
    Pick(String),
    Tone(u8),
    ToggleTones,
    /// The grid of this list ([`EmojiPicker::list`]) was scrolled to this
    /// offset.
    Scrolled(u64, f32),
    Close,
}

/// What the owner should do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// An emoji was chosen (skin tone applied); the picker should close.
    Picked(String),
    Close,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Cell {
    key: String,
    emoji: ResolvedEmoji,
}

type CacheKey = (Option<Tab>, u8, String, u64, Vec<String>);

#[derive(Debug)]
pub struct EmojiPicker {
    pub query: String,
    tab: Option<Tab>,
    tones_open: bool,
    /// Names what the grid lists, in all pickers. The grid's widget belongs
    /// to it: another list begins at its top, as `offset` does.
    list: u64,
    offset: f32,
    cache: RefCell<Option<(CacheKey, Arc<[Cell]>)>>,
}

/// The next [`EmojiPicker::list`].
fn next_list() -> u64 {
    static LISTS: AtomicU64 = AtomicU64::new(0);
    LISTS.fetch_add(1, Ordering::Relaxed)
}

impl Default for EmojiPicker {
    fn default() -> Self {
        Self::new()
    }
}

impl EmojiPicker {
    pub fn new() -> Self {
        Self {
            query: String::new(),
            tab: None,
            tones_open: false,
            list: next_list(),
            offset: 0.0,
            cache: RefCell::default(),
        }
    }

    /// Another list is shown from now on, from its top.
    fn list_changed(&mut self) {
        self.list = next_list();
        self.offset = 0.0;
    }

    /// Focuses the search field.
    pub fn focus<M: Send + 'static>() -> Task<M> {
        iced::widget::operation::focus(SEARCH_ID)
    }

    pub fn update(&mut self, msg: Message) -> Option<Event> {
        match msg {
            Message::Query(q) => {
                self.query = q;
                self.list_changed();
            }
            Message::Tab(t) => {
                self.tab = Some(t);
                self.query.clear();
                self.list_changed();
            }
            Message::Pick(key) => {
                let key = apply_tone(&key, tone());
                record(&key);
                return Some(Event::Picked(key));
            }
            Message::Tone(t) => {
                if let Ok(mut cur) = TONE.write() {
                    *cur = t.min(5);
                }
                self.tones_open = false;
            }
            Message::ToggleTones => self.tones_open = !self.tones_open,
            Message::Scrolled(list, y) => {
                if list == self.list {
                    self.offset = y;
                }
            }
            Message::Close => return Some(Event::Close),
        }
        None
    }

    /// The tab shown: the chosen one, else recent (when not empty), else people.
    fn current_tab(&self, recent: &[String]) -> Tab {
        self.tab.unwrap_or(if recent.is_empty() {
            Tab::Unicode(EmojiCategory::People)
        } else {
            Tab::Recent
        })
    }

    fn cells(&self, ws: &Workspace) -> Arc<[Cell]> {
        let recent = recent();
        let tab = if self.query.trim().is_empty() {
            Some(self.current_tab(&recent))
        } else {
            None
        };
        let key: CacheKey = (
            tab,
            tone(),
            self.query.trim().to_lowercase(),
            ws.revision(Dirty::EMOJI),
            recent.clone(),
        );
        if let Some((k, cells)) = self.cache.borrow().as_ref()
            && *k == key
        {
            return cells.clone();
        }
        let tone = tone();
        let toned = |key: String, emoji: ResolvedEmoji| -> Cell {
            if tone > 0
                && matches!(emoji, ResolvedEmoji::Unicode(_))
                && let Some(k) = emoji::with_skin_tone(&key, tone)
                && let Some(u) = emoji::to_unicode(&k)
            {
                return Cell {
                    key,
                    emoji: ResolvedEmoji::Unicode(u),
                };
            }
            Cell { key, emoji }
        };
        let cells: Arc<[Cell]> = match tab {
            None => ws
                .emoji()
                .search(&self.query, SEARCH_LIMIT)
                .into_iter()
                .map(|m| toned(m.key, m.emoji))
                .collect(),
            Some(tab) => ws
                .emoji()
                .picker_categories(&recent)
                .into_iter()
                .find(|c| c.kind == tab.kind())
                .map(|c| {
                    c.emojis
                        .into_iter()
                        .map(|e| {
                            if tab == Tab::Recent {
                                // Recent keys already carry their tone.
                                Cell {
                                    key: e.key,
                                    emoji: e.emoji,
                                }
                            } else {
                                toned(e.key, e.emoji)
                            }
                        })
                        .collect()
                })
                .unwrap_or_default(),
        };
        *self.cache.borrow_mut() = Some((key, cells.clone()));
        cells
    }

    /// Requests the custom emoji images the picker will show.
    pub fn want_images(
        &self,
        ws: &Workspace,
        server_id: &ServerId,
        server: &ServerUrl,
        images: &Images,
    ) {
        for c in self.cells(ws).iter() {
            if let Some(url) = c.emoji.custom_url(server) {
                images.want(ImageRequest::new(server_id.clone(), url));
            }
        }
    }

    pub fn view<'a>(
        &'a self,
        ws: &'a Workspace,
        server_id: &'a ServerId,
        server: &'a ServerUrl,
        images: &'a Images,
        title: Option<String>,
    ) -> Element<'a, Message> {
        let recent = recent();
        let current = self.current_tab(&recent);
        let searching = !self.query.trim().is_empty();

        let mut tabs = row![].spacing(0).align_y(Alignment::Center);
        let mut all_tabs = Vec::new();
        if !recent.is_empty() {
            all_tabs.push(Tab::Recent);
        }
        if !ws.emoji().is_empty() {
            all_tabs.push(Tab::Custom);
        }
        all_tabs.extend(EmojiCategory::ALL.into_iter().map(Tab::Unicode));
        for tab in all_tabs {
            let glyph: Element<'a, Message> = match tab {
                Tab::Recent => icon(Icon::Clock).size(16.0).into(),
                Tab::Custom => icon(Icon::SmilePlus).size(16.0).into(),
                Tab::Unicode(c) => emoji_text(category_glyph(c), 16.0).into(),
            };
            let b = button(container(glyph).center(Length::Fill))
                .width(Length::Fixed(32.0))
                .height(Length::Fixed(30.0))
                .padding(0)
                .style(if !searching && tab == current {
                    style::button_icon_active
                } else {
                    style::button_icon
                })
                .on_press(Message::Tab(tab));
            tabs = tabs.push(tooltip(b, category_name(tab.kind()), TooltipPosition::Top));
        }

        let cells = self.cells(ws);
        // The rows out of sight are empty space of their height. By number: a
        // button that is held keeps to its row while the grid scrolls.
        let rows = cells.len().div_ceil(COLUMNS);
        let built = built_rows(self.offset, rows);
        let gap = |rows: usize| space().height(Length::Fixed(CELL * rows as f32));
        let mut grid = keyed_list().push(usize::MAX, gap(built.start));
        if cells.is_empty() {
            grid = grid.push(
                0,
                container(
                    text(t!("room_composer.emoji.no_results"))
                        .size(TEXT_CAPTION)
                        .style(style::text_hint),
                )
                .padding(SPACE_2),
            );
        }
        let chunks = cells.chunks(COLUMNS).enumerate();
        for (i, chunk) in chunks.skip(built.start).take(built.len()) {
            let mut r = row![].spacing(0);
            for c in chunk {
                let glyph = emoji_glyph_with(&c.emoji, server_id, server, images, 24.0);
                r = r.push(
                    button(container(glyph).center(Length::Fill))
                        .width(Length::Fixed(CELL))
                        .height(Length::Fixed(CELL))
                        .padding(0)
                        .style(style::button_icon)
                        .on_press(Message::Pick(c.key.clone())),
                );
            }
            grid = grid.push(i, r);
        }
        grid = grid.push(usize::MAX - 1, gap(rows - built.end));

        let section = if searching {
            t!("room_composer.emoji.search_results").into_owned()
        } else {
            category_name(current.kind())
        };
        let tone_now = tone();
        let tone_button =
            button(container(emoji_text(tone_glyph(tone_now), 16.0)).center(Length::Fill))
                .width(Length::Fixed(32.0))
                .height(Length::Fixed(30.0))
                .padding(0)
                .style(style::button_icon)
                .on_press(Message::ToggleTones);
        let mut header = row![
            text_input(&t!("room_composer.emoji.search"), &self.query)
                .id(SEARCH_ID)
                .on_input(Message::Query)
                .style(style::text_input)
                .padding([6, 8])
                .width(Length::Fill),
            tooltip(
                tone_button,
                t!("room_composer.emoji.skin_tone"),
                TooltipPosition::Top
            ),
        ]
        .spacing(SPACE_1)
        .align_y(Alignment::Center);
        if let Some(title) = title {
            header = row![text(title).size(TEXT_CAPTION).style(style::text_secondary)]
                .push(header)
                .spacing(SPACE_2)
                .align_y(Alignment::Center);
        }
        // The tone row shares a child with the header so the grid keeps its
        // position (and scroll offset) when the row opens and closes.
        let mut head = column![header].spacing(SPACE_1);
        if self.tones_open {
            let mut tones = row![].spacing(0);
            for t in 0..=5u8 {
                tones = tones.push(
                    button(container(emoji_text(tone_glyph(t), 18.0)).center(Length::Fill))
                        .width(Length::Fixed(CELL))
                        .height(Length::Fixed(CELL))
                        .padding(0)
                        .style(if t == tone_now {
                            style::button_icon_active
                        } else {
                            style::button_icon
                        })
                        .on_press(Message::Tone(t)),
                );
            }
            head = head.push(tones);
        }
        let list = self.list;
        let grid = scrollable(grid)
            .spacing(SCROLLBAR_GAP)
            .on_scroll(move |v| Message::Scrolled(list, v.absolute_offset().y))
            .height(Length::Fixed(CELL * VISIBLE_ROWS as f32))
            .style(style::scrollable);
        let body = column![head]
            .spacing(SPACE_1)
            .push(tabs)
            .push(
                text(section)
                    .size(TEXT_CAPTION)
                    .style(style::text_secondary),
            )
            .push(keyed_list().push(list, grid));
        container(body.padding(SPACE_2))
            .width(Length::Fixed(
                CELL * COLUMNS as f32 + SPACE_2 * 2.0 + SCROLLBAR_WIDTH + SCROLLBAR_GAP,
            ))
            .style(style::container_popover)
            .into()
    }
}

/// The rows of `rows` built for a grid scrolled to `offset`.
fn built_rows(offset: f32, rows: usize) -> Range<usize> {
    // A list that became shorter stands at its end until the grid says so.
    let first = ((offset / CELL) as usize).min(rows.saturating_sub(VISIBLE_ROWS));
    let end = first + VISIBLE_ROWS + 1 + SPARE_ROWS;
    first.saturating_sub(SPARE_ROWS)..end.min(rows)
}

/// `key` with skin tone `tone` when the emoji has tones.
pub fn apply_tone(key: &str, tone: u8) -> String {
    if tone == 0 {
        return key.to_owned();
    }
    emoji::with_skin_tone(key, tone).unwrap_or_else(|| key.to_owned())
}

fn tone_glyph(tone: u8) -> &'static str {
    match tone {
        1 => "✋🏻",
        2 => "✋🏼",
        3 => "✋🏽",
        4 => "✋🏾",
        5 => "✋🏿",
        _ => "✋",
    }
}

fn category_glyph(c: EmojiCategory) -> &'static str {
    match c {
        EmojiCategory::People => "😀",
        EmojiCategory::Nature => "🐻",
        EmojiCategory::Food => "🍔",
        EmojiCategory::Activity => "⚽",
        EmojiCategory::Travel => "🚗",
        EmojiCategory::Objects => "💡",
        EmojiCategory::Symbols => "❤️",
        EmojiCategory::Flags => "🏁",
    }
}

pub fn category_name(kind: CategoryKind) -> String {
    match kind {
        CategoryKind::Recent => t!("room_composer.emoji.recent"),
        CategoryKind::Custom => t!("room_composer.emoji.custom"),
        CategoryKind::Unicode(c) => match c {
            EmojiCategory::People => t!("room_composer.emoji.people"),
            EmojiCategory::Nature => t!("room_composer.emoji.nature"),
            EmojiCategory::Food => t!("room_composer.emoji.food"),
            EmojiCategory::Activity => t!("room_composer.emoji.activities"),
            EmojiCategory::Travel => t!("room_composer.emoji.travel"),
            EmojiCategory::Objects => t!("room_composer.emoji.objects"),
            EmojiCategory::Symbols => t!("room_composer.emoji.symbols"),
            EmojiCategory::Flags => t!("room_composer.emoji.flags"),
        },
    }
    .into_owned()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn tone_applies_only_to_toned_emoji() {
        assert_eq!(apply_tone(":thumbsup:", 3), ":thumbsup_tone3:");
        assert_eq!(apply_tone(":thumbsup:", 0), ":thumbsup:");
        assert_eq!(apply_tone(":heart:", 2), ":heart:");
    }

    #[test]
    fn search_and_tabs() {
        let ws = Workspace::new();
        let mut p = EmojiPicker::new();
        assert!(p.update(Message::Query("thumbsup".into())).is_none());
        let cells = p.cells(&ws);
        assert_eq!(cells[0].key, ":thumbsup:");
        p.update(Message::Tab(Tab::Unicode(EmojiCategory::Flags)));
        assert!(p.query.is_empty());
        let cells = p.cells(&ws);
        assert!(cells.iter().any(|c| c.key == ":flag_ru:"));
        assert_eq!(p.update(Message::Close), Some(Event::Close));
    }

    /// The tone row used to be a child of its own before the grid: opening
    /// or closing it rebuilt the grid's scrollable (back to the top).
    #[test]
    fn tone_row_keeps_the_grid_scrollable() {
        use crate::tree_probe::{assert_kept, scrollable_tag, text_input_tag};
        use iced::advanced::widget::Tree;
        let ws = Workspace::new();
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let mut p = EmojiPicker::new();
        let mut tree = Tree::new(p.view(&ws, &sid, &url, &images, None).as_widget());
        for step in ["tones open", "tones closed"] {
            p.update(Message::ToggleTones);
            let view = p.view(&ws, &sid, &url, &images, None);
            assert_kept(&mut tree, &view, scrollable_tag(), step);
            assert_kept(&mut tree, &view, text_input_tag(), step);
        }
    }

    /// Only the rows in sight are built, with a few around them: wherever the
    /// grid stands it shows what a whole one would, and it is as high. Another
    /// list, or picker, in a grid that is scrolled begins at its top.
    #[test]
    fn the_grid_builds_the_rows_in_sight() {
        use iced::advanced::widget::{Id, Operation, operation::Scrollable};
        use iced::{Event, Point, Rectangle, Size, Vector, mouse, window};
        use iced_runtime::user_interface::{Cache, UserInterface};

        #[derive(Default)]
        struct Grid {
            /// Its place, the height of what it holds, how far it is scrolled.
            at: Option<(Rectangle, f32, f32)>,
            texts: Vec<(String, Point)>,
        }
        enum Step {
            /// The wheel turns by so much.
            Down(f32),
            Send(Message),
            /// Another picker takes the place of this one.
            Another,
        }
        impl Operation for Grid {
            fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
                operate(self);
            }
            fn scrollable(
                &mut self,
                _: Option<&Id>,
                bounds: Rectangle,
                content: Rectangle,
                translation: Vector,
                _: &mut dyn Scrollable,
            ) {
                self.at = Some((bounds, content.height, translation.y));
            }
            fn text(&mut self, _: Option<&Id>, bounds: Rectangle, text: &str) {
                if self.at.is_some() {
                    self.texts.push((text.to_owned(), bounds.center()));
                }
            }
        }

        let ws = Workspace::new();
        let sid = ServerId("s".into());
        let url = ServerUrl::parse("http://chat.test").unwrap();
        let images = Images::new(None);
        let mut p = EmojiPicker::new();
        p.update(Message::Tab(Tab::Unicode(EmojiCategory::People)));
        let mut renderer = crate::tree_probe::renderer();
        let mut cache = Cache::default();
        let size = Size::new(400.0, 400.0);
        let mut seen = Vec::new();
        let tab = |c| Step::Send(Message::Tab(Tab::Unicode(c)));
        for step in [
            Step::Down(0.0),
            Step::Down(50.0),
            Step::Down(400.0),
            Step::Down(1e6),
            Step::Down(-90.0),
            Step::Send(Message::Query("cat".into())),
            Step::Send(Message::Query(String::new())),
            Step::Down(1e6),
            tab(EmojiCategory::Objects),
            Step::Down(1e6),
            Step::Another,
            Step::Down(-1e6),
        ] {
            let turns: &[_] = match step {
                Step::Down(y) => &[Some(-y), None, None],
                // Its first frame has to be right.
                Step::Send(m) => {
                    p.update(m);
                    &[]
                }
                Step::Another => {
                    p = EmojiPicker::new();
                    p.tab = Some(Tab::Unicode(EmojiCategory::People));
                    &[]
                }
            };
            // The wheel turns, then a frame is drawn, then the next one.
            let redraw =
                || Event::Window(window::Event::RedrawRequested(std::time::Instant::now()));
            for turn in turns {
                let mut told = Vec::new();
                let view = p.view(&ws, &sid, &url, &images, None);
                let mut ui = UserInterface::build(view, size, cache, &mut renderer);
                let cursor = mouse::Cursor::Available(Point::new(150.0, 200.0));
                let event = turn.map_or_else(redraw, |y| {
                    Event::Mouse(mouse::Event::WheelScrolled {
                        delta: mouse::ScrollDelta::Pixels { x: 0.0, y },
                    })
                });
                let clipboard = &mut iced::advanced::clipboard::Null;
                let _ = ui.update(&[event], cursor, &mut renderer, clipboard, &mut told);
                cache = ui.into_cache();
                for m in told {
                    p.update(m);
                }
            }
            let view = p.view(&ws, &sid, &url, &images, None);
            let mut ui = UserInterface::build(view, size, cache, &mut renderer);
            let mut grid = Grid::default();
            ui.operate(&renderer, &mut grid);
            cache = ui.into_cache();
            let (at, height, offset) = grid.at.unwrap();
            seen.push(offset);
            let cells = p.cells(&ws);
            let rows = cells.len().div_ceil(COLUMNS);
            let whole = rows.max(VISIBLE_ROWS) as f32 * CELL;
            assert!((height - whole).abs() < 0.5, "{height} for {rows}");
            let most = (VISIBLE_ROWS + 1 + 2 * SPARE_ROWS) * COLUMNS;
            assert!(grid.texts.len() <= most, "{} built", grid.texts.len());
            for (i, c) in cells.iter().enumerate() {
                let y = (i / COLUMNS) as f32 * CELL + CELL / 2.0;
                if y + CELL / 2.0 <= offset || y - CELL / 2.0 >= offset + at.height {
                    continue;
                }
                let x = at.x + (i % COLUMNS) as f32 * CELL + CELL / 2.0;
                let ResolvedEmoji::Unicode(glyph) = &c.emoji else {
                    panic!("{c:?}");
                };
                let drawn = grid.texts.iter().any(|(t, p)| {
                    t.as_str() == &**glyph && (p.x - x).abs() < 2.0 && (p.y - at.y - y).abs() < 2.0
                });
                assert!(drawn, "{} at {offset}", c.key);
            }
        }
        let scrolled = [1, 2, 3, 4, 7, 9];
        for (i, y) in seen.iter().enumerate() {
            assert_eq!(*y > 0.0, scrolled.contains(&i), "{i}: {seen:?}");
        }
        // What the grid of an earlier list still tells moves nothing.
        p.update(Message::Scrolled(u64::MAX, 900.0));
        assert_eq!(p.offset, 0.0);
    }
}
