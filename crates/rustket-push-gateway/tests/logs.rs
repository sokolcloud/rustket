//! What is never logged (test 8): a capturing subscriber at `trace` over every route.
//!
//! Its own test binary with one test: the subscriber is the global default, so every
//! thread's lines are captured and no other test's threads race the callsite cache.

#[path = "gateway/support.rs"]
mod support;

use std::io::Write;
use std::sync::{Arc, Mutex};

use rustket_push_gateway::cache::Known;
use serde_json::json;
use tracing_subscriber::fmt::MakeWriter;

use support::*;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("lock").extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for Capture {
    type Writer = Capture;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

const TOKEN: &str = "TOKENMARKER";
const AUTH: &str = "Bearer AUTHMARKER-workspace-credential";
const TITLE: &str = "TITLEMARKER";
const TEXT: &str = "TEXTMARKER";
const ID: &str = "IDMARKER";

fn options(n: &str) -> serde_json::Value {
    json!({
        "title": format!("{TITLE}-{n}"),
        "text": format!("{TEXT}-{n}"),
        "userId": format!("{ID}-user"),
        "payload": {"host": "http://h/", "messageId": format!("{ID}-msg"), "rid": format!("{ID}-room"),
            "name": format!("{ID}-roomname"), "sender": {"_id": format!("{ID}-sender"), "username": format!("{ID}-u")}},
        "uniqueId": "w"
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_secret_reaches_a_log_line() {
    let capture = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(capture.clone())
        .with_ansi(false)
        .finish();
    tracing::subscriber::set_global_default(subscriber).expect("the only subscriber");

    let up = Fake::start(|r| {
        let t = serde_json::from_slice::<serde_json::Value>(&r.body)
            .ok()
            .and_then(|v| v["token"].as_str().map(str::to_string))
            .unwrap_or_default();
        if t.ends_with("-down") {
            Action::Close
        } else if t.ends_with("-hang") {
            Action::Delay(
                std::time::Duration::from_secs(5),
                Box::new(Action::status(200)),
            )
        } else if t.ends_with("-401") {
            Action::body(401, format!("echo {t}").into_bytes())
        } else if t.ends_with("-403") {
            Action::body(403, format!("echo {t}").into_bytes())
        } else if t.ends_with("-422") {
            Action::body(422, format!("echo {t}").into_bytes())
        } else if t.ends_with("-500") {
            Action::body(500, format!("echo {t}").into_bytes())
        } else if t.ends_with("-406") {
            Action::body(406, format!("echo {t}").into_bytes())
        } else {
            Action::body(200, format!("echo {t}").into_bytes())
        }
    })
    .await;
    let google = Google::start().await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        google: Some(google.fake.url()),
        ..Setup::default()
    })
    .await;
    let relay_only = start_gateway(Setup {
        upstream: up.url(),
        ..Setup::default()
    })
    .await;
    let tok = |n: &str| format!("{TOKEN}-{n}");

    // relay only, and the upstream unreachable
    relay_only
        .post("gcm", Some(AUTH), &body(&tok("ro"), options("ro")))
        .await;
    relay_only
        .post("gcm", Some(AUTH), &body(&tok("ro-down"), options("ro")))
        .await;
    // apn
    gw.post("apn", Some(AUTH), &body(&tok("apn"), options("apn")))
        .await;
    // probe: ours, then cached ours
    gw.post("gcm", Some(AUTH), &body(&tok("ours"), options("ours")))
        .await;
    gw.post("gcm", Some(AUTH), &body(&tok("ours"), options("ours2")))
        .await;
    // probe: not ours (relayed), then cached not ours
    google.set_probe(&tok("foreign-406"), Fcm::Code(404, "UNREGISTERED"));
    gw.post("gcm", Some(AUTH), &body(&tok("foreign-406"), options("f")))
        .await;
    gw.post("gcm", Some(AUTH), &body(&tok("foreign-406"), options("f2")))
        .await;
    // an hour later the next classification brings the counts line
    gw.clock.advance(3600);
    gw.post("gcm", Some(AUTH), &body(&tok("ours-later"), options("l")))
        .await;
    // within the hour: no new line; an hour later: the next one
    gw.post("gcm", Some(AUTH), &body(&tok("ours-later2"), options("l")))
        .await;
    gw.clock.advance(3600);
    gw.post("gcm", Some(AUTH), &body(&tok("ours-later3"), options("l")))
        .await;
    // probe unknown: relayed unsure
    google.set_probe(&tok("unsure-406"), Fcm::Code(503, "UNAVAILABLE"));
    gw.post("gcm", Some(AUTH), &body(&tok("unsure-406"), options("u")))
        .await;
    // each send failure
    for (i, a) in [
        Fcm::Code(404, "UNREGISTERED"),
        Fcm::Code(403, "SENDER_ID_MISMATCH"),
        Fcm::Code(400, "INVALID_ARGUMENT"),
        Fcm::Code(500, "INTERNAL"),
        Fcm::Raw(401, format!("{{\"echo\":\"{}\"}}", tok("x")).into_bytes()),
        Fcm::Close,
    ]
    .into_iter()
    .enumerate()
    {
        let t = tok(&format!("send-{i}"));
        gw.cache_set(&t, Known::Ours);
        google.set_send(&t, a);
        gw.post("gcm", Some(AUTH), &body(&t, options("s"))).await;
    }
    // token refresh failed
    google.set_token_mode(TokenMode::Fail(500));
    gw.clock.advance(4000);
    gw.cache_set(&tok("norefresh"), Known::Ours);
    gw.post("gcm", Some(AUTH), &body(&tok("norefresh"), options("n")))
        .await;
    // wrong paths: one line a minute, with the peer and the count between
    for _ in 0..3 {
        post_raw(
            relay_only.addr,
            &format!("/k/{SECRET}//push/gcm/send"),
            Some(AUTH.as_bytes()),
            b"{}",
        )
        .await;
    }
    relay_only.clock.advance(60);
    raw(
        relay_only.addr,
        format!("GET /k/{SECRET}y/push/gcm/send HTTP/1.1\r\n\r\n").as_bytes(),
    )
    .await;
    // wrong paths, wrong method, bad body, health
    post_raw(
        gw.addr,
        &format!("/k/{SECRET}x/push/gcm/send"),
        Some(AUTH.as_bytes()),
        b"{}",
    )
    .await;
    raw(
        gw.addr,
        format!("GET {} HTTP/1.1\r\n\r\n", push_path("gcm")).as_bytes(),
    )
    .await;
    gw.post(
        "gcm",
        Some(AUTH),
        format!("{{\"token\":\"{}\"}}", tok("bad")).as_bytes(),
    )
    .await;
    raw(gw.addr, b"GET /healthz HTTP/1.1\r\n\r\n").await;
    // heads that are refused before routing, each with the secret path
    let p = push_path("gcm");
    raw(
        gw.addr,
        format!("POST {p} HTTP/1.1\r\nAuthorization: {AUTH}\r\nBad Header\r\n\r\n").as_bytes(),
    )
    .await;
    let mut long = format!("POST {p} HTTP/1.1\r\nX: ").into_bytes();
    long.extend(std::iter::repeat_n(b'a', 20_000));
    long.extend_from_slice(b"\r\n\r\n");
    raw(gw.addr, &long).await;
    raw(
        gw.addr,
        format!("POST {p} HTTP/1.1\r\nAuthorization: {AUTH}\r\n\r\n").as_bytes(),
    )
    .await;
    raw(
        gw.addr,
        format!("POST {p} HTTP/1.1\r\nAuthorization: {AUTH}\r\nContent-Length: 1000000\r\n\r\n")
            .as_bytes(),
    )
    .await;
    // a lone surrogate, to a token cached ours and to a foreign one
    let lone = |t: &str| {
        format!(r#"{{"token":"{t}","options":{{"title":"{TITLE}@ud83d","text":"{TEXT}@udc00"}}}}"#)
            .replace('@', "\\")
    };
    gw.cache_set(&tok("lone"), Known::Ours);
    google.set_token_mode(TokenMode::Ok { expires_in: 3600 });
    gw.clock.advance(10);
    gw.post("gcm", Some(AUTH), lone(&tok("lone")).as_bytes())
        .await;
    gw.post("apn", Some(AUTH), lone(&tok("lone-apn")).as_bytes())
        .await;
    // upstream 401 and 5xx: one line per status and minute, with the count between
    for t in ["a-401", "b-401", "a-500", "b-500", "c-500"] {
        relay_only
            .post("gcm", Some(AUTH), &body(&tok(t), options("st")))
            .await;
    }
    relay_only.clock.advance(60);
    relay_only
        .post("gcm", Some(AUTH), &body(&tok("d-500"), options("st")))
        .await;
    // another 4xx has its line, a 406 and a 422 have none
    for t in ["a-403", "b-403", "a-422", "a-406"] {
        relay_only
            .post("gcm", Some(AUTH), &body(&tok(t), options("st")))
            .await;
    }
    // ten without an answer: a pause, one refused in it, and an answer after it
    for i in 0..11 {
        relay_only
            .post(
                "apn",
                Some(AUTH),
                &body(&tok(&format!("{i}-down")), options("p")),
            )
            .await;
    }
    relay_only.clock.advance(10);
    relay_only
        .post("apn", Some(AUTH), &body(&tok("back"), options("p")))
        .await;
    // the totals: with the first push ten minutes after the start
    relay_only.clock.advance(600);
    relay_only
        .post("apn", Some(AUTH), &body(&tok("totals"), options("p")))
        .await;
    // the start's fetch of the access token
    gw.gateway.warm_up().await;
    // the deadline, and an upstream later than it
    let quick = start_gateway(Setup {
        upstream: up.url(),
        limits: Some(rustket_push_gateway::Limits {
            request_deadline: std::time::Duration::from_millis(800),
            outbound_margin: std::time::Duration::from_millis(100),
            ..rustket_push_gateway::Limits::default()
        }),
        ..Setup::default()
    })
    .await;
    quick
        .post("apn", Some(AUTH), &body(&tok("q-hang"), options("q")))
        .await;
    let slow_body = format!(
        "POST {p} HTTP/1.1\r\nAuthorization: {AUTH}\r\nContent-Length: 200\r\n\r\n{{\"token\":\"{}\"",
        tok("q-slow")
    );
    let mut s = tokio::net::TcpStream::connect(quick.addr)
        .await
        .expect("connect");
    tokio::io::AsyncWriteExt::write_all(&mut s, slow_body.as_bytes())
        .await
        .expect("write");
    assert_eq!(read_answer(&mut s).await.0, 503);
    drop(quick);
    // a peer outside allow_from
    let fenced = start_gateway(Setup {
        upstream: up.url(),
        allow_from: Some(vec!["10.0.0.0/8".into()]),
        ..Setup::default()
    })
    .await;
    fenced
        .post("gcm", Some(AUTH), &body(&tok("fenced"), options("fe")))
        .await;
    drop(fenced);
    drop(gw);
    drop(relay_only);

    let text = String::from_utf8(capture.0.lock().expect("lock").clone()).expect("utf8");
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines
            .iter()
            .any(|l| l.contains("route=\"probe+fcm\"") || l.contains("probe+fcm")),
        "debug lines are there"
    );
    assert!(lines.iter().any(|l| l.contains("upstream unreachable")));
    assert!(
        lines
            .iter()
            .any(|l| l.contains("access token refresh failed"))
    );
    let counts: Vec<&&str> = lines
        .iter()
        .filter(|l| l.contains("tokens classified since start"))
        .collect();
    assert_eq!(counts.len(), 2, "one counts line per hour: {counts:?}");
    assert!(
        counts[0].contains(" INFO ") && counts[0].contains("ours=2 not_ours=1"),
        "{counts:?}"
    );
    assert!(counts[1].contains("ours=4 not_ours=1"), "{counts:?}");
    let refused: Vec<&&str> = lines
        .iter()
        .filter(|l| l.contains("refused the workspace's credential"))
        .collect();
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert!(refused[0].contains(" WARN ") && refused[0].contains("status=401 skipped=0"));
    let errors: Vec<&&str> = lines
        .iter()
        .filter(|l| l.contains("upstream answered a server error"))
        .collect();
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(errors[0].contains("status=500 skipped=0"), "{errors:?}");
    assert!(errors[1].contains("status=500 skipped=2"), "{errors:?}");
    let with = |what: &str| -> Vec<&str> {
        lines
            .iter()
            .copied()
            .filter(|l| l.contains(what))
            .collect::<Vec<_>>()
    };
    let other = with("upstream refused the request");
    assert_eq!(other.len(), 1, "{other:?}");
    assert!(other[0].contains(" WARN ") && other[0].contains("status=403 skipped=0"));
    // two of relay_only's four, one of gw's
    let unknown = with("unknown address (404)");
    assert_eq!(unknown.len(), 3, "{unknown:?}");
    assert!(
        unknown
            .iter()
            .all(|l| l.contains(" WARN ") && l.contains("peer=127.0.0.1"))
    );
    assert!(unknown[0].contains("skipped=0") && unknown[1].contains("skipped=2"));
    let opened = with("no answer several times in a row");
    assert_eq!(opened.len(), 1, "{opened:?}");
    assert!(opened[0].contains(" WARN ") && opened[0].contains("Rocket.Chat's gateway"));
    let closed = with("answers again");
    assert_eq!(closed.len(), 1, "{closed:?}");
    assert!(closed[0].contains(" INFO ") && closed[0].contains("refused=1"));
    let totals = with("pushes since the last such line");
    let last = totals.last().expect("a totals line");
    assert!(last.contains(" INFO "), "{last}");
    assert!(
        last.contains(
            "sent=0 relayed=3 token_gone=1 upstream_refused=9 upstream_silent=12 \
             firebase_failed=0 refused=0 overdue=0"
        ),
        "{totals:?}"
    );
    assert!(!with("access token fetched").is_empty());
    assert!(
        lines
            .iter()
            .any(|l| l.contains("upstream did not answer in time"))
    );
    assert!(
        lines
            .iter()
            .any(|l| l.contains("request reached its deadline"))
    );
    assert!(
        lines.iter().any(
            |l| l.contains("refused a peer outside allow_from") && l.contains("peer=127.0.0.1")
        ),
        "the refused peer line"
    );
    for line in &lines {
        for marker in [
            TOKEN,
            "AUTHMARKER",
            "ACCESSMARKER",
            SECRET,
            TITLE,
            TEXT,
            ID,
            "/k/",
            "TOKENECHO",
        ] {
            assert!(!line.contains(marker), "{marker} in log line: {line}");
        }
    }
}
