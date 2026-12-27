//! App flows that need a session: a real one, against the mock server of
//! the facade's tests.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use iced::futures::StreamExt;
use rocketchat::models::{Room, RoomType, Subscription as Sub, User};
use rocketchat::session::ResyncReason;
use rocketchat::{Credentials, RcDate, ServerUrl, SessionEvent};
use rustket::app::{App, Flags, SecretsMode};
use rustket::message::{Message, SecretsReady};
use rustket::session::{ServerEvent, SessionSpec};
use rustket::workspace::sidebar;
use rustket_core::ServerId;
use rustket_core::config::{AppConfig, ServerEntry};
use rustket_core::secrets::{MemoryStore, SecretBackend, SecretStore, SwitchableStore};
use rustket_core::session::runner::{self, RunnerEvent, RunnerHandle};
use rustket_core::sync::{InitialData, Owed, Parts};

#[path = "../../rustket-ffi/tests/support/mock_rc.rs"]
mod mock_rc;

use mock_rc::{Gate, MockRc, TOKEN, UID, WAIT};

#[path = "session_flows/saved_first.rs"]
mod saved_first;

const HISTORY: &str = "/api/v1/rooms.history";

type Answers = tokio::sync::mpsc::UnboundedSender<Message>;
type WidgetOp = Box<dyn iced::advanced::widget::Operation>;

struct Rig {
    mock: MockRc,
    app: App,
    sid: ServerId,
    /// What the session told after its handle.
    events: Option<tokio::sync::mpsc::Receiver<RunnerEvent>>,
    /// What the tasks of [`Rig::update`] answer.
    answers: (Answers, tokio::sync::mpsc::UnboundedReceiver<Message>),
    /// The widget operations they ask for.
    operations: (
        tokio::sync::mpsc::UnboundedSender<WidgetOp>,
        tokio::sync::mpsc::UnboundedReceiver<WidgetOp>,
    ),
    _runner: RunnerHandle,
    _dir: tempfile::TempDir,
}

fn user() -> User {
    User {
        id: UID.into(),
        username: Some("alice".into()),
        ..Default::default()
    }
}

/// A full load of one open channel, "r1".
fn initial() -> InitialData {
    let at = RcDate::from_millis(1_700_000_000_000);
    InitialData {
        me: user(),
        subscriptions: vec![Sub {
            id: "s-r1".into(),
            rid: "r1".into(),
            name: "r1".into(),
            t: RoomType::Channel,
            open: true,
            updated_at: at,
            ..Default::default()
        }],
        rooms: vec![Room {
            id: "r1".into(),
            t: RoomType::Channel,
            name: Some("r1".into()),
            updated_at: at,
            ..Default::default()
        }],
        next_since: at,
        ..Default::default()
    }
}

/// What `task` answers, once it has ended.
async fn outputs(task: iced::Task<Message>) -> Vec<Message> {
    let Some(stream) = iced_runtime::task::into_stream(task) else {
        return Vec::new();
    };
    stream
        .filter_map(|a| async move {
            match a {
                iced_runtime::Action::Output(m) => Some(m),
                _ => None,
            }
        })
        .collect()
        .await
}

impl Rig {
    /// The app after `data` was loaded and room "r1" opened, then with a
    /// session on `mock`, whose tasks at its start ran.
    async fn start(mock: MockRc, data: InitialData) -> Self {
        let (mut rig, ready) = Self::open(mock, data).await;
        for m in outputs(rig.app.update(ready)).await {
            let _ = rig.app.update(m);
        }
        // The later events are not used: the session goes on without them.
        let mut events = rig.events.take().unwrap();
        tokio::spawn(async move { while events.recv().await.is_some() {} });
        rig
    }

    /// [`Self::start`] up to the session: the message that tells the app of
    /// it is returned.
    async fn open(mock: MockRc, data: InitialData) -> (Self, Message) {
        Self::open_with(mock, data, |_, _| None).await
    }

    /// [`Self::open`] with the offline cache folder that `cache` names (from
    /// the rig's folder and the server's id), if it does.
    async fn open_with(
        mock: MockRc,
        data: InitialData,
        cache: impl FnOnce(&std::path::Path, &ServerId) -> Option<std::path::PathBuf>,
    ) -> (Self, Message) {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = AppConfig::default();
        rustket::legal::accept_terms(&mut cfg);
        let mut entry = ServerEntry::new(mock.url(), "Mock");
        entry.user_id = Some(UID.into());
        let sid = cfg.add_server(entry);
        cfg.save(dir.path()).unwrap();
        let offline_cache = cache(dir.path(), &sid);
        let (mut app, _) = App::new(Flags {
            config_dir: Some(dir.path().to_owned()),
            cache_dir: Some(dir.path().join("cache")),
            offline_cache,
            secrets: SecretsMode::Memory,
            ..Flags::default()
        });
        let store = MemoryStore::new();
        store
            .set(&rustket_core::secrets::secret_key(&sid, UID), TOKEN)
            .unwrap();
        let store = SwitchableStore::new(Box::new(store), SecretBackend::Memory, None);
        let _ = app.update(Message::SecretsReady(SecretsReady {
            store: Arc::new(store),
            tokens: vec![(sid.clone(), Some(TOKEN.into()))],
            unreadable: vec![],
            refused: false,
            notices: vec![],
            proxy: Default::default(),
        }));
        let generation = app.servers[&sid].generation;
        let load = Message::InitialLoaded(sid.clone(), generation, 0, Ok(Box::new(data)));
        let _ = app.update(load);
        let _ = app.update(Message::Sidebar(
            sid.clone(),
            sidebar::Message::Open("r1".into()),
        ));
        assert!(app.servers[&sid].rooms.contains_key("r1"));
        let spec = SessionSpec {
            server_id: sid.clone(),
            url: ServerUrl::parse(&mock.url()).unwrap(),
            credentials: Credentials::new(UID, TOKEN),
            pins: Vec::new(),
            generation,
            config: Default::default(),
        };
        let (runner, mut events) = runner::spawn(&tokio::runtime::Handle::current(), spec);
        let ready = async {
            loop {
                match events.recv().await.unwrap() {
                    e @ RunnerEvent::Ready(_) => break ServerEvent::from(e),
                    RunnerEvent::StartFailed(e) => panic!("{e}"),
                    _ => {}
                }
            }
        };
        let ready = tokio::time::timeout(WAIT, ready).await.unwrap();
        let ready = Message::Server(sid.clone(), generation, ready.into());
        let rig = Self {
            mock,
            app,
            sid,
            events: Some(events),
            answers: tokio::sync::mpsc::unbounded_channel(),
            operations: tokio::sync::mpsc::unbounded_channel(),
            _runner: runner,
            _dir: dir,
        };
        (rig, ready)
    }

    /// The session's own `Ready`, which starts the full load.
    async fn session_ready(&mut self) {
        let mut events = self.events.take().unwrap();
        let ready = async {
            loop {
                match events.recv().await.unwrap() {
                    RunnerEvent::Event(e) if matches!(*e, SessionEvent::Ready { .. }) => break e,
                    _ => {}
                }
            }
        };
        let ready = tokio::time::timeout(WAIT, ready).await.unwrap();
        tokio::spawn(async move { while events.recv().await.is_some() {} });
        self.tell(*ready);
    }

    fn tell(&mut self, e: SessionEvent) {
        let event = ServerEvent::Event(Box::new(e));
        self.update(Message::Server(
            self.sid.clone(),
            self.generation(),
            event.into(),
        ));
    }

    /// The app's update; its tasks run on (timers among them) and answer to
    /// [`Rig::until`].
    fn update(&mut self, m: Message) {
        let task = self.app.update(m);
        let tx = self.answers.0.clone();
        let operations = self.operations.0.clone();
        let Some(mut actions) = iced_runtime::task::into_stream(task) else {
            return;
        };
        tokio::spawn(async move {
            while let Some(action) = actions.next().await {
                match action {
                    iced_runtime::Action::Output(m) => {
                        let _ = tx.send(m);
                    }
                    iced_runtime::Action::Widget(op) => {
                        let _ = operations.send(op);
                    }
                    _ => {}
                }
            }
        });
    }

    /// Runs the app until `done`.
    async fn until(&mut self, what: &str, mut done: impl FnMut(&App) -> bool) {
        let run = async {
            while !done(&self.app) {
                let m = self.answers.1.recv().await.unwrap();
                self.update(m);
            }
        };
        tokio::time::timeout(WAIT, run).await.expect(what);
    }

    fn generation(&self) -> u64 {
        self.app.servers[&self.sid].generation
    }
}

/// A room whose watch the server refused gets it with the next resync, and
/// its room sync waits for it: a deletion is in the one or on the other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_room_sync_waits_for_a_missing_watch() {
    const SYNC: &str = "/api/v1/chat.syncMessages";
    let mock = MockRc::start();
    mock.forbid_subs(|f| {
        let event = f["params"][0].as_str().unwrap_or_default();
        event.starts_with("r1/")
    });
    let mut rig = Rig::start(mock, initial()).await;
    let server = rig.app.servers.get_mut(&rig.sid).unwrap();
    assert!(!server.rooms["r1"].has_watch());
    // A time to catch up from.
    server.workspace.apply_stream_message(
        serde_json::from_value(serde_json::json!({
            "_id": "m1", "rid": "r1", "msg": "one", "u": {"_id": "u2", "username": "bob"},
            "ts": {"$date": 1_700_000_000_000_i64}, "_updatedAt": {"$date": 1_700_000_000_000_i64},
        }))
        .unwrap(),
    );
    rig.mock.refuse_subs(|_| false);
    let gate = Gate::new();
    rig.mock
        .hold_ready(|f| f["params"][0] == "r1/deleteMessage", &gate);
    let resync = SessionEvent::Resync {
        reason: ResyncReason::Reconnected,
        complete: true,
    };
    let (sid, generation) = (rig.sid.clone(), rig.generation());
    let event = ServerEvent::Event(Box::new(resync));
    let task = rig
        .app
        .update(Message::Server(sid, generation, event.into()));
    let running = tokio::spawn(outputs(task));
    let delta = rig.mock.wait_request(|r| {
        r.is("GET", "/api/v1/subscriptions.get") && r.query_param("updatedSince").is_some()
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    let opened = Instant::now();
    gate.open();
    let sync = rig.mock.wait_request(|r| r.is("GET", SYNC));
    // Or, on a machine that slow, after the bound of the wait.
    assert!(
        sync.at >= opened || sync.at.duration_since(delta.at) >= Duration::from_secs(1),
        "asked before the watch was up"
    );
    for m in running.await.unwrap() {
        let _ = rig.app.update(m);
    }
    assert!(rig.app.servers[&rig.sid].rooms["r1"].has_watch());
}

/// The delay over, the owed parts are asked, unless a sync started since.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owed_parts_are_asked() {
    const PERMISSIONS: &str = "/api/v1/permissions.listAll";
    let mut data = initial();
    data.owed = Owed {
        parts: Parts::PERMISSIONS,
        retry: Parts::PERMISSIONS,
        ..Owed::default()
    };
    let mut rig = Rig::start(MockRc::start(), data).await;
    let (sid, generation) = (rig.sid.clone(), rig.generation());
    let owed = rig.app.servers[&sid].owed_sync;
    let seq = (0..100).find(|n| owed.is_current(*n)).unwrap();
    let retry = |seq| Message::RetryOwed(sid.clone(), generation, seq);
    assert_eq!(rig.app.update(retry(seq - 1)).units(), 0);
    assert_eq!(rig.mock.requests_to("GET", PERMISSIONS).len(), 0);
    let task = rig.app.update(retry(seq));
    for m in outputs(task).await {
        let _ = rig.app.update(m);
    }
    assert_eq!(rig.mock.requests_to("GET", PERMISSIONS).len(), 1);
    let ws = &rig.app.servers[&sid].workspace;
    assert_eq!(ws.owed(), Owed::default());
    assert!(ws.permission_roles("access-permissions").is_some());
}

/// Fifty messages of "r1", newest first ("m0"); "m0" is gone while `gone`.
/// With `at_once` it goes as soon as a page was read.
fn history_of(mock: &MockRc, gone: &Arc<AtomicBool>, at_once: bool) {
    let deleted = gone.clone();
    mock.route_fn("GET", HISTORY, move |_| {
        let first = i64::from(deleted.load(Ordering::SeqCst));
        let messages: Vec<serde_json::Value> = (first..50)
            .map(|i| {
                let at = RcDate::from_millis(1_700_000_000_000 - i * 1000).unwrap();
                let at = at.to_iso();
                serde_json::json!({
                    "_id": format!("m{i}"), "rid": "r1", "msg": "one", "ts": at, "_updatedAt": at,
                    "u": {"_id": "u2", "username": "bob"},
                })
            })
            .collect();
        if at_once {
            deleted.store(true, Ordering::SeqCst);
        }
        mock_rc::Reply::json(
            200,
            serde_json::json!({"messages": messages, "success": true}),
        )
    });
    let deleted = gone.clone();
    mock.route_fn("GET", "/api/v1/chat.syncMessages", move |r| {
        // Deleted a minute after the newest message.
        let at = RcDate::from_millis(1_700_000_060_000).unwrap();
        let since = r
            .query_param("lastUpdate")
            .and_then(|d| RcDate::parse_iso(&d))
            .unwrap();
        let told = if deleted.load(Ordering::SeqCst) && since < at {
            vec![serde_json::json!({"_id": "m0", "_deletedAt": at.to_iso()})]
        } else {
            Vec::new()
        };
        mock_rc::Reply::json(
            200,
            serde_json::json!({"result": {"updated": [], "deleted": told}, "success": true}),
        )
    });
}

fn rows(app: &App, sid: &ServerId) -> usize {
    let t = app.servers[sid].workspace.timeline("r1");
    t.map_or(0, rustket_core::timeline::Timeline::len)
}

/// Runs the app until a full load answered; that answer.
async fn load_answer(rig: &mut Rig) -> Message {
    let sid = rig.sid.clone();
    let load = async {
        loop {
            match rig.answers.1.recv().await.unwrap() {
                Message::InitialLoaded(s, g, link, _) => {
                    break Message::InitialLoaded(s, g, link, Ok(Box::new(initial())));
                }
                m => rig.update(m),
            }
        }
    };
    let answer = tokio::time::timeout(WAIT, load).await.expect("a full load");
    assert!(rows(&rig.app, &sid) > 0, "the rows went before the load");
    answer
}

/// The rows of the room shown at the start stay through the full load and the
/// page asked again after it, with the room's watch there at once, refused
/// for the rate limit or never answered. Seen red (50, 0, 50 rows) with a
/// reload that drops the rows.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rows_shown_at_the_start_stay() {
    for watch in ["there", "refused", "never"] {
        let mock = MockRc::start();
        history_of(&mock, &Arc::default(), false);
        let of_room = |f: &serde_json::Value| {
            let event = f["params"][0].as_str().unwrap_or_default();
            event.starts_with("r1/")
        };
        match watch {
            "refused" => mock.refuse_subs(of_room),
            "never" => mock.hold_ready(of_room, &Gate::new()),
            _ => {}
        }
        let (mut rig, ready) = Rig::open(mock, initial()).await;
        let sid = rig.sid.clone();
        rig.update(ready);
        rig.until("the first page", |app| rows(app, &sid) == 50)
            .await;
        rig.session_ready().await;
        let load = load_answer(&mut rig).await;
        let mut seen = vec![rows(&rig.app, &sid)];
        rig.update(load);
        seen.push(rows(&rig.app, &sid));
        let server = &rig.app.servers[&sid];
        let t = server.workspace.timeline("r1").unwrap();
        assert!(t.has_seeded() && !t.shows_cached(), "{watch}");
        assert!(!server.rooms["r1"].readable(&server.workspace), "{watch}");
        rig.until("the page after the load", |app| {
            seen.push(rows(app, &sid));
            let t = app.servers[&sid].workspace.timeline("r1").unwrap();
            t.pagination.loaded && !t.has_seeded()
        })
        .await;
        assert!(seen.iter().all(|n| *n == 50), "{watch}: {seen:?}");
        assert_eq!(rig.mock.requests_to("GET", HISTORY).len(), 2, "{watch}");
    }
}

/// The first page is in before the room's watch; the watch comes while the
/// full load runs, then the connection is lost and made anew, a message
/// deleted between, and an older page is asked before the second load is in:
/// the deleted message does not stay.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loss_and_an_older_page_before_the_load_leave_nothing_deleted() {
    use rocketchat::session::ConnectionState as Conn;
    let mock = MockRc::start();
    let gone = Arc::new(AtomicBool::new(false));
    history_of(&mock, &gone, false);
    let watch = Gate::new();
    mock.hold_ready(|f| f["params"][0] == "r1/deleteMessage", &watch);
    let (mut rig, ready) = Rig::open(mock, initial()).await;
    let sid = rig.sid.clone();
    rig.update(ready);
    rig.until("the first page", |app| rows(app, &sid) == 50)
        .await;
    rig.session_ready().await;
    assert!(!rig.app.servers[&sid].rooms["r1"].has_watch());
    watch.open();
    // The first load's answer belongs to the lost connection.
    let first = load_answer(&mut rig).await;
    rig.until("the watch", |app| app.servers[&sid].rooms["r1"].has_watch())
        .await;
    gone.store(true, Ordering::SeqCst);
    rig.tell(SessionEvent::Connection(Conn::Reconnecting {
        attempt: 1,
        retry_in: Duration::from_secs(1),
        reason: "lost".into(),
        failure: None,
    }));
    rig.tell(SessionEvent::Connection(Conn::Connected));
    rig.tell(SessionEvent::Resync {
        reason: ResyncReason::Reconnected,
        complete: true,
    });
    rig.update(first);
    let older = rustket::room::timeline::Message::LoadOlder;
    let older = rustket::room::Message::Timeline(older);
    let generation = rig.generation();
    rig.update(Message::Room(sid.clone(), generation, "r1".into(), older));
    let second = load_answer(&mut rig).await;
    rig.update(second);
    rig.until("the page after the load", |app| {
        assert!(rows(app, &sid) > 0);
        let t = app.servers[&sid].workspace.timeline("r1").unwrap();
        t.pagination.loaded && !t.has_seeded() && !t.is_held()
    })
    .await;
    let t = rig.app.servers[&sid].workspace.timeline("r1").unwrap();
    assert!(!t.contains("m0") && t.contains("m1"));
}

/// The page of a reload is refused: the old rows stay, not trusted, with a
/// live message under them, and the page is asked again until it arrives.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_page_of_a_reload_is_asked_again() {
    let mock = MockRc::start();
    let gone = Arc::new(AtomicBool::new(false));
    history_of(&mock, &gone, false);
    let (mut rig, ready) = Rig::open(mock, initial()).await;
    let sid = rig.sid.clone();
    rig.update(ready);
    rig.until("the first page", |app| rows(app, &sid) == 50)
        .await;
    rig.session_ready().await;
    let load = load_answer(&mut rig).await;
    let busy = || mock_rc::Reply::json(429, serde_json::json!({"success": false}));
    rig.mock.route_fn("GET", HISTORY, move |_| busy());
    gone.store(true, Ordering::SeqCst);
    rig.update(load);
    let timeline = |app: &App| app.servers[&sid].workspace.timeline("r1").unwrap().clone();
    rig.until("the refusal", |app| {
        timeline(app).pagination.error.is_some()
    })
    .await;
    let t = timeline(&rig.app);
    assert!(t.contains("m0") && t.has_seeded() && !t.pagination.loaded);
    let asked = rig.mock.requests_to("GET", HISTORY).len();
    rig.until("a second refusal", |app| {
        timeline(app)
            .failed_first_page()
            .is_some_and(|f| f.times == 2)
    })
    .await;
    assert_eq!(rig.mock.requests_to("GET", HISTORY).len(), asked + 1);
    history_of(&rig.mock, &gone, false);
    rig.until("the page", |app| timeline(app).pagination.loaded)
        .await;
    let t = timeline(&rig.app);
    assert!(!t.contains("m0") && t.contains("m1") && !t.has_seeded());
    assert_eq!(rig.mock.requests_to("GET", HISTORY).len(), asked + 2);
}
