//! The session runner against a local mock server (no Rocket.Chat needed).

#![allow(clippy::unwrap_used, clippy::expect_used)]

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
