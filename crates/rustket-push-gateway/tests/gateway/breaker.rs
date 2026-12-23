//! A silent peer is left alone for a while (the rules themselves: `src/breaker.rs`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use rustket_push_gateway::Limits;
use rustket_push_gateway::cache::Known;
use serde_json::json;
use tokio::sync::watch;

use crate::support::*;

fn limits() -> Limits {
    Limits {
        request_deadline: Duration::from_millis(1500),
        outbound_margin: Duration::from_millis(300),
        classify_budget: Duration::from_millis(700),
        relay_reserve: Duration::from_millis(700),
        ..quick_limits()
    }
}

fn req(t: &str) -> Vec<u8> {
    body(t, json!({"title": "t"}))
}

async fn at_once(gw: &Arc<Gw>, service: &'static str, tokens: Vec<String>) -> Vec<u16> {
    let tasks: Vec<_> = tokens
        .into_iter()
        .map(|t| {
            let gw = gw.clone();
            tokio::spawn(async move { gw.post(service, None, &req(&t)).await.0 })
        })
        .collect();
    let mut out = Vec::new();
    for t in tasks {
        out.push(t.await.expect("task"));
    }
    out
}

fn names(prefix: &str, n: usize) -> Vec<String> {
    (0..n).map(|i| format!("{prefix}-{i}")).collect()
}

#[tokio::test]
async fn a_hung_upstream_is_left_alone_and_firebase_goes_on() {
    let (open, gate) = watch::channel(false);
    let up = Fake::start(move |_| Action::Hang(gate.clone())).await;
    let google = Google::start().await;
    let gw = Arc::new(
        start_gateway(Setup {
            upstream: up.url(),
            google: Some(google.fake.url()),
            limits: Some(limits()),
            ..Setup::default()
        })
        .await,
    );
    gw.cache_set("own", Known::Ours);
    assert_eq!(at_once(&gw, "apn", names("hung", 10)).await, [503; 10]);
    assert_eq!(up.count(), 10);
    // refused without asking
    assert_eq!(at_once(&gw, "apn", names("paused", 20)).await, [503; 20]);
    gw.clock.advance(9);
    assert_eq!(gw.post("apn", None, &req("paused")).await.0, 503);
    assert_eq!(up.count(), 10);
    assert_eq!(gw.post("gcm", None, &req("own")).await.0, 200);
    // after the pause one of several asks; the others do not wait for it
    gw.clock.advance(1);
    let trials = {
        let gw = gw.clone();
        tokio::spawn(async move { at_once(&gw, "apn", names("trial", 5)).await })
    };
    assert_eq!(trials.await.expect("task"), [503; 5]);
    assert_eq!(up.count(), 11, "one trial");
    // the upstream is back: the next trial closes it
    open.send(true).expect("open");
    assert_eq!(gw.post("apn", None, &req("soon")).await.0, 503);
    gw.clock.advance(10);
    assert_eq!(gw.post("apn", None, &req("back")).await.0, 200);
    assert_eq!(at_once(&gw, "apn", names("on", 5)).await, [200; 5]);
    assert_eq!(up.count(), 17);
}

#[tokio::test]
async fn an_upstream_that_answers_errors_is_asked_every_time() {
    let up = Fake::start(|_| Action::status(500)).await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        ..Setup::default()
    })
    .await;
    for i in 0..25 {
        assert_eq!(gw.post("apn", None, &req("x")).await.0, 500, "{i}");
    }
    assert_eq!(up.count(), 25);
}

#[tokio::test]
async fn a_hung_google_does_not_hold_the_official_apps() {
    // hung at the send, and at the exchange for an access token
    for no_token in [false, true] {
        let up = Fake::start(|r| {
            Action::status(if r.json()["token"] == "official-406" {
                406
            } else {
                200
            })
        })
        .await;
        let google = Google::start().await;
        if no_token {
            google.set_token_mode(TokenMode::Delay(Duration::from_secs(60), 3600));
        }
        let gw = Arc::new(
            start_gateway(Setup {
                upstream: up.url(),
                google: Some(google.fake.url()),
                limits: Some(limits()),
                ..Setup::default()
            })
            .await,
        );
        for t in names("own", 11) {
            gw.cache_set(&t, Known::Ours);
            google.set_send(&t, Fcm::Delay(Duration::from_secs(60)));
        }
        assert_eq!(at_once(&gw, "gcm", names("own", 10)).await, [503; 10]);
        // past the pause after a failed refresh, which would hide a closed breaker (the
        // refresh ends about when the requests do; if later, the test only sees less)
        tokio::time::sleep(Duration::from_millis(300)).await;
        gw.clock.advance(5);
        let (calls, sends) = (google.token_calls(), google.sends().len());
        // an own token: 503 without asking
        let started = Instant::now();
        assert_eq!(gw.post("gcm", None, &req("own-10")).await.0, 503);
        // an unknown one goes on at once, as unsure
        assert_eq!(gw.post("gcm", None, &req("official")).await.0, 200);
        assert_eq!(gw.post("gcm", None, &req("official-406")).await.0, 503);
        assert_eq!(up.count(), 2);
        assert_eq!((google.token_calls(), google.sends().len()), (calls, sends));
        assert!(google.probes().is_empty());
        assert_eq!(gw.cache_get("official"), None);
        // without the pause these three wait for 1200, 700 and 700 ms
        assert!(
            started.elapsed() < Duration::from_millis(1500),
            "{:?}",
            started.elapsed()
        );
    }
}

/// The body of a push for an incoming call (sendVoipPushNotification.ts).
fn call(t: &str) -> Vec<u8> {
    body(
        t,
        json!({"payload": {"notificationType": "voip", "type": "incoming_call"}}),
    )
}

#[tokio::test]
async fn an_incoming_call_passes_an_open_breaker() {
    let (up_open, up_gate) = watch::channel(false);
    let up = Fake::start(move |r| {
        if *up_gate.borrow() {
            Action::status(if r.json()["token"] == "rustket" {
                422
            } else {
                200
            })
        } else {
            Action::Close
        }
    })
    .await;
    let google = Google::start().await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        google: Some(google.fake.url()),
        ..Setup::default()
    })
    .await;
    gw.cache_set("own", Known::Ours);
    google.set_send("own", Fcm::Close);
    for _ in 0..10 {
        assert_eq!(gw.post("apn", None, &req("ios")).await.0, 502);
        assert_eq!(gw.post("gcm", None, &req("own")).await.0, 503);
    }
    // both are paused
    assert_eq!(gw.post("apn", None, &req("ios")).await.0, 503);
    assert_eq!(gw.post("gcm", None, &req("own")).await.0, 503);
    assert_eq!((up.count(), google.sends_for("own")), (10, 20));
    // still silent: a call is tried, and changes nothing for the others
    assert_eq!(gw.post("apn", None, &call("ios")).await.0, 502);
    assert_eq!(gw.post("gcm", None, &call("own")).await.0, 503);
    assert_eq!((up.count(), google.sends_for("own")), (11, 22));
    assert_eq!(gw.post("apn", None, &req("ios")).await.0, 503);
    assert_eq!(gw.post("gcm", None, &req("own")).await.0, 503);
    assert_eq!((up.count(), google.sends_for("own")), (11, 22));
    // back again: a call goes through before the pause is over, and ends it
    up_open.send(true).expect("open");
    google.set_send("own", Fcm::Ok);
    assert_eq!(gw.post("apn", None, &call("ios")).await.0, 200);
    // also to a phone whose token is not known yet
    assert_eq!(gw.post("gcm", None, &call("rustket")).await.0, 200);
    assert_eq!(google.sends_for("rustket"), 1);
    assert_eq!(gw.post("apn", None, &req("ios")).await.0, 200);
    assert_eq!(gw.post("gcm", None, &req("own")).await.0, 200);
}

#[tokio::test]
async fn a_late_access_token_closes_googles_breaker() {
    let up = Fake::start(|_| Action::status(200)).await;
    let google = Google::start().await;
    google.set_token_mode(TokenMode::Delay(Duration::from_secs(5), 3600));
    let gw = Arc::new(
        start_gateway(Setup {
            upstream: up.url(),
            google: Some(google.fake.url()),
            limits: Some(Limits {
                request_deadline: Duration::from_secs(12),
                ..limits()
            }),
            ..Setup::default()
        })
        .await,
    );
    // ten probes give up waiting for one exchange: Google is not asked
    assert_eq!(at_once(&gw, "gcm", names("cold", 10)).await, [200; 10]);
    assert_eq!((up.count(), google.token_calls()), (10, 1));
    gw.cache_set("own", Known::Ours);
    assert_eq!(gw.post("gcm", None, &req("own")).await.0, 503);
    // the answer comes, and with it the end of the pause (the clock stands still)
    let deadline = Instant::now() + WAIT;
    while gw.post("gcm", None, &req("own")).await.0 != 200 {
        assert!(Instant::now() < deadline, "Google is still not asked");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(gw.post("gcm", None, &req("new")).await.0, 200);
    assert_eq!((google.sends_for("new"), google.token_calls()), (1, 1));
    assert_eq!(up.count(), 10);
}

#[tokio::test]
async fn a_refresh_that_fails_at_once_does_not_count() {
    let up = Fake::start(|_| Action::status(200)).await;
    let google = Google::start().await;
    google.set_token_mode(TokenMode::Fail(500));
    let gw = start_gateway(Setup {
        upstream: up.url(),
        google: Some(google.fake.url()),
        ..Setup::default()
    })
    .await;
    gw.cache_set("own", Known::Ours);
    for _ in 0..15 {
        assert_eq!(gw.post("gcm", None, &req("own")).await.0, 503);
    }
    google.set_token_mode(TokenMode::Ok { expires_in: 3600 });
    gw.clock.advance(5);
    assert_eq!(gw.post("gcm", None, &req("own")).await.0, 200);
}

#[tokio::test]
async fn an_answer_at_either_try_is_a_sign_of_life() {
    let google = Google::start().await;
    let gw = start_gateway(Setup {
        upstream: "http://127.0.0.1:9".into(),
        google: Some(google.fake.url()),
        ..Setup::default()
    })
    .await;
    for t in names("half", 10) {
        gw.cache_set(&t, Known::Ours);
        let a = Fcm::once(Fcm::Code(503, "UNAVAILABLE"), Fcm::Close);
        google.set_send(&t, a);
        assert_eq!(gw.post("gcm", None, &req(&t)).await.0, 503);
        assert_eq!(google.sends_for(&t), 2);
    }
    gw.cache_set("own", Known::Ours);
    assert_eq!(gw.post("gcm", None, &req("own")).await.0, 200);
}
