//! An opened room shows its saved messages before the server's page
//! (`rustket::cache`), and nothing is read from them.

use iced::advanced::renderer::Headless as _;
use iced::advanced::widget::Operation;
use iced::advanced::widget::operation::Outcome;
use iced::{Event, Point, Rectangle, Size, mouse, window};
use iced_runtime::user_interface::{Cache, UserInterface};
use rocketchat::models::{Message as RcMessage, Setting, UserRef};
use rocketchat::session::ConnectionState as Conn;
use rustket::cache::Msg as CacheMsg;
use rustket::room::Message as InRoom;
use rustket::room::panel::Kind;
use rustket::room::timeline::Message as Tl;
use rustket_core::cache::{Batch, CacheDb, CacheHandle, CachedTimeline, TimelineKey, server_dir};
use rustket_core::timeline::Timeline;

use super::mock_rc::{Reply, Request};
use super::*;

const READ: &str = "/api/v1/subscriptions.read";
const READ_THREAD: &str = "/api/v1/chat.readThread";
const REPLIES: &str = "/api/v1/chat.getThreadMessages";
const T0: i64 = 1_700_000_000_000;

fn at(s: i64) -> Option<RcDate> {
    RcDate::from_millis(T0 + s * 1000)
}

fn saved(id: &str, s: i64, tmid: Option<&str>) -> RcMessage {
    RcMessage {
        id: id.into(),
        rid: "r2".into(),
        msg: format!("saved {id}"),
        ts: at(s),
        updated_at: at(s),
        tmid: tmid.map(str::to_owned),
        u: UserRef {
            id: "u2".into(),
            username: Some("bob".into()),
            name: None,
        },
        ..Default::default()
    }
}

/// `m` as the server sends it, with `text`, changed at `s`.
fn sent(m: &RcMessage, text: &str, s: i64) -> serde_json::Value {
    let mut v = serde_json::json!({
        "_id": m.id, "rid": m.rid, "msg": text,
        "ts": m.ts.unwrap().to_iso(), "_updatedAt": at(s).unwrap().to_iso(),
        "u": {"_id": "u2", "username": "bob"},
    });
    if let Some(t) = &m.tmid {
        v["tmid"] = serde_json::json!(t);
    }
    v
}

/// Rooms "r1" and "r2"; in "r2" two messages are unread since second 5, and
/// its thread "a" as well. `receipts`: read receipts are on.
fn data(receipts: bool) -> InitialData {
    let mut data = initial();
    let mut sub = data.subscriptions[0].clone();
    (sub.id, sub.rid, sub.name) = ("s-r2".into(), "r2".into(), "r2".into());
    (sub.unread, sub.alert, sub.ls) = (2, true, at(5));
    sub.tunread = Some(vec!["a".into()]);
    data.subscriptions.push(sub);
    let mut room = data.rooms[0].clone();
    (room.id, room.name, room.lm) = ("r2".into(), Some("r2".into()), at(20));
    data.rooms.push(room);
    if receipts {
        data.settings.get_or_insert_default().push(Setting {
            id: "Message_Read_Receipt_Enabled".into(),
            value: serde_json::json!(true),
            ..Default::default()
        });
    }
    data
}

/// The saved rows of "r2": "a" and "b" are read, "c" (second 10) is not.
fn rows_saved() -> Vec<RcMessage> {
    vec![
        saved("a", 1, None),
        saved("b", 2, None),
        saved("c", 10, None),
    ]
}

/// The app live and connected, with `rows` of "r2" and `replies` of its thread
/// "a" on the disk.
async fn rig(
    mock: MockRc,
    data: InitialData,
    rows: Vec<RcMessage>,
    replies: Vec<RcMessage>,
) -> Rig {
    let (mut rig, ready) = Rig::open_with(mock, data, |dir, sid| {
        let base = dir.join("offline");
        let (mut db, _) = CacheDb::open(&server_dir(&base, sid), UID).unwrap();
        let of = |key, parent, messages| CachedTimeline {
            key,
            parent,
            messages,
        };
        let head = rows.iter().find(|m| m.id == "a").cloned();
        db.write(Batch {
            timelines: vec![
                of(TimelineKey::room("r2"), None, rows),
                of(TimelineKey::thread("r2", "a"), head, replies),
            ],
            ..Default::default()
        })
        .unwrap();
        Some(base)
    })
    .await;
    let sid = rig.sid.clone();
    let dir = server_dir(&rig._dir.path().join("offline"), &sid);
    let opened = CacheHandle::open(dir, UID.into(), None).await;
    let opened = opened.map_err(|e| e.to_string());
    rig.update(Message::Cache(CacheMsg::Opened(
        sid.clone(),
        UID.into(),
        Box::new(opened),
    )));
    rig.update(ready);
    rig.tell(SessionEvent::Connection(
        rocketchat::session::ConnectionState::Connected,
    ));
    rig.update(Message::WindowFocused(true));
    assert!(rig.app.servers[&sid].cache.is_open());
    rig
}

fn open_room(rig: &mut Rig, rid: &str) {
    let m = Message::Sidebar(rig.sid.clone(), sidebar::Message::Open(rid.into()));
    rig.update(m);
}

fn room(rig: &mut Rig, m: InRoom) {
    let m = Message::Room(rig.sid.clone(), rig.generation(), "r2".into(), m);
    rig.update(m);
}

fn timeline<'a>(app: &'a App, sid: &ServerId) -> &'a Timeline {
    app.servers[sid].workspace.timeline("r2").unwrap()
}

fn ids(t: &Timeline) -> Vec<&str> {
    t.messages().map(|m| m.id.as_str()).collect()
}

/// The first unread row "c" is on the screen, as its sensor says.
fn sees(rig: &mut Rig, mid: &str) {
    let server = &rig.app.servers[&rig.sid];
    let built = server.rooms["r2"].timeline.generation();
    room(rig, InRoom::Timeline(Tl::UnreadShown(mid.into(), built)));
}

fn history(gate: &Gate, messages: Vec<serde_json::Value>) -> impl Fn(&Request) -> Reply + use<> {
    let gate = gate.clone();
    move |r| {
        let mine = r.query_param("roomId").as_deref() == Some("r2");
        let messages = if mine { messages.clone() } else { Vec::new() };
        let page = serde_json::json!({"messages": messages, "success": true});
        let reply = Reply::json(200, page);
        if mine { reply.held(&gate) } else { reply }
    }
}

/// Runs what is ready, for a while in which nothing must happen.
async fn a_while(rig: &mut Rig) {
    let run = async {
        loop {
            let m = rig.answers.1.recv().await.unwrap();
            rig.update(m);
        }
    };
    let _: Result<(), _> = tokio::time::timeout(Duration::from_millis(250), run).await;
}

/// The saved rows of a room come before its page; whatever the user does,
/// nothing is read until the page is there. Then a deleted row is gone, an
/// edited one is new, and the room is read once its first unread message was
/// seen, by the way asked for.
async fn nothing_is_read_before_the_page(receipts: bool, on_open: bool, escape: bool) {
    let case = format!("receipts {receipts}, on open {on_open}, escape {escape}");
    let mock = MockRc::start();
    let gate = Gate::new();
    let rows = rows_saved();
    let new = saved("d", 20, None);
    let page = vec![
        sent(&new, "new", 20),
        sent(&rows[2], "saved c", 10),
        sent(&rows[0], "edited", 30),
    ];
    mock.route_fn("GET", HISTORY, history(&gate, page));
    let mut rig = rig(mock, data(receipts), rows, Vec::new()).await;
    let sid = rig.sid.clone();
    // Read "on open" is asked for at the opening, before any row: here the
    // window has no focus then.
    rig.app.config.ui.mark_read_on_open = on_open;
    rig.update(Message::WindowFocused(false));
    open_room(&mut rig, "r2");
    rig.until("the saved rows", |app| timeline(app, &sid).shows_cached())
        .await;
    rig.update(Message::WindowFocused(true));
    let t = timeline(&rig.app, &sid);
    assert_eq!(ids(t), ["a", "b", "c"], "{case}");
    assert!(!t.pagination.loaded, "{case}");
    sees(&mut rig, "c");
    room(&mut rig, InRoom::Timeline(Tl::JumpToLatest));
    room(&mut rig, InRoom::JumpToFirstUnread);
    if escape {
        rig.update(Message::Escape);
    }
    rig.update(Message::WindowFocused(false));
    rig.update(Message::WindowFocused(true));
    a_while(&mut rig).await;
    let server = &rig.app.servers[&sid];
    let view = &server.rooms["r2"];
    assert!(!view.readable(&server.workspace), "{case}");
    assert_eq!(view.unread_bar_count(&server.workspace), None, "{case}");
    assert_eq!(view.timeline.selected(), None, "{case}: jumped");
    assert_eq!(rig.mock.requests_to("POST", READ).len(), 0, "{case}");
    let unread = server.workspace.subscription("r2").unwrap().unread;
    assert_eq!(unread, 2, "{case}");

    gate.open();
    rig.until("the page", |app| timeline(app, &sid).pagination.loaded)
        .await;
    let t = timeline(&rig.app, &sid);
    assert_eq!(ids(t), ["a", "c", "d"], "{case}");
    assert_eq!(t.get("a").unwrap().message.msg, "edited", "{case}");
    assert!(!t.has_seeded(), "{case}");
    a_while(&mut rig).await;
    let reads = rig.mock.requests_to("POST", READ).len();
    assert_eq!(reads, usize::from(on_open || escape), "{case}: at the page");
    if !on_open {
        let selected = rig.app.servers[&sid].rooms["r2"].timeline.selected();
        assert_eq!(selected, Some("c"), "{case}: the jump asked for");
    }
    if reads == 0 {
        room(&mut rig, InRoom::Timeline(Tl::JumpToLatest));
        sees(&mut rig, "c");
        a_while(&mut rig).await;
        assert_eq!(rig.mock.requests_to("POST", READ).len(), 1, "{case}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_room_is_not_read_from_saved_rows() {
    for receipts in [false, true] {
        for (on_open, escape) in [(false, false), (true, false), (false, true)] {
            nothing_is_read_before_the_page(receipts, on_open, escape).await;
        }
    }
}

/// The same for a thread beside the room, whose page is there.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_thread_is_not_read_from_saved_replies() {
    for receipts in [false, true] {
        let mock = MockRc::start();
        let (gate, open) = (Gate::new(), Gate::new());
        open.open();
        let rows = rows_saved();
        let page = rows.iter().rev().map(|m| sent(m, &m.msg, 10)).collect();
        mock.route_fn("GET", HISTORY, history(&open, page));
        let replies = vec![saved("x", 11, Some("a")), saved("y", 12, Some("a"))];
        let newest = sent(&saved("z", 13, Some("a")), "new", 13);
        let page = serde_json::json!({
            "messages": [newest, sent(&replies[0], "saved x", 11)],
            "count": 2, "offset": 0, "total": 2, "success": true,
        });
        let held = gate.clone();
        mock.route_fn("GET", REPLIES, move |_| {
            Reply::json(200, page.clone()).held(&held)
        });
        let mut rig = rig(mock, data(receipts), rows, replies).await;
        let sid = rig.sid.clone();
        open_room(&mut rig, "r2");
        rig.until("the room", |app| timeline(app, &sid).pagination.loaded)
            .await;
        let thread = Kind::Thread("a".into());
        room(
            &mut rig,
            InRoom::Panel(rustket::room::panel::Message::Open(thread)),
        );
        // The panel's first load, which its subscription asks for by number.
        for g in 0..10 {
            let load = rustket::room::panel::Message::Activate(g);
            room(&mut rig, InRoom::Panel(load));
        }
        let replies = |app: &App| {
            let t = app.servers[&sid].workspace.thread("a");
            t.map(|t| (ids(t).join(" "), t.has_seeded()))
        };
        rig.until("the saved replies", |app| {
            replies(app) == Some(("x y".into(), true))
        })
        .await;
        rig.update(Message::WindowFocused(false));
        rig.update(Message::WindowFocused(true));
        a_while(&mut rig).await;
        assert_eq!(rig.mock.requests_to("POST", READ_THREAD).len(), 0);
        gate.open();
        rig.until("the replies", |app| {
            replies(app) == Some(("x z".into(), false))
        })
        .await;
        a_while(&mut rig).await;
        // Twice while the server does not say that it is read.
        assert_ne!(rig.mock.requests_to("POST", READ_THREAD).len(), 0);
    }
}

/// A page that fails leaves the saved rows and says so; the room is not read,
/// a "Mark as read" from before is forgotten, and the page is asked again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_page_leaves_the_saved_rows() {
    let mock = MockRc::start();
    let (first, open) = (Gate::new(), Gate::new());
    open.open();
    let held = first.clone();
    mock.route_fn("GET", HISTORY, move |_| {
        Reply::json(500, serde_json::json!({"success": false})).held(&held)
    });
    let rows = rows_saved();
    let mut rig = rig(mock, data(false), rows.clone(), Vec::new()).await;
    let sid = rig.sid.clone();
    open_room(&mut rig, "r2");
    rig.until("the saved rows", |app| timeline(app, &sid).shows_cached())
        .await;
    // At once: what "Escape" asks for could come after the failure.
    room(&mut rig, InRoom::MarkAllRead);
    first.open();
    rig.until("the failure", |app| {
        timeline(app, &sid).pagination.error.is_some()
    })
    .await;
    let server = &rig.app.servers[&sid];
    assert_eq!(ids(timeline(&rig.app, &sid)), ["a", "b", "c"]);
    let bar = server.rooms["r2"].unread_bar_count(&server.workspace);
    assert_eq!(bar, None, "a bar between two tries");
    let page = rows.iter().rev().map(|m| sent(m, &m.msg, 10)).collect();
    rig.mock.route_fn("GET", HISTORY, history(&open, page));
    rig.until("the page", |app| timeline(app, &sid).pagination.loaded)
        .await;
    a_while(&mut rig).await;
    assert_eq!(rig.mock.requests_to("POST", READ).len(), 0);
}

/// Rows read from the disk for a room left meanwhile, or opened anew since, or
/// after its page, seed nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_saved_rows_are_dropped() {
    let mock = MockRc::start();
    let gate = Gate::new();
    let page = vec![sent(&saved("d", 20, None), "new", 20)];
    mock.route_fn("GET", HISTORY, history(&gate, page));
    let mut rig = rig(mock, data(false), rows_saved(), Vec::new()).await;
    let sid = rig.sid.clone();
    let seed = async |rig: &mut Rig| loop {
        let next = tokio::time::timeout(WAIT, rig.answers.1.recv());
        match next.await.expect("the saved rows").unwrap() {
            m @ Message::Cache(CacheMsg::Timeline(..)) => {
                let Message::Cache(CacheMsg::Timeline(_, key, _, rows)) = &m else {
                    unreachable!()
                };
                if key.rid == "r2" {
                    assert!(rows.is_some(), "the saved rows");
                    break m;
                }
            }
            m => rig.update(m),
        }
    };
    open_room(&mut rig, "r2");
    let late = seed(&mut rig).await;
    // The room is closed and opened again.
    let server = rig.app.servers.get_mut(&sid).unwrap();
    server.workspace.close_room("r2");
    server.workspace.open_room("r2");
    let _ = server.workspace.take_changes();
    rig.update(late);
    assert!(
        timeline(&rig.app, &sid).is_empty(),
        "rows of an earlier opening"
    );

    // Left while the rows were read.
    let server = rig.app.servers.get_mut(&sid).unwrap();
    server.rooms.remove("r2");
    server.workspace.close_room("r2");
    let _ = server.workspace.take_changes();
    open_room(&mut rig, "r2");
    let late = seed(&mut rig).await;
    let server = rig.app.servers.get_mut(&sid).unwrap();
    let sub = server.workspace.subscription("r2").unwrap().clone();
    server
        .workspace
        .apply_subscription(rustket_core::Change::Removed, sub);
    rig.update(late);
    let t = rig.app.servers[&sid].workspace.timeline("r2");
    assert!(t.is_none_or(Timeline::is_empty), "rows of a room left");
}

/// An edit begun on a saved row opens on the text the server has now.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_edit_of_a_saved_row_starts_from_the_servers_text() {
    let mock = MockRc::start();
    let gate = Gate::new();
    let mut own = saved("own", 15, None);
    own.u.id = UID.into();
    let mut now = sent(&own, "newer text", 40);
    now["u"] = serde_json::json!({"_id": UID, "username": "alice"});
    mock.route_fn("GET", HISTORY, history(&gate, vec![now.clone()]));
    mock.route_fn("GET", "/api/v1/chat.getMessage", move |_| {
        Reply::json(200, serde_json::json!({"message": now, "success": true}))
    });
    let mut data = data(false);
    data.settings.get_or_insert_default().push(Setting {
        id: "Message_AllowEditing".into(),
        value: serde_json::json!(true),
        ..Default::default()
    });
    let mut rig = rig(mock, data, vec![own], Vec::new()).await;
    let sid = rig.sid.clone();
    open_room(&mut rig, "r2");
    rig.until("the saved row", |app| timeline(app, &sid).shows_cached())
        .await;
    let edit = rustket::room::composer::Message::EditLast;
    room(&mut rig, InRoom::Composer(edit));
    let composer = |app: &App| {
        let c = &app.servers[&sid].rooms["r2"].composer;
        c.is_editing().then(|| c.text())
    };
    assert_eq!(composer(&rig.app), None, "opened on the saved text");
    rig.until("the edit", |app| composer(app).is_some()).await;
    assert_eq!(composer(&rig.app).unwrap().trim(), "newer text");
}

/// The app's window, which is not there.
struct Pane {
    cache: Cache,
    renderer: iced::Renderer,
    cursor: mouse::Cursor,
    size: Size,
}

impl Pane {
    const SIZE: Size = Size::new(1100.0, 700.0);
    /// Over the messages.
    const CURSOR: mouse::Cursor = mouse::Cursor::Available(Point::new(700.0, 300.0));

    fn new() -> Self {
        rustket_ui::probe::load_fonts();
        rustket_i18n();
        Self {
            cache: Cache::default(),
            cursor: Self::CURSOR,
            size: Self::SIZE,
            renderer: iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
                rustket_ui::theme::font_regular(),
                iced::Pixels(rustket_ui::theme::TEXT_BODY),
            )),
        }
    }

    /// The operations asked for, then `events` and a frame; what the widgets
    /// say is told.
    fn frame(&mut self, rig: &mut Rig, events: &[Event]) {
        while let Ok(op) = rig.operations.1.try_recv() {
            self.operate(rig, op);
        }
        let mut events = events.to_vec();
        let now = window::Event::RedrawRequested(Instant::now());
        events.push(Event::Window(now));
        let mut said = Vec::new();
        let cache = std::mem::take(&mut self.cache);
        let theme = rig.app.theme();
        let mut ui = UserInterface::build(rig.app.view(), self.size, cache, &mut self.renderer);
        let clipboard = &mut iced::advanced::clipboard::Null;
        let _ = ui.update(
            &events,
            self.cursor,
            &mut self.renderer,
            clipboard,
            &mut said,
        );
        let style = iced::advanced::renderer::Style {
            text_color: rustket_ui::tokens(&theme).text_primary,
        };
        ui.draw(&mut self.renderer, &theme, &style, self.cursor);
        self.cache = ui.into_cache();
        for m in said {
            rig.update(m);
        }
    }

    fn operate(&mut self, rig: &Rig, op: WidgetOp) {
        let cache = std::mem::take(&mut self.cache);
        let mut ui = UserInterface::build(rig.app.view(), self.size, cache, &mut self.renderer);
        let mut current = Some(op);
        while let Some(mut op) = current.take() {
            ui.operate(&self.renderer, op.as_mut());
            if let Outcome::Chain(next) = op.finish() {
                current = Some(next);
            }
        }
        self.cache = ui.into_cache();
    }

    /// Runs the app with a frame after every answer until `done`, then lets
    /// what follows settle.
    async fn until(&mut self, rig: &mut Rig, what: &str, done: impl Fn(&App) -> bool) {
        let end = Instant::now() + WAIT;
        while !done(&rig.app) {
            assert!(Instant::now() < end, "{what}: {:?}", self.look(rig).texts);
            self.answers(rig, Duration::from_millis(20)).await;
        }
        self.answers(rig, Duration::from_millis(250)).await;
    }

    async fn answers(&mut self, rig: &mut Rig, during: Duration) {
        let end = tokio::time::Instant::now() + during;
        while let Ok(m) = tokio::time::timeout_at(end, rig.answers.1.recv()).await {
            rig.update(m.unwrap());
            self.frame(rig, &[]);
        }
        self.frame(rig, &[]);
        self.frame(rig, &[]);
    }

    /// The texts of the window, and the rows on the screen with their places.
    fn look(&mut self, rig: &Rig) -> Look {
        let mut look = Look::default();
        let cache = std::mem::take(&mut self.cache);
        let mut ui = UserInterface::build(rig.app.view(), self.size, cache, &mut self.renderer);
        ui.operate(&self.renderer, &mut look);
        self.cache = ui.into_cache();
        // In the list it scrolls along.
        if let (Some(sign), Some((view, scrolled))) = (&mut look.sign, look.list)
            && sign.y >= view.y + view.height
        {
            sign.y -= scrolled;
        }
        look
    }

    fn shoot(&mut self, rig: &Rig, name: &str) {
        let Some(dir) = std::env::var_os("RUSTKET_SHOT_DIR") else {
            return;
        };
        let theme = rig.app.theme();
        let tokens = rustket_ui::tokens(&theme);
        let (w, h) = (self.size.width as u32, self.size.height as u32);
        let rgba = self
            .renderer
            .screenshot(Size::new(w, h), 1.0, tokens.surface_room);
        let picture = image::RgbaImage::from_raw(w, h, rgba).unwrap();
        picture.save(std::path::Path::new(&dir).join(name)).unwrap();
    }
}

/// The texts are compared in English.
fn rustket_i18n() {
    rust_i18n::set_locale("en");
}

#[derive(Debug, Default)]
struct Look {
    texts: Vec<String>,
    /// Where the sign over saved rows is, as it is drawn.
    sign: Option<Rectangle>,
    rows: Vec<(String, Rectangle)>,
    /// The first scrollable with rows: its bounds and how far it is scrolled.
    list: Option<(Rectangle, f32)>,
    last: Option<(Rectangle, f32)>,
}

impl Look {
    /// The rows in sight: id and place.
    fn places(&self) -> Vec<(String, f32)> {
        let (view, scrolled) = self.list.unwrap();
        let rows = self.rows.iter().map(|(id, r)| (id, r.y - scrolled, r));
        rows.filter(|(_, y, r)| y + r.height > view.y && *y < view.y + view.height)
            .map(|(id, y, _)| (id.clone(), y))
            .collect()
    }

    /// The bottom of the last row, as it is drawn.
    fn end(&self) -> f32 {
        let (_, scrolled) = self.list.unwrap();
        let (_, last) = self.rows.last().unwrap();
        last.y + last.height - scrolled
    }

    fn says(&self, text: &str) -> bool {
        self.texts.iter().any(|t| t.contains(text))
    }
}

impl Operation for Look {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn container(&mut self, id: Option<&iced::advanced::widget::Id>, bounds: Rectangle) {
        // Every row has the id its message gives it.
        let named = |i: &usize| {
            let row = format!("message-row-m{i}");
            id == Some(&iced::advanced::widget::Id::from(row))
        };
        if id.is_some()
            && let Some(i) = (0..100).find(named)
        {
            self.list = self.list.or(self.last);
            self.rows.push((format!("m{i}"), bounds));
        }
    }

    fn text(&mut self, _: Option<&iced::advanced::widget::Id>, at: Rectangle, text: &str) {
        if text.contains("Loading newer") || text.starts_with("Couldn't load") {
            self.sign = Some(at);
        }
        self.texts.push(text.to_owned());
    }

    fn scrollable(
        &mut self,
        _: Option<&iced::advanced::widget::Id>,
        bounds: Rectangle,
        _: Rectangle,
        translation: iced::Vector,
        _: &mut dyn iced::advanced::widget::operation::Scrollable,
    ) {
        self.last = Some((bounds, translation.y));
    }
}

/// Message `i`, each a row with its author.
fn numbered(i: i64) -> RcMessage {
    let mut m = saved(&format!("m{i}"), i * 1000, None);
    m.msg = format!("text of message {i}");
    m
}

/// The history of "r2" as the server pages it, once `gate` is open.
fn paged(gate: &Gate, messages: Vec<serde_json::Value>) -> impl Fn(&Request) -> Reply + use<> {
    let gate = gate.clone();
    move |r| {
        if r.query_param("roomId").as_deref() != Some("r2") {
            return Reply::json(200, serde_json::json!({"messages": [], "success": true}));
        }
        let before = r.query_param("previous").and_then(|p| p.parse().ok());
        let before = before.unwrap_or(i64::MAX);
        let count = r.query_param("count").and_then(|c| c.parse().ok());
        let time = |m: &serde_json::Value| {
            let ts = RcDate::parse_iso(m["ts"].as_str().unwrap()).unwrap();
            ts.timestamp_millis()
        };
        let mut page: Vec<_> = messages.iter().filter(|m| time(m) < before).collect();
        page.sort_by_key(|m| std::cmp::Reverse(time(m)));
        page.truncate(count.unwrap_or(50));
        let page = serde_json::json!({"messages": page, "success": true});
        Reply::json(200, page).held(&gate)
    }
}

/// "r2" read up to message `seen`, its newest one `newest`.
fn numbered_room(seen: i64, newest: i64) -> InitialData {
    let mut data = data(false);
    let sub = &mut data.subscriptions[1];
    (sub.ls, sub.tunread) = (at(seen * 1000), None);
    sub.unread = (newest - seen) as u64;
    sub.alert = newest > seen;
    data.rooms[1].lm = at(newest * 1000);
    data
}

fn off() -> SessionEvent {
    SessionEvent::Connection(Conn::Reconnecting {
        attempt: 1,
        retry_in: Duration::from_secs(60),
        reason: String::new(),
        failure: None,
    })
}

fn on() -> SessionEvent {
    SessionEvent::Connection(Conn::Connected)
}

fn wheel(up: f32) -> Event {
    Event::Mouse(mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Pixels { x: 0.0, y: up },
    })
}

/// The page puts new rows under the saved ones, takes one away, makes another
/// higher and brings the unread divider, while the user reads far up: what
/// stood on the screen stands there to the pixel, the rows above it too, and
/// the older page they need came along.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_place_in_saved_rows_is_kept() {
    let mock = MockRc::start();
    let gate = Gate::new();
    let server = (0..60).filter(|i| *i != 47).map(|i| {
        let text = if i == 48 {
            "a line\n".repeat(9)
        } else {
            numbered(i).msg
        };
        sent(&numbered(i), &text, if i == 48 { 99_000 } else { i * 1000 })
    });
    mock.route_fn("GET", HISTORY, paged(&gate, server.collect()));
    let rows = (0..50).map(numbered).collect();
    let mut rig = rig(mock, numbered_room(45, 59), rows, Vec::new()).await;
    let sid = rig.sid.clone();
    let mut pane = Pane::new();
    open_room(&mut rig, "r2");
    pane.until(&mut rig, "the saved rows", |app| {
        timeline(app, &sid).shows_cached()
    })
    .await;
    let look = pane.look(&rig);
    assert!(look.says("Loading newer messages"));
    assert!(!look.says("Unread messages") && !look.says("Loading older"));
    assert_eq!(look.places().last().unwrap().0, "m49");
    for _ in 0..6 {
        pane.frame(&mut rig, &[wheel(200.0)]);
        pane.answers(&mut rig, Duration::from_millis(20)).await;
    }
    let before = pane.look(&rig).places();
    assert!(before.len() > 3 && before.iter().all(|(m, _)| m != "m47" && m != "m48"));
    pane.shoot(&rig, "scrolled-before.png");
    gate.open();
    pane.until(&mut rig, "the page", |app| {
        timeline(app, &sid).pagination.loaded
    })
    .await;
    pane.shoot(&rig, "scrolled-after.png");
    let look = pane.look(&rig);
    let after = look.places();
    assert_eq!(before.len(), after.len());
    for ((a, y), (b, z)) in before.iter().zip(&after) {
        assert!(a == b && (y - z).abs() < 0.51, "{before:?}\n{after:?}");
    }
    assert!(!look.says("Loading newer") && look.says("Unread messages"));
    let t = timeline(&rig.app, &sid);
    assert!(t.contains("m0") && !t.contains("m47") && t.contains("m59"));
    assert_eq!(rig.mock.requests_to("POST", READ).len(), 0);
}

/// At the end of a room nothing moves when a page brings the same rows (a
/// long room, and one that begins on the screen), and no sign shows; new rows
/// come under the saved ones, and the view stays at the end.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_page_does_not_move_the_same_rows() {
    for (count, new) in [(50, 0), (3, 0), (3, 1), (50, 1)] {
        let case = format!("{count} saved, {new} new");
        let mock = MockRc::start();
        let gate = Gate::new();
        let server = (0..count + new).map(|i| sent(&numbered(i), &numbered(i).msg, i * 1000));
        mock.route_fn("GET", HISTORY, paged(&gate, server.collect()));
        let rows = (0..count).map(numbered).collect();
        let last = count + new - 1;
        let mut rig = rig(mock, numbered_room(last, last), rows, Vec::new()).await;
        let sid = rig.sid.clone();
        let mut pane = Pane::new();
        open_room(&mut rig, "r2");
        pane.until(&mut rig, "the saved rows", |app| {
            timeline(app, &sid).shows_cached()
        })
        .await;
        let look = pane.look(&rig);
        assert_eq!(look.says("Loading newer messages"), new > 0, "{case}");
        let before = look.places();
        let (sign, end) = (look.sign, look.end());
        gate.open();
        pane.until(&mut rig, "the page", |app| {
            timeline(app, &sid).pagination.loaded
        })
        .await;
        let look = pane.look(&rig);
        assert!(!look.says("Loading newer messages"), "{case}");
        let after = look.places();
        assert_eq!(after.last().unwrap().0, format!("m{last}"), "{case}");
        if let Some(sign) = sign {
            assert!(
                sign.y >= end,
                "{case}: {sign:?} over a row that ends at {end}"
            );
        }
        if new == 0 {
            assert_eq!(before, after, "{case}");
        }
    }
}

/// Pictures of a room and a thread with saved rows, then with the page, and
/// scrolled up, for `RUSTKET_SHOT_DIR`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "writes pictures"]
async fn pictures() {
    use rustket_core::config::Theme;
    for (theme, name) in [(Theme::Light, "light"), (Theme::Dark, "dark")] {
        for (lang, width) in [("en", 1100.0), ("ru", 760.0)] {
            for in_thread in [false, true] {
                let kind = if in_thread { "thread" } else { "room" };
                let name = format!("{name}-{lang}-{kind}");
                let mut last = numbered(9);
                last.msg = "a long last line of words ".repeat(12);
                let mut rows: Vec<_> = (0..9).map(numbered).collect();
                rows.push(last);
                let (mut rig, gate) = page_held(rows, 12, in_thread).await;
                rig.app.config.ui.theme = theme;
                let sid = rig.sid.clone();
                let mut pane = Pane::new();
                rust_i18n::set_locale(lang);
                pane.size.width = width;
                pane.cursor = mouse::Cursor::Available(Point::new(width - 120.0, 350.0));
                show(&mut rig, &mut pane, in_thread).await;
                pane.shoot(&rig, &format!("{name}-1-saved.png"));
                for _ in 0..3 {
                    pane.frame(&mut rig, &[wheel(100.0)]);
                    pane.answers(&mut rig, Duration::from_millis(20)).await;
                }
                pane.shoot(&rig, &format!("{name}-2-up.png"));
                for _ in 0..3 {
                    pane.frame(&mut rig, &[wheel(-100.0)]);
                    pane.answers(&mut rig, Duration::from_millis(20)).await;
                }
                gate.open();
                pane.until(&mut rig, "the page", |app| {
                    shown(app, &sid, in_thread).pagination.loaded
                })
                .await;
                pane.shoot(&rig, &format!("{name}-3-page.png"));
            }
        }
    }
    rust_i18n::set_locale("en");
}

/// The timeline of "r2", or of its thread "a".
fn shown<'a>(app: &'a App, sid: &ServerId, in_thread: bool) -> &'a Timeline {
    if in_thread {
        app.servers[sid].workspace.thread("a").unwrap()
    } else {
        timeline(app, sid)
    }
}

/// `rows` saved, in "r2" or in its thread "a"; the page that has the messages
/// up to `count` waits for the gate.
async fn page_held(rows: Vec<RcMessage>, count: i64, in_thread: bool) -> (Rig, Gate) {
    let mock = MockRc::start();
    let (gate, open) = (Gate::new(), Gate::new());
    open.open();
    let mut all = rows.clone();
    all.extend((rows.len() as i64..count).map(numbered));
    if !in_thread {
        let page = all.iter().map(|m| sent(m, &m.msg, 0)).collect();
        mock.route_fn("GET", HISTORY, paged(&gate, page));
        let data = numbered_room(rows.len() as i64 - 1, count - 1);
        return (rig(mock, data, rows, Vec::new()).await, gate);
    }
    let reply = |mut m: RcMessage| {
        m.tmid = Some("a".into());
        m
    };
    let of_room = rows_saved();
    let mut head = sent(&of_room[0], "saved a", 1);
    head["tcount"] = serde_json::json!(count);
    head["tlm"] = serde_json::json!(at((count - 1) * 1000).unwrap().to_iso());
    mock.route_fn("GET", HISTORY, history(&open, vec![head]));
    let all: Vec<_> = all.into_iter().map(reply).collect();
    let held = gate.clone();
    mock.route_fn("GET", REPLIES, move |r| {
        let n = |k: &str, d| r.query_param(k).and_then(|c| c.parse().ok()).unwrap_or(d);
        let (offset, count) = (n("offset", 0), n("count", 50));
        let page = all.iter().rev().skip(offset).take(count);
        let page: Vec<_> = page.map(|m| sent(m, &m.msg, 0)).collect();
        let page = serde_json::json!({
            "messages": page, "count": page.len(), "offset": offset,
            "total": all.len(), "success": true,
        });
        Reply::json(200, page).held(&held)
    });
    let replies = rows.into_iter().map(reply).collect();
    (rig(mock, data(false), of_room, replies).await, gate)
}

fn open_thread(rig: &mut Rig) {
    use rustket::room::panel::Message as Panel;
    room(rig, InRoom::Panel(Panel::Open(Kind::Thread("a".into()))));
    // Its first load, which its subscription asks for by number: one for all
    // panels of the process.
    for g in 0..200 {
        room(rig, InRoom::Panel(Panel::Activate(g)));
    }
}

/// Opens "r2", and its thread "a", until the saved rows are drawn.
async fn show(rig: &mut Rig, pane: &mut Pane, in_thread: bool) {
    let sid = rig.sid.clone();
    open_room(rig, "r2");
    if in_thread {
        pane.until(rig, "the room", |app| timeline(app, &sid).pagination.loaded)
            .await;
        open_thread(rig);
    }
    pane.until(rig, "the saved rows", |app| {
        shown(app, &sid, in_thread).shows_cached()
    })
    .await;
}

/// The replies of a thread stay where they were read when the page comes, and
/// come along with it; at the end the sign stands under the last one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_place_in_saved_replies_is_kept() {
    for up in [true, false] {
        let (mut rig, gate) = page_held((0..50).map(numbered).collect(), 60, true).await;
        let sid = rig.sid.clone();
        let mut pane = Pane::new();
        pane.cursor = mouse::Cursor::Available(Point::new(980.0, 350.0));
        show(&mut rig, &mut pane, true).await;
        if up {
            for _ in 0..6 {
                pane.frame(&mut rig, &[wheel(200.0)]);
                pane.answers(&mut rig, Duration::from_millis(20)).await;
            }
        }
        let before = pane.look(&rig);
        assert!(before.sign.is_some());
        if !up {
            assert!(before.sign.unwrap().y >= before.end());
        }
        gate.open();
        pane.until(&mut rig, "the page", |app| {
            shown(app, &sid, true).pagination.loaded
        })
        .await;
        let after = pane.look(&rig);
        assert!(after.sign.is_none());
        let (before, after) = (before.places(), after.places());
        if up {
            for ((a, y), (b, z)) in before.iter().zip(&after) {
                assert!(a == b && (y - z).abs() < 0.51, "{before:?}\n{after:?}");
            }
        } else {
            assert_eq!(after.last().unwrap().0, "m59");
        }
    }
}

/// A message, and the room that has it as its newest, by the stream.
fn stream(rig: &mut Rig, m: RcMessage) {
    let s = rig.app.servers.get_mut(&rig.sid).unwrap();
    let mut r = s.workspace.room("r2").unwrap().room.clone().unwrap();
    (r.lm, r.updated_at) = (m.ts, m.ts);
    r.last_message = Some(Box::new(m.clone()));
    s.workspace.apply_room(rustket_core::Change::Updated, r);
    s.workspace.apply_stream_message(m);
    rig.update(Message::WindowFocused(true));
}

/// A message of the stream does not end the sign while others are missing, nor
/// does it begin one over rows that were as new as the room.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_sign_stays_over_a_gap() {
    for missing in [3, 0] {
        let newest = 9 + missing;
        let (mut rig, gate) = page_held((0..10).map(numbered).collect(), newest + 2, false).await;
        let s = rig.app.servers.get_mut(&rig.sid).unwrap();
        let mut r = s.workspace.room("r2").unwrap().room.clone().unwrap();
        r.lm = at(newest * 1000);
        s.workspace.apply_room(rustket_core::Change::Updated, r);
        let sid = rig.sid.clone();
        let mut pane = Pane::new();
        show(&mut rig, &mut pane, false).await;
        assert_eq!(pane.look(&rig).sign.is_some(), missing > 0);
        stream(&mut rig, numbered(newest + 1));
        pane.answers(&mut rig, Duration::from_millis(100)).await;
        let look = pane.look(&rig);
        assert_eq!(look.places().last().unwrap().0, format!("m{}", newest + 1));
        assert!(!timeline(&rig.app, &sid).pagination.loaded);
        assert_eq!(look.sign.is_some(), missing > 0, "{missing} missing");
        gate.open();
        pane.until(&mut rig, "the page", |app| {
            timeline(app, &sid).pagination.loaded
        })
        .await;
        assert!(pane.look(&rig).sign.is_none());
    }
}

/// The divider and the bar of a room opened without a connection stay while
/// it comes back; the rows stand still until the page is there, and with the
/// same rows in it then too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reconnect_moves_no_row_before_the_page() {
    type Seen = (bool, bool, Vec<(String, f32)>);
    for (seen, count) in [(27, 30), (15, 30), (12, 15)] {
        let case = format!("read to {seen} of {count}");
        let mock = MockRc::start();
        let gate = Gate::new();
        let page = (0..count).map(|i| sent(&numbered(i), &numbered(i).msg, i * 1000));
        mock.route_fn("GET", HISTORY, paged(&gate, page.collect()));
        let rows = (0..count).map(numbered).collect();
        let mut rig = rig(mock, numbered_room(seen, count - 1), rows, Vec::new()).await;
        let sid = rig.sid.clone();
        rig.tell(off());
        let mut pane = Pane::new();
        show(&mut rig, &mut pane, false).await;
        let of = |l: &Look| -> Seen {
            let bar = l.says("Jump to first unread");
            (l.says("Unread messages"), bar, l.places())
        };
        // The same divider, bar and rows; the strip that goes over the room
        // leaves less than a pixel by rounding.
        let still = |one: &Seen, two: &Seen, when: &str| {
            assert!(one.0 && two.0, "{case}: {when}: no divider");
            for (id, y) in &one.2 {
                let there = two.2.iter().find(|(m, _)| m == id);
                let near = there.is_some_and(|(_, z)| (y - z).abs() < 1.0);
                assert!(near, "{case}: {when}: {one:?} {two:?}");
            }
        };
        let offline = of(&pane.look(&rig));
        rig.tell(on());
        pane.answers(&mut rig, Duration::from_millis(100)).await;
        assert!(!timeline(&rig.app, &sid).pagination.loaded);
        let connected = of(&pane.look(&rig));
        still(&offline, &connected, "connected");
        assert!(offline.1 && connected.1, "{case}: no bar");
        assert_eq!(rig.mock.requests_to("POST", READ).len(), 0, "{case}");
        gate.open();
        pane.until(&mut rig, "the page", |app| {
            timeline(app, &sid).pagination.loaded
        })
        .await;
        let page = of(&pane.look(&rig));
        still(&offline, &page, "the page");
        // It goes once the first unread message was seen.
        assert_eq!(page.1, seen == 15, "{case}: the bar after the page");
    }
}

/// A room or thread that is shorter than the window: the connection moves its
/// rows at most once, by the strip that goes; the page, or that it fails, no
/// more. What stands before them only the page says.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_short_room_moves_once_at_a_reconnect() {
    const START: &str = "start of the conversation";
    for (in_thread, fails) in [(false, false), (false, true), (true, false), (true, true)] {
        let case = format!("thread {in_thread}, fails {fails}");
        let rows = (0..3).map(numbered).collect();
        let (mut rig, gate) = page_held(rows, 3, in_thread).await;
        let sid = rig.sid.clone();
        let mut pane = Pane::new();
        if in_thread {
            open_room(&mut rig, "r2");
            pane.until(&mut rig, "the room", |app| {
                timeline(app, &sid).pagination.loaded
            })
            .await;
        }
        rig.tell(off());
        if fails {
            let path = if in_thread { REPLIES } else { HISTORY };
            let no = |_: &Request| Reply::json(500, serde_json::json!({"success": false}));
            rig.mock.route_fn("GET", path, no);
        }
        if in_thread {
            open_thread(&mut rig);
        } else {
            open_room(&mut rig, "r2");
        }
        pane.until(&mut rig, "the saved rows", |app| {
            shown(app, &sid, in_thread).shows_cached()
        })
        .await;
        assert!(in_thread || !pane.look(&rig).says(START), "{case}: offline");
        rig.tell(on());
        pane.frame(&mut rig, &[]);
        let connected = pane.look(&rig);
        assert!(in_thread || !connected.says(START), "{case}: connected");
        gate.open();
        pane.until(&mut rig, "the page", |app| {
            let p = &shown(app, &sid, in_thread).pagination;
            p.loaded || fails && p.error.is_some()
        })
        .await;
        let after = pane.look(&rig);
        assert!(in_thread || after.says(START) != fails, "{case}: after");
        let (one, two) = (connected.places(), after.places());
        assert_eq!(one.len(), two.len(), "{case}");
        for (a, b) in one.iter().zip(&two) {
            let still = a.0 == b.0 && (a.1 - b.1).abs() < 1.0;
            assert!(still, "{case}: {one:?} {two:?}");
        }
    }
}

/// Read further up, saved rows stay where a deletion below has put them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_page_keeps_the_place_after_a_deletion() {
    for in_thread in [false, true] {
        let rows = (0..50).map(numbered).collect();
        let (mut rig, gate) = page_held(rows, 50, in_thread).await;
        let sid = rig.sid.clone();
        let mut pane = Pane::new();
        show(&mut rig, &mut pane, in_thread).await;
        for _ in 0..6 {
            pane.frame(&mut rig, &[wheel(200.0)]);
            pane.answers(&mut rig, Duration::from_millis(20)).await;
        }
        let server = rig.app.servers.get_mut(&sid).unwrap();
        server.workspace.apply_message_deleted("r2", "m48");
        rig.update(Message::WindowFocused(true));
        pane.answers(&mut rig, Duration::from_millis(100)).await;
        assert!(!shown(&rig.app, &sid, in_thread).contains("m48"));
        let before = pane.look(&rig).places();
        gate.open();
        pane.until(&mut rig, "the page", |app| {
            shown(app, &sid, in_thread).pagination.loaded
        })
        .await;
        let after = pane.look(&rig).places();
        for (a, b) in before.iter().zip(&after) {
            let still = a.0 == b.0 && (a.1 - b.1).abs() < 0.51;
            assert!(still, "thread {in_thread}: {before:?}\n{after:?}");
        }
    }
}

/// Scrolled up by less than brings the "Jump to latest" button, the sign goes
/// along with the rows: it is never drawn over the last one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_sign_scrolls_along_near_the_end() {
    for in_thread in [false, true] {
        for up in [0.0, 8.0, 16.0, 23.0] {
            let case = format!("thread {in_thread}, up {up}");
            let rows = (0..50).map(numbered).collect();
            let (mut rig, _gate) = page_held(rows, 52, in_thread).await;
            let mut pane = Pane::new();
            show(&mut rig, &mut pane, in_thread).await;
            pane.frame(&mut rig, &[wheel(up)]);
            pane.answers(&mut rig, Duration::from_millis(50)).await;
            let look = pane.look(&rig);
            assert!(!look.says("Jump to latest"), "{case}");
            let sign = look.sign.unwrap_or_else(|| panic!("{case}: {look:?}"));
            assert!(sign.y >= look.end(), "{case}: {sign:?} {}", look.end());
        }
    }
}

/// The saved rows of "r2", read from the disk.
fn of_r2(m: &Message) -> bool {
    let Message::Cache(CacheMsg::Timeline(_, key, _, rows)) = m else {
        return false;
    };
    key.rid == "r2" && rows.as_ref().is_some_and(|r| r.messages.len() == 3)
}

/// How often the history of "r2" was asked.
fn asked(rig: &Rig) -> usize {
    let all = rig.mock.requests_to("GET", HISTORY);
    let mine = |r: &&Request| r.query_param("roomId").as_deref() == Some("r2");
    all.iter().filter(mine).count()
}

/// The server says that the room is not for the user: its saved rows go and
/// the error stands. At the next opening they are there until it says so
/// again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saved_rows_of_a_refused_room_go() {
    let mock = MockRc::start();
    let mut rig = rig(mock, data(false), rows_saved(), Vec::new()).await;
    let sid = rig.sid.clone();
    let mut pane = Pane::new();
    for _ in 0..2 {
        let gate = Gate::new();
        let held = gate.clone();
        rig.mock.route_fn("GET", HISTORY, move |_| {
            let no = serde_json::json!({"success": false, "error": "unauthorized"});
            Reply::json(403, no).held(&held)
        });
        show(&mut rig, &mut pane, false).await;
        gate.open();
        pane.until(&mut rig, "the refusal", |app| {
            timeline(app, &sid).pagination.error.is_some()
        })
        .await;
        let look = pane.look(&rig);
        assert!(timeline(&rig.app, &sid).is_empty() && !look.says("saved"));
        assert!(look.says("Retry"), "{:?}", look.texts);
        let server = rig.app.servers.get_mut(&sid).unwrap();
        server.rooms.remove("r2");
        server.workspace.close_room("r2");
        let _ = server.workspace.take_changes();
    }
}

/// The same for a thread whose first message was deleted, which only saved
/// copies show.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn saved_replies_of_a_deleted_thread_go() {
    let mock = MockRc::start();
    let open = Gate::new();
    open.open();
    let page = vec![sent(&saved("d", 20, None), "new", 20)];
    mock.route_fn("GET", HISTORY, history(&open, page));
    let refuse = |_: &Request| {
        let gone = serde_json::json!({
            "success": false, "errorType": "error-invalid-message",
            "error": "Invalid Message [error-invalid-message]",
        });
        Reply::json(400, gone)
    };
    mock.route_fn("GET", REPLIES, refuse);
    mock.route_fn("GET", "/api/v1/chat.getMessage", refuse);
    let replies = vec![saved("x", 11, Some("a")), saved("y", 12, Some("a"))];
    let mut rig = rig(mock, data(false), rows_saved(), replies).await;
    let sid = rig.sid.clone();
    open_room(&mut rig, "r2");
    let mut pane = Pane::new();
    pane.until(&mut rig, "the room", |app| {
        timeline(app, &sid).pagination.loaded
    })
    .await;
    open_thread(&mut rig);
    pane.until(&mut rig, "the refusal", |app| {
        let t = app.servers[&sid].workspace.thread("a");
        t.is_some_and(|t| t.pagination.error.is_some())
    })
    .await;
    let look = pane.look(&rig);
    let t = shown(&rig.app, &sid, true);
    assert!(t.is_empty() && t.parent().is_none(), "{:?}", ids(t));
    assert!(
        !look.says("saved") && look.says("Retry"),
        "{:?}",
        look.texts
    );
}

/// A page that fails before the saved rows are there is asked again as one
/// that fails after.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_page_that_failed_before_the_saved_rows_is_asked_again() {
    let mock = MockRc::start();
    mock.route_fn("GET", HISTORY, move |_| {
        Reply::json(500, serde_json::json!({"success": false}))
    });
    let mut rig = rig(mock, data(false), rows_saved(), Vec::new()).await;
    let sid = rig.sid.clone();
    open_room(&mut rig, "r2");
    let mut late = None;
    while timeline(&rig.app, &sid).pagination.error.is_none() || late.is_none() {
        let m = tokio::time::timeout(WAIT, rig.answers.1.recv()).await;
        match m.expect("an answer").unwrap() {
            m if of_r2(&m) => late = Some(m),
            m => rig.update(m),
        }
    }
    let before = asked(&rig);
    rig.update(late.unwrap());
    assert!(timeline(&rig.app, &sid).shows_cached());
    let end = Instant::now() + 3 * WAIT;
    while asked(&rig) == before {
        assert!(Instant::now() < end, "never asked again");
        a_while(&mut rig).await;
    }
}

/// While the page is out: a message that waited goes out, one is edited and
/// one deleted by the stream. An older page changes none of it, and the own
/// message is there once, in its place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_waiting_message_sent_while_the_page_is_out_is_there_once() {
    const SEND: &str = "/api/v1/chat.sendMessage";
    let mock = MockRc::start();
    let gate = Gate::new();
    let mut own = saved("own", 15, None);
    own.u.id = UID.into();
    own.msg = "mine".into();
    let mut there = sent(&own, "mine", 16);
    there["u"] = serde_json::json!({"_id": UID, "username": "alice"});
    let rows = rows_saved();
    let mut page = vec![sent(&saved("d", 20, None), "new", 20), there.clone()];
    page.extend(rows.iter().rev().map(|m| sent(m, &m.msg, 1)));
    mock.route_fn("GET", HISTORY, history(&gate, page));
    mock.route_fn("POST", SEND, move |_| {
        Reply::json(200, serde_json::json!({"message": there, "success": true}))
    });
    let mut rig = rig(mock, data(false), rows.clone(), Vec::new()).await;
    let sid = rig.sid.clone();
    open_room(&mut rig, "r2");
    rig.until("the saved rows", |app| timeline(app, &sid).shows_cached())
        .await;
    let s = rig.app.servers.get_mut(&sid).unwrap();
    own.temp = Some(true);
    rustket::cache::enqueue_scheduled(s, own);
    let mut edited = rows[1].clone();
    edited.msg = "edited b".into();
    (edited.updated_at, edited.edited_at) = (at(40), at(40));
    s.workspace.apply_stream_message(edited);
    s.workspace.apply_message_deleted("r2", "a");
    rig.update(Message::WindowFocused(true));
    rig.until("the message is sent", |app| {
        let own = timeline(app, &sid).get("own");
        own.is_some_and(|i| !i.is_pending())
    })
    .await;
    assert!(!timeline(&rig.app, &sid).pagination.loaded);
    assert_eq!(ids(timeline(&rig.app, &sid)), ["b", "c", "own"]);
    gate.open();
    rig.until("the page", |app| timeline(app, &sid).pagination.loaded)
        .await;
    a_while(&mut rig).await;
    let t = timeline(&rig.app, &sid);
    assert_eq!(ids(t), ["b", "c", "own", "d"]);
    assert_eq!(t.get("b").unwrap().message.msg, "edited b");
    assert_eq!(rig.mock.requests_to("POST", SEND).len(), 1);
}

/// Signed out while the saved rows are read: they are not shown, and nothing
/// of them stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sign_out_drops_saved_rows_on_their_way() {
    let mock = MockRc::start();
    let gate = Gate::new();
    mock.route_fn("GET", HISTORY, history(&gate, Vec::new()));
    let mut rig = rig(mock, data(false), rows_saved(), Vec::new()).await;
    let sid = rig.sid.clone();
    let dir = server_dir(&rig._dir.path().join("offline"), &sid);
    assert!(dir.exists());
    open_room(&mut rig, "r2");
    let late = loop {
        let m = tokio::time::timeout(WAIT, rig.answers.1.recv()).await;
        match m.expect("the saved rows").unwrap() {
            m if of_r2(&m) => break m,
            m => rig.update(m),
        }
    };
    rig.update(Message::Go(rustket::message::Go::Logout {
        sid: sid.clone(),
        everywhere: false,
    }));
    rig.until("the sign-out", |app| !app.servers[&sid].is_logged_in())
        .await;
    rig.update(late);
    a_while(&mut rig).await;
    let server = &rig.app.servers[&sid];
    assert!(server.workspace.timeline("r2").is_none() && server.rooms.is_empty());
    let end = Instant::now() + WAIT;
    while dir.exists() {
        assert!(Instant::now() < end, "the saved messages stay");
        a_while(&mut rig).await;
    }
}

/// How long a click takes to the first message, with a server that answers
/// after 150 ms: without saved rows, and with fifty of them. Prints.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "a measurement"]
async fn time_to_the_first_message() {
    for with_rows in [false, true] {
        let mut times = Vec::new();
        for _ in 0..10 {
            let mock = MockRc::start();
            let rows: Vec<_> = (0..50).map(|i| saved(&format!("m{i}"), i, None)).collect();
            let page: Vec<_> = rows.iter().rev().map(|m| sent(m, &m.msg, 50)).collect();
            mock.route_fn("GET", HISTORY, move |_| {
                let page = serde_json::json!({"messages": page, "success": true});
                Reply::json(200, page).no_sooner(Instant::now() + Duration::from_millis(150))
            });
            let rows = if with_rows { rows } else { Vec::new() };
            let mut rig = rig(mock, data(false), rows, Vec::new()).await;
            let sid = rig.sid.clone();
            a_while(&mut rig).await;
            let clicked = Instant::now();
            open_room(&mut rig, "r2");
            rig.until("a message", |app| !timeline(app, &sid).is_empty())
                .await;
            times.push(clicked.elapsed().as_secs_f64() * 1000.0);
        }
        times.sort_by(f64::total_cmp);
        eprintln!(
            "saved rows {with_rows}: median {:.1} ms, {:.1} to {:.1}",
            times[5], times[0], times[9]
        );
    }
}
