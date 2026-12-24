//! App flows that need a session: a real one, against the mock server of
//! the facade's tests.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;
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

/// Requests to a loopback server would go to the proxy.
fn proxied() -> bool {
    let set = ["HTTP_PROXY", "ALL_PROXY", "http_proxy", "all_proxy"]
        .iter()
        .any(|v| std::env::var_os(v).is_some_and(|v| !v.is_empty()));
    if set {
        eprintln!("skipped: a proxy is set");
    }
    set
}

struct Rig {
    mock: MockRc,
    app: App,
    sid: ServerId,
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
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = AppConfig::default();
        rustket::legal::accept_terms(&mut cfg);
        let mut entry = ServerEntry::new(mock.url(), "Mock");
        entry.user_id = Some(UID.into());
        let sid = cfg.add_server(entry);
        cfg.save(dir.path()).unwrap();
        let (mut app, _) = App::new(Flags {
            config_dir: Some(dir.path().to_owned()),
            cache_dir: Some(dir.path().join("cache")),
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
            notices: vec![],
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
        // The later events are not used: the session goes on without them.
        tokio::spawn(async move { while events.recv().await.is_some() {} });
        let task = app.update(Message::Server(sid.clone(), generation, ready));
        for m in outputs(task).await {
            let _ = app.update(m);
        }
        Self {
            mock,
            app,
            sid,
            _runner: runner,
            _dir: dir,
        }
    }

    fn generation(&self) -> u64 {
        self.app.servers[&self.sid].generation
    }
}

/// A room whose watch the server refused gets it with the next resync, and
/// its room sync waits for it: a deletion is in the one or on the other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_room_sync_waits_for_a_missing_watch() {
    if proxied() {
        return;
    }
    const SYNC: &str = "/api/v1/chat.syncMessages";
    let mock = MockRc::start();
    mock.refuse_subs(|f| {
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
    let task = rig.app.update(Message::Server(sid, generation, event));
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
    if proxied() {
        return;
    }
    const PERMISSIONS: &str = "/api/v1/permissions.listAll";
    let mut data = initial();
    data.owed = Owed {
        parts: Parts::PERMISSIONS,
        retry: Parts::PERMISSIONS,
        retry_after: None,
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
