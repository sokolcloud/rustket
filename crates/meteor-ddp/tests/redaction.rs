//! Secrets in redacted methods, and what passes between us and a proxy, never reach the logs.
#![allow(clippy::unwrap_used)]

mod common;
#[path = "common/proxy.rs"]
mod proxy;

use std::io::Write;
use std::sync::{Arc, Mutex};

use common::{MockServer, wait_state, within};
use futures::FutureExt;
use futures::future::BoxFuture;
use meteor_ddp::{
    CallError, ConnectionState, DdpClient, Proxy, ProxyFailure, ProxyScheme, ProxySource, Route,
    SignIn,
};
use proxy::{Manner, TestProxy};
use serde_json::json;
use std::time::Duration;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn capture_logs() -> (Capture, tracing::subscriber::DefaultGuard) {
    let capture = Capture::default();
    let writer = capture.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    (capture, tracing::subscriber::set_default(subscriber))
}

impl Capture {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

/// A login result arriving after the caller stopped waiting (timeout or dropped
/// future) is still redacted.
#[tokio::test]
async fn late_results_of_abandoned_redacted_calls_are_not_logged() {
    let (capture, _guard) = capture_logs();
    let mut server = MockServer::start().await;
    let config = server.config();
    let (client, mut conn) =
        tokio::join!(DdpClient::connect(config), server.accept_handshake("s1"));
    let client = client.unwrap();

    // Timed out.
    let c = client.clone();
    let timed_out = tokio::spawn(async move {
        c.call_with_timeout(
            "login",
            vec![json!({"resume": "x"})],
            Duration::from_millis(100),
        )
        .await
    });
    let first = conn.recv_msg("method").await;
    assert!(matches!(
        within(timed_out).await.unwrap(),
        Err(CallError::Timeout)
    ));

    // Cancelled by dropping the future.
    let c = client.clone();
    let dropped = tokio::spawn(async move { c.call("login", vec![json!({"resume": "y"})]).await });
    let second = conn.recv_msg("method").await;
    dropped.abort();
    let _ = dropped.await;

    // Make sure both cancellations reached the driver before the results arrive.
    let c = client.clone();
    let sync = tokio::spawn(async move { c.call("sync", vec![]).await });
    conn.answer_method("sync", json!(0)).await;
    within(sync).await.unwrap().unwrap();

    for (req, token) in [(first, "LATE_TOKEN_1"), (second, "LATE_TOKEN_2")] {
        conn.send(json!({"msg": "result", "id": req["id"], "result": {"token": token}}))
            .await;
    }
    let c = client.clone();
    let echo = tokio::spawn(async move { c.call("echo", vec![]).await });
    conn.answer_method("echo", json!(1)).await;
    within(echo).await.unwrap().unwrap();
    client.close().await;

    let logs = capture.text();
    assert!(logs.contains("redacted"), "{logs}");
    for secret in ["LATE_TOKEN_1", "LATE_TOKEN_2"] {
        assert!(!logs.contains(secret), "{secret} leaked:\n{logs}");
    }
}

#[tokio::test]
async fn redacted_methods_are_not_logged() {
    let capture = Capture::default();
    let writer = capture.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let mut server = MockServer::start().await;
    let config = server.config().on_connected(|ddp| async move {
        ddp.call("login", vec![json!({"password": "SECRET_DIGEST"})])
            .await?;
        Ok(())
    });
    let (client, mut conn) = tokio::join!(DdpClient::connect(config), async {
        let mut conn = server.accept_handshake("s1").await;
        conn.answer_method("login", json!({"token": "SECRET_TOKEN"}))
            .await;
        conn
    });
    let client = client.unwrap();

    let c = client.clone();
    let save = tokio::spawn(async move {
        c.call("saveUserProfile", vec![json!({"newPassword": "SECRET_PW"})])
            .await
    });
    conn.answer_method("saveUserProfile", json!("SECRET_RESULT"))
        .await;
    within(save).await.unwrap().unwrap();

    let c = client.clone();
    let echo = tokio::spawn(async move { c.call("echo", vec![json!("VISIBLE_PARAM")]).await });
    conn.answer_method("echo", json!("VISIBLE_RESULT")).await;
    within(echo).await.unwrap().unwrap();
    client.close().await;

    let logs = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    assert!(
        logs.contains("VISIBLE_PARAM") && logs.contains("VISIBLE_RESULT"),
        "{logs}"
    );
    assert!(logs.contains("redacted"), "{logs}");
    for secret in [
        "SECRET_DIGEST",
        "SECRET_TOKEN",
        "SECRET_PW",
        "SECRET_RESULT",
    ] {
        assert!(!logs.contains(secret), "{secret} leaked:\n{logs}");
    }
}

struct Always(Proxy);

impl ProxySource for Always {
    fn route(&self, _: &url::Url) -> BoxFuture<'_, Result<Route, ProxyFailure>> {
        let route = Route {
            id: 1,
            proxy: Some(self.0.clone()),
            told: None,
        };
        async move { Ok(route) }.boxed()
    }
}

/// Neither the sign-in nor a word of the proxy is in a log line, an error or a `Debug` output;
/// the number of its status is.
#[tokio::test]
async fn nothing_private_is_written() {
    let (capture, _guard) = capture_logs();
    let mut shown = String::new();
    let url = url::Url::parse("ws://chat.test/websocket").unwrap();
    for scheme in [ProxyScheme::Http, ProxyScheme::Socks5] {
        for answer in [
            "HTTP/1.1 418 PRIVATE_REASON\r\nPRIVATE_NAME: PRIVATE_VALUE\r\n\r\nPRIVATE_BODY",
            "HTTP/1.1 407 PRIVATE_REASON\r\nProxy-Authenticate: Basic realm=PRIVATE\r\n\r\n",
            "HTTP/1.1 407 PRIVATE_REASON\r\nProxy-Authenticate: PRIVATE_METHOD\r\n\r\n",
            "PRIVATE_NOISE\r\n\r\n",
        ] {
            let proxy = TestProxy::start(&[], Manner::Answer(answer.into())).await;
            let at = Proxy {
                scheme,
                host: "127.0.0.1".into(),
                port: proxy.port,
                sign_in: SignIn::Basic {
                    user: "PRIVATE_USER".into(),
                    password: "PRIVATE_WORD".into(),
                },
            };
            shown += &format!("{at} {at:?} {:?} ", at.sign_in);
            let source = Always(at);
            shown += &format!("{:?} ", source.route(&url).await);
            let server = MockServer::start().await;
            let mut config = server.config().proxy(Arc::new(source));
            config.url = url.clone();
            shown += &format!("{config:?} ");
            let error = within(DdpClient::connect(config.clone()))
                .await
                .unwrap_err();
            shown += &format!("{error} {error:?} ");
            let client = DdpClient::spawn(config);
            let mut state = client.watch_state();
            let lost = wait_state(&mut state, |s| {
                matches!(s, ConnectionState::Reconnecting { .. })
            })
            .await;
            shown += &format!("{lost:?} {client:?}\n");
            client.close().await;
        }
    }
    let logs = capture.text();
    assert!(
        logs.contains("418") && logs.contains("http://127.0.0.1:"),
        "{logs}"
    );
    for text in [logs, shown] {
        assert!(!text.contains("PRIVATE"), "{text}");
        // The header's value in its encoded form.
        assert!(!text.contains("UFJJVkFURV"), "{text}");
    }
}
