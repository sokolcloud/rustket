//! All unreads, Activity and Later as a person sees them, offline: their rows
//! are kept between two views of the app and show what a view built from
//! nothing shows.
#![allow(clippy::unwrap_used)]

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use iced::advanced::renderer::Headless as _;
use iced::advanced::widget::operation::{Focusable, Outcome, Scrollable};
use iced::advanced::widget::{Id, Operation};
use iced::{Event, Pixels, Point, Rectangle, Size, Vector, mouse, window};
use iced_runtime::user_interface::{Cache, State, UserInterface};
use rocketchat::models::{
    History, IdRef, Message as RcMessage, Room, RoomType, Subscription as Sub, User, UserRef,
};
use rocketchat::session::ChangeKind;
use rocketchat::{RcDate, ServerUrl, SessionEvent};
use rustket::app::{App, Flags, SecretsMode};
use rustket::images::{FetchResult, Fetched, Images, Loaded};
use rustket::inbox::{InboxKind, Msg as InMsg};
use rustket::later::Msg as LaterMsg;
use rustket::message::{Message, SecretsReady};
use rustket::room::render::{self, RenderMsg};
use rustket::room::timeline::{ViewerMsg, rows_counted};
use rustket::session::ServerEvent;
use rustket::workspace::sidebar;
use rustket_core::ServerId;
use rustket_core::config::{AppConfig, IndicatorScheme, Language, ServerEntry, Theme};
use rustket_core::flags::{FlagColor, FlagEdit};
use rustket_core::later::LaterEdit;
use rustket_core::reminders::ReminderEdit;
use rustket_core::room_list::Avatar;
use rustket_core::secrets::{MemoryStore, SecretBackend, SecretStore, SwitchableStore};
use rustket_core::sync::InitialData;
use rustket_core::workspace::LaterTab;
use rustket_ui::theme::Mode;
use serde_json::{Value, json};

const SERVER: &str = "http://localhost:3999";
const T0: i64 = 1_700_000_000_000;
const STEP: i64 = 400_000;

/// The language, the look and the mode are the process's.
fn alone() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    let guard = ONE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    rust_i18n::set_locale("en");
    guard
}

fn ts(ms: i64) -> RcDate {
    RcDate::from_millis(ms).unwrap()
}

fn parsed(v: Value) -> RcMessage {
    let mut m: RcMessage = serde_json::from_value(v).unwrap();
    m.md = Some(rustket_core::markdown::parse(&m.msg));
    m
}

fn id(room: usize, i: usize) -> String {
    format!("m{room}x{i}")
}

/// Message `i` of room `room`.
fn raw(room: usize, i: usize) -> Value {
    let at = T0 + (room * 100 + i) as i64 * STEP;
    let name = format!("{room}x{i}");
    let text = match i % 6 {
        0 => format!("Message {name}: **bold**, _italic_, `code` and words for two lines. ")
            .repeat(3),
        1 => format!("```\nline of {name}\n```"),
        2 => format!("@alice look at {name}: https://example.com/{name}"),
        3 => format!("message {name} with ||a hidden part of it|| in it"),
        4 => format!("- one {name}\n- two\n- three"),
        _ => format!("plain {name} text of a few words"),
    };
    let user = ["bob", "carol"][i % 2];
    let mut v = json!({"_id": id(room, i), "rid": format!("r{room}"), "msg": text, "ts": at,
        "_updatedAt": at,
        "u": {"_id": user, "username": user, "name": format!("{user} Real")}});
    if i % 6 == 2 {
        v["mentions"] = json!([{"_id": "A", "username": "alice"}]);
    }
    v
}

fn sub(room: usize, unread: u64) -> Sub {
    let rid = format!("r{room}");
    Sub {
        id: format!("s-{rid}"),
        name: format!("room{room}"),
        rid,
        t: RoomType::Channel,
        open: true,
        unread,
        user_mentions: unread.min(1),
        alert: unread > 0,
        ls: Some(ts(T0 - STEP)),
        u: UserRef {
            id: "A".into(),
            username: None,
            name: None,
        },
        updated_at: Some(ts(T0)),
        ..Default::default()
    }
}

fn room(room: usize, rows: usize) -> Room {
    Room {
        id: format!("r{room}"),
        t: RoomType::Channel,
        name: Some(format!("room{room}")),
        updated_at: Some(ts(T0)),
        lm: Some(ts(T0 + (room * 100 + rows) as i64 * STEP)),
        ..Default::default()
    }
}

struct NoClip;

impl iced::advanced::Clipboard for NoClip {
    fn read(&self, _: iced::advanced::clipboard::Kind) -> Option<String> {
        None
    }
    fn write(&mut self, _: iced::advanced::clipboard::Kind, _: String) {}
}

/// Which page stands over the rooms.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Page {
    Unreads,
    Activity,
    Later,
}

const PAGES: [Page; 3] = [Page::Unreads, Page::Activity, Page::Later];

/// The app in a window that is not there.
struct Seat {
    app: App,
    sid: ServerId,
    cache: Cache,
    renderer: iced::Renderer,
    cursor: Point,
    size: Size,
    said: Vec<Message>,
    _rt: tokio::runtime::Runtime,
    _dir: tempfile::TempDir,
}

impl Seat {
    /// Rooms `r0`… with `rows` unread messages each, the last two starred.
    fn new(rooms: usize, rows: usize) -> Self {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let guard = rt.enter();
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = AppConfig::default();
        cfg.ui.indicator_scheme = IndicatorScheme::Rustket;
        cfg.ui.theme = Theme::Light;
        cfg.ui.language = Language::new("en").unwrap();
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
        rustket_ui::probe::load_fonts();
        let mut seat = Self {
            app,
            sid: sid.clone(),
            cache: Cache::default(),
            renderer: iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
                rustket_ui::theme::font_regular(),
                Pixels(rustket_ui::theme::TEXT_BODY),
            )),
            cursor: Point::new(-10.0, -10.0),
            size: Size::new(1280.0, 800.0),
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
            subscriptions: (0..rooms).map(|i| sub(i, rows as u64)).collect(),
            rooms: (0..rooms).map(|i| room(i, rows)).collect(),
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
        let ws = &mut seat.app.servers.get_mut(&sid).unwrap().workspace;
        ws.set_later_tracking(true);
        for r in 0..rooms {
            let req = ws.begin_feed(&format!("r{r}"), false).unwrap();
            let messages = (0..rows).map(|i| parsed(raw(r, i))).collect();
            let page = History {
                messages,
                raw_len: rows,
                ..Default::default()
            };
            ws.finish_feed(&req, Ok(page));
            for i in rows - 2..rows {
                let mut starred = parsed(raw(r, i));
                starred.starred = Some(vec![IdRef { id: "A".into() }]);
                ws.apply_message(starred);
            }
        }
        seat
    }

    /// The room `r0` is open behind the page.
    fn open_room(&mut self, count: usize) {
        let open = sidebar::Message::Open("r0".into());
        self.tell(Message::Sidebar(self.sid.clone(), open));
        let ws = &mut self.app.servers.get_mut(&self.sid).unwrap().workspace;
        let (cursor, ticket) = ws.begin_load_older_ticket("r0").unwrap();
        let page = (0..count).rev().map(|i| parsed(raw(0, i))).collect();
        let generation = self.app.servers[&self.sid].generation;
        let page = rustket::room::Message::HistoryPage(cursor, ticket, Ok(page));
        self.tell(Message::Room(
            self.sid.clone(),
            generation,
            "r0".into(),
            page,
        ));
    }

    fn open(&mut self, page: Page) {
        let m = match page {
            Page::Unreads => sidebar::Message::Inbox(InboxKind::Unreads),
            Page::Activity => sidebar::Message::Inbox(InboxKind::Activity),
            Page::Later => sidebar::Message::Later,
        };
        self.tell(Message::Sidebar(self.sid.clone(), m));
        if page == Page::Later {
            // Stars from before Later was first used are there.
            self.later(LaterMsg::Tab(LaterTab::Archived));
        }
        self.frames(3);
    }

    fn tell(&mut self, m: Message) {
        let _guard = self._rt.enter();
        drop(self.app.update(m));
    }

    fn event(&mut self, e: SessionEvent) {
        let generation = self.app.servers[&self.sid].generation;
        self.tell(Message::Server(
            self.sid.clone(),
            generation,
            ServerEvent::Event(Box::new(e)).into(),
        ));
    }

    fn inbox(&mut self, m: InMsg) {
        let generation = self.app.servers[&self.sid].generation;
        self.tell(Message::Inbox(self.sid.clone(), generation, m));
    }

    fn later(&mut self, m: LaterMsg) {
        let generation = self.app.servers[&self.sid].generation;
        self.tell(Message::Later(self.sid.clone(), generation, m));
    }

    /// An interaction in the body of a message of `r0`.
    fn body(&mut self, page: Page, m: RenderMsg) {
        let (rid, m) = ("r0".into(), ViewerMsg::Render(m));
        match page {
            Page::Later => self.later(LaterMsg::View { rid, m }),
            _ => self.inbox(InMsg::View { rid, m }),
        }
    }

    fn stream(&mut self, m: RcMessage) {
        self.event(SessionEvent::Message {
            message: Box::new(m),
            room_participant: true,
        });
    }

    /// Message `i` of `r0` as the server sends it again with `change`.
    fn changed(&mut self, i: usize, at: i64, change: impl FnOnce(&mut Value)) {
        let mut v = raw(0, i);
        v["_updatedAt"] = json!(T0 + 9_000 * STEP + at);
        v["starred"] = json!([{"_id": "A"}]);
        change(&mut v);
        self.stream(parsed(v));
    }

    fn with<T>(
        &mut self,
        f: impl FnOnce(
            &mut UserInterface<'_, Message, iced::Theme, iced::Renderer>,
            &mut iced::Renderer,
        ) -> T,
    ) -> T {
        let cache = std::mem::take(&mut self.cache);
        let view = self.app.view();
        let mut ui = UserInterface::build(view, self.size, cache, &mut self.renderer);
        let out = f(&mut ui, &mut self.renderer);
        self.cache = ui.into_cache();
        out
    }

    fn send(&mut self, events: &[Event]) {
        let cursor = mouse::Cursor::Available(self.cursor);
        let mut said = Vec::new();
        self.with(|ui, renderer| {
            let _ = ui.update(events, cursor, renderer, &mut NoClip, &mut said);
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
            self.with(|ui, renderer| {
                let now = Event::Window(window::Event::RedrawRequested(Instant::now()));
                let (state, _) = ui.update(&[now], cursor, renderer, &mut NoClip, &mut said);
                let style = iced::advanced::renderer::Style {
                    text_color: rustket_ui::tokens(&theme).text_primary,
                };
                ui.draw(renderer, &theme, &style, cursor);
                matches!(state, State::Outdated)
            });
            self.hear(said);
        }
    }

    fn shot(&mut self) -> Vec<u8> {
        let size = Size::new(self.size.width as u32, self.size.height as u32);
        let background = rustket_ui::tokens(&self.app.theme()).surface_room;
        self.renderer.screenshot(size, 1.0, background)
    }

    /// The picture of a view built from nothing.
    fn shot_anew(&mut self) -> Vec<u8> {
        let kept = std::mem::take(&mut self.cache);
        self.frames(2);
        let shot = self.shot();
        self.cache = kept;
        self.frames(1);
        shot
    }

    fn look(&mut self) -> Vec<Seen> {
        let mut look = Look::default();
        self.with(|ui, renderer| ui.operate(renderer, &mut look));
        look.0
    }

    fn look_anew(&mut self) -> Vec<Seen> {
        let kept = std::mem::take(&mut self.cache);
        let look = self.look();
        self.cache = kept;
        look
    }

    /// The picture of a view built from nothing, and whether what is kept
    /// holds and draws the same.
    fn anew(&mut self) -> (Vec<u8>, bool) {
        self.frames(2);
        let kept = (self.look(), self.shot());
        let anew = (self.look_anew(), self.shot_anew());
        let same = kept == anew;
        (anew.1, same)
    }

    /// The rows asked for and built while `f` and the frames after it run;
    /// `None` in a build that does not count them.
    fn rows(&mut self, f: impl FnOnce(&mut Self)) -> Option<(u64, u64)> {
        // The rows are built again when the minute changes.
        while chrono::Local::now().timestamp() % 60 > 50 {
            std::thread::sleep(Duration::from_millis(200));
        }
        self.frames(1);
        let before = rows_counted();
        f(self);
        self.frames(2);
        let ((asked, built), now) = (before?, rows_counted()?);
        Some((now.0 - asked, now.1 - built))
    }

    fn workspace(&mut self) -> &mut rustket_core::Workspace {
        &mut self.app.servers.get_mut(&self.sid).unwrap().workspace
    }

    fn image(&mut self, url: &str, fetched: Fetched) {
        let generation = self.app.images.generation(&self.sid);
        let result = FetchResult {
            fetched: Ok(fetched),
            write: None,
        };
        self.tell(Message::ImageLoaded(
            self.sid.clone(),
            generation,
            url.into(),
            result,
        ));
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Seen {
    Text(String, Rectangle),
    Box(Rectangle),
    Scroll(Rectangle, Rectangle),
}

#[derive(Default)]
struct Look(Vec<Seen>);

impl Operation for Look {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
    fn container(&mut self, _id: Option<&Id>, bounds: Rectangle) {
        self.0.push(Seen::Box(bounds));
    }
    fn text(&mut self, _id: Option<&Id>, bounds: Rectangle, text: &str) {
        self.0.push(Seen::Text(text.to_owned(), bounds));
    }
    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        _translation: Vector,
        _state: &mut dyn Scrollable,
    ) {
        self.0.push(Seen::Scroll(bounds, content));
    }
    fn finish(&self) -> Outcome<()> {
        Outcome::None
    }
}

fn face(user: &str) -> String {
    let url = ServerUrl::parse(SERVER).unwrap();
    let username = user.to_owned();
    Images::avatar_url(&url, &Avatar::User { username })
}

/// What an app message costs with 30 rooms of 10 messages on the page, and
/// with `SHOTS` set to a folder, the pictures of the pages.
#[test]
#[ignore = "measures"]
fn measure() {
    let _alone = alone();
    if let Ok(dir) = std::env::var("SHOTS") {
        for (mode, theme) in [("light", Theme::Light), ("dark", Theme::Dark)] {
            for page in PAGES {
                for (at, cursor) in [("rest", -10.0), ("hover", 700.0)] {
                    let mut seat = Seat::new(3, 8);
                    seat.app.config.ui.theme = theme;
                    seat.open_room(8);
                    seat.open(page);
                    seat.cursor = Point::new(cursor, 300.0);
                    seat.send(&[Event::Mouse(mouse::Event::CursorMoved {
                        position: seat.cursor,
                    })]);
                    seat.frames(2);
                    let rgba = seat.shot();
                    let (w, h) = (seat.size.width as u32, seat.size.height as u32);
                    let name = format!("{dir}/{page:?}-{mode}-{at}.png");
                    image::save_buffer(name, &rgba, w, h, image::ColorType::Rgba8).unwrap();
                }
            }
        }
    }
    let ms = |mut v: Vec<Duration>| {
        v.sort();
        v[v.len() / 2].as_secs_f64() * 1000.0
    };
    for page in PAGES {
        let mut seat = Seat::new(30, 10);
        seat.open_room(10);
        seat.open(page);
        seat.cursor = Point::new(700.0, 300.0);
        seat.frames(3);
        let mut parts: [Vec<Duration>; 6] = Default::default();
        for _ in 0..61 {
            let start = Instant::now();
            seat.tell(Message::Noop);
            let updated = Instant::now();
            let cache = std::mem::take(&mut seat.cache);
            let theme = seat.app.theme();
            let view = seat.app.view();
            let viewed = Instant::now();
            let mut ui = UserInterface::build(view, seat.size, cache, &mut seat.renderer);
            let built = Instant::now();
            let cursor = mouse::Cursor::Available(seat.cursor);
            let now = Event::Window(window::Event::RedrawRequested(built));
            let _ = ui.update(
                &[now],
                cursor,
                &mut seat.renderer,
                &mut NoClip,
                &mut Vec::new(),
            );
            let redrawn = Instant::now();
            let style = iced::advanced::renderer::Style {
                text_color: rustket_ui::tokens(&theme).text_primary,
            };
            ui.draw(&mut seat.renderer, &theme, &style, cursor);
            let drawn = Instant::now();
            seat.cache = ui.into_cache();
            for (part, d) in parts.iter_mut().zip([
                drawn - start,
                updated - start,
                viewed - updated,
                built - viewed,
                redrawn - built,
                drawn - redrawn,
            ]) {
                part.push(d);
            }
        }
        let [all, update, view, layout, redraw, draw] = parts.map(ms);
        println!(
            "{page:?}: pass {all:.2} ms = update {update:.2}, view {view:.2}, \
             diff and layout {layout:.2}, redraw event {redraw:.2}, draw {draw:.2}"
        );
    }
}

fn painted(side: u32, colour: [u8; 4]) -> Fetched {
    let pixels = colour.repeat((side * side) as usize);
    Fetched::Image(Loaded {
        handle: iced::widget::image::Handle::from_rgba(side, side, pixels),
        width: side,
        height: side,
    })
}

/// The message the changes below are made to, on every page.
const M: usize = 2;
const PICTURE: &str = "/file-upload/p1/picture.png";

/// When it was written: after all the others, and after any day the test runs
/// on. The time of such a message stands without a day.
const LATE: i64 = 4_000_000_000_000;

/// It mentions the user, has a hidden part and a picture, and is the newest.
fn rich(v: &mut Value) {
    v["ts"] = json!(LATE);
    v["msg"] = json!("@alice look at ||a hidden part|| of it");
    v["attachments"] = json!([{"type": "file", "title": "picture.png", "image_url": PICTURE,
        "image_type": "image/png", "image_dimensions": {"width": 60, "height": 60}}]);
}

type Change = Box<dyn FnOnce(&mut Seat)>;

/// Each thing a row reads, with the pages whose rows show it.
fn changes(page: Page) -> Vec<(&'static str, &'static [Page], Change)> {
    use Page::*;
    const MENTIONS: &[Page] = &[Unreads, Activity];
    const LATER: &[Page] = &[Later];
    fn case(
        what: &'static str,
        on: &'static [Page],
        f: impl FnOnce(&mut Seat) + 'static,
    ) -> (&'static str, &'static [Page], Change) {
        (what, on, Box::new(f))
    }
    const AHEAD: i64 = LATE + 100 * 86_400_000;
    let due = |at: i64| {
        move |s: &mut Seat| {
            let edit = LaterEdit::Due {
                rid: "r0".into(),
                mid: id(0, M),
                at_ms: Some(at),
            };
            let ws = s.workspace();
            let mut overlay = ws.later_overlay().clone();
            overlay
                .edit(ws.later_blob(), &edit, LATE, "device")
                .unwrap();
            ws.set_later_overlay(overlay);
        }
    };
    let remind = |at: i64| {
        move |s: &mut Seat| {
            let edit = ReminderEdit::Set {
                rid: "r0".into(),
                tmid: None,
                mid: id(0, M),
                at_ms: at,
            };
            let ws = s.workspace();
            let mut overlay = ws.reminder_overlay().clone();
            overlay
                .edit(ws.reminder_blob(), &edit, LATE, "device")
                .unwrap();
            ws.set_reminder_overlay(overlay);
        }
    };
    let words = |words: Value| {
        move |s: &mut Seat| {
            let me = json!({"_id": "A", "username": "alice",
                "settings": {"preferences": {"highlights": words}}});
            let me = Box::new(serde_json::from_value(me).unwrap());
            s.event(SessionEvent::MeChanged(me, std::time::Instant::now()));
        }
    };
    vec![
        case("face", &PAGES, |s| {
            s.image(&face("bob"), painted(36, [200, 30, 30, 255]));
        }),
        case("another face", &PAGES, |s| {
            s.image(&face("bob"), painted(36, [30, 160, 30, 255]));
        }),
        case("picture", &PAGES, |s| {
            let picture = painted(60, [20, 90, 200, 255]);
            s.image(&format!("{SERVER}{PICTURE}"), picture);
        }),
        case("hidden part shown", &PAGES, move |s| {
            s.body(page, RenderMsg::ToggleSpoiler(id(0, M), 0));
        }),
        case("clock", &PAGES, |s| s.app.config.ui.clock_24h ^= true),
        case("real names", &PAGES, |s| {
            s.app.config.ui.use_real_names = Some(true);
        }),
        // Without a new time of change: the name alone tells it.
        case("name", &PAGES, |s| {
            s.changed(M, 0, |v| {
                rich(v);
                v["u"]["name"] = json!("Robert");
            });
        }),
        case("edited", &PAGES, |s| {
            s.changed(M, 1, |v| {
                rich(v);
                v["msg"] = json!("@alice another text");
                v["editedAt"] = json!(LATE + STEP);
                v["editedBy"] = json!({"_id": "bob", "username": "bob"});
            });
        }),
        case("highlight word", &PAGES, words(json!(["another"]))),
        case("mention tint", MENTIONS, |s| {
            s.app.config.ui.indicator_scheme = IndicatorScheme::RocketChat;
            s.tell(Message::Noop);
            rustket::themes::apply_indicator_look(s.app.config.ui.indicator_scheme);
        }),
        case("theme", &PAGES, |s| s.app.config.ui.theme = Theme::Dark),
        case("language", &PAGES, |_| {
            rustket::i18n::apply(&Language::new("ru").unwrap());
        }),
        case("room name", &[Activity, Later], |s| {
            let mut sub = sub(0, 8);
            sub.name = "renamed".into();
            sub.fname = Some("renamed".into());
            sub.updated_at = Some(ts(T0 + 9_999 * STEP));
            s.event(SessionEvent::SubscriptionChanged {
                kind: ChangeKind::Updated,
                sub: Box::new(sub),
            });
        }),
        case("selected", LATER, |s| s.later(LaterMsg::Select(id(0, M)))),
        case("due", LATER, due(AHEAD)),
        case("overdue", LATER, due(T0)),
        case("reminder", LATER, remind(AHEAD)),
        case("another reminder", LATER, remind(AHEAD + 30 * 3_600_000)),
        case("flag", LATER, |s| {
            let edit = FlagEdit::Room {
                rid: "r0".into(),
                color: Some(FlagColor::ALL[1]),
            };
            let ws = s.workspace();
            let mut overlay = ws.flag_overlay().clone();
            overlay.edit(ws.flag_blob(), &edit, LATE, "device").unwrap();
            ws.set_flag_overlay(overlay);
        }),
        case("encrypted", &PAGES, |s| {
            s.changed(M, 2, |v| {
                v["ts"] = json!(LATE);
                v["t"] = json!("e2e");
                v["msg"] = json!("AAAA");
            });
        }),
        case("deleted", &PAGES, |s| {
            s.event(SessionEvent::MessageDeleted {
                rid: "r0".into(),
                id: id(0, M),
            });
        }),
    ]
}

/// Every change of what a row shows is seen in the kept row.
#[test]
fn a_kept_row_is_never_an_old_one() {
    let _alone = alone();
    let mut wrong = Vec::new();
    for page in PAGES {
        let mut seat = Seat::new(1, 8);
        seat.size = Size::new(900.0, 640.0);
        seat.changed(M, 0, rich);
        seat.open(page);
        if page == Page::Later {
            seat.later(LaterMsg::Tab(LaterTab::InProgress));
        }
        seat.frames(3);
        let (mut before, _) = seat.anew();
        for (what, on, change) in changes(page) {
            if !on.contains(&page) {
                continue;
            }
            let built = seat.rows(change).map(|(_, built)| built);
            let (now, same) = seat.anew();
            // Else the case would hold nothing.
            if now == before {
                wrong.push(format!("{page:?}: {what} is not shown"));
            }
            if !same {
                wrong.push(format!("{page:?}: {what} (built: {built:?})"));
            }
            before = now;
        }
        rust_i18n::set_locale("en");
    }
    rustket::themes::apply_indicator_look(IndicatorScheme::Rustket);
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A pass of the app builds what changed.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "needs debug_assertions: only then the rows are counted"
)]
fn only_changed_rows_are_built() {
    let _alone = alone();
    for (page, all) in [(Page::Unreads, 24), (Page::Activity, 3), (Page::Later, 6)] {
        let mut seat = Seat::new(3, 8);
        seat.open_room(8);
        seat.open(page);
        let (asked, built) = seat.rows(|s| s.tell(Message::Noop)).unwrap();
        assert_eq!((asked > 0, built), (true, 0), "{page:?}: nothing changed");
        // From the last room, which comes on top with it.
        let (_, built) = seat
            .rows(|s| {
                let mut v = raw(0, 8);
                v["msg"] = json!("@alice the newest");
                v["mentions"] = json!([{"_id": "A", "username": "alice"}]);
                v["starred"] = json!([{"_id": "A"}]);
                v["ts"] = json!(LATE);
                v["_updatedAt"] = v["ts"].clone();
                let lm = serde_json::from_value(v["ts"].clone()).unwrap();
                s.stream(parsed(v));
                s.event(SessionEvent::RoomChanged {
                    kind: ChangeKind::Updated,
                    room: Box::new(Room {
                        lm: Some(lm),
                        updated_at: Some(lm),
                        ..room(0, 8)
                    }),
                });
                if page == Page::Later {
                    s.later(LaterMsg::Tab(LaterTab::InProgress));
                }
            })
            .unwrap();
        let at = |seat: &mut Seat, text: &str| {
            let seen = seat.look();
            seen.iter()
                .position(|s| matches!(s, Seen::Text(t, _) if t.contains(text)))
        };
        let new = at(&mut seat, "the newest").unwrap();
        assert!(
            at(&mut seat, "look at 2x2").is_none_or(|old| new < old),
            "{page:?}: on top"
        );
        if page == Page::Later {
            // It is the only one in the tab of the open ones.
            assert_eq!(built, 1, "{page:?}: a new one");
            seat.later(LaterMsg::Tab(LaterTab::Archived));
            seat.frames(2);
        } else {
            assert_eq!(built, 1, "{page:?}: a new one on top");
        }
        let all = if page == Page::Later { all } else { all + 1 };
        let (_, built) = seat.rows(|s| s.app.config.ui.theme = Theme::Dark).unwrap();
        assert_eq!(built, all, "{page:?}: another theme");
        let (_, built) = seat.rows(|_| rust_i18n::set_locale("ru")).unwrap();
        assert_eq!(built, all, "{page:?}: another language");
        rust_i18n::set_locale("en");
    }
}

/// The text colours of a message follow the mode of the app in every main view,
/// a room being open or not.
#[test]
fn every_main_view_has_the_mode_of_the_app() {
    let _alone = alone();
    let mut seat = Seat::new(1, 8);
    let mut wrong = Vec::new();
    let views = [
        None,
        Some(sidebar::Message::Inbox(InboxKind::Unreads)),
        Some(sidebar::Message::Inbox(InboxKind::Activity)),
        Some(sidebar::Message::Later),
        Some(sidebar::Message::Drafts),
        Some(sidebar::Message::Search),
    ];
    for view in views {
        let name = format!("{view:?}");
        if let Some(m) = view {
            seat.tell(Message::Sidebar(seat.sid.clone(), m));
        }
        for (theme, mode, other) in [
            (Theme::Dark, Mode::Dark, Mode::Light),
            (Theme::Light, Mode::Light, Mode::Dark),
        ] {
            seat.app.config.ui.theme = theme;
            render::set_mode(other);
            drop(seat.app.view());
            if render::mode() != mode {
                wrong.push(format!("{name}: {theme:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The open room is not built under a page that covers it.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "needs debug_assertions: only then the rows are counted"
)]
fn a_covered_room_is_not_built() {
    let _alone = alone();
    let mut seat = Seat::new(2, 8);
    seat.open_room(8);
    let (asked, _) = seat.rows(|_| ()).unwrap();
    assert!(asked > 0, "the open room");
    // The room area alone, which no page asks for.
    let mut bare = Seat::new(2, 8);
    type Open = fn(&mut Seat);
    fn side(s: &mut Seat, m: sidebar::Message) {
        s.tell(Message::Sidebar(s.sid.clone(), m));
    }
    let pages: [(&str, Open); 7] = [
        ("Unreads", |s| {
            side(s, sidebar::Message::Inbox(InboxKind::Unreads))
        }),
        ("Activity", |s| {
            side(s, sidebar::Message::Inbox(InboxKind::Activity))
        }),
        ("Catch up", |s| {
            side(s, sidebar::Message::Inbox(InboxKind::Unreads));
            s.inbox(InMsg::StartCatchUp);
        }),
        ("Later", |s| s.open(Page::Later)),
        ("Drafts", |s| side(s, sidebar::Message::Drafts)),
        ("Search", |s| side(s, sidebar::Message::Search)),
        ("Contact center", |s| {
            let server = s.app.servers.get_mut(&s.sid).unwrap();
            server.main_view = None;
            server.omni.open_contact_center();
        }),
    ];
    for (name, open) in pages {
        let asked = [&mut seat, &mut bare].map(|s| {
            open(s);
            s.frames(2);
            s.rows(|_| ()).unwrap().0
        });
        assert_eq!(asked[0], asked[1], "{name}: with a room and without");
        let own = ["Unreads", "Activity", "Catch up", "Later"].contains(&name);
        assert_eq!(asked[1] > 0, own, "{name}: its own rows");
    }
}

/// Where the keyboard focus is among the pages' rows: what names the row, and
/// which of the row's focusable widgets has it.
type Place = Option<(String, usize)>;

/// The row and its focus: the texts that name rows, as `names` tells.
struct Focused {
    names: fn(&str) -> Option<String>,
    row: Option<String>,
    seen: usize,
    at: Vec<(Option<String>, usize)>,
}

impl Operation for Focused {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
    fn text(&mut self, _id: Option<&Id>, bounds: Rectangle, text: &str) {
        if bounds.x > SIDEBAR
            && let Some(name) = (self.names)(text)
        {
            self.row = Some(name);
            self.seen = 0;
        }
    }
    fn focusable(&mut self, _id: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
        if state.is_focused() {
            self.at.push((self.row.clone(), self.seen));
        }
        self.seen += 1;
    }
}

/// The pages begin to the right of it.
const SIDEBAR: f32 = 200.0;

/// A room by its name, a message by its number ("3x5").
fn room_name(text: &str) -> Option<String> {
    text.starts_with("room").then(|| text.to_owned())
}

fn message_name(text: &str) -> Option<String> {
    let at = text.find('x').filter(|at| *at > 0)?;
    let name = text.get(at - 1..at + 2)?;
    let digit = |i: usize| name.as_bytes()[i].is_ascii_digit();
    (digit(0) && digit(2)).then(|| name.to_owned())
}

fn enter() -> Event {
    use iced::keyboard::{Event as Press, Key, Location, Modifiers, key};
    let key = Key::Named(key::Named::Enter);
    Event::Keyboard(Press::KeyPressed {
        modified_key: key.clone(),
        key,
        physical_key: key::Physical::Code(key::Code::Enter),
        location: Location::Standard,
        modifiers: Modifiers::empty(),
        text: None,
        repeat: false,
    })
}

impl Seat {
    /// The Tab key.
    fn tab(&mut self) {
        let task = {
            let _guard = self._rt.enter();
            self.app.update(Message::FocusNext(true))
        };
        self.operate(task);
    }

    fn operate(&mut self, task: iced::Task<Message>) {
        use iced::futures::{FutureExt as _, StreamExt as _};
        let rt = self._rt.handle().clone();
        let _guard = rt.enter();
        let Some(mut stream) = iced_runtime::task::into_stream(task) else {
            return;
        };
        while let Some(Some(action)) = stream.next().now_or_never() {
            let iced_runtime::Action::Widget(op) = action else {
                continue;
            };
            let mut op = Some(op);
            while let Some(mut now) = op.take() {
                self.with(|ui, renderer| ui.operate(renderer, now.as_mut()));
                if let Outcome::Chain(next) = now.finish() {
                    op = Some(next);
                }
            }
        }
        self.frames(1);
    }

    /// Where the focus is; `None` when it is not on a widget of a row.
    fn focus(&mut self, names: fn(&str) -> Option<String>) -> Place {
        let mut op = Focused {
            names,
            row: None,
            seen: 0,
            at: Vec::new(),
        };
        self.with(|ui, renderer| ui.operate(renderer, &mut op));
        assert!(op.at.len() < 2, "one focus: {:?}", op.at);
        let (row, at) = op.at.pop()?;
        Some((row?, at))
    }

    /// Tab until the focus is there.
    fn tab_to(&mut self, names: fn(&str) -> Option<String>, row: &str, at: usize) {
        let want = Some((row.to_owned(), at));
        for _ in 0..300 {
            self.tab();
            if self.focus(names) == want {
                return;
            }
        }
        panic!("no Tab leads to {want:?}");
    }

    /// Enter, and what it said.
    fn enter(&mut self) -> Vec<Message> {
        self.said.clear();
        self.send(&[enter()]);
        self.frames(1);
        std::mem::take(&mut self.said)
    }

    /// Enter skips this room.
    fn skips(&mut self, room: &str) {
        let said = self.enter();
        assert!(
            matches!(&said[..], [Message::Inbox(_, _, InMsg::Skip(rid))] if rid == room),
            "{room}: {said:?}"
        );
    }
}

fn place(row: &str, at: usize) -> Place {
    Some((row.to_owned(), at))
}

/// The room `r{room}` was read by somebody else.
fn read(seat: &mut Seat, room: usize) {
    let mut sub = sub(room, 0);
    sub.ls = Some(ts(T0 + 8_000 * STEP));
    sub.updated_at = Some(ts(T0 + 8_000 * STEP));
    seat.event(SessionEvent::SubscriptionChanged {
        kind: ChangeKind::Updated,
        sub: Box::new(sub),
    });
    seat.frames(2);
}

/// Without a connection "Skip" is the first button of a room and "Open" the
/// second; the newest room is on top.
#[test]
fn skipping_goes_on_with_the_next_room() {
    let _alone = alone();
    let mut seat = Seat::new(4, 3);
    seat.open(Page::Unreads);
    seat.tab_to(room_name, "room3", 0);
    seat.skips("r3");
    assert_eq!(seat.focus(room_name), place("room2", 0));
    seat.skips("r2");
    assert_eq!(seat.focus(room_name), place("room1", 0));
    // After the last room the one before it.
    seat.tab_to(room_name, "room0", 0);
    seat.skips("r0");
    assert_eq!(seat.focus(room_name), place("room1", 0));
    seat.skips("r1");
    assert_eq!(seat.focus(room_name), None);
}

/// After the last of long rooms the one before it stands with its head over the
/// visible part: Enter does nothing to a room nobody sees.
#[test]
fn a_room_out_of_sight_does_not_get_the_focus() {
    let _alone = alone();
    let mut seat = Seat::new(4, 12);
    seat.open(Page::Unreads);
    seat.tab_to(room_name, "room0", 0);
    seat.skips("r0");
    assert_eq!(seat.focus(room_name), None);
    let said = seat.enter();
    assert!(said.is_empty(), "{said:?}");
}

#[test]
fn reopening_goes_on_with_the_next_message() {
    let _alone = alone();
    let mut seat = Seat::new(3, 3);
    seat.open(Page::Later);
    // The newest is on top: 2x2, 2x1, 1x2, 1x1, 0x2, 0x1. "Open" comes first,
    // then "Reopen".
    seat.tab_to(message_name, "2x2", 1);
    let reopens = |seat: &mut Seat, room: usize, i: usize| {
        let said = seat.enter();
        let want = id(room, i);
        assert!(
            matches!(&said[..], [Message::Later(_, _, LaterMsg::SetStatus(mid, _))] if *mid == want),
            "{want}: {said:?}"
        );
    };
    reopens(&mut seat, 2, 2);
    assert_eq!(seat.focus(message_name), place("2x1", 1));
    reopens(&mut seat, 2, 1);
    assert_eq!(seat.focus(message_name), place("1x2", 1));
    // The star goes elsewhere, and the row with it.
    let mut v = raw(1, 2);
    v["_updatedAt"] = json!(T0 + 9_000 * STEP);
    v["starred"] = json!([]);
    seat.stream(parsed(v));
    seat.frames(2);
    assert_eq!(seat.focus(message_name), place("1x1", 1));
    // After the last message the one before it.
    seat.tab_to(message_name, "0x1", 1);
    reopens(&mut seat, 0, 1);
    assert_eq!(seat.focus(message_name), place("0x2", 1));
}

/// A row that only moves has its focus still.
#[test]
fn a_new_message_on_top_leaves_the_focus_where_it_is() {
    let _alone = alone();
    let mut seat = Seat::new(4, 3);
    seat.open(Page::Unreads);
    seat.tab_to(room_name, "room2", 0);
    let mut v = raw(0, 3);
    v["ts"] = json!(LATE);
    v["_updatedAt"] = v["ts"].clone();
    seat.stream(parsed(v));
    let mut top = room(0, 3);
    top.lm = Some(ts(LATE));
    top.updated_at = Some(ts(LATE));
    seat.event(SessionEvent::RoomChanged {
        kind: ChangeKind::Updated,
        room: Box::new(top),
    });
    seat.frames(2);
    let rooms: Vec<String> = seat
        .look()
        .into_iter()
        .filter_map(|seen| match seen {
            Seen::Text(text, at) if at.x > SIDEBAR => room_name(&text),
            _ => None,
        })
        .collect();
    assert_eq!(rooms, ["room0", "room3", "room2", "room1"]);
    assert_eq!(seat.focus(room_name), place("room2", 0));
    seat.skips("r2");
    assert_eq!(seat.focus(room_name), place("room1", 0));
}

/// A row that leaves without the focus changes nothing, wherever that is.
#[test]
fn a_room_read_elsewhere_leaves_the_focus_where_it_is() {
    let _alone = alone();
    let mut seat = Seat::new(4, 3);
    seat.open(Page::Unreads);
    let search = |seat: &mut Seat| {
        let mut op = FieldFocus(0);
        seat.with(|ui, renderer| ui.operate(renderer, &mut op));
        op.0
    };
    // In a field beside the page.
    let field = iced::advanced::widget::operate(
        iced::advanced::widget::operation::focusable::focus(Id::new(FIELD)),
    );
    seat.operate(field);
    assert_eq!(search(&mut seat), 1, "the field has the focus");
    read(&mut seat, 3);
    assert_eq!(search(&mut seat), 1, "the field keeps the focus");
    assert_eq!(seat.focus(room_name), None);
    // On another row.
    seat.tab_to(room_name, "room1", 1);
    read(&mut seat, 2);
    assert_eq!(seat.focus(room_name), place("room1", 1));
    // Nowhere.
    let nowhere =
        iced::advanced::widget::operate(iced::advanced::widget::operation::focusable::unfocus());
    seat.operate(nowhere);
    read(&mut seat, 1);
    assert_eq!(seat.focus(room_name), None);
    let rooms = seat.look();
    let has = |name: &str| {
        rooms
            .iter()
            .any(|s| matches!(s, Seen::Text(t, at) if t == name && at.x > SIDEBAR))
    };
    assert!(has("room0") && !has("room1") && !has("room2") && !has("room3"));
}

/// Whether the field [`FIELD`] has the focus.
struct FieldFocus(usize);

const FIELD: &str = "sidebar-search";

impl Operation for FieldFocus {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
    fn focusable(&mut self, id: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
        if id == Some(&Id::new(FIELD)) && state.is_focused() {
            self.0 += 1;
        }
    }
}

impl Seat {
    /// A click of the mouse into the search field of the sidebar.
    fn click_search(&mut self) {
        let mut op = FieldAt(None);
        self.with(|ui, renderer| ui.operate(renderer, &mut op));
        self.click(op.0.expect("the field").center());
    }

    fn click(&mut self, at: Point) {
        self.cursor = at;
        let left = mouse::Button::Left;
        self.send(&[
            Event::Mouse(mouse::Event::CursorMoved { position: at }),
            Event::Mouse(mouse::Event::ButtonPressed(left)),
        ]);
        self.send(&[Event::Mouse(mouse::Event::ButtonReleased(left))]);
    }

    /// How many widgets have the focus, the field [`FIELD`] among them.
    fn focused(&mut self) -> (usize, bool) {
        let (mut all, mut field) = (AllFocused(0), FieldFocus(0));
        self.with(|ui, renderer| {
            ui.operate(renderer, &mut all);
            ui.operate(renderer, &mut field);
        });
        (all.0, field.0 == 1)
    }
}

/// A click beside the room that puts the focus nowhere else leaves it in the
/// composer; the search takes it.
#[test]
fn typing_goes_on_after_a_click_beside_the_room() {
    use iced::keyboard::{Event as Press, Key, Location, Modifiers, key};
    let _alone = alone();
    let mut seat = Seat::new(3, 3);
    seat.open_room(3);
    seat.frames(3);
    let composer = rustket::focus::composer_id("r0", None);
    seat.operate(iced::advanced::widget::operate(
        iced::advanced::widget::operation::focusable::focus(composer),
    ));
    let types = |seat: &mut Seat, c: &'static str| {
        let key = Key::Character(c.into());
        seat.send(&[Event::Keyboard(Press::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key: key::Physical::Unidentified(key::NativeCode::Unidentified),
            location: Location::Standard,
            modifiers: Modifiers::empty(),
            text: Some(c.into()),
            repeat: false,
        })]);
        seat.app.servers[&seat.sid].rooms["r0"].composer.text()
    };
    assert_eq!(types(&mut seat, "a").trim_end(), "a");
    // The title of the window, and the head of a section.
    let look = seat.look();
    let place = |of: &dyn Fn(&str, Rectangle) -> bool| {
        look.iter().find_map(|seen| match seen {
            Seen::Text(text, at) if of(text, *at) => Some(at.center()),
            _ => None,
        })
    };
    let title = place(&|text, at| text.starts_with("Rustket") && at.y < 40.0).unwrap();
    let section = place(&|text, at| text == "CHANNELS" && at.x < SIDEBAR).unwrap();
    seat.click(title);
    assert_eq!(
        types(&mut seat, "b").trim_end(),
        "ab",
        "after the title bar"
    );
    seat.click(section);
    assert_eq!(types(&mut seat, "c").trim_end(), "abc", "after a section");
    seat.click_search();
    assert_eq!(seat.focused(), (1, true));
    assert_eq!(types(&mut seat, "d").trim_end(), "abc", "in the search");
}

struct FieldAt(Option<Rectangle>);

impl Operation for FieldAt {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
    fn focusable(&mut self, id: Option<&Id>, bounds: Rectangle, _: &mut dyn Focusable) {
        if id == Some(&Id::new(FIELD)) {
            self.0 = Some(bounds);
        }
    }
}

struct AllFocused(usize);

impl Operation for AllFocused {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }
    fn focusable(&mut self, _: Option<&Id>, _: Rectangle, state: &mut dyn Focusable) {
        self.0 += usize::from(state.is_focused());
    }
}

/// A click into the field beside the page takes the focus off the page.
#[test]
fn a_click_into_the_search_takes_the_focus_along() {
    let _alone = alone();
    let mut seat = Seat::new(3, 3);
    let check = |seat: &mut Seat, what: &str| {
        assert_eq!(seat.focused(), (1, false), "{what}: on the page");
        seat.click_search();
        assert_eq!(seat.focused(), (1, true), "{what}: in the field");
        // Enter is the field's alone.
        let said = seat.enter();
        let of_page = |m: &Message| matches!(m, Message::Inbox(..) | Message::Later(..));
        assert!(!said.iter().any(of_page), "{what}: {said:?}");
    };
    seat.open(Page::Unreads);
    seat.tab_to(room_name, "room1", 0);
    check(&mut seat, "All unreads");
    seat.open(Page::Activity);
    seat.tab_to(message_name, "1x2", 0);
    check(&mut seat, "Activity");
    seat.open(Page::Later);
    seat.tab_to(message_name, "1x2", 0);
    check(&mut seat, "Later");
    seat.open_room(3);
    seat.frames(3);
    seat.tab_to(message_name, "0x2", 0);
    check(&mut seat, "a room");
}

/// Offline "Skip" and "Open room" are the buttons of a room's head. Its badge
/// stands before them.
#[test]
fn a_badge_leaves_the_focus_on_its_button() {
    let _alone = alone();
    for scheme in [IndicatorScheme::RocketChat, IndicatorScheme::Rustket] {
        let mut seat = Seat::new(3, 3);
        seat.app.config.ui.indicator_scheme = scheme;
        let count = |seat: &mut Seat, unread: u64, at: i64| {
            let mut sub = sub(1, unread);
            sub.alert = true;
            sub.updated_at = Some(ts(T0 + at));
            seat.event(SessionEvent::SubscriptionChanged {
                kind: ChangeKind::Updated,
                sub: Box::new(sub),
            });
            seat.frames(2);
        };
        count(&mut seat, 0, 1);
        seat.open(Page::Unreads);
        seat.tab_to(room_name, "room1", 0);
        let look = seat.look();
        count(&mut seat, 7, 2);
        assert_ne!(seat.look(), look, "the badge is there");
        assert_eq!(seat.focus(room_name), place("room1", 0), "{scheme:?}");
        count(&mut seat, 0, 3);
        assert_eq!(seat.focus(room_name), place("room1", 0), "{scheme:?}");
        count(&mut seat, 7, 4);
        seat.skips("r1");
    }
}

/// An edit of a session, which there is none of here.
fn edit_reminder(seat: &mut Seat, edit: ReminderEdit, now: i64) {
    let ws = seat.workspace();
    let mut overlay = ws.reminder_overlay().clone();
    overlay
        .edit(ws.reminder_blob(), &edit, now, "device")
        .unwrap();
    ws.set_reminder_overlay(overlay);
    seat.tell(Message::Noop);
    seat.frames(2);
}

/// After "Remove reminder" the button beside it stands in its place: a second
/// Enter does not press it, but asks for the time of another one.
#[test]
fn a_reminder_removed_twice_keeps_the_star() {
    let _alone = alone();
    let mut seat = Seat::new(2, 3);
    seat.open(Page::Later);
    seat.event(SessionEvent::Connection(
        rocketchat::session::ConnectionState::Connected,
    ));
    let (rid, mid) = ("r1".into(), id(1, 2));
    let set = ReminderEdit::Set {
        rid,
        tmid: None,
        mid,
        at_ms: LATE,
    };
    edit_reminder(&mut seat, set, T0);
    // "Open", "Reopen", "Due date", "Change reminder", "Remove reminder".
    seat.tab_to(message_name, "1x2", 4);
    let said = seat.enter();
    assert!(
        matches!(&said[..], [Message::Later(_, _, LaterMsg::RemoveReminder(mid))] if *mid == id(1, 2)),
        "{said:?}"
    );
    edit_reminder(&mut seat, ReminderEdit::Clear { mid: id(1, 2) }, T0 + 1);
    assert_eq!(seat.focus(message_name), place("1x2", 3), "\"Remind me\"");
    let said = seat.enter();
    assert!(
        matches!(&said[..], [Message::Later(_, _, LaterMsg::Remind(mid))] if *mid == id(1, 2)),
        "{said:?}"
    );
}

/// In "Reminders" the row leaves with its reminder: a second Enter asks for the
/// time of the next one and does not remove it too.
#[test]
fn a_reminder_removed_twice_keeps_the_next_one() {
    let _alone = alone();
    let mut seat = Seat::new(3, 3);
    seat.open(Page::Later);
    for r in 0..3 {
        let set = ReminderEdit::Set {
            rid: format!("r{r}"),
            tmid: None,
            mid: id(r, 2),
            at_ms: LATE + r as i64,
        };
        edit_reminder(&mut seat, set, T0 + r as i64);
    }
    seat.later(LaterMsg::Tab(LaterTab::Reminders));
    seat.frames(2);
    // "Open", "Snooze 1 hour", "Change reminder", "Remove reminder". The last
    // row hands the focus on to the one before it.
    for (row, next) in [(1, 2), (2, 0)] {
        seat.tab_to(message_name, &format!("{row}x2"), 3);
        let said = seat.enter();
        assert!(
            matches!(&said[..], [Message::Later(_, _, LaterMsg::RemoveReminder(mid))] if *mid == id(row, 2)),
            "{said:?}"
        );
        let clear = ReminderEdit::Clear { mid: id(row, 2) };
        edit_reminder(&mut seat, clear, T0 + 10 + row as i64);
        let said = seat.enter();
        assert!(
            matches!(&said[..], [Message::Later(_, _, LaterMsg::Remind(mid))] if *mid == id(next, 2)),
            "{said:?}"
        );
        seat.later(LaterMsg::CloseDialog);
        seat.frames(2);
    }
}

/// Three messages wait, the first to go "0x1".
fn waiting(seat: &mut Seat, at: i64) -> Vec<String> {
    let ids = (0..3).map(|i| {
        let mut m = parsed(raw(0, 0));
        m.id = format!("waits{i}");
        m.msg = format!("say 0x{i}");
        m.md = None;
        seat.workspace().schedule_message(m.clone(), at + i * 1_000);
        m.id
    });
    ids.collect()
}

/// Buttons: "Send now", "Reschedule", … A second Enter opens the time of the
/// next message at most.
#[test]
fn sending_now_twice_sends_one_message() {
    use rustket::drafts::Msg as DraftsMsg;
    let _alone = alone();
    let mut seat = Seat::new(1, 3);
    let ids = waiting(&mut seat, LATE);
    seat.tell(Message::Sidebar(seat.sid.clone(), sidebar::Message::Drafts));
    seat.frames(3);
    seat.tab_to(message_name, "0x0", 0);
    let said = seat.enter();
    assert!(
        matches!(&said[..], [Message::Drafts(_, _, DraftsMsg::SendNow(id))] if *id == ids[0]),
        "{said:?}"
    );
    seat.frames(1);
    assert_eq!(seat.focus(message_name), place("0x1", 1));
    let said = seat.enter();
    assert!(
        matches!(&said[..], [Message::Drafts(_, _, DraftsMsg::Reschedule(id))] if *id == ids[1]),
        "{said:?}"
    );
}

/// "Delete" of a message that goes out meanwhile is not that of the next one.
#[test]
fn a_message_that_went_hands_on_no_delete() {
    let _alone = alone();
    let mut seat = Seat::new(1, 3);
    let ids = waiting(&mut seat, LATE);
    seat.tell(Message::Sidebar(seat.sid.clone(), sidebar::Message::Drafts));
    seat.frames(3);
    seat.tab_to(message_name, "0x0", 3);
    seat.workspace().remove_scheduled(&ids[0]).unwrap();
    seat.tell(Message::Noop);
    seat.frames(1);
    assert_eq!(seat.focus(message_name), place("0x1", 1));
}

/// The same in the dialog of the messages whose time has passed, where "Delete"
/// does not ask either.
#[test]
fn a_missed_message_goes_alone() {
    use rustket::drafts::missed::MissedMsg;
    let _alone = alone();
    for button in [0, 2] {
        let mut seat = Seat::new(1, 3);
        let ids = waiting(&mut seat, T0);
        seat.tell(Message::Noop);
        seat.frames(3);
        seat.tab_to(message_name, "0x0", button);
        let said = seat.enter();
        assert!(
            matches!(&said[..], [Message::Missed(MissedMsg::SendNow(_, id) | MissedMsg::Delete(_, id))]
                if *id == ids[0]),
            "{said:?}"
        );
        seat.frames(1);
        assert_eq!(seat.focus(message_name), place("0x1", 1));
        let said = seat.enter();
        assert!(
            matches!(&said[..], [Message::Missed(MissedMsg::Reschedule(_, id))] if *id == ids[1]),
            "{said:?}"
        );
    }
}

/// "Delete all" asks: a second Enter does not answer.
#[test]
fn deleting_all_missed_messages_takes_an_answer() {
    use rustket::drafts::missed::MissedMsg;
    let _alone = alone();
    let mut seat = Seat::new(1, 3);
    waiting(&mut seat, T0);
    seat.tell(Message::Noop);
    seat.frames(3);
    // Behind the last row's buttons: "Decide later", "Delete all", "Send all".
    seat.tab_to(message_name, "0x2", 2);
    seat.tab();
    seat.tab();
    let said = seat.enter();
    assert!(
        matches!(said[..], [Message::Missed(MissedMsg::DeleteAll)]),
        "{said:?}"
    );
    seat.frames(1);
    let said = seat.enter();
    assert!(said.is_empty(), "{said:?}");
    assert_eq!(seat.workspace().scheduled().missed().len(), 3);
}
