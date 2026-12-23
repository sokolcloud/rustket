//! Inbound routes and bounds (test 5).

use std::sync::Arc;
use std::time::Duration;

use rustket_push_gateway::Limits;
use rustket_push_gateway::limits::{MAX_BODY_BYTES, MAX_IN_WORK};
use serde_json::json;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;

use crate::support::*;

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
async fn unknown_paths_are_404_and_send_nothing() {
    let (up, google, gw) = setup(None).await;
    let body = fixture("dm.gcm.json");
    let upper = SECRET.to_ascii_uppercase();
    let lower = SECRET.to_ascii_lowercase();
    let paths = vec![
        "/k/wrong-secret-0123456789abcdefghijklmn/push/gcm/send".to_string(),
        format!("/k/{upper}/push/gcm/send"),
        format!("/k/{lower}/push/gcm/send"),
        format!("/k/{SECRET}x/push/gcm/send"),
        format!("/k/{}/push/gcm/send", &SECRET[..SECRET.len() - 1]),
        format!("/k/{SECRET}/push/gcm/send/extra"),
        format!("/k/{SECRET}/push/gcm/send/"),
        format!("/k/{SECRET}/extra/push/gcm/send"),
        format!("/k/{SECRET}/push/fcm/send"),
        format!("/k/{SECRET}/push/gcm/send?x=1"),
        format!("/k/{SECRET}"),
        format!("/k/{SECRET}/"),
        format!("/{SECRET}/push/gcm/send"),
        "/push/gcm/send".to_string(),
        "/".to_string(),
        "/healthz/x".to_string(),
        "/k/wrong-secret-0123456789abcdefghijklmn/push/apn/send".to_string(),
        format!("/k/{upper}/push/apn/send"),
        format!("/k/{}/push/apn/send", &SECRET[..SECRET.len() - 1]),
        format!("/k/{SECRET}/push/apn/send/"),
        "/push/apn/send".to_string(),
    ];
    for p in &paths {
        let (s, b) = post_raw(gw.addr, p, Some(b"Bearer "), &body).await;
        // the same text for all: it does not tell a wrong secret from another path
        let text =
            "rustket push gateway: unknown address (check the path secret and a trailing slash)";
        assert_eq!((s, b), (404, text.as_bytes().to_vec()), "{p}");
        let get = format!("GET {p} HTTP/1.1\r\nHost: x\r\n\r\n");
        assert_eq!(raw(gw.addr, get.as_bytes()).await.0, 404, "GET {p}");
    }
    assert_eq!(up.count() + google.fake.count(), 0);
}

#[tokio::test]
async fn methods_and_health() {
    let (up, _google, gw) = setup(None).await;
    let (s, b) = raw(gw.addr, b"GET /healthz HTTP/1.1\r\nHost: x\r\n\r\n").await;
    assert_eq!((s, b), (200, b"ok".to_vec()));
    assert_eq!(
        raw(
            gw.addr,
            b"POST /healthz HTTP/1.1\r\nContent-Length: 0\r\n\r\n"
        )
        .await
        .0,
        405
    );
    for m in ["GET", "PUT", "DELETE", "HEAD"] {
        let r = format!("{m} {} HTTP/1.1\r\nHost: x\r\n\r\n", push_path("gcm"));
        assert_eq!(raw(gw.addr, r.as_bytes()).await.0, 405, "{m}");
    }
    assert_eq!(up.count(), 0);
}

#[tokio::test]
async fn body_over_the_limit_is_413_without_reading_it() {
    let (up, _google, gw) = setup(None).await;
    let mut s = TcpStream::connect(gw.addr).await.expect("connect");
    let head = format!(
        "POST {} HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
        push_path("gcm"),
        MAX_BODY_BYTES + 1
    );
    s.write_all(head.as_bytes()).await.expect("head");
    s.write_all(&[b'{'; 1000]).await.expect("part");
    // The rest is never sent; the answer comes anyway.
    let (status, _) = read_answer(&mut s).await;
    assert_eq!(status, 413);
    // exactly the limit is read
    let mut big = br#"{"token":"t","options":{"x":""#.to_vec();
    let tail = br#""}}"#;
    big.resize(MAX_BODY_BYTES - tail.len(), b'a');
    big.extend_from_slice(tail);
    assert_eq!(gw.post("apn", None, &big).await.0, 200);
    assert_eq!(up.count(), 1);
}

#[tokio::test]
async fn slow_body_times_out() {
    let limits = Limits {
        body_read_timeout: Duration::from_millis(300),
        ..Limits::default()
    };
    let (up, _google, gw) = setup(Some(limits)).await;
    let mut s = TcpStream::connect(gw.addr).await.expect("connect");
    let head = format!(
        "POST {} HTTP/1.1\r\nContent-Length: 100\r\n\r\n{{\"tok",
        push_path("gcm")
    );
    s.write_all(head.as_bytes()).await.expect("head");
    let (status, _) = read_answer(&mut s).await;
    assert_eq!(status, 408);
    assert_eq!(up.count(), 0);
}

#[tokio::test]
async fn slow_head_is_closed() {
    let limits = Limits {
        head_read_timeout: Duration::from_millis(300),
        ..Limits::default()
    };
    let (_up, _google, gw) = setup(Some(limits)).await;
    let mut s = TcpStream::connect(gw.addr).await.expect("connect");
    s.write_all(b"POST /k/").await.expect("part");
    // closed without an answer, soon after the head timeout (not by the client giving up)
    let mut out = Vec::new();
    let read = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::io::AsyncReadExt::read_to_end(&mut s, &mut out),
    )
    .await;
    assert!(
        read.is_ok(),
        "the gateway did not close the connection in time"
    );
    assert!(out.is_empty(), "closed without an answer");
}

#[tokio::test]
async fn the_default_head_timeout_is_five_seconds() {
    assert_eq!(Limits::default().head_read_timeout, Duration::from_secs(5));
}

fn push_request() -> Vec<u8> {
    let body = fixture("dm.apn.json");
    let mut req = format!(
        "POST {} HTTP/1.1\r\nContent-Length: {}\r\n\r\n",
        push_path("apn"),
        body.len()
    )
    .into_bytes();
    req.extend_from_slice(&body);
    req
}

/// Limits under which a connection without a head goes only when it is made to.
fn cap(max_connections: usize) -> Limits {
    Limits {
        max_connections,
        head_read_timeout: Duration::from_secs(600),
        ..Limits::default()
    }
}

#[tokio::test]
async fn a_connection_over_the_cap_takes_the_place_of_the_oldest_silent_one() {
    let (up, _google, gw) = setup(Some(cap(4))).await;
    let mut idle = Vec::new();
    for i in 0..4 {
        let mut s = TcpStream::connect(gw.addr).await.expect("connect");
        // a part of a head is as good as none
        if i % 2 == 0 {
            s.write_all(b"POST /k/").await.expect("part");
        }
        idle.push(s);
    }
    assert_eq!(raw(gw.addr, &push_request()).await.0, 200);
    // the oldest is told to try again: it could be a Rocket.Chat server slow to write
    let mut oldest = idle.remove(0);
    assert_eq!(read_answer(&mut oldest).await.0, 503);
    // the others were left alone: each can still send its request
    for (i, mut s) in idle.into_iter().enumerate() {
        let request = push_request();
        let sent = if i % 2 == 0 { 0 } else { "POST /k/".len() };
        s.write_all(&request[sent..]).await.expect("request");
        assert_eq!(read_answer(&mut s).await.0, 200, "{i}");
    }
    assert_eq!(up.count(), 4);
}

#[tokio::test]
async fn a_push_passes_a_thousand_silent_connections() {
    let (up, _google, gw) = setup(Some(cap(64))).await;
    let all = async {
        // Only the newest are kept: the gateway has closed the others, and the test's
        // process may open few files.
        let mut silent = std::collections::VecDeque::new();
        for i in 0..1000 {
            silent.push_back(TcpStream::connect(gw.addr).await.expect("connect"));
            if silent.len() > 200 {
                silent.pop_front();
            }
            if i % 100 == 99 {
                assert_eq!(raw(gw.addr, &push_request()).await.0, 200, "after {i}");
            }
        }
        // the newest of them still has its place
        let mut newest = silent.pop_back().expect("one");
        newest.write_all(&push_request()).await.expect("request");
        assert_eq!(read_answer(&mut newest).await.0, 200);
    };
    tokio::time::timeout(WAIT * 3, all).await.expect("in time");
    assert_eq!(up.count(), 11);
}

/// The binary with fewer files than its connection cap, as in a container: it takes fewer
/// connections instead of running out, and a flood leaves one line in the log.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn pushes_pass_silent_connections_with_few_files() {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let up = Fake::start(|_| Action::status(200)).await;
    let dir = temp_dir();
    let config = dir.join("gateway.toml");
    std::fs::write(
        &config,
        format!(
            "listen = \"127.0.0.1:0\"\npath_secret = \"{SECRET}\"\nupstream = \"{}\"\n",
            up.url()
        ),
    )
    .expect("config");
    struct Killed(std::process::Child);
    impl Drop for Killed {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let child = std::process::Command::new("sh")
        .args(["-c", "ulimit -n 120 && exec \"$0\" \"$1\""])
        .arg(env!("CARGO_BIN_EXE_rustket-push-gateway"))
        .arg(&config)
        .env("RUSTKET_PUSH_GATEWAY_LOG", "info")
        .stderr(std::process::Stdio::from(
            std::fs::File::create(dir.join("log")).expect("log"),
        ))
        .spawn()
        .map(Killed)
        .expect("spawn");
    let read_log = || std::fs::read_to_string(dir.join("log")).unwrap_or_default();
    let all = async {
        let addr: std::net::SocketAddr = loop {
            let log = read_log();
            if let Some((_, rest)) = log.split_once("listen=")
                && let Some((addr, _)) = rest.split_once(char::is_whitespace)
            {
                break addr.parse().expect("addr");
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        let mut silent = Vec::new();
        for i in 0..300 {
            let mut s = TcpStream::connect(addr).await.expect("connect");
            let part = format!("POST /k/{SECRET}/push");
            // it may be closed already
            let _ = s.write_all(part.as_bytes()).await;
            silent.push(s);
            if i % 50 == 49 {
                assert_eq!(raw(addr, &push_request()).await.0, 200, "after {i}");
            }
        }
        // the first was told; its line comes from the same moment
        let mut told = String::new();
        let _ = BufReader::new(&mut silent[0]).read_line(&mut told).await;
        assert!(told.starts_with("HTTP/1.1 503 "), "{told}");
    };
    let done = tokio::time::timeout(WAIT * 3, all).await;
    drop(child);
    let log = read_log();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(done.is_ok(), "in time: {log}");
    assert!(log.contains("files=120 connections=8"), "{log}");
    assert!(!log.contains("accept failed"), "{log}");
    // one line within a minute, whatever the number closed
    let closed: Vec<&str> = log
        .lines()
        .filter(|l| l.contains("closing the oldest"))
        .collect();
    assert_eq!(closed.len(), 1, "{log}");
    assert!(closed[0].contains("WARN") && closed[0].contains("peer=127.0.0.1 count=1"));
    assert!(!log.contains(SECRET) && !log.contains("/k/"), "{log}");
}

/// Clients without the path secret whose request was refused, the rest of it never sent.
#[tokio::test]
async fn refused_requests_hold_no_place_either() {
    let (up, _google, gw) = setup(Some(cap(4))).await;
    let all = async {
        let mut refused = Vec::new();
        for i in 0..200 {
            let (head, status) = match i % 3 {
                0 => ("POST /x HTTP/1.1\r\nContent-Length: 1000\r\n\r\n", 404),
                1 => ("GET /healthz HTTP/1.1\r\nContent-Length: 1000\r\n\r\n", 200),
                _ => ("NOT HTTP AT ALL\r\n\r\n", 400),
            };
            let mut s = TcpStream::connect(gw.addr).await.expect("connect");
            s.write_all(head.as_bytes()).await.expect("head");
            assert_eq!(read_answer(&mut s).await.0, status, "{i}");
            refused.push(s);
        }
        assert_eq!(raw(gw.addr, &push_request()).await.0, 200);
    };
    // were each to keep its place while its rest is waited for, this took 50 s
    tokio::time::timeout(WAIT * 2, all).await.expect("in time");
    assert_eq!(up.count(), 1);
}

#[tokio::test]
async fn a_connection_in_work_is_not_closed_for_another() {
    let (open, gate) = tokio::sync::watch::channel(false);
    let up = Fake::start(move |_| Action::Hang(gate.clone())).await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        limits: Some(cap(4)),
        ..Setup::default()
    })
    .await;
    let addr = gw.addr;
    let tasks: Vec<_> = (0..4)
        .map(|_| tokio::spawn(async move { raw(addr, &push_request()).await.0 }))
        .collect();
    up.wait_count(4).await;
    // While the four hold every slot, the fifth is neither served nor reset.
    let mut s = TcpStream::connect(addr).await.expect("connect");
    s.write_all(&push_request()).await.expect("request");
    let early = tokio::time::timeout(
        Duration::from_millis(300),
        tokio::io::AsyncReadExt::read(&mut s, &mut [0u8]),
    )
    .await;
    assert!(early.is_err(), "answered or closed: {early:?}");
    assert_eq!(up.count(), 4);
    open.send(true).expect("open");
    for t in tasks {
        assert_eq!(t.await.expect("task"), 200);
    }
    assert_eq!(read_answer(&mut s).await.0, 200);
}

/// The gateway runs only when this test waits: it finds all the connections at once and
/// asks each to go before it has read its head.
#[tokio::test]
async fn a_whole_head_not_read_yet_keeps_its_place() {
    let (up, _google, gw) = setup(Some(cap(1))).await;
    let clients: Vec<_> = (0..20)
        .map(|_| {
            let mut s = std::net::TcpStream::connect(gw.addr).expect("connect");
            std::io::Write::write_all(&mut s, &push_request()).expect("request");
            s.set_nonblocking(true).expect("nonblocking");
            s
        })
        .collect();
    for (i, s) in clients.into_iter().enumerate() {
        let mut s = TcpStream::from_std(s).expect("stream");
        assert_eq!(read_answer(&mut s).await.0, 200, "{i}");
    }
    assert_eq!(up.count(), 20);
}

#[tokio::test]
async fn peers_outside_allow_from_are_closed_unread() {
    let up = Fake::start(|_| Action::status(200)).await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        allow_from: Some(vec!["10.0.0.0/8".into(), "::1".into()]),
        limits: Some(Limits {
            max_connections: 1,
            ..Limits::default()
        }),
        ..Setup::default()
    })
    .await;
    // more refused peers than slots: none keeps one
    for _ in 0..3 {
        let (s, _) = gw.post("apn", None, &fixture("dm.apn.json")).await;
        assert_eq!(s, 0, "closed without an answer");
    }
    assert_eq!(up.count(), 0);
    let gw = start_gateway(Setup {
        upstream: up.url(),
        allow_from: Some(vec!["127.0.0.0/8".into()]),
        ..Setup::default()
    })
    .await;
    assert_eq!(gw.post("apn", None, &fixture("dm.apn.json")).await.0, 200);
    // the same written IPv4-mapped
    for entry in ["::ffff:127.0.0.1", "::ffff:127.0.0.0/104"] {
        let gw = start_gateway(Setup {
            upstream: up.url(),
            allow_from: Some(vec![entry.into()]),
            ..Setup::default()
        })
        .await;
        assert_eq!(
            gw.post("apn", None, &fixture("dm.apn.json")).await.0,
            200,
            "{entry}"
        );
    }
}

#[tokio::test]
async fn head_bounds_and_framing() {
    let (up, _google, gw) = setup(None).await;
    let mut big = format!("POST {} HTTP/1.1\r\nX: ", push_path("gcm")).into_bytes();
    big.extend(std::iter::repeat_n(b'a', 20_000));
    big.extend_from_slice(b"\r\n\r\n");
    assert_eq!(raw(gw.addr, &big).await.0, 431);
    let chunked = format!(
        "POST {} HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{{}}\r\n0\r\n\r\n",
        push_path("gcm")
    );
    assert_eq!(raw(gw.addr, chunked.as_bytes()).await.0, 411);
    let no_length = format!("POST {} HTTP/1.1\r\n\r\n", push_path("gcm"));
    assert_eq!(raw(gw.addr, no_length.as_bytes()).await.0, 411);
    assert_eq!(raw(gw.addr, b"NOT HTTP AT ALL\r\n\r\n").await.0, 400);
    assert_eq!(up.count(), 0);
}

#[tokio::test]
async fn bad_bodies_are_422() {
    let (up, google, gw) = setup(None).await;
    let bodies: Vec<Vec<u8>> = vec![
        b"not json".to_vec(),
        b"".to_vec(),
        br#"{"options":{}}"#.to_vec(),
        br#"{"token":"","options":{}}"#.to_vec(),
        body(&"t".repeat(5000), json!({})),
        br#"{"token":"t","options":"x"}"#.to_vec(),
        br#"{"token":"t","options":null}"#.to_vec(),
        br#"{"token":"t"}"#.to_vec(),
        br#"["t"]"#.to_vec(),
    ];
    for b in &bodies {
        for service in ["gcm", "apn"] {
            assert_eq!(
                gw.post(service, None, b).await.0,
                422,
                "{}",
                String::from_utf8_lossy(b)
            );
        }
    }
    assert_eq!(up.count() + google.fake.count(), 0);
    // unknown fields anywhere are fine
    let b = br#"{"token":"t","options":{"new":1},"extra":[1]}"#;
    assert_eq!(gw.post("apn", None, b).await.0, 200);
}

#[tokio::test]
async fn foreign_workspace_is_401() {
    let up = Fake::start(|_| Action::status(200)).await;
    let google = Google::start().await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        google: Some(google.fake.url()),
        workspaces: Some(vec!["670e0291-7a41-4da6-89cd-fd31cc837a12".into()]),
        ..Setup::default()
    })
    .await;
    assert_eq!(
        gw.post("gcm", Some("Bearer "), &fixture("dm.gcm.json"))
            .await
            .0,
        200
    );
    assert_eq!(
        gw.post("apn", Some("Bearer "), &fixture("dm.apn.json"))
            .await
            .0,
        200
    );
    let calls = up.count() + google.fake.count();
    for opts in [
        json!({"uniqueId": "other"}),
        json!({}),
        json!({"uniqueId": 5}),
    ] {
        for service in ["gcm", "apn"] {
            let (s, b) = gw
                .post(service, Some("Bearer "), &body("w-t", opts.clone()))
                .await;
            assert_eq!(s, 401);
            let text = String::from_utf8(b).expect("text");
            assert!(text.contains("workspaces") && !text.contains("other"));
        }
    }
    assert_eq!(up.count() + google.fake.count(), calls);
}

#[tokio::test]
async fn the_257th_request_is_503_at_once() {
    let (open, gate) = tokio::sync::watch::channel(false);
    let up = Fake::start(move |_| Action::Hang(gate.clone())).await;
    let gw = Arc::new(
        start_gateway(Setup {
            upstream: up.url(),
            ..Setup::default()
        })
        .await,
    );
    let body = Arc::new(fixture("dm.apn.json"));
    let mut tasks = Vec::new();
    for _ in 0..MAX_IN_WORK {
        let (gw, body) = (gw.clone(), body.clone());
        tasks.push(tokio::spawn(
            async move { gw.post("apn", None, &body).await.0 },
        ));
    }
    up.wait_count(MAX_IN_WORK).await;
    // the 257th: 503 without its body being read
    let mut s = TcpStream::connect(gw.addr).await.expect("connect");
    let head = format!(
        "POST {} HTTP/1.1\r\nContent-Length: 1000\r\n\r\n",
        push_path("apn")
    );
    s.write_all(head.as_bytes()).await.expect("head");
    let (status, _) = read_answer(&mut s).await;
    assert_eq!(status, 503);
    // health is not counted
    assert_eq!(raw(gw.addr, b"GET /healthz HTTP/1.1\r\n\r\n").await.0, 200);
    open.send(true).expect("open");
    for t in tasks {
        assert_eq!(t.await.expect("task"), 200);
    }
    assert_eq!(up.count(), MAX_IN_WORK);
    // and the slots are free again
    assert_eq!(gw.post("apn", None, &body).await.0, 200);
}

#[tokio::test]
async fn whole_handling_is_bounded() {
    let (_open, gate) = tokio::sync::watch::channel(false);
    let up = Fake::start(move |_| Action::Hang(gate.clone())).await;
    let limits = Limits {
        request_deadline: Duration::from_millis(500),
        outbound_margin: Duration::ZERO,
        ..Limits::default()
    };
    let gw = start_gateway(Setup {
        upstream: up.url(),
        limits: Some(limits),
        ..Setup::default()
    })
    .await;
    let started = std::time::Instant::now();
    assert_eq!(gw.post("gcm", None, &fixture("dm.gcm.json")).await.0, 503);
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn a_stop_answers_what_is_left_503_at_the_end_of_its_grace() {
    let (_open, gate) = tokio::sync::watch::channel(false);
    let up = Fake::start(move |_| Action::Hang(gate.clone())).await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        limits: Some(Limits {
            shutdown_grace: Duration::from_millis(300),
            ..Limits::default()
        }),
        ..Setup::default()
    })
    .await;
    let addr = gw.addr;
    let b = fixture("dm.apn.json");
    let pending = tokio::spawn(async move { post_raw(addr, &push_path("apn"), None, &b).await.0 });
    up.wait_count(1).await;
    let started = std::time::Instant::now();
    let stopping = tokio::spawn(gw.stop());
    assert_eq!(pending.await.expect("task"), 503);
    assert!(started.elapsed() < Duration::from_secs(5));
    tokio::time::timeout(WAIT, stopping)
        .await
        .expect("stopped")
        .expect("task");
}

#[tokio::test]
async fn the_default_grace_outlasts_the_deadline() {
    let d = Limits::default();
    assert_eq!(
        d.shutdown_grace,
        d.request_deadline + Duration::from_secs(3)
    );
}

#[tokio::test]
async fn expect_continue_is_answered() {
    let (up, _google, gw) = setup(None).await;
    let b = fixture("dm.apn.json");
    let mut s = TcpStream::connect(gw.addr).await.expect("connect");
    let head = format!(
        "POST {} HTTP/1.1\r\nExpect: 100-continue\r\nContent-Length: {}\r\n\r\n",
        push_path("apn"),
        b.len()
    );
    s.write_all(head.as_bytes()).await.expect("head");
    let mut first = [0u8; 25];
    tokio::io::AsyncReadExt::read_exact(&mut s, &mut first)
        .await
        .expect("100");
    assert_eq!(&first, b"HTTP/1.1 100 Continue\r\n\r\n");
    s.write_all(&b).await.expect("body");
    assert_eq!(read_answer(&mut s).await.0, 200);
    assert_eq!(up.records()[0].body, b);
}

const HEALTH: &[u8] = b"GET /healthz HTTP/1.1\r\n\r\n";

#[tokio::test]
async fn stop_lets_requests_in_flight_end() {
    let (open, gate) = tokio::sync::watch::channel(false);
    let up = Fake::start(move |_| Action::Hang(gate.clone())).await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        limits: Some(Limits {
            head_read_timeout: Duration::from_secs(60),
            ..Limits::default()
        }),
        ..Setup::default()
    })
    .await;
    let addr = gw.addr;
    let b = fixture("dm.apn.json");
    let body = b.clone();
    let pending =
        tokio::spawn(async move { post_raw(addr, &push_path("apn"), None, &body).await.0 });
    up.wait_count(1).await;
    // one that never sends a request
    let _idle = TcpStream::connect(addr).await.expect("connect");
    let stopping = tokio::spawn(gw.stop());
    // the port stays open: once stopping, everything new is answered 503
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        match raw(addr, HEALTH).await.0 {
            200 => assert!(tokio::time::Instant::now() < deadline, "not stopping"),
            s => {
                assert_eq!(s, 503);
                break;
            }
        }
    }
    let (s, text) = post_raw(addr, &push_path("apn"), None, &b).await;
    assert_eq!(
        (s, &text[..]),
        (503, &b"rustket push gateway: stopping"[..])
    );
    // its body is not waited for
    let mut unsent = TcpStream::connect(addr).await.expect("connect");
    let head = format!(
        "POST {} HTTP/1.1\r\nContent-Length: 1000\r\n\r\n",
        push_path("apn")
    );
    unsent.write_all(head.as_bytes()).await.expect("head");
    assert_eq!(read_answer(&mut unsent).await.0, 503);
    assert_eq!(up.count(), 1);
    assert!(!pending.is_finished());
    // late requests, one after another, and the idle connection do not prolong the stop
    let late = tokio::spawn(async move {
        loop {
            let Ok(mut s) = TcpStream::connect(addr).await else {
                return;
            };
            let _ = s.write_all(HEALTH).await;
            let _ = read_answer(&mut s).await;
        }
    });
    let started = std::time::Instant::now();
    open.send(true).expect("open");
    assert_eq!(pending.await.expect("task"), 200);
    stopping.await.expect("task");
    assert!(started.elapsed() < WAIT, "stopped by itself");
    // then the port is closed
    tokio::time::timeout(WAIT, late)
        .await
        .expect("port closed")
        .expect("task");
}

#[tokio::test]
async fn a_stop_with_nothing_in_work_closes_at_once() {
    let (_up, _google, gw) = setup(None).await;
    let addr = gw.addr;
    let started = std::time::Instant::now();
    gw.stop().await;
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(TcpStream::connect(addr).await.is_err());
}

/// A connection that never sends anything keeps the stop waiting for a moment: the port
/// is open during it.
#[tokio::test]
async fn the_port_stays_open_for_the_last_moment_of_a_stop() {
    let (open, gate) = tokio::sync::watch::channel(false);
    let up = Fake::start(move |_| Action::Hang(gate.clone())).await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        ..Setup::default()
    })
    .await;
    let addr = gw.addr;
    let b = fixture("dm.apn.json");
    let pending = tokio::spawn(async move { post_raw(addr, &push_path("apn"), None, &b).await.0 });
    up.wait_count(1).await;
    let _idle = TcpStream::connect(addr).await.expect("connect");
    let stopping = tokio::spawn(gw.stop());
    let deadline = tokio::time::Instant::now() + WAIT;
    while raw(addr, HEALTH).await.0 != 503 {
        assert!(tokio::time::Instant::now() < deadline, "not stopping");
    }
    open.send(true).expect("open");
    assert_eq!(pending.await.expect("task"), 200);
    let ended = std::time::Instant::now();
    let mut last = Duration::ZERO;
    while let Ok(mut s) = TcpStream::connect(addr).await {
        let _ = s.write_all(HEALTH).await;
        if read_answer(&mut s).await.0 == 503 {
            last = ended.elapsed();
        }
        assert!(ended.elapsed() < WAIT, "stopped by itself");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(last > Duration::from_millis(300), "{last:?}");
    stopping.await.expect("task");
}
