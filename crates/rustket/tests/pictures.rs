//! Pictures in the running app: what is fetched when, with which credentials,
//! and how often the window is drawn for it. The app runs against a small HTTP
//! server, its views are built as the window builds them. The clock stands still
//! but where a test lets time pass ([`Desk::drawn_in`]).
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use iced::advanced::subscription::{Event as Raw, into_recipes};
use iced::futures::{FutureExt, StreamExt, stream};
use iced::{Pixels, Size, mouse, window};
use iced_runtime::user_interface::{Cache, UserInterface};
use rocketchat::models::{Message as RcMessage, Room, RoomType, Subscription, User, UserRef};
use rocketchat::session::ConnectionState;
use rocketchat::{Credentials, RcDate, SessionEvent};
use rustket::app::{App, Flags, SecretsMode};
use rustket::images::{Fetched, Loaded, MEMORY_BUDGET, VIEW_MISSES};
use rustket::message::{Message, SecretsReady};
use rustket::room::render::{RenderCtx, RenderState};
use rustket::session::ServerEvent;
use rustket::workspace::sidebar;
use rustket_core::ServerId;
use rustket_core::config::{AppConfig, ServerEntry};
use rustket_core::policy::{Policy, RawValue, Snapshot, SourceId, Trust, resolve};
use rustket_core::secrets::{MemoryStore, SecretBackend, SwitchableStore};
use rustket_core::sync::InitialData;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The flag of the misses is one per process, and so are its tests.
static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn alone() -> tokio::sync::MutexGuard<'static, ()> {
    let one = ONE.lock().await;
    VIEW_MISSES.store(false, Ordering::Relaxed);
    one
}

/// Gives a picture for every address while `up`, but for those with what `down`
/// says in it, else 502; none that has `hang` in it is answered, and one with
/// `none` is a 404.
struct Stub {
    url: String,
    heads: Arc<Mutex<Vec<String>>>,
    up: Arc<AtomicBool>,
    down: Arc<Mutex<Option<&'static str>>>,
}

impl Stub {
    async fn start(up: bool) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stub = Self {
            url: format!("http://{}", listener.local_addr().unwrap()),
            heads: Arc::default(),
            up: Arc::new(up.into()),
            down: Arc::default(),
        };
        let (heads, up, down) = (stub.heads.clone(), stub.up.clone(), stub.down.clone());
        tokio::spawn(async move {
            while let Ok((sock, _)) = listener.accept().await {
                tokio::spawn(serve(sock, heads.clone(), up.clone(), down.clone()));
            }
        });
        stub
    }

    /// The heads of the requests for addresses with `path` in them.
    fn asked(&self, path: &str) -> Vec<String> {
        let heads = self.heads.lock().unwrap();
        let first = |h: &str| h.lines().next().is_some_and(|l| l.contains(path));
        heads.iter().filter(|h| first(h)).cloned().collect()
    }
}

async fn serve(
    mut sock: tokio::net::TcpStream,
    heads: Arc<Mutex<Vec<String>>>,
    up: Arc<AtomicBool>,
    down: Arc<Mutex<Option<&'static str>>>,
) {
    let mut head = Vec::new();
    let mut buf = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        match sock.read(&mut buf).await {
            Ok(n) if n > 0 => head.extend_from_slice(&buf[..n]),
            _ => return,
        }
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let line = head.lines().next().unwrap_or_default().to_owned();
    heads.lock().unwrap().push(head);
    if line.contains("hang") {
        return std::future::pending().await;
    }
    let down = down.lock().unwrap().is_some_and(|p| line.contains(p));
    let (status, body) = match () {
        () if down => ("502 Bad Gateway", Vec::new()),
        () if line.contains("none") => ("404 Not Found", Vec::new()),
        () if up.load(Ordering::Relaxed) => ("200 OK", png()),
        () => ("502 Bad Gateway", Vec::new()),
    };
    let len = body.len();
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: image/png\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"
    );
    let _ = sock.write_all(head.as_bytes()).await;
    let _ = sock.write_all(&body).await;
}

fn png() -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, 2, 2);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().unwrap();
    w.write_image_data(&[255, 0, 0, 255].repeat(4)).unwrap();
    drop(w);
    out
}

/// The app with one server, and the window's part: the views are built and
/// drawn after every message, as iced does it, and only then.
struct Desk {
    app: App,
    sid: ServerId,
    tx: tokio::sync::mpsc::UnboundedSender<Message>,
    rx: tokio::sync::mpsc::UnboundedReceiver<Message>,
    cache: Cache,
    renderer: iced::Renderer,
    passes: usize,
    /// In the sidebar.
    rooms: usize,
}

struct NoClip;

impl iced::advanced::Clipboard for NoClip {
    fn read(&self, _: iced::advanced::clipboard::Kind) -> Option<String> {
        None
    }
    fn write(&mut self, _: iced::advanced::clipboard::Kind, _: String) {}
}

fn redraw() -> iced::Event {
    iced::Event::Window(window::Event::RedrawRequested(Instant::now()))
}

impl Desk {
    /// Started as from a saved token when `signed_in`: no session yet.
    fn start(dir: &Path, server: &str, signed_in: bool, policy: Arc<Policy>) -> Self {
        let mut cfg = AppConfig::default();
        rustket::legal::accept_terms(&mut cfg);
        let mut entry = ServerEntry::new(server, "Local");
        entry.user_id = signed_in.then(|| "A".to_owned());
        let sid = cfg.add_server(entry);
        cfg.save(dir).unwrap();
        let (mut app, _) = App::new(Flags {
            config_dir: Some(dir.to_owned()),
            cache_dir: Some(dir.join("cache")),
            secrets: SecretsMode::Memory,
            policy,
            ..Flags::default()
        });
        let tls = || rustket::session::tls_for(&[]).err();
        assert!(app.servers.contains_key(&sid), "skipped: {:?}", tls());
        let token = signed_in.then(|| (sid.clone(), Some("tokA".to_owned())));
        let _ = app.update(Message::SecretsReady(SecretsReady {
            store: Arc::new(SwitchableStore::new(
                Box::new(MemoryStore::new()),
                SecretBackend::Memory,
                None,
            )),
            tokens: token.into_iter().collect(),
            unreadable: vec![],
            refused: false,
            notices: vec![],
            proxy: Default::default(),
        }));
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        Self {
            app,
            sid,
            tx,
            rx,
            cache: Cache::default(),
            renderer: iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
                iced::Font::DEFAULT,
                Pixels(14.0),
            )),
            passes: 0,
            rooms: 1,
        }
    }

    /// Applies `m`, starts its tasks (only what they say of pictures comes back)
    /// and draws the window.
    fn send(&mut self, m: Message) {
        let task = self.app.update(m);
        if let Some(mut s) = iced_runtime::task::into_stream(task) {
            let tx = self.tx.clone();
            tokio::spawn(async move {
                while let Some(action) = s.next().await {
                    if let iced_runtime::Action::Output(
                        m @ (Message::ImageLoaded(..) | Message::FlushImages),
                    ) = action
                    {
                        let _ = tx.send(m);
                    }
                }
            });
        }
        self.draw();
    }

    fn draw(&mut self) {
        self.passes += 1;
        let cache = std::mem::take(&mut self.cache);
        let size = Size::new(1280.0, 800.0);
        let mut ui = UserInterface::build(self.app.view(), size, cache, &mut self.renderer);
        let (events, cursor) = ([redraw()], mouse::Cursor::Unavailable);
        let _ = ui.update(
            &events,
            cursor,
            &mut self.renderer,
            &mut NoClip,
            &mut vec![],
        );
        self.cache = ui.into_cache();
        for _ in 0..flushes(&self.app) {
            self.tx.send(Message::FlushImages).unwrap();
        }
    }

    /// Runs until `done`, however long that takes this machine: no time passes for
    /// the app, as its runtime always has something to do.
    async fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let end = Instant::now() + Duration::from_secs(60);
        while !done(self) {
            assert!(Instant::now() < end, "timed out: {what}");
            match self.rx.try_recv() {
                Ok(m) => self.send(m),
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(1));
                    tokio::task::yield_now().await;
                }
            }
        }
    }

    /// [`Self::until`] nothing is asked for but `hanging` pictures, and the window
    /// is drawn for it.
    async fn settle(&mut self, hanging: usize) {
        let quiet = |d: &Self| {
            let images = &d.app.images;
            images.fetching() == hanging && !images.has_wanted() && d.rx.is_empty()
        };
        self.until("rest", quiet).await;
    }

    /// Lets `ms` milliseconds pass: how often the window is drawn.
    async fn drawn_in(&mut self, ms: u64) -> usize {
        let before = self.passes;
        let end = tokio::time::Instant::now() + Duration::from_millis(ms);
        while let Ok(Some(m)) = tokio::time::timeout_at(end, self.rx.recv()).await {
            self.send(m);
        }
        self.passes - before
    }

    fn event(&mut self, e: SessionEvent) {
        let generation = self.app.servers[&self.sid].generation;
        let e = ServerEvent::Event(Box::new(e));
        self.send(Message::Server(self.sid.clone(), generation, e.into()));
    }

    /// Signed in, with the room `r1` open and one message that shows `urls`.
    fn open_room(&mut self, urls: &[&str]) {
        let me = User {
            id: "A".into(),
            username: Some("alice".into()),
            ..Default::default()
        };
        self.event(SessionEvent::Ready {
            me: Box::new(me.clone()),
        });
        let ts = RcDate::from_millis(1_700_000_000_000);
        let u = |id: &str, name: &str| UserRef {
            id: id.into(),
            username: Some(name.into()),
            name: None,
        };
        let subscription = |i| Subscription {
            id: format!("s-r{i}"),
            rid: format!("r{i}"),
            name: format!("r{i}"),
            t: RoomType::Channel,
            open: true,
            u: u("A", "alice"),
            updated_at: ts,
            ..Default::default()
        };
        let room = |i| Room {
            id: format!("r{i}"),
            t: RoomType::Channel,
            name: Some(format!("r{i}")),
            updated_at: ts,
            ..Default::default()
        };
        let data = InitialData {
            me,
            subscriptions: (1..=self.rooms).map(subscription).collect(),
            rooms: (1..=self.rooms).map(room).collect(),
            next_since: ts,
            ..Default::default()
        };
        let generation = self.app.servers[&self.sid].generation;
        let data = Ok(Box::new(data));
        self.send(Message::InitialLoaded(
            self.sid.clone(),
            generation,
            0,
            data,
        ));
        let open = sidebar::Message::Open("r1".into());
        self.send(Message::Sidebar(self.sid.clone(), open));
        let attachments: Vec<_> = urls
            .iter()
            .map(|u| serde_json::json!({"image_url": u}))
            .collect();
        let m = RcMessage {
            id: "m1".into(),
            rid: "r1".into(),
            msg: "pictures".into(),
            ts,
            updated_at: ts,
            u: u("B", "bob"),
            attachments: serde_json::from_value(attachments.into()).unwrap(),
            ..Default::default()
        };
        let ws = &mut self.app.servers.get_mut(&self.sid).unwrap().workspace;
        let (cursor, ticket) = ws.begin_load_older_ticket("r1").unwrap();
        let page = rustket::room::Message::HistoryPage(cursor, ticket, Ok(vec![m]));
        self.send(Message::Room(
            self.sid.clone(),
            generation,
            "r1".into(),
            page,
        ));
    }
}

/// How many messages the app makes of one redraw to fetch pictures.
fn flushes(app: &App) -> usize {
    let mut n = 0;
    for r in into_recipes(app.subscription()) {
        let event = Raw::Interaction {
            window: window::Id::unique(),
            event: redraw(),
            status: iced::event::Status::Ignored,
        };
        let mut s = r.stream(stream::iter([event]).boxed());
        while let Some(Some(m)) = s.next().now_or_never() {
            n += usize::from(matches!(m, Message::FlushImages));
        }
    }
    n
}

/// What only a view asks for is fetched right after the frame, once.
#[tokio::test(start_paused = true)]
async fn a_miss_while_drawing_is_flushed_after_the_frame() {
    let _one = alone().await;
    let dir = tempfile::tempdir().unwrap();
    let d = Desk::start(dir.path(), "http://127.0.0.1:9", true, Default::default());
    let url = "http://127.0.0.1:9/file-upload/f/a.png";
    let ask = || assert!(d.app.images.get(&d.sid, url).is_none());
    assert_eq!(flushes(&d.app), 0);
    ask();
    assert_eq!(flushes(&d.app), 1);
    ask();
    assert_eq!(flushes(&d.app), 0, "asked for already");
}

/// From the saved workspace the server's own pictures are asked for as the
/// account, a picture of any other host as nobody.
#[tokio::test(start_paused = true)]
async fn pictures_before_the_session_carry_the_credentials() {
    let _one = alone().await;
    let (server, other) = (Stub::start(true).await, Stub::start(true).await);
    let dir = tempfile::tempdir().unwrap();
    let mut d = Desk::start(dir.path(), &server.url, true, Default::default());
    assert!(d.app.servers[&d.sid].session.is_none());
    let own = format!("{}/avatar/bob?size=64", server.url);
    let foreign = [
        format!("{}/avatar/bob?size=64", other.url),
        format!("{}/elsewhere/a.png", server.url),
    ];
    d.app.images.get(&d.sid, &own);
    for url in &foreign {
        d.app.images.get(&d.sid, url);
    }
    d.send(Message::FlushImages);
    d.until("the pictures", |d| {
        let loaded = |u: &String| d.app.images.contains(u);
        loaded(&own) && foreign.iter().all(loaded)
    })
    .await;
    let own = server.asked("/avatar/bob")[0].to_lowercase();
    assert!(own.contains("rc_uid=a; rc_token=toka"), "{own}");
    let foreign = [server.asked("/elsewhere"), other.asked("/avatar/bob")].concat();
    assert_eq!(foreign.len(), 2);
    for head in foreign {
        assert!(!head.to_lowercase().contains("toka"), "{head}");
    }
}

/// Signed out nothing is asked of the server: the request waits.
#[tokio::test(start_paused = true)]
async fn pictures_wait_for_the_credentials() {
    let _one = alone().await;
    let server = Stub::start(true).await;
    let dir = tempfile::tempdir().unwrap();
    let mut d = Desk::start(dir.path(), &server.url, false, Default::default());
    let url = format!("{}/avatar/bob?size=64", server.url);
    d.app.images.get(&d.sid, &url);
    d.send(Message::FlushImages);
    assert!(d.app.images.has_wanted());
    assert_eq!(d.drawn_in(200).await, 1, "the frame of the miss");
    assert_eq!(d.drawn_in(200).await, 0);
    assert!(server.asked("/").is_empty());
    let s = d.app.servers.get_mut(&d.sid).unwrap();
    s.credentials = Some(Credentials::new("A", "tokA"));
    d.send(Message::FlushImages);
    d.until("the picture", |d| d.app.images.contains(&url))
        .await;
    assert_eq!(server.asked("/avatar/bob").len(), 1);
}

/// A server that the policy suspends is not asked, and what waits for it draws
/// no frame.
#[tokio::test(start_paused = true)]
async fn a_suspended_server_is_not_asked() {
    let _one = alone().await;
    let server = Stub::start(true).await;
    let dir = tempfile::tempdir().unwrap();
    let allowed = RawValue::List(vec![RawValue::String("https://other.example".into())]);
    let snap =
        Snapshot::new(SourceId::Test("admin".into()), Trust::Full).with("AllowedServers", allowed);
    let policy = Arc::new(resolve(&[snap], &rustket::policy::context()));
    let mut d = Desk::start(dir.path(), &server.url, true, policy);
    assert!(d.app.is_suspended(&d.sid));
    let own = format!("{}/avatar/bob?size=64", server.url);
    let foreign = format!("{}/a.png", server.url);
    let mut drawn = 0;
    for _ in 0..20 {
        for url in [&own, &foreign] {
            assert!(d.app.images.get(&d.sid, url).is_none());
        }
        d.draw();
        drawn += d.drawn_in(10).await;
    }
    assert_eq!(drawn, 1, "the first time only");
    assert_eq!(d.drawn_in(200).await, 0);
    assert!(server.asked("/").is_empty());
}

/// Pictures that failed, are refused or do not come are on the screen, and the
/// window rests.
#[tokio::test(start_paused = true)]
async fn missing_pictures_do_not_keep_the_window_drawing() {
    let _one = alone().await;
    let server = Stub::start(false).await;
    let dir = tempfile::tempdir().unwrap();
    for (what, hanging) in [("failed", 0), ("none", 0), ("hang", 1)] {
        let mut d = Desk::start(dir.path(), &server.url, true, Default::default());
        let url = format!("{}/file-upload/{what}/a.png", server.url);
        d.open_room(&[&url]);
        d.settle(hanging).await;
        let asked = || server.asked(&format!("/file-upload/{what}/")).len();
        // One that gets no answer may still be on its way.
        d.until("the request", |_| asked() > 0).await;
        assert_eq!(asked(), 1, "{what}");
        assert_eq!(d.drawn_in(2_000).await, 0, "{what}");
        // Drawn for some other reason it stays quiet too.
        for _ in 0..50 {
            d.draw();
        }
        assert_eq!(d.drawn_in(2_000).await, 0, "{what}");
        assert_eq!(asked(), 1, "{what}");
    }
}

/// A picture that failed in the open room comes by itself, and so does a face
/// there or in the sidebar, where nothing else failed: at once when the
/// connection is back, else after its pause.
#[tokio::test(start_paused = true)]
async fn a_failed_picture_comes_in_the_open_room() {
    let _one = alone().await;
    for path in ["/file-upload/f1/a.png", "/avatar/bob?", "/avatar/room/r2?"] {
        // (the server is well after, the connection is back, tries by then)
        for (ms, reconnects, tries) in [(2_000, true, 1), (8_000, true, 2), (2_000, false, 1)] {
            let case = format!("{path} after {ms}, {reconnects}");
            let server = Stub::start(true).await;
            *server.down.lock().unwrap() = Some(path);
            let dir = tempfile::tempdir().unwrap();
            let mut d = Desk::start(dir.path(), &server.url, true, Default::default());
            d.rooms = 2;
            d.open_room(&[&format!("{}/file-upload/f1/a.png", server.url)]);
            d.settle(0).await;
            let asked = || server.asked(path).len();
            assert_eq!(asked(), 1, "{case}");
            for _ in 0..20 {
                d.draw();
            }
            for _ in 0..ms / 1_000 {
                d.drawn_in(1_000).await;
                d.settle(0).await;
            }
            assert_eq!(asked(), tries, "{case}");
            *server.down.lock().unwrap() = None;
            let shown = d.passes;
            if reconnects {
                d.event(SessionEvent::Connection(ConnectionState::Connected));
            } else {
                assert!(d.drawn_in(3_500).await > 0, "{case}");
            }
            d.settle(0).await;
            assert_eq!(asked(), tries + 1, "{case}");
            let size = if path.contains("avatar") {
                "size=64"
            } else {
                ""
            };
            let there = d
                .app
                .images
                .contains(&format!("{}{path}{size}", server.url));
            assert!(there && d.passes > shown, "{case}");
        }
    }
}

/// A picture of `size` in name only.
fn claims(width: u32, height: u32) -> Loaded {
    Loaded {
        handle: iced::widget::image::Handle::from_rgba(1, 1, vec![0; 4]),
        width,
        height,
    }
}

/// What is no longer shown goes, and what had no room comes back into a room that
/// shows less: the window looks once more after each message for it.
#[tokio::test(start_paused = true)]
async fn a_picture_without_room_comes_when_there_is() {
    let _one = alone().await;
    let server = Stub::start(true).await;
    let dir = tempfile::tempdir().unwrap();
    let mut d = Desk::start(dir.path(), &server.url, true, Default::default());
    let url = format!("{}/file-upload/f1/a.png", server.url);
    d.open_room(&[&url]);
    d.settle(0).await;
    assert!(d.app.images.contains(&url));
    // It takes as much as the others.
    let big = || Ok(Fetched::Image(claims(720, 600)));
    let finish = |d: &mut Desk, url: String| {
        let generation = d.app.images.generation(&d.sid);
        assert!(d.app.images.finish(&d.sid, generation, url, big()));
    };
    finish(&mut d, url.clone());
    d.draw();
    for i in 0..1_000 {
        finish(&mut d, format!("http://127.0.0.1:9/{i}"));
    }
    assert!(!d.app.images.contains(&url));
    d.send(Message::Noop);
    d.settle(0).await;
    assert!(d.app.images.contains(&url));
    assert!(d.app.images.memory_bytes() <= MEMORY_BUDGET);
    assert_eq!(d.drawn_in(4_000).await, 0);
}

/// A call that is not known yet asks for one more pass, whoever draws it.
#[tokio::test(start_paused = true)]
async fn an_unknown_call_does_not_keep_the_window_drawing() {
    let _one = alone().await;
    let dir = tempfile::tempdir().unwrap();
    let d = Desk::start(dir.path(), "http://127.0.0.1:9", true, Default::default());
    let call = serde_json::json!({
        "_id": "m1", "rid": "r1", "msg": "", "t": "videoconf",
        "u": {"_id": "B", "username": "bob"},
        "blocks": [{"type": "video_conf", "callId": "c1", "appId": "videoconf-core"}],
    });
    let call: RcMessage = serde_json::from_value(call).unwrap();
    let state = RenderState::default();
    let s = &d.app.servers[&d.sid];
    let rc = RenderCtx {
        server_id: &d.sid,
        server: &s.url,
        workspace: &s.workspace,
        images: &d.app.images,
        state: &state,
        clock_24h: true,
        use_real_names: false,
        interactive: true,
    };
    for again in [true, false, false] {
        assert!(rustket::videoconf::block::view(&call, &rc).is_some());
        assert_eq!(VIEW_MISSES.swap(false, Ordering::Relaxed), again);
    }
}
