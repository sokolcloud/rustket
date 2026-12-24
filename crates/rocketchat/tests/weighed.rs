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
    too_large(c.roles_list().await, "a value");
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
    let e = client(port).roles_list().await.unwrap_err();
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

/// A server that always has one more page: 10,000 elements, whatever a page
/// holds.
#[tokio::test]
async fn paging_ends() {
    let (port, log) = serve(|req| Some(commands(req, 100, 1, u64::MAX))).await;
    let all = client(port).commands_list().await.unwrap();
    assert_eq!(all.len(), 10_000);
    assert_eq!(all[9_999].command, "c9999");
    assert_eq!(log.lock().unwrap().len(), 100);

    // Pages of 20 (`API_Upper_Count_Limit`): as many of them as it takes.
    let (port, log) = serve(|req| Some(commands(req, 20, 1, u64::MAX))).await;
    let all = client(port).commands_list().await.unwrap();
    assert_eq!((all.len(), log.lock().unwrap().len()), (10_000, 500));

    // A page of nothing ends it.
    let (port, log) = serve(|req| Some(commands(req, 0, 1, u64::MAX))).await;
    assert!(client(port).commands_list().await.unwrap().is_empty());
    assert_eq!(log.lock().unwrap().len(), 1);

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

/// The caps of the phones.
fn phone(port: u16) -> RestClient {
    let config = RestConfig {
        element_weight_cap: rocketchat::bound::PHONE_ELEMENT_CAP,
        answer_kept_cap: rocketchat::bound::PHONE_ANSWER_KEPT_CAP,
        ..RestConfig::default()
    };
    client_with(port, config)
}

/// `len` bytes of white space, which an answer may hold anywhere.
fn padded(head: &str, len: usize, tail: &str) -> Chunks {
    let blocks = std::iter::repeat_n(vec![b' '; 64 << 10], len / (64 << 10));
    let head = std::iter::once(head.as_bytes().to_vec());
    let tail = std::iter::once(tail.as_bytes().to_vec());
    Box::new(head.chain(blocks).chain(tail))
}

/// Bytes that are skipped count too: a page, a list read whole and an answer
/// nobody reads end at 64 MiB.
#[tokio::test]
async fn skipped_bytes_count() {
    let (port, stats) = serve_stream(|_| ok(padded("{", 512 * MIB, "}"))).await;
    let c = client(port);
    too_large(c.post_ok("x", &json!({})).await, "an answer nobody reads");
    too_large(c.commands_list().await, "a page");
    too_large(c.emoji_custom_list(None).await, "emoji");
    too_large(c.apps_languages().await, "translations");
    assert!(stats.sent() < 4 * 100 * MIB, "{}", stats.sent());
}

/// A command has run once its answer begins: what comes past 64 MiB is not
/// read, and is no failure.
#[tokio::test]
async fn a_commands_endless_answer_is_a_success() {
    let (port, stats) = serve_stream(|_| ok(padded("{", 512 * MIB, "}"))).await;
    let run = client(port)
        .commands_run("shrug", "", "r1", None, None)
        .await;
    run.unwrap();
    assert!(stats.sent() < 100 * MIB, "{}", stats.sent());
}

/// A user who may not see the settings gets `[]` for what changed: nothing,
/// not an error that is asked again and again.
#[tokio::test]
async fn changed_settings_may_be_an_empty_list() {
    let (port, _) = serve(|_| {
        let frame = json!({"msg": "result", "id": "1", "result": []}).to_string();
        Some(json_ok(
            &json!({"message": frame, "success": true}).to_string(),
        ))
    })
    .await;
    let since = rocketchat::RcDate::now();
    let changed = client(port).private_settings_since(since).await.unwrap();
    assert!(changed.update.is_empty() && changed.remove.is_empty());
}

/// The pages of a list share the 64 MiB.
#[tokio::test]
async fn the_bytes_of_pages_count_together() {
    let (port, log) = serve(|req| {
        let page = commands(req, 100, 1, 10_000);
        let (_, body) = page.split_once("\r\n\r\n").unwrap();
        let body = format!("{}{}", " ".repeat(10 * MIB), body);
        Some(json_ok(&body))
    })
    .await;
    let all = client(port).commands_list().await.unwrap();
    assert_eq!((all.len(), log.lock().unwrap().len()), (600, 7));
}

/// A body held whole is read to 64 MiB, on the phones to 16.
#[tokio::test]
async fn a_whole_body_is_shorter_on_the_phones() {
    let (port, _) = serve_stream(|_| ok(padded(r#"{"roles":["#, 20 * MIB, "]}"))).await;
    assert!(client(port).roles_list().await.unwrap().is_empty());
    too_large(phone(port).roles_list().await, "20 MiB");
}

/// A value read whole counts everything in it, also what a message would
/// weigh apart.
#[tokio::test]
async fn nothing_of_a_whole_value_is_weighed_apart() {
    for key in ["md", "lastMessage"] {
        let (port, _) = serve(move |req| {
            let one = json!({key: vec![json!({"": 0}); 20_000]});
            Some(if req.contains("method.call") {
                let frame = json!({"msg": "result", "id": "1", "result": one}).to_string();
                json_ok(&json!({"message": frame, "success": true}).to_string())
            } else {
                json_ok(&json!({"roles": [one], "success": true}).to_string())
            })
        })
        .await;
        let c = light_client(port, 4 * MIB);
        too_large(c.roles_list().await, key);
        too_large(c.method_call_raw("m", json!([]), false).await, key);
    }
}

/// An app's settings come in the order the server sent them, by id or as a
/// list, each within its bound.
#[tokio::test]
async fn app_settings_keep_the_order() {
    let ids = |settings: &str| {
        let body = format!(r#"{{"settings":{settings},"success":true}}"#);
        async move {
            let (port, _) = serve(move |_| Some(json_ok(&body))).await;
            let all = client(port).app_settings("app").await.unwrap();
            all.into_iter().map(|s| s.id).collect::<Vec<_>>()
        }
    };
    let heavy = json!({"id": "heavy", "value": vec![json!({"": 0}); 20_000]});
    let by_id = format!(
        r#"{{"zeta":{{"id":"zeta","type":"string"}},"h":{heavy},"alpha":{{"id":"alpha"}},"n":1,"mid":{{"id":"mid"}}}}"#
    );
    assert_eq!(ids(&by_id).await, ["zeta", "alpha", "mid"]);
    assert_eq!(ids(r#"[{"id":"b"},{"id":"a"}]"#).await, ["b", "a"]);
    for none in ["null", "{}", "[]", "1", r#""x""#] {
        assert!(ids(none).await.is_empty(), "{none}");
    }
    // What an app's setting parses into is dropped with it.
    let md = json!({"id": "md", "md": vec![json!({"": 0}); 40_000]}).to_string();
    let (port, _) = serve(move |_| {
        let list = vec![md.as_str(); 20].join(",");
        Some(json_ok(&format!(r#"{{"settings":[{list}]}}"#)))
    })
    .await;
    let all = client(port).app_settings("app").await.unwrap();
    assert!(all.iter().all(|s| s.extra.values().all(Value::is_null)));
}

fn emoji(i: usize) -> Value {
    json!({"_id": format!("{i:017}"), "name": format!("party_parrot_{i}"), "extension": "gif",
        "aliases": [format!("pp{i}"), format!("parrot{i}")], "etag": "0123456789abcdef",
        "_updatedAt": "2024-01-02T03:04:05.678Z"})
}

/// 50,000 emoji of two aliases each come whole, on the phones too; more than
/// there is room for are cut, never lost.
#[tokio::test]
async fn a_large_emoji_table_comes_whole() {
    let table: Vec<Value> = (0..50_000).map(emoji).collect();
    let removed = json!([{"_id": "gone", "_updatedAt": "2024-01-02T03:04:05.678Z"}]);
    let body = json!({"emojis": {"update": table, "remove": removed}, "success": true});
    let body = body.to_string();
    assert!(body.len() > 8 * MIB);
    let (port, _) = serve(move |_| Some(json_ok(&body))).await;
    for c in [client(port), phone(port)] {
        let all = c.emoji_custom_list(None).await.unwrap();
        assert_eq!((all.update.len(), all.refused), (50_000, 0));
        assert_eq!(all.update[49_999].aliases.len(), 2);
        assert_eq!(all.remove.len(), 1);
    }
    let some = light_client(port, 8 * MIB).emoji_custom_list(None).await;
    let some = some.unwrap();
    assert!((5_000..25_000).contains(&some.update.len()));
    assert_eq!(
        some.update.len() + some.refused,
        50_000 + 1 - some.remove.len()
    );
    assert_eq!(some.update[0].name, "party_parrot_0");
    assert!(some.raw_newest_updated.is_some());
}

/// The translations of many apps come one app at a time; the apps there is
/// no room for are left out.
#[tokio::test]
async fn app_translations_are_cut_not_lost() {
    let texts: Value = (0..100)
        .map(|k| {
            (
                format!("some_label_{k}"),
                json!("a sentence of an app".repeat(4)),
            )
        })
        .collect::<serde_json::Map<_, _>>()
        .into();
    let languages: Value = (0..20)
        .map(|l| (format!("l{l}"), texts.clone()))
        .collect::<serde_json::Map<_, _>>()
        .into();
    let apps: Vec<Value> = (0..200)
        .map(|i| json!({"id": format!("app{i}"), "name": "An app", "languages": languages}))
        .collect();
    let body = json!({"apps": apps, "success": true}).to_string();
    assert!(body.len() > 35 * MIB);
    let (port, _) = serve(move |_| Some(json_ok(&body))).await;
    let c = client(port);
    let installed = c.installed_apps().await.unwrap();
    assert_eq!(
        (installed.len(), installed[199].id.as_str()),
        (200, "app199")
    );
    assert_eq!(installed[0].languages, None);
    let texts = c.apps_languages().await.unwrap();
    assert!((100..200).contains(&texts.len()), "{}", texts.len());
    assert_eq!(texts[0].languages.len(), 20);
    assert_eq!(texts[0].languages["l19"].len(), 100);
}

/// Settings by pages of any size come whole; a list that was cut is an
/// error, as a missing setting would read as its default.
#[tokio::test]
async fn public_settings_are_whole_or_an_error() {
    let of = |total: usize| {
        serve(move |req| {
            if req.starts_with("POST ") {
                return Some(http_response("404 Not Found", &[], ""));
            }
            let offset = param(req, "offset=");
            let page: Vec<Value> = (offset..total.min(offset + 10))
                .map(|i| setting(&format!("s{i}"), json!(i)))
                .collect();
            let page = json!({"settings": page, "offset": offset, "total": total, "success": true});
            Some(json_ok(&page.to_string()))
        })
    };
    let (port, _) = of(4_003).await;
    assert_eq!(
        client(port).settings_public_all().await.unwrap().len(),
        4_003
    );
    let (port, _) = of(10_001).await;
    too_large(client(port).settings_public_all().await, "a cut list");
}

/// The filters of private settings are strings of JSON: parsed within a
/// bound each, and counted with the list.
#[tokio::test]
async fn setting_queries_are_weighed() {
    let query = |n: usize| json!(format!("[{}]", vec![r#"{"":0}"#; n].join(",")));
    let def = |id: &str, n| json!({"_id": id, "type": "string", "enableQuery": query(n)});
    let answer = |list: Vec<Value>| {
        let frame = json!({"msg": "result", "id": "1", "result": list}).to_string();
        json_ok(&json!({"message": frame, "success": true}).to_string())
    };
    let small = answer(vec![def("a", 2), def("heavy", 20_000), def("b", 1)]);
    let (port, _) = serve(move |_| Some(small.clone())).await;
    let all = client(port).private_settings().await.unwrap();
    let of = |i: usize| all[i].enable_query.as_ref().map(|q| q.filters.len());
    assert_eq!((of(0), of(1), of(2)), (Some(2), None, Some(1)));

    // 60 queries of 3 MiB each.
    let many = answer(vec![def("a", 4_000); 60]);
    assert!(many.len() < 3 * MIB);
    let (port, _) = serve(move |_| Some(many.clone())).await;
    too_large(client(port).private_settings().await, "queries together");
}
