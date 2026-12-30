//! Messages the transport refuses (here by a small element cap) against a
//! local mock server: they reset nothing and the catch-up time passes them.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use rocketchat::rest::RestConfig;
use rocketchat::{RcDate, RestClient, ServerUrl, TlsConfig};
use rustket_core::Workspace;
use rustket_core::sync::{DeltaData, driver::apply_resync, sync_room};

/// A message of room `r1`; `big` makes it heavier than [`CAP`].
fn message(id: &str, ts: &str, updated: &str, big: bool) -> String {
    let text = if big { "x".repeat(10_000) } else { id.into() };
    format!(
        r#"{{"_id":"{id}","rid":"r1","msg":"{text}","ts":"{ts}","u":{{"_id":"bob","username":"bob"}},"_updatedAt":"{updated}"}}"#
    )
}

const CAP: usize = 4_000;

/// Answers `rooms.history` and `chat.syncMessages` with fixed bodies.
async fn mock(history: String, sync: String) -> ServerUrl {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => req.extend_from_slice(&buf[..n]),
                }
            }
            let head = String::from_utf8_lossy(&req).into_owned();
            let body = if head.starts_with("GET /api/v1/rooms.history") {
                &history
            } else if head.starts_with("GET /api/v1/chat.syncMessages") {
                &sync
            } else {
                panic!("unexpected request {head}");
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
    });
    ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap()
}

fn at(iso: &str) -> RcDate {
    serde_json::from_value(serde_json::Value::String(iso.into())).unwrap()
}

#[tokio::test]
async fn refused_messages_reset_nothing_and_are_passed() {
    let history = format!(
        r#"{{"messages":[{},{},{}],"success":true}}"#,
        message(
            "big",
            "2026-01-01T00:00:03.000Z",
            "2026-01-01T00:00:30.000Z",
            true
        ),
        message(
            "m2",
            "2026-01-01T00:00:02.000Z",
            "2026-01-01T00:00:02.000Z",
            false
        ),
        message(
            "m1",
            "2026-01-01T00:00:01.000Z",
            "2026-01-01T00:00:01.000Z",
            false
        ),
    );
    let sync = format!(
        r#"{{"result":{{"updated":[{},{}],"deleted":[]}},"success":true}}"#,
        message(
            "m2",
            "2026-01-01T00:00:02.000Z",
            "2026-01-01T00:00:40.000Z",
            false
        ),
        message(
            "big2",
            "2026-01-01T00:00:45.000Z",
            "2026-01-01T00:00:50.000Z",
            true
        ),
    );
    let url = mock(history, sync).await;
    let rest = RestClient::with_config(
        url,
        &TlsConfig::new().build().unwrap(),
        RestConfig {
            element_weight_cap: CAP,
            ..Default::default()
        },
    )
    .unwrap();

    let mut ws = Workspace::new();
    ws.open_room("r1");
    // The first page: its newest message is refused, the time passes it.
    let (mut cursor, ticket) = ws.begin_load_older_ticket("r1").unwrap();
    let page = cursor.next_page(&rest).await.map_err(|e| e.to_string());
    assert!(ws.finish_load_older_ticket("r1", ticket, cursor, page));
    let t = ws.timeline("r1").unwrap();
    assert!(t.contains("m1") && t.contains("m2") && !t.contains("big"));
    assert_eq!(t.last_updated_at(), Some(at("2026-01-01T00:00:30.000Z")));

    // A resync's room sync whose newest entry is refused.
    let rs = sync_room(&rest, "r1", t.last_updated_at().unwrap())
        .await
        .unwrap();
    assert_eq!((rs.refused, rs.dropped), (1, 0));
    assert_eq!(rs.raw_newest_updated, Some(at("2026-01-01T00:00:50.000Z")));
    let epoch = t.epoch();
    assert!(apply_resync(&mut ws, Ok::<_, String>(DeltaData::default()), vec![Ok(rs)]).is_none());
    let t = ws.timeline("r1").unwrap();
    assert_eq!(t.epoch(), epoch, "not reset");
    assert!(t.pagination.loaded && t.contains("m1") && t.contains("m2"));
    assert_eq!(t.last_updated_at(), Some(at("2026-01-01T00:00:50.000Z")));
}

/// The look for a file's message finds it among the changes; an answer with a
/// message that was refused does not say that it is not there. Seen red with
/// refused ones passed over.
#[tokio::test]
async fn a_look_for_a_file_does_not_pass_over_refused_messages() {
    use rustket_core::posted_file::Confirming;
    const AT: &str = "2026-01-01T00:00:03.000Z";
    let small = message("m1", AT, AT, false);
    let big = message("big", AT, AT, true);
    let own = small.replace(r#""msg""#, r#""file":{"_id":"f","name":"n"},"msg""#);
    for (updated, there) in [
        (small.clone(), Some(false)),
        (format!("{small},{own}"), Some(true)),
        (format!("{big},{own}"), Some(true)),
        (format!("{big},{small}"), None),
    ] {
        let sync = format!(r#"{{"result":{{"updated":[{updated}],"deleted":[]}},"success":true}}"#);
        let url = mock(String::new(), sync).await;
        let cfg = RestConfig {
            element_weight_cap: 2 * CAP,
            ..RestConfig::default()
        };
        let tls = TlsConfig::new().build().unwrap();
        let rest = RestClient::with_config(url, &tls, cfg).unwrap();
        let confirming = Confirming::new(&Workspace::new(), "r1", None, None);
        assert!(confirming.begins("f"));
        let file = confirming.left_open(None).unwrap();
        let found = file.look(&rest).await.ok().map(|m| m.is_some());
        assert_eq!(found, there, "{}", updated.len());
    }
}
