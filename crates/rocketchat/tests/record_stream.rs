//! A streamed record answer: what the parser may hold, and how it ends.

#![allow(clippy::unwrap_used)]

mod common;

use std::time::Duration;

use common::{Chunks, serve_stream};
use rocketchat::rest::RestConfig;
use rocketchat::{Credentials, Error, RcDate, RestClient, ServerUrl, TlsConfig};

const SMALL_CAP: usize = 16 << 10;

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

fn message(id: &str, ts: i64) -> String {
    format!(
        r#"{{"_id":"{id}","rid":"R","msg":"{id}","ts":{{"$date":{ts}}},"_updatedAt":{{"$date":{ts}}},"u":{{"_id":"x","username":"x"}}}}"#
    )
}

/// 9 MiB under a key no slot reads: the body is parsed streamed.
fn pad() -> String {
    format!(r#""skipped":"{}","#, "s".repeat(9 << 20))
}

/// A close-delimited body (no `Content-Length`): it ends cleanly when the
/// server closes after the last piece.
fn body(pieces: Vec<Vec<u8>>) -> (String, Vec<(String, String)>, Chunks) {
    ("200 OK".into(), Vec::new(), Box::new(pieces.into_iter()))
}

/// The bytes of a string or key past the guard's limit never reach the
/// parser: a raw control character there (invalid JSON) is dropped with the
/// rest. The element holding it is refused (a long string and a long key),
/// its `ts` after it still counts, the others are kept; a single record is
/// `Refused`. Today the parse fails on the control character.
#[tokio::test]
async fn bytes_past_the_string_limit_never_reach_the_parser() {
    // Past the guard's limit, max(SMALL_CAP, 64 KiB), plus a few bytes.
    let long = "a".repeat(80 << 10);
    let (port, _) = serve_stream(move |req| {
        let tail = format!("{long}\u{1}{long}");
        if req.starts_with("GET /api/v1/chat.getMessage") {
            return body(vec![
                format!(r#"{{{}"message":{{"_id":"m","rid":"R","msg":""#, pad()).into_bytes(),
                tail.into_bytes(),
                br#""},"success":true}"#.to_vec(),
            ]);
        }
        body(vec![
            format!(r#"{{{}"messages":[{},"#, pad(), message("new", 9_000)).into_bytes(),
            br#"{"_id":"str","rid":"R","msg":""#.to_vec(),
            tail.clone().into_bytes(),
            br#"","ts":{"$date":500}},{"_id":"key","rid":"R",""#.to_vec(),
            tail.into_bytes(),
            format!(
                r#"":1,"ts":{{"$date":400}}}},{}],"success":true}}"#,
                message("old", 1_000)
            )
            .into_bytes(),
        ])
    })
    .await;
    let c = small_cap_client(port);
    let h = c.load_history("R", None, 50, None).await.unwrap();
    let ids: Vec<_> = h.messages.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["new", "old"]);
    assert_eq!((h.raw_len, h.refused, h.dropped), (4, 2, 0));
    assert_eq!(h.raw_oldest_ts, RcDate::from_millis(400));
    let e = c.get_message("m").await.unwrap_err();
    assert!(matches!(e, Error::Refused), "{e:?}");
}

/// A streamed body nested past 127 containers fails as a whole, as the
/// `Value` parse failed it before, also where the deep value is skipped;
/// 127 still reads.
#[tokio::test]
async fn a_streamed_body_nested_past_the_limit_fails() {
    for (arrays, ok) in [(126, true), (127, false)] {
        let (port, stats) = serve_stream(move |_| {
            // The envelope is one level: `arrays + 1` in all.
            let deep = format!("{}{}", "[".repeat(arrays), "]".repeat(arrays));
            body(vec![
                format!(r#"{{{}"messages":[],"x":{deep},"success":true}}"#, pad()).into_bytes(),
            ])
        })
        .await;
        let c = client(port);
        let r = c.load_history("R", None, 50, None).await;
        assert_eq!(r.is_ok(), ok, "{arrays}: {r:?}");
        if let Err(e) = r {
            let text = e.to_string();
            assert!(text.contains("invalid JSON"), "{text}");
            assert!(!text.contains("sss"), "{text}");
        }
        assert_eq!(stats.requests(), 1);
    }
}

/// An endless run of opening brackets in a skipped value fails at once
/// instead of growing serde_json's bracket stack until the time limit.
#[tokio::test]
async fn endless_brackets_in_a_skipped_value_fail_at_once() {
    let (port, _) = serve_stream(|_| {
        let head = std::iter::once(format!(r#"{{{}"messages":[],"x":"#, pad()).into_bytes());
        let endless = std::iter::repeat(vec![b'['; 64 << 10]);
        ("200 OK".into(), Vec::new(), Box::new(head.chain(endless)))
    })
    .await;
    let c = client_with(
        port,
        RestConfig {
            api_timeout: Duration::from_secs(30),
            ..RestConfig::default()
        },
    );
    let e = c.load_history("R", None, 50, None).await.unwrap_err();
    assert!(matches!(e, Error::Protocol(_)), "{e:?}");
    assert!(e.to_string().contains("invalid JSON"), "{e}");
}

/// A 2xx body that ends cleanly (close-delimited) in the middle of the list
/// or of the envelope is an error, never the elements read so far: in place
/// and streamed, for a list and for a single record.
#[tokio::test]
async fn a_body_cut_cleanly_is_an_error() {
    let m1 = message("m1", 2_000);
    let m2 = message("m2", 1_000);
    let cuts: Vec<(&str, String)> = vec![
        ("list", format!(r#""success":true,"messages":[{m1},{m2}"#)),
        (
            "list",
            format!(r#""success":true,"messages":[{m1},{{"_id":"m2","rid":"R","ms"#),
        ),
        ("one", format!(r#""success":true,"message":{m1}"#)),
        (
            "one",
            r#""success":true,"message":{"_id":"m1","rid":"R","ms"#.to_owned(),
        ),
    ];
    for (kind, cut) in cuts {
        for streamed in [false, true] {
            let text = format!("{{{}{cut}", if streamed { pad() } else { String::new() });
            let (port, _) = serve_stream(move |_| body(vec![text.clone().into_bytes()])).await;
            let c = client(port);
            let e = if kind == "list" {
                c.load_history("R", None, 50, None)
                    .await
                    .map(drop)
                    .unwrap_err()
            } else {
                c.get_message("m1").await.map(drop).unwrap_err()
            };
            let shown = e.to_string();
            assert!(matches!(e, Error::Protocol(_)), "{kind} {streamed}: {e:?}");
            assert!(
                shown.contains("invalid JSON") && shown.contains("eof"),
                "{shown}"
            );
        }
    }
}

/// An `api_timeout` near `Duration::MAX` (no limit) does not panic.
#[tokio::test]
async fn an_unbounded_api_timeout_does_not_panic() {
    let (port, _) = serve_stream(|_| {
        body(vec![
            format!(r#"{{"message":{},"success":true}}"#, message("m1", 1_000)).into_bytes(),
        ])
    })
    .await;
    let c = client_with(
        port,
        RestConfig {
            api_timeout: Duration::MAX,
            ..RestConfig::default()
        },
    );
    assert_eq!(c.get_message("m1").await.unwrap().id, "m1");
}

/// A string that is not UTF-8 (continuation bytes only) fails the answer as
/// invalid JSON, as the whole-body parse failed it: the element is not
/// refused and the one after it is not returned. (That the parser is given
/// only a short prefix of it is the unit test
/// `the_guard_cuts_a_string_that_is_not_utf8`.)
#[tokio::test]
async fn a_string_that_is_not_utf8_fails_the_answer() {
    let (port, _) = serve_stream(|_| {
        body(vec![
            format!(r#"{{{}"messages":[{{"_id":"m","rid":"R","msg":""#, pad()).into_bytes(),
            vec![0x80; 4 << 20],
            format!(r#""}},{}],"success":true}}"#, message("old", 1_000)).into_bytes(),
        ])
    })
    .await;
    let c = small_cap_client(port);
    let e = c.load_history("R", None, 50, None).await.unwrap_err();
    assert!(matches!(e, Error::Protocol(_)), "{e:?}");
    assert!(e.to_string().contains("invalid JSON"), "{e}");
}

/// The error of a body nested past the limit counts the bytes up to the
/// bracket that failed it, also when that is in the first read, and keeps
/// the hint for an HTML page.
#[tokio::test]
async fn a_body_nested_past_the_limit_says_where() {
    for (start, shown) in [
        // The envelope's `{`, then 126 `[`: the next one is the 128th open.
        (r#"{"messages":[],"x":"#, "; 145 bytes"),
        ("<html>", "; 133 bytes, an HTML page?"),
    ] {
        let (port, _) = serve_stream(move |_| {
            let head = std::iter::once(start.as_bytes().to_vec());
            let endless = std::iter::repeat(vec![b'['; 64 << 10]);
            ("200 OK".into(), Vec::new(), Box::new(head.chain(endless)))
        })
        .await;
        let c = client_with(
            port,
            RestConfig {
                api_timeout: Duration::from_secs(30),
                ..RestConfig::default()
            },
        );
        let e = c.load_history("R", None, 50, None).await.unwrap_err();
        let text = e.to_string();
        assert!(
            text.ends_with(&format!("nested deeper than 127 levels{shown}")),
            "{text}"
        );
    }
}

/// The guard's limit is at least the envelope's own cap for a scalar, also
/// under a smaller element cap: a `details` text between the two is whole in
/// a streamed answer, as it is in place (`Error::from_response` keeps
/// `details` under 64 KiB of JSON; `error` and the other texts it cuts to
/// 512 characters).
#[tokio::test]
async fn an_envelope_scalar_past_a_small_element_cap_is_whole() {
    // Near the largest scalar the envelope keeps (64 KiB of weight: the
    // object, its key and its string value weigh 256 each besides their
    // bytes), and under 64 KiB of JSON.
    let text = "e".repeat((64 << 10) - 1024);
    let mut seen = Vec::new();
    for streamed in [false, true] {
        let answer = format!(
            r#"{{{}"success":false,"error":"x","details":{{"k":"{text}"}}}}"#,
            if streamed { pad() } else { String::new() }
        );
        let (port, _) = serve_stream(move |_| body(vec![answer.clone().into_bytes()])).await;
        let c = small_cap_client(port);
        match c.load_history("R", None, 50, None).await.unwrap_err() {
            Error::Api { details, .. } => seen.push(details),
            e => panic!("{streamed}: {e:?}"),
        }
    }
    assert_eq!(seen[0], Some(serde_json::json!({ "k": text })));
    assert_eq!(seen[0], seen[1]);
}
