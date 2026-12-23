//! The signed token for Apple: its form, its age, and clocks that jump.

use std::time::Duration;

use serde_json::json;

use crate::apple::{Stand, hex};
use crate::fake_apple::{KEY_ID, Say, TEAM_ID};
use crate::support::*;

const DAY: u64 = 24 * 3600;

impl Stand {
    /// (`iat`, connection) of each push that Apple saw.
    fn signed(&self) -> Vec<(u64, usize)> {
        self.production
            .seen()
            .iter()
            .map(|r| (r.iat(), r.connection))
            .collect()
    }
}

#[tokio::test]
async fn header_claims_and_signature() {
    let s = Stand::start().await;
    assert_eq!(s.send(&hex("a")).await, 200);
    // the fake has checked the signature
    let (header, claims) = s.production.seen()[0].jwt.clone().expect("signed");
    assert_eq!(header, json!({"alg": "ES256", "kid": KEY_ID}));
    assert_eq!(claims, json!({"iss": TEAM_ID, "iat": START}));
}

#[tokio::test]
async fn renewed_at_45_minutes_on_the_same_connection() {
    let s = Stand::start().await;
    s.production.set_time(START);
    assert_eq!(s.send(&hex("a")).await, 200);
    s.gw.clock.advance(45 * 60 - 1);
    assert_eq!(s.send(&hex("b")).await, 200);
    s.gw.clock.advance(1);
    assert_eq!(s.send(&hex("c")).await, 200);
    assert_eq!(s.send(&hex("d")).await, 200);
    let renewed = START + 45 * 60;
    assert_eq!(
        s.signed(),
        [(START, 1), (START, 1), (renewed, 1), (renewed, 1)]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fifty_callers_make_one_jwt() {
    let s = std::sync::Arc::new(Stand::start().await);
    let work: Vec<_> = (0..50)
        .map(|i| {
            let s = s.clone();
            tokio::spawn(async move { s.send(&hex(&i.to_string())).await })
        })
        .collect();
    for w in work {
        assert_eq!(w.await.expect("push"), 200);
    }
    // an ES256 signature is never the same twice
    let mut jwts: Vec<String> = s
        .production
        .seen()
        .iter()
        .map(|r| r.header("authorization").expect("signed").to_string())
        .collect();
    assert_eq!(jwts.len(), 50);
    jwts.dedup();
    assert_eq!(jwts.len(), 1);
}

/// Without this the gateway would send a time of tomorrow until tomorrow.
#[tokio::test]
async fn a_clock_a_day_ahead_that_is_set_right() {
    let s = Stand::with(quick_limits(), None, DAY).await;
    s.production.set_time(START);
    assert_eq!(s.send(&hex("a")).await, 503);
    s.gw.clock.advance(5);
    s.gw.clock.set_wall(START + 5);
    // the pause of the refusal ends with its cause
    assert_eq!(s.send(&hex("b")).await, 200);
    assert_eq!(s.signed(), [(START + DAY, 1), (START + 5, 2)]);
}

/// A machine that was paused for an hour: the steady clock stood still.
#[tokio::test]
async fn an_hour_that_only_the_wall_clock_saw() {
    let s = Stand::start().await;
    s.production.set_time(START);
    assert_eq!(s.send(&hex("a")).await, 200);
    s.gw.clock.set_wall(START + 4000);
    s.production.set_time(START + 4000);
    assert_eq!(s.send(&hex("b")).await, 200);
    assert_eq!(s.signed(), [(START, 1), (START + 4000, 2)]);
    // a minute's step is none
    s.gw.clock.set_wall(START + 4060);
    assert_eq!(s.send(&hex("c")).await, 200);
    assert_eq!(s.signed()[2], (START + 4000, 2));
}

#[tokio::test]
async fn a_clock_that_jumps_to_and_fro() {
    let s = Stand::start().await;
    let mut wall = START;
    for i in 0..13 {
        // ten seconds of the steady clock between two pushes
        let answer = s.send(&hex(&i.to_string())).await;
        assert!([200, 503].contains(&answer), "{answer}");
        s.gw.clock.advance(10);
        wall = if wall == START { START + DAY } else { START };
        s.gw.clock.set_wall(wall);
    }
    let mut made: Vec<u64> = s.signed().iter().map(|(iat, _)| *iat).collect();
    made.dedup();
    // at the start, and then one a minute in two minutes
    assert!((2..=3).contains(&made.len()), "{made:?}");
    assert_eq!(s.production.connections(), made.len());
}

/// Never one of 55 minutes, whatever the clocks do: here the wall clock was set ahead
/// again within the minute after a jump.
#[tokio::test]
async fn unused_past_55_minutes() {
    let s = Stand::start().await;
    assert_eq!(s.send(&hex("a")).await, 200);
    s.gw.clock.set_wall(START + 4000);
    assert_eq!(s.send(&hex("b")).await, 200);
    s.gw.clock.set_wall(START + 4000 + 55 * 60 - 1);
    assert_eq!(s.send(&hex("c")).await, 200);
    s.gw.clock.set_wall(START + 4000 + 55 * 60);
    assert_eq!(s.send(&hex("d")).await, 503);
    assert_eq!(s.production.count(), 3);
    s.gw.clock.advance(60);
    assert_eq!(s.send(&hex("e")).await, 200);
    assert_eq!(s.signed()[3].0, START + 4000 + 56 * 60);
}

#[tokio::test]
async fn an_expired_answer_for_an_old_and_a_young_jwt() {
    let expired = || Say::No(403, "ExpiredProviderToken");
    let s = Stand::start().await;
    assert_eq!(s.send(&hex("a")).await, 200);
    // old enough to be replaced: a new one, at once and without a pause
    s.gw.clock.advance(20 * 60);
    let old = hex("old");
    s.production.say(&old, [expired()]);
    assert_eq!(s.send(&old).await, 200);
    let anew = START + 20 * 60;
    assert_eq!(s.signed(), [(START, 1), (START, 1), (anew, 1)]);
    // the new one is young: this is the clock, and no JWT is made for it
    let young = hex("young");
    s.gw.clock.advance(20 * 60 - 1);
    s.production.say(&young, [expired()]);
    assert_eq!(s.send(&young).await, 503);
    assert_eq!(s.production.seen_for(&young).len(), 1);
    assert_eq!(s.send(&hex("paused")).await, 503);
    assert_eq!(s.production.count(), 4);
    // refused again with the new one: one second try, then the pause
    s.gw.clock.advance(60);
    let twice = hex("twice");
    s.production.say(&twice, [expired(), expired()]);
    assert_eq!(s.send(&twice).await, 503);
    assert_eq!(s.production.seen_for(&twice).len(), 2);
    assert_eq!(s.send(&hex("paused2")).await, 503);
    assert_eq!(s.production.count(), 6);
}

/// Requests in work when the JWT is refused take the new one, each once more.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn many_expired_answers_make_one_new_jwt() {
    let s = std::sync::Arc::new(Stand::start().await);
    assert_eq!(s.send(&hex("a")).await, 200);
    s.gw.clock.advance(20 * 60);
    let (open, gate) = tokio::sync::watch::channel(false);
    let work: Vec<_> = (0..20)
        .map(|i| {
            let t = hex(&i.to_string());
            s.production.say(
                &t,
                [Say::HoldThen(
                    gate.clone(),
                    Box::new(Say::No(403, "ExpiredProviderToken")),
                )],
            );
            let s = s.clone();
            tokio::spawn(async move { s.send(&t).await })
        })
        .collect();
    wait_until("all at Apple", || s.production.count() == 21).await;
    open.send(true).expect("open");
    for w in work {
        assert_eq!(w.await.expect("push"), 200);
    }
    let mut made: Vec<u64> = s.signed().iter().map(|x| x.0).collect();
    assert_eq!(made.len(), 41);
    made.dedup();
    assert_eq!(made, [START, START + 20 * 60]);
}

/// The connection's own faults make no new JWT.
#[tokio::test]
async fn a_new_connection_keeps_the_jwt() {
    let s = Stand::start().await;
    let t = hex("a");
    s.production.say(&t, [Say::No(400, "IdleTimeout")]);
    assert_eq!(s.send(&t).await, 200);
    s.gw.clock.advance(60);
    s.production.close_all();
    tokio::time::timeout(Duration::from_secs(10), async {
        assert_eq!(s.send(&hex("b")).await, 200);
    })
    .await
    .expect("in time");
    assert!(s.signed().iter().all(|(iat, _)| *iat == START));
    assert_eq!(s.production.connections(), 3);
}
