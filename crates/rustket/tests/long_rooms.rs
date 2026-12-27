//! A long room or thread as a person reads it, offline: the rows far from the
//! view rest and keep their layout (`rustket_ui::widget::off_screen`), and
//! nothing of that shows.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use iced::advanced::widget::operation::{self, Outcome, Scrollable};
use iced::advanced::widget::{Id, Operation};
use iced::{Event, Pixels, Point, Rectangle, Size, Vector, keyboard, mouse, window};
use iced_runtime::Action;
use iced_runtime::user_interface::{Cache, State, UserInterface};
use rocketchat::models::{
    Message as RcMessage, Paginated, Room, RoomType, Subscription as Sub, User, UserRef,
};
use rocketchat::session::ChangeKind;
use rocketchat::{RcDate, SessionEvent};
use rustket::app::{App, Flags, SecretsMode};
use rustket::images::{FetchResult, Fetched};
use rustket::message::{Message, SecretsReady};
use rustket::room::render::RenderMsg;
use rustket::room::timeline::interact::Msg as ItemMsg;
use rustket::room::timeline::viewer::ViewerMsg;
use rustket::room::{Message as Rm, panel, timeline};
use rustket::session::ServerEvent;
use rustket::workspace::sidebar;
use rustket_core::ServerId;
use rustket_core::config::{AppConfig, IndicatorScheme, ServerEntry, Theme};
use rustket_core::secrets::{MemoryStore, SecretBackend, SecretStore, SwitchableStore};
use rustket_core::sync::InitialData;
use serde_json::{Value, json};

const SERVER: &str = "http://localhost:3999";
const T0: i64 = 1_700_000_000_000;
/// Between two messages: each is a row with its author.
const STEP: i64 = 400_000;

fn ts(ms: i64) -> RcDate {
    RcDate::from_millis(ms).unwrap()
}

fn parsed(v: Value) -> RcMessage {
    let mut m: RcMessage = serde_json::from_value(v).unwrap();
    m.md = Some(rustket_core::markdown::parse(&m.msg));
    m
}

/// Message `i` of the room: every kind of row takes its turn.
fn raw(i: usize) -> Value {
    let at = T0 + i as i64 * STEP;
    let text = match i % 12 {
        0 => format!("Message {i}: **bold**, _italic_, `code` and words enough for two lines. ")
            .repeat(3),
        1 => format!(
            "```\n{}```",
            (0..30)
                .map(|l| format!("line {l} of {i}\n"))
                .collect::<String>()
        ),
        2 => format!("- one {i}\n- two\n- three"),
        3 => (0..40)
            .map(|l| format!("paragraph {l} of {i}\n\n"))
            .collect(),
        4 => format!("> quoted {i}\n\nan answer to @alice: https://example.com/{i}"),
        5 => format!("message {i} with ||a hidden part of it|| in it"),
        6 => format!("📊 Lunch {i}?\n1️⃣ soup\n2️⃣ salad"),
        7 => "🎉".to_owned(),
        8 => format!("# Heading {i}\nand text"),
        _ => format!("plain {i} text of a few words"),
    };
    let user = ["B", "C"][i % 2];
    let mut v = json!({"_id": format!("m{i}"), "rid": "r1", "msg": text, "ts": at,
        "_updatedAt": at, "u": {"_id": user, "username": user.to_lowercase()}});
    if i % 12 == 9 {
        v["attachments"] = json!([{"title": "p.png", "title_link": "/file-upload/x/p.png",
            "image_url": "/file-upload/x/p.png", "image_type": "image/png", "type": "file"}]);
    }
    if i % 12 == 10 {
        v["attachments"] = json!([{"title": "card", "text": "the text of a card\nof two lines",
            "fields": [{"title": "a", "value": "b", "short": true}]}]);
    }
    v
}

struct Clip(Option<String>);

impl iced::advanced::Clipboard for Clip {
    fn read(&self, _: iced::advanced::clipboard::Kind) -> Option<String> {
        self.0.clone()
    }
    fn write(&mut self, _: iced::advanced::clipboard::Kind, text: String) {
        self.0 = Some(text);
    }
}

fn sub(unread: u64, ls: i64, updated: i64) -> Sub {
    Sub {
        id: "s-r1".into(),
        rid: "r1".into(),
        name: "r1".into(),
        t: RoomType::Channel,
        open: true,
        unread,
        alert: unread > 0,
        ls: Some(ts(ls)),
        u: UserRef {
            id: "A".into(),
            username: None,
            name: None,
        },
        updated_at: Some(ts(updated)),
        ..Default::default()
    }
}

/// The app in a window that is not there.
struct Seat {
    app: App,
    sid: ServerId,
    cache: Cache,
    renderer: iced::Renderer,
    cursor: Point,
    size: Size,
    clip: Clip,
    /// What the last frame asked for.
    next: window::RedrawRequest,
    /// The messages the widgets published.
    said: Vec<Message>,
    _rt: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
}

fn renderer() -> iced::Renderer {
    rustket_ui::probe::load_fonts();
    iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
        rustket_ui::theme::font_regular(),
        Pixels(rustket_ui::theme::TEXT_BODY),
    ))
}

impl Seat {
    /// Room `r1` open at its end, with `count` messages loaded.
    fn new(count: usize) -> Self {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let guard = rt.enter();
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = AppConfig::default();
        cfg.ui.indicator_scheme = IndicatorScheme::Rustket;
        rustket::legal::accept_terms(&mut cfg);
        let mut entry = ServerEntry::new(SERVER, "Local");
        entry.user_id = Some("A".into());
        let sid = cfg.add_server(entry);
        cfg.save(dir.path()).unwrap();
        let (mut app, _task) = App::new(Flags {
            config_dir: Some(dir.path().to_owned()),
            cache_dir: Some(dir.path().join("cache")),
            secrets: SecretsMode::Memory,
            ..Flags::default()
        });
        let store = Arc::new(MemoryStore::new());
        let key = rustket_core::secrets::secret_key(&sid, "A");
        store.set(&key, "tokA").unwrap();
        let _ = app.update(Message::SecretsReady(SecretsReady {
            store: Arc::new(SwitchableStore::new(
                Box::new(store),
                SecretBackend::Memory,
                None,
            )),
            tokens: vec![(sid.clone(), Some("tokA".into()))],
            unreadable: vec![],
            refused: false,
            notices: vec![],
            proxy: Default::default(),
        }));
        drop(guard);
        let mut seat = Self {
            app,
            sid: sid.clone(),
            cache: Cache::default(),
            renderer: renderer(),
            cursor: Point::new(700.0, 300.0),
            size: Size::new(1280.0, 800.0),
            clip: Clip(None),
            next: window::RedrawRequest::Wait,
            said: Vec::new(),
            _rt: rt,
            _dir: dir,
        };
        let me = User {
            id: "A".into(),
            username: Some("alice".into()),
            ..Default::default()
        };
        seat.event(SessionEvent::Ready {
            me: Box::new(me.clone()),
        });
        let data = InitialData {
            subscriptions: vec![sub(0, T0, T0)],
            rooms: vec![Room {
                id: "r1".into(),
                t: RoomType::Channel,
                name: Some("r1".into()),
                updated_at: Some(ts(T0)),
                ..Default::default()
            }],
            next_since: Some(ts(T0)),
            me,
            ..Default::default()
        };
        let generation = seat.app.servers[&sid].generation;
        seat.tell(Message::InitialLoaded(
            sid.clone(),
            generation,
            0,
            Ok(Box::new(data)),
        ));
        seat.tell(Message::Sidebar(
            sid.clone(),
            sidebar::Message::Open("r1".into()),
        ));
        let ws = &mut seat.app.servers.get_mut(&sid).unwrap().workspace;
        let (cursor, ticket) = ws.begin_load_older_ticket("r1").unwrap();
        let page = (0..count).rev().map(|i| parsed(raw(i))).collect();
        seat.room(Rm::HistoryPage(cursor, ticket, Ok(page)));
        seat.frames(3);
        seat
    }

    /// The task of the update is dropped.
    fn tell(&mut self, m: Message) {
        drop(self.update(m));
    }

    fn update(&mut self, m: Message) -> iced::Task<Message> {
        let _guard = self._rt.enter();
        self.app.update(m)
    }

    fn event(&mut self, e: SessionEvent) {
        let generation = self.app.servers[&self.sid].generation;
        self.tell(Message::Server(
            self.sid.clone(),
            generation,
            ServerEvent::Event(Box::new(e)).into(),
        ));
    }

    fn at_room(&self, m: Rm) -> Message {
        let generation = self.app.servers[&self.sid].generation;
        Message::Room(self.sid.clone(), generation, "r1".into(), m)
    }

    fn room(&mut self, m: Rm) {
        self.tell(self.at_room(m));
    }

    fn row(&mut self, m: RenderMsg) {
        self.room(Rm::Timeline(timeline::Message::Item(ItemMsg::View(
            ViewerMsg::Render(m),
        ))));
    }

    /// Message `i` as the server sends it again with `change`.
    fn changed(&mut self, i: usize, change: impl FnOnce(&mut Value)) {
        let mut v = raw(i);
        v["_updatedAt"] = json!(T0 + 9_000 * STEP);
        change(&mut v);
        self.event(SessionEvent::Message {
            message: Box::new(parsed(v)),
            room_participant: true,
        });
    }

    fn with<T>(
        &mut self,
        f: impl FnOnce(
            &mut UserInterface<'_, Message, iced::Theme, iced::Renderer>,
            &mut iced::Renderer,
            &mut Clip,
        ) -> T,
    ) -> T {
        let cache = std::mem::take(&mut self.cache);
        let view = self.app.view();
        let mut ui = UserInterface::build(view, self.size, cache, &mut self.renderer);
        let out = f(&mut ui, &mut self.renderer, &mut self.clip);
        self.cache = ui.into_cache();
        out
    }

    /// Events on the window, their messages told, then a frame.
    fn send(&mut self, events: &[Event]) {
        let cursor = mouse::Cursor::Available(self.cursor);
        let mut said = Vec::new();
        self.with(|ui, renderer, clip| {
            let _ = ui.update(events, cursor, renderer, clip, &mut said);
        });
        self.hear(said);
        self.frames(1);
    }

    fn hear(&mut self, said: Vec<Message>) {
        for m in said {
            self.said.push(m.clone());
            self.tell(m);
        }
    }

    fn frames(&mut self, count: usize) {
        for _ in 0..count {
            let theme = self.app.theme();
            let cursor = mouse::Cursor::Available(self.cursor);
            let mut said = Vec::new();
            self.next = self.with(|ui, renderer, clip| {
                let now = Event::Window(window::Event::RedrawRequested(Instant::now()));
                let (state, _) = ui.update(&[now], cursor, renderer, clip, &mut said);
                let style = iced::advanced::renderer::Style {
                    text_color: rustket_ui::tokens(&theme).text_primary,
                };
                ui.draw(renderer, &theme, &style, cursor);
                match state {
                    State::Updated { redraw_request, .. } => redraw_request,
                    State::Outdated => window::RedrawRequest::NextFrame,
                }
            });
            self.hear(said);
        }
    }

    fn wheel(&mut self, up: f32) {
        self.send(&[Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels { x: 0.0, y: up },
        })]);
    }

    fn to(&mut self, x: f32, y: f32) {
        self.cursor = Point::new(x, y);
        self.send(&[Event::Mouse(mouse::Event::CursorMoved {
            position: self.cursor,
        })]);
    }

    fn operate(&mut self, operation: Box<dyn Operation>) {
        self.with(|ui, renderer, _| {
            let mut current = Some(operation);
            while let Some(mut op) = current.take() {
                ui.operate(renderer, op.as_mut());
                if let Outcome::Chain(next) = op.finish() {
                    current = Some(next);
                }
            }
        });
    }

    /// Runs `task` as the app's runtime does, for at most `limit` or until
    /// `done` holds.
    fn run(
        &mut self,
        task: iced::Task<Message>,
        limit: Duration,
        mut done: impl FnMut(&mut Self) -> bool,
    ) {
        let handle = self._rt.handle().clone();
        let mut streams: Vec<_> = iced_runtime::task::into_stream(task).into_iter().collect();
        let end = Instant::now() + limit;
        while !done(self) && Instant::now() < end {
            let mut said = Vec::new();
            for stream in &mut streams {
                let next =
                    async { tokio::time::timeout(Duration::from_millis(10), stream.next()).await };
                match handle.block_on(next) {
                    Ok(Some(Action::Output(m))) => said.push(m),
                    Ok(Some(Action::Widget(op))) => {
                        let cache = std::mem::take(&mut self.cache);
                        let view = self.app.view();
                        let mut ui =
                            UserInterface::build(view, self.size, cache, &mut self.renderer);
                        let mut current = Some(op);
                        while let Some(mut op) = current.take() {
                            ui.operate(&self.renderer, op.as_mut());
                            if let Outcome::Chain(next) = op.finish() {
                                current = Some(next);
                            }
                        }
                        self.cache = ui.into_cache();
                    }
                    _ => {}
                }
            }
            for m in said {
                let task = self.update(m);
                streams.extend(iced_runtime::task::into_stream(task));
                self.frames(1);
            }
        }
    }

    /// Everything the view holds with its place, as laid out now.
    fn kept(&mut self) -> Vec<Seen> {
        let mut look = Look::default();
        self.with(|ui, renderer, _| ui.operate(renderer, &mut look));
        look.seen
    }

    /// The same of a view laid out from nothing.
    fn anew(&mut self) -> Vec<Seen> {
        let mut look = Look::default();
        let view = self.app.view();
        let mut ui = UserInterface::build(view, self.size, Cache::default(), &mut self.renderer);
        ui.operate(&self.renderer, &mut look);
        look.seen
    }

    /// No row stands or is as high as another view of it would be.
    fn check(&mut self, what: &str) {
        let unscrolled = |seen: Vec<Seen>| -> Vec<Seen> {
            let still = |s| match s {
                Seen::Scroll(bounds, content, _) => Seen::Scroll(bounds, content, Vector::ZERO),
                s => s,
            };
            seen.into_iter().map(still).collect()
        };
        let (kept, anew) = (unscrolled(self.kept()), unscrolled(self.anew()));
        assert!(kept.len() > 500, "{what}: {} things", kept.len());
        assert_eq!(kept.len(), anew.len(), "{what}");
        for (k, a) in kept.iter().zip(&anew) {
            assert_eq!(k, a, "{what}");
        }
    }

    /// The text `needle` of the message list: where it is, relative to the
    /// window, and the window's part that shows the list.
    fn find(&mut self, needle: &str) -> Option<(Rectangle, Rectangle)> {
        let seen = self.kept();
        let mut list = None;
        for s in &seen {
            match s {
                Seen::Scroll(bounds, content, by) if content.height > 2.0 * bounds.height => {
                    list = Some((*bounds, *by));
                }
                Seen::Text(text, at) if text.contains(needle) => {
                    let (bounds, by) = list?;
                    return Some((*at - by, bounds));
                }
                _ => {}
            }
        }
        None
    }

    fn shows(&mut self, needle: &str) -> bool {
        self.find(needle)
            .is_some_and(|(at, list)| at.intersects(&list))
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Seen {
    Text(String, Rectangle),
    Box(Rectangle),
    Focus(Rectangle),
    /// The bounds, the content and how far it is scrolled.
    Scroll(Rectangle, Rectangle, Vector),
}

#[derive(Default)]
struct Look {
    seen: Vec<Seen>,
}

impl Operation for Look {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
    fn container(&mut self, _id: Option<&Id>, bounds: Rectangle) {
        self.seen.push(Seen::Box(bounds));
    }
    fn text(&mut self, _id: Option<&Id>, bounds: Rectangle, text: &str) {
        self.seen.push(Seen::Text(text.to_owned(), bounds));
    }
    fn focusable(
        &mut self,
        _id: Option<&Id>,
        bounds: Rectangle,
        _state: &mut dyn operation::Focusable,
    ) {
        self.seen.push(Seen::Focus(bounds));
    }
    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: Vector,
        _state: &mut dyn Scrollable,
    ) {
        self.seen.push(Seen::Scroll(bounds, content, translation));
    }
}

/// Whatever changes a row's size, on screen or off, by itself or with the
/// whole window: the kept layouts are those a view built from nothing has.
#[test]
fn no_row_keeps_a_stale_height() {
    let mut seat = Seat::new(60);
    seat.check("at the end");
    let picture = |seat: &mut Seat| {
        let mut png = Vec::new();
        let buffer = image::RgbaImage::from_pixel(300, 120, image::Rgba([1, 2, 3, 255]));
        let mut out = std::io::Cursor::new(&mut png);
        buffer.write_to(&mut out, image::ImageFormat::Png).unwrap();
        let loaded = rustket::images::decode(&png, 1024).unwrap();
        seat.tell(Message::ImageLoaded(
            seat.sid.clone(),
            0,
            format!("{SERVER}/file-upload/x/p.png"),
            FetchResult {
                fetched: Ok(Fetched::Image(loaded)),
                write: None,
            },
        ));
    };
    // First near the end with these rows far above it, then among them.
    for (offset, from) in [(0.0, 0), (4_000.0, 24)] {
        seat.wheel(offset);
        let at = |kind: usize| from + kind;
        let id = |kind: usize| format!("m{}", at(kind));
        let mut last = seat.kept();
        let mut step = |seat: &mut Seat, what: &str| {
            seat.check(what);
            let now = seat.kept();
            assert!(now != last, "{what} changed nothing");
            last = now;
        };
        if from == 0 {
            picture(&mut seat);
            step(&mut seat, "a picture");
        }
        seat.row(RenderMsg::ToggleExpanded(id(1), 0));
        step(&mut seat, "a code block unfolded");
        seat.row(RenderMsg::ToggleExpanded(id(3), usize::MAX));
        step(&mut seat, "Show more");
        seat.row(RenderMsg::ToggleCollapsed(id(10), 0));
        step(&mut seat, "a card collapsed");
        seat.changed(at(8), |v| v["msg"] = json!("edited\n\nto\n\nmore lines"));
        step(&mut seat, "an edit");
        let react = json!({":+1:": {"usernames": ["b"]}});
        seat.changed(at(2), |v| v["reactions"] = react);
        step(&mut seat, "a reaction");
        seat.changed(at(4), |v| {
            v["tcount"] = json!(3);
            v["tlm"] = json!(T0);
            v["replies"] = json!(["B"]);
        });
        step(&mut seat, "a thread's preview");
        let vote = json!({":one:": {"usernames": ["b", "c"]}});
        seat.changed(at(6), |v| v["reactions"] = vote);
        step(&mut seat, "a vote");
        seat.row(RenderMsg::ToggleSpoiler(id(5), 0));
        seat.check("a spoiler");
        seat.size.width -= 300.0;
        step(&mut seat, "a narrower window");
        seat.size.width += 420.0;
        step(&mut seat, "a wider one");
        let dark = seat.app.config.ui.theme == Theme::Dark;
        seat.app.config.ui.theme = if dark { Theme::Light } else { Theme::Dark };
        seat.check("another theme");
        // The window's size in its own units is another one, too.
        seat.app.config.ui.zoom *= 1.25;
        seat.size = Size::new(seat.size.width / 1.25, seat.size.height / 1.25);
        step(&mut seat, "zoomed");
        seat.frames(1);
        seat.check("and a frame later");
        seat.wheel(-90_000.0);
        seat.check("back at the end");
    }
}

/// The room's first unread message far above: the jump builds the rows down to
/// it and puts it into the middle of the list. The place stays when rows
/// above it change their height.
#[test]
fn a_jump_finds_and_centres_its_row() {
    let mut seat = Seat::new(400);
    let target = 47;
    let ls = T0 + target as i64 * STEP - 1;
    let sub = Box::new(sub(353, ls, T0 + 1));
    let kind = ChangeKind::Updated;
    seat.event(SessionEvent::SubscriptionChanged { kind, sub });
    seat.frames(2);
    seat.said.clear();
    let needle = format!("plain {target} text");
    let jump = seat.at_room(Rm::JumpToFirstUnread);
    let task = seat.update(jump);
    seat.frames(1);
    assert!(!seat.shows(&needle));
    seat.run(task, Duration::from_secs(20), |s| s.shows(&needle));
    seat.frames(2);
    let (at, list) = seat.find(&needle).expect("the row was not built");
    let off = (at.center_y() - list.center_y()).abs();
    assert!(off < 40.0, "{at:?} in {list:?}");
    assert!(
        seat.said
            .iter()
            .any(|m| format!("{m:?}").contains("UnreadShown")),
        "the sensor of the first unread message is silent"
    );

    seat.changed(4, |v| {
        v["msg"] = json!("much\n\nhigher\n\nthan\n\nbefore\n\nthis")
    });
    seat.frames(1);
    let (now, _) = seat.find(&needle).unwrap();
    assert!((now.y - at.y).abs() < 0.5, "{at:?} moved to {now:?}");
}

fn button(pressed: bool) -> Event {
    let left = mouse::Button::Left;
    Event::Mouse(match pressed {
        true => mouse::Event::ButtonPressed(left),
        false => mouse::Event::ButtonReleased(left),
    })
}

fn pressed(key: keyboard::Key, modifiers: keyboard::Modifiers) -> Event {
    Event::Keyboard(keyboard::Event::KeyPressed {
        modified_key: key.clone(),
        key,
        physical_key: keyboard::key::Physical::Unidentified(
            keyboard::key::NativeCode::Unidentified,
        ),
        location: keyboard::Location::Standard,
        modifiers,
        text: None,
        repeat: false,
    })
}

fn named(key: keyboard::key::Named) -> Event {
    pressed(keyboard::Key::Named(key), keyboard::Modifiers::empty())
}

/// A selection begun in a message goes on while the wheel takes the message
/// over one edge of the list and then over the other, and the whole text is
/// copied, also with the message out of sight.
#[test]
fn a_selection_outlives_its_row() {
    let mut seat = Seat::new(60);
    let whole = "plain 35 text of a few words";
    for _ in 0..200 {
        if seat.shows(whole) {
            break;
        }
        seat.wheel(100.0);
    }
    seat.wheel(100.0);
    let (at, _) = seat.find(whole).unwrap();
    assert!(seat.shows(whole));
    seat.to(at.x + 1.0, at.center_y());
    seat.send(&[button(true)]);
    seat.to(at.x + 60.0, at.center_y());
    // Below the list: everything before the start, which is nothing.
    seat.wheel(1_500.0);
    assert!(!seat.shows(whole));
    seat.to(at.x + 61.0, 300.0);
    seat.to(at.x + 62.0, 300.0);
    // Above it, in one step: to the end of the text.
    seat.wheel(-3_000.0);
    assert!(!seat.shows(whole));
    seat.to(at.x + 63.0, 320.0);
    seat.send(&[button(false)]);
    seat.clip.0 = None;
    let c = keyboard::Key::Character("c".into());
    seat.send(&[pressed(c, keyboard::Modifiers::COMMAND)]);
    assert_eq!(seat.clip.0.as_deref(), Some(whole));
}

/// Focuses the first widget above the list's view, and nothing else.
struct FocusAbove {
    list: Option<Rectangle>,
    found: bool,
}

impl Operation for FocusAbove {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
    fn focusable(
        &mut self,
        _id: Option<&Id>,
        bounds: Rectangle,
        state: &mut dyn operation::Focusable,
    ) {
        let above = self.list.is_some_and(|l| bounds.y + bounds.height < l.y);
        if above && !self.found {
            self.found = true;
            state.focus();
        } else {
            state.unfocus();
        }
    }
    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: Vector,
        _state: &mut dyn Scrollable,
    ) {
        if content.height > 2.0 * bounds.height {
            self.list = Some(bounds + translation);
        }
    }
}

/// The keyboard reaches a row's toolbar where nobody sees it: focused there,
/// a button acts on Enter.
#[test]
fn a_toolbar_out_of_sight_takes_the_keyboard() {
    let mut seat = Seat::new(60);
    seat.operate(Box::new(FocusAbove {
        list: None,
        found: false,
    }));
    seat.frames(3);
    seat.said.clear();
    seat.send(&[named(keyboard::key::Named::Enter)]);
    let said = format!("{:?}", seat.said);
    assert!(said.contains("Item("), "{said}");
}

/// The "more" menu of a row stays open when the row is scrolled away, and
/// Escape closes it.
#[test]
fn an_open_menu_outlives_its_row() {
    let mut seat = Seat::new(60);
    let closes = |seat: &mut Seat| {
        seat.said.clear();
        seat.send(&[named(keyboard::key::Named::Escape)]);
        format!("{:?}", seat.said).contains("Menu(None)")
    };
    assert!(!closes(&mut seat));
    seat.room(Rm::Timeline(timeline::Message::Item(ItemMsg::Menu(Some(
        "m59".into(),
    )))));
    seat.frames(2);
    assert!(seat.shows("plain 59"));
    seat.cursor = Point::new(400.0, 200.0);
    seat.wheel(3_000.0);
    seat.frames(2);
    assert!(!seat.shows("plain 59"));
    assert!(closes(&mut seat), "the menu is gone");
    seat.frames(1);
    assert!(!closes(&mut seat));
}

/// Scrolling up reaches the top of what is built and builds more.
#[test]
fn the_top_is_reached() {
    let mut seat = Seat::new(200);
    assert!(seat.find("plain 131 text").is_none());
    seat.said.clear();
    for _ in 0..60 {
        seat.wheel(600.0);
    }
    let said = format!("{:?}", seat.said);
    assert!(said.contains("ReachedTop"), "the sensor is silent");
    assert!(seat.find("plain 131 text").is_some());
}

/// A window nobody touches draws no frames, at the end of a room and far up.
#[test]
fn nothing_is_drawn_at_rest() {
    let mut seat = Seat::new(120);
    for up in [0.0, 2_000.0] {
        seat.wheel(up);
        seat.frames(3);
        for _ in 0..5 {
            seat.frames(1);
            assert_eq!(seat.next, window::RedrawRequest::Wait, "{up}");
        }
    }
}

/// A row that was pointed at and scrolled away comes back as if it never was.
#[test]
fn a_row_comes_back_at_rest() {
    let mut seat = Seat::new(60);
    let shot = |seat: &mut Seat| {
        let size = Size::new(seat.size.width as u32, seat.size.height as u32);
        let background = iced::Color::WHITE;
        use iced::advanced::renderer::Headless as _;
        seat.renderer.screenshot(size, 1.0, background)
    };
    let (list, away) = (Point::new(700.0, 300.0), Point::new(-10.0, -10.0));
    let rest = |seat: &mut Seat| {
        seat.cursor = away;
        seat.frames(1);
    };
    seat.cursor = list;
    for _ in 0..100 {
        if seat.shows("https://example.com/52") {
            break;
        }
        seat.wheel(100.0);
    }
    seat.wheel(100.0);
    rest(&mut seat);
    let before = shot(&mut seat);
    let (answer, _) = seat.find("https://example.com/52").unwrap();
    seat.to(answer.x + 200.0, answer.center_y());
    assert!(shot(&mut seat) != before, "the pointer showed nothing");
    seat.wheel(2_000.0);
    assert!(!seat.shows("https://example.com/52"));
    // The pointer leaves the window while the row is out of sight.
    seat.to(away.x, away.y);
    seat.cursor = list;
    seat.wheel(-2_000.0);
    rest(&mut seat);
    assert!(shot(&mut seat) == before, "something stayed");
}

/// The rows of a thread are the same.
#[test]
fn a_long_thread_keeps_no_stale_height() {
    let mut seat = Seat::new(60);
    let thread = panel::Kind::Thread("m59".into());
    seat.room(Rm::Panel(panel::Message::Open(thread)));
    let opened = seat.app.servers[&seat.sid].rooms["r1"].panel.generation();
    seat.room(Rm::Panel(panel::Message::Activate(opened)));
    let replies: Vec<RcMessage> = (0..60)
        .rev()
        .map(|i| {
            let mut v = raw(i);
            v["_id"] = json!(format!("t{i}"));
            v["tmid"] = json!("m59");
            v["ts"] = json!(T0 + (100 + i as i64) * STEP);
            v["msg"] = json!(format!("{} in the thread", v["msg"].as_str().unwrap()));
            parsed(v)
        })
        .collect();
    let page = Paginated {
        count: 60,
        offset: 0,
        total: 60,
        raw_len: 60,
        refused: 0,
        dropped: 0,
        items: replies,
    };
    let ws = &mut seat.app.servers.get_mut(&seat.sid).unwrap().workspace;
    ws.finish_load_thread("m59", Ok(page));
    seat.frames(3);
    assert!(seat.kept().iter().any(|s| matches!(s,
        Seen::Text(t, _) if t.contains("plain 47") && t.contains("in the thread"))));
    seat.check("a thread");
    seat.cursor = Point::new(1_100.0, 300.0);
    seat.wheel(2_000.0);
    seat.check("scrolled");
    seat.size.width += 200.0;
    seat.check("wider");
    seat.frames(3);
    assert_eq!(seat.next, window::RedrawRequest::Wait);
}
