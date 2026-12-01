//! The mock server of `support/mock_rc.rs` against a real `rocketchat`
//! session, so the tests of later slices can rely on its DDP side: connect,
//! resume login, `ready`, pushed stream events, a killed socket and a refused
//! reconnect.

#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::Duration;

use rocketchat::session::{
    BackoffConfig, ConnectionState, Session, SessionEvent, SessionEvents, SessionOptions,
};
use rocketchat::{Credentials, ServerUrl, TlsConfig};
use serde_json::json;
use support::mock_rc::{MockRc, TOKEN, UID, WAIT};
use support::proxied;

async fn expect(events: &mut SessionEvents, pred: impl Fn(&SessionEvent) -> bool) -> SessionEvent {
    tokio::time::timeout(WAIT, async {
        loop {
            match events.recv().await {
                Some(e) if pred(&e) => return e,
                Some(_) => {}
                None => panic!("event stream ended"),
            }
        }
    })
    .await
    .expect("timed out waiting for a session event")
}

#[test]
fn mock_serves_a_session_streams_and_faults() {
    if proxied() {
        return;
    }
    let mock = MockRc::start();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let tls = TlsConfig::new().build().unwrap();
        let options = SessionOptions {
            backoff: BackoffConfig {
                initial: Duration::from_millis(20),
                max: Duration::from_millis(50),
                ..BackoffConfig::default()
            },
            ..SessionOptions::default()
        };
        let (session, mut events) = tokio::time::timeout(
            WAIT,
            Session::start(
                ServerUrl::parse(&mock.url()).unwrap(),
                &tls,
                Credentials::new(UID, TOKEN),
                options,
            ),
        )
        .await
        .expect("session start timed out")
        .unwrap();
        match expect(&mut events, |e| matches!(e, SessionEvent::Ready { .. })).await {
            SessionEvent::Ready { me } => assert_eq!(me.username.as_deref(), Some("alice")),
            _ => unreachable!(),
        }
        // The resume login and the stream subscriptions reached the mock.
        let (_, login) = mock.wait_ddp(|_, v| v["msg"] == "method" && v["method"] == "login");
        assert_eq!(login["params"][0]["resume"], TOKEN);
        mock.wait_ddp(|_, v| v["msg"] == "sub" && v["params"][0] == "__my_messages__");

        mock.stream(
            "stream-room-messages",
            "__my_messages__",
            json!([
                {"_id": "m1", "rid": "r1", "msg": "hello", "ts": {"$date": 1_794_067_677_488_i64},
                 "u": {"_id": "u2", "username": "bob"}},
                {"roomParticipant": true}
            ]),
        );
        match expect(&mut events, |e| matches!(e, SessionEvent::Message { .. })).await {
            SessionEvent::Message { message, .. } => assert_eq!(message.id, "m1"),
            _ => unreachable!(),
        }

        // A killed socket while new connections are refused: the session
        // reconnects once the server takes connections again.
        mock.refuse(true);
        mock.kill();
        expect(&mut events, |e| {
            matches!(
                e,
                SessionEvent::Connection(ConnectionState::Reconnecting { .. })
            )
        })
        .await;
        assert_eq!(mock.ddp_connections(), 1);
        mock.refuse(false);
        expect(&mut events, |e| {
            matches!(e, SessionEvent::Connection(ConnectionState::Connected))
        })
        .await;
        assert!(mock.ddp_connections() >= 2);
        drop(session);
    });
}
