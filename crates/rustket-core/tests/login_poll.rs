//! `login::poll_login` against a local mock server, with paused time (no
//! Rocket.Chat needed).

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use rocketchat::rest::LoginRequest;
use rocketchat::{Error as RcError, RestClient, ServerUrl, TlsConfig};
use rustket_core::login::poll_login;

const NOT_YET: (&str, &str) = (
    "401 Unauthorized",
    r#"{"success":false,"error":"Unauthorized","status":"error","message":"Unauthorized"}"#,
);
const DONE: (&str, &str) = (
    "200 OK",
    r#"{"status":"success","data":{"userId":"U1","authToken":"T1","me":{"_id":"U1","username":"u1"}}}"#,
);
const TOTP: (&str, &str) = (
    "400 Bad Request",
    r#"{"success":false,"error":"totp-required","status":"error","details":{"method":"totp","availableMethods":["totp"]},"message":"TOTP Required"}"#,
);

/// Answers `POST /api/v1/login` with `answers` in order, the last one again
/// once they run out. Returns the server URL and the number of logins seen.
async fn mock(answers: Vec<(&'static str, &'static str)>) -> (ServerUrl, Arc<AtomicUsize>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(AtomicUsize::new(0));
    let counter = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            let head_end = loop {
                if let Some(i) = req.windows(4).position(|w| w == b"\r\n\r\n") {
                    break i + 4;
                }
                match stream.read(&mut buf).await {
                    Ok(0) | Err(_) => break 0,
                    Ok(n) => req.extend_from_slice(&buf[..n]),
                }
            };
            if head_end == 0 {
                continue;
            }
            let head = String::from_utf8_lossy(&req[..head_end]).to_ascii_lowercase();
            let len = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:"))
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(0);
            while req.len() < head_end + len {
                match stream.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => req.extend_from_slice(&buf[..n]),
                }
            }
            assert!(head.starts_with("post /api/v1/login "), "{head}");
            let i = counter.fetch_add(1, Ordering::SeqCst);
            let (status, body) = answers[i.min(answers.len() - 1)];
            let resp = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
    });
    let url = ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap();
    (url, seen)
}

async fn poll(url: ServerUrl) -> rocketchat::Result<rocketchat::rest::LoginResult> {
    let rest = RestClient::new(url, &TlsConfig::new().build().unwrap()).unwrap();
    let request = LoginRequest::Saml {
        credential_token: "CT".into(),
    };
    // Virtual time: a hang fails the test instead of waiting for the limit.
    tokio::time::timeout(Duration::from_secs(3600), poll_login(&rest, request))
        .await
        .expect("poll_login did not finish")
}

#[tokio::test(start_paused = true)]
async fn poll_retries_until_the_login_succeeds() {
    let (url, seen) = mock(vec![NOT_YET, NOT_YET, DONE]).await;
    let r = poll(url).await.unwrap();
    assert_eq!(r.user_id, "U1");
    assert_eq!(r.auth_token, "T1");
    assert!(seen.load(Ordering::SeqCst) >= 3);
}

#[tokio::test(start_paused = true)]
async fn poll_stops_at_a_two_factor_challenge() {
    let (url, seen) = mock(vec![NOT_YET, TOTP]).await;
    let r = poll(url).await;
    assert!(matches!(r, Err(RcError::TwoFactorRequired(_))), "{r:?}");
    assert!(seen.load(Ordering::SeqCst) >= 2);
}
