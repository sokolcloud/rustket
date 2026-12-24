//! `login::fetch_meta` and `login::probe` against a local mock server whose
//! `settings.public` or `settings.oauth` fails (no Rocket.Chat needed).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use rocketchat::models::ServerInfo;
use rocketchat::{Error as RcError, RestClient, ServerUrl, TlsConfig};
use rustket_core::login::{LoginMeta, ProbeError, fetch_meta, probe};

const INFO: &str = r#"{"success":true,"version":"8.9"}"#;
/// Nothing in it is a default of missing settings.
const SETTINGS: &str = r#"{"success":true,"settings":[
    {"_id":"Site_Name","value":"Mock"},
    {"_id":"Accounts_ShowFormLogin","value":false},
    {"_id":"LDAP_Enable","value":true}]}"#;
const SERVICES: &str = r#"{"success":true,"services":[{"name":"google","clientId":"gid"}]}"#;

const HALVES: [&str; 2] = ["settings.public", "settings.oauth"];

#[derive(Clone, Copy, Debug)]
enum Answer {
    /// A whole answer: status, extra header lines, body.
    Full(&'static str, &'static str, &'static str),
    /// The connection closes without an answer.
    Closed,
    /// The connection closes halfway through the body of this status.
    CutBody(&'static str),
    /// A chunked body whose chunk size is not a number.
    BadChunk,
    /// No answer; the connection stays open.
    Hang,
}

const TOO_MANY: &str = "429 Too Many Requests";
const RATE_LIMITED: Answer = Answer::Full(
    TOO_MANY,
    "",
    r#"{"success":false,"error":"error-too-many-requests"}"#,
);

struct Mock {
    url: ServerUrl,
    /// The paths asked for, without `/api/` and the query.
    seen: Arc<Mutex<Vec<String>>>,
}

impl Mock {
    /// The number of requests: three for a fetch, more with a retry.
    fn requests(&self) -> usize {
        self.seen.lock().unwrap().len()
    }
}

/// A server that answers well, except the paths in `broken`.
async fn mock(broken: &[(&'static str, Answer)]) -> Mock {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (log, broken) = (seen.clone(), broken.to_vec());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let (log, broken) = (log.clone(), broken.clone());
            tokio::spawn(async move {
                let mut req = Vec::new();
                let mut buf = [0u8; 4096];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => req.extend_from_slice(&buf[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&req).into_owned();
                let target = head.split(' ').nth(1).unwrap();
                let path = target.split('?').next().unwrap();
                let path = path.trim_start_matches("/api/").trim_start_matches("v1/");
                log.lock().unwrap().push(path.to_owned());
                let answer = broken.iter().find(|(p, _)| *p == path).map_or_else(
                    || {
                        let body = match path {
                            "info" => INFO,
                            "settings.public" => SETTINGS,
                            "settings.oauth" => SERVICES,
                            p => panic!("asked for {p}"),
                        };
                        Answer::Full("200 OK", "", body)
                    },
                    |(_, a)| *a,
                );
                let length = |n: usize| format!("content-length: {n}");
                let (status, headers, body, framing) = match answer {
                    Answer::Full(status, headers, body) => {
                        (status, headers, body, length(body.len()))
                    }
                    Answer::CutBody(status) => (status, "", r#"{"success":"#, length(500)),
                    Answer::BadChunk => {
                        let chunked = "transfer-encoding: chunked".to_owned();
                        ("200 OK", "", "zz\r\n{}\r\n0\r\n\r\n", chunked)
                    }
                    Answer::Closed => return,
                    Answer::Hang => return std::future::pending().await,
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\n{headers}{framing}\r\nconnection: close\r\n\r\n{body}"
                );
                let _ = stream.write_all(resp.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    let url = ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap();
    Mock { url, seen }
}

fn client(mock: &Mock) -> RestClient {
    RestClient::new(mock.url.clone(), &TlsConfig::new().build().unwrap()).unwrap()
}

async fn fetch(mock: &Mock) -> rocketchat::Result<(ServerInfo, LoginMeta)> {
    fetch_meta(&client(mock)).await
}

fn settings_read(meta: &LoginMeta) -> bool {
    meta.site_name == "Mock" && !meta.show_form && meta.ldap
}

#[tokio::test]
async fn both_halves_answered() {
    let mock = mock(&[]).await;
    let (info, meta) = fetch(&mock).await.unwrap();
    assert_eq!(info.best_version(), Some("8.9"));
    assert!(settings_read(&meta), "{meta:?}");
    assert_eq!(meta.services.len(), 1);
    assert_eq!(mock.requests(), 3);
}

/// Either half without an answer fails the fetch, and nothing is retried.
#[tokio::test]
async fn a_half_the_network_kept_away_is_an_error() {
    for half in HALVES {
        for answer in [
            Answer::Closed,
            Answer::CutBody("200 OK"),
            RATE_LIMITED,
            Answer::CutBody(TOO_MANY),
        ] {
            let mock = mock(&[(half, answer)]).await;
            let e = fetch(&mock).await.expect_err(&format!("{half} {answer:?}"));
            let expected = match answer {
                Answer::Full(..) | Answer::CutBody(TOO_MANY) => {
                    matches!(e, RcError::RateLimited { .. })
                }
                _ => matches!(e, RcError::Http(_)),
            };
            assert!(expected, "{half} {answer:?}: {e:?}");
            assert_eq!(mock.requests(), 3, "{half} {answer:?}");
        }
    }
}

/// The client's own time limit, reached in virtual time: the clock stops
/// once both halves are asked for, and then jumps to the limit.
#[tokio::test]
async fn a_half_that_times_out_is_an_error() {
    for half in HALVES {
        let mock = mock(&[(half, Answer::Hang)]).await;
        let asked = async {
            while mock.requests() < 3 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            tokio::time::pause();
        };
        let (result, ()) = tokio::join!(fetch(&mock), asked);
        tokio::time::resume();
        match result {
            Err(RcError::Http(e)) if e.is_timeout() => {}
            r => panic!("{half}: {r:?}"),
        }
    }
}

/// An answer of no use gives that half's defaults and keeps the other half.
#[tokio::test]
async fn a_half_the_server_answered_badly_gives_the_defaults() {
    let bad = [
        Answer::Full("500 Internal Server Error", "", "oops"),
        Answer::Full("502 Bad Gateway", "", "<html>"),
        Answer::Full("404 Not Found", "", "Not Found"),
        Answer::Full(
            "400 Bad Request",
            "",
            r#"{"success":false,"error":"no [error-x]","errorType":"error-x"}"#,
        ),
        Answer::Full("200 OK", "", r#"{"success":false,"error":"no"}"#),
        Answer::Full("200 OK", "", "<html>not JSON"),
        Answer::Full("200 OK", "", r#"{"success":true}"#),
        // Not gzip, whatever the header says.
        Answer::Full("200 OK", "content-encoding: gzip\r\n", SETTINGS),
        Answer::BadChunk,
        // The status arrived, its body did not.
        Answer::CutBody("500 Internal Server Error"),
        Answer::CutBody("404 Not Found"),
        Answer::CutBody("403 Forbidden"),
    ];
    for half in HALVES {
        for answer in bad {
            let mock = mock(&[(half, answer)]).await;
            let (_, meta) = fetch(&mock)
                .await
                .unwrap_or_else(|e| panic!("{half} {answer:?}: {e:?}"));
            if half == "settings.public" {
                assert_eq!(meta.site_name, "Rocket.Chat", "{answer:?}");
                assert!(meta.show_form && !meta.ldap, "{answer:?}: {meta:?}");
                assert_eq!(meta.services.len(), 1, "{answer:?}");
            } else {
                assert!(settings_read(&meta), "{answer:?}: {meta:?}");
                assert!(meta.services.is_empty(), "{answer:?}");
            }
        }
    }
}

/// Both without an answer: the settings' error is the one returned. A
/// useless answer of one half does not hide the other's failure.
#[tokio::test]
async fn the_settings_error_wins() {
    let [settings, services] = HALVES;
    let limited = |e: &RcError| matches!(e, RcError::RateLimited { .. });
    let m = mock(&[(settings, RATE_LIMITED), (services, Answer::Closed)]).await;
    let e = fetch(&m).await.unwrap_err();
    assert!(limited(&e), "{e:?}");
    let m = mock(&[(settings, Answer::Closed), (services, RATE_LIMITED)]).await;
    let e = fetch(&m).await.unwrap_err();
    assert!(!limited(&e), "{e:?}");
    let broken = Answer::Full("500 Internal Server Error", "", "oops");
    let m = mock(&[(settings, broken), (services, RATE_LIMITED)]).await;
    let e = fetch(&m).await.unwrap_err();
    assert!(limited(&e), "{e:?}");
}

/// The add-server probe fails instead of offering a server named
/// "Rocket.Chat" without its login services.
#[tokio::test]
async fn the_probe_fails_with_a_half() {
    for half in HALVES {
        let mock = mock(&[(half, Answer::Closed)]).await;
        match probe(mock.url.clone(), Vec::new()).await {
            Err(ProbeError::Other(e)) => assert!(matches!(*e, RcError::Http(_)), "{e:?}"),
            r => panic!("{half}: {r:?}"),
        }
    }
}

/// What the server's texts become on the sign-in screen: one line, a number
/// of services, no text used cut where it is an address or a name.
#[tokio::test]
async fn the_sign_in_texts_are_bounded() {
    use serde_json::json;
    let long = "x".repeat(20_000);
    let settings = json!({"success": true, "settings": [
        {"_id": "Site_Name", "value": format!("A\n{}", "é".repeat(5_000))},
        {"_id": "API_Gitlab_URL", "value": format!("https://git.example/{long}")},
        {"_id": "CAS_enabled", "value": true},
        {"_id": "CAS_login_url", "value": "https://cas.example/login"}]});
    let mut services = vec![
        json!({"service": long, "custom": true}),
        json!({"service": "kc", "custom": true, "buttonLabelText": long, "buttonColor": long,
            "buttonLabelColor": "#ffffff", "serverURL": format!("https://{long}"),
            "clientId": "id", "scope": "openid email"}),
        json!({"service": "hidden", "custom": true, "showButton": false}),
    ];
    services.extend((0..100).map(|i| json!({"service": format!("s{i}"), "custom": true})));
    let services = json!({"success": true, "services": services});
    let body = |v: serde_json::Value| -> Answer {
        Answer::Full("200 OK", "", Box::leak(v.to_string().into_boxed_str()))
    };
    let mock = mock(&[(HALVES[0], body(settings)), (HALVES[1], body(services))]).await;
    let (_, meta) = fetch(&mock).await.unwrap();
    assert_eq!(meta.site_name.chars().count(), 100);
    assert!(meta.site_name.starts_with("A é") && meta.site_name.ends_with('…'));
    assert_eq!(meta.gitlab_url, None);
    assert_eq!(
        meta.cas_login_url.as_deref(),
        Some("https://cas.example/login")
    );
    assert_eq!(meta.services.len(), 50);
    let kc = &meta.services[0];
    assert_eq!(kc.service_name(), "kc");
    assert_eq!(kc.button_label_text.as_ref().unwrap().chars().count(), 100);
    assert_eq!((&kc.button_color, &kc.server_url), (&None, &None));
    assert_eq!(kc.button_label_color.as_deref(), Some("#ffffff"));
    assert_eq!(kc.scope.as_deref(), Some("openid email"));
    assert_eq!(meta.services[1].service_name(), "s0");
}
