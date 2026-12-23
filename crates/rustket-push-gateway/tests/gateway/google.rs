//! Calls to Google: the second try, and the connection that is used again.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use rustket_push_gateway::Limits;
use rustket_push_gateway::cache::Known;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::support::*;

fn req(t: &str) -> Vec<u8> {
    body(t, json!({"title": "t"}))
}

async fn setup(limits: Option<Limits>) -> (Fake, Google, Gw) {
    let up = Fake::start(|_| Action::status(200)).await;
    let google = Google::start().await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        google: Some(google.fake.url()),
        limits,
        ..Setup::default()
    })
    .await;
    (up, google, gw)
}

#[tokio::test]
async fn a_passing_failure_is_tried_once_more() {
    let (up, google, gw) = setup(None).await;
    for (i, passing) in [
        Fcm::Close,
        Fcm::Code(503, "UNAVAILABLE"),
        Fcm::Code(500, "INTERNAL"),
    ]
    .into_iter()
    .enumerate()
    {
        let t = format!("send-{i}");
        gw.cache_set(&t, Known::Ours);
        google.set_send(&t, Fcm::once(passing.clone(), Fcm::Ok));
        assert_eq!(gw.post("gcm", None, &req(&t)).await.0, 200, "{t}");
        assert_eq!(google.sends_for(&t), 2, "{t}");
        // once more, not more often
        google.set_send(&t, passing.clone());
        assert_eq!(gw.post("gcm", None, &req(&t)).await.0, 503, "{t}");
        assert_eq!(google.sends_for(&t), 4, "{t}");
        // a probe too: the token is found ours instead of being relayed
        let t = format!("probe-{i}");
        google.set_probe(&t, Fcm::once(passing, Fcm::Ok));
        assert_eq!(gw.post("gcm", None, &req(&t)).await.0, 200, "{t}");
        assert_eq!((google.probes_for(&t), google.sends_for(&t)), (2, 1));
    }
    assert_eq!(up.count(), 0);
}

#[tokio::test]
async fn other_failures_are_not_tried_again() {
    let (_up, google, gw) = setup(None).await;
    for (i, a) in [
        Fcm::Code(429, "QUOTA_EXCEEDED"),
        Fcm::Code(401, "THIRD_PARTY_AUTH_ERROR"),
        Fcm::Raw(403, b"{}".to_vec()),
    ]
    .into_iter()
    .enumerate()
    {
        let t = format!("final-{i}");
        gw.cache_set(&t, Known::Ours);
        google.set_send(&t, Fcm::once(a, Fcm::Ok));
        assert_eq!(gw.post("gcm", None, &req(&t)).await.0, 503, "{t}");
        assert_eq!(google.sends_for(&t), 1, "{t}");
    }
}

#[tokio::test]
async fn no_second_try_with_little_time_left() {
    let (_up, google, gw) = setup(Some(Limits {
        request_deadline: Duration::from_millis(4900),
        ..quick_limits()
    }))
    .await;
    gw.cache_set("late", Known::Ours);
    google.set_send("late", Fcm::once(Fcm::Close, Fcm::Ok));
    assert_eq!(gw.post("gcm", None, &req("late")).await.0, 503);
    assert_eq!(google.sends_for("late"), 1);
}

/// A connect timeout is a failed connection, which is tried again, not an answer that
/// did not come in time.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_connect_timeout_is_a_failed_connection() {
    use rustket_push_gateway::gateway::ProbeReport;
    let (addr, _fillers, _listener) = crate::relay::full_listener().await;
    let google = Google::start().await;
    let gw = start_gateway(Setup {
        upstream: "http://127.0.0.1:9".into(),
        google: Some(google.fake.url()),
        api_base: Some(format!("http://{addr}")),
        limits: Some(Limits {
            connect_timeout: Duration::from_millis(300),
            ..quick_limits()
        }),
        ..Setup::default()
    })
    .await;
    assert_eq!(
        gw.gateway.probe_token("t").await,
        ProbeReport::Unknown("network-error")
    );
}

/// With the binary's own limits a probe whose connect timed out (3 s) is made again.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_probe_is_tried_again_after_a_connect_timeout() {
    let (addr, _fillers, _listener) = crate::relay::full_listener().await;
    let up = Fake::start(|_| Action::status(200)).await;
    let google = Google::start().await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        google: Some(google.fake.url()),
        api_base: Some(format!("http://{addr}")),
        limits: Some(Limits::default()),
        ..Setup::default()
    })
    .await;
    gw.gateway.warm_up().await;
    let started = std::time::Instant::now();
    assert_eq!(gw.post("gcm", None, &req("syn")).await.0, 200);
    assert_eq!(up.count(), 1);
    // one try ends after 3 s, the second at the end of the probe's time, 6.5 s
    assert!(
        started.elapsed() > Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

/// Serves keep-alive connections whose chunked answers end a moment after the rest.
async fn late_end(mut s: TcpStream) {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let (path, end) = loop {
            if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..p]).to_ascii_lowercase();
                let len: usize = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0);
                if buf.len() >= p + 4 + len {
                    let path = head.split(' ').nth(1).unwrap_or("").to_string();
                    break (path, p + 4 + len);
                }
            }
            match s.read(&mut chunk).await {
                Ok(0) | Err(_) => return,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
            }
        };
        buf.drain(..end);
        let answer = if path == "/token" {
            json!({"access_token": "ya29.late", "expires_in": 3600}).to_string()
        } else {
            json!({"name": "projects/p/messages/1"}).to_string()
        };
        let first = format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{answer}\r\n",
            answer.len()
        );
        if s.write_all(first.as_bytes()).await.is_err() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
        if s.write_all(b"0\r\n\r\n").await.is_err() {
            return;
        }
    }
}

#[tokio::test]
async fn a_success_leaves_its_connection_usable() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let google = format!("http://{}", listener.local_addr().expect("addr"));
    let connections = Arc::new(AtomicUsize::new(0));
    let n = connections.clone();
    let server = tokio::spawn(async move {
        while let Ok((s, _)) = listener.accept().await {
            let _ = s.set_nodelay(true);
            n.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(late_end(s));
        }
    });
    let gw = start_gateway(Setup {
        upstream: "http://127.0.0.1:9".into(),
        google: Some(google),
        ..Setup::default()
    })
    .await;
    gw.cache_set("again", Known::Ours);
    for _ in 0..20 {
        assert_eq!(gw.post("gcm", None, &req("again")).await.0, 200);
    }
    // one, and room for a push that comes before the connection is back in its pool
    let n = connections.load(Ordering::SeqCst);
    assert!(n <= 5, "{n} connections for 20 sends");
    server.abort();
}
