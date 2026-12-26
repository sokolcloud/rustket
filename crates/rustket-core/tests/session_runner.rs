//! The session runner against a local mock server (no Rocket.Chat needed).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::time::Duration;

use rocketchat::session::{ConnectionState as RcConn, SessionEvent};
use rocketchat::{Credentials, ServerUrl};
use rustket_core::ServerId;
use rustket_core::session::SessionSpec;
use rustket_core::session::runner::{self, RunnerEvent};

/// A local Rocket.Chat answering just enough for a session to start (REST
/// `me` and public settings, DDP connect, login and subscriptions). Counts
/// the DDP connections that ended.
struct MockServer {
    url: ServerUrl,
    closed: Arc<std::sync::atomic::AtomicUsize>,
}

impl MockServer {
    async fn start() -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let closed = Arc::new(AtomicUsize::new(0));
        let counter = closed.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let counter = counter.clone();
                tokio::spawn(async move {
                    if Self::serve(stream).await {
                        counter.fetch_add(1, Ordering::SeqCst);
                    }
                });
            }
        });
        MockServer {
            url: ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap(),
            closed,
        }
    }

    /// Serves one connection; returns whether it was a DDP connection.
    async fn serve(mut stream: tokio::net::TcpStream) -> bool {
        use futures::{SinkExt, StreamExt};
        use serde_json::{Value, json};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio_tungstenite::tungstenite::Message as Ws;
        let mut head = [0u8; 16];
        let n = stream.peek(&mut head).await.unwrap_or(0);
        if head[..n].starts_with(b"GET /api/") {
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buf).await {
                    Ok(0) | Err(_) => return false,
                    Ok(n) => req.extend_from_slice(&buf[..n]),
                }
            }
            let body = if req.starts_with(b"GET /api/v1/me") {
                json!({"_id": "U1", "username": "u1", "success": true})
            } else {
                json!({"settings": [], "count": 0, "offset": 0, "total": 0, "success": true})
            }
            .to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes()).await;
            let _ = stream.shutdown().await;
            return false;
        }
        let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
            return false;
        };
        let text = |v: Value| Ws::text(v.to_string());
        if ws.send(text(json!({"server_id": "0"}))).await.is_err() {
            return true;
        }
        while let Some(Ok(frame)) = ws.next().await {
            let Ws::Text(t) = frame else {
                if matches!(frame, Ws::Close(_)) {
                    break;
                }
                continue;
            };
            let v: Value = serde_json::from_str(&t).unwrap_or_default();
            let id = v["id"].clone();
            let reply = match v["msg"].as_str().unwrap_or_default() {
                "connect" => Some(json!({"msg": "connected", "session": "s1"})),
                "ping" => Some(json!({"msg": "pong", "id": id})),
                "method" if v["method"] == "login" => Some(
                    json!({"msg": "result", "id": id, "result": {"id": "U1", "token": "T-U1", "type": "resume"}}),
                ),
                "method" => Some(json!({"msg": "result", "id": id, "result": null})),
                "sub" => Some(json!({"msg": "ready", "subs": [id]})),
                _ => None,
            };
            if let Some(r) = reply
                && ws.send(text(r)).await.is_err()
            {
                break;
            }
        }
        true
    }

    fn closed(&self) -> usize {
        self.closed.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Waits (bounded) until `n` DDP connections ended.
    async fn wait_closed(&self, n: usize) -> bool {
        for _ in 0..100 {
            if self.closed() >= n {
                return true;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        false
    }
}

fn spec(url: ServerUrl) -> SessionSpec {
    SessionSpec {
        server_id: ServerId("s1".into()),
        url,
        credentials: Credentials::new("U1", "T-U1"),
        pins: vec![],
        generation: 0,
        config: Default::default(),
    }
}

/// The next runner event, failing the test instead of hanging.
async fn next(rx: &mut tokio::sync::mpsc::Receiver<RunnerEvent>) -> Option<RunnerEvent> {
    tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("no runner event within 10 s")
}

fn connection(ev: &RunnerEvent) -> Option<&RcConn> {
    match ev {
        RunnerEvent::Event(e) => match &**e {
            SessionEvent::Connection(c) => Some(c),
            _ => None,
        },
        _ => None,
    }
}

#[tokio::test]
async fn ready_forwards_events_then_ends() {
    let mock = MockServer::start().await;
    let (runner, mut rx) =
        runner::spawn(&tokio::runtime::Handle::current(), spec(mock.url.clone()));
    let first = next(&mut rx).await.unwrap();
    assert!(
        matches!(connection(&first), Some(RcConn::Connecting)),
        "{first:?}"
    );
    let handle = match next(&mut rx).await.unwrap() {
        RunnerEvent::Ready(h) => h,
        other => panic!("expected Ready, got {other:?}"),
    };
    assert_eq!(handle.ddp_session_id().as_deref(), Some("s1"));
    // Buffered during the start, then forwarded in order.
    let connected = next(&mut rx).await.unwrap();
    assert!(
        matches!(connection(&connected), Some(RcConn::Connected)),
        "{connected:?}"
    );
    match next(&mut rx).await.unwrap() {
        RunnerEvent::Event(e) => match *e {
            SessionEvent::Ready { me } => assert_eq!(me.id, "U1"),
            other => panic!("expected Ready {{ me }}, got {other:?}"),
        },
        other => panic!("expected Ready {{ me }}, got {other:?}"),
    }
    // The runner keeps no handle: dropping the last one closes the session.
    drop(handle);
    let closed = next(&mut rx).await.unwrap();
    assert!(
        matches!(connection(&closed), Some(RcConn::Closed)),
        "{closed:?}"
    );
    assert!(matches!(next(&mut rx).await, Some(RunnerEvent::Ended)));
    assert!(next(&mut rx).await.is_none());
    assert!(mock.wait_closed(1).await);
    drop(runner);
}

/// The session and its REST client run with the settings of the spec.
#[tokio::test]
async fn the_session_takes_the_settings_of_its_spec() {
    let mock = MockServer::start().await;
    let mut spec = spec(mock.url.clone());
    spec.config.rest.element_weight_cap = 1 << 20;
    spec.config.rest.answer_kept_cap = 2 << 20;
    let started = spec.clone();
    let (_runner, mut rx) = runner::spawn(&tokio::runtime::Handle::current(), started);
    let handle = loop {
        match next(&mut rx).await.unwrap() {
            RunnerEvent::Ready(h) => break h,
            RunnerEvent::Event(_) => {}
            other => panic!("expected Ready, got {other:?}"),
        }
    };
    assert_eq!(handle.rest().config().element_weight_cap, 1 << 20);
    assert_eq!(handle.rest().config().answer_kept_cap, 2 << 20);

    // The answer to the login does not fit a frame of this weight.
    spec.config.options.max_frame_weight = 2_000;
    let (_runner, mut rx) = runner::spawn(&tokio::runtime::Handle::current(), spec);
    loop {
        let ev = next(&mut rx).await.unwrap();
        match connection(&ev) {
            Some(RcConn::Reconnecting { .. }) => break,
            Some(_) => {}
            None if matches!(ev, RunnerEvent::StartFailed(_)) => break,
            None => panic!("the session started: {ev:?}"),
        }
    }
}

/// A machine that wakes gets a new connection within a tick; the runner
/// still keeps no handle of the session.
#[tokio::test]
async fn a_wake_reconnects_the_running_session() {
    use rustket_core::session::watch::Senses;
    use std::sync::atomic::{AtomicBool, Ordering};
    let mock = MockServer::start().await;
    let woke = Arc::new(AtomicBool::new(false));
    let sleep = woke.clone();
    let senses = Senses {
        slept: Box::new(move |_| {
            if sleep.swap(false, Ordering::SeqCst) {
                Duration::from_secs(3600)
            } else {
                Duration::ZERO
            }
        }),
        local: Box::new(|_, own| own),
    };
    let (tx, mut rx) = tokio::sync::mpsc::channel(runner::EVENT_BUFFER);
    let runner = tokio::spawn(runner::run_watched(spec(mock.url.clone()), tx, senses));
    let mut handle = None;
    let mut connected = 0;
    let wait = async {
        while connected < 2 {
            let ev = rx.recv().await.expect("the runner ended");
            if matches!(connection(&ev), Some(RcConn::Connected)) {
                connected += 1;
                if connected == 1 {
                    assert_eq!(mock.closed(), 0);
                    woke.store(true, Ordering::SeqCst);
                }
            }
            if let RunnerEvent::Ready(h) = ev {
                handle = Some(h);
            }
        }
    };
    // The heartbeat alone would find nothing wrong here.
    tokio::time::timeout(Duration::from_secs(60), wait)
        .await
        .expect("no new connection");
    assert!(mock.wait_closed(1).await);
    drop(handle);
    tokio::time::timeout(Duration::from_secs(60), async {
        while let Some(ev) = rx.recv().await {
            if matches!(ev, RunnerEvent::Ended) {
                return;
            }
        }
        panic!("no Ended");
    })
    .await
    .unwrap();
    runner.await.unwrap();
}

/// Runs a watched session whose network sense answers `network`, given the
/// number of its call since the realtime connection is known (from 1) and the
/// address in use; `None` ends the run, and so does a second realtime
/// connection. Returns how many of them were up.
async fn roam(
    mock: &MockServer,
    mut network: impl FnMut(usize, IpAddr) -> Option<Option<IpAddr>> + Send + 'static,
) -> usize {
    use rustket_core::session::watch::Senses;
    let peer = mock.url.as_str().rsplit(':').next().unwrap();
    let peer: u16 = peer.trim_end_matches('/').parse().unwrap();
    let (over_tx, mut over) = tokio::sync::mpsc::unbounded_channel();
    let mut call = 0;
    let senses = Senses {
        slept: Box::new(|_| Duration::ZERO),
        local: Box::new(move |to, own| {
            let Some(to) = to else {
                return Some(Ipv4Addr::LOCALHOST.into());
            };
            // The addresses of the session's own connection.
            assert_eq!((to.ip(), to.port()), (Ipv4Addr::LOCALHOST.into(), peer));
            call += 1;
            network(call, own.unwrap_or(to.ip())).unwrap_or_else(|| {
                let _ = over_tx.send(());
                own
            })
        }),
    };
    let (tx, mut rx) = tokio::sync::mpsc::channel(runner::EVENT_BUFFER);
    let runner = runner::run_watched(spec(mock.url.clone()), tx, senses);
    let mut connected = 0;
    // The session lives as long as its handle.
    let mut handle = None;
    let watch = async {
        loop {
            tokio::select! {
                biased;
                ev = rx.recv() => {
                    let ev = ev.expect("the runner ended");
                    if matches!(connection(&ev), Some(RcConn::Connected)) {
                        connected += 1;
                    }
                    if let RunnerEvent::Ready(h) = ev {
                        handle = Some(h);
                    }
                    if connected == 2 {
                        return;
                    }
                }
                _ = over.recv() => return,
            }
        }
    };
    let both = async {
        tokio::select! {
            () = runner => panic!("the runner ended"),
            () = watch => {}
        }
    };
    tokio::time::timeout(Duration::from_secs(120), both)
        .await
        .expect("the network was not asked often enough");
    assert!(handle.is_some());
    connected
}

/// Another local address towards the server on two ticks running: a new
/// connection.
#[tokio::test]
async fn a_change_of_network_reconnects_the_running_session() {
    let mock = MockServer::start().await;
    let phone = IpAddr::from([172, 20, 10, 2]);
    let connected = roam(&mock, move |_, _| Some(Some(phone))).await;
    assert_eq!(connected, 2);
    assert!(mock.wait_closed(1).await);
}

/// No network at all for two ticks while the connection is up, then the same
/// address again: the connection stays.
#[tokio::test]
async fn a_gap_in_the_network_keeps_the_connection() {
    let mock = MockServer::start().await;
    let connected = roam(&mock, |call, own| match call {
        1 | 2 => Some(None),
        3..=5 => Some(Some(own)),
        _ => None,
    })
    .await;
    assert_eq!(connected, 1);
}

/// A SOCKS5 proxy that leads every name to `server`'s port of this machine.
async fn proxy_to(server: &ServerUrl) -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional};
    use tokio::net::{TcpListener, TcpStream};
    let port = server.url().port().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let own = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            tokio::spawn(async move {
                // One method, "none"; then the server's name and port.
                client.read_exact(&mut [0; 3]).await?;
                client.write_all(&[5, 0]).await?;
                let mut head = [0; 5];
                client.read_exact(&mut head).await?;
                let mut name = vec![0; usize::from(head[4]) + 2];
                client.read_exact(&mut name).await?;
                client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
                let mut server = TcpStream::connect(("127.0.0.1", port)).await?;
                copy_bidirectional(&mut client, &mut server).await
            });
        }
    });
    own
}

/// A session through a proxy is at rest while the proxy stays the same, and connects anew when
/// the settings lead another way.
#[tokio::test]
async fn a_session_through_a_proxy_is_at_rest() {
    use rocketchat::proxy::{Choice, SignIn, set};
    use rustket_core::session::watch::Senses;
    let mock = MockServer::start().await;
    let address = format!("socks5://127.0.0.1:{}", proxy_to(&mock.url).await);
    // The rules are the process's; the servers of the other tests are on this machine and so
    // are reached directly in any case.
    let by_hand = || Choice::Manual {
        address: address.clone(),
        bypass: String::new(),
        sign_in: SignIn::None,
    };
    set(by_hand());
    let (asked_tx, mut asked) = tokio::sync::mpsc::unbounded_channel();
    let senses = Senses {
        slept: Box::new(move |_| {
            let _ = asked_tx.send(());
            Duration::ZERO
        }),
        local: Box::new(|_, _| Some(Ipv4Addr::LOCALHOST.into())),
    };
    let (tx, mut rx) = tokio::sync::mpsc::channel(runner::EVENT_BUFFER);
    let server = ServerUrl::parse("http://chat.test").unwrap();
    let _runner = tokio::spawn(runner::run_watched(spec(server), tx, senses));
    let (mut connected, mut ticks, mut changed) = (0, 0, false);
    let mut handle = None;
    let watch = async {
        while connected < 2 {
            tokio::select! {
                biased;
                ev = rx.recv() => {
                    let ev = ev.expect("the runner ended");
                    if matches!(connection(&ev), Some(RcConn::Connected)) {
                        connected += 1;
                        assert!(connected == 1 || changed, "after {ticks} ticks");
                    }
                    if let RunnerEvent::Ready(h) = ev {
                        handle = Some(h);
                    }
                }
                _ = asked.recv(), if connected == 1 => {
                    ticks += 1;
                    if ticks == 4 {
                        changed = true;
                        set(by_hand());
                    }
                }
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(120), watch)
        .await
        .expect("no new connection");
    assert!(handle.is_some());
}

#[tokio::test]
async fn start_failure_ends_without_ended() {
    let mock = MockServer::start().await;
    let mut spec = spec(mock.url.clone());
    // The mock logs in as U1: a fatal "different user", reported as Unauthorized.
    spec.credentials = Credentials::new("U2", "T-U2");
    let (_runner, mut rx) = runner::spawn(&tokio::runtime::Handle::current(), spec);
    let first = next(&mut rx).await.unwrap();
    assert!(
        matches!(connection(&first), Some(RcConn::Connecting)),
        "{first:?}"
    );
    match next(&mut rx).await.unwrap() {
        RunnerEvent::StartFailed(e) => assert!(
            matches!(*e, rocketchat::Error::Unauthorized { .. }),
            "{e:?}"
        ),
        other => panic!("expected StartFailed, got {other:?}"),
    }
    assert!(next(&mut rx).await.is_none());
}

#[tokio::test]
async fn dropping_the_handle_cancels_a_start_in_progress() {
    use tokio::io::AsyncReadExt;
    // Accepts connections and never answers: the start waits for the
    // WebSocket handshake (20 s connect timeout).
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let url = ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap();
    let (runner, mut rx) = runner::spawn(&tokio::runtime::Handle::current(), spec(url));
    let first = next(&mut rx).await.unwrap();
    assert!(
        matches!(connection(&first), Some(RcConn::Connecting)),
        "{first:?}"
    );
    let (mut stream, _) = tokio::time::timeout(Duration::from_secs(10), listener.accept())
        .await
        .expect("the runner did not connect")
        .unwrap();
    drop(runner);
    // The connection in progress is dropped with the runner ...
    let mut buf = [0u8; 1024];
    let eof = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
    })
    .await;
    assert!(eof.is_ok(), "the connection stayed open");
    // ... and nothing else is reported.
    assert!(next(&mut rx).await.is_none());
}
