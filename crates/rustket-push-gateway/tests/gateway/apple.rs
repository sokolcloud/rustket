//! Our iPhone app's pushes: to Apple, against fakes of its two hosts.

use std::sync::Arc;
use std::time::Duration;

use rustket_push_gateway::Limits;
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::fake_apple::{FakeApple, KEY_ID, SANDBOX_KEY_ID, Say, TOPIC};
use crate::support::*;

pub const SANDBOX_TOPIC: &str = "io.github.sokolcloud.rustket.sandbox";
/// `createdAt` of the moment the gateway's clock starts at.
const MADE: &str = "2027-01-15T08:00:00.000Z";

/// A device token of its own for each word.
pub fn hex(word: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(word.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn message(topic: &str, id: &str) -> Value {
    json!({
        "createdAt": MADE, "sound": "default", "title": "leo", "text": "hello",
        "userId": "u", "badge": 3, "topic": topic, "notId": 77, "gcm": {},
        "apn": {"category": "MESSAGE"},
        "payload": {"host": "http://h/", "messageId": id, "rid": "r", "type": "d",
            "notificationType": "message", "senderName": "leo",
            "sender": {"_id": "s", "username": "leo", "name": "Leo"}, "msg": "hello"}
    })
}

pub fn call(id: &str) -> Value {
    json!({
        "createdAt": MADE, "title": "leo", "text": "calls", "topic": TOPIC, "notId": 9,
        "sound": "ringtone.mp3", "badge": 0, "apn": {"category": "VIDEOCONF"},
        "payload": {"host": "http://h/", "rid": "r", "notificationType": "videoconf",
            "status": 0, "callId": id}
    })
}

pub struct Stand {
    pub up: Fake,
    pub production: FakeApple,
    pub sandbox: FakeApple,
    pub gw: Arc<Gw>,
}

impl Stand {
    pub async fn start() -> Self {
        Self::with(quick_limits(), None, 0).await
    }

    /// With an upstream that would delete each token it hears of.
    pub async fn with(limits: Limits, google: Option<String>, wall_ahead: u64) -> Self {
        let up = Fake::start(|_| Action::status(406)).await;
        let (production, sandbox) = (FakeApple::start().await, FakeApple::with_key(1).await);
        let gw = start_gateway(Setup {
            upstream: up.url(),
            google,
            limits: Some(limits),
            wall_ahead,
            apns: Some(Apns {
                production: Some(production.url()),
                sandbox: Some(sandbox.url()),
                ..Apns::default()
            }),
            ..Setup::default()
        })
        .await;
        Self {
            up,
            production,
            sandbox,
            gw: Arc::new(gw),
        }
    }

    pub async fn push(&self, token: &str, options: Value) -> u16 {
        self.gw
            .post("apn", Some("Bearer "), &body(token, options))
            .await
            .0
    }

    /// A message for this token to the production environment.
    pub async fn send(&self, token: &str) -> u16 {
        self.push(token, message(TOPIC, token)).await
    }

    /// `n` pushes at once, each for a token of its own: the tokens and the answers.
    async fn burst(&self, name: &str, n: usize) -> (Vec<String>, Vec<u16>) {
        let tokens: Vec<String> = (0..n).map(|i| hex(&format!("{name}-{i}"))).collect();
        let work: Vec<_> = tokens
            .iter()
            .map(|t| {
                let (gw, t) = (self.gw.clone(), t.clone());
                tokio::spawn(async move {
                    let b = body(&t, message(TOPIC, &t));
                    gw.post("apn", None, &b).await.0
                })
            })
            .collect();
        let mut answers = Vec::new();
        for w in work {
            answers.push(w.await.expect("push"));
        }
        (tokens, answers)
    }
}

/// Each push of a burst arrived once, after one second try at most.
fn assert_each_once(apple: &FakeApple, tokens: &[String], answers: &[u16]) {
    let bad: Vec<_> = answers.iter().filter(|a| **a != 200).collect();
    assert!(bad.is_empty(), "{bad:?}");
    let (taken, refused) = (apple.taken(), apple.refused());
    for t in tokens {
        let arrived = taken.iter().filter(|x| *x == t).count();
        let turned_away = refused.iter().filter(|p| p.ends_with(t.as_str())).count();
        assert_eq!(arrived, 1);
        assert!(turned_away <= 1, "{turned_away} refusals of one push");
    }
}

/// After a connection that ended under the burst: an answer may have been lost with it, and
/// that push came a second time, as the same notification.
fn assert_each_once_or_repeated(apple: &FakeApple, tokens: &[String], answers: &[u16]) {
    assert!(answers.iter().all(|a| *a == 200), "{answers:?}");
    let (seen, refused) = (apple.seen(), apple.refused());
    for t in tokens {
        let ids: Vec<_> = seen
            .iter()
            .filter(|s| s.token() == t)
            .map(|s| s.header("apns-collapse-id").expect("id"))
            .collect();
        let turned_away = refused.iter().filter(|p| p.ends_with(t.as_str())).count();
        assert!(!ids.is_empty());
        assert!(ids.iter().all(|i| *i == ids[0]), "{ids:?}");
        let tries = ids.len() + turned_away;
        assert!(tries <= 2, "{tries} tries of one push");
    }
}

/// How many connections carried a push.
fn carried(apple: &FakeApple) -> usize {
    let on: std::collections::BTreeSet<usize> = apple.seen().iter().map(|r| r.connection).collect();
    on.len()
}

#[tokio::test]
async fn a_push_arrives_as_agreed() {
    let s = Stand::start().await;
    let token = hex("one");
    assert_eq!(s.push(&token, message(TOPIC, "m1")).await, 200);
    let seen = s.production.seen();
    assert_eq!(seen.len(), 1);
    let r = &seen[0];
    assert_eq!(r.method, "POST");
    assert_eq!(r.path, format!("/3/device/{token}"));
    let mut names: Vec<&str> = r.headers.iter().map(|(n, _)| n.as_str()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "accept",
            "apns-collapse-id",
            "apns-expiration",
            "apns-priority",
            "apns-push-type",
            "apns-topic",
            "authorization",
            "content-length"
        ]
    );
    assert_eq!(r.header("apns-topic"), Some(TOPIC));
    assert_eq!(r.header("apns-push-type"), Some("alert"));
    assert_eq!(r.header("apns-priority"), Some("10"));
    assert_eq!(
        r.header("apns-expiration"),
        Some((START + 86_400).to_string().as_str())
    );
    assert_eq!(r.header("apns-collapse-id").map(str::len), Some(43));
    let ejson = r#"{"host":"http://h/","messageId":"m1","notificationType":"message","rid":"r","type":"d","sender":{"_id":"s","username":"leo","name":"Leo"},"senderName":"leo"}"#;
    assert_eq!(
        r.json(),
        json!({
            "aps": {"alert": {"title": "leo", "body": "hello"}, "badge": 3, "sound": "default",
                "thread-id": "77", "category": "MESSAGE", "mutable-content": 1},
            "ejson": ejson, "userId": "u", "notId": "77", "sent": "1800000000000"
        })
    );
    assert_eq!(s.up.count(), 0);
}

/// The captured pushes of a real server, with a device token's digits.
#[tokio::test]
async fn the_captured_pushes_reach_apple() {
    let s = Stand::start().await;
    for name in APN_FIXTURES {
        let mut v: Value = serde_json::from_slice(&fixture(name)).expect("json");
        let token = hex(name);
        v["token"] = json!(token);
        let (status, _) = s.gw.post("apn", None, v.to_string().as_bytes()).await;
        assert_eq!(status, 200, "{name}");
        let seen = s.production.seen_for(&token);
        assert_eq!(seen.len(), 1, "{name}");
        assert_eq!(
            seen[0].json()["aps"]["alert"]["title"],
            v["options"]["title"]
        );
    }
    assert_eq!(s.up.count(), 0);
}

#[tokio::test]
async fn sandbox_and_production_never_mix() {
    let s = Stand::start().await;
    for i in 0..3 {
        let (a, b) = (hex(&format!("p{i}")), hex(&format!("s{i}")));
        assert_eq!(s.push(&a, message(TOPIC, "m")).await, 200);
        assert_eq!(s.push(&b, message(SANDBOX_TOPIC, "m")).await, 200);
        assert_eq!(s.production.seen_for(&a).len(), 1);
        assert_eq!(s.sandbox.seen_for(&b).len(), 1);
    }
    for (apple, key) in [(&s.production, KEY_ID), (&s.sandbox, SANDBOX_KEY_ID)] {
        assert_eq!((apple.count(), apple.connections()), (3, 1));
        for r in apple.seen() {
            // the bundle id, also for a development build
            assert_eq!(r.header("apns-topic"), Some(TOPIC));
            assert_eq!(r.jwt.expect("signed with its key").0["kid"], key);
        }
    }
    // one refused key pauses its own environment only
    s.sandbox.always(Some(Say::No(403, "InvalidProviderToken")));
    assert_eq!(s.push(&hex("x"), message(SANDBOX_TOPIC, "m")).await, 503);
    assert_eq!(s.push(&hex("y"), message(SANDBOX_TOPIC, "m")).await, 503);
    assert_eq!(s.sandbox.count(), 4);
    assert_eq!(s.send(&hex("z")).await, 200);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fifty_at_once_on_a_new_connection() {
    let s = Stand::start().await;
    let (tokens, answers) = s.burst("new", 50).await;
    assert_each_once(&s.production, &tokens, &answers);
    // the gate: nobody was turned away
    assert_eq!(s.production.refused(), Vec::<String>::new());
    assert_eq!(s.production.connections(), 1);
    // a host that is slow to say how many it takes at once
    let slow = Stand::start().await;
    slow.production.slow_settings(Duration::from_millis(200));
    let (tokens, answers) = slow.burst("slow", 50).await;
    assert_each_once(&slow.production, &tokens, &answers);
    assert_eq!(slow.production.refused(), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fifty_at_once_after_a_goaway() {
    let s = Stand::start().await;
    assert_eq!(s.send(&hex("first")).await, 200);
    s.production.go_away();
    let (tokens, answers) = s.burst("goaway", 50).await;
    assert_each_once_or_repeated(&s.production, &tokens, &answers);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fifty_at_once_after_an_idle_close() {
    let s = Stand::start().await;
    assert_eq!(s.send(&hex("first")).await, 200);
    s.production.close_all();
    let (tokens, answers) = s.burst("closed", 50).await;
    assert_each_once_or_repeated(&s.production, &tokens, &answers);
    // Few connections for all of them: the closed one, the client's own new one (it may dial
    // two at once, and leave one unused), one behind the closed gate, and one more if the
    // client lost a push with the closed one.
    let carried = carried(&s.production);
    assert!(carried <= 5, "{carried}");
}

#[tokio::test]
async fn one_connection_for_many_pushes() {
    let s = Stand::start().await;
    for i in 0..20 {
        assert_eq!(s.send(&hex(&i.to_string())).await, 200);
        s.gw.clock.advance(120);
    }
    assert_eq!((s.production.count(), s.production.connections()), (20, 1));
}

#[tokio::test]
async fn a_wrong_environment_deletes_nothing() {
    let s = Stand::start().await;
    for reason in ["BadDeviceToken", "DeviceTokenNotForTopic"] {
        let t = hex(reason);
        s.production.say(&t, [Say::No(400, reason)]);
        assert_eq!(s.send(&t).await, 422);
    }
    assert_eq!(s.up.count(), 0);
    // about one token: the others go on
    assert_eq!(s.send(&hex("next")).await, 200);
}

#[tokio::test]
async fn a_dead_token_is_deleted_and_not_remembered() {
    let s = Stand::start().await;
    for reason in ["Unregistered", "ExpiredToken"] {
        let t = hex(reason);
        s.production.say(&t, [Say::No(410, reason)]);
        let (status, text) = s.gw.post("apn", None, &body(&t, message(TOPIC, "m"))).await;
        assert_eq!((status, text.as_slice()), (406, &b""[..]));
        // registered again
        assert_eq!(s.send(&t).await, 200);
    }
}

#[tokio::test]
async fn a_refused_token_is_not_asked_again() {
    let s = Stand::start().await;
    let t = hex("junk");
    s.production
        .say(&t, vec![Say::No(400, "BadDeviceToken"); 2]);
    assert_eq!(s.send(&t).await, 422);
    s.gw.clock.advance(6 * 3600 - 1);
    assert_eq!(s.send(&t).await, 422);
    assert_eq!(s.production.count(), 1);
    // the other environment may know it
    assert_eq!(s.push(&t, message(SANDBOX_TOPIC, "m")).await, 200);
    s.gw.clock.advance(1);
    assert_eq!(s.send(&t).await, 422);
    assert_eq!(s.production.count(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_so_many_refused_tokens_are_remembered() {
    let s = Stand::start().await;
    s.production.always(Some(Say::No(400, "BadDeviceToken")));
    let first = hex("junk-first");
    assert_eq!(s.send(&first).await, 422);
    let s = Arc::new(s);
    let work: Vec<_> = (0..16)
        .map(|w| {
            let s = s.clone();
            tokio::spawn(async move {
                for i in 0..256 {
                    // looked up in between, which does not make it younger
                    if i == 100 && w == 0 {
                        assert_eq!(s.send(&hex("junk-first")).await, 422);
                    }
                    assert_eq!(s.send(&hex(&format!("junk-{w}-{i}"))).await, 422);
                }
            })
        })
        .collect();
    for w in work {
        w.await.expect("worker");
    }
    assert_eq!(s.production.count(), 4097);
    // the oldest is out, one of the last is not
    assert_eq!(s.send(&hex("junk-15-255")).await, 422);
    assert_eq!(s.production.count(), 4097);
    assert_eq!(s.send(&first).await, 422);
    assert_eq!(s.production.count(), 4098);
}

#[tokio::test]
async fn a_refused_key_pauses_and_recovers() {
    for (status, reason) in [
        (403, "InvalidProviderToken"),
        (400, "TopicDisallowed"),
        (400, "BadTopic"),
        (429, "TooManyProviderTokenUpdates"),
        (403, "SomethingNew"),
    ] {
        let s = Stand::start().await;
        s.production.always(Some(Say::No(status, reason)));
        assert_eq!(s.send(&hex("a")).await, 503, "{reason}");
        s.production.always(None);
        s.gw.clock.advance(59);
        // a call too
        assert_eq!(s.push(&hex("b"), call("c")).await, 503, "{reason}");
        assert_eq!(s.send(&hex("c")).await, 503, "{reason}");
        assert_eq!(s.production.count(), 1, "{reason}");
        s.gw.clock.advance(1);
        assert_eq!(s.send(&hex("d")).await, 200, "{reason}");
        // the same JWT: one made anew for each refusal is itself refused
        let iats: Vec<u64> = s.production.seen().iter().map(|r| r.iat()).collect();
        assert_eq!(iats, [START, START], "{reason}");
    }
    // about the one push only
    let s = Stand::start().await;
    s.production.say(
        &hex("f"),
        [Say::No(403, "Forbidden"), Say::No(503, "Shutdown")],
    );
    assert_eq!(s.send(&hex("f")).await, 422);
    assert_eq!(s.send(&hex("g")).await, 200);
}

/// Push switched on for the App ID after the first refusals: the old connection never
/// hears of it.
#[tokio::test]
async fn an_app_set_right_in_the_account_is_noticed() {
    let s = Stand::start().await;
    s.production.topic_unknown_to(2);
    let mut answers = Vec::new();
    for i in 0..5 {
        answers.push(s.send(&hex(&format!("minute-{i}"))).await);
        // within the pause nobody asks, and no connection is made
        s.gw.clock.advance(30);
        let held = s.send(&hex(&format!("half-{i}"))).await;
        assert_eq!(held, answers[i]);
        s.gw.clock.advance(30);
    }
    assert_eq!(answers, [503, 503, 200, 200, 200]);
    let on: Vec<usize> = s.production.seen().iter().map(|r| r.connection).collect();
    assert_eq!(on, [1, 2, 3, 3, 3, 3, 3, 3]);
    // the same JWT all the time
    assert!(s.production.seen().iter().all(|r| r.iat() == START));
}

/// The requests at the gate when the key is refused are not sent after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_key_is_asked_about_once() {
    let s = Stand::start().await;
    s.production
        .always(Some(Say::No(403, "InvalidProviderToken")));
    let (_, answers) = s.burst("refused", 50).await;
    assert_eq!(answers, [503; 50]);
    assert_eq!(s.production.count(), 1);
}

#[tokio::test]
async fn a_second_try_only_once_and_only_for_its_reasons() {
    let s = Stand::start().await;
    assert_eq!(s.send(&hex("warm")).await, 200);
    let mut n = 0;
    let mut tries = async |answers: Vec<Say>, want: u16| {
        n += 1;
        let t = hex(&format!("try-{n}"));
        s.production.say(&t, answers);
        assert_eq!(s.send(&t).await, want, "case {n}");
        s.production.seen_for(&t).len()
    };
    // no answer: once more, and not a third time
    assert_eq!(tries(vec![Say::Reset], 200).await, 2);
    assert_eq!(tries(vec![Say::Drop], 200).await, 2);
    assert_eq!(tries(vec![Say::Reset, Say::Reset], 503).await, 2);
    assert_eq!(tries(vec![Say::Drop, Say::Drop], 503).await, 2);
    // the client's own repeats would be hidden behind ours
    assert_eq!(tries(vec![Say::Refuse], 200).await, 2);
    assert_eq!(tries(vec![Say::Refuse; 9], 503).await, 2);
    // after a status only this one
    assert_eq!(tries(vec![Say::No(400, "IdleTimeout")], 200).await, 2);
    assert_eq!(tries(vec![Say::No(400, "IdleTimeout"); 2], 503).await, 2);
    // one in all, whatever the two reasons
    assert_eq!(
        tries(vec![Say::Reset, Say::No(400, "IdleTimeout")], 503).await,
        2
    );
    for (status, reason) in [
        (429, "TooManyRequests"),
        (500, "InternalServerError"),
        (503, "ServiceUnavailable"),
        (503, "Shutdown"),
        (400, "Unheard"),
        (301, "Moved"),
        (406, "Unregistered"),
        (201, "Unregistered"),
    ] {
        assert_eq!(
            tries(vec![Say::No(status, reason)], 503).await,
            1,
            "{reason}"
        );
    }
    assert_eq!(tries(vec![Say::Raw(410, Vec::new())], 503).await, 1);
    assert_eq!(tries(vec![Say::No(400, "BadPriority")], 422).await, 1);
    assert_eq!(tries(vec![Say::No(410, "Unheard")], 422).await, 1);
    // an answer too long to be read whole
    let mut long = br#"{"reason":"Unregistered","x":""#.to_vec();
    long.extend(vec![b'x'; 5000]);
    long.extend_from_slice(b"\"}");
    assert_eq!(tries(vec![Say::Raw(410, long)], 503).await, 1);
    assert_eq!(s.up.count(), 0);
}

/// An `IdleTimeout` asks for another connection.
#[tokio::test]
async fn an_idle_timeout_leaves_the_connection() {
    let s = Stand::start().await;
    let t = hex("idle");
    s.production.say(&t, [Say::No(400, "IdleTimeout")]);
    assert_eq!(s.send(&t).await, 200);
    let on: Vec<usize> = s.production.seen().iter().map(|r| r.connection).collect();
    assert_eq!(on, [1, 2]);
}

/// A second try and the server's own repeat are the same notification on the phone.
#[tokio::test]
async fn a_retry_has_the_same_collapse_id() {
    let s = Stand::start().await;
    let test_push = json!({"createdAt": MADE, "title": "t", "text": "x", "userId": "u",
        "topic": TOPIC, "sound": "default"});
    let mut all = Vec::new();
    for (name, options) in [
        ("message", message(TOPIC, "m1")),
        ("call", call("c1")),
        ("test push", test_push),
    ] {
        let t = hex(name);
        s.production.say(&t, [Say::Reset, Say::Reset]);
        assert_eq!(s.push(&t, options.clone()).await, 503, "{name}");
        s.gw.clock.advance(5);
        assert_eq!(s.push(&t, options).await, 200, "{name}");
        let ids: Vec<String> = s
            .production
            .seen_for(&t)
            .iter()
            .map(|r| r.header("apns-collapse-id").expect("id").to_string())
            .collect();
        assert_eq!(ids.len(), 3, "{name}");
        assert!(ids.iter().all(|i| i == &ids[0]), "{name}");
        all.push(ids[0].clone());
    }
    all.dedup();
    assert_eq!(all.len(), 3);
}

/// Shorter than the binary's, and long enough for a loaded machine. No time for a second try.
fn short_deadline() -> Limits {
    Limits {
        request_deadline: Duration::from_millis(1500),
        outbound_margin: Duration::from_millis(300),
        apple_try: Duration::from_millis(1000),
        ..quick_limits()
    }
}

/// The binary's deadline, and a try that ends sooner.
fn short_try() -> Limits {
    Limits {
        apple_try: Duration::from_secs(2),
        ..quick_limits()
    }
}

/// A push without an answer is sent once more over a new connection, as the same
/// notification. The breaker counts the answer.
#[tokio::test]
async fn a_push_without_an_answer_is_sent_again() {
    let s = Stand::with(short_try(), None, 0).await;
    assert_eq!(s.send(&hex("a")).await, 200);
    for (name, options) in [("message", message(TOPIC, "m")), ("call", call("c"))] {
        let t = hex(name);
        s.production.say(&t, [Say::Silence]);
        assert_eq!(s.push(&t, options).await, 200, "{name}");
        let seen = s.production.seen_for(&t);
        assert_eq!(seen.len(), 2, "{name}");
        let id = |i: usize| seen[i].header("apns-collapse-id").expect("id");
        assert_eq!(id(0), id(1), "{name}");
        assert_eq!(seen[0].body, seen[1].body, "{name}");
        assert_eq!(seen[1].connection, seen[0].connection + 1, "{name}");
    }
    assert_eq!(carried(&s.production), 3);
}

/// One second try in all, whichever of the two had no answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn silence_counts_as_one_of_two_tries() {
    let work: Vec<_> = [
        vec![Say::Silence, Say::Silence],
        vec![Say::Silence, Say::Reset],
        vec![Say::Silence, Say::Refuse],
        vec![Say::Silence, Say::No(400, "IdleTimeout")],
        vec![Say::Reset, Say::Silence],
        vec![Say::Refuse, Say::Silence],
        vec![Say::No(400, "IdleTimeout"), Say::Silence],
    ]
    .into_iter()
    .enumerate()
    .map(|(i, answers)| {
        tokio::spawn(async move {
            let s = Stand::with(short_try(), None, 0).await;
            assert_eq!(s.send(&hex("warm")).await, 200);
            let t = hex("two");
            s.production.say(&t, answers);
            // the gateway's own answer, not an end of the client's patience
            assert_eq!(s.send(&t).await, 503, "case {i}");
            assert_eq!(s.production.seen_for(&t).len(), 2, "case {i}");
            // and Apple is asked as before
            assert_eq!(s.send(&hex("next")).await, 200, "case {i}");
        })
    })
    .collect();
    for w in work {
        w.await.expect("case");
    }
}

/// Pushes that hang on one connection leave it together, and are no failures for the
/// breaker once they have arrived.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fifty_at_once_without_an_answer() {
    let s = Stand::with(short_try(), None, 0).await;
    assert_eq!(s.send(&hex("first")).await, 200);
    for i in 0..50 {
        s.production.say(&hex(&format!("hang-{i}")), [Say::Silence]);
    }
    let started = Instant::now();
    let (tokens, answers) = s.burst("hang", 50).await;
    let tries = started.elapsed().as_secs() / 2;
    assert_each_once_or_repeated(&s.production, &tokens, &answers);
    // a client is left once in the time of a try, however many hang on it
    let carried = carried(&s.production);
    assert!(carried as u64 <= tries + 2, "{carried} in {tries}");
    assert_eq!(s.send(&hex("next")).await, 200);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hung_apple_holds_nobody_else() {
    let google = Google::start().await;
    let s = Stand::with(quick_limits(), Some(google.fake.url()), 0).await;
    let (open, gate) = watch::channel(false);
    s.production.always(Some(Say::Hold(gate)));
    let hung = {
        let gw = s.gw.clone();
        tokio::spawn(async move {
            let work: Vec<_> = (0..20)
                .map(|i| {
                    let gw = gw.clone();
                    let b = body(&hex(&format!("hung-{i}")), message(TOPIC, "m"));
                    tokio::spawn(async move { gw.post("apn", None, &b).await.0 })
                })
                .collect();
            let mut out = Vec::new();
            for w in work {
                out.push(w.await.expect("push"));
            }
            out
        })
    };
    wait_until("the first push at Apple", || s.production.count() == 1).await;
    // the other environment, the relay and Google
    assert_eq!(s.push(&hex("dev"), message(SANDBOX_TOPIC, "m")).await, 200);
    let foreign = body("ios", json!({"topic": FOREIGN_TOPIC}));
    assert_eq!(s.gw.post("apn", None, &foreign).await.0, 406);
    let gcm = body("android", json!({"title": "t", "text": "x"}));
    assert_eq!(s.gw.post("gcm", None, &gcm).await.0, 200);
    // all of it while Apple said nothing, and nobody went past the gate
    assert_eq!(s.production.count(), 1);
    open.send(true).expect("open");
    assert_eq!(hung.await.expect("hung"), [200; 20]);
}

/// A connection that a router on the way has forgotten is left also when no time is left
/// for a second try.
#[tokio::test]
async fn a_silent_connection_is_left() {
    let s = Stand::with(short_deadline(), None, 0).await;
    assert_eq!(s.send(&hex("a")).await, 200);
    let t = hex("silent");
    s.production.say(&t, [Say::Silence]);
    assert_eq!(s.send(&t).await, 503);
    assert_eq!(s.production.seen_for(&t).len(), 1);
    assert_eq!(s.send(&hex("b")).await, 200);
    let on: Vec<usize> = s.production.seen().iter().map(|r| r.connection).collect();
    assert_eq!(on, [1, 1, 2]);
}

/// The one ahead at the gate gives up after its try: the next goes ahead, and all those
/// waiting are sent within their own deadlines.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_first_push_without_an_answer_does_not_lock_the_gate() {
    let s = Arc::new(Stand::with(short_try(), None, 0).await);
    let t = hex("ahead");
    // also on its second try, should it go ahead again
    s.production.say(&t, [Say::Silence, Say::Silence]);
    let ahead = {
        let (s, t) = (s.clone(), t.clone());
        tokio::spawn(async move { s.send(&t).await })
    };
    wait_until("the first push at Apple", || s.production.count() == 1).await;
    let (tokens, answers) = s.burst("behind", 10).await;
    assert_each_once(&s.production, &tokens, &answers);
    assert_eq!(ahead.await.expect("push"), 503);
    assert_eq!(s.production.seen_for(&t).len(), 2);
}

/// A second try that goes ahead again and hangs holds the others no longer than a first.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_try_without_an_answer_does_not_lock_the_gate() {
    let s = Arc::new(Stand::with(short_try(), None, 0).await);
    let t = hex("ahead");
    s.production.say(&t, [Say::Silence, Say::Silence]);
    let ahead = {
        let (s, t) = (s.clone(), t.clone());
        tokio::spawn(async move { s.send(&t).await })
    };
    wait_until("both tries at Apple", || s.production.count() == 2).await;
    let started = Instant::now();
    assert_eq!(s.send(&hex("behind")).await, 200);
    assert!(started.elapsed() < WAIT, "{:?}", started.elapsed());
    assert_eq!(ahead.await.expect("push"), 503);
}

/// A second try behind an open gate holds nobody up: it has what is left of the deadline.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_try_on_an_open_connection_has_the_rest_of_the_time() {
    let s = Arc::new(Stand::with(short_try(), None, 0).await);
    assert_eq!(s.send(&hex("warm")).await, 200);
    let (ahead, slow) = (hex("ahead"), hex("slow"));
    let (open, gate) = watch::channel(false);
    s.production.say(&ahead, [Say::Silence]);
    s.production.say(&slow, [Say::Silence, Say::Hold(gate)]);
    let push = |t: &String| {
        let (s, t) = (s.clone(), t.clone());
        tokio::spawn(async move { s.send(&t).await })
    };
    let first = push(&ahead);
    wait_until("the first push at Apple", || s.production.count() == 2).await;
    // Its second try opens the gate before this one needs the new connection.
    tokio::time::sleep(short_try().apple_try / 2).await;
    let second = push(&slow);
    assert_eq!(first.await.expect("push"), 200);
    let tries = || s.production.seen_for(&slow).len();
    wait_until("the second try at Apple", || tries() == 2).await;
    tokio::time::sleep(short_try().apple_try * 5 / 4).await;
    open.send(true).expect("held");
    assert_eq!(second.await.expect("push"), 200);
    assert_eq!(tries(), 2);
}

/// The status shows that Apple took the signature: a body without an end holds nobody at
/// the gate for long.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_without_an_end_does_not_hold_the_gate() {
    let limits = Limits {
        request_deadline: 6 * WAIT,
        ..quick_limits()
    };
    let s = Stand::with(limits, None, 0).await;
    let t = hex("ahead");
    s.production.say(&t, [Say::Endless(410)]);
    let ahead = {
        let (gw, t) = (s.gw.clone(), t.clone());
        tokio::spawn(async move {
            let b = body(&t, message(TOPIC, "m"));
            gw.post("apn", None, &b).await.0
        })
    };
    wait_until("the first push at Apple", || s.production.count() == 1).await;
    let next = hex("behind");
    let behind = tokio::time::timeout(3 * WAIT, s.send(&next)).await;
    assert_eq!(behind.expect("held at the gate"), 200);
    // the reason was not read: nothing is deleted
    assert_eq!(ahead.await.expect("push"), 503);
}

/// Rocket.Chat cuts a text by UTF-16 units, also in the middle of an emoji.
#[tokio::test]
async fn lone_surrogates_reach_apple_as_replacement_characters() {
    let s = Stand::start().await;
    let token = hex("lone");
    let mut options = message(TOPIC, "m1");
    options["title"] = json!("#rCUT...");
    options["text"] = json!("helloCUT...");
    options["payload"]["senderName"] = json!("leoCUT");
    let lone = String::from_utf8(body(&token, options))
        .expect("text")
        .replace("CUT", "\\ud83d");
    assert_eq!(s.gw.post("apn", None, lone.as_bytes()).await.0, 200);
    let sent = s.production.seen()[0].json();
    let alert = &sent["aps"]["alert"];
    assert_eq!(alert["title"], "#r\u{fffd}...");
    assert_eq!(alert["body"], "hello\u{fffd}...");
    let ejson: Value = serde_json::from_str(sent["ejson"].as_str().expect("ejson")).expect("json");
    assert_eq!(ejson["senderName"], "leo\u{fffd}");
    assert_eq!(s.up.count(), 0);
}

#[tokio::test]
async fn a_hostile_token_makes_no_request() {
    let s = Stand::start().await;
    for t in [
        "../../3/device/ab",
        "ab/cd",
        "ab?x=1",
        "ab#c",
        "ab cd",
        "abcg",
        "%61",
        "ab\r\nx: y",
        "ａｂ",
        &"a".repeat(513),
    ] {
        assert_eq!(s.send(t).await, 422, "{} bytes", t.len());
    }
    assert_eq!((s.production.count(), s.up.count()), (0, 0));
    for t in ["a".repeat(512), "A".to_string()] {
        assert_eq!(s.send(&t).await, 200);
    }
}

#[tokio::test]
async fn nothing_to_show_sends_nothing() {
    let s = Stand::start().await;
    let mut ended = call("c");
    ended["payload"]["status"] = json!(1);
    let mut voip = call("c");
    voip["payload"]["notificationType"] = json!("voip");
    for options in [ended, voip, json!({"topic": TOPIC, "badge": 2})] {
        let (status, text) = s.gw.post("apn", None, &body(&hex("n"), options)).await;
        assert_eq!((status, text.as_slice()), (200, &b""[..]));
    }
    assert_eq!((s.production.count(), s.up.count()), (0, 0));
}

#[tokio::test]
async fn a_ringing_two_minutes_old_is_not_sent() {
    let s = Stand::start().await;
    s.gw.clock.advance(20);
    assert_eq!(s.push(&hex("n"), call("c")).await, 200);
    let seen = s.production.seen();
    // ends a minute after the call began, not after the push came
    assert_eq!(
        seen[0].header("apns-expiration"),
        Some((START + 60).to_string().as_str())
    );
    s.gw.clock.advance(100);
    assert_eq!(s.push(&hex("n"), call("c")).await, 200);
    assert_eq!((s.production.count(), s.up.count()), (1, 0));
}

#[tokio::test]
async fn a_ringing_passes_an_open_breaker() {
    let s = Stand::start().await;
    s.production.always(Some(Say::Drop));
    for i in 0..10 {
        assert_eq!(s.send(&hex(&format!("d{i}"))).await, 503);
    }
    s.production.always(None);
    let asked = s.production.count();
    assert_eq!(s.send(&hex("held")).await, 503);
    // what the other two peers take for a call is not one here
    let mut ended_name = message(TOPIC, "m");
    ended_name["payload"]["notificationType"] = json!("videoconference");
    assert_eq!(s.push(&hex("held2"), ended_name).await, 503);
    assert_eq!(s.production.count(), asked);
    assert_eq!(s.push(&hex("rings"), call("c")).await, 200);
    // it answered: all go on
    assert_eq!(s.send(&hex("on")).await, 200);
}

/// A broken answer body, a closed connection in the middle of it: no 406.
#[tokio::test]
async fn a_410_in_pieces_deletes_nothing() {
    let s = Stand::start().await;
    for (i, piece) in [
        &br#"{"reason":"Unregis"#[..],
        b"",
        b"Unregistered",
        br#"{"reason":null}"#,
    ]
    .into_iter()
    .enumerate()
    {
        let t = hex(&format!("piece-{i}"));
        s.production.say(&t, [Say::Raw(410, piece.to_vec())]);
        assert_eq!(s.send(&t).await, 503, "{i}");
    }
}

#[tokio::test]
async fn id_only_lets_no_word_reach_apple() {
    let up = Fake::start(|_| Action::status(406)).await;
    let apple = FakeApple::start().await;
    let gw = start_gateway(Setup {
        upstream: up.url(),
        apns: Some(Apns {
            production: Some(apple.url()),
            content: Some("id-only"),
            ..Apns::default()
        }),
        ..Setup::default()
    })
    .await;
    let b = body(&hex("i"), message(TOPIC, "m1"));
    assert_eq!(gw.post("apn", None, &b).await.0, 200);
    let v = apple.seen()[0].json();
    assert_eq!(v["aps"]["alert"], json!({"loc-key": "New message"}));
    assert_eq!(
        v["ejson"],
        r#"{"host":"http://h/","messageId":"m1","notificationType":"message-id-only","rid":"r"}"#
    );
    // the sandbox has no key here: refused, not relayed and not sent to production
    let dev = body(&hex("i"), message(SANDBOX_TOPIC, "m1"));
    assert_eq!(gw.post("apn", None, &dev).await.0, 422);
    assert_eq!((apple.count(), up.count()), (1, 0));
}
