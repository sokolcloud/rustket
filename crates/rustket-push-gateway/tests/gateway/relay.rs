//! Relay-only mode and upstream failures (tests 1 and 6).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustket_push_gateway::Limits;

use crate::support::*;

const ALLOWED_UPSTREAM_HEADERS: [&str; 5] = [
    "host",
    "content-type",
    "content-length",
    "authorization",
    "accept",
];

#[tokio::test]
async fn fixtures_are_relayed_byte_for_byte() {
    let up = Fake::start(|_| Action::status(200)).await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        ..Setup::default()
    })
    .await;
    let mut n = 0;
    for (service, names) in [("gcm", &GCM_FIXTURES[..]), ("apn", &APN_FIXTURES[..])] {
        for name in names {
            let body = foreign(name);
            for auth in [Some("Bearer "), Some("Bearer abc.def"), None] {
                let (status, _) = gw.post(service, auth, &body).await;
                assert_eq!(status, 200, "{name}");
                n += 1;
                let rec = up.records().pop().expect("recorded");
                assert_eq!(rec.method, "POST");
                assert_eq!(rec.path, format!("/push/{service}/send"));
                assert_eq!(rec.body, body, "{name}: exact bytes");
                assert_eq!(rec.header("content-type"), Some(&b"application/json"[..]));
                assert_eq!(
                    rec.header("authorization"),
                    auth.map(str::as_bytes),
                    "{name}"
                );
                for (h, v) in &rec.headers {
                    assert!(
                        ALLOWED_UPSTREAM_HEADERS.contains(&h.as_str()),
                        "forwarded {h}"
                    );
                    assert!(!String::from_utf8_lossy(v).contains("marker"), "{h}");
                }
                assert_eq!(rec.header("accept"), Some(&b"*/*"[..]));
            }
        }
    }
    assert_eq!(up.count(), n);
}

#[tokio::test]
async fn upstream_answers_come_back() {
    let wanted: Arc<Mutex<(u16, Vec<u8>)>> = Arc::new(Mutex::new((200, vec![])));
    let w = wanted.clone();
    let up = Fake::start(move |_| {
        let (s, b) = w.lock().expect("lock").clone();
        Action::Reply {
            status: s,
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: b,
        }
    })
    .await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        ..Setup::default()
    })
    .await;
    let body = fixture("dm.gcm.json");
    for status in [200, 406, 422, 401, 500] {
        let text = format!("{{\"error\":\"status {status}\"}}").into_bytes();
        *wanted.lock().expect("lock") = (status, text.clone());
        let (got, got_body) = gw.post("gcm", Some("Bearer "), &body).await;
        assert_eq!((got, got_body), (status, text));
    }
    // a body over 4 KiB is cut to 4 KiB
    let big: Vec<u8> = (0..10_000u32).map(|i| b'a' + (i % 26) as u8).collect();
    *wanted.lock().expect("lock") = (500, big.clone());
    let (got, got_body) = gw
        .post("apn", Some("Bearer "), &foreign("dm.apn.json"))
        .await;
    assert_eq!(got, 500);
    assert_eq!(got_body, big[..4096].to_vec());
    // a huge body: still cut, and the gateway does not wait for all of it
    *wanted.lock().expect("lock") = (200, vec![b'z'; 8 * 1024 * 1024]);
    let (got, got_body) = gw.post("gcm", None, &body).await;
    assert_eq!(got, 200);
    assert_eq!(got_body.len(), 4096);
}

#[tokio::test]
async fn upstream_unreachable_is_502() {
    let (addr, _held) = closed_addr();
    let gw = start_gateway(Setup {
        upstream: format!("http://{addr}"),
        ..Setup::default()
    })
    .await;
    let (s, b) = gw
        .post("gcm", Some("Bearer "), &fixture("dm.gcm.json"))
        .await;
    assert_eq!(s, 502);
    // the gateway's own text: all that Rocket.Chat writes to its log
    assert!(b.starts_with(b"rustket push gateway: "));
}

#[tokio::test]
async fn upstream_closing_or_not_http_is_502() {
    for action in [0, 1] {
        let up = Fake::start(move |_| {
            if action == 0 {
                Action::Close
            } else {
                Action::Garbage
            }
        })
        .await;
        let gw = start_gateway(Setup {
            upstream: up.url(),
            ..Setup::default()
        })
        .await;
        let (s, _) = gw
            .post("apn", Some("Bearer "), &foreign("dm.apn.json"))
            .await;
        assert_eq!(s, 502);
    }
}

#[tokio::test]
async fn upstream_hanging_past_the_deadline_is_503() {
    let (_open, gate) = tokio::sync::watch::channel(false);
    let up = Fake::start(move |_| Action::Hang(gate.clone())).await;
    let limits = Limits {
        request_deadline: Duration::from_millis(1000),
        outbound_margin: Duration::from_millis(200),
        ..Limits::default()
    };
    let gw = start_gateway(Setup {
        upstream: up.url(),
        limits: Some(limits),
        ..Setup::default()
    })
    .await;
    let started = std::time::Instant::now();
    let (s, _) = gw
        .post("gcm", Some("Bearer "), &fixture("dm.gcm.json"))
        .await;
    assert_eq!(s, 503);
    // the relay stops at the deadline less the margin, well before Rocket.Chat's 20 s
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn the_default_deadline_is_under_rocket_chats_timeout() {
    let d = Limits::default();
    assert_eq!(d.request_deadline, Duration::from_secs(15));
    assert_eq!(d.outbound_margin, Duration::from_millis(500));
    assert_eq!(d.connect_timeout, Duration::from_secs(3));
}

/// A loopback listener whose accept queue is full: further connects get no answer
/// (measured on Linux, where a backlog of 0 queues one connection and drops later SYNs).
#[cfg(target_os = "linux")]
pub async fn full_listener() -> (
    std::net::SocketAddr,
    Vec<tokio::net::TcpStream>,
    tokio::net::TcpListener,
) {
    let sock = tokio::net::TcpSocket::new_v4().expect("socket");
    sock.bind("127.0.0.1:0".parse().expect("addr"))
        .expect("bind");
    let listener = sock.listen(0).expect("listen");
    let addr = listener.local_addr().expect("addr");
    let mut fillers = Vec::new();
    // Fill the queue: connects that complete without accept, until one hangs.
    for _ in 0..16 {
        match tokio::time::timeout(
            Duration::from_millis(300),
            tokio::net::TcpStream::connect(addr),
        )
        .await
        {
            Ok(Ok(s)) => fillers.push(s),
            _ => break,
        }
    }
    (addr, fillers, listener)
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn upstream_connect_is_bounded_by_the_connect_timeout() {
    let (addr, _fillers, _listener) = full_listener().await;
    let limits = Limits {
        connect_timeout: Duration::from_millis(300),
        ..Limits::default()
    };
    let gw = start_gateway(Setup {
        upstream: format!("http://{addr}"),
        limits: Some(limits),
        ..Setup::default()
    })
    .await;
    let started = std::time::Instant::now();
    let (s, _) = gw
        .post("apn", Some("Bearer "), &foreign("dm.apn.json"))
        .await;
    // a connect timeout is a failure to reach the upstream (502), long before the deadline
    assert_eq!(s, 502);
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn redirect_is_not_followed() {
    let up = Fake::start(|r| {
        if r.path.starts_with("/push/") {
            Action::Reply {
                status: 302,
                headers: vec![("Location".into(), "/elsewhere".into())],
                body: b"moved".to_vec(),
            }
        } else {
            Action::status(200)
        }
    })
    .await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        ..Setup::default()
    })
    .await;
    let (s, b) = gw
        .post("gcm", Some("Bearer "), &fixture("dm.gcm.json"))
        .await;
    // Rocket.Chat would follow it itself, and fail without the Location: 502 is retried
    assert_eq!(s, 502);
    assert!(!b.windows(5).any(|w| w == b"moved"));
    assert_eq!(up.count(), 1);
}

#[tokio::test]
async fn statuses_rocket_chat_cannot_use_become_502() {
    for status in [101u16, 301, 307, 999] {
        let up = Fake::start(move |_| Action::body(status, b"x".to_vec())).await;
        let gw = start_gateway(Setup {
            upstream: up.url(),
            ..Setup::default()
        })
        .await;
        let (s, _) = gw
            .post("apn", Some("Bearer "), &foreign("dm.apn.json"))
            .await;
        assert_eq!(s, 502, "{status}");
    }
}

#[tokio::test]
async fn bytes_past_content_length_are_not_relayed() {
    let up = Fake::start(|_| Action::status(200)).await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        ..Setup::default()
    })
    .await;
    let body = foreign("dm.apn.json");
    let mut req = format!(
        "POST {} HTTP/1.1\r\nAuthorization: Bearer \r\nContent-Length: {}\r\n\r\n",
        push_path("apn"),
        body.len()
    )
    .into_bytes();
    req.extend_from_slice(&body);
    req.extend_from_slice(b"EXTRA-BYTES-AFTER-THE-BODY");
    let (s, _) = raw(gw.addr, &req).await;
    assert_eq!(s, 200);
    assert_eq!(up.records()[0].body, body);
}

#[tokio::test]
async fn relay_only_takes_lone_surrogates_as_they_are() {
    let up = Fake::start(|_| Action::status(200)).await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        ..Setup::default()
    })
    .await;
    let b = format!(
        r##"{{"token":"t","options":{{"title":"#r@ud83d...","text":"{}@ud83d...","uniqueId":"w"}}}}"##,
        "x".repeat(236)
    )
    .replace('@', "\\")
    .into_bytes();
    for service in ["gcm", "apn"] {
        assert_eq!(gw.post(service, Some("Bearer "), &b).await.0, 200);
    }
    let recs = up.records();
    assert_eq!(recs.len(), 2);
    assert!(recs.iter().all(|r| r.body == b));
}
