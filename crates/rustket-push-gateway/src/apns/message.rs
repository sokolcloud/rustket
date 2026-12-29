//! What Apple receives of a push: the payload, how long it is kept, and the id that makes
//! two sendings of one push one notification.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};

use crate::body::{LenientStr, PushOptions};
use crate::config::Content;
use crate::fcm::cut;
use crate::limits::{
    APPLE_EXPIRY_SECS, MAX_APPLE_PAYLOAD, MAX_APPLE_TEXT, MAX_APPLE_TITLE, MAX_USER_ID,
    RINGING_SECS,
};

/// The sentences of the app's string tables, in English, where the server gives no text.
const NEW_MESSAGE: &str = "New message";
const ENCRYPTED_MESSAGE: &str = "Encrypted message";
const ID_ONLY: &str = "message-id-only";

/// One push for Apple. No `Debug`: it holds the notification.
pub struct Push {
    pub payload: Vec<u8>,
    pub collapse_id: String,
    /// Unix seconds.
    pub expiration: u64,
}

pub enum Built {
    Push(Push),
    /// The end of a call, or a push without a word and without a message.
    NothingToShow,
    /// A ringing that is no longer true.
    TooLate,
    /// Over Apple's limit even in the short form.
    TooLarge,
}

/// The members of `options.payload` that are looked at. All others stay here: what the
/// server invents tomorrow does not reach Apple by itself. No `Debug`.
#[derive(Default, Deserialize)]
struct Payload<'a> {
    #[serde(default)]
    host: LenientStr,
    #[serde(default, rename = "messageId")]
    message_id: LenientStr,
    #[serde(default, rename = "notificationType")]
    notification_type: LenientStr,
    #[serde(default)]
    rid: LenientStr,
    #[serde(default)]
    tmid: LenientStr,
    #[serde(default, rename = "type")]
    room_type: LenientStr,
    #[serde(default)]
    name: LenientStr,
    #[serde(default, rename = "messageType")]
    message_type: LenientStr,
    #[serde(default, borrow)]
    sender: Option<&'a RawValue>,
    #[serde(default, rename = "senderName")]
    sender_name: LenientStr,
    #[serde(default, borrow)]
    status: Option<&'a RawValue>,
    #[serde(default, rename = "callId")]
    call_id: LenientStr,
}

#[derive(Default, Deserialize)]
struct RawSender {
    #[serde(default, rename = "_id")]
    id: LenientStr,
    #[serde(default)]
    username: LenientStr,
    #[serde(default)]
    name: LenientStr,
}

impl<'a> Payload<'a> {
    fn of(options: &PushOptions<'a>) -> Option<Self> {
        let raw = options.payload?;
        Some(serde_json::from_str(raw.get()).unwrap_or_default())
    }

    fn kind(&self) -> &str {
        self.notification_type.0.as_deref().unwrap_or("")
    }

    fn status(&self) -> Option<i64> {
        serde_json::from_str(self.status?.get()).ok()
    }
}

/// Whether the push makes a phone ring: a video conference that has just begun. Rocket.Chat
/// repeats it after a minute at the earliest, when it is no longer worth sending.
pub fn rings(options: &PushOptions<'_>) -> bool {
    Payload::of(options).is_some_and(|p| is_ringing(&p))
}

fn is_ringing(p: &Payload<'_>) -> bool {
    p.kind() == "videoconf" && p.status() == Some(0)
}

#[derive(Serialize)]
struct Body<'a> {
    aps: Aps<'a>,
    /// A string, as Rocket.Chat's own sender writes it.
    #[serde(skip_serializing_if = "Option::is_none")]
    ejson: Option<String>,
    #[serde(rename = "userId", skip_serializing_if = "Option::is_none")]
    user_id: Option<&'a str>,
    #[serde(rename = "notId", skip_serializing_if = "Option::is_none")]
    not_id: Option<&'a str>,
    /// `createdAt` in milliseconds since 1970, by the server's clock. A string, as the
    /// members beside it, so that no phone's number type rounds or rewrites it.
    #[serde(skip_serializing_if = "Option::is_none")]
    sent: Option<String>,
}

#[derive(Serialize)]
struct Aps<'a> {
    alert: Alert<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    badge: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sound: Option<&'static str>,
    #[serde(rename = "thread-id", skip_serializing_if = "Option::is_none")]
    thread_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    category: Option<&'static str>,
    #[serde(rename = "mutable-content")]
    mutable_content: u8,
}

#[derive(Clone, Copy, Default, Serialize)]
struct Alert<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    subtitle: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<&'a str>,
    /// The key is the English sentence itself: an app without it in its tables shows it.
    #[serde(rename = "loc-key", skip_serializing_if = "Option::is_none")]
    loc_key: Option<&'static str>,
}

impl Alert<'_> {
    fn sentence(key: &'static str) -> Self {
        Self {
            loc_key: Some(key),
            ..Self::default()
        }
    }

    fn short(self) -> Self {
        Self {
            title: self.title.map(|t| cut(t, MAX_APPLE_TITLE)),
            subtitle: self.subtitle.map(|t| cut(t, MAX_APPLE_TITLE)),
            body: self.body.map(|t| cut(t, MAX_APPLE_TEXT)),
            loc_key: self.loc_key,
        }
    }
}

/// What the app reads to open the room.
#[derive(Default, Serialize)]
struct Note<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    host: Option<&'a str>,
    #[serde(rename = "messageId", skip_serializing_if = "Option::is_none")]
    message_id: Option<&'a str>,
    #[serde(rename = "notificationType", skip_serializing_if = "Option::is_none")]
    notification_type: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rid: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tmid: Option<&'a str>,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    room_type: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
    #[serde(rename = "messageType", skip_serializing_if = "Option::is_none")]
    message_type: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sender: Option<Sender<'a>>,
    #[serde(rename = "senderName", skip_serializing_if = "Option::is_none")]
    sender_name: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<i64>,
    #[serde(rename = "callId", skip_serializing_if = "Option::is_none")]
    call_id: Option<&'a str>,
}

#[derive(Serialize)]
struct Sender<'a> {
    #[serde(rename = "_id", skip_serializing_if = "Option::is_none")]
    id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    username: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
}

/// Builds the push from a request's `options` at the wall-clock time `now`.
pub fn build(options: &PushOptions<'_>, content: Content, now: u64) -> Built {
    let payload = Payload::of(options);
    let kind = payload.as_ref().map_or("", Payload::kind);
    let title = options.title.as_deref();
    let text = options.text.as_deref();
    let ringing = payload.as_ref().is_some_and(is_ringing);
    if kind == "voip" || (kind == "videoconf" && !ringing) {
        return Built::NothingToShow;
    }
    let room_message = kind == "message" || kind == ID_ONLY;
    if !room_message && title.is_none() && text.is_none() {
        return Built::NothingToShow;
    }
    let made = options.created_at.as_deref().and_then(unix_millis);
    let expiration = if ringing {
        match made.map(|m| m / 1000).filter(|m| *m <= now) {
            Some(m) if now - m >= RINGING_SECS => return Built::TooLate,
            Some(m) => m + RINGING_SECS,
            None => now + RINGING_SECS,
        }
    } else {
        let keep = options.expiration_seconds.unwrap_or(APPLE_EXPIRY_SECS);
        now + keep.min(APPLE_EXPIRY_SECS)
    };

    let id_only = content == Content::IdOnly;
    let alert = match &payload {
        None if id_only => match title {
            Some(t) => Alert {
                title: Some(cut(t, MAX_APPLE_TITLE)),
                ..Alert::default()
            },
            None => Alert::sentence(NEW_MESSAGE),
        },
        // The server's own "only the id": its text is a fixed sentence.
        Some(_) if id_only && kind == ID_ONLY && text.is_some() => Alert {
            body: text,
            ..Alert::default()
        },
        Some(_) if id_only => Alert::sentence(NEW_MESSAGE),
        Some(p) if room_message => message_alert(title, text, p),
        _ => Alert {
            title,
            body: text,
            ..Alert::default()
        },
    };
    let sender: Option<RawSender> = payload
        .as_ref()
        .and_then(|p| serde_json::from_str(p.sender?.get()).ok());
    let note = payload.as_ref().map(|p| {
        if id_only {
            Note {
                host: p.host.0.as_deref(),
                message_id: p.message_id.0.as_deref(),
                notification_type: Some(ID_ONLY),
                rid: p.rid.0.as_deref(),
                tmid: p.tmid.0.as_deref(),
                ..Note::default()
            }
        } else {
            full_note(p, sender.as_ref())
        }
    });
    let sent = made.filter(|m| *m > 0).map(|m| m.to_string());
    let mut frame = Body {
        aps: Aps {
            alert,
            badge: options.badge.as_deref().and_then(|b| b.parse().ok()),
            sound: options.sound.as_ref().map(|_| "default"),
            thread_id: options.not_id.as_deref(),
            category: match options.category.as_deref() {
                Some("MESSAGE") => Some("MESSAGE"),
                Some("MESSAGE_NOREPLY") => Some("MESSAGE_NOREPLY"),
                _ => None,
            },
            mutable_content: 1,
        },
        ejson: note.as_ref().map(json),
        user_id: options
            .user_id
            .as_deref()
            .filter(|u| u.len() <= MAX_USER_ID),
        not_id: options.not_id.as_deref(),
        sent: sent.clone(),
    };
    let mut bytes = fitting(&mut frame);
    if bytes.len() > MAX_APPLE_PAYLOAD && !id_only {
        let short = payload.as_ref().map(|p| {
            json(&Note {
                host: p.host.0.as_deref(),
                message_id: p.message_id.0.as_deref(),
                notification_type: p.notification_type.0.as_deref(),
                rid: p.rid.0.as_deref(),
                tmid: p.tmid.0.as_deref(),
                room_type: p.room_type.0.as_deref(),
                ..Note::default()
            })
        });
        frame.aps.alert = alert.short();
        frame.ejson = short;
        frame.sent = sent;
        bytes = fitting(&mut frame);
    }
    if bytes.len() > MAX_APPLE_PAYLOAD {
        return Built::TooLarge;
    }
    Built::Push(Push {
        payload: bytes.into_bytes(),
        collapse_id: collapse_id(options, payload.as_ref()),
        expiration,
    })
}

/// The alert of a room message. Without words from the server (an encrypted message, a
/// file that is no picture) the app's own sentence stands in their place.
fn message_alert<'a>(
    title: Option<&'a str>,
    text: Option<&'a str>,
    p: &'a Payload<'_>,
) -> Alert<'a> {
    let text = text.filter(|t| !t.trim().is_empty());
    let sender = p.sender_name.0.as_deref();
    // In a group the server writes `<name>: <text>`.
    let name = text.and_then(|t| t.trim_end().strip_suffix(':'));
    let only_name = name.is_some() && name == sender;
    if text.is_some() && !only_name {
        return Alert {
            title,
            body: text,
            ..Alert::default()
        };
    }
    Alert {
        title,
        subtitle: sender.filter(|_| only_name),
        body: None,
        loc_key: Some(if p.message_type.0.as_deref() == Some("e2e") {
            ENCRYPTED_MESSAGE
        } else {
            NEW_MESSAGE
        }),
    }
}

fn full_note<'a>(p: &'a Payload<'_>, sender: Option<&'a RawSender>) -> Note<'a> {
    Note {
        host: p.host.0.as_deref(),
        message_id: p.message_id.0.as_deref(),
        notification_type: p.notification_type.0.as_deref(),
        rid: p.rid.0.as_deref(),
        tmid: p.tmid.0.as_deref(),
        room_type: p.room_type.0.as_deref(),
        name: p.name.0.as_deref(),
        message_type: p.message_type.0.as_deref(),
        sender: sender
            .filter(|s| s.id.0.is_some() || s.username.0.is_some() || s.name.0.is_some())
            .map(|s| Sender {
                id: s.id.0.as_deref(),
                username: s.username.0.as_deref(),
                name: s.name.0.as_deref(),
            }),
        sender_name: p.sender_name.0.as_deref(),
        status: p.status(),
        call_id: p.call_id.0.as_deref(),
    }
}

/// The payload, without the time when it is too large with it: the words and the ids
/// matter more.
fn fitting(frame: &mut Body<'_>) -> String {
    let whole = json(frame);
    if whole.len() <= MAX_APPLE_PAYLOAD || frame.sent.is_none() {
        return whole;
    }
    frame.sent = None;
    json(frame)
}

/// Strings and numbers only: it cannot fail.
fn json(v: &impl Serialize) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

/// The same for each sending of one push, by us or by the server, so that the phone shows
/// one notification: 43 characters over what stays the same.
fn collapse_id(options: &PushOptions<'_>, payload: Option<&Payload<'_>>) -> String {
    let or_empty = |s: &Option<String>| s.clone().unwrap_or_default();
    let ids = payload.and_then(|p| {
        let host = p.host.0.clone()?;
        if p.kind() == "videoconf" {
            Some(["call".to_string(), host, p.call_id.0.clone()?])
        } else {
            Some(["message".to_string(), host, p.message_id.0.clone()?])
        }
    });
    let mut hash = Sha256::new();
    match ids {
        Some(parts) => feed(&mut hash, &parts),
        None => feed(
            &mut hash,
            &[
                "push".to_string(),
                or_empty(&options.created_at),
                or_empty(&options.user_id),
                or_empty(&options.title),
                or_empty(&options.text),
            ],
        ),
    }
    URL_SAFE_NO_PAD.encode(hash.finalize())
}

fn feed(hash: &mut Sha256, parts: &[String]) {
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            hash.update([0]);
        }
        hash.update(p.as_bytes());
    }
}

/// `YYYY-MM-DDTHH:MM:SS.sssZ`, as JavaScript writes a date, in milliseconds since 1970.
fn unix_millis(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    let shape = b"dddd-dd-ddTdd:dd:dd.dddZ";
    let fits = b.len() == shape.len()
        && b.iter().zip(shape).all(|(c, want)| match want {
            b'd' => c.is_ascii_digit(),
            w => c == w,
        });
    if !fits {
        return None;
    }
    let n = |from: usize, to: usize| s[from..to].parse::<u64>().ok();
    let (year, month, day) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    let (hour, minute, second) = (n(11, 13)?, n(14, 16)?, n(17, 19)?);
    let millis = n(20, 23)?;
    if year < 1970
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    // Days since 1 March of the year 0, whose year ends with the leap day.
    let days = |year: u64, month: u64, day: u64| {
        let y = if month <= 2 { year - 1 } else { year };
        let m = (month + 9) % 12;
        y * 365 + y / 4 - y / 100 + y / 400 + (m * 306 + 5) / 10 + day - 1
    };
    let next = if month == 12 {
        days(year + 1, 1, 1)
    } else {
        days(year, month + 1, 1)
    };
    if days(year, month, day) >= next {
        return None;
    }
    let since = days(year, month, day) - days(1970, 1, 1);
    Some((since * 86_400 + hour * 3600 + minute * 60 + second) * 1000 + millis)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::body::{parse_options, replace_lone_surrogates};
    use serde_json::{Value, json};

    fn built(request: &[u8], content: Content, now: u64) -> Built {
        let fixed = replace_lone_surrogates(request);
        build(&parse_options(&fixed).expect("options"), content, now)
    }

    fn push(options: Value, content: Content, now: u64) -> Push {
        let request = json!({"token": "t", "options": options}).to_string();
        match built(request.as_bytes(), content, now) {
            Built::Push(p) => p,
            _ => panic!("no push"),
        }
    }

    fn payload(options: Value, content: Content) -> Value {
        serde_json::from_slice(&push(options, content, NOW).payload).expect("json")
    }

    /// 2026-01-01T12:00:00Z.
    const NOW: u64 = 1_767_268_800;
    const MADE: &str = "2026-01-01T12:00:00.000Z";

    #[test]
    fn every_case_of_the_fixture() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/apns.json");
        let cases: Vec<Value> =
            serde_json::from_slice(&std::fs::read(path).expect("fixture")).expect("json");
        assert_eq!(cases.len(), 29);
        for c in cases {
            let name = c["name"].as_str().expect("name");
            // one request is text: it holds half a surrogate pair
            let request = match &c["request"] {
                Value::String(s) => s.clone(),
                v => v.to_string(),
            };
            let content = match c["content"].as_str() {
                Some("full") => Content::Full,
                Some("id-only") => Content::IdOnly,
                _ => panic!("{name}"),
            };
            let fixed = replace_lone_surrogates(request.as_bytes());
            let options = parse_options(&fixed).expect(name);
            let made = unix_millis(options.created_at.as_deref().expect(name)).expect(name);
            let now = made / 1000 + c["after"].as_u64().expect("after");
            match build(&options, content, now) {
                Built::Push(p) => {
                    let got: Value = serde_json::from_slice(&p.payload).expect("json");
                    assert_eq!(got, c["payload"], "{name}");
                    assert!(p.payload.len() <= MAX_APPLE_PAYLOAD, "{name}");
                    // whole without the time, and whole with it
                    if ["size-4096", "size-4096-with-sent"].contains(&name) {
                        assert_eq!(p.payload.len(), MAX_APPLE_PAYLOAD);
                    }
                    assert_eq!(p.collapse_id.len(), 43, "{name}");
                    let kept = if rings(&options) { 59 } else { 86_400 };
                    assert_eq!(p.expiration - now, kept, "{name}");
                }
                Built::NothingToShow | Built::TooLate => {
                    assert_eq!(c["payload"], Value::Null, "{name}");
                }
                Built::TooLarge => panic!("{name}"),
            }
        }
    }

    #[test]
    fn created_at_is_read_or_left() {
        assert_eq!(unix_millis(MADE), Some(NOW * 1000));
        assert_eq!(unix_millis("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(
            unix_millis("2024-02-29T23:59:59.999Z"),
            Some(1_709_251_199_999)
        );
        assert_eq!(
            unix_millis("2000-03-01T00:00:00.000Z"),
            Some(951_868_800_000)
        );
        assert_eq!(
            unix_millis("2027-01-15T08:00:00.007Z"),
            Some(1_800_000_000_007)
        );
        assert_eq!(
            unix_millis("9999-12-31T23:59:59.999Z"),
            Some(253_402_300_799_999)
        );
        for bad in [
            "",
            "2026-01-01T12:00:00Z",
            "2026-01-01T12:00:00.000+01:00",
            "2026-13-01T12:00:00.000Z",
            "2026-00-01T12:00:00.000Z",
            "2026-01-00T12:00:00.000Z",
            "2026-02-29T12:00:00.000Z",
            "2026-04-31T12:00:00.000Z",
            "2026-01-01T24:00:00.000Z",
            "+010000-01-01T00:00:00.000Z",
            "-000001-01-01T00:00:00.000Z",
            "1969-12-31T23:59:59.999Z",
            "2026-01-01T12:00:0é.00Z",
            "+026-01-01T12:00:00.000Z",
        ] {
            assert_eq!(unix_millis(bad), None, "{bad}");
        }
    }

    fn ringing(created_at: Value) -> Value {
        json!({"title": "@leo", "createdAt": created_at,
            "payload": {"host": "h/", "notificationType": "videoconf", "status": 0, "callId": "c"}})
    }

    /// Seen red with the gateway's own clock for a time that cannot be read.
    #[test]
    fn the_time_of_a_push_goes_with_it_or_is_left_out() {
        let message = json!({"title": "t", "text": "x", "userId": "u", "payload":
            {"host": "h/", "messageId": "m", "rid": "r", "notificationType": "message"}});
        let test_push = json!({"title": "t", "text": "x"});
        for of in [message.clone(), test_push, ringing(Value::Null)] {
            for content in [Content::Full, Content::IdOnly] {
                let sent = |made: Option<Value>| {
                    let mut o = of.clone();
                    let members = o.as_object_mut().expect("options");
                    members.remove("createdAt");
                    if let Some(made) = made {
                        members.insert("createdAt".into(), made);
                    }
                    payload(o, content).get("sent").cloned()
                };
                assert_eq!(
                    sent(Some(json!("2026-01-01T12:00:00.123Z"))),
                    Some(json!("1767268800123"))
                );
                assert_eq!(sent(None), None);
                for odd in [
                    json!(null),
                    json!(1_767_268_800_123_u64),
                    json!({"$date": 1_767_268_800_123_u64}),
                    json!("yesterday"),
                    json!("1969-12-31T23:59:59.999Z"),
                    json!("+010000-01-01T00:00:00.000Z"),
                    json!("9".repeat(400)),
                ] {
                    assert_eq!(sent(Some(odd.clone())), None, "{odd}");
                }
            }
        }
        let mut old = message;
        old["createdAt"] = json!("1970-01-01T00:00:00.000Z");
        assert_eq!(payload(old, Content::Full).get("sent"), None);
    }

    /// Two sendings of one push are the same bytes, however late the second one is.
    #[test]
    fn a_repeat_has_the_same_payload() {
        let o = json!({"title": "t", "createdAt": MADE});
        for content in [Content::Full, Content::IdOnly] {
            let first = push(o.clone(), content, NOW).payload;
            assert!(first == push(o.clone(), content, NOW + 500).payload);
        }
    }

    /// At each size: the time goes first, then the words are cut. Seen red with the time
    /// kept over the limit, and with it left out of the short form.
    #[test]
    fn the_time_gives_way_first() {
        // `"sent"` with its comma and its thirteen digits
        const TIME: usize = 23;
        let of = |id: usize, name: usize, made: Value, content| {
            let options = json!({"title": "t", "text": "x", "createdAt": made, "payload":
                {"notificationType": "message", "host": "h/", "messageId": "m".repeat(id),
                    "name": "n".repeat(name)}});
            let request = json!({"token": "t", "options": options}).to_string();
            match built(request.as_bytes(), content, NOW) {
                Built::Push(p) => {
                    let v: Value = serde_json::from_slice(&p.payload).expect("json");
                    let whole = v["ejson"].as_str().expect("ejson").contains("name");
                    Some((p.payload.len(), v.get("sent").is_some(), whole))
                }
                Built::TooLarge => None,
                _ => panic!("neither"),
            }
        };
        let max = MAX_APPLE_PAYLOAD;
        // the full form, then the short one
        let room = max + 1 - of(1, 1, Value::Null, Content::Full).expect("fits").0;
        let at = |over: usize| of(1, room - TIME + over, json!(MADE), Content::Full);
        assert_eq!(at(0), Some((max, true, true)));
        assert_eq!(at(1), Some((max - TIME + 1, false, true)));
        assert_eq!(at(TIME), Some((max, false, true)));
        assert!(matches!(at(TIME + 1), Some((_, true, false))));
        // the short form, then nothing
        let short = of(1, max, Value::Null, Content::Full).expect("fits").0;
        let at = |over: usize| {
            of(
                1 + max - short - TIME + over,
                max,
                json!(MADE),
                Content::Full,
            )
        };
        assert_eq!(at(0), Some((max, true, false)));
        assert_eq!(at(1), Some((max - TIME + 1, false, false)));
        assert_eq!(at(TIME), Some((max, false, false)));
        assert_eq!(at(TIME + 1), None);
        // only the ids: no short form
        let ids = of(1, 0, Value::Null, Content::IdOnly).expect("fits").0;
        let at = |over: usize| of(1 + max - ids - TIME + over, 0, json!(MADE), Content::IdOnly);
        assert_eq!(at(0), Some((max, true, false)));
        assert_eq!(at(1), Some((max - TIME + 1, false, false)));
        assert_eq!(at(TIME), Some((max, false, false)));
        assert_eq!(at(TIME + 1), None);
    }

    /// The phone tells by them what a push says of its room: a thread's reply says
    /// nothing, and a call stays until the room is opened.
    #[test]
    fn the_short_form_keeps_the_thread_and_the_kind() {
        let ejson = |mut of: Value| {
            of["name"] = json!("n".repeat(MAX_APPLE_PAYLOAD));
            let o = json!({"title": "t", "text": "x", "createdAt": MADE, "payload": of});
            let whole = payload(o, Content::Full)["ejson"].clone();
            serde_json::from_str::<Value>(whole.as_str().expect("ejson")).expect("json")
        };
        let reply = json!({"host": "h/", "messageId": "m", "notificationType": "message",
            "rid": "r", "tmid": "p", "type": "c"});
        assert_eq!(ejson(reply.clone()), reply);
        let call = json!({"host": "h/", "notificationType": "videoconf", "status": 0,
            "callId": "c", "rid": "r", "type": "d"});
        assert_eq!(
            ejson(call),
            json!({"host": "h/", "notificationType": "videoconf", "rid": "r", "type": "d"})
        );
    }

    #[test]
    fn a_ringing_ends_a_minute_after_it_was_made() {
        let at = |made: Value, now| {
            let r = json!({"token": "t", "options": ringing(made)}).to_string();
            match built(r.as_bytes(), Content::Full, now) {
                Built::Push(p) => Some(p.expiration),
                Built::TooLate => None,
                _ => panic!("neither"),
            }
        };
        assert_eq!(at(json!(MADE), NOW), Some(NOW + 60));
        assert_eq!(at(json!(MADE), NOW + 59), Some(NOW + 60));
        assert_eq!(at(json!(MADE), NOW + 60), None);
        assert_eq!(at(json!(MADE), NOW + 100_000), None);
        // the server's clock is ahead, or its time cannot be read
        assert_eq!(at(json!(MADE), NOW - 5), Some(NOW + 55));
        for odd in [json!(null), json!(5), json!("yesterday")] {
            assert_eq!(at(odd, NOW + 500), Some(NOW + 560));
        }
    }

    #[test]
    fn how_long_apple_keeps_a_push() {
        let kept = |apn: Value| {
            push(json!({"title": "t", "apn": apn}), Content::Full, NOW).expiration - NOW
        };
        assert_eq!(kept(json!({})), 86_400);
        assert_eq!(kept(json!({"expirationSeconds": 30})), 30);
        assert_eq!(kept(json!({"expirationSeconds": 900_000})), 86_400);
        assert_eq!(kept(json!({"expirationSeconds": -1})), 86_400);
    }

    #[test]
    fn a_repeat_has_the_same_collapse_id() {
        let id = |o: Value| push(o, Content::Full, NOW + 1).collapse_id;
        let message = |host: &str, id: &str, text: &str| {
            json!({"title": "t", "text": text, "payload":
                {"host": host, "messageId": id, "notificationType": "message"}})
        };
        let m = id(message("h/", "m1", "one"));
        assert_eq!(m.len(), 43);
        assert!(
            m.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        );
        assert_eq!(m, id(message("h/", "m1", "edited")));
        assert_ne!(m, id(message("h/", "m2", "one")));
        assert_ne!(m, id(message("other/", "m1", "one")));
        // "h/" and "m1" are two parts, not one string
        assert_ne!(m, id(message("h/m", "1", "one")));
        // a call by its own id, and never the same as a message's
        let c = id(ringing(json!(MADE)));
        let mut other = ringing(json!(MADE));
        other["title"] = json!("x");
        assert_eq!(c, id(other.clone()));
        other["payload"]["callId"] = json!("c2");
        assert_ne!(c, id(other));
        assert_ne!(c, id(message("h/", "c", "one")));
        // the test push: what stays the same in the server's repeats
        let test = |made: &str, user: &str, title: &str, text: &str| {
            id(json!({"createdAt": made, "userId": user, "title": title, "text": text}))
        };
        let t = test(MADE, "u", "a", "b");
        assert_eq!(t, test(MADE, "u", "a", "b"));
        for other in [
            test("2026-01-01T12:00:00.001Z", "u", "a", "b"),
            test(MADE, "v", "a", "b"),
            test(MADE, "u", "ab", "x"),
            test(MADE, "u", "a", "c"),
        ] {
            assert_ne!(t, other);
        }
        // the content mode does not change it
        let same = |c| push(message("h/", "m1", "one"), c, NOW).collapse_id;
        assert_eq!(same(Content::Full), same(Content::IdOnly));
    }

    #[test]
    fn a_badge_of_nought_and_strange_values_stay_here() {
        let p = payload(
            json!({"title": "t", "badge": 0, "sound": "x.mp3", "notId": 0,
                "apn": {"category": "VIDEOCONF"}, "userId": "u".repeat(MAX_USER_ID + 1)}),
            Content::Full,
        );
        assert_eq!(
            p,
            json!({"aps": {"alert": {"title": "t"}, "sound": "default", "mutable-content": 1}})
        );
        for (badge, want) in [(json!(-1), None), (json!("3"), None), (json!(7), Some(7))] {
            let p = payload(json!({"title": "t", "badge": badge}), Content::Full);
            assert_eq!(p["aps"].get("badge").and_then(Value::as_u64), want);
        }
    }

    #[test]
    fn a_message_without_words_is_never_dropped() {
        let alert = |title: Value, text: Value, sender: Value, message_type: Value| {
            payload(
                json!({"title": title, "text": text, "payload": {"notificationType": "message",
                    "senderName": sender, "messageType": message_type}}),
                Content::Full,
            )["aps"]["alert"]
                .clone()
        };
        let none = Value::Null;
        assert_eq!(
            alert(none.clone(), none.clone(), none.clone(), none.clone()),
            json!({"loc-key": "New message"})
        );
        assert_eq!(
            alert(json!("#a"), json!("leo:  "), json!("leo"), json!("e2e")),
            json!({"title": "#a", "subtitle": "leo", "loc-key": "Encrypted message"})
        );
        // words that only look like it
        for text in ["leo: hi", "Leo:", "leo", ": "] {
            assert_eq!(
                alert(json!("#a"), json!(text), json!("leo"), none.clone()),
                json!({"title": "#a", "body": text})
            );
        }
        // a sender whose name is hidden
        assert_eq!(
            alert(none.clone(), json!("  "), json!(""), json!("e2e")),
            json!({"loc-key": "Encrypted message"})
        );
    }

    #[test]
    fn what_has_nothing_to_show() {
        for (options, nothing) in [
            (json!({}), true),
            (json!({"badge": 3}), true),
            (json!({"payload": {"notificationType": "new"}}), true),
            (
                json!({"payload": {"notificationType": "new"}, "text": "x"}),
                false,
            ),
            (
                json!({"payload": {"notificationType": "voip"}, "text": "x"}),
                true,
            ),
            (json!({"payload": {"notificationType": "message"}}), false),
            (
                json!({"payload": {"notificationType": "message-id-only"}}),
                false,
            ),
        ] {
            let r = json!({"token": "t", "options": options}).to_string();
            for content in [Content::Full, Content::IdOnly] {
                let b = built(r.as_bytes(), content, NOW);
                assert_eq!(matches!(b, Built::NothingToShow), nothing, "{r}");
                assert_eq!(matches!(b, Built::Push(_)), !nothing, "{r}");
            }
        }
    }

    #[test]
    fn too_large_even_when_short() {
        let big = "x".repeat(5000);
        let request = |payload: Value| {
            json!({"token": "t", "options": {"title": big, "text": big, "payload": payload}})
                .to_string()
        };
        let long_name = request(json!({"notificationType": "message", "host": "h/",
            "name": big, "senderName": big, "rid": "r", "type": "p"}));
        let Built::Push(p) = built(long_name.as_bytes(), Content::Full, NOW) else {
            panic!("fits when short");
        };
        let v: Value = serde_json::from_slice(&p.payload).expect("json");
        assert_eq!(v["aps"]["alert"]["title"].as_str().map(str::len), Some(256));
        assert_eq!(v["aps"]["alert"]["body"].as_str().map(str::len), Some(512));
        assert_eq!(
            v["ejson"],
            r#"{"host":"h/","notificationType":"message","rid":"r","type":"p"}"#
        );
        let long_id = request(json!({"notificationType": "message", "host": big}));
        for content in [Content::Full, Content::IdOnly] {
            assert!(matches!(
                built(long_id.as_bytes(), content, NOW),
                Built::TooLarge
            ));
        }
    }

    #[test]
    fn id_only_lets_no_word_and_no_name_pass() {
        let marked = json!({
            "title": "MARK-title", "text": "MARK-text", "userId": "u", "badge": 2, "notId": 5,
            "payload": {"host": "h/", "messageId": "m", "rid": "r", "tmid": "t",
                "notificationType": "message", "type": "p", "name": "MARK-room",
                "senderName": "MARK-name", "messageType": "MARK-type",
                "sender": {"_id": "MARK-id", "username": "MARK-user", "name": "MARK-full"},
                "msg": "MARK-msg", "content": {"ciphertext": "MARK-cipher"}},
            "apn": {"category": "MARK-category"}, "sound": "MARK-sound"
        });
        let mut kinds = vec![marked.clone()];
        for (kind, status) in [("videoconf", 0), ("new", 1)] {
            let mut m = marked.clone();
            m["payload"]["notificationType"] = json!(kind);
            m["payload"]["status"] = json!(status);
            kinds.push(m);
        }
        for m in kinds {
            let p = push(m, Content::IdOnly, NOW);
            let text = String::from_utf8(p.payload).expect("utf8");
            assert!(!text.contains("MARK"), "{text}");
        }
        // the server's own sentence stays, a title beside it does not
        let mut own = marked;
        own["payload"]["notificationType"] = json!("message-id-only");
        own["text"] = json!("You have a new message");
        assert_eq!(
            payload(own, Content::IdOnly)["aps"]["alert"],
            json!({"body": "You have a new message"})
        );
    }
}
