//! REST client behaviour against in-process HTTP servers: redirects, timeouts,
//! error envelopes.

#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::{body_json, http_response, joined, json_ok, serve, serve_noread};
use rocketchat::rest::RestConfig;
use rocketchat::rest::{HistoryCursor, UploadSource};
use rocketchat::{Credentials, Error, RestClient, ServerUrl, TlsConfig};
use serde_json::{Value, json};

/// The whole file of a download.
async fn file_of(d: rocketchat::rest::Download) -> rocketchat::Result<Vec<u8>> {
    futures::TryStreamExt::try_fold(d.stream(), Vec::new(), |mut all, chunk| async move {
        all.extend_from_slice(&chunk);
        Ok(all)
    })
    .await
}

fn client_with(base: &str, config: RestConfig) -> RestClient {
    let tls = TlsConfig::new().build().unwrap();
    let c = RestClient::with_config(ServerUrl::parse(base).unwrap(), &tls, config).unwrap();
    c.set_credentials(Some(Credentials::new("UID123", "SECRET-AUTH-TOKEN")));
    c
}

fn client(base: &str) -> RestClient {
    client_with(base, RestConfig::default())
}

fn redirect_to(status: &'static str, location: String) -> impl Fn(&str) -> Option<String> {
    move |_| Some(http_response(status, &[("Location", &location)], ""))
}

#[tokio::test]
async fn api_cross_origin_redirect_is_refused() {
    let (pb, log_b) = serve(|_| Some(json_ok(r#"{"_id":"x","success":true}"#))).await;
    let (pa, _) = serve(redirect_to(
        "307 Temporary Redirect",
        format!("http://localhost:{pb}/api/v1/me"),
    ))
    .await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    match c.me().await {
        Err(Error::Redirect {
            location,
            cross_origin: true,
        }) => assert!(location.contains(&pb.to_string())),
        other => panic!("{other:?}"),
    }
    assert!(
        log_b.lock().unwrap().is_empty(),
        "foreign host was contacted"
    );
}

#[tokio::test]
async fn login_body_is_not_reposted_cross_origin() {
    let (pb, log_b) = serve(|_| Some(json_ok("{}"))).await;
    let (pa, _) = serve(redirect_to(
        "307 Temporary Redirect",
        format!("http://localhost:{pb}/api/v1/login"),
    ))
    .await;
    let tls = TlsConfig::new().build().unwrap();
    let c = RestClient::new(
        ServerUrl::parse(&format!("http://127.0.0.1:{pa}")).unwrap(),
        &tls,
    )
    .unwrap();
    let e = c
        .login_password("alice", "alicepass", None)
        .await
        .unwrap_err();
    assert!(matches!(e, Error::Redirect { .. }), "{e:?}");
    assert!(log_b.lock().unwrap().is_empty());
}

#[tokio::test]
async fn same_origin_redirect_keeps_auth() {
    let (pa, log) = serve(|req| {
        let authed = req
            .to_ascii_lowercase()
            .contains("x-auth-token: secret-auth-token");
        if req.starts_with("GET /api/v1/me ") {
            Some(http_response(
                "302 Found",
                &[("Location", "/api/v1/me2")],
                "",
            ))
        } else if req.starts_with("GET /api/v1/me2 ") && authed {
            Some(json_ok(
                r#"{"_id":"UID123","username":"alice","success":true}"#,
            ))
        } else {
            Some(http_response("401 Unauthorized", &[], ""))
        }
    })
    .await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    let me = c.me().await.unwrap();
    assert_eq!(me.username.as_deref(), Some("alice"));
    assert_eq!(log.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn download_redirect_to_foreign_storage_drops_credentials() {
    let (pb, log_b) = serve(|_| {
        Some(http_response(
            "200 OK",
            &[("Content-Type", "image/png")],
            "ok",
        ))
    })
    .await;
    let (pa, log_a) = serve(redirect_to(
        "302 Found",
        format!("http://localhost:{pb}/bucket/x.png?X-Amz-Signature=abc"),
    ))
    .await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    let d = c.download("/file-upload/abc/x.png").await.unwrap();
    assert_eq!(d.content_type.as_deref(), Some("image/png"));
    assert_eq!(&file_of(d).await.unwrap()[..], b"ok");
    assert!(joined(&log_a).contains("x-auth-token: secret-auth-token"));
    // `/avatar/` only reads the credentials from cookies.
    assert!(
        joined(&log_a).contains("cookie: rc_uid=uid123; rc_token=secret-auth-token"),
        "{}",
        joined(&log_a)
    );
    let b = joined(&log_b);
    assert!(b.contains("x-amz-signature=abc"));
    for h in [
        "x-auth-token",
        "x-user-id",
        "cookie",
        "referer",
        "authorization",
    ] {
        assert!(!b.contains(h), "{h} sent to foreign storage:\n{b}");
    }
}

#[tokio::test]
async fn foreign_download_never_gets_credentials() {
    let (pb, log_b) = serve(|_| Some(http_response("200 OK", &[], "img"))).await;
    let c = client("http://127.0.0.1:9");
    let d = c
        .download(&format!("http://localhost:{pb}/preview.png"))
        .await
        .unwrap();
    assert_eq!(&file_of(d).await.unwrap()[..], b"img");
    assert!(!joined(&log_b).contains("x-auth-token"));
}

#[tokio::test]
async fn same_origin_non_asset_download_is_anonymous() {
    let (pa, log) = serve(|_| Some(http_response("200 OK", &[], "x"))).await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    for path in [
        "/api/v1/logout",
        "/api/apps/private/app/hash/act",
        "/file-upload/../api/v1/logout",
    ] {
        c.download(path).await.unwrap();
        c.download(&format!("http://127.0.0.1:{pa}{path}"))
            .await
            .unwrap();
    }
    let sent = joined(&log);
    assert!(sent.contains("get /api/v1/logout"), "{sent}");
    for h in ["x-auth-token", "x-user-id", "cookie"] {
        assert!(!sent.contains(h), "{h} sent to a non-asset path:\n{sent}");
    }
    log.lock().unwrap().clear();
    c.download("/avatar/alice?size=64").await.unwrap();
    assert!(joined(&log).contains("rc_token=secret-auth-token"));
}

#[tokio::test]
async fn encoded_separator_paths_are_anonymous() {
    let (pa, log) = serve(|_| Some(http_response("200 OK", &[], "x"))).await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    for path in [
        "/file-upload/..%2Fapi/v1/users.requestDataDownload",
        "/avatar/..%5Capi/v1/logout",
        "/file-upload/%2E%2E%2fapi/v1/logout",
        "/file-upload/..%252Fapi/v1/logout",
    ] {
        c.download(path).await.unwrap();
    }
    let sent = joined(&log);
    assert_eq!(log.lock().unwrap().len(), 4, "{sent}");
    for h in ["x-auth-token", "x-user-id", "cookie"] {
        assert!(
            !sent.contains(h),
            "{h} sent to a non-canonical path:\n{sent}"
        );
    }
}

#[tokio::test]
async fn asset_redirect_to_api_path_drops_credentials() {
    let (pa, log) = serve(|req| {
        Some(if req.starts_with("GET /file-upload/") {
            http_response("302 Found", &[("Location", "/api/v1/logout")], "")
        } else {
            http_response("200 OK", &[], "x")
        })
    })
    .await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    c.download("/file-upload/abc/x.png").await.unwrap();
    let requests = log.lock().unwrap().clone();
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert!(requests[0].to_ascii_lowercase().contains("x-auth-token"));
    let second = requests[1].to_ascii_lowercase();
    assert!(second.starts_with("get /api/v1/logout"), "{second}");
    for h in ["x-auth-token", "x-user-id", "cookie"] {
        assert!(!second.contains(h), "{h} followed a redirect:\n{second}");
    }
}

#[tokio::test]
async fn hung_server_times_out() {
    let (pa, _) = serve(|_| None).await;
    let c = client_with(
        &format!("http://127.0.0.1:{pa}"),
        RestConfig {
            api_timeout: Duration::from_secs(1),
            read_timeout: Duration::from_millis(800),
            ..RestConfig::default()
        },
    );
    let start = Instant::now();
    let e = c.me().await.unwrap_err();
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(matches!(&e, Error::Http(h) if h.is_timeout()), "{e:?}");
    assert!(e.is_transient());
    let start = Instant::now();
    let e = c.download("/file-upload/x").await.unwrap_err();
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "download read timeout"
    );
    assert!(matches!(&e, Error::Http(h) if h.is_timeout()), "{e:?}");
}

#[tokio::test]
async fn method_call_http_errors() {
    let (pa, _) = serve(|_| {
        Some(http_response(
            "500 Internal Server Error",
            &[("Content-Type", "application/json")],
            r#"{"success":false,"message":"404"}"#,
        ))
    })
    .await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    let r = c
        .method_call_raw("loadHistory", serde_json::json!([]), false)
        .await;
    assert!(r.is_err(), "{r:?}");

    // Pre-8.9 server: no `rooms.history` route, so `loadHistory` is used.
    let (pa, _) = serve(|req| {
        Some(if req.contains("rooms.history") {
            http_response("404 Not Found", &[("Content-Type", "text/plain")], "404 Not Found")
        } else {
            json_ok(
                r#"{"success":true,"message":"{\"msg\":\"result\",\"id\":\"1\",\"result\":false}"}"#,
            )
        })
    })
    .await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    let e = c.load_history("nope", None, 10, None).await.unwrap_err();
    assert_eq!(e.api_error_code(), Some("error-not-allowed"));
}

#[tokio::test]
async fn load_history_uses_rooms_history() {
    let (pa, log) = serve(|req| {
        Some(if req.contains("roomId=gone") {
            http_response(
                "404 Not Found",
                &[("Content-Type", "application/json")],
                r#"{"success":false,"error":"Resource not found"}"#,
            )
        } else {
            json_ok(
                r#"{"messages":[{"_id":"m1","rid":"r1","msg":"hi","ts":"2026-11-08T11:01:23.320Z","u":{"_id":"u1","username":"a"}}],"cursor":{"next":null,"previous":null},"unreadNotLoaded":0,"success":true}"#,
            )
        })
    })
    .await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    let before = rocketchat::RcDate::from_millis(1_794_135_683_320);
    let h = c.load_history("r1", before, 5, None).await.unwrap();
    assert_eq!(h.messages.len(), 1);
    assert_eq!(h.messages[0].id, "m1");
    let reqs = log.lock().unwrap().join("\n");
    assert!(
        reqs.contains("GET /api/v1/rooms.history?roomId=r1&count=5"),
        "{reqs}"
    );
    assert!(reqs.contains("previous=1794135683321"), "{reqs}");
    assert!(!reqs.contains("method.call"), "{reqs}");

    // A missing room is an API error, not a reason to fall back.
    let e = c.load_history("gone", None, 5, None).await.unwrap_err();
    assert!(
        matches!(e, rocketchat::Error::Api { status: 404, .. }),
        "{e:?}"
    );
    assert!(!log.lock().unwrap().join("\n").contains("method.call"));
}

#[tokio::test]
async fn http_200_with_success_false() {
    let (pa, _) = serve(|_| {
        Some(json_ok(
            r#"{"success":false,"error":"no [error-x]","errorType":"error-x"}"#,
        ))
    })
    .await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    assert_eq!(c.me().await.unwrap_err().api_error_code(), Some("error-x"));
}

/// A login whose answer names no usable user id is refused: nothing of it is
/// kept, and the error does not quote it.
#[tokio::test]
async fn a_login_without_a_usable_user_id_is_refused() {
    let long = "x".repeat(256);
    let refused = ["", "a:b", "../b", "a b", "a\\nb", "\u{430}", ".", &long];
    for (id, good) in refused
        .iter()
        .map(|id| (*id, false))
        .chain([("rbAXPnMktTFbNpwtJ", true), ("rocket.cat", true)])
    {
        let body = format!(
            r#"{{"status":"success","data":{{"userId":"{id}","authToken":"T","me":{{"_id":"U"}}}}}}"#
        );
        let (pa, _) = serve(move |_| Some(json_ok(&body))).await;
        let c = client(&format!("http://127.0.0.1:{pa}"));
        c.set_credentials(None);
        let r = c.login_password("u", "p", None).await;
        assert_eq!(r.is_ok(), good, "{id}: {r:?}");
        assert_eq!(c.credentials().is_some(), good, "{id}");
        if let Err(e) = r {
            assert!(matches!(e, Error::Protocol(_)), "{id}: {e:?}");
            assert!(id.len() < 3 || !e.to_string().contains(id), "{e}");
        }
    }
}

/// A body that is not JSON (cut off, an HTML page) or that does not fit the
/// type: the error text holds none of it.
#[tokio::test]
async fn invalid_json_errors_quote_no_body() {
    for (body, want) in [
        (
            r#"{"messages":[{"msg":"SECRET-BODY"#,
            "invalid JSON: EOF while parsing a string (eof at line 1 column 32); 32 bytes",
        ),
        (
            "<html>SECRET-BODY</html>",
            "invalid JSON: expected value (syntax at line 1 column 1); 24 bytes, an HTML page?",
        ),
    ] {
        let (pa, _) = serve(move |_| Some(json_ok(body))).await;
        let c = client(&format!("http://127.0.0.1:{pa}"));
        let text = c.me().await.unwrap_err().to_string();
        assert!(!text.contains("SECRET"), "{text}");
        assert!(text.contains(want), "{text}");
    }
    let (pa, _) = serve(|_| {
        Some(json_ok(
            r#"{"_id":"u1","username":"alice","active":"SECRET-BODY"}"#,
        ))
    })
    .await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    let e = c.me().await.unwrap_err();
    assert!(matches!(e, Error::Json(_)), "{e:?}");
    let text = e.to_string();
    assert!(!text.contains("SECRET"), "{text}");
    // `me` passes the gate of `User`: its fixed text, not serde's.
    assert!(text.starts_with("invalid JSON: invalid record"), "{text}");
}

#[tokio::test]
async fn redirect_loops_and_protocol_relative() {
    let (pb, log_b) = serve(|_| Some(json_ok("{}"))).await;
    let (pa, _) = serve(move |req| {
        if req.starts_with("GET /api/v1/me ") {
            Some(http_response(
                "302 Found",
                &[("Location", &format!("//localhost:{pb}/api/v1/me"))],
                "",
            ))
        } else {
            Some(http_response(
                "302 Found",
                &[("Location", "/api/v1/loop")],
                "",
            ))
        }
    })
    .await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    let e = c.me().await.unwrap_err();
    assert!(
        matches!(
            e,
            Error::Redirect {
                cross_origin: true,
                ..
            }
        ),
        "{e:?}"
    );
    assert!(log_b.lock().unwrap().is_empty());
    let e = c
        .get::<Value>("loop", &rocketchat::rest::Query::new())
        .await
        .unwrap_err();
    assert!(
        matches!(
            e,
            Error::Redirect {
                cross_origin: false,
                ..
            }
        ),
        "{e:?}"
    );
    assert!(e.to_string().contains("loop"));
}

fn slow(ms: u64, body: &'static str) -> impl Fn(&str) -> Option<String> {
    move |req| {
        std::thread::sleep(Duration::from_millis(ms));
        if req.starts_with("POST /api/v1/rooms.media/") {
            Some(json_ok(
                r#"{"file":{"_id":"F","url":"/file-upload/F/x"},"success":true}"#,
            ))
        } else {
            Some(json_ok(body))
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn read_timeout_does_not_cap_api_calls() {
    let (pa, _) = serve(slow(2000, r#"{"_id":"u","success":true}"#)).await;
    let c = client_with(
        &format!("http://127.0.0.1:{pa}"),
        RestConfig {
            api_timeout: Duration::from_secs(10),
            read_timeout: Duration::from_secs(1),
            ..RestConfig::default()
        },
    );
    assert_eq!(c.me().await.unwrap().id, "u");
}

#[tokio::test(flavor = "multi_thread")]
async fn transfers_are_not_bound_by_api_timeout() {
    let (pa, _) = serve(slow(2500, "ok")).await;
    let c = client_with(
        &format!("http://127.0.0.1:{pa}"),
        RestConfig {
            api_timeout: Duration::from_secs(1),
            read_timeout: Duration::from_secs(5),
            ..RestConfig::default()
        },
    );
    let up = c
        .upload_media(
            "R",
            "x.png".into(),
            "image/png".into(),
            UploadSource::Bytes(vec![0u8; 300_000].into()),
            None,
        )
        .await
        .unwrap();
    assert_eq!(up.id, "F");
    let d = c.download("/file-upload/F/x").await.unwrap();
    assert_eq!(&file_of(d).await.unwrap()[..], b"ok");
}

#[tokio::test]
async fn upload_without_response_times_out() {
    let (pa, log) = serve(|_| None).await;
    let c = client_with(
        &format!("http://127.0.0.1:{pa}"),
        RestConfig {
            upload_response_timeout: Duration::from_secs(1),
            ..RestConfig::default()
        },
    );
    let start = Instant::now();
    let e = c
        .upload_media(
            "R",
            "x.txt".into(),
            "text/plain".into(),
            UploadSource::Bytes(vec![b'a'; 20_000].into()),
            None,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(e, Error::Timeout("no response after upload")),
        "{e:?}"
    );
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(log.lock().unwrap()[0].contains("x.txt"));
}

#[tokio::test]
async fn stalled_upload_times_out() {
    let pa = serve_noread().await;
    let c = client_with(
        &format!("http://127.0.0.1:{pa}"),
        RestConfig {
            upload_stall_timeout: Duration::from_secs(1),
            ..RestConfig::default()
        },
    );
    let start = Instant::now();
    let e = c
        .upload_media(
            "R",
            "big.bin".into(),
            "application/octet-stream".into(),
            UploadSource::Bytes(vec![0u8; 64 << 20].into()),
            None,
        )
        .await
        .unwrap_err();
    assert!(matches!(e, Error::Timeout("upload stalled")), "{e:?}");
    assert!(start.elapsed() < Duration::from_secs(10));
}

/// Fake history: messages `(id, ts_ms)`, `end` exclusive, newest first. Serves
/// `rooms.history`, or only the `loadHistory` method when `legacy`.
fn history_server(msgs: Vec<(String, i64)>, legacy: bool) -> impl Fn(&str) -> Option<String> {
    history_server_capped(msgs, legacy, usize::MAX)
}

/// [`history_server`] whose `rooms.history` answers at most `cap` messages a
/// page, as the server's `API_Upper_Count_Limit` (`loadHistory` has no cap).
fn history_server_capped(
    msgs: Vec<(String, i64)>,
    legacy: bool,
    cap: usize,
) -> impl Fn(&str) -> Option<String> {
    move |req| {
        let page = |end: i64, limit: usize| -> Vec<Value> {
            let mut page: Vec<&(String, i64)> = msgs.iter().filter(|(_, ts)| *ts < end).collect();
            page.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            page.into_iter()
                .take(limit)
                .map(|(id, ts)| json!({"_id": id, "rid": "R", "msg": id, "ts": {"$date": ts}, "u": {"_id": "x"}}))
                .collect()
        };
        if let Some(rest) = req.strip_prefix("GET /api/v1/rooms.history?") {
            if legacy {
                return Some(http_response("404 Not Found", &[], "404 Not Found"));
            }
            let query = rest.split_whitespace().next().unwrap();
            let param = |k: &str| {
                query
                    .split('&')
                    .find_map(|kv| kv.strip_prefix(k)?.strip_prefix('='))
                    .map(|v| v.parse::<i64>().unwrap())
            };
            let out = page(
                param("previous").unwrap_or(i64::MAX),
                (param("count").unwrap() as usize).min(cap),
            );
            return Some(json_ok(
                &json!({"messages": out, "success": true}).to_string(),
            ));
        }
        let body = body_json(req);
        let frame: Value = serde_json::from_str(body["message"].as_str().unwrap()).unwrap();
        let p = &frame["params"];
        let out = page(
            p[1]["$date"].as_i64().unwrap_or(i64::MAX),
            p[2].as_u64().unwrap() as usize,
        );
        let inner = json!({"msg": "result", "id": frame["id"], "result": {"messages": out}});
        Some(json_ok(
            &json!({"message": inner.to_string(), "success": true}).to_string(),
        ))
    }
}

async fn collect_all(c: &RestClient, limit: u32) -> Vec<String> {
    let mut cursor = HistoryCursor::new("R", limit);
    let mut ids = Vec::new();
    for _ in 0..200 {
        let page = cursor.next_page(c).await.unwrap();
        if page.is_empty() {
            assert!(cursor.is_done());
            break;
        }
        ids.extend(page.into_iter().map(|m| m.id));
    }
    ids
}

#[tokio::test]
async fn history_cursor_handles_same_millisecond_runs() {
    let mut msgs: Vec<(String, i64)> = (0..50)
        .map(|i| (format!("new{i:03}"), 10_000 + i * 10))
        .collect();
    msgs.extend((0..60).map(|i| (format!("same{i:03}"), 5_000)));
    msgs.extend((0..5).map(|i| (format!("old{i}"), 1_000 + i)));
    let total = msgs.len();
    for legacy in [false, true] {
        let (pa, _) = serve(history_server(msgs.clone(), legacy)).await;
        let c = client(&format!("http://127.0.0.1:{pa}"));
        let ids = collect_all(&c, 20).await;
        let unique: std::collections::HashSet<_> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len(), "no duplicates");
        assert_eq!(ids.len(), total, "nothing skipped");
        assert_eq!(ids.last().unwrap(), "old0");
    }
}

#[tokio::test]
async fn history_cursor_steps_past_huge_same_millisecond_runs() {
    let mut msgs: Vec<(String, i64)> = (0..600).map(|i| (format!("same{i:03}"), 5_000)).collect();
    msgs.extend((0..3).map(|i| (format!("old{i}"), 1_000 + i)));
    for legacy in [false, true] {
        let (pa, _) = serve(history_server(msgs.clone(), legacy)).await;
        let c = client(&format!("http://127.0.0.1:{pa}"));
        let ids = collect_all(&c, 20).await;
        assert!(ids.iter().any(|i| i == "old0"), "reached older messages");
        assert!(ids.len() >= 403, "{}", ids.len());
    }
}

/// More than a page of messages in one millisecond on a server that clamps
/// `rooms.history` pages to 100: a doubled request answered with 100 is a
/// full page, not the start of the room, so the cursor steps past the
/// millisecond and reaches the older messages. The 50 of the 150 the cap
/// never returns are lost (as for the web); `loadHistory` has no cap.
#[tokio::test]
async fn history_cursor_reaches_older_messages_past_a_server_page_cap() {
    let mut msgs: Vec<(String, i64)> = (0..150).map(|i| (format!("same{i:03}"), 5_000)).collect();
    msgs.extend((0..10).map(|i| (format!("old{i}"), 1_000 + i)));
    for legacy in [false, true] {
        let (pa, _) = serve(history_server_capped(msgs.clone(), legacy, 100)).await;
        let c = client(&format!("http://127.0.0.1:{pa}"));
        let ids = collect_all(&c, 50).await;
        let unique: std::collections::HashSet<_> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len(), "no duplicates (legacy {legacy})");
        assert_eq!(ids.last().unwrap(), "old0", "legacy {legacy}");
        let want = if legacy { msgs.len() } else { 110 };
        assert!(ids.len() >= want, "legacy {legacy}: {}", ids.len());
    }
}

#[tokio::test]
async fn set_avatar_sends_multipart_image() {
    let (pa, log) = serve(|_| Some(json_ok(r#"{"success":true}"#))).await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    c.users_set_avatar("me.png", "image/png", b"\x89PNG-bytes".to_vec())
        .await
        .unwrap();
    // `joined` lowercases the log.
    let req = joined(&log);
    assert!(req.starts_with("post /api/v1/users.setavatar "), "{req}");
    assert!(req.contains("multipart/form-data; boundary="));
    assert!(req.contains(r#"name="image"; filename="me.png""#), "{req}");
    assert!(req.contains("content-type: image/png"));
    assert!(req.contains("png-bytes"));
    assert!(req.contains("secret-auth-token"));

    c.users_reset_avatar("UID123").await.unwrap();
    let req = log.lock().unwrap().last().cloned().unwrap();
    assert!(req.starts_with("POST /api/v1/users.resetAvatar "));
    assert_eq!(body_json(&req), json!({"userId": "UID123"}));
}

/// `room_member_total` reads `total` of a one-row page (the captured
/// `room_members_online.json`); the status filter goes as `status[]`.
#[tokio::test]
async fn room_member_total_reads_the_page_total() {
    let fixture = std::fs::read_to_string(format!(
        "{}/tests/fixtures/room_members_online.json",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    let (pa, log) = serve(move |_| Some(json_ok(&fixture))).await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    assert_eq!(c.room_member_total("G1", &["online"]).await.unwrap(), 1);
    assert_eq!(c.room_member_total("G1", &[]).await.unwrap(), 1);
    let reqs = log.lock().unwrap().join("\n");
    assert!(
        reqs.contains(
            "GET /api/v1/rooms.membersOrderedByRole?roomId=G1&count=1&status%5B%5D=online "
        ),
        "{reqs}"
    );
    assert!(
        reqs.contains("GET /api/v1/rooms.membersOrderedByRole?roomId=G1&count=1 "),
        "{reqs}"
    );
}

#[tokio::test]
async fn set_utc_offset_posts_the_preference() {
    let (pa, log) = serve(|_| Some(json_ok(r#"{"user":{"_id":"UID123"},"success":true}"#))).await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    c.set_utc_offset(-3.5).await.unwrap();
    let reqs = log.lock().unwrap().clone();
    let req = reqs
        .iter()
        .find(|r| r.starts_with("POST /api/v1/users.setPreferences"))
        .expect("users.setPreferences");
    assert_eq!(body_json(req), json!({"data": {"utcOffset": -3.5}}));
}

#[tokio::test]
async fn set_status_posts_the_expiry() {
    let (pa, log) = serve(|_| Some(json_ok(r#"{"success":true}"#))).await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    let at = rocketchat::RcDate::parse_iso("2026-11-27T21:00:00.000Z");
    c.users_set_status(rocketchat::models::UserStatus::Busy, Some("Vacation"), at)
        .await
        .unwrap();
    c.users_set_status_message("Lunch", at).await.unwrap();
    c.users_set_status_message("", None).await.unwrap();
    let reqs: Vec<String> = log
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r.starts_with("POST /api/v1/users.setStatus"))
        .cloned()
        .collect();
    assert_eq!(reqs.len(), 3);
    assert_eq!(
        body_json(&reqs[0]),
        json!({"status": "busy", "message": "Vacation", "expiresAt": "2026-11-27T21:00:00.000Z"})
    );
    assert_eq!(
        body_json(&reqs[1]),
        json!({"message": "Lunch", "expiresAt": "2026-11-27T21:00:00.000Z"})
    );
    assert_eq!(body_json(&reqs[2]), json!({"message": ""}));
}

fn ugc_fixture(name: &str) -> &'static str {
    match name {
        "invalid_channel" => include_str!("fixtures/ugc/im_block_user_invalid_channel.json"),
        "method_ok" => include_str!("fixtures/ugc/method_call_block_user.json"),
        "not_allowed" => include_str!("fixtures/ugc/users_delete_own_account_not_allowed.json"),
        "invalid_password" => {
            include_str!("fixtures/ugc/users_delete_own_account_invalid_password.json")
        }
        "last_owner" => include_str!("fixtures/ugc/users_delete_own_account_last_owner.json"),
        _ => unreachable!(),
    }
}

fn bad_request(body: &str) -> String {
    http_response(
        "400 Bad Request",
        &[("Content-Type", "application/json")],
        body,
    )
}

#[tokio::test]
async fn dm_block_picks_the_api_by_server_version() {
    let (pa, log) = serve(|req| {
        Some(if req.contains("im.blockUser") && req.contains("old") {
            http_response(
                "404 Not Found",
                &[("Content-Type", "text/plain")],
                "Not Found",
            )
        } else if req.contains("im.blockUser") {
            json_ok(r#"{"success":true}"#)
        } else {
            json_ok(ugc_fixture("method_ok"))
        })
    })
    .await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    c.dm_set_blocked("r1", "u2", true, Some((8, 9, 1)))
        .await
        .unwrap();
    {
        let reqs = log.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        assert!(
            reqs[0].starts_with("POST /api/v1/im.blockUser"),
            "{}",
            reqs[0]
        );
        assert_eq!(body_json(&reqs[0]), json!({"roomId": "r1", "block": true}));
    }
    log.lock().unwrap().clear();
    c.dm_set_blocked("r1", "u2", false, Some((8, 5, 2)))
        .await
        .unwrap();
    {
        let reqs = log.lock().unwrap();
        assert_eq!(reqs.len(), 1);
        assert!(
            reqs[0].starts_with("POST /api/v1/method.call/unblockUser"),
            "{}",
            reqs[0]
        );
        let frame: Value =
            serde_json::from_str(body_json(&reqs[0])["message"].as_str().unwrap()).unwrap();
        assert_eq!(frame["method"], "unblockUser");
        assert_eq!(frame["params"], json!([{"rid": "r1", "blocked": "u2"}]));
    }
    // Unknown version: the endpoint first, the method when it is missing.
    log.lock().unwrap().clear();
    c.dm_set_blocked("old", "u2", true, None).await.unwrap();
    let reqs = log.lock().unwrap().join("\n");
    assert!(reqs.contains("POST /api/v1/im.blockUser"), "{reqs}");
    assert!(
        reqs.contains("POST /api/v1/method.call/blockUser"),
        "{reqs}"
    );
}

#[tokio::test]
async fn dm_block_errors_do_not_fall_back() {
    let (pa, log) = serve(|_| Some(bad_request(ugc_fixture("invalid_channel")))).await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    let e = c.dm_set_blocked("x", "u2", true, None).await.unwrap_err();
    assert_eq!(e.api_error_code(), Some("invalid-channel"));
    assert!(!joined(&log).contains("method.call"));
}

#[tokio::test]
async fn delete_own_account_body_and_errors() {
    let (pa, log) = serve(|req| {
        let body = body_json(req);
        Some(if body.get("confirmRelinquish").is_some() {
            json_ok(r#"{"success":true}"#)
        } else if body["password"] == rocketchat::auth::sha256_hex("right") {
            bad_request(ugc_fixture("last_owner"))
        } else if body["password"] == rocketchat::auth::sha256_hex("off") {
            bad_request(ugc_fixture("not_allowed"))
        } else {
            bad_request(ugc_fixture("invalid_password"))
        })
    })
    .await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    let e = c
        .users_delete_own_account("wrong", false)
        .await
        .unwrap_err();
    assert_eq!(e.api_error_code(), Some("error-invalid-password"));
    assert!(e.last_owner_rooms().is_none());
    let e = c.users_delete_own_account("off", false).await.unwrap_err();
    assert_eq!(e.api_error_code(), Some("error-not-allowed"));
    let e = c
        .users_delete_own_account("right", false)
        .await
        .unwrap_err();
    let rooms = e.last_owner_rooms().unwrap();
    assert_eq!(rooms.should_change_owner, vec!["rkprobe-g5851".to_owned()]);
    assert!(rooms.should_be_removed.is_empty());
    c.users_delete_own_account("right", true).await.unwrap();
    let reqs = log.lock().unwrap();
    assert!(reqs[0].starts_with("POST /api/v1/users.deleteOwnAccount"));
    assert_eq!(
        body_json(&reqs[3]),
        json!({"password": rocketchat::auth::sha256_hex("right"), "confirmRelinquish": true})
    );
}

/// A 2xx that does not say `success: true` (a portal's, a proxy's) is no
/// deletion.
#[tokio::test]
async fn delete_own_account_needs_a_success_answer() {
    for body in ["", "{}", r#"{"ok":true}"#] {
        let (pa, _log) = serve(move |_| Some(json_ok(body))).await;
        let c = client(&format!("http://127.0.0.1:{pa}"));
        let r = c.users_delete_own_account("pw", false).await;
        assert!(matches!(r, Err(rocketchat::Error::Protocol(_))), "{body}");
    }
}

#[tokio::test]
async fn message_read_receipts_asks_one_param() {
    let (pa, log) = serve(|_| {
        Some(json_ok(include_str!(
            "fixtures/synthetic_chat_get_message_read_receipts.json"
        )))
    })
    .await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    let r = c.message_read_receipts("aB3dE5fG7hJ9kL1mN").await.unwrap();
    assert_eq!(r.len(), 4);
    assert_eq!(r[0].user_id, "uS3rI4dX5yZ6wV7tQ");
    let reqs = log.lock().unwrap().join("\n");
    let line = reqs.lines().next().unwrap();
    assert_eq!(
        line,
        "GET /api/v1/chat.getMessageReadReceipts?messageId=aB3dE5fG7hJ9kL1mN HTTP/1.1"
    );
}

#[tokio::test]
async fn message_read_receipts_not_allowed_is_an_api_error() {
    let (pa, _) = serve(|req| {
        Some(bad_request(if req.contains("messageId=gone") {
            r#"{"success":false,"error":"Invalid message [error-invalid-message]","errorType":"error-invalid-message"}"#
        } else if req.contains("messageId=hidden") {
            r#"{"success":false,"error":"Invalid room [error-invalid-room]","errorType":"error-invalid-room"}"#
        } else {
            include_str!("fixtures/synthetic_chat_get_message_read_receipts_not_allowed.json")
        }))
    })
    .await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    let code = |e: Error| e.api_error_code().map(str::to_owned);
    let e = c.message_read_receipts("m1").await.unwrap_err();
    assert!(matches!(e, Error::Api { status: 400, .. }), "{e:?}");
    assert_eq!(code(e).as_deref(), Some("error-action-not-allowed"));
    let e = c.message_read_receipts("gone").await.unwrap_err();
    assert_eq!(code(e).as_deref(), Some("error-invalid-message"));
    let e = c.message_read_receipts("hidden").await.unwrap_err();
    assert_eq!(code(e).as_deref(), Some("error-invalid-room"));
}

/// A server that answers every request with `status` and a body that never
/// ends (8 KiB chunks, about 8 MB/s at most). The count goes up by one for
/// each connection on which a write failed: the client closed it.
async fn serve_endless(status: &'static str) -> (u16, Arc<AtomicUsize>) {
    serve_endless_with(status, 8192, Duration::from_millis(1)).await
}

/// [`serve_endless`] with `chunk` bytes every `every`.
async fn serve_endless_with(
    status: &'static str,
    chunk: usize,
    every: Duration,
) -> (u16, Arc<AtomicUsize>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let closed = Arc::new(AtomicUsize::new(0));
    let count = closed.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                return;
            };
            let count = count.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 65536];
                let mut seen = Vec::new();
                while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => seen.extend_from_slice(&buf[..n]),
                    }
                }
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n"
                );
                if s.write_all(head.as_bytes()).await.is_err() {
                    count.fetch_add(1, Ordering::SeqCst);
                    return;
                }
                let chunk = vec![b'x'; chunk];
                loop {
                    if s.write_all(&chunk).await.is_err() {
                        count.fetch_add(1, Ordering::SeqCst);
                        return;
                    }
                    tokio::time::sleep(every).await;
                }
            });
        }
    });
    (port, closed)
}

/// Waits until the server counted `n` connections closed by the client.
async fn wait_closed(closed: &AtomicUsize, n: usize) {
    tokio::time::timeout(Duration::from_secs(20), async {
        while closed.load(Ordering::SeqCst) < n {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "the client kept a connection open: {} of {n} closed",
            closed.load(Ordering::SeqCst)
        )
    });
}

/// A non-2xx answer whose body never ends gives its error after at most
/// 64 KiB, and the client drops the connection (the test fails by its own
/// timeout when the body is read whole).
#[tokio::test]
async fn endless_error_bodies_are_read_to_64_kib() {
    for status in ["500 Internal Server Error", "404 Not Found"] {
        let (pa, closed) = serve_endless(status).await;
        let code: u16 = status[..3].parse().unwrap();
        let c = client(&format!("http://127.0.0.1:{pa}"));
        let e = tokio::time::timeout(Duration::from_secs(20), c.me())
            .await
            .expect("the error body was read past 64 KiB")
            .unwrap_err();
        match &e {
            Error::Status { status, body } => {
                assert_eq!(*status, code);
                assert_eq!(body.len(), 512, "from_response keeps 512 characters");
            }
            other => panic!("{other:?}"),
        }
        let e = tokio::time::timeout(Duration::from_secs(20), c.download("/file-upload/x"))
            .await
            .expect("the download error body was read past 64 KiB")
            .err()
            .unwrap();
        assert!(
            matches!(&e, Error::Status { status, .. } if *status == code),
            "{e:?}"
        );
        wait_closed(&closed, 2).await;
    }
}

/// A failed download whose error body trickles (one byte every 20 ms, so
/// every single read is within the read timeout) gives its error once the
/// read timeout has passed.
#[tokio::test]
async fn trickling_download_error_bodies_end_at_the_read_timeout() {
    let (pa, closed) = serve_endless_with("404 Not Found", 1, Duration::from_millis(20)).await;
    let config = RestConfig {
        read_timeout: Duration::from_millis(300),
        ..RestConfig::default()
    };
    let c = client_with(&format!("http://127.0.0.1:{pa}"), config);
    let e = tokio::time::timeout(Duration::from_secs(20), c.download("/file-upload/x"))
        .await
        .expect("the trickling error body was read past the read timeout")
        .err()
        .unwrap();
    assert!(matches!(&e, Error::Status { status: 404, .. }), "{e:?}");
    wait_closed(&closed, 1).await;
}

fn block_action() -> rocketchat::uikit::UserInteraction {
    rocketchat::uikit::UserInteraction::BlockAction {
        action_id: "a".into(),
        payload: rocketchat::uikit::BlockActionPayload {
            block_id: "b".into(),
            value: None,
        },
        container: rocketchat::uikit::Container::Message("m1".into()),
        mid: Some("m1".into()),
        tmid: None,
        rid: Some("r1".into()),
        trigger_id: "T".into(),
    }
}

/// Method calls, app calls and the translation file read a non-2xx body that
/// never ends to 64 KiB too, and drop the connection.
#[tokio::test]
async fn endless_error_bodies_of_other_calls_are_read_to_64_kib() {
    let (pa, closed) = serve_endless("502 Bad Gateway").await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    let bound = Duration::from_secs(20);
    let is_502 = |e: &Error| matches!(e, Error::Status { status: 502, .. });
    let e = tokio::time::timeout(bound, c.method_call::<Value>("loadHistory", json!([])))
        .await
        .expect("method.call read the error body past 64 KiB")
        .unwrap_err();
    assert!(is_502(&e), "{e:?}");
    let e = tokio::time::timeout(
        bound,
        c.ui_interaction_with_timeout("app1", &block_action(), Duration::from_secs(60)),
    )
    .await
    .expect("ui.interaction read the error body past 64 KiB")
    .unwrap_err();
    assert!(is_502(&e), "{e:?}");
    let e = tokio::time::timeout(bound, c.app_settings("app1"))
        .await
        .expect("apps/<id>/settings read the error body past 64 KiB")
        .unwrap_err();
    assert!(is_502(&e), "{e:?}");
    let e = tokio::time::timeout(bound, c.server_translations("en"))
        .await
        .expect("the translation file read the error body past 64 KiB")
        .unwrap_err();
    assert!(is_502(&e), "{e:?}");
    wait_closed(&closed, 4).await;
}

/// Short error bodies of method calls, app calls and the translation file
/// give the errors they always gave.
#[tokio::test]
async fn short_error_bodies_of_other_calls_keep_their_errors() {
    let reset = (chrono::Utc::now().timestamp_millis() + 600_000).to_string();
    let frame = json!({
        "msg": "result",
        "id": "1",
        "error": {
            "isClientSafe": true,
            "error": "error-action-not-allowed",
            "reason": "Not allowed",
            "message": "Not allowed [error-action-not-allowed]",
            "errorType": "Meteor.Error"
        }
    })
    .to_string();
    let method_body = json!({"success": false, "message": frame}).to_string();
    let (pa, _) = serve(move |req| {
        let rate_limited = || {
            http_response(
                "429 Too Many Requests",
                &[("Content-Type", "application/json"), ("x-ratelimit-reset", &reset)],
                r#"{"success":false,"error":"Error, too many requests. [error-too-many-requests]"}"#,
            )
        };
        Some(if req.contains("/method.call/") {
            bad_request(&method_body)
        } else if req.contains("/apps/ui.interaction/") || req.contains("/apps/limited/settings") {
            rate_limited()
        } else if req.contains("/apps/off/settings") {
            json_ok(r#"{"success":false,"error":"App not found"}"#)
        } else {
            http_response("404 Not Found", &[("Content-Type", "text/plain")], "Not Found")
        })
    })
    .await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    match c
        .method_call::<Value>("loadHistory", json!([]))
        .await
        .unwrap_err()
    {
        Error::Method(me) => {
            assert_eq!(me.code().as_deref(), Some("error-action-not-allowed"));
            assert_eq!(me.reason.as_deref(), Some("Not allowed"));
        }
        other => panic!("{other:?}"),
    }
    let limited = |e: Error| match e {
        Error::RateLimited {
            retry_after,
            message,
        } => {
            let after = retry_after.unwrap();
            assert!(after > Duration::from_secs(500) && after <= Duration::from_secs(600));
            assert_eq!(
                message.as_deref(),
                Some("Error, too many requests. [error-too-many-requests]")
            );
        }
        other => panic!("{other:?}"),
    };
    limited(c.ui_interaction("app1", &block_action()).await.unwrap_err());
    limited(c.app_settings("limited").await.unwrap_err());
    match c.app_settings("off").await.unwrap_err() {
        Error::Api { status, error, .. } => {
            assert_eq!(status, 200);
            assert_eq!(error.as_deref(), Some("App not found"));
        }
        other => panic!("{other:?}"),
    }
    match c.server_translations("en").await.unwrap_err() {
        Error::Status { status, body } => {
            assert_eq!(status, 404);
            assert_eq!(body, "Not Found");
        }
        other => panic!("{other:?}"),
    }
}

/// Short error bodies give the errors they always gave: the API envelope,
/// a rate limit with its reset, a plain text status.
#[tokio::test]
async fn short_error_bodies_keep_their_errors() {
    let reset = (chrono::Utc::now().timestamp_millis() + 600_000).to_string();
    let (pa, _) = serve(move |req| {
        Some(if req.contains("/me") {
            bad_request(r#"{"success":false,"error":"Nope [error-x]","errorType":"error-x","message":"Nope"}"#)
        } else if req.contains("rate") {
            http_response(
                "429 Too Many Requests",
                &[("Content-Type", "application/json"), ("x-ratelimit-reset", &reset)],
                r#"{"success":false,"error":"Error, too many requests. [error-too-many-requests]"}"#,
            )
        } else {
            http_response("503 Service Unavailable", &[("Content-Type", "text/plain")], "down for maintenance")
        })
    })
    .await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    match c.me().await.unwrap_err() {
        Error::Api {
            status,
            error,
            error_type,
            message,
            ..
        } => {
            assert_eq!(status, 400);
            assert_eq!(error.as_deref(), Some("Nope [error-x]"));
            assert_eq!(error_type.as_deref(), Some("error-x"));
            assert_eq!(message.as_deref(), Some("Nope"));
        }
        other => panic!("{other:?}"),
    }
    let e = c
        .get::<Value>("rate.limited", &rocketchat::rest::Query::new())
        .await
        .unwrap_err();
    match e {
        Error::RateLimited {
            retry_after,
            message,
        } => {
            let after = retry_after.unwrap();
            assert!(after > Duration::from_secs(500) && after <= Duration::from_secs(600));
            assert_eq!(
                message.as_deref(),
                Some("Error, too many requests. [error-too-many-requests]")
            );
        }
        other => panic!("{other:?}"),
    }
    let e = c.download("/file-upload/x").await.err().unwrap();
    match e {
        Error::Status { status, body } => {
            assert_eq!(status, 503);
            assert_eq!(body, "down for maintenance");
        }
        other => panic!("{other:?}"),
    }
}

/// `commands.run`: what the command answers is not kept, so an answer past
/// the 64 MiB a whole body may have is accepted; `success: false` and an
/// error status are the same errors as before.
#[tokio::test]
async fn commands_run_keeps_nothing_of_its_answer() {
    let zeros = (65 << 20) / 2;
    let mut big = String::with_capacity(zeros * 2 + 64);
    big.push_str(r#"{"result":["#);
    for _ in 0..zeros {
        big.push_str("0,");
    }
    big.push_str(r#"0],"success":true}"#);
    let big = Arc::new(json_ok(&big));
    let (pa, _) = serve(move |req| {
        let params = req.rsplit("\r\n\r\n").next().unwrap_or_default();
        Some(if params.contains(r#""params":"big""#) {
            big.to_string()
        } else if params.contains(r#""params":"refused""#) {
            json_ok(r#"{"success":false,"error":"no [error-x]","errorType":"error-x"}"#)
        } else {
            http_response(
                "400 Bad Request",
                &[("Content-Type", "application/json")],
                r#"{"success":false,"error":"The command provided does not exist (or is disabled)."}"#,
            )
        })
    })
    .await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    c.commands_run("shrug", "big", "r1", None, Some("t1"))
        .await
        .unwrap();
    let e = c
        .commands_run("shrug", "refused", "r1", None, None)
        .await
        .unwrap_err();
    assert!(matches!(e, Error::Api { status: 200, .. }), "{e:?}");
    assert_eq!(e.api_error_code(), Some("error-x"));
    let e = c
        .commands_run("nope", "x", "r1", None, None)
        .await
        .unwrap_err();
    assert!(matches!(e, Error::Api { status: 400, .. }), "{e:?}");
    assert_eq!(
        e.api_error_code(),
        Some("The command provided does not exist (or is disabled).")
    );
}

/// `push.token`: the token goes in the body (never the URL) of a `POST` and
/// of a `DELETE`; a `DELETE` the server answers 404 ("none held") is a
/// success of its own; `push.info` reads its two flags.
#[tokio::test]
async fn push_token_calls() {
    use rocketchat::rest::{PushTokenKind, PushTokenRemoved};
    let (port, log) = serve(|req| {
        let line = req.lines().next().unwrap_or_default();
        Some(if line.starts_with("POST /api/v1/push.token ") {
            json_ok(
                r#"{"result":{"_id":"r1","token":{"gcm":"tok-1"},"appName":"app","userId":"UID123","enabled":true},"success":true}"#,
            )
        } else if line.starts_with("DELETE /api/v1/push.token ") {
            if body_json(req)["token"] == "tok-1" {
                json_ok(r#"{"success":true}"#)
            } else {
                http_response(
                    "404 Not Found",
                    &[("Content-Type", "application/json")],
                    r#"{"success":false,"error":"Resource not found"}"#,
                )
            }
        } else if line.starts_with("GET /api/v1/push.info ") {
            json_ok(r#"{"pushGatewayEnabled":true,"defaultPushGateway":true,"success":true}"#)
        } else {
            http_response("500 Internal Server Error", &[], "")
        })
    })
    .await;
    let c = client(&format!("http://127.0.0.1:{port}"));
    c.push_token_register(PushTokenKind::Gcm, "tok-1", "app")
        .await
        .unwrap();
    assert_eq!(
        c.push_token_remove("tok-1").await.unwrap(),
        PushTokenRemoved::Removed
    );
    assert_eq!(
        c.push_token_remove("tok-2").await.unwrap(),
        PushTokenRemoved::NoneThere
    );
    let info = c.push_info().await.unwrap();
    assert_eq!(info.push_gateway_enabled, Some(true));
    assert_eq!(info.default_push_gateway, Some(true));
    let reqs = log.lock().unwrap().clone();
    assert_eq!(
        body_json(&reqs[0]),
        json!({"type": "gcm", "value": "tok-1", "appName": "app"})
    );
    for r in &reqs {
        let line = r.lines().next().unwrap();
        assert!(!line.contains("tok-"), "{line}");
        assert!(r.contains("SECRET-AUTH-TOKEN"), "not authenticated: {line}");
    }
    assert_eq!(body_json(&reqs[2]), json!({"token": "tok-2"}));
}

/// A refusal of `DELETE push.token` other than 404 stays an error.
#[tokio::test]
async fn push_token_remove_other_errors_stay_errors() {
    let (port, _) = serve(|_| {
        Some(http_response(
            "403 Forbidden",
            &[("Content-Type", "application/json")],
            r#"{"success":false,"error":"forbidden"}"#,
        ))
    })
    .await;
    let c = client(&format!("http://127.0.0.1:{port}"));
    assert!(c.push_token_remove("tok").await.is_err());
}

// --- every public setting ---------------------------------------------------

/// `n` settings as `settings.public` serves them: at most 100 a page.
fn settings_page(req: &str, n: usize) -> String {
    let offset: usize = req
        .split_once("offset=")
        .and_then(|(_, r)| r.split(['&', ' ']).next())
        .and_then(|o| o.parse().ok())
        .unwrap();
    let page: Vec<Value> = (offset..n.min(offset + 100))
        .map(|i| json!({"_id": format!("s{i}"), "value": i, "enterprise": false}))
        .collect();
    let body = json!({"settings": page, "count": page.len(), "offset": offset, "total": n,
                      "success": true});
    json_ok(&body.to_string())
}

/// The whole list in the frame of `public-settings/get`, as Rocket.Chat 8.9
/// sends it.
fn settings_frame(n: usize) -> String {
    let all: Vec<Value> = (0..n)
        .map(|i| json!({"_id": format!("s{i}"), "value": i, "enterprise": false}))
        .collect();
    let frame = json!({"msg": "result", "id": "1", "result": all});
    json_ok(&json!({"message": frame.to_string()}).to_string())
}

const SETTINGS_METHOD: &str = "POST /api/v1/method.call/public-settings:get ";

/// One request brings every public setting, the same list as the pages.
#[tokio::test]
async fn all_public_settings_come_in_one_request() {
    let (pa, log) = serve(|req| {
        Some(if req.starts_with(SETTINGS_METHOD) {
            settings_frame(393)
        } else {
            settings_page(req, 393)
        })
    })
    .await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    let one = c.settings_public_all().await.unwrap();
    {
        let reqs = log.lock().unwrap();
        assert_eq!(reqs.len(), 1, "{reqs:?}");
        assert!(reqs[0].starts_with(SETTINGS_METHOD), "{}", reqs[0]);
        let frame: Value =
            serde_json::from_str(body_json(&reqs[0])["message"].as_str().unwrap()).unwrap();
        assert_eq!(frame["method"], "public-settings/get");
        assert_eq!(frame["params"], json!([]));
    }
    // A server without the method: the pages, the same list.
    let (pb, log) = serve(|req| {
        Some(if req.starts_with("POST ") {
            http_response("404 Not Found", &[], "Not Found")
        } else {
            settings_page(req, 393)
        })
    })
    .await;
    let c = client(&format!("http://127.0.0.1:{pb}"));
    assert_eq!(c.settings_public_all().await.unwrap(), one);
    assert_eq!(one.len(), 393);
    assert_eq!(log.lock().unwrap().len(), 5);
}

/// The answer of the dev server (8.9.1), cut to a few settings.
#[tokio::test]
async fn the_settings_method_as_the_server_answers_it() {
    let (pa, _) = serve(|_| {
        Some(json_ok(include_str!(
            "fixtures/method_call_public_settings.json"
        )))
    })
    .await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    let all = c.settings_public_all().await.unwrap();
    assert_eq!(all.len(), 8);
    let of = |id: &str| all.iter().find(|s| s.id == id).unwrap();
    assert!(of("Site_Name").as_str().is_some());
    assert!(of("E2E_Enable").as_bool().is_some());
    assert!(of("Assets_logo").value.is_object());
    assert!(of("AI_Intelligent_Search_Enabled").modules.is_some());
}

/// Every answer that brings no list leads to the pages: the method unknown,
/// not allowed or limited, a proxy that blocks it (with any status), an
/// answer that is no list or an empty one.
#[tokio::test]
async fn a_refused_settings_method_falls_back_to_the_pages() {
    let method = |error: Value| {
        let frame = json!({"msg": "result", "id": "1", "error": error});
        bad_request(&json!({"message": frame.to_string(), "success": false}).to_string())
    };
    let result = |result: Value| {
        let frame = json!({"msg": "result", "id": "1", "result": result});
        json_ok(&json!({"message": frame.to_string()}).to_string())
    };
    for (what, answer) in [
        (
            "unknown",
            method(json!({"isClientSafe": true, "error": 404,
                "reason": "Method 'public-settings/get' not found",
                "message": "Method 'public-settings/get' not found [404]",
                "errorType": "Meteor.Error"})),
        ),
        (
            "not allowed",
            method(json!({"error": "error-not-allowed", "errorType": "Meteor.Error"})),
        ),
        (
            "limited",
            method(json!({"error": "too-many-requests", "details": {"timeToReset": 5000}})),
        ),
        ("blocked", http_response("403 Forbidden", &[], "no")),
        ("no session", http_response("401 Unauthorized", &[], "")),
        (
            "a block page",
            http_response(
                "200 OK",
                &[("content-type", "text/html")],
                "<html>Rejected</html>",
            ),
        ),
        ("nothing", http_response("200 OK", &[], "")),
        ("no frame", json_ok(r#"{"success":true}"#)),
        (
            "not implemented",
            http_response("501 Not Implemented", &[], ""),
        ),
        (
            "filtered",
            http_response("503 Service Unavailable", &[], "no"),
        ),
        ("null", result(Value::Null)),
        ("a delta", result(json!({"update": [], "remove": []}))),
        ("empty", result(json!([]))),
    ] {
        let (pa, log) = serve(move |req| {
            Some(if req.starts_with("POST ") {
                answer.clone()
            } else {
                settings_page(req, 3)
            })
        })
        .await;
        let c = client(&format!("http://127.0.0.1:{pa}"));
        let all = c.settings_public_all().await;
        assert_eq!(all.unwrap().len(), 3, "{what}");
        assert_eq!(log.lock().unwrap().len(), 2, "{what}");
    }
}

/// A proxy that swallows the method's request: the pages after a sixth of
/// the API timeout.
#[tokio::test]
async fn a_silent_settings_method_falls_back_to_the_pages() {
    let (pa, log) = serve(|req| (!req.starts_with("POST ")).then(|| settings_page(req, 3))).await;
    let config = RestConfig {
        api_timeout: Duration::from_secs(12),
        ..RestConfig::default()
    };
    let c = client_with(&format!("http://127.0.0.1:{pa}"), config);
    let all = tokio::time::timeout(Duration::from_secs(10), c.settings_public_all());
    assert_eq!(all.await.unwrap().unwrap().len(), 3);
    assert_eq!(log.lock().unwrap().len(), 2);
}

/// A server that fails both ways is an error; so is a list past the
/// client's bounds both ways.
#[tokio::test]
async fn failed_settings_are_an_error() {
    let (pa, log) = serve(|_| Some(http_response("502 Bad Gateway", &[], "bad"))).await;
    let c = client(&format!("http://127.0.0.1:{pa}"));
    let e = c.settings_public_all().await.unwrap_err();
    assert!(matches!(e, Error::Status { status: 502, .. }), "{e:?}");
    assert_eq!(log.lock().unwrap().len(), 2);

    let (pa, log) = serve(|req| {
        Some(if req.starts_with("POST ") {
            settings_frame(200)
        } else {
            settings_page(req, 200)
        })
    })
    .await;
    let config = RestConfig {
        answer_kept_cap: 10_000,
        ..RestConfig::default()
    };
    let c = client_with(&format!("http://127.0.0.1:{pa}"), config);
    let e = c.settings_public_all().await.unwrap_err();
    assert!(matches!(e, Error::BodyTooLarge), "{e:?}");
    assert_eq!(log.lock().unwrap().len(), 2);
}

/// Serves every connection for as long as the client uses it: each answer is
/// JSON with the number of its connection. The request for `held` tells
/// `arrived` and waits for `release`; one for a `stored` file is sent on to
/// `storage`.
async fn serve_reused(
    arrived: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
    storage: Option<u16>,
) -> u16 {
    use tokio::io::AsyncWriteExt;
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        let mut n = 0;
        while let Ok((mut s, _)) = l.accept().await {
            let (conn, arrived, release) = (n, arrived.clone(), release.clone());
            n += 1;
            tokio::spawn(async move {
                loop {
                    let req = common::read_request(&mut s).await;
                    if req.is_empty() {
                        return;
                    }
                    if req.contains("held") {
                        arrived.notify_one();
                        release.notified().await;
                    }
                    let body = json!({ "conn": conn, "success": true }).to_string();
                    let len = body.len();
                    let head = match storage {
                        Some(port) if req.contains("stored") => {
                            format!("302 Found\r\nLocation: http://127.0.0.1:{port}/a.png")
                        }
                        _ => "200 OK".to_owned(),
                    };
                    let answer = format!("HTTP/1.1 {head}\r\nContent-Length: {len}\r\n\r\n{body}");
                    if s.write_all(answer.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    port
}

/// After `renew` no request uses a connection of before: a server that no
/// longer answers on the old one holds nobody up. The request already under
/// way there still gets its answer, and a clone made before sees the new
/// connections too.
#[tokio::test]
async fn renewed_clients_open_new_connections() {
    let arrived = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let storage = serve_reused(arrived.clone(), release.clone(), None).await;
    let port = serve_reused(arrived.clone(), release.clone(), Some(storage)).await;
    let c = client(&format!("http://127.0.0.1:{port}"));
    let get = async |c: &RestClient, path: &str| -> u64 {
        let v: Value = c.get(path, &rocketchat::rest::Query::new()).await.unwrap();
        v["conn"].as_u64().unwrap()
    };
    let load = async |c: &RestClient, path: &str| -> u64 {
        let d = c.download(path).await.unwrap();
        let v: Value = serde_json::from_slice(&file_of(d).await.unwrap()).unwrap();
        v["conn"].as_u64().unwrap()
    };
    let api = get(&c, "one").await;
    assert_eq!(get(&c, "two").await, api, "a connection is used again");
    let own = "/file-upload/f1/a.png";
    let file = load(&c, own).await;
    assert_eq!(load(&c, own).await, file);
    // The file storage behind a redirect counts its own connections.
    let stored = "/file-upload/f2/stored.png";
    assert_eq!(load(&c, stored).await, 0);
    assert_eq!(load(&c, stored).await, 0);

    // The old API connection is busy with this one, which hangs.
    let held = tokio::spawn({
        let c = c.clone();
        async move {
            let q = rocketchat::rest::Query::new();
            c.get::<Value>("held", &q).await
        }
    });
    let clone = c.clone();
    tokio::time::timeout(Duration::from_secs(10), arrived.notified())
        .await
        .unwrap();
    let before = get(&c, "three").await.max(file);
    c.renew();
    let after = get(&clone, "four").await;
    assert!(after > before, "{after} after {before}");
    assert_eq!(get(&c, "five").await, after);
    assert!(load(&c, own).await > after);
    assert_eq!(load(&c, stored).await, 1);

    release.notify_one();
    let v = tokio::time::timeout(Duration::from_secs(10), held)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(v["conn"], api, "the old connection served it to its end");
}
