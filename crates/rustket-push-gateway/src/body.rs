//! Reading a request body without decoding more than needed.
//!
//! Rocket.Chat cuts a title or a text by UTF-16 units, so a body can carry half a
//! surrogate pair as the escape `\ud83d`, which serde_json refuses in a string. A
//! relayed request therefore never needs its strings decoded: [`parse_routing`] reads
//! the token (and `options.uniqueId` when asked) and skips the rest unparsed. Only our
//! own paths to Firebase and Apple decode `options`, from a copy made by
//! [`replace_lone_surrogates`].

use std::borrow::Cow;
use std::fmt;

use serde::Deserialize;
use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::value::RawValue;

use crate::limits::MAX_TOKEN_BYTES;

/// What routing needs of a request. No `Debug`: it holds the push token.
pub struct Routing {
    pub token: String,
    /// `options.uniqueId` when it is a string and was asked for.
    pub unique_id: Option<String>,
}

/// `{"token": <non-empty string of at most 4096 bytes>, "options": <object>, …}`;
/// everything but the token (and `options.uniqueId` when `want_unique_id`) is skipped
/// without being decoded or kept.
pub fn parse_routing(bytes: &[u8], want_unique_id: bool) -> Option<Routing> {
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let r = TopSeed { want_unique_id }.deserialize(&mut de).ok()?;
    de.end().ok()?;
    let token = r.token?;
    if token.is_empty() || token.len() > MAX_TOKEN_BYTES || !r.options_seen {
        return None;
    }
    Some(Routing {
        token,
        unique_id: r.unique_id,
    })
}

/// Whether the push is for an incoming call, the one kind that Rocket.Chat sends with
/// no retry (`maxRetries` 0 for `useVoipToken`, which the body does not carry). The
/// payload's `type` tells it for both services; the later states of a call have other
/// types and are tried again. `false` for a body that cannot be read.
pub fn is_incoming_call(bytes: &[u8]) -> bool {
    #[derive(Deserialize)]
    struct CallTop {
        options: CallOptions,
    }
    #[derive(Deserialize)]
    struct CallOptions {
        payload: CallPayload,
    }
    #[derive(Deserialize)]
    struct CallPayload {
        #[serde(rename = "notificationType")]
        notification_type: LenientStr,
        #[serde(rename = "type")]
        kind: LenientStr,
    }
    serde_json::from_slice::<CallTop>(bytes).is_ok_and(|t| {
        let p = t.options.payload;
        p.notification_type.0.as_deref() == Some("voip")
            && p.kind.0.as_deref() == Some("incoming_call")
    })
}

/// `options.topic` of an `apn` request, the app name the phone registered with.
/// Nothing when it is missing or cannot be read as a string (a lone surrogate): such a
/// push is not ours, and it is relayed all the same.
pub fn topic(bytes: &[u8]) -> Option<String> {
    #[derive(Deserialize)]
    struct TopicTop {
        options: TopicOptions,
    }
    #[derive(Deserialize)]
    struct TopicOptions {
        topic: LenientStr,
    }
    serde_json::from_slice::<TopicTop>(bytes)
        .ok()?
        .options
        .topic
        .0
}

struct Top {
    token: Option<String>,
    options_seen: bool,
    unique_id: Option<String>,
}

struct TopSeed {
    want_unique_id: bool,
}

impl<'de> DeserializeSeed<'de> for TopSeed {
    type Value = Top;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Top, D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for TopSeed {
    type Value = Top;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a push request object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Top, A::Error> {
        let mut top = Top {
            token: None,
            options_seen: false,
            unique_id: None,
        };
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            match &*key {
                "token" if top.token.is_none() => top.token = Some(map.next_value()?),
                "options" if !top.options_seen => {
                    top.unique_id = map.next_value_seed(OptionsSeed {
                        want_unique_id: self.want_unique_id,
                    })?;
                    top.options_seen = true;
                }
                "token" | "options" => {
                    return Err(serde::de::Error::custom("duplicate key"));
                }
                _ => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(top)
    }
}

struct OptionsSeed {
    want_unique_id: bool,
}

impl<'de> DeserializeSeed<'de> for OptionsSeed {
    type Value = Option<String>;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Option<String>, D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for OptionsSeed {
    type Value = Option<String>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an options object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Option<String>, A::Error> {
        let mut id = None;
        while let Some(key) = map.next_key::<Cow<'de, str>>()? {
            if self.want_unique_id && key == "uniqueId" {
                id = map.next_value::<LenientStr>()?.0;
            } else {
                map.next_value::<IgnoredAny>()?;
            }
        }
        Ok(id)
    }
}

/// A non-empty string, or nothing for any other value (wrong types are skipped).
#[derive(Default)]
pub struct LenientStr(pub Option<String>);

impl<'de> Deserialize<'de> for LenientStr {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = LenientStr;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any value")
            }
            fn visit_str<E>(self, s: &str) -> Result<LenientStr, E> {
                Ok(LenientStr((!s.is_empty()).then(|| s.to_string())))
            }
            fn visit_bool<E>(self, _: bool) -> Result<LenientStr, E> {
                Ok(LenientStr(None))
            }
            fn visit_i64<E>(self, _: i64) -> Result<LenientStr, E> {
                Ok(LenientStr(None))
            }
            fn visit_u64<E>(self, _: u64) -> Result<LenientStr, E> {
                Ok(LenientStr(None))
            }
            fn visit_f64<E>(self, _: f64) -> Result<LenientStr, E> {
                Ok(LenientStr(None))
            }
            fn visit_unit<E>(self) -> Result<LenientStr, E> {
                Ok(LenientStr(None))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut s: A) -> Result<LenientStr, A::Error> {
                while s.next_element::<IgnoredAny>()?.is_some() {}
                Ok(LenientStr(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<LenientStr, A::Error> {
                while m.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(LenientStr(None))
            }
        }
        d.deserialize_any(V)
    }
}

/// A number with an integer value other than 0, in decimal; nothing for anything else.
#[derive(Default)]
pub struct LenientInt(pub Option<String>);

impl<'de> Deserialize<'de> for LenientInt {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = LenientInt;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any value")
            }
            fn visit_i64<E>(self, i: i64) -> Result<LenientInt, E> {
                Ok(LenientInt((i != 0).then(|| i.to_string())))
            }
            fn visit_u64<E>(self, u: u64) -> Result<LenientInt, E> {
                Ok(LenientInt((u != 0).then(|| u.to_string())))
            }
            fn visit_f64<E>(self, f: f64) -> Result<LenientInt, E> {
                let int = f.is_finite() && f.fract() == 0.0 && f != 0.0 && f.abs() < 9.0e15;
                Ok(LenientInt(int.then(|| format!("{f:.0}"))))
            }
            fn visit_str<E>(self, _: &str) -> Result<LenientInt, E> {
                Ok(LenientInt(None))
            }
            fn visit_bool<E>(self, _: bool) -> Result<LenientInt, E> {
                Ok(LenientInt(None))
            }
            fn visit_unit<E>(self) -> Result<LenientInt, E> {
                Ok(LenientInt(None))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut s: A) -> Result<LenientInt, A::Error> {
                while s.next_element::<IgnoredAny>()?.is_some() {}
                Ok(LenientInt(None))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<LenientInt, A::Error> {
                while m.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(LenientInt(None))
            }
        }
        d.deserialize_any(V)
    }
}

/// `options.gcm`: its `image` and `style`; anything else is skipped.
#[derive(Default)]
struct LenientGcm {
    image: Option<String>,
    style: Option<String>,
}

impl<'de> Deserialize<'de> for LenientGcm {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = LenientGcm;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any value")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<LenientGcm, A::Error> {
                let mut g = LenientGcm::default();
                while let Some(k) = m.next_key::<Cow<'de, str>>()? {
                    match &*k {
                        "image" => g.image = m.next_value::<LenientStr>()?.0,
                        "style" => g.style = m.next_value::<LenientStr>()?.0,
                        _ => {
                            m.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(g)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut s: A) -> Result<LenientGcm, A::Error> {
                while s.next_element::<IgnoredAny>()?.is_some() {}
                Ok(LenientGcm::default())
            }
            fn visit_str<E>(self, _: &str) -> Result<LenientGcm, E> {
                Ok(LenientGcm::default())
            }
            fn visit_bool<E>(self, _: bool) -> Result<LenientGcm, E> {
                Ok(LenientGcm::default())
            }
            fn visit_i64<E>(self, _: i64) -> Result<LenientGcm, E> {
                Ok(LenientGcm::default())
            }
            fn visit_u64<E>(self, _: u64) -> Result<LenientGcm, E> {
                Ok(LenientGcm::default())
            }
            fn visit_f64<E>(self, _: f64) -> Result<LenientGcm, E> {
                Ok(LenientGcm::default())
            }
            fn visit_unit<E>(self) -> Result<LenientGcm, E> {
                Ok(LenientGcm::default())
            }
        }
        d.deserialize_any(V)
    }
}

/// The parts of `options` our messages for Firebase and Apple are built from. `payload`
/// stays the raw JSON text it was received as. No `Debug`: it holds the notification.
pub struct PushOptions<'a> {
    pub title: Option<String>,
    pub text: Option<String>,
    pub sound: Option<String>,
    pub badge: Option<String>,
    pub not_id: Option<String>,
    pub image: Option<String>,
    pub style: Option<String>,
    /// The id of the user the push is for.
    pub user_id: Option<String>,
    /// When the server made the push, as it wrote it; the same in each repeat.
    pub created_at: Option<String>,
    /// `apn.category`.
    pub category: Option<String>,
    /// `apn.expirationSeconds`, when above 0.
    pub expiration_seconds: Option<u64>,
    /// `payload` when it is an object.
    pub payload: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct RawOptions<'a> {
    #[serde(default)]
    title: LenientStr,
    #[serde(default)]
    text: LenientStr,
    #[serde(default)]
    sound: LenientStr,
    #[serde(default)]
    badge: LenientInt,
    #[serde(default, rename = "notId")]
    not_id: LenientInt,
    #[serde(default)]
    gcm: LenientGcm,
    #[serde(default, rename = "userId")]
    user_id: LenientStr,
    #[serde(default, rename = "createdAt")]
    created_at: LenientStr,
    #[serde(default, borrow)]
    apn: Option<&'a RawValue>,
    #[serde(default, borrow)]
    payload: Option<&'a RawValue>,
}

/// `options.apn`; anything but an object gives nothing.
#[derive(Default, Deserialize)]
struct RawApn {
    #[serde(default)]
    category: LenientStr,
    #[serde(default, rename = "expirationSeconds")]
    expiration_seconds: LenientInt,
}

#[derive(Deserialize)]
struct RawTop<'a> {
    #[serde(borrow)]
    options: RawOptions<'a>,
}

/// Parses `options` of a body (one that went through [`replace_lone_surrogates`]).
pub fn parse_options(body: &[u8]) -> Option<PushOptions<'_>> {
    let top: RawTop<'_> = serde_json::from_slice(body).ok()?;
    let o = top.options;
    let payload = o.payload.filter(|p| p.get().trim_start().starts_with('{'));
    let apn: RawApn = o
        .apn
        .and_then(|a| serde_json::from_str(a.get()).ok())
        .unwrap_or_default();
    Some(PushOptions {
        created_at: o.created_at.0,
        category: apn.category.0,
        expiration_seconds: apn.expiration_seconds.0.and_then(|s| s.parse().ok()),
        title: o.title.0,
        text: o.text.0,
        sound: o.sound.0,
        badge: o.badge.0,
        not_id: o.not_id.0,
        image: o.gcm.image,
        style: o.gcm.style,
        user_id: o.user_id.0,
        payload,
    })
}

/// `host` and `messageId` of a payload, for the short form.
pub fn payload_ids(payload: &RawValue) -> (Option<String>, Option<String>) {
    #[derive(Deserialize)]
    struct Ids {
        #[serde(default)]
        host: LenientStr,
        #[serde(default, rename = "messageId")]
        message_id: LenientStr,
    }
    match serde_json::from_str::<Ids>(payload.get()) {
        Ok(ids) => (ids.host.0, ids.message_id.0),
        Err(_) => (None, None),
    }
}

fn hex4(b: &[u8], at: usize) -> Option<u16> {
    let s = b.get(at..at + 4)?;
    let mut v = 0u16;
    for c in s {
        v = v * 16 + u16::from((*c as char).to_digit(16)? as u8);
    }
    Some(v)
}

/// A copy of `input` in which every `\uXXXX` escape of a surrogate that is not half of
/// a valid pair is replaced by `\ufffd` (same length). Only escapes inside JSON strings
/// count; the input is returned as it is when nothing needs replacing.
pub fn replace_lone_surrogates(input: &[u8]) -> Cow<'_, [u8]> {
    let mut out: Option<Vec<u8>> = None;
    let mut i = 0;
    let mut in_string = false;
    while i < input.len() {
        let b = input[i];
        if !in_string {
            in_string = b == b'"';
            i += 1;
            continue;
        }
        match b {
            b'"' => {
                in_string = false;
                i += 1;
            }
            b'\\' if input.get(i + 1) == Some(&b'u') => {
                let Some(unit) = hex4(input, i + 2) else {
                    i += 2;
                    continue;
                };
                let high = (0xD800..0xDC00).contains(&unit);
                let low = (0xDC00..0xE000).contains(&unit);
                if high
                    && input.get(i + 6) == Some(&b'\\')
                    && input.get(i + 7) == Some(&b'u')
                    && hex4(input, i + 8).is_some_and(|u| (0xDC00..0xE000).contains(&u))
                {
                    i += 12;
                } else if high || low {
                    out.get_or_insert_with(|| input.to_vec())[i..i + 6].copy_from_slice(b"\\ufffd");
                    i += 6;
                } else {
                    i += 6;
                }
            }
            b'\\' => i += 2,
            _ => i += 1,
        }
    }
    match out {
        Some(v) => Cow::Owned(v),
        None => Cow::Borrowed(input),
    }
}

fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

/// Calls `f` on each byte of `raw` that compact JSON keeps (white space outside
/// strings dropped).
fn compact_bytes(raw: &[u8], mut f: impl FnMut(u8)) {
    let mut in_string = false;
    let mut escaped = false;
    for &b in raw {
        if in_string {
            f(b);
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
        } else if !is_ws(b) {
            f(b);
            in_string = b == b'"';
        }
    }
}

/// `raw` as compact JSON if that is at most `limit` bytes; counted before it is built.
pub fn compact_within(raw: &RawValue, limit: usize) -> Option<String> {
    let mut len = 0usize;
    compact_bytes(raw.get().as_bytes(), |_| len += 1);
    if len > limit {
        return None;
    }
    let mut out = Vec::with_capacity(len);
    compact_bytes(raw.get().as_bytes(), |b| out.push(b));
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONE: &[u8] =
        br#"{"token":"official-gcm-token","options":{"text":"xxxx\ud83d...","uniqueId":"w"}}"#;

    #[test]
    fn routing_skips_lone_surrogates() {
        let r = parse_routing(LONE, false).expect("routable");
        assert_eq!(r.token, "official-gcm-token");
        assert!(r.unique_id.is_none());
        let r = parse_routing(LONE, true).expect("routable");
        assert_eq!(r.unique_id.as_deref(), Some("w"));
        // serde_json itself refuses it as a string, which is why routing skips it
        assert!(serde_json::from_slice::<serde_json::Value>(LONE).is_err());
        let title =
            br##"{"token":"t","options":{"title":"#r\ud83d...","payload":{"a":"\udc00"}}}"##;
        assert!(parse_routing(title, true).is_some());
    }

    #[test]
    fn incoming_calls_are_known_by_their_payload() {
        // the payload of sendVoipPushNotification.ts, a cut caller's name included
        let call = |notification: &str, kind: &str| {
            format!(
                r#"{{"token":"t","options":{{"topic":"chat.rocket.ios.voip","payload":{{"host":"h/","notificationType":{notification},"type":{kind},"caller":{{"type":"user","name":"x\ud83d"}},"callId":"c"}},"userId":"u","text":"\ud83d"}}}}"#
            )
        };
        assert!(is_incoming_call(
            call(r#""voip""#, r#""incoming_call""#).as_bytes()
        ));
        for (n, k) in [
            (r#""voip""#, r#""remoteEnded""#),
            (r#""voip""#, r#""answeredElsewhere""#),
            (r#""message""#, r#""incoming_call""#),
            ("5", r#""incoming_call""#),
            (r#""voip""#, "null"),
        ] {
            assert!(!is_incoming_call(call(n, k).as_bytes()), "{n} {k}");
        }
        for other in [
            &br#"{"token":"t","options":{}}"#[..],
            br#"{"token":"t","options":{"payload":"x"}}"#,
            br#"{"token":"t","options":{"text":"notificationType voip incoming_call"}}"#,
            b"not json",
            LONE,
        ] {
            assert!(!is_incoming_call(other));
        }
    }

    #[test]
    fn routing_shape() {
        assert!(parse_routing(br#"{"token":"t","options":{}}"#, true).is_some());
        assert!(
            parse_routing(
                br#" {"extra":[1,{"x":null}],"token":"t","options":{"new":1}} "#,
                true
            )
            .is_some()
        );
        for bad in [
            &br#"{"token":"","options":{}}"#[..],
            br#"{"options":{}}"#,
            br#"{"token":"t"}"#,
            br#"{"token":"t","options":[]}"#,
            br#"{"token":"t","options":null}"#,
            br#"{"token":"t","options":"x"}"#,
            br#"{"token":1,"options":{}}"#,
            br#"["t",{}]"#,
            br#"{"token":"t","options":{}} x"#,
            br#"{"token":"t","token":"u","options":{}}"#,
            br#"{"token":"t\ud83d","options":{}}"#,
            b"not json",
            b"",
        ] {
            assert!(
                parse_routing(bad, true).is_none(),
                "{}",
                String::from_utf8_lossy(bad)
            );
        }
        let ok = format!(
            r#"{{"token":"{}","options":{{}}}}"#,
            "a".repeat(MAX_TOKEN_BYTES)
        );
        assert!(parse_routing(ok.as_bytes(), false).is_some());
        let long = format!(
            r#"{{"token":"{}","options":{{}}}}"#,
            "a".repeat(MAX_TOKEN_BYTES + 1)
        );
        assert!(parse_routing(long.as_bytes(), false).is_none());
        // a uniqueId that is not a string
        let r = parse_routing(br#"{"token":"t","options":{"uniqueId":[1,{"a":2}]}}"#, true)
            .expect("routable");
        assert!(r.unique_id.is_none());
    }

    #[test]
    fn a_topic_that_cannot_be_read_is_none() {
        let of = |t: &str| {
            topic(
                format!(r#"{{"token":"t","options":{{"text":"\ud83d","topic":{t}}}}}"#).as_bytes(),
            )
        };
        assert_eq!(
            of(r#""org.example.app""#).as_deref(),
            Some("org.example.app")
        );
        assert_eq!(of(r#""org\u002eexample""#).as_deref(), Some("org.example"));
        for bad in [
            r#""org.example\ud83d""#,
            r#""""#,
            "5",
            "null",
            "[]",
            r#"{"a":1}"#,
        ] {
            assert_eq!(of(bad), None, "{bad}");
        }
        assert_eq!(topic(br#"{"token":"t","options":{}}"#), None);
        assert_eq!(topic(b"not json"), None);
        // the request itself is whole
        let lone = br#"{"token":"t","options":{"topic":"x\ud83d"}}"#;
        assert!(parse_routing(lone, false).is_some());
    }

    #[test]
    fn what_only_apple_needs_is_read_leniently() {
        let of = |o: &str| {
            let b = format!(r#"{{"token":"t","options":{o}}}"#);
            let o = parse_options(b.as_bytes()).expect("parses");
            (o.created_at, o.category, o.expiration_seconds)
        };
        let all =
            r#"{"createdAt":"2026","apn":{"category":"MESSAGE","expirationSeconds":30,"new":{}}}"#;
        assert_eq!(
            of(all),
            (Some("2026".into()), Some("MESSAGE".into()), Some(30))
        );
        for apn in [
            "null",
            "[1]",
            r#""x""#,
            "5",
            "{}",
            r#"{"category":1,"expirationSeconds":-3}"#,
        ] {
            assert_eq!(
                of(&format!(r#"{{"createdAt":5,"apn":{apn}}}"#)),
                (None, None, None)
            );
        }
    }

    fn fix(s: &str) -> String {
        String::from_utf8(replace_lone_surrogates(s.as_bytes()).into_owned()).expect("utf8")
    }

    #[test]
    fn lone_surrogates_are_replaced() {
        // a lone high, a lone low, a reversed pair
        assert_eq!(fix(r#"{"a":"x\ud83dy"}"#), r#"{"a":"x\ufffdy"}"#);
        assert_eq!(fix(r#"{"a":"x\udc00y"}"#), r#"{"a":"x\ufffdy"}"#);
        assert_eq!(fix(r#"{"a":"\udc00\ud83d"}"#), r#"{"a":"\ufffd\ufffd"}"#);
        // a valid pair untouched, in both cases of hex
        assert_eq!(fix(r#"{"a":"\ud83d\ude00"}"#), r#"{"a":"\ud83d\ude00"}"#);
        assert_eq!(fix(r#"{"a":"\uD83D\uDE00"}"#), r#"{"a":"\uD83D\uDE00"}"#);
        assert!(matches!(
            replace_lone_surrogates(br#"{"a":"\uD83D\uDE00"}"#),
            Cow::Borrowed(_)
        ));
        // upper-case lone ones are replaced too
        assert_eq!(fix(r#"{"a":"\uD83D"}"#), r#"{"a":"\ufffd"}"#);
        assert_eq!(fix(r#"{"a":"\uDC00"}"#), r#"{"a":"\ufffd"}"#);
        // an escaped backslash followed by text is not an escape
        assert_eq!(fix(r#"{"a":"\\ud83d"}"#), r#"{"a":"\\ud83d"}"#);
        assert_eq!(fix(r#"{"a":"\\\ud83d"}"#), r#"{"a":"\\\ufffd"}"#);
        // the escape at the very end of a string, and of the input
        assert_eq!(fix(r#"{"a":"abc\ud83d"}"#), r#"{"a":"abc\ufffd"}"#);
        assert_eq!(fix(r#""\ud83d"#), r#""\ufffd"#);
        // a high followed by a non-surrogate escape or by text
        assert_eq!(fix(r#"{"a":"\ud83d\u0041"}"#), r#"{"a":"\ufffd\u0041"}"#);
        assert_eq!(fix(r#"{"a":"\ud83dA"}"#), r#"{"a":"\ufffdA"}"#);
        // outside strings nothing is touched (not JSON, but the scanner must not care)
        assert_eq!(fix(r#"\ud83d"#), r#"\ud83d"#);
        // keys count as strings
        assert_eq!(fix(r#"{"\ud83d":1}"#), r#"{"\ufffd":1}"#);
        let fixed = replace_lone_surrogates(LONE);
        let v: serde_json::Value = serde_json::from_slice(&fixed).expect("parses now");
        assert_eq!(v["options"]["text"], "xxxx\u{fffd}...");
    }

    #[test]
    fn options_wrong_types_are_skipped() {
        let b = br#"{"token":"t","options":{"title":1,"text":null,"sound":{"x":1},"badge":"2","notId":true,"gcm":{"image":5,"style":["a"]},"payload":[1]}}"#;
        let o = parse_options(b).expect("parses");
        assert!(o.title.is_none() && o.text.is_none() && o.sound.is_none());
        assert!(o.badge.is_none() && o.not_id.is_none() && o.image.is_none() && o.style.is_none());
        assert!(o.payload.is_none());
        let b = br#"{"token":"t","options":{"badge":2.0,"notId":-7,"gcm":"x","payload":{"a" : [1, 2]}}}"#;
        let o = parse_options(b).expect("parses");
        assert_eq!(o.badge.as_deref(), Some("2"));
        assert_eq!(o.not_id.as_deref(), Some("-7"));
        let p = o.payload.expect("object");
        assert_eq!(compact_within(p, 100).as_deref(), Some(r#"{"a":[1,2]}"#));
        assert_eq!(compact_within(p, 10), None);
        assert_eq!(compact_within(p, 11).as_deref(), Some(r#"{"a":[1,2]}"#));
    }

    #[test]
    fn compact_keeps_strings_whole() {
        let raw = RawValue::from_string(r#"{ "a b" : "c \" d\\" , "e":[ 1 ] }"#.to_string())
            .expect("raw");
        assert_eq!(
            compact_within(&raw, 1000).as_deref(),
            Some(r#"{"a b":"c \" d\\","e":[1]}"#)
        );
    }
}
