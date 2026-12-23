//! The decision table for `gcm` requests and the 406 rule (test 2).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustket_push_gateway::Limits;
use rustket_push_gateway::cache::Known;
use rustket_push_gateway::decision::APPLE_REASONS;
use serde_json::json;

use crate::apple::{hex, message};
use crate::fake_apple::{FakeApple, Say, TOPIC};
use crate::support::*;

/// Upstream answers per token (default 200); `0` closes the connection.
struct Upstream {
    fake: Fake,
    table: Arc<Mutex<HashMap<String, u16>>>,
}

impl Upstream {
    async fn start() -> Upstream {
        let table: Arc<Mutex<HashMap<String, u16>>> = Arc::new(Mutex::new(HashMap::new()));
        let t = table.clone();
        let fake = Fake::start(move |r| {
            // by hand: a body with half a surrogate pair is not parsed
            let text = String::from_utf8_lossy(&r.body);
            let token = text
                .split("\"token\":\"")
                .nth(1)
                .and_then(|t| t.split('"').next())
                .unwrap_or_default();
            match t.lock().expect("lock").get(token).copied().unwrap_or(200) {
                0 => Action::Close,
                s => Action::body(s, format!("upstream {s}").into_bytes()),
            }
        })
        .await;
        Upstream { fake, table }
    }

    fn set(&self, token: &str, status: u16) {
        self.table
            .lock()
            .expect("lock")
            .insert(token.into(), status);
    }

    fn count_for(&self, token: &str) -> usize {
        self.fake
            .records()
            .iter()
            .filter(|r| r.json()["token"] == token)
            .count()
    }
}

fn gcm(token: &str) -> Vec<u8> {
    body(token, json!({"title": "t", "text": "x", "uniqueId": "w"}))
}

async fn setup() -> (Upstream, Google, Gw) {
    let up = Upstream::start().await;
    let google = Google::start().await;
    let gw = start_gateway(Setup {
        upstream: up.fake.url(),
        google: Some(google.fake.url()),
        ..Setup::default()
    })
    .await;
    (up, google, gw)
}

#[tokio::test]
async fn row1_relay_only_passes_upstream_answers() {
    let up = Upstream::start().await;
    let gw = start_gateway(Setup {
        upstream: up.fake.url(),
        ..Setup::default()
    })
    .await;
    for s in [200, 401, 406, 422, 500] {
        let t = format!("r1-{s}");
        up.set(&t, s);
        assert_eq!(gw.post("gcm", Some("Bearer "), &gcm(&t)).await.0, s);
    }
}

#[tokio::test]
async fn row2_cached_not_ours_relays_unchanged() {
    let (up, google, gw) = setup().await;
    for s in [200, 401, 406, 422, 500] {
        let t = format!("r2-{s}");
        gw.cache_set(&t, Known::NotOurs);
        up.set(&t, s);
        let (status, b) = gw.post("gcm", Some("Bearer "), &gcm(&t)).await;
        assert_eq!((status, b), (s, format!("upstream {s}").into_bytes()));
        assert_eq!(google.probes_for(&t) + google.sends_for(&t), 0);
    }
    let t = "r2-down";
    gw.cache_set(t, Known::NotOurs);
    up.set(t, 0);
    assert_eq!(gw.post("gcm", None, &gcm(t)).await.0, 502);
}

#[tokio::test]
async fn row3_cached_ours_answers_by_firebase() {
    let (up, google, gw) = setup().await;
    let cases: Vec<(Fcm, u16, Option<Known>)> = vec![
        (Fcm::Ok, 200, Some(Known::Ours)),
        (Fcm::Code(404, "UNREGISTERED"), 406, None),
        (Fcm::Code(403, "SENDER_ID_MISMATCH"), 503, None),
        (Fcm::Code(400, "INVALID_ARGUMENT"), 422, Some(Known::Ours)),
        (Fcm::Code(429, "QUOTA_EXCEEDED"), 503, Some(Known::Ours)),
        (Fcm::Code(503, "UNAVAILABLE"), 503, Some(Known::Ours)),
        (Fcm::Code(500, "INTERNAL"), 503, Some(Known::Ours)),
        (
            Fcm::Code(401, "THIRD_PARTY_AUTH_ERROR"),
            503,
            Some(Known::Ours),
        ),
        (Fcm::Raw(401, b"{}".to_vec()), 503, Some(Known::Ours)),
        (Fcm::Raw(403, b"{}".to_vec()), 503, Some(Known::Ours)),
        (
            Fcm::Raw(500, b"<html>not json".to_vec()),
            503,
            Some(Known::Ours),
        ),
        (Fcm::Close, 503, Some(Known::Ours)),
    ];
    for (i, (answer, want, after)) in cases.into_iter().enumerate() {
        let t = format!("r3-{i}");
        gw.cache_set(&t, Known::Ours);
        google.set_send(&t, answer);
        up.set(&t, 406);
        let (status, _) = gw.post("gcm", Some("Bearer "), &gcm(&t)).await;
        assert_eq!(status, want, "case {i}");
        assert_eq!(gw.cache_get(&t), after, "case {i}");
        assert_eq!(google.probes_for(&t), 0, "case {i}: no probe");
        assert_eq!(up.count_for(&t), 0, "case {i}: never relayed");
    }
}

#[tokio::test]
async fn row3_timeout_and_no_access_token_are_503() {
    let up = Upstream::start().await;
    let google = Google::start().await;
    let limits = Limits {
        request_deadline: Duration::from_millis(1000),
        outbound_margin: Duration::from_millis(200),
        ..Limits::default()
    };
    let gw = start_gateway(Setup {
        upstream: up.fake.url(),
        google: Some(google.fake.url()),
        limits: Some(limits),
        ..Setup::default()
    })
    .await;
    let t = "r3-slow";
    gw.cache_set(t, Known::Ours);
    google.set_send(t, Fcm::Delay(Duration::from_secs(5)));
    assert_eq!(gw.post("gcm", None, &gcm(t)).await.0, 503);
    let t = "r3-notoken";
    gw.cache_set(t, Known::Ours);
    // the first token was fetched above; make the next fetch fail
    gw.clock.advance(4000);
    google.set_token_mode(TokenMode::Fail(500));
    assert_eq!(gw.post("gcm", None, &gcm(t)).await.0, 503);
    assert_eq!(gw.cache_get(t), Some(Known::Ours));
    assert_eq!(up.count_for(t), 0);
}

#[tokio::test]
async fn row4_probe_decides() {
    let (up, google, gw) = setup().await;
    // ours: cached, then sent
    let t = "r4-ours";
    up.set(t, 406);
    assert_eq!(gw.post("gcm", None, &gcm(t)).await.0, 200);
    assert_eq!(gw.cache_get(t), Some(Known::Ours));
    assert_eq!(
        (google.probes_for(t), google.sends_for(t), up.count_for(t)),
        (1, 1, 0)
    );
    // ours, but the real send says UNREGISTERED: 406 (cached ours when it happened)
    let t = "r4-ours-dead";
    google.set_send(t, Fcm::Code(404, "UNREGISTERED"));
    assert_eq!(gw.post("gcm", None, &gcm(t)).await.0, 406);
    assert_eq!(gw.cache_get(t), None);
    // not ours: cached, relayed, upstream's answer unchanged (406 included)
    for (i, code) in ["UNREGISTERED", "SENDER_ID_MISMATCH", "INVALID_ARGUMENT"]
        .iter()
        .enumerate()
    {
        for s in [200, 406, 422, 401, 500] {
            let t = format!("r4-foreign-{i}-{s}");
            google.set_probe(&t, Fcm::Code(400, code));
            up.set(&t, s);
            assert_eq!(
                gw.post("gcm", Some("Bearer "), &gcm(&t)).await.0,
                s,
                "{code} {s}"
            );
            assert_eq!(gw.cache_get(&t), Some(Known::NotOurs));
            assert_eq!(google.sends_for(&t), 0);
            // the second request does not probe again
            assert_eq!(gw.post("gcm", Some("Bearer "), &gcm(&t)).await.0, s);
            assert_eq!(google.probes_for(&t), 1);
        }
    }
    // could not find out: relayed, 406, 401 and 422 become 503, nothing cached
    let unsure = [
        Fcm::Code(503, "UNAVAILABLE"),
        Fcm::Code(429, "QUOTA_EXCEEDED"),
        Fcm::Code(500, "INTERNAL"),
        Fcm::Code(401, "THIRD_PARTY_AUTH_ERROR"),
        Fcm::Raw(500, b"nope".to_vec()),
        Fcm::Raw(403, b"{}".to_vec()),
        Fcm::Close,
    ];
    for (i, answer) in unsure.iter().enumerate() {
        for (s, want) in [
            (200, 200),
            (406, 503),
            (422, 503),
            (401, 503),
            (500, 500),
            (0, 502),
        ] {
            let t = format!("r4-unsure-{i}-{s}");
            google.set_probe(&t, answer.clone());
            up.set(&t, s);
            assert_eq!(
                gw.post("gcm", Some("Bearer "), &gcm(&t)).await.0,
                want,
                "{i} {s}"
            );
            assert_eq!(gw.cache_get(&t), None);
            assert_eq!(google.sends_for(&t), 0);
        }
    }
}

#[tokio::test]
async fn a_foreign_apn_is_relayed() {
    let (up, google, gw) = setup().await;
    let apple = FakeApple::start().await;
    let with_apple = start_gateway(Setup {
        upstream: up.fake.url(),
        apns: Some(both(&apple, &apple)),
        ..Setup::default()
    })
    .await;
    // another app, a letter of ours in another case, and topics that cannot be read
    let topics = [
        Some(r#""chat.rocket.reactnative""#),
        Some(r#""IO.github.sokolcloud.rustket""#),
        Some(r#""io.github.sokolcloud.rustket\ud83d""#),
        Some("5"),
        Some("null"),
        Some(r#"["io.github.sokolcloud.rustket"]"#),
        None,
    ];
    let mut n = 0;
    for gw in [&gw, &with_apple] {
        for topic in topics {
            for s in [200, 406, 500] {
                n += 1;
                let t = format!("apn-{n}-{s}");
                up.set(&t, s);
                let topic = topic.map_or(String::new(), |v| format!(r#","topic":{v}"#));
                let b = format!(r#"{{"token":"{t}","options":{{"title":"x"{topic}}}}}"#);
                let answer = gw.post("apn", Some("Bearer "), b.as_bytes()).await.0;
                assert_eq!(answer, s, "{b}");
                assert_eq!(
                    up.fake.records().last().expect("relayed").body,
                    b.as_bytes()
                );
            }
        }
    }
    assert!(google.probes().is_empty() && google.sends().is_empty());
    assert_eq!(apple.count(), 0);
}

fn both(production: &FakeApple, sandbox: &FakeApple) -> Apns {
    Apns {
        production: Some(production.url()),
        sandbox: Some(sandbox.url()),
        ..Apns::default()
    }
}

/// Our app's push and its three other names.
fn ours() -> [String; 4] {
    ["", ".sandbox", ".voip", ".sandbox.voip"].map(|end| format!("{TOPIC}{end}"))
}

/// Without `[apns]`, with and without `[fcm]`: relayed it would lose its token, for
/// Rocket.Chat's gateway answers 406 to it.
#[tokio::test]
async fn our_topic_is_refused_without_a_key() {
    let up = Fake::start(|_| Action::status(406)).await;
    let google = Google::start().await;
    for google in [None, Some(google.fake.url())] {
        let gw = start_gateway(Setup {
            upstream: up.url(),
            google,
            ..Setup::default()
        })
        .await;
        for topic in ours() {
            let (status, text) = gw
                .post("apn", Some("Bearer "), &body("ab12", message(&topic, "m")))
                .await;
            assert_eq!(status, 422, "{topic}");
            assert!(
                String::from_utf8_lossy(&text).contains("no Apple key"),
                "{topic}"
            );
        }
    }
    assert_eq!(up.count(), 0);
}

#[tokio::test]
async fn a_mistyped_topic_deletes_nothing() {
    let up = Fake::start(|_| Action::status(406)).await;
    let apple = FakeApple::start().await;
    let google = Google::start().await;
    for google in [None, Some(google.fake.url())] {
        let gw = start_gateway(Setup {
            upstream: up.url(),
            google,
            apns: Some(Apns {
                topic: Some("io.github.sokolcloud.rustkte"),
                ..both(&apple, &apple)
            }),
            ..Setup::default()
        })
        .await;
        for topic in ours() {
            let b = body("ab12", message(&topic, "m"));
            assert_eq!(gw.post("apn", None, &b).await.0, 422, "{topic}");
        }
    }
    assert_eq!((up.count(), apple.count()), (0, 0));
}

/// The gateway knows an own build only by the configured name: under another one it is a
/// foreign app, with all that follows (the guides say so).
#[tokio::test]
async fn an_own_build_with_a_mistyped_topic_is_relayed() {
    let up = Fake::start(|_| Action::status(406)).await;
    let apple = FakeApple::start().await;
    let mut answers = Vec::new();
    for topic in ["org.example.App", "org.example.ap", "org.example.app"] {
        let gw = start_gateway(Setup {
            upstream: up.url(),
            apns: Some(Apns {
                topic: Some(topic),
                ..both(&apple, &apple)
            }),
            ..Setup::default()
        })
        .await;
        let b = body("ab12", message("org.example.app", "m"));
        answers.push(gw.post("apn", None, &b).await.0);
    }
    assert_eq!(answers, [406, 406, 200]);
    assert_eq!((up.count(), apple.count()), (2, 1));
}

/// The list of `workspaces` stands before everything, for our app too.
#[tokio::test]
async fn a_foreign_workspace_does_not_reach_apple() {
    let up = Fake::start(|_| Action::status(200)).await;
    let apple = FakeApple::start().await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        workspaces: Some(vec!["mine".into()]),
        apns: Some(both(&apple, &apple)),
        ..Setup::default()
    })
    .await;
    let mut options = message(TOPIC, "m");
    for (id, want) in [("theirs", 401), ("mine", 200)] {
        options["uniqueId"] = json!(id);
        let b = body("ab12", options.clone());
        assert_eq!(gw.post("apn", None, &b).await.0, want);
    }
    assert_eq!(apple.count(), 1);
}

/// Every combination of (classification, upstream answer, probe outcome, send outcome):
/// 406 comes back exactly where the rule allows it.
#[tokio::test]
async fn the_406_rule_over_every_combination() {
    #[derive(Clone, Copy, Debug)]
    enum Class {
        RelayOnly,
        Apn,
        CachedNotOurs,
        CachedOurs,
        Uncached,
        /// Neither Google nor Rocket.Chat's gateway is asked.
        Paused,
    }
    let probes: Vec<(&str, Fcm)> = vec![
        ("ok", Fcm::Ok),
        ("unregistered", Fcm::Code(404, "UNREGISTERED")),
        ("mismatch", Fcm::Code(403, "SENDER_ID_MISMATCH")),
        ("invalid", Fcm::Code(400, "INVALID_ARGUMENT")),
        ("unavailable", Fcm::Code(503, "UNAVAILABLE")),
        ("unreadable", Fcm::Raw(500, b"x".to_vec())),
    ];
    let sends: Vec<(&str, Fcm)> = vec![
        ("ok", Fcm::Ok),
        ("unregistered", Fcm::Code(404, "UNREGISTERED")),
        ("mismatch", Fcm::Code(403, "SENDER_ID_MISMATCH")),
        ("invalid", Fcm::Code(400, "INVALID_ARGUMENT")),
        ("unavailable", Fcm::Code(503, "UNAVAILABLE")),
        ("401", Fcm::Raw(401, b"{}".to_vec())),
    ];
    let upstreams = [200u16, 401, 406, 422, 500, 0];
    let (up, google, gw) = setup().await;
    let relay_only = start_gateway(Setup {
        upstream: up.fake.url(),
        ..Setup::default()
    })
    .await;
    let paused = start_gateway(Setup {
        upstream: up.fake.url(),
        google: Some(google.fake.url()),
        ..Setup::default()
    })
    .await;
    paused.cache_set("silent", Known::Ours);
    google.set_send("silent", Fcm::Close);
    up.set("silent", 0);
    for _ in 0..10 {
        assert_eq!(paused.post("gcm", None, &gcm("silent")).await.0, 503);
        assert_eq!(paused.post("apn", None, &gcm("silent")).await.0, 502);
    }
    let mut checked = 0;
    let mut seen_406 = 0;
    for class in [
        Class::RelayOnly,
        Class::Apn,
        Class::CachedNotOurs,
        Class::CachedOurs,
        Class::Uncached,
        Class::Paused,
    ] {
        for (pn, probe) in &probes {
            for (sn, send) in &sends {
                for us in upstreams {
                    let t = format!("rule-{class:?}-{pn}-{sn}-{us}");
                    google.set_probe(&t, probe.clone());
                    google.set_send(&t, send.clone());
                    up.set(&t, us);
                    let (target, service) = match class {
                        Class::RelayOnly => (&relay_only, "gcm"),
                        Class::Paused => (&paused, "gcm"),
                        Class::Apn => (&gw, "apn"),
                        _ => (&gw, "gcm"),
                    };
                    match class {
                        Class::CachedNotOurs => gw.cache_set(&t, Known::NotOurs),
                        Class::CachedOurs => gw.cache_set(&t, Known::Ours),
                        _ => {}
                    }
                    let (status, _) = target.post(service, Some("Bearer "), &gcm(&t)).await;
                    let probe_ours = *pn == "ok";
                    let probe_not_ours = matches!(*pn, "unregistered" | "mismatch" | "invalid");
                    let allowed = match class {
                        Class::RelayOnly | Class::Apn | Class::CachedNotOurs => us == 406,
                        Class::CachedOurs => *sn == "unregistered",
                        Class::Uncached => {
                            (probe_ours && *sn == "unregistered") || (probe_not_ours && us == 406)
                        }
                        Class::Paused => false,
                    };
                    assert_eq!(status == 406, allowed, "{t}: got {status}");
                    // on a guess no answer ends the push either
                    let guess = match class {
                        Class::Uncached => !probe_ours && !probe_not_ours,
                        Class::Paused => true,
                        _ => false,
                    };
                    if guess {
                        assert!(![401, 422].contains(&status), "{t}: got {status}");
                    }
                    if matches!(class, Class::Paused) {
                        assert_eq!(status, 503, "{t}");
                        assert_eq!(up.count_for(&t) + google.probes_for(&t), 0, "{t}");
                    }
                    if status == 406 {
                        seen_406 += 1;
                    }
                    checked += 1;
                }
            }
        }
    }
    assert_eq!(checked, 6 * 6 * 6 * 6);
    assert!(seen_406 > 0);

    // our iPhone app: the upstream would answer 406 to each and is never asked
    let up = Fake::start(|_| Action::status(406)).await;
    let apple = FakeApple::start().await;
    let refused = FakeApple::start().await;
    refused.always(Some(Say::No(403, "InvalidProviderToken")));
    let start = async |apns| {
        start_gateway(Setup {
            upstream: up.url(),
            google: Some(google.fake.url()),
            apns,
            ..Setup::default()
        })
        .await
    };
    let working = start(Some(both(&apple, &apple))).await;
    let key_refused = start(Some(both(&refused, &refused))).await;
    let without = start(None).await;
    let mut seen_406 = 0;
    for status in [200u16, 400, 403, 404, 405, 406, 410, 413, 429, 500, 503] {
        for reason in APPLE_REASONS.into_iter().chain(["", "Unheard"]) {
            for (class, gw) in [
                ("working", &working),
                ("refused", &key_refused),
                ("none", &without),
            ] {
                let t = hex(&format!("rule-{class}-{status}-{reason}"));
                let say = if reason.is_empty() {
                    Say::Raw(status, Vec::new())
                } else {
                    Say::No(status, reason)
                };
                apple.say(&t, [say]);
                let (got, _) = gw.post("apn", None, &body(&t, message(TOPIC, "m"))).await;
                let dead = status == 410 && ["Unregistered", "ExpiredToken"].contains(&reason);
                let allowed = class == "working" && dead;
                assert_eq!(got == 406, allowed, "{class} {status} {reason}: {got}");
                seen_406 += u32::from(got == 406);
                // a refusal of the key ends with its pause, not with the next answers
                gw.clock.advance(60);
            }
        }
    }
    assert_eq!((seen_406, up.count()), (2, 0));
}

#[tokio::test]
async fn fifty_unknown_tokens_at_once_are_all_probed() {
    let (up, google, gw) = setup().await;
    let gw = Arc::new(gw);
    // the access token still to fetch: every probe waits for it at the same time
    google.set_token_mode(TokenMode::Delay(Duration::from_millis(700), 3600));
    let mut tasks = Vec::new();
    for i in 0..50 {
        let gw = gw.clone();
        tasks.push(tokio::spawn(async move {
            gw.post("gcm", None, &gcm(&format!("cold-{i}"))).await.0
        }));
    }
    for t in tasks {
        assert_eq!(t.await.expect("task"), 200);
    }
    assert_eq!(up.fake.count(), 0, "none went to Rocket.Chat's gateway");
    for i in 0..50 {
        let t = format!("cold-{i}");
        assert_eq!((google.probes_for(&t), google.sends_for(&t)), (1, 1));
    }
}

#[tokio::test]
async fn a_refusal_is_held_back_when_the_token_was_found_ours_meanwhile() {
    use rustket_push_gateway::Gateway;
    use sha2::Digest;
    let gate: Arc<std::sync::OnceLock<Arc<Gateway>>> = Arc::new(std::sync::OnceLock::new());
    let g = gate.clone();
    let up = Fake::start(move |r| {
        let token = r.json()["token"].as_str().unwrap_or("").to_string();
        let (what, status) = token.split_once('-').expect("name-status");
        // a concurrent probe of the same token finds it ours while this relay runs
        if what == "race"
            && let Some(gw) = g.get()
        {
            let hash = sha2::Sha256::digest(token.as_bytes()).into();
            gw.cache().set(hash, Known::Ours);
        }
        Action::status(status.parse().expect("status"))
    })
    .await;
    let google = Google::start().await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        google: Some(google.fake.url()),
        ..Setup::default()
    })
    .await;
    assert!(gate.set(gw.gateway.clone()).is_ok());
    for s in [406u16, 401, 422] {
        let (race, calm) = (format!("race-{s}"), format!("calm-{s}"));
        gw.cache_set(&race, Known::NotOurs);
        gw.cache_set(&calm, Known::NotOurs);
        assert_eq!(gw.post("gcm", None, &gcm(&race)).await.0, 503, "{s}");
        assert_eq!(gw.cache_get(&race), Some(Known::Ours));
        assert_eq!(gw.post("gcm", None, &gcm(&calm)).await.0, s);
    }
}

#[tokio::test]
async fn a_slow_google_does_not_hold_the_relay() {
    let up = Upstream::start().await;
    let google = Google::start().await;
    // the binary's 15 s, 7 s and 7 s, shortened: 3 s, 1 s and 1 s
    let gw = start_gateway(Setup {
        upstream: up.fake.url(),
        google: Some(google.fake.url()),
        limits: Some(Limits {
            request_deadline: Duration::from_secs(3),
            classify_budget: Duration::from_secs(1),
            relay_reserve: Duration::from_secs(1),
            outbound_margin: Duration::from_millis(100),
            ..Limits::default()
        }),
        ..Setup::default()
    })
    .await;
    // Google would answer after 8 s: the request is relayed when the budget ends
    google.set_probe("slow-google", Fcm::Delay(Duration::from_secs(8)));
    let started = std::time::Instant::now();
    assert_eq!(gw.post("gcm", None, &gcm("slow-google")).await.0, 200);
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(up.count_for("slow-google"), 1);
    assert_eq!(google.probes_for("slow-google"), 1);
    assert_eq!(gw.cache_get("slow-google"), None);
    // an upstream 406 after such a probe is 503, as for any unsure relay
    google.set_probe("slow-google-406", Fcm::Delay(Duration::from_secs(8)));
    up.set("slow-google-406", 406);
    assert_eq!(gw.post("gcm", None, &gcm("slow-google-406")).await.0, 503);
    assert_eq!(gw.cache_get("slow-google-406"), None);
    // a probe answered just after the budget is never applied later
    google.set_probe("late-google", Fcm::Delay(Duration::from_millis(1500)));
    let started = std::time::Instant::now();
    assert_eq!(gw.post("gcm", None, &gcm("late-google")).await.0, 200);
    // a window past the moment Google answers, in which nothing may be cached
    tokio::time::sleep(Duration::from_millis(2500).saturating_sub(started.elapsed())).await;
    assert_eq!(gw.cache_get("late-google"), None);
    assert_eq!(google.sends_for("late-google"), 0);
}
