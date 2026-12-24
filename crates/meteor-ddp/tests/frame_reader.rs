//! The frame reader hook ([`DdpConfig::frame_reader`]): what the driver does
//! with a frame the reader refuses, an error and a panic of the reader, and
//! that the reader is still used after a reconnect.
#![allow(clippy::unwrap_used)]

mod common;

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{MockConn, MockServer, wait_state, within};
use meteor_ddp::{CallError, ConnectionState, DdpClient, DdpConfig, Subscription};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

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

impl Capture {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

fn capture_logs() -> (Capture, tracing::subscriber::DefaultGuard) {
    let capture = Capture::default();
    let writer = capture.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    (capture, tracing::subscriber::set_default(subscriber))
}

/// A reader that refuses every frame holding `HEAVY`, fails on `BROKEN`,
/// panics on `PANIC` and parses anything else as `serde_json` does.
fn config(server: &MockServer) -> DdpConfig {
    let mut config = server.config();
    config.call_timeout = Duration::from_secs(3600);
    config.frame_reader = Some(Arc::new(|text: &str| {
        if text.contains("PANIC") {
            panic!("reader bug");
        }
        if text.contains("HEAVY") {
            return Ok(None);
        }
        if text.contains("BROKEN") {
            return serde_json::from_str::<Value>("{").map(|v| Some((v, 1)));
        }
        // What a message says of itself; an ordinary one weighs little.
        serde_json::from_str(text).map(|v: Value| {
            let weight = v["fields"]["weight"].as_u64().unwrap_or(1);
            Some((v, weight))
        })
    }));
    config
}

async fn connect(server: &mut MockServer) -> (DdpClient, MockConn) {
    let config = config(server);
    let (client, conn) = tokio::join!(DdpClient::connect(config), server.accept_handshake("s1"));
    (client.unwrap(), conn)
}

fn spawn_call(
    client: &DdpClient,
    method: &str,
) -> tokio::task::JoinHandle<Result<Value, CallError>> {
    let client = client.clone();
    let method = method.to_owned();
    tokio::spawn(async move { client.call(&method, vec![]).await })
}

async fn subscribe(client: &DdpClient, conn: &mut MockConn, name: &str) -> Subscription {
    let c = client.clone();
    let name2 = name.to_owned();
    let task = tokio::spawn(async move { c.subscribe(&name2, vec![]).await });
    conn.answer_sub(name).await;
    within(task).await.unwrap().unwrap()
}

/// A refused `result` ends its call at once with `TooLarge` (the call's own
/// timeout is an hour); a second result for the same id is ignored as one
/// for an unknown call; the connection stays and serves the next call.
#[tokio::test]
async fn a_refused_result_ends_its_call_at_once() {
    let (capture, _guard) = capture_logs();
    let mut server = MockServer::start().await;
    let (client, mut conn) = connect(&mut server).await;

    let call = spawn_call(&client, "load");
    let req = conn.recv_msg("method").await;
    conn.send(json!({"msg": "result", "id": req["id"], "result": "HEAVY MARKER"}))
        .await;
    assert!(matches!(
        within(call).await.unwrap(),
        Err(CallError::TooLarge)
    ));
    conn.send(json!({"msg": "result", "id": req["id"], "result": "late"}))
        .await;

    // A redacted call: its id leaves the redacted set as for any result,
    // so a second result for it is logged as an ordinary frame.
    let call = spawn_call(&client, "login");
    let login = conn.recv_msg("method").await;
    conn.send(json!({"msg": "result", "id": login["id"], "result": "HEAVY SECRET"}))
        .await;
    assert!(matches!(
        within(call).await.unwrap(),
        Err(CallError::TooLarge)
    ));
    conn.send(json!({"msg": "result", "id": login["id"], "result": "SECOND"}))
        .await;

    let call = spawn_call(&client, "ok");
    conn.answer_method("ok", json!(true)).await;
    assert_eq!(within(call).await.unwrap().unwrap(), json!(true));
    assert_eq!(
        client.state(),
        ConnectionState::Connected {
            session: "s1".into()
        }
    );
    client.close().await;

    let logs = capture.text();
    assert_eq!(
        logs.matches("ignoring a DDP frame refused by the frame reader")
            .count(),
        2,
        "{logs}"
    );
    assert_eq!(
        logs.matches("ignoring result for unknown method call")
            .count(),
        2,
        "{logs}"
    );
    assert!(logs.contains("msg=result"), "{logs}");
    assert!(logs.contains("SECOND"), "{logs}");
    assert!(
        !logs.contains("MARKER") && !logs.contains("SECRET"),
        "{logs}"
    );
}

/// A refused data frame gives nothing: no message to the subscription or
/// the broadcast, no lag marker, no reconnect; the next frame is delivered.
/// A frame without a usable envelope is dropped the same way, and does not
/// end a pending call.
#[tokio::test]
async fn a_refused_data_frame_gives_nothing() {
    let (capture, _guard) = capture_logs();
    let mut server = MockServer::start().await;
    let (client, mut conn) = connect(&mut server).await;
    let mut all = client.data_messages();
    let mut sub = subscribe(&client, &mut conn, "c").await;
    let call = spawn_call(&client, "slow");
    let req = conn.recv_msg("method").await;
    let id = req["id"].as_str().unwrap().to_owned();

    conn.send(
        json!({"msg": "added", "collection": "c", "id": "1", "fields": {"x": "HEAVY MARKER"}}),
    )
    .await;
    // Results whose envelope is not usable: the call is not ended.
    for frame in [
        format!(r#"{{"msg":"result","id":"{id}","id":"{id}","result":"HEAVY MARKER"}}"#),
        format!(r#"{{"msg":"result","msg":"result","id":"{id}","x":"HEAVY MARKER"}}"#),
        format!(r#"{{"msg":"result","id":{{"id":"{id}"}},"x":"HEAVY MARKER"}}"#),
        format!(
            r#"{{"msg":"result","id":"{}","x":"HEAVY MARKER"}}"#,
            "i".repeat(1025)
        ),
        format!(r#"{{"msg":{{"m":"result"}},"id":"{id}","x":"HEAVY MARKER"}}"#),
        format!(r#"["result","{id}","HEAVY MARKER"]"#),
        format!(r#"{{"id":"{id}","x":"HEAVY MARKER"}}"#),
        format!(r#"{{"msg":"updated","methods":["{id}"],"x":"HEAVY MARKER"}}"#),
    ] {
        conn.send_raw(Message::text(frame)).await;
    }
    conn.send(json!({"msg": "added", "collection": "c", "id": "2"}))
        .await;
    conn.send(json!({"msg": "result", "id": id, "result": 5}))
        .await;
    assert_eq!(within(call).await.unwrap().unwrap(), json!(5));
    assert_eq!(within(sub.recv()).await.unwrap().id, "2");
    assert_eq!(within(all.recv()).await.unwrap().id, "2");
    // Nothing else queued: no refused frame, no lag marker.
    assert!(futures::FutureExt::now_or_never(sub.recv()).is_none());
    // No reconnect within a short window.
    assert!(
        server
            .no_connection_within(Duration::from_millis(300))
            .await
    );
    assert!(client.state().is_connected());
    client.close().await;

    let logs = capture.text();
    assert_eq!(
        logs.matches("ignoring a DDP frame refused by the frame reader")
            .count(),
        9,
        "{logs}"
    );
    assert!(!logs.contains("MARKER"), "{logs}");
}

/// The reader is still used after a reconnect: on the second connection a
/// refused `result` ends its call with `TooLarge` and a refused data frame
/// gives nothing, the next frame is delivered, and the connection stays.
#[tokio::test]
async fn the_reader_is_used_after_a_reconnect() {
    let (capture, _guard) = capture_logs();
    let mut server = MockServer::start().await;
    let (client, conn) = connect(&mut server).await;
    let mut state = client.watch_state();
    let mut all = client.data_messages();
    conn.kill();
    wait_state(&mut state, |s| !s.is_connected()).await;
    let mut conn = server.accept_handshake("s2").await;
    wait_state(&mut state, |s| {
        *s == ConnectionState::Connected {
            session: "s2".into(),
        }
    })
    .await;

    let call = spawn_call(&client, "load");
    let req = conn.recv_msg("method").await;
    conn.send(json!({"msg": "result", "id": req["id"], "result": "HEAVY MARKER"}))
        .await;
    assert!(matches!(
        within(call).await.unwrap(),
        Err(CallError::TooLarge)
    ));
    conn.send(
        json!({"msg": "added", "collection": "c", "id": "1", "fields": {"x": "HEAVY MARKER"}}),
    )
    .await;
    conn.send(json!({"msg": "added", "collection": "c", "id": "2"}))
        .await;
    assert_eq!(within(all.recv()).await.unwrap().id, "2");
    // No reconnect within a short window.
    assert!(
        server
            .no_connection_within(Duration::from_millis(300))
            .await
    );
    assert_eq!(
        client.state(),
        ConnectionState::Connected {
            session: "s2".into()
        }
    );
    client.close().await;

    let logs = capture.text();
    assert_eq!(
        logs.matches("ignoring a DDP frame refused by the frame reader")
            .count(),
        2,
        "{logs}"
    );
    assert!(!logs.contains("MARKER"), "{logs}");
}

/// A reader's error is the malformed-frame warning; a panic of the reader is
/// caught, logged, and the frame is refused (its call ends with `TooLarge`).
#[tokio::test]
async fn a_reader_error_or_panic_keeps_the_connection() {
    let (capture, _guard) = capture_logs();
    let mut server = MockServer::start().await;
    let (client, mut conn) = connect(&mut server).await;
    let mut sub = subscribe(&client, &mut conn, "c").await;

    conn.send(json!({"msg": "added", "collection": "c", "id": "BROKEN"}))
        .await;
    let call = spawn_call(&client, "p");
    let req = conn.recv_msg("method").await;
    conn.send(json!({"msg": "result", "id": req["id"], "result": "PANIC"}))
        .await;
    assert!(matches!(
        within(call).await.unwrap(),
        Err(CallError::TooLarge)
    ));
    conn.send(json!({"msg": "added", "collection": "c", "id": "ok"}))
        .await;
    assert_eq!(within(sub.recv()).await.unwrap().id, "ok");
    assert!(client.state().is_connected());
    client.close().await;

    let logs = capture.text();
    assert!(logs.contains("ignoring malformed DDP frame"), "{logs}");
    assert!(logs.contains("DDP frame reader panicked"), "{logs}");
}

/// The feed holds unread messages up to `broadcast_weight`, as the reader
/// weighs their frames: past it they are dropped and one lag tells how many,
/// while a subscription's own queue and method calls go on. What is read
/// makes room again.
#[tokio::test]
async fn unread_messages_are_bounded_by_weight() {
    let mut server = MockServer::start().await;
    let mut config = config(&server);
    config.broadcast_weight = 100;
    let (client, conn) = tokio::join!(DdpClient::connect(config), server.accept_handshake("s1"));
    let (client, mut conn) = (client.unwrap(), conn);
    let mut all = client.data_messages();
    let mut sub = subscribe(&client, &mut conn, "c").await;
    let heavy = |id: u32| json!({"msg": "added", "collection": "c", "id": id.to_string(), "fields": {"weight": 40}});
    for round in [0, 10] {
        for i in 1..=5 {
            conn.send(heavy(round + i)).await;
        }
        for i in 1..=5 {
            assert_eq!(
                within(sub.recv()).await.unwrap().id,
                (round + i).to_string()
            );
        }
        // The frames before the answer have been routed.
        let call = spawn_call(&client, "after");
        conn.answer_method("after", json!(1)).await;
        within(call).await.unwrap().unwrap();
        for i in 1..=2 {
            assert_eq!(
                within(all.recv()).await.unwrap().id,
                (round + i).to_string()
            );
        }
        assert_eq!(
            within(all.recv()).await,
            Err(meteor_ddp::RecvError::Lagged(3))
        );
    }
    client.close().await;
}
