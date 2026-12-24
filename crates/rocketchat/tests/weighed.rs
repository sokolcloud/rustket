//! Every answer has a bound in memory, not only on the wire: whole values,
//! method frames and errors, the sign-in page's questions, lists by pages.

#![allow(clippy::unwrap_used)]

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::{Chunks, chunk, http_response, json_ok, serve, serve_stream};
use rocketchat::rest::RestConfig;
use rocketchat::{Credentials, Error, RestClient, ServerUrl, TlsConfig};
use serde_json::{Value, json};

const MIB: usize = 1 << 20;

fn client_with(port: u16, config: RestConfig) -> RestClient {
    let tls = TlsConfig::new().build().unwrap();
    let url = ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap();
    let c = RestClient::with_config(url, &tls, config).unwrap();
    c.set_credentials(Some(Credentials::new("UID123", "TOKEN")));
    c
}

fn client(port: u16) -> RestClient {
    client_with(port, RestConfig::default())
}

/// A client whose values and lists weigh at most `weight`.
fn light_client(port: u16, weight: usize) -> RestClient {
    let config = RestConfig {
        element_weight_cap: weight,
        ..RestConfig::default()
    };
    client_with(port, config)
}

fn too_large<T: std::fmt::Debug>(r: Result<T, Error>, what: &str) {
    assert!(matches!(r, Err(Error::BodyTooLarge)), "{what}");
}

/// `head`, then `len` bytes of small objects, then `tail`.
fn small_values(head: &str, len: usize, tail: &str) -> Chunks {
    const ONE: &str = r#"{"":0},"#;
    let block = ONE.repeat(9_000).into_bytes();
    let blocks = std::iter::repeat_n(block.clone(), len / block.len());
    let head = std::iter::once(head.as_bytes().to_vec());
    let tail = std::iter::once(format!("0{tail}").into_bytes());
    Box::new(head.chain(blocks).chain(tail))
}

fn ok(body: Chunks) -> (String, Vec<(String, String)>, Chunks) {
    ("200 OK".into(), Vec::new(), body)
}

/// 60 MiB of small objects is within the bytes of a body and far past its
/// weight; an answer nobody reads is not built at all.
#[tokio::test]
async fn small_values_count_by_weight() {
    let (port, _) = serve_stream(|_| ok(small_values(r#"{"a":["#, 60 * MIB, "]}"))).await;
    let c = client(port);
    too_large(c.emoji_custom_list(None).await, "a value");
    c.post_ok("x", &json!({})).await.unwrap();

    // The result of a method, whose frame is a string of the body.
    let (port, _) = serve(|_| {
        let list = vec![json!({"": 0}); 3_000];
        let frame = json!({"msg": "result", "id": "1", "result": list}).to_string();
        Some(json_ok(
            &json!({"message": frame, "success": true}).to_string(),
        ))
    })
    .await;
    let raw = |c: RestClient| async move { c.method_call_raw("m", json!([]), false).await };
    too_large(raw(light_client(port, MIB)).await, "a method's result");
    let v = raw(light_client(port, 3 * MIB)).await.unwrap();
    assert_eq!(v.as_array().map(Vec::len), Some(3_000));
}

/// The code of a method's error survives details of any size, and nothing
/// of them is kept.
#[tokio::test]
async fn method_errors_are_short() {
    let (port, _) = serve(|_| {
        let error = json!({"details": vec![json!({"": 0}); 200_000],
            "message": "m".repeat(MIB), "reason": "Not allowed", "error": "error-not-allowed"});
        let frame = json!({"msg": "result", "id": "1", "error": error}).to_string();
        Some(json_ok(
            &json!({"message": frame, "success": false}).to_string(),
        ))
    })
    .await;
    let e = client(port).method_call_raw("m", json!([]), false).await;
    let Err(Error::Method(e)) = e else {
        panic!("not a method error");
    };
    assert_eq!(e.reason.as_deref(), Some("Not allowed"));
    let len = format!("{e:?}").len();
    assert!(len < 4_096, "{len}");
    assert!(format!("{e:?}").contains("error-not-allowed"));
}

/// An answer read whole that says it failed keeps its code, whatever else
/// it holds.
#[tokio::test]
async fn long_failures_keep_their_code() {
    let (port, _) = serve(|_| {
        let body = json!({"data": "x".repeat(200_000), "details": vec![json!({"": 0}); 60_000],
            "success": false, "error": "No [error-x]", "errorType": "error-x"});
        Some(json_ok(&body.to_string()))
    })
    .await;
    let e = client(port).emoji_custom_list(None).await.unwrap_err();
    let text = format!("{e:?}");
    assert!(text.contains("error-x"), "{text:.200}");
    assert!(text.len() < 2_048, "{}", text.len());
}

/// What the sign-in screen asks a server is read to 1 MiB and weighed; the
/// services of a large workspace pass.
#[tokio::test]
async fn the_login_page_is_bounded() {
    let (port, stats) = serve_stream(|_| {
        let blocks = std::iter::repeat_n(vec![b'x'; 64 << 10], 64 * 16);
        ok(Box::new(
            std::iter::once(br#"{"version":""#.to_vec()).chain(blocks),
        ))
    })
    .await;
    let c = client(port);
    too_large(c.info().await, "info");
    too_large(c.settings_oauth().await, "services");
    too_large(c.settings_public_by_ids(&["Site_Name"]).await, "settings");
    // Not read to the 64 MiB the server has (sockets hold a few).
    assert!(stats.sent() < 3 * 32 * MIB, "{}", stats.sent());

    let (port, _) =
        serve_stream(|_| ok(small_values(r#"{"services":["#, 900 << 10, r#"]}"#))).await;
    too_large(client(port).settings_oauth().await, "small services");

    let (port, _) = serve(|_| {
        let one = json!({"_id": "x".repeat(17), "service": "keycloak", "custom": true,
            "clientId": "c".repeat(200), "serverURL": "https://sso.example.com/".repeat(20),
            "buttonLabelText": "Sign in", "scope": "openid ".repeat(40)});
        Some(json_ok(
            &json!({"services": vec![one; 200], "success": true}).to_string(),
        ))
    })
    .await;
    assert_eq!(client(port).settings_oauth().await.unwrap().len(), 200);
}

/// An app's answer to a click has the bound of the same view on the stream.
#[tokio::test]
async fn an_apps_answer_is_bounded() {
    use rocketchat::uikit::InteractionResponse;
    let view = |len: usize| {
        json!({"type": "modal.open", "view": {"id": "v", "title": "x".repeat(len)}}).to_string()
    };
    assert!(InteractionResponse::from_body(view(3 * MIB).as_bytes()).is_ok());
    too_large(
        InteractionResponse::from_body(view(4 * MIB).as_bytes()),
        "bytes",
    );
    let small = format!(r#"{{"a":[{}0]}}"#, r#"{"":0},"#.repeat(400_000));
    assert!(small.len() < 4 * MIB);
    too_large(InteractionResponse::from_body(small.as_bytes()), "weight");
}

/// The number after `key=` in the request line.
fn param(req: &str, key: &str) -> usize {
    let (_, rest) = req.split_once(key).unwrap();
    rest.split(['&', ' ']).next().unwrap().parse().unwrap()
}

/// `n` commands from the request's offset on, each with `pad` bytes.
fn commands(req: &str, n: usize, pad: usize, total: u64) -> String {
    let offset = param(req, "offset=");
    let list: Vec<Value> = (offset..offset + n)
        .map(|i| json!({"command": format!("c{i}"), "description": "d".repeat(pad)}))
        .collect();
    json_ok(
        &json!({"commands": list, "offset": offset, "total": total, "success": true}).to_string(),
    )
}

/// A server that always has one more page: 100 pages, and what they had.
#[tokio::test]
async fn paging_ends() {
    let (port, log) = serve(|req| Some(commands(req, 100, 1, u64::MAX))).await;
    let all = client(port).commands_list().await.unwrap();
    assert_eq!(all.len(), 10_000);
    assert_eq!(all[9_999].command, "c9999");
    assert_eq!(log.lock().unwrap().len(), 100);

    // One element a page: the pages end it.
    let (port, log) = serve(|req| Some(commands(req, 1, 1, u64::MAX))).await;
    let all = client(port).commands_list().await.unwrap();
    assert_eq!((all.len(), log.lock().unwrap().len()), (100, 100));

    // A whole list of 3,000 comes whole.
    let (port, log) = serve(|req| {
        let n = 3_000_usize.saturating_sub(param(req, "offset=")).min(100);
        Some(commands(req, n, 1, 3_000))
    })
    .await;
    assert_eq!(client(port).commands_list().await.unwrap().len(), 3_000);
    assert_eq!(log.lock().unwrap().len(), 30);
}

/// The pages of a list share one bound: each fits it alone, the list ends
/// where they no longer do together. The first one past it is the error.
#[tokio::test]
async fn pages_count_together() {
    let page = |req: &str| Some(commands(req, 100, 2_000, 2_000));
    let (port, log) = serve(page).await;
    let all = light_client(port, 3 * MIB).commands_list().await.unwrap();
    let asked = log.lock().unwrap().len();
    assert!((100..1_500).contains(&all.len()), "{}", all.len());
    // The page that did not fit was the last one asked for.
    assert_eq!(all.len(), (asked - 1) * 100);

    let (port, _) = serve(page).await;
    let c = light_client(port, 100 << 10);
    too_large(c.commands_list().await, "the first page");
}

#[tokio::test]
async fn a_page_longer_than_asked_is_refused() {
    let (port, log) = serve(|req| Some(commands(req, 101, 1, 101))).await;
    too_large(client(port).commands_list().await, "101 of 100");
    assert_eq!(log.lock().unwrap().len(), 1);

    let (port, _) = serve(|req| {
        let n = if param(req, "offset=") == 0 { 100 } else { 101 };
        Some(commands(req, n, 1, 1_000))
    })
    .await;
    assert_eq!(client(port).commands_list().await.unwrap().len(), 100);
}

/// The time limit is for the whole list, and passing it is an error: a list
/// cut by a slow line would pass for a whole one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_list_has_one_deadline() {
    let (port, _) = serve(|req| {
        std::thread::sleep(Duration::from_millis(50));
        Some(commands(req, 100, 1, u64::MAX))
    })
    .await;
    let config = RestConfig {
        api_timeout: Duration::from_millis(400),
        ..RestConfig::default()
    };
    let e = client_with(port, config).commands_list().await;
    assert!(matches!(e, Err(Error::Timeout(_))), "not a time limit");
}

fn setting(id: &str, value: Value) -> Value {
    json!({"_id": id, "value": value, "enterprise": false})
}

/// A setting past its bound is left out and the others stay, by the method
/// and by the pages; a custom script of a megabyte passes.
#[tokio::test]
async fn an_oversized_setting_is_left_out() {
    let list = json!([
        setting("a", json!(1)),
        setting("heavy", json!(vec![json!({"": 0}); 20_000])),
        setting("script", json!("s".repeat(MIB))),
        setting("b", json!(2)),
    ]);
    let pages = AtomicUsize::new(0);
    let (port, log) = serve(move |req| {
        if req.starts_with("POST ") {
            // The second time only the pages answer.
            if pages.fetch_add(1, Ordering::SeqCst) > 0 {
                return Some(http_response("404 Not Found", &[], ""));
            }
            let frame = json!({"msg": "result", "id": "1", "result": list}).to_string();
            return Some(json_ok(&json!({"message": frame}).to_string()));
        }
        let page = json!({"settings": list, "offset": 0, "total": 4, "success": true});
        Some(json_ok(&page.to_string()))
    })
    .await;
    let c = client(port);
    for requests in [1, 3] {
        let all = c.settings_public_all().await.unwrap();
        let ids: Vec<&str> = all.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["a", "script", "b"]);
        assert_eq!(log.lock().unwrap().len(), requests);
    }
}

/// A `Location` of any length is not carried into the error whole.
#[tokio::test]
async fn a_redirects_address_is_cut() {
    let (port, _) = serve(|_| {
        let to = format!("http://localhost:1/{}", "é".repeat(20_000));
        let to = to.replace('é', "%C3%A9");
        Some(http_response("302 Found", &[("Location", &to)], ""))
    })
    .await;
    let Err(Error::Redirect { location, .. }) = client(port).me().await else {
        panic!("no redirect error");
    };
    assert!(location.starts_with("http://localhost:1/"));
    assert!(location.len() <= 8 << 10, "{}", location.len());
}

/// A page or a method's answer of any size ends in an answer to the caller.
#[tokio::test]
async fn an_endless_settings_answer_leads_to_the_pages() {
    let (port, _) = serve_stream(|req| {
        if req.starts_with("POST ") {
            return ok(small_values(r#"{"message":""#, 65 * MIB, ""));
        }
        let page = json!({"settings": [setting("a", json!(1))], "total": 1, "success": true});
        ok(chunk(page.to_string()))
    })
    .await;
    let all = client(port).settings_public_all().await.unwrap();
    assert_eq!(all.len(), 1);
}
