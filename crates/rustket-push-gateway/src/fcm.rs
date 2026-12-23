//! The Firebase message (data only) and the `messages:send` call.

use std::sync::Arc;
use std::time::Duration;

use aws_lc_rs::rand::{SecureRandom, SystemRandom};
use serde_json::value::RawValue;
use serde_json::{Map, Value, json};
use tokio::time::Instant;

use crate::body::{FcmOptions, compact_within, payload_ids};
use crate::breaker::Breaker;
use crate::config::Content;
use crate::decision::{FailKind, SendOutcome};
use crate::limits::{
    MAX_DATA_BYTES, MAX_GOOGLE_BODY, MAX_SHORT_HOST, MAX_SHORT_MESSAGE_ID, MAX_SHORT_TITLE,
    MAX_USER_ID, RETRY_MIN_LEFT, RETRY_MIN_LEFT_UNCONNECTED, SUCCESS_BODY_TIME,
};
use crate::net::{budget, read_capped};
use crate::oauth::{AccessTokens, TokenFailure};

/// The `data` map of a message, in the order the keys were added.
pub type Data = Vec<(&'static str, String)>;

/// The data could not be made to fit even in its short form.
#[derive(Debug, PartialEq, Eq)]
pub struct TooLarge;

/// Builds the `data` map from a request's `options` (keys as Rocket.Chat's own
/// Firebase sender uses them). Lengths are tested before anything is copied.
pub fn build_data(options: &FcmOptions<'_>, content: Content) -> Result<Data, TooLarge> {
    if content == Content::Full
        && let Some(d) = full_form(options)
    {
        return Ok(d);
    }
    short_form(options)
}

struct Budget {
    data: Data,
    used: usize,
}

impl Budget {
    fn new() -> Self {
        Self {
            data: Vec::new(),
            used: 0,
        }
    }

    fn room(&self, key: &str) -> usize {
        MAX_DATA_BYTES.saturating_sub(self.used + key.len())
    }

    /// Adds the entry if it fits; `false` otherwise.
    fn add(&mut self, key: &'static str, value: &str) -> bool {
        if value.len() > self.room(key) || self.used + key.len() > MAX_DATA_BYTES {
            return false;
        }
        self.used += key.len() + value.len();
        self.data.push((key, value.to_string()));
        true
    }

    /// Adds `payload` as compact JSON, if that fits.
    fn add_payload(&mut self, key: &'static str, payload: &RawValue) -> bool {
        if self.used + key.len() > MAX_DATA_BYTES {
            return false;
        }
        match compact_within(payload, self.room(key)) {
            Some(s) => {
                self.used += key.len() + s.len();
                self.data.push((key, s));
                true
            }
            None => false,
        }
    }
}

/// The optional keys after `title` and `message`, in table order. `userId` comes
/// first: the app needs it to tell which account a push is for, so in the short form
/// it is the last key to go.
fn tail_entries<'o>(o: &'o FcmOptions<'_>) -> [(&'static str, Option<&'o str>); 6] {
    [
        (
            "userId",
            o.user_id.as_deref().filter(|u| u.len() <= MAX_USER_ID),
        ),
        ("image", o.image.as_deref()),
        ("style", o.style.as_deref()),
        ("msgcnt", o.badge.as_deref()),
        ("soundname", o.sound.as_deref()),
        ("notId", o.not_id.as_deref()),
    ]
}

fn full_form(o: &FcmOptions<'_>) -> Option<Data> {
    let mut b = Budget::new();
    if let Some(p) = o.payload
        && !b.add_payload("ejson", p)
    {
        return None;
    }
    if let Some(t) = &o.title
        && !b.add("title", t)
    {
        return None;
    }
    if let Some(t) = &o.text
        && !b.add("message", t)
    {
        return None;
    }
    for (k, v) in tail_entries(o) {
        if let Some(v) = v
            && !b.add(k, v)
        {
            return None;
        }
    }
    Some(b.data)
}

fn short_form(o: &FcmOptions<'_>) -> Result<Data, TooLarge> {
    let mut b = Budget::new();
    match o.payload {
        Some(p) => {
            let (host, message_id) = payload_ids(p);
            let mut e = Map::new();
            if let Some(h) = host.filter(|h| h.len() <= MAX_SHORT_HOST) {
                e.insert("host".into(), Value::String(h));
            }
            if let Some(m) = message_id.filter(|m| m.len() <= MAX_SHORT_MESSAGE_ID) {
                e.insert("messageId".into(), Value::String(m));
            }
            e.insert(
                "notificationType".into(),
                Value::String("message-id-only".into()),
            );
            if !b.add("ejson", &Value::Object(e).to_string()) {
                return Err(TooLarge);
            }
            for (k, v) in tail_entries(o) {
                if let Some(v) = v {
                    b.add(k, v);
                }
            }
        }
        None => {
            // A test push: only its title, cut.
            if let Some(t) = &o.title {
                b.add("title", cut(t, MAX_SHORT_TITLE));
            }
        }
    }
    Ok(b.data)
}

/// `s` cut to at most `max` bytes at a character boundary.
pub fn cut(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// The JSON body of a real send.
pub fn message_body(token: &str, data: &Data) -> Vec<u8> {
    let data: Map<String, Value> = data
        .iter()
        .map(|(k, v)| ((*k).to_string(), Value::String(v.clone())))
        .collect();
    json!({"message": {"token": token, "data": data, "android": {"priority": "HIGH"}}})
        .to_string()
        .into_bytes()
}

/// The JSON body of a probe: a constant message, nothing of the notification.
pub fn probe_body(token: &str) -> Vec<u8> {
    json!({"validate_only": true, "message": {"token": token, "data": {"probe": "1"}}})
        .to_string()
        .into_bytes()
}

/// The `@type` of the `error.details` entry that carries Firebase's error code.
pub const FCM_ERROR_TYPE: &str = "type.googleapis.com/google.firebase.fcm.v1.FcmError";

/// Classifies a `messages:send` answer by the `FcmError` code in `error.details`.
pub fn classify(status: u16, body: &[u8]) -> SendOutcome {
    if (200..300).contains(&status) {
        return SendOutcome::Sent;
    }
    let code = serde_json::from_slice::<Value>(body).ok().and_then(|v| {
        v.get("error")?
            .get("details")?
            .as_array()?
            .iter()
            .find(|d| {
                d.get("@type").and_then(|t| t.as_str()) == Some(FCM_ERROR_TYPE)
                    && d.get("errorCode").is_some_and(|c| c.is_string())
            })
            .and_then(|d| d.get("errorCode")?.as_str().map(str::to_string))
    });
    match code.as_deref() {
        Some("UNREGISTERED") => SendOutcome::Unregistered,
        Some("SENDER_ID_MISMATCH") => SendOutcome::SenderIdMismatch,
        Some("INVALID_ARGUMENT") => SendOutcome::InvalidArgument,
        Some("QUOTA_EXCEEDED") => SendOutcome::Failed(FailKind::QuotaExceeded),
        Some("UNAVAILABLE") => SendOutcome::Failed(FailKind::Unavailable),
        Some("INTERNAL") => SendOutcome::Failed(FailKind::Internal),
        Some("THIRD_PARTY_AUTH_ERROR") => SendOutcome::Failed(FailKind::ThirdPartyAuth),
        Some(_) => SendOutcome::Failed(FailKind::OtherCode),
        None => match status {
            401 => SendOutcome::Failed(FailKind::Unauthorized),
            403 => SendOutcome::Failed(FailKind::Forbidden),
            _ if serde_json::from_slice::<Value>(body).is_err() => {
                SendOutcome::Failed(FailKind::Unreadable)
            }
            _ => SendOutcome::Failed(FailKind::OtherCode),
        },
    }
}

/// Our Firebase project.
pub struct Firebase {
    http: reqwest::Client,
    send_url: String,
    tokens: Arc<AccessTokens>,
    breaker: Arc<Breaker>,
    retry_wait: (Duration, Duration),
    pub content: Content,
}

/// How an attempt at a call went, for the breaker; of two attempts the later in this
/// order counts.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Heard {
    /// Nothing was asked: it says nothing about Google.
    NotAsked,
    /// No connection was made, so nothing was sent.
    Unconnected,
    Silence,
    Answer,
}

/// When a failed call is worth a second try.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Again {
    /// With a new access token.
    AtOnce,
    AfterAWait,
}

/// Failures that may pass by themselves. Not a used-up quota, and not a call that got
/// no answer in time: it has used its time, and Google may have taken the message.
fn again(outcome: SendOutcome) -> Option<Again> {
    match outcome {
        SendOutcome::Failed(FailKind::Unauthorized) => Some(Again::AtOnce),
        SendOutcome::Failed(FailKind::Network | FailKind::Unavailable | FailKind::Internal) => {
            Some(Again::AfterAWait)
        }
        _ => None,
    }
}

/// A random time between the two, so that a burst does not come back as one.
fn spread((from, to): (Duration, Duration)) -> Duration {
    let mut b = [0u8; 2];
    // Without randomness the longer wait.
    let part = match SystemRandom::new().fill(&mut b) {
        Ok(()) => u32::from(u16::from_be_bytes(b)),
        Err(_) => u32::from(u16::MAX),
    };
    from + to.saturating_sub(from) * part / u32::from(u16::MAX)
}

impl Firebase {
    pub fn new(
        http: reqwest::Client,
        api_base: &str,
        project_id: &str,
        tokens: Arc<AccessTokens>,
        breaker: Arc<Breaker>,
        retry_wait: (Duration, Duration),
        content: Content,
    ) -> Self {
        Self {
            http,
            send_url: format!("{api_base}/v1/projects/{project_id}/messages:send"),
            tokens,
            breaker,
            retry_wait,
            content,
        }
    }

    /// Fetches the access token ahead of the first push.
    pub async fn fetch_access_token(&self, deadline: Instant, margin: Duration) -> bool {
        self.tokens.get_ahead(deadline, margin).await.is_ok()
    }

    /// `urgent`: asked even while the breaker is open (also for `send`).
    pub async fn probe(
        &self,
        token: &str,
        urgent: bool,
        deadline: Instant,
        margin: Duration,
    ) -> SendOutcome {
        self.post(probe_body(token), urgent, deadline, margin).await
    }

    pub async fn send(
        &self,
        token: &str,
        data: &Data,
        urgent: bool,
        deadline: Instant,
        margin: Duration,
    ) -> SendOutcome {
        self.post(message_body(token, data), urgent, deadline, margin)
            .await
    }

    /// One call, made once more when it failed in passing and there is time.
    async fn post(
        &self,
        body: Vec<u8>,
        urgent: bool,
        deadline: Instant,
        margin: Duration,
    ) -> SendOutcome {
        let Some(pass) = self.breaker.enter(urgent) else {
            return SendOutcome::Failed(FailKind::Paused);
        };
        let (mut outcome, mut heard) = self.attempt(body.clone(), deadline, margin).await;
        let min_left = if heard == Heard::Unconnected {
            RETRY_MIN_LEFT_UNCONNECTED
        } else {
            RETRY_MIN_LEFT
        };
        if let Some(how) = again(outcome)
            && deadline.saturating_duration_since(Instant::now()) >= min_left
        {
            if how == Again::AfterAWait {
                tokio::time::sleep(spread(self.retry_wait)).await;
            }
            let second = self.attempt(body, deadline, margin).await;
            outcome = second.0;
            heard = heard.max(second.1);
        }
        match heard {
            Heard::Answer => pass.answered(),
            Heard::Unconnected | Heard::Silence => pass.failed(),
            Heard::NotAsked => drop(pass),
        }
        outcome
    }

    async fn attempt(
        &self,
        body: Vec<u8>,
        deadline: Instant,
        margin: Duration,
    ) -> (SendOutcome, Heard) {
        let failed = |kind, heard| (SendOutcome::Failed(kind), heard);
        let access = match self.tokens.get(deadline, margin).await {
            Ok(a) => a,
            Err(TokenFailure::Deadline) => return failed(FailKind::Timeout, Heard::Silence),
            Err(TokenFailure::Timeout) => return failed(FailKind::NoAccessToken, Heard::Silence),
            // A refresh that failed at once holds nobody up and has its own pause.
            Err(_) => return failed(FailKind::NoAccessToken, Heard::NotAsked),
        };
        let Some(time) = budget(deadline, margin) else {
            return failed(FailKind::Timeout, Heard::NotAsked);
        };
        let mut auth = String::with_capacity(7 + access.len());
        auth.push_str("Bearer ");
        auth.push_str(&access);
        let sent = self
            .http
            .post(&self.send_url)
            .timeout(time)
            .header("authorization", auth)
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await;
        let mut resp = match sent {
            Ok(r) => r,
            // A connect timeout counts as a failed connection, which is tried again.
            Err(e) if e.is_timeout() && !e.is_connect() => {
                return failed(FailKind::Timeout, Heard::Silence);
            }
            Err(e) if e.is_connect() => return failed(FailKind::Network, Heard::Unconnected),
            Err(_) => return failed(FailKind::Network, Heard::Silence),
        };
        let status = resp.status().as_u16();
        if status == 401 {
            self.tokens.drop_token(&access);
        }
        if (200..300).contains(&status) {
            // Read to its end: a connection with an unread answer is not used again.
            let _ =
                tokio::time::timeout(SUCCESS_BODY_TIME, read_capped(&mut resp, MAX_GOOGLE_BODY))
                    .await;
            return (SendOutcome::Sent, Heard::Answer);
        }
        match read_capped(&mut resp, MAX_GOOGLE_BODY).await {
            Ok((body, _)) => (classify(status, &body), Heard::Answer),
            Err(e) if e.is_timeout() => failed(FailKind::Timeout, Heard::Silence),
            Err(_) => failed(FailKind::Network, Heard::Silence),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(v: Value) -> Value {
        v
    }

    /// `build_data` over `options` given as JSON.
    fn data(options: Value, content: Content) -> Result<Data, TooLarge> {
        let body = json!({"token": "t", "options": options}).to_string();
        let o = crate::body::parse_fcm_options(body.as_bytes()).expect("options");
        build_data(&o, content)
    }

    fn size(d: &Data) -> usize {
        d.iter().map(|(k, v)| k.len() + v.len()).sum()
    }

    #[test]
    fn classify_by_fcm_error_code() {
        let err = |http: u16, code: &str| {
            let b = json!({"error": {"code": http, "status": "X", "message": "m",
                "details": [{"@type": "type.googleapis.com/google.rpc.BadRequest"},
                            {"@type": "type.googleapis.com/google.firebase.fcm.v1.FcmError", "errorCode": code}]}});
            classify(http, b.to_string().as_bytes())
        };
        assert_eq!(err(404, "UNREGISTERED"), SendOutcome::Unregistered);
        assert_eq!(
            err(403, "SENDER_ID_MISMATCH"),
            SendOutcome::SenderIdMismatch
        );
        assert_eq!(err(400, "INVALID_ARGUMENT"), SendOutcome::InvalidArgument);
        assert_eq!(
            err(429, "QUOTA_EXCEEDED"),
            SendOutcome::Failed(FailKind::QuotaExceeded)
        );
        assert_eq!(
            err(503, "UNAVAILABLE"),
            SendOutcome::Failed(FailKind::Unavailable)
        );
        assert_eq!(
            err(500, "INTERNAL"),
            SendOutcome::Failed(FailKind::Internal)
        );
        assert_eq!(
            err(401, "THIRD_PARTY_AUTH_ERROR"),
            SendOutcome::Failed(FailKind::ThirdPartyAuth)
        );
        assert_eq!(
            err(400, "SOMETHING_NEW"),
            SendOutcome::Failed(FailKind::OtherCode)
        );
        assert_eq!(classify(200, b""), SendOutcome::Sent);
        assert_eq!(
            classify(401, b"{}"),
            SendOutcome::Failed(FailKind::Unauthorized)
        );
        assert_eq!(
            classify(403, b"nope"),
            SendOutcome::Failed(FailKind::Forbidden)
        );
        assert_eq!(
            classify(500, b"<html>"),
            SendOutcome::Failed(FailKind::Unreadable)
        );
        // two FcmError details: the first counts
        let two = json!({"error": {"details": [
            {"@type": FCM_ERROR_TYPE, "errorCode": "QUOTA_EXCEEDED"},
            {"@type": FCM_ERROR_TYPE, "errorCode": "UNREGISTERED"}]}});
        assert_eq!(
            classify(404, two.to_string().as_bytes()),
            SendOutcome::Failed(FailKind::QuotaExceeded)
        );
        // a type that only ends like FcmError does not count
        let other = json!({"error": {"details": [
            {"@type": "x.NotAnFcmError", "errorCode": "UNREGISTERED"}]}});
        assert_eq!(
            classify(404, other.to_string().as_bytes()),
            SendOutcome::Failed(FailKind::OtherCode)
        );
        // error.status alone is not a code
        let b = json!({"error": {"status": "NOT_FOUND"}}).to_string();
        assert_eq!(
            classify(404, b.as_bytes()),
            SendOutcome::Failed(FailKind::OtherCode)
        );
    }

    #[test]
    fn what_is_tried_again() {
        let at_once = [FailKind::Unauthorized];
        let later = [FailKind::Network, FailKind::Unavailable, FailKind::Internal];
        for k in [
            FailKind::QuotaExceeded,
            FailKind::Unavailable,
            FailKind::Internal,
            FailKind::ThirdPartyAuth,
            FailKind::Unauthorized,
            FailKind::Forbidden,
            FailKind::OtherCode,
            FailKind::Unreadable,
            FailKind::Network,
            FailKind::Timeout,
            FailKind::NoAccessToken,
            FailKind::TooLarge,
            FailKind::Paused,
        ] {
            let want = if at_once.contains(&k) {
                Some(Again::AtOnce)
            } else if later.contains(&k) {
                Some(Again::AfterAWait)
            } else {
                None
            };
            assert_eq!(again(SendOutcome::Failed(k)), want, "{k:?}");
        }
        for o in [
            SendOutcome::Sent,
            SendOutcome::Unregistered,
            SendOutcome::SenderIdMismatch,
            SendOutcome::InvalidArgument,
        ] {
            assert_eq!(again(o), None);
        }
    }

    #[test]
    fn the_wait_stays_in_its_range() {
        let (a, b) = crate::limits::RETRY_WAIT;
        for _ in 0..200 {
            let w = spread((a, b));
            assert!(w >= a && w <= b, "{w:?}");
        }
        assert_eq!(spread((a, a)), a);
    }

    #[test]
    fn wrong_types_are_skipped() {
        let o = opts(json!({
            "title": 5, "text": ["x"], "payload": "str", "badge": "3", "sound": "",
            "notId": 0, "gcm": {"image": 1, "style": null}
        }));
        assert_eq!(data(o.clone(), Content::Full), Ok(vec![]));
        let o = opts(json!({"badge": 2.0, "notId": -7, "gcm": "x"}));
        assert_eq!(
            data(o.clone(), Content::Full),
            Ok(vec![
                ("msgcnt", "2".to_string()),
                ("notId", "-7".to_string())
            ])
        );
        let o = opts(json!({"badge": 1.5}));
        assert_eq!(data(o.clone(), Content::Full), Ok(vec![]));
    }

    #[test]
    fn the_user_id_is_passed_on_first_of_the_optional_keys() {
        let o = opts(json!({"userId": "u1", "badge": 2, "notId": 7, "title": "t"}));
        assert_eq!(
            data(o, Content::Full),
            Ok(vec![
                ("title", "t".to_string()),
                ("userId", "u1".to_string()),
                ("msgcnt", "2".to_string()),
                ("notId", "7".to_string())
            ])
        );
        // not a string, empty, or over the limit: left out, never cut
        for bad in [json!(5), json!(""), json!(null), json!(["u"])] {
            assert_eq!(
                data(opts(json!({"userId": bad})), Content::Full),
                Ok(vec![])
            );
        }
        let at = "u".repeat(MAX_USER_ID);
        assert_eq!(
            data(opts(json!({"userId": at})), Content::Full),
            Ok(vec![("userId", at.clone())])
        );
        let past = "u".repeat(MAX_USER_ID + 1);
        assert_eq!(
            data(opts(json!({"userId": past})), Content::Full),
            Ok(vec![])
        );
        // the short form keeps it
        let o = opts(json!({"userId": "u1", "payload": {"host": "h/", "messageId": "m1"}}));
        let d = data(o, Content::IdOnly).expect("fits");
        assert_eq!(d[0].0, "ejson");
        assert_eq!(d[1], ("userId", "u1".to_string()));
    }

    #[test]
    fn nulls_inside_payload_stay() {
        let o = opts(json!({"payload": {"name": null, "tmid": null}}));
        let d = data(o.clone(), Content::Full).expect("fits");
        assert_eq!(
            d,
            vec![("ejson", "{\"name\":null,\"tmid\":null}".to_string())]
        );
    }

    #[test]
    fn size_limit_boundary() {
        // "message" (7) + text: exactly at the limit stays full; one over goes short.
        let at = "a".repeat(MAX_DATA_BYTES - 7);
        let o = opts(json!({"text": at, "payload": {}}));
        // ejson "{}" adds 5+2 bytes: make room for it
        let at = "a".repeat(MAX_DATA_BYTES - 7 - 7);
        let o2 = opts(json!({"text": at, "payload": {}}));
        let d = data(o2.clone(), Content::Full).expect("fits");
        assert_eq!(size(&d), MAX_DATA_BYTES);
        assert!(d.iter().any(|(k, _)| *k == "message"));
        let d = data(o.clone(), Content::Full).expect("short");
        assert!(d.iter().all(|(k, _)| *k != "message"));
        assert_eq!(
            d,
            vec![(
                "ejson",
                "{\"notificationType\":\"message-id-only\"}".to_string()
            )]
        );
    }

    #[test]
    fn short_form_for_huge_text_and_payload() {
        let big = "x".repeat(200 * 1024);
        let o = opts(json!({
            "title": "t", "text": big, "badge": 3, "sound": "default", "notId": 9,
            "gcm": {"image": "i", "style": "inbox"},
            "payload": {"host": "h/", "messageId": "m1", "rid": "r", "sender": {"name": big}}
        }));
        let want = vec![
            (
                "ejson",
                "{\"host\":\"h/\",\"messageId\":\"m1\",\"notificationType\":\"message-id-only\"}"
                    .to_string(),
            ),
            ("image", "i".to_string()),
            ("style", "inbox".to_string()),
            ("msgcnt", "3".to_string()),
            ("soundname", "default".to_string()),
            ("notId", "9".to_string()),
        ];
        assert_eq!(data(o.clone(), Content::Full), Ok(want.clone()));
        assert_eq!(data(o.clone(), Content::IdOnly), Ok(want));
        // host and messageId over their limits are left out; a long image does not fit
        let o = opts(json!({
            "payload": {"host": "h".repeat(MAX_SHORT_HOST + 1), "messageId": "m".repeat(129)},
            "gcm": {"image": "i".repeat(3050)}, "sound": "s"
        }));
        let d = data(o.clone(), Content::IdOnly).expect("short");
        assert_eq!(
            d,
            vec![
                (
                    "ejson",
                    "{\"notificationType\":\"message-id-only\"}".to_string()
                ),
                ("soundname", "s".to_string())
            ]
        );
        let o = opts(
            json!({"payload": {"host": "h".repeat(MAX_SHORT_HOST), "messageId": "m".repeat(128)}}),
        );
        let d = data(o.clone(), Content::IdOnly).expect("short");
        assert!(d[0].1.contains(&"h".repeat(MAX_SHORT_HOST)) && d[0].1.contains(&"m".repeat(128)));
    }

    #[test]
    fn test_push_short_form_is_the_cut_title() {
        let title = format!("{}é", "a".repeat(255));
        let o = opts(json!({"title": title, "text": "x".repeat(5000)}));
        let d = data(o.clone(), Content::Full).expect("short");
        assert_eq!(d, vec![("title", "a".repeat(255))]);
        let o = opts(json!({"title": "@user", "text": "This is a push test message"}));
        assert_eq!(
            data(o.clone(), Content::IdOnly),
            Ok(vec![("title", "@user".to_string())])
        );
    }

    #[test]
    fn cut_respects_char_boundaries() {
        assert_eq!(cut("abc", 5), "abc");
        assert_eq!(cut("aé", 2), "a");
        assert_eq!(cut("aé", 3), "aé");
    }

    #[test]
    fn bodies() {
        let p: Value = serde_json::from_slice(&probe_body("tok")).expect("json");
        assert_eq!(
            p,
            json!({"validate_only": true, "message": {"token": "tok", "data": {"probe": "1"}}})
        );
        let m: Value = serde_json::from_slice(&message_body("tok", &vec![("title", "t".into())]))
            .expect("json");
        assert_eq!(
            m,
            json!({"message": {"token": "tok", "data": {"title": "t"}, "android": {"priority": "HIGH"}}})
        );
        assert!(m["message"].get("notification").is_none());
    }
}
