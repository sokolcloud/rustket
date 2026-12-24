//! Record responses read one record at a time (`rest::record`): refusal by
//! the weight cap, raw times, streamed bodies, size bounds and parity with
//! the `Value` parse they replace. Decided by results and request counts.

#![allow(clippy::unwrap_used)]

mod common;

use std::time::Duration;

use common::{Chunks, StreamStats, chunk, serve_stream};
use rocketchat::models::{History, Message, Paginated, SyncMessages, lenient};
use rocketchat::rest::{HistoryCursor, RestConfig};
use rocketchat::{Credentials, Error, RcDate, RestClient, ServerUrl, TlsConfig, bound};
use serde_json::{Value, json};

/// Element weight cap of the tests that refuse by a small cap.
const SMALL_CAP: usize = 16 << 10;
/// Padding that puts a message past [`SMALL_CAP`].
const HEAVY_PAD: usize = 20_000;

fn client_with(port: u16, config: RestConfig) -> RestClient {
    let tls = TlsConfig::new().build().unwrap();
    let url = ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap();
    let c = RestClient::with_config(url, &tls, config).unwrap();
    c.set_credentials(Some(Credentials::new("UID123", "SECRET-AUTH-TOKEN")));
    c
}

fn client(port: u16) -> RestClient {
    client_with(port, RestConfig::default())
}

fn small_cap_client(port: u16) -> RestClient {
    client_with(
        port,
        RestConfig {
            element_weight_cap: SMALL_CAP,
            ..RestConfig::default()
        },
    )
}

/// A message's JSON; `pad` bytes of padding stand before its times.
fn message(id: &str, ts: i64, pad: usize) -> String {
    let pad = if pad > 0 {
        format!(r#""pad":"{}","#, "p".repeat(pad))
    } else {
        String::new()
    };
    format!(
        r#"{{"_id":"{id}","rid":"R","msg":"{id}",{pad}"ts":{{"$date":{ts}}},"_updatedAt":{{"$date":{ts}}},"u":{{"_id":"x","username":"x"}}}}"#
    )
}

fn ok_json(body: impl Into<String>) -> (String, Vec<(String, String)>, Chunks) {
    ("200 OK".into(), Vec::new(), chunk(body))
}

/// The `name=value` query parameter of a request line.
fn param(req: &str, name: &str) -> Option<String> {
    let line = req.lines().next()?;
    let query = line.split_whitespace().nth(1)?.split_once('?')?.1;
    query.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == name).then(|| v.to_owned())
    })
}

/// A `method.call` answer whose frame (`{"msg":"result","result":…}`) is
/// made of `pieces`, string-escaped one by one while it is sent.
fn method_answer(pieces: impl Iterator<Item = String> + Send + 'static) -> Chunks {
    let escape = |s: String| {
        let e = serde_json::to_string(&s).unwrap();
        e.as_bytes()[1..e.len() - 1].to_vec()
    };
    let head = std::iter::once(br#"{"success":true,"message":""#.to_vec());
    let tail = std::iter::once(br#""}"#.to_vec());
    Box::new(head.chain(pieces.map(escape)).chain(tail))
}

/// History of `msgs` (`(id, ts, pad)`), newest first, served as
/// `rooms.history` or (with `legacy`) only as the `loadHistory` method; the
/// page is generated while it is sent.
fn history_server(
    msgs: Vec<(String, i64, usize)>,
    legacy: bool,
) -> impl Fn(&str) -> (String, Vec<(String, String)>, Chunks) {
    move |req| {
        let page = |end: i64, limit: usize| -> Vec<(String, i64, usize)> {
            let mut page: Vec<_> = msgs.iter().filter(|m| m.1 < end).cloned().collect();
            page.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            page.truncate(limit);
            page
        };
        let elements = |page: Vec<(String, i64, usize)>| {
            page.into_iter().enumerate().map(|(i, (id, ts, pad))| {
                let sep = if i == 0 { "" } else { "," };
                format!("{sep}{}", message(&id, ts, pad))
            })
        };
        if req.starts_with("GET /api/v1/rooms.history?") {
            if legacy {
                return (
                    "404 Not Found".into(),
                    vec![("Content-Length".into(), "13".into())],
                    chunk("404 Not Found"),
                );
            }
            let end = param(req, "previous").map_or(i64::MAX, |v| v.parse().unwrap());
            let limit: usize = param(req, "count").unwrap().parse().unwrap();
            let body = std::iter::once(r#"{"messages":["#.to_owned())
                .chain(elements(page(end, limit)))
                .chain(std::iter::once(r#"],"success":true}"#.to_owned()));
            return (
                "200 OK".into(),
                Vec::new(),
                Box::new(body.map(String::into_bytes)),
            );
        }
        let body = common::body_json(req);
        let frame: Value = serde_json::from_str(body["message"].as_str().unwrap()).unwrap();
        let p = &frame["params"];
        let end = p[1]["$date"].as_i64().unwrap_or(i64::MAX);
        let limit = p[2].as_u64().unwrap() as usize;
        let pieces = std::iter::once(r#"{"msg":"result","id":"1","result":{"messages":["#.into())
            .chain(elements(page(end, limit)))
            .chain(std::iter::once("]}}".to_owned()));
        ("200 OK".into(), Vec::new(), method_answer(pieces))
    }
}

/// A cursor over pages whose messages are all refused reaches the older,
/// ordinary ones in a bounded number of requests, without returning a
/// refused one: 60 refused messages within 3 requests, 500 (more than the
/// cursor's largest page, 400) within 12.
#[tokio::test]
async fn history_cursor_passes_pages_of_refused_messages() {
    for (heavy, max_requests) in [(60, 3), (500, 12)] {
        let mut msgs: Vec<(String, i64, usize)> = (0..heavy)
            .map(|i| (format!("heavy{i:03}"), 100_000 + i * 10, HEAVY_PAD))
            .collect();
        msgs.extend((0..30).map(|i| (format!("old{i:02}"), 1_000 + i * 10, 0)));
        cursor_reaches_the_old_ones(msgs, max_requests).await;
    }
}

/// The same with messages the gate refuses (300-byte ids) at the default
/// element cap: 60 within 3 requests.
#[tokio::test]
async fn history_cursor_passes_pages_of_messages_with_long_ids() {
    let mut msgs: Vec<(String, i64, usize)> = (0..60)
        .map(|i| (format!("{i:03}{}", "l".repeat(297)), 100_000 + i * 10, 0))
        .collect();
    msgs.extend((0..30).map(|i| (format!("old{i:02}"), 1_000 + i * 10, 0)));
    cursor_reaches_the_old_ones_with(msgs, 3, client).await;
}

async fn cursor_reaches_the_old_ones(msgs: Vec<(String, i64, usize)>, max_requests: usize) {
    cursor_reaches_the_old_ones_with(msgs, max_requests, small_cap_client).await;
}

async fn cursor_reaches_the_old_ones_with(
    msgs: Vec<(String, i64, usize)>,
    max_requests: usize,
    make: fn(u16) -> RestClient,
) {
    for legacy in [false, true] {
        let (port, stats) = serve_stream(history_server(msgs.clone(), legacy)).await;
        let c = make(port);
        let mut cursor = HistoryCursor::new("R", 50);
        let first = cursor.next_page(&c).await.unwrap();
        // One request per page, plus the 404 of the legacy route.
        let per_page = if legacy { 2 } else { 1 };
        assert!(
            stats.requests() <= max_requests * per_page,
            "{} requests",
            stats.requests()
        );
        assert!(!first.is_empty());
        assert!(first.iter().all(|m| m.id.starts_with("old")), "{first:?}");
        let mut ids: Vec<String> = first.into_iter().map(|m| m.id).collect();
        while !cursor.is_done() {
            ids.extend(
                cursor
                    .next_page(&c)
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|m| m.id),
            );
        }
        assert_eq!(ids.len(), 30, "{ids:?}");
        assert_eq!(ids.last().unwrap(), "old00");
    }
}

/// `count` is halved when a `loadHistory` answer is too large; a smaller
/// page fits and paging goes on.
#[tokio::test]
async fn history_cursor_halves_its_count_on_a_body_too_large() {
    let msgs: Vec<(String, i64, usize)> = (0..20)
        .map(|i| (format!("m{i:02}"), 1_000 + i * 10, 0))
        .collect();
    let inner = history_server(msgs, true);
    let (port, stats) = serve_stream(move |req| {
        if !req.starts_with("GET ") {
            let frame: Value =
                serde_json::from_str(common::body_json(req)["message"].as_str().unwrap()).unwrap();
            if frame["params"][2].as_u64().unwrap() > 5 {
                // Declared past the 256 MiB cap: refused before it is read.
                let len = (257u64 << 20).to_string();
                return (
                    "200 OK".into(),
                    vec![("Content-Length".into(), len)],
                    chunk("{"),
                );
            }
        }
        inner(req)
    })
    .await;
    let c = client(port);
    let mut cursor = HistoryCursor::new("R", 20);
    let mut ids = Vec::new();
    for _ in 0..20 {
        let page = cursor.next_page(&c).await.unwrap();
        ids.extend(page.into_iter().map(|m| m.id));
        if cursor.is_done() {
            break;
        }
    }
    let unique: std::collections::HashSet<_> = ids.iter().collect();
    assert_eq!((ids.len(), unique.len()), (20, 20), "{ids:?}");
    assert!(stats.requests() < 100, "{}", stats.requests());
}

/// A sync whose newest element is refused reports its `_updatedAt` (it
/// stands after the padding), `refused` 1 and `dropped` 0.
#[tokio::test]
async fn sync_reports_the_raw_time_of_a_refused_newest_element() {
    let (port, _) = serve_stream(|_| {
        let heavy = format!(
            r#"{{"_id":"h","rid":"R","pad":"{}","ts":"2026-12-01T10:00:00.000Z","_updatedAt":"2026-12-08T10:00:00.000Z"}}"#,
            "p".repeat(HEAVY_PAD)
        );
        ok_json(format!(
            r#"{{"result":{{"updated":[{},{heavy}],"deleted":[{{"_id":"d","_deletedAt":{{"$date":1000}}}}]}},"success":true}}"#,
            message("a", 2_000, 0)
        ))
    })
    .await;
    let c = small_cap_client(port);
    let s = c
        .chat_sync_messages("R", RcDate::from_millis(1).unwrap())
        .await
        .unwrap();
    assert_eq!(s.updated.len(), 1);
    assert_eq!(s.updated[0].id, "a");
    assert_eq!(s.deleted.len(), 1);
    assert_eq!((s.refused, s.dropped), (1, 0));
    assert_eq!(
        s.raw_newest_updated,
        RcDate::parse_iso("2026-12-08T10:00:00.000Z")
    );
}

/// A sync whose newest element has a 300-byte `_id`: refused by the gate,
/// its `_updatedAt` still counts, `refused` 1 and `dropped` 0.
#[tokio::test]
async fn sync_counts_a_message_with_a_long_id_as_refused() {
    let (port, _) = serve_stream(|_| {
        let long = message(&"l".repeat(300), 9_000, 0);
        ok_json(format!(
            r#"{{"result":{{"updated":[{},{long}],"deleted":[]}},"success":true}}"#,
            message("a", 2_000, 0)
        ))
    })
    .await;
    let s = client(port)
        .chat_sync_messages("R", RcDate::from_millis(1).unwrap())
        .await
        .unwrap();
    let ids: Vec<&str> = s.updated.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["a"]);
    assert_eq!((s.refused, s.dropped), (1, 0));
    assert_eq!(s.raw_newest_updated, RcDate::from_millis(9_000));
}

/// `chat.search` with one refused element returns the others; a single
/// record with a long `tmid` is `Refused`.
#[tokio::test]
async fn lists_and_single_records_refuse_long_ids() {
    let (port, _) = serve_bodies(vec![
        format!(
            r#"{{"messages":[{},{},{}],"success":true}}"#,
            message("a", 3, 0),
            message(&"l".repeat(256), 2, 0),
            message("b", 1, 0)
        ),
        format!(
            r#"{{"message":{},"success":true}}"#,
            message("m", 1, 0).replace(
                r#""rid":"R""#,
                &format!(r#""rid":"R","tmid":"{}""#, "t".repeat(256))
            )
        ),
    ])
    .await;
    let c = client(port);
    let page = c.search_messages_page("R", "x", 0, 10).await.unwrap();
    let ids: Vec<&str> = page.items.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["a", "b"]);
    assert_eq!((page.raw_len, page.refused, page.dropped), (3, 1, 0));
    let e = c.get_message("m").await.unwrap_err();
    assert!(matches!(e, Error::Refused), "{e:?}");
}

/// An error answer keeps `error`, `errorType` and `message` to 512
/// characters and `details` only under 64 KiB.
#[test]
fn error_fields_are_bounded() {
    let body = json!({
        "success": false,
        "error": "e".repeat(1000), "errorType": "t".repeat(1000), "message": "m".repeat(1000),
        "details": {"x": "d".repeat(70_000)},
    })
    .to_string();
    let Error::Api {
        error,
        error_type,
        message,
        details,
        ..
    } = Error::from_response(400, None, body.as_bytes())
    else {
        panic!("not an API error");
    };
    for f in [error, error_type, message] {
        assert_eq!(f.unwrap().chars().count(), 512);
    }
    assert!(details.is_none());
    let small = json!({"success": false, "error": "x", "details": {"method": "email"}}).to_string();
    let Error::Api { details, .. } = Error::from_response(400, None, small.as_bytes()) else {
        panic!("not an API error");
    };
    assert_eq!(details, Some(json!({"method": "email"})));
}

/// A `method.call` answer whose frame is not JSON is an invalid-JSON error
/// that quotes nothing of the body.
#[tokio::test]
async fn an_unparsable_method_frame_quotes_nothing() {
    let (port, _) = serve_bodies(vec![
        r#"{"success":true,"message":"SECRET-FRAME not json"}"#.to_owned(),
    ])
    .await;
    let e = client(port)
        .provider_search("x", None, 10)
        .await
        .unwrap_err();
    let text = format!("{e} {e:?}");
    assert!(!text.contains("SECRET"), "{text}");
    assert!(text.contains("invalid JSON"), "{text}");
}

/// An element past the real `ELEMENT_HARD_CAP` (512 MiB of weight), made by
/// the server while it is sent, after 9 MiB of other keys (so the parse is
/// streamed): it is refused, its `ts` after the padding still counts, and
/// the elements after it arrive. 2,150 arrays of 1,000 numbers weigh about
/// 551 MB in 4.3 MB of JSON; the client holds about 70 MB of it at most.
#[tokio::test]
async fn an_element_past_the_hard_cap_is_refused() {
    let (port, stats) = serve_stream(|_| {
        let head = std::iter::once(format!(
            r#"{{"skipped":"{}","messages":[{},{{"_id":"huge","rid":"R","pad":["#,
            "s".repeat(9 << 20),
            message("new", 9_000, 0)
        ));
        let row = format!("[{}0]", "0,".repeat(999));
        let rows = (0..2_150).map(move |i| {
            if i == 0 {
                row.clone()
            } else {
                format!(",{row}")
            }
        });
        let tail = std::iter::once(format!(
            r#"],"ts":{{"$date":500}},"u":{{"_id":"x"}}}},{}],"success":true}}"#,
            message("old", 1_000, 0)
        ));
        let body: Chunks = Box::new(head.chain(rows).chain(tail).map(String::into_bytes));
        ("200 OK".into(), Vec::new(), body)
    })
    .await;
    let c = client(port);
    let (started, _) = rocketchat::rest::streamed_parses();
    let h = c.load_history("R", None, 50, None).await.unwrap();
    let ids: Vec<_> = h.messages.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["new", "old"]);
    assert_eq!((h.raw_len, h.refused, h.dropped), (3, 1, 0));
    // The refused element's `ts`, after its padding, is the oldest.
    assert_eq!(h.raw_oldest_ts, RcDate::from_millis(500));
    assert!(rocketchat::rest::streamed_parses().0 > started);
    assert_eq!(stats.requests(), 1);
}

/// A body past 8 MiB of ordinary messages gives what the same messages give
/// in small pages.
#[tokio::test]
async fn a_long_body_reads_as_small_pages() {
    const N: usize = 4_500;
    let text = "t".repeat(2_000);
    let (port, _) = serve_stream(move |req| {
        let offset: usize = param(req, "offset").unwrap().parse().unwrap();
        let count: usize = param(req, "count").unwrap().parse().unwrap();
        let end = (offset + count).min(N);
        let text = text.clone();
        let items = (offset..end).map(move |i| {
            let sep = if i == offset { "" } else { "," };
            format!(
                r#"{sep}{{"_id":"m{i}","rid":"R","msg":"{text} {i}","ts":{{"$date":{}}},"u":{{"_id":"x"}},"reactions":{{":a:":{{"usernames":["x"]}}}}}}"#,
                1_000 + i
            )
        });
        let head = std::iter::once(format!(
            r#"{{"count":{},"offset":{offset},"total":{N},"messages":["#,
            end - offset
        ));
        let tail = std::iter::once(r#"],"success":true}"#.to_owned());
        let body: Chunks = Box::new(head.chain(items).chain(tail).map(String::into_bytes));
        ("200 OK".into(), Vec::new(), body)
    })
    .await;
    let c = client(port);
    let (started, _) = rocketchat::rest::streamed_parses();
    let whole = c.get_pinned("R", 0, N as u64).await.unwrap();
    assert!(rocketchat::rest::streamed_parses().0 > started);
    let mut pages: Vec<Message> = Vec::new();
    for offset in (0..N).step_by(500) {
        let p = c.get_pinned("R", offset as u64, 500).await.unwrap();
        assert_eq!(
            (p.offset, p.total, p.raw_len),
            (offset as u64, N as u64, 500)
        );
        pages.extend(p.items);
    }
    assert_eq!(
        (whole.count, whole.total, whole.raw_len),
        (N as u64, N as u64, N)
    );
    assert_eq!(whole.items.len(), N);
    assert!(whole.items == pages, "the long body differs from the pages");
}

/// A server that sends `len` bytes of a JSON string, then holds or closes.
fn long_body(len: usize, declared: Option<usize>) -> (String, Vec<(String, String)>, Chunks) {
    let headers = declared
        .map(|n| vec![("Content-Length".to_owned(), n.to_string())])
        .unwrap_or_default();
    let head = std::iter::once(br#"{"_id":"u1","username":"SECRET-BODY-"#.to_vec());
    let block = vec![b'x'; 64 << 10];
    let blocks = std::iter::repeat_n(block, len / (64 << 10));
    ("200 OK".into(), headers, Box::new(head.chain(blocks)))
}

fn assert_too_large(e: &Error) {
    assert!(matches!(e, Error::BodyTooLarge), "{e:?}");
    let text = e.to_string();
    assert!(!text.contains("SECRET") && !text.contains("xxx"), "{text}");
}

/// A 65 MiB non-record body is too large; one that declares that length is
/// refused before it is read (the server sends 64 KiB and closes: a client
/// that read it would fail on the short body instead). This test holds up to
/// about 96 MiB.
#[tokio::test]
async fn json_bodies_past_64_mib_are_too_large() {
    let (port, stats) = serve_stream(|_| long_body(65 << 20, None)).await;
    let c = client(port);
    let e = tokio::time::timeout(Duration::from_secs(60), c.emoji_custom_list(None))
        .await
        .unwrap()
        .unwrap_err();
    assert_too_large(&e);
    assert!(stats.sent() >= 64 << 20);

    let (port, _) = serve_stream(|_| {
        let (status, headers, _) = long_body(0, Some(65 << 20));
        let first: Chunks = Box::new(std::iter::once(vec![b'{'; 64 << 10]));
        (status, headers, first)
    })
    .await;
    let c = client(port);
    let e = tokio::time::timeout(Duration::from_secs(20), c.emoji_custom_list(None))
        .await
        .expect("a body declared past the cap was read")
        .unwrap_err();
    assert_too_large(&e);
}

/// A `method.call` body read as one value past 64 MiB is too large, with no
/// body bytes in the error; so is one that holds messages past 256 MiB, and
/// past 64 MiB on the phones. This test holds 256 MiB at its peak.
#[tokio::test]
async fn method_call_bodies_have_a_bound() {
    let (port, _) = serve_stream(|_| long_body(65 << 20, None)).await;
    let c = client(port);
    let e = c.method_call_raw("m", json!([]), false).await.unwrap_err();
    assert_too_large(&e);
    let phone = RestConfig {
        element_weight_cap: rocketchat::bound::PHONE_ELEMENT_CAP,
        answer_kept_cap: rocketchat::bound::PHONE_ANSWER_KEPT_CAP,
        ..RestConfig::default()
    };
    let e = client_with(port, phone)
        .provider_search("x", None, 10)
        .await;
    assert_too_large(&e.unwrap_err());
    let e = c.provider_search("x", None, 10).await.unwrap_err();
    assert!(!matches!(e, Error::BodyTooLarge), "{e:?}");

    let (port, _) = serve_stream(|_| long_body(257 << 20, None)).await;
    let e = client(port).provider_search("x", None, 10).await;
    assert_too_large(&e.unwrap_err());
}

/// When the streamed parse fails part way, the call ends with the error and
/// the connection is dropped (the body never ends).
#[tokio::test]
async fn a_parse_error_mid_stream_drops_the_connection() {
    let (port, stats) = serve_stream(|_| {
        let head = std::iter::once(format!(
            r#"{{"skipped":"{}","messages":[}}"#,
            "s".repeat(9 << 20)
        ));
        let endless = std::iter::repeat(vec![b' '; 64 << 10]);
        (
            "200 OK".into(),
            Vec::new(),
            Box::new(head.map(String::into_bytes).chain(endless)),
        )
    })
    .await;
    let c = client(port);
    let e = tokio::time::timeout(Duration::from_secs(60), c.get_pinned("R", 0, 10))
        .await
        .expect("the endless body was read on")
        .unwrap_err();
    let text = e.to_string();
    assert!(
        text.starts_with("unexpected response: invalid JSON: "),
        "{text}"
    );
    assert!(!text.contains("sss"), "{text}");
    wait_for(|| stats.closed() == 1).await;
}

async fn wait_for(cond: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(20), async {
        while !cond() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("condition not reached");
}

/// The paginated list today's code made from the same body (`Value`, then
/// `lenient::counted`).
fn old_paginated(body: &str, key: &str) -> Option<Paginated<Message>> {
    let mut v: Value = serde_json::from_str(body).unwrap();
    let num = |v: &Value, k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
    let (count, offset, total) = (num(&v, "count"), num(&v, "offset"), num(&v, "total"));
    let items = v.get_mut(key).map(Value::take)?;
    let c = lenient::counted::<Message>(items);
    Some(Paginated {
        items: c.items,
        count,
        offset,
        total,
        raw_len: c.raw_len,
        refused: c.refused,
        dropped: c.dropped,
    })
}

/// Serves each body in turn, one per request.
async fn serve_bodies(bodies: Vec<String>) -> (u16, StreamStats) {
    let bodies = std::sync::Mutex::new(bodies.into_iter());
    serve_stream(move |_| ok_json(bodies.lock().unwrap().next().unwrap())).await
}

/// Envelope keys in every order, repeated keys (the last one wins, also for
/// the list), unknown keys and a list that is not an array give what the
/// `Value` parse gave.
#[tokio::test]
async fn envelope_keys_in_any_order_and_repeated() {
    let a = message("a", 3, 0);
    let b = message("b", 2, 0);
    let bad = r#"{"_id":"bad","ts":{"$date":1},"_updatedAt":7}"#;
    let bodies = vec![
        format!(r#"{{"success":true,"total":5,"messages":[{a},{b}],"count":2,"offset":1}}"#),
        format!(
            r#"{{"messages":[{a}],"count":1,"x":{{"deep":[1,{{"y":null}}]}},"messages":[{b},{bad}],"count":2,"total":9,"success":true}}"#
        ),
        format!(r#"{{"count":"2","offset":-1,"total":2.0,"messages":[{a},7,null,{bad}]}}"#),
        r#"{"messages":{"a":1},"success":true}"#.to_owned(),
        r#"{"messages":null,"total":3}"#.to_owned(),
        format!(r#"{{"messages":[{a}],"success":false,"success":true}}"#),
    ];
    let (port, _) = serve_bodies(bodies.clone()).await;
    let c = client(port);
    for body in &bodies {
        let new = c.get_pinned("R", 0, 10).await.unwrap();
        let old = old_paginated(body, "messages").unwrap();
        assert_eq!(new, old, "{body}");
    }
    // A missing key, and a body that is not an object, are the same errors.
    let (port, _) = serve_bodies(vec![r#"{"count":1}"#.into(), "[1,2]".into()]).await;
    let c = client(port);
    for _ in 0..2 {
        let e = c.get_pinned("R", 0, 10).await.unwrap_err();
        assert_eq!(
            e.to_string(),
            "unexpected response: missing `messages` in response"
        );
    }
}

/// `success: false` and `status: "error"` (also after a long list and in a
/// streamed body), a rate limit and a two-factor demand in a 2xx answer, an
/// empty body and an HTML page give today's errors.
#[tokio::test]
async fn failed_envelopes_keep_their_errors() {
    let list: Vec<String> = (0..1_000)
        .map(|i| message(&format!("m{i}"), i, 0))
        .collect();
    let list = list.join(",");
    let cases = [
        format!(r#"{{"messages":[{list}],"success":false,"error":"no [error-x]","errorType":"error-x"}}"#),
        format!(r#"{{"messages":[{list}],"status":"error","message":"Something broke"}}"#),
        r#"{"success":false,"error":"Error, too many requests. Please slow down. You must wait 30 seconds before trying this endpoint again. [error-too-many-requests]"}"#.to_owned(),
        r#"{"success":false,"error":"totp-required","status":"error","details":{"method":"email","emailOrUsername":"carol","codeGenerated":false,"availableMethods":["email"]},"message":"TOTP Required"}"#.to_owned(),
        r#"{"success":false,"error":"You must be logged in to do this."}"#.to_owned(),
    ];
    let (port, _) = serve_bodies(cases.to_vec()).await;
    let c = client(port);
    for body in &cases {
        let new = c.get_pinned("R", 0, 10).await.unwrap_err();
        let old = Error::from_response(200, None, body.as_bytes());
        assert_eq!(format!("{new:?}"), format!("{old:?}"), "{body:.200}");
    }

    // Streamed: the error is built from the scalars kept while reading.
    let (port, _) = serve_stream(|_| {
        let head = std::iter::once(format!(
            r#"{{"errorType":"error-x","skipped":"{}","messages":["#,
            "s".repeat(9 << 20)
        ));
        let items = (0..100).map(|i| {
            let sep = if i == 0 { "" } else { "," };
            format!("{sep}{}", message(&format!("m{i}"), i, 0))
        });
        let tail = std::iter::once(
            r#"],"success":false,"error":"no [error-x]","details":{"k":"v"}}"#.to_owned(),
        );
        let body: Chunks = Box::new(head.chain(items).chain(tail).map(String::into_bytes));
        ("200 OK".into(), Vec::new(), body)
    })
    .await;
    let (started, _) = rocketchat::rest::streamed_parses();
    let new = client(port).get_pinned("R", 0, 10).await.unwrap_err();
    assert!(rocketchat::rest::streamed_parses().0 > started);
    let old = Error::from_response(
        200,
        None,
        br#"{"errorType":"error-x","success":false,"error":"no [error-x]","details":{"k":"v"}}"#,
    );
    assert_eq!(format!("{new:?}"), format!("{old:?}"));

    // An empty body reads as `{}`; an HTML page is not JSON.
    let (port, _) = serve_bodies(vec![
        " \n".into(),
        " \n".into(),
        "<html>SECRET</html>".into(),
    ])
    .await;
    let c = client(port);
    let e = c.get_pinned("R", 0, 10).await.unwrap_err();
    assert_eq!(
        e.to_string(),
        "unexpected response: missing `messages` in response"
    );
    let h = c.load_history("R", None, 10, None).await.unwrap();
    assert_eq!(h, History::default());
    let text = c.get_pinned("R", 0, 10).await.unwrap_err().to_string();
    assert_eq!(
        text,
        "unexpected response: invalid JSON: expected value (syntax at line 1 column 1); 19 bytes, an HTML page?"
    );
}

/// A single record past the cap is `Refused`, without payload in its text.
#[tokio::test]
async fn a_refused_single_record_is_refused() {
    let (port, _) = serve_stream(|_| {
        ok_json(format!(
            r#"{{"message":{},"success":true}}"#,
            message("SECRET-ID", 1, HEAVY_PAD)
        ))
    })
    .await;
    let c = small_cap_client(port);
    let e = c.get_message("SECRET-ID").await.unwrap_err();
    assert!(matches!(e, Error::Refused), "{e:?}");
    assert!(!e.to_string().contains("SECRET"));
    let e = c.pin_message("SECRET-ID").await.unwrap_err();
    assert!(matches!(e, Error::Refused), "{e:?}");
}

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).unwrap()
}

/// Every message-list fixture gives the same models on the new path as the
/// `Value` parse did.
#[tokio::test]
async fn fixtures_parse_as_before() {
    for (name, key) in [
        ("chat_get_mentioned.json", "messages"),
        ("chat_get_mentioned_inbox.json", "messages"),
        ("chat_get_pinned.json", "messages"),
        ("chat_get_starred.json", "messages"),
        ("chat_get_thread_messages.json", "messages"),
        ("chat_get_threads_list.json", "threads"),
        ("teams/chat_get_discussions.json", "messages"),
    ] {
        let body = fixture(name);
        let (port, _) = serve_bodies(vec![body.clone()]).await;
        let c = client(port);
        let new = if key == "threads" {
            c.threads_list("R", None, None, 0, 10).await.unwrap()
        } else {
            c.get_pinned("R", 0, 10).await.unwrap()
        };
        assert!(new.raw_len > 0, "{name}");
        assert_eq!(Some(new), old_paginated(&body, key), "{name}");
    }
    for name in [
        "channels_history.json",
        "rooms_history_unread.json",
        "synthetic_message_unread.json",
    ] {
        let body = fixture(name);
        let (port, _) = serve_bodies(vec![body.clone()]).await;
        let new = client(port)
            .load_history("R", None, 10, None)
            .await
            .unwrap();
        let old: History = serde_json::from_str(&body).unwrap();
        assert!(new.raw_len > 0, "{name}");
        assert_eq!(new, old, "{name}");
        assert_eq!(new.raw_oldest_ts, old.raw_oldest_ts, "{name}");
    }
    {
        let body = fixture("chat_sync_messages.json");
        let (port, _) = serve_bodies(vec![body.clone()]).await;
        let new = client(port)
            .chat_sync_messages("R", RcDate::from_millis(1).unwrap())
            .await
            .unwrap();
        let v: Value = serde_json::from_str(&body).unwrap();
        let old: SyncMessages = serde_json::from_value(v["result"].clone()).unwrap();
        assert!(!new.updated.is_empty());
        assert_eq!(new, old);
        assert_eq!(new.raw_newest_updated, old.raw_newest_updated);
        assert!(new.raw_newest_updated.is_some());
    }
    for name in [
        "chat_get_message.json",
        "chat_send_message.json",
        "chat_send_message_group_mention.json",
        "chat_update.json",
        "chat_pin_message.json",
    ] {
        let body = fixture(name);
        let (port, _) = serve_bodies(vec![body.clone()]).await;
        let new = client(port).get_message("m").await.unwrap();
        let v: Value = serde_json::from_str(&body).unwrap();
        let old: Message = serde_json::from_value(v["message"].clone()).unwrap();
        assert_eq!(new, old, "{name}");
    }
    // The `loadHistory` method: its frame inside `message`.
    let body = fixture("method_call_load_history_raw.json");
    let (port, _) = serve_stream(move |req| {
        if req.starts_with("GET ") {
            return (
                "404 Not Found".into(),
                vec![("Content-Length".into(), "0".into())],
                chunk(""),
            );
        }
        ok_json(body.clone())
    })
    .await;
    let new = client(port)
        .load_history("R", None, 10, None)
        .await
        .unwrap();
    let outer: Value = serde_json::from_str(&fixture("method_call_load_history_raw.json")).unwrap();
    let frame: Value = serde_json::from_str(outer["message"].as_str().unwrap()).unwrap();
    let old: History = serde_json::from_value(frame["result"].clone()).unwrap();
    assert!(new.raw_len > 0);
    assert_eq!(new, old);
    assert_eq!(new.raw_oldest_ts, old.raw_oldest_ts);
}

// ===== the bound of kept bytes per answer (commit 7) =====

/// A client whose answers may keep at most `kept` bytes.
fn kept_client(port: u16, kept: usize) -> RestClient {
    client_with(
        port,
        RestConfig {
            answer_kept_cap: kept,
            ..RestConfig::default()
        },
    )
}

/// What one kept message of `json` is charged: twice the model and its
/// gate weight.
fn charge_of(json: &str) -> usize {
    let m: Message = serde_json::from_str(json).unwrap();
    2 * std::mem::size_of::<Message>() + m.weight as usize
}

/// `n` minimal messages (`{"_id","rid"}`), comma-separated.
fn minimal(n: usize, id: impl Fn(usize) -> String) -> String {
    (0..n)
        .map(|i| format!(r#"{{"_id":"{}","rid":"R"}}"#, id(i)))
        .collect::<Vec<_>>()
        .join(",")
}

/// 10,000 minimal messages on `rooms.history` keep more than a bound of
/// 4 MiB: the answer is too large, in place and streamed (9 MiB of padding
/// first), with nothing of the body in the error; under a bound that holds
/// them the same answer is read whole. The same on `chat.syncMessages`
/// (its lists nested in `result`).
#[tokio::test]
async fn an_answer_past_its_kept_bound_is_too_large() {
    let items = minimal(10_000, |i| format!("m{i}"));
    let total = 10_000 * charge_of(r#"{"_id":"m9999","rid":"R"}"#);
    assert!(total > 4 << 20, "{total}");
    for pad in [0usize, 9 << 20] {
        let body = format!(
            r#"{{"pad":"{}","messages":[{items}],"success":true}}"#,
            "p".repeat(pad)
        );
        let (port, _) = serve_bodies(vec![body.clone(), body]).await;
        let e = kept_client(port, 4 << 20)
            .load_history("R", None, 10_000, None)
            .await
            .unwrap_err();
        assert_too_large(&e);
        let h = kept_client(port, total + (1 << 20))
            .load_history("R", None, 10_000, None)
            .await
            .unwrap();
        assert_eq!(h.messages.len(), 10_000, "pad {pad}");
    }
    let body = format!(r#"{{"result":{{"updated":[{items}],"deleted":[]}},"success":true}}"#);
    let (port, _) = serve_bodies(vec![body]).await;
    let e = kept_client(port, 4 << 20)
        .chat_sync_messages("R", RcDate::from_millis(1).unwrap())
        .await
        .unwrap_err();
    assert_too_large(&e);
}

/// Elements the client refuses cost nothing kept: 10,000 messages with
/// 300-byte ids under a bound of 4 MiB (which 10,000 kept ones pass) are
/// read, every one counted as refused.
#[tokio::test]
async fn refused_elements_cost_nothing_kept() {
    let long = "l".repeat(300);
    let items = minimal(10_000, |i| format!("{i:05}{long}"));
    let body = format!(r#"{{"messages":[{items}],"success":true}}"#);
    let (port, _) = serve_bodies(vec![body]).await;
    let h = kept_client(port, 4 << 20)
        .load_history("R", None, 10_000, None)
        .await
        .unwrap();
    assert!(h.messages.is_empty());
    assert_eq!((h.raw_len, h.refused, h.dropped), (10_000, 10_000, 0));
}

/// A history page past the bound is asked for again in halves: with
/// `count` 50 and a bound that holds 30 messages, the first page has 25
/// (requests of 50, then 25), and paging goes on. Under a bound that holds
/// none, the halving ends at a page of 1 with the error. Each page is
/// waited for at most 10 s (a halving that never ends fails, not hangs).
#[tokio::test]
async fn a_history_page_past_the_bound_is_halved() {
    let within = Duration::from_secs(10);
    let msgs: Vec<(String, i64, usize)> = (0..100)
        .map(|i| (format!("m{i:03}"), 1_000 + i * 10, 0))
        .collect();
    let one = charge_of(&message("m099", 1_990, 0));
    let (port, stats) = serve_stream(history_server(msgs.clone(), false)).await;
    let c = kept_client(port, 30 * one + one / 2);
    let mut cursor = HistoryCursor::new("R", 50);
    let page = tokio::time::timeout(within, cursor.next_page(&c))
        .await
        .expect("the first page within 10 s")
        .unwrap();
    assert_eq!(page.len(), 25);
    let counts: Vec<String> = stats
        .log
        .lock()
        .unwrap()
        .iter()
        .filter_map(|r| param(r, "count"))
        .collect();
    assert_eq!(counts, ["50", "25"]);
    assert!(!cursor.is_done());
    // Again 25 asked for, the boundary message among them (known: dropped).
    let next = tokio::time::timeout(within, cursor.next_page(&c))
        .await
        .expect("the second page within 10 s")
        .unwrap();
    assert_eq!(next.len(), 24);
    assert!(next.iter().all(|m| !page.iter().any(|p| p.id == m.id)));

    let (port, stats) = serve_stream(history_server(msgs, false)).await;
    let c = kept_client(port, one / 2);
    let e = tokio::time::timeout(within, HistoryCursor::new("R", 50).next_page(&c))
        .await
        .expect("the halving ends within 10 s")
        .unwrap_err();
    assert_too_large(&e);
    // 50, 25, 12, 6, 3, 1.
    assert_eq!(stats.requests(), 6);
}

/// The `loadHistory` method (`rooms.history` answers 404) has the same
/// bound: 10,000 minimal messages in its `result` are too large.
#[tokio::test]
async fn the_method_call_path_has_the_same_bound() {
    let items = minimal(10_000, |i| format!("m{i}"));
    let frame = format!(r#"{{"msg":"result","id":"1","result":{{"messages":[{items}]}}}}"#);
    let answer = serde_json::to_string(&json!({"success": true, "message": frame})).unwrap();
    let (port, _) = serve_stream(move |req| {
        if req.starts_with("GET /api/v1/rooms.history?") {
            return (
                "404 Not Found".into(),
                vec![("Content-Length".into(), "13".into())],
                chunk("404 Not Found"),
            );
        }
        ok_json(answer.clone())
    })
    .await;
    let e = kept_client(port, 4 << 20)
        .load_history("R", None, 10_000, None)
        .await
        .unwrap_err();
    assert_too_large(&e);
}

/// Probe P1 (commit 7; run alone under the 8 GiB cap, `--ignored`):
/// `PROBE_P1` = `hist` (endless minimal elements, `rooms.history`
/// streamed), `subs` (the same on `subscriptions.get`), `method` (a
/// `loadHistory` answer of 250 MiB of minimal elements), `legit` (a page of
/// 50 copies of the legitimate 48-quote message at `PROBE_P1_LEGIT`). At the
/// default bound. Prints the outcome, the time and the peak RSS.
#[tokio::test]
#[ignore = "probe"]
async fn probe_p1_kept_bound() {
    let mode = std::env::var("PROBE_P1").unwrap_or_default();
    fn endless(head: &'static str) -> Chunks {
        let blocks = (0u64..).map(move |b| {
            (0..1_000u64)
                .flat_map(|i| format!(r#"{{"_id":"a{}","rid":"R"}},"#, b * 1_000 + i).into_bytes())
                .collect::<Vec<u8>>()
        });
        Box::new(std::iter::once(head.as_bytes().to_vec()).chain(blocks))
    }
    let t = std::time::Instant::now();
    let outcome = match mode.as_str() {
        "hist" => {
            let (port, _) =
                serve_stream(move |_| ("200 OK".into(), Vec::new(), endless(r#"{"messages":["#)))
                    .await;
            format!(
                "{:?}",
                client(port).load_history("R", None, 50, None).await.err()
            )
        }
        "subs" => {
            let (port, _) =
                serve_stream(move |_| ("200 OK".into(), Vec::new(), endless(r#"{"update":["#)))
                    .await;
            format!("{:?}", client(port).subscriptions_get(None).await.err())
        }
        "method" => {
            let (port, _) = serve_stream(move |req| {
                if req.starts_with("GET ") {
                    return (
                        "404 Not Found".into(),
                        vec![("Content-Length".into(), "13".into())],
                        chunk("404 Not Found"),
                    );
                }
                // 250 MiB of escaped frame: under the 256 MiB body cap.
                let per = br#"{\"_id\":\"a0000000\",\"rid\":\"R\"},"#.len();
                let n = (250usize << 20) / per;
                let head = br#"{"success":true,"message":"{\"msg\":\"result\",\"id\":\"1\",\"result\":{\"messages\":["#.to_vec();
                let blocks = (0..n.div_ceil(1_000)).map(move |b| {
                    (0..1_000usize)
                        .filter(|i| b * 1_000 + i < n)
                        .flat_map(|i| {
                            format!(r#"{{\"_id\":\"a{:07}\",\"rid\":\"R\"}},"#, b * 1_000 + i)
                                .into_bytes()
                        })
                        .collect::<Vec<u8>>()
                });
                let tail = br#"{}]}}"}"#.to_vec();
                let chunks: Chunks = Box::new(
                    std::iter::once(head)
                        .chain(blocks)
                        .chain(std::iter::once(tail)),
                );
                ("200 OK".into(), Vec::new(), chunks)
            })
            .await;
            format!(
                "{:?}",
                client(port).load_history("R", None, 50, None).await.err()
            )
        }
        "legit" => {
            let path = std::env::var("PROBE_P1_LEGIT").unwrap();
            let one: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
            let copies: Vec<String> = (0..50)
                .map(|i| {
                    let mut m = one.clone();
                    m["_id"] = json!(format!("legit{i:02}"));
                    serde_json::to_string(&m).unwrap()
                })
                .collect();
            let body = format!(r#"{{"messages":[{}],"success":true}}"#, copies.join(","));
            drop(copies);
            let (port, _) = serve_bodies(vec![body]).await;
            let h = client(port)
                .load_history("R", None, 50, None)
                .await
                .unwrap();
            let kept: usize = h
                .messages
                .iter()
                .map(|m| 2 * std::mem::size_of::<Message>() + m.weight as usize)
                .sum();
            format!("Ok: {} messages, kept charge {kept} B", h.messages.len())
        }
        other => panic!("PROBE_P1={other:?}"),
    };
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let peak = status
        .lines()
        .find(|l| l.starts_with("VmHWM"))
        .unwrap_or_default()
        .to_owned();
    println!(
        "P1 {mode}: {outcome} in {:.1} s, {peak}",
        t.elapsed().as_secs_f64()
    );
}

/// An `update` list of `items`.
fn updates(items: &[String]) -> (String, Vec<(String, String)>, Chunks) {
    ok_json(format!(
        r#"{{"update":[{}],"remove":[],"success":true}}"#,
        items.join(",")
    ))
}

/// Many rooms with heavy custom fields do not keep a phone's account from
/// loading: every room and subscription is listed, the heaviest without
/// their fields and marked so; light fields stay.
#[tokio::test]
async fn heavy_custom_fields_are_left_out_not_the_list() {
    let heavy = format!(r#"{{"a":[{}]}}"#, vec![r#""""#; 16_000].join(","));
    let items: Vec<String> = (0..60)
        .map(|i| {
            let fields = if i % 10 == 0 { r#"{"k":"light"}"# } else { &heavy };
            format!(
                r#"{{"_id":"r{i}","rid":"r{i}","t":"p","name":"r{i}","u":{{"_id":"x"}},"customFields":{fields},"lastMessage":{{"_id":"m","rid":"r{i}","msg":"hi","ts":{{"$date":1}},"u":{{"_id":"x"}}}}}}"#
            )
        })
        .collect();
    let (port, _) = serve_stream(move |_| updates(&items)).await;
    let c = client_with(
        port,
        RestConfig {
            element_weight_cap: bound::PHONE_ELEMENT_CAP,
            answer_kept_cap: bound::PHONE_ANSWER_KEPT_CAP,
            ..RestConfig::default()
        },
    );
    // Whether each kept its fields, and whether it is marked without them.
    let check = |what: &str, found: Vec<(Option<Value>, bool)>| {
        assert_eq!(found.len(), 60, "{what}");
        let mut kept = 0;
        for (i, (fields, dropped)) in found.iter().enumerate() {
            assert_eq!(fields.is_none(), *dropped, "{what} {i}");
            if i % 10 == 0 {
                assert_eq!(fields, &Some(json!({"k": "light"})), "{what} {i}");
            } else {
                kept += usize::from(fields.is_some());
            }
        }
        assert!((1..=4).contains(&kept), "{what}: {kept} heavy ones kept");
    };
    let rooms = c.rooms_get(None).await.unwrap();
    assert_eq!((rooms.refused, rooms.dropped), (0, 0));
    assert!(rooms.update.iter().all(|r| r.last_message.is_some()));
    check(
        "rooms",
        rooms
            .update
            .into_iter()
            .map(|r| (r.custom_fields, r.bounded.custom_fields_dropped))
            .collect(),
    );
    let subs = c.subscriptions_get(None).await.unwrap();
    assert_eq!((subs.refused, subs.dropped), (0, 0));
    check(
        "subscriptions",
        subs.update
            .into_iter()
            .map(|s| (s.custom_fields, s.bounded.custom_fields_dropped))
            .collect(),
    );
}

/// Past the answer's bound rooms are listed without their last messages,
/// the heaviest first; only a list whose rooms alone pass it fails.
#[tokio::test]
async fn heavy_last_messages_are_left_out_not_the_rooms() {
    let room = |i: usize, topic: usize, text: usize| {
        format!(
            r#"{{"_id":"r{i}","t":"c","name":"r{i}","topic":"{}","lastMessage":{{"_id":"m{i}","rid":"r{i}","msg":"","t":"e2e","content":{{"algorithm":"x","ciphertext":"{}"}},"ts":{{"$date":1}},"u":{{"_id":"x"}}}}}}"#,
            "t".repeat(topic),
            "c".repeat(text),
        )
    };
    let last: Vec<String> = (0..60)
        .map(|i| room(i, 0, if i % 10 == 0 { 10 } else { 50_000 }))
        .collect();
    let bare: Vec<String> = (0..60).map(|i| room(i, 50_000, 10)).collect();
    let (port, _) = serve_stream(move |req| {
        updates(if req.contains("updatedSince=") {
            &bare
        } else {
            &last
        })
    })
    .await;
    let c = client_with(
        port,
        RestConfig {
            answer_kept_cap: 1 << 20,
            ..RestConfig::default()
        },
    );
    let rooms = c.rooms_get(None).await.unwrap().update;
    assert_eq!(rooms.len(), 60);
    let kept = |light: bool| {
        rooms
            .iter()
            .enumerate()
            .filter(|(i, r)| (i % 10 == 0) == light && r.last_message.is_some())
            .count()
    };
    assert_eq!(kept(true), 6);
    assert!((5..20).contains(&kept(false)), "{}", kept(false));
    let e = c.rooms_get(RcDate::from_millis(1)).await.unwrap_err();
    assert!(matches!(e, Error::BodyTooLarge), "{e:?}");
}

/// At a phone's bounds a list of 400 rooms is whole whatever their last
/// messages are, and some keep theirs; a list and a delta alike.
#[tokio::test]
async fn a_phone_lists_every_room_whatever_its_last_message() {
    const N: usize = 400;
    let chain = format!("{}0{}", r#"{"a":"#.repeat(12), "}".repeat(12));
    let nested = format!(r#""content":{{"a":[{}]}}"#, vec![chain; 150].join(","));
    let mentions: Vec<String> = (0..1_000)
        .map(|i| format!(r#"{{"_id":"u{i}","username":"user{i}"}}"#))
        .collect();
    let mentions = format!(r#""mentions":[{}]"#, mentions.join(","));
    for (what, part) in [("nested content", nested), ("mentions", mentions)] {
        let items: Vec<String> = (0..N)
            .map(|i| {
                format!(
                    r#"{{"_id":"r{i}","t":"c","name":"r{i}","lastMessage":{{"_id":"m{i}","rid":"r{i}","msg":"hi","ts":{{"$date":1}},"u":{{"_id":"x"}},{part}}}}}"#
                )
            })
            .collect();
        let (port, _) = serve_stream(move |_| updates(&items)).await;
        let c = client_with(
            port,
            RestConfig {
                element_weight_cap: bound::PHONE_ELEMENT_CAP,
                answer_kept_cap: bound::PHONE_ANSWER_KEPT_CAP,
                ..RestConfig::default()
            },
        );
        for since in [None, RcDate::from_millis(1)] {
            let rooms = c.rooms_get(since).await.unwrap();
            assert_eq!((rooms.refused, rooms.dropped), (0, 0), "{what}");
            assert_eq!(rooms.update.len(), N, "{what}");
            let kept = rooms
                .update
                .iter()
                .filter(|r| r.last_message.is_some())
                .count();
            println!("{what}: {kept} of {N} keep their last message");
            assert!((20..N).contains(&kept), "{what}: {kept}");
        }
    }
}

/// A page of messages that keeps too much is asked again with fewer: the
/// page's counts lead on to the next, and all of them are reached.
#[tokio::test]
async fn heavy_message_pages_are_asked_in_parts() {
    const N: usize = 50;
    let (port, stats) = serve_stream(|req| {
        let offset: usize = param(req, "offset").unwrap().parse().unwrap();
        let count: usize = param(req, "count").unwrap().parse().unwrap();
        let text = "t".repeat(40_000);
        let items: Vec<String> = (offset..(offset + count).min(N))
            .map(|i| format!(r#"{{"_id":"m{i}","rid":"R","msg":"{text}","ts":{{"$date":{}}},"u":{{"_id":"x"}}}}"#, 1_000 - i))
            .collect();
        let key = if req.contains("getThreadsList") {
            "threads"
        } else {
            "messages"
        };
        ok_json(format!(
            r#"{{"{key}":[{}],"count":{},"offset":{offset},"total":{N},"success":true}}"#,
            items.join(","),
            items.len()
        ))
    })
    .await;
    let with_cap = |cap: usize| {
        client_with(
            port,
            RestConfig {
                answer_kept_cap: cap,
                ..RestConfig::default()
            },
        )
    };
    let c = with_cap(1 << 20);
    for which in 0..6 {
        let page = async |offset: usize| {
            let (o, n) = (offset as u64, N as u64);
            match which {
                0 => c.thread_messages_latest("T", o, n).await,
                1 => c.thread_messages("T", o, n).await,
                2 => c.threads_list("R", None, None, o, n).await,
                3 => c.get_pinned("R", o, n).await,
                4 => c.get_starred("R", o, n).await,
                _ => c.get_mentioned("R", o, n).await,
            }
        };
        let mut ids: Vec<String> = Vec::new();
        loop {
            let p = page(ids.len()).await.unwrap();
            assert!(p.raw_len > 0, "{which}");
            ids.extend(p.items.iter().map(|m| m.id.clone()));
            if !p.has_more() {
                break;
            }
        }
        let all: Vec<String> = (0..N).map(|i| format!("m{i}")).collect();
        assert_eq!(ids, all, "{which}");
    }
    // One message alone past the bound ends in the error.
    let before = stats.requests();
    let e = with_cap(20_000).get_pinned("R", 0, 4).await.unwrap_err();
    assert!(matches!(e, Error::BodyTooLarge), "{e:?}");
    assert_eq!(stats.requests() - before, 3);
}
