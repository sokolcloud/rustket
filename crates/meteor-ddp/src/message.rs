//! Typed DDP wire messages.

use std::fmt;

use serde::de::{self, DeserializeOwned};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// DDP protocol version requested in the `connect` message.
pub(crate) const DDP_VERSION: &str = "1";
/// Versions offered in the `connect` message, most preferred first.
pub(crate) const DDP_SUPPORT: &[&str] = &["1", "pre2", "pre1"];

/// A message sent by the client.
#[derive(Debug, Serialize)]
#[serde(tag = "msg", rename_all = "camelCase")]
pub(crate) enum ClientMessage<'a> {
    Connect {
        version: &'a str,
        support: &'a [&'a str],
    },
    Ping {
        id: &'a str,
    },
    Pong {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<&'a str>,
    },
    Method {
        method: &'a str,
        params: &'a [Value],
        id: &'a str,
    },
    Sub {
        id: &'a str,
        name: &'a str,
        params: &'a [Value],
    },
    Unsub {
        id: &'a str,
    },
}

/// A message received from the server. Read from a frame parsed once into a
/// `Value` ([`ServerMessage::from_value`]); the derived parse is kept in tests
/// only, as the oracle the reader is compared with.
#[derive(Debug)]
#[cfg_attr(test, derive(Deserialize, PartialEq))]
#[cfg_attr(test, serde(tag = "msg", rename_all = "camelCase"))]
pub(crate) enum ServerMessage {
    Connected {
        #[cfg_attr(test, serde(default))]
        session: String,
    },
    Failed {
        #[cfg_attr(test, serde(default))]
        version: Option<String>,
    },
    Ping {
        #[cfg_attr(test, serde(default))]
        id: Option<String>,
    },
    Pong {
        #[cfg_attr(test, serde(default))]
        #[allow(dead_code)]
        id: Option<String>,
    },
    Result {
        id: String,
        #[cfg_attr(test, serde(default))]
        result: Option<Value>,
        #[cfg_attr(test, serde(default))]
        error: Option<MeteorError>,
    },
    Updated {
        #[cfg_attr(test, serde(default))]
        #[allow(dead_code)]
        methods: Vec<String>,
    },
    Ready {
        #[cfg_attr(test, serde(default))]
        subs: Vec<String>,
    },
    Nosub {
        id: String,
        #[cfg_attr(test, serde(default))]
        error: Option<MeteorError>,
    },
    Added(RawData),
    Changed(RawData),
    Removed(RawData),
    AddedBefore(RawData),
    MovedBefore(RawData),
    Error {
        #[cfg_attr(test, serde(default))]
        reason: Option<String>,
    },
}

/// A frame that is not a server message. `msg`: the frame's `msg` when it is
/// a string (an unknown kind, or a known one with a field of the wrong type
/// or a required field missing).
#[derive(Debug, PartialEq)]
pub(crate) struct Unparsed {
    pub(crate) msg: Option<String>,
}

impl ServerMessage {
    /// Reads a frame parsed into a `Value`. Each variant moves its fields out
    /// of the frame's map: `result` and `fields` (the payload) are neither
    /// copied nor parsed again; the small typed fields go through
    /// `from_value`. The result equals the derived (internally tagged)
    /// parse of the frame's text, with two exceptions: a key given twice
    /// (the derive refuses a repeated `msg` or field, here the last one
    /// counts, as in any `Value`), and a frame given as an array (the derive
    /// reads `["ping"]` as the fields in order, tag first; here it is not a
    /// message).
    pub(crate) fn from_value(value: Value) -> Result<Self, Unparsed> {
        let Value::Object(mut map) = value else {
            return Err(Unparsed { msg: None });
        };
        let Some(Value::String(kind)) = map.remove("msg") else {
            return Err(Unparsed { msg: None });
        };
        match Self::from_fields(&kind, map) {
            Some(message) => Ok(message),
            None => Err(Unparsed { msg: Some(kind) }),
        }
    }

    fn from_fields(kind: &str, mut map: Map<String, Value>) -> Option<Self> {
        let m = &mut map;
        Some(match kind {
            "connected" => Self::Connected {
                session: or_default(m, "session")?,
            },
            "failed" => Self::Failed {
                version: or_default(m, "version")?,
            },
            "ping" => Self::Ping {
                id: or_default(m, "id")?,
            },
            "pong" => Self::Pong {
                id: or_default(m, "id")?,
            },
            "result" => Self::Result {
                id: required(m, "id")?,
                result: m.remove("result").filter(|v| !v.is_null()),
                error: or_default(m, "error")?,
            },
            "updated" => Self::Updated {
                methods: or_default(m, "methods")?,
            },
            "ready" => Self::Ready {
                subs: or_default(m, "subs")?,
            },
            "nosub" => Self::Nosub {
                id: required(m, "id")?,
                error: or_default(m, "error")?,
            },
            "added" => Self::Added(RawData::from_map(map)?),
            "changed" => Self::Changed(RawData::from_map(map)?),
            "removed" => Self::Removed(RawData::from_map(map)?),
            "addedBefore" => Self::AddedBefore(RawData::from_map(map)?),
            "movedBefore" => Self::MovedBefore(RawData::from_map(map)?),
            "error" => Self::Error {
                reason: or_default(m, "reason")?,
            },
            _ => return None,
        })
    }
}

/// A field with a default (`#[serde(default)]` in the derive): absent is the
/// default, present is read as its type (`null` is `None` for an `Option`).
fn or_default<T: DeserializeOwned + Default>(map: &mut Map<String, Value>, key: &str) -> Option<T> {
    match map.remove(key) {
        None => Some(T::default()),
        Some(v) => serde_json::from_value(v).ok(),
    }
}

/// A field without a default: absent is a refusal.
fn required<T: DeserializeOwned>(map: &mut Map<String, Value>, key: &str) -> Option<T> {
    serde_json::from_value(map.remove(key)?).ok()
}

/// Longest `msg` or `id` an [`Envelope`] keeps, in bytes.
pub(crate) const ENVELOPE_FIELD_MAX: usize = 1024;

/// The envelope of a frame the reader refused: its `msg` and `id`, read by
/// [`Envelope::of`] without building anything else of the frame.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Envelope {
    pub(crate) msg: Option<String>,
    pub(crate) id: Option<String>,
}

impl Envelope {
    /// One pass over `text` that keeps only a top-level `msg` and `id`, each
    /// when it is a string of at most [`ENVELOPE_FIELD_MAX`] bytes; every
    /// other value is skipped unbuilt. `None` (no envelope, never an error)
    /// when the text is not an object, is malformed, or has either key twice,
    /// of another type or longer.
    pub(crate) fn of(text: &str) -> Option<Self> {
        let mut de = serde_json::Deserializer::from_str(text);
        serde::Deserializer::deserialize_any(&mut de, EnvelopeVisitor).ok()?
    }
}

struct EnvelopeVisitor;

impl<'de> de::Visitor<'de> for EnvelopeVisitor {
    type Value = Option<Envelope>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a DDP frame")
    }

    fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut out = Envelope::default();
        let mut usable = true;
        let (mut seen_msg, mut seen_id) = (false, false);
        while let Some(key) = map.next_key::<EnvelopeKey>()? {
            let (slot, seen) = match key {
                EnvelopeKey::Msg => (&mut out.msg, &mut seen_msg),
                EnvelopeKey::Id => (&mut out.id, &mut seen_id),
                EnvelopeKey::Other => {
                    map.next_value::<de::IgnoredAny>()?;
                    continue;
                }
            };
            let v = map.next_value::<ShortString>()?.0;
            usable &= !*seen && v.is_some();
            *seen = true;
            *slot = v;
        }
        Ok(usable.then_some(out))
    }

    fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        while seq.next_element::<de::IgnoredAny>()?.is_some() {}
        Ok(None)
    }

    fn visit_bool<E: de::Error>(self, _: bool) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_i64<E: de::Error>(self, _: i64) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_u64<E: de::Error>(self, _: u64) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_f64<E: de::Error>(self, _: f64) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_str<E: de::Error>(self, _: &str) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(None)
    }
}

enum EnvelopeKey {
    Msg,
    Id,
    Other,
}

impl<'de> Deserialize<'de> for EnvelopeKey {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl de::Visitor<'_> for V {
            type Value = EnvelopeKey;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object key")
            }

            fn visit_str<E: de::Error>(self, s: &str) -> Result<EnvelopeKey, E> {
                Ok(match s {
                    "msg" => EnvelopeKey::Msg,
                    "id" => EnvelopeKey::Id,
                    _ => EnvelopeKey::Other,
                })
            }
        }
        d.deserialize_str(V)
    }
}

/// A string of at most [`ENVELOPE_FIELD_MAX`] bytes; `None` for a longer one
/// or any other value (skipped unbuilt).
struct ShortString(Option<String>);

impl<'de> Deserialize<'de> for ShortString {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> de::Visitor<'de> for V {
            type Value = ShortString;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any JSON value")
            }

            fn visit_str<E: de::Error>(self, s: &str) -> Result<ShortString, E> {
                Ok(ShortString(
                    (s.len() <= ENVELOPE_FIELD_MAX).then(|| s.to_owned()),
                ))
            }

            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<ShortString, A::Error> {
                while map
                    .next_entry::<de::IgnoredAny, de::IgnoredAny>()?
                    .is_some()
                {}
                Ok(ShortString(None))
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<ShortString, A::Error> {
                while seq.next_element::<de::IgnoredAny>()?.is_some() {}
                Ok(ShortString(None))
            }

            fn visit_bool<E: de::Error>(self, _: bool) -> Result<ShortString, E> {
                Ok(ShortString(None))
            }

            fn visit_i64<E: de::Error>(self, _: i64) -> Result<ShortString, E> {
                Ok(ShortString(None))
            }

            fn visit_u64<E: de::Error>(self, _: u64) -> Result<ShortString, E> {
                Ok(ShortString(None))
            }

            fn visit_f64<E: de::Error>(self, _: f64) -> Result<ShortString, E> {
                Ok(ShortString(None))
            }

            fn visit_unit<E: de::Error>(self) -> Result<ShortString, E> {
                Ok(ShortString(None))
            }
        }
        d.deserialize_any(V)
    }
}

#[derive(Debug)]
#[cfg_attr(test, derive(Deserialize, PartialEq))]
pub(crate) struct RawData {
    collection: String,
    id: String,
    #[cfg_attr(test, serde(default))]
    fields: Option<Map<String, Value>>,
    #[cfg_attr(test, serde(default))]
    cleared: Vec<String>,
    #[cfg_attr(test, serde(default))]
    before: Option<String>,
}

impl RawData {
    /// The data fields of a frame's map; `fields` is moved, not copied.
    fn from_map(mut map: Map<String, Value>) -> Option<Self> {
        let m = &mut map;
        Some(Self {
            collection: required(m, "collection")?,
            id: required(m, "id")?,
            fields: match m.remove("fields") {
                None | Some(Value::Null) => None,
                Some(Value::Object(fields)) => Some(fields),
                Some(_) => return None,
            },
            cleared: or_default(m, "cleared")?,
            before: or_default(m, "before")?,
        })
    }

    pub(crate) fn into_data(self, kind: DataKind) -> DataMessage {
        DataMessage {
            kind,
            collection: self.collection,
            id: self.id,
            fields: self.fields,
            cleared: self.cleared,
            before: self.before,
        }
    }
}

/// Kind of a DDP data message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DataKind {
    /// `added`: a document was added to the client's view of a collection.
    Added,
    /// `changed`: fields of a document changed (also used by Rocket.Chat streams).
    Changed,
    /// `removed`: a document was removed.
    Removed,
    /// `addedBefore`: ordered variant of `added`.
    AddedBefore,
    /// `movedBefore`: a document moved within an ordered collection.
    MovedBefore,
}

/// A DDP data message (`added`, `changed`, `removed`, `addedBefore`, `movedBefore`).
#[derive(Debug, Clone, PartialEq)]
pub struct DataMessage {
    /// Which data message this is.
    pub kind: DataKind,
    /// Collection name (for Rocket.Chat streams: the stream name).
    pub collection: String,
    /// Document id.
    pub id: String,
    /// New or changed fields, if any.
    pub fields: Option<Map<String, Value>>,
    /// Fields removed from the document (`changed` only).
    pub cleared: Vec<String>,
    /// Ordered collections: id of the document this one is placed before.
    pub before: Option<String>,
}

impl DataMessage {
    /// `fields.eventName` as sent by Rocket.Chat-style streams.
    pub fn event_name(&self) -> Option<&str> {
        self.fields.as_ref()?.get("eventName")?.as_str()
    }

    /// `fields.args` as sent by Rocket.Chat-style streams.
    pub fn args(&self) -> Option<&[Value]> {
        self.fields
            .as_ref()?
            .get("args")?
            .as_array()
            .map(Vec::as_slice)
    }
}

/// An error returned by the server (`Meteor.Error`), from a method `result` or a `nosub`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeteorError {
    /// Error code: a string (e.g. `"too-many-requests"`) or a number (e.g. `403`).
    #[serde(default)]
    pub error: Value,
    /// Short human-readable reason.
    #[serde(default)]
    pub reason: Option<String>,
    /// Full message, usually `"<reason> [<error>]"`.
    #[serde(default)]
    pub message: Option<String>,
    /// Usually `"Meteor.Error"`.
    #[serde(default, rename = "errorType")]
    pub error_type: Option<String>,
    /// Additional details (e.g. `{"timeToReset": 1234}` for rate limiting).
    #[serde(default)]
    pub details: Option<Value>,
}

impl MeteorError {
    /// The error code rendered as a string (`"403"`, `"too-many-requests"`).
    pub fn code(&self) -> String {
        match &self.error {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        }
    }

    /// Whether the error code equals `code` (compares strings and numbers alike).
    pub fn is(&self, code: &str) -> bool {
        self.code() == code
    }
}

impl fmt::Display for MeteorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(message) = &self.message {
            f.write_str(message)
        } else if let Some(reason) = &self.reason {
            write!(f, "{reason} [{}]", self.code())
        } else {
            write!(f, "server error [{}]", self.code())
        }
    }
}

impl std::error::Error for MeteorError {}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn serializes_client_messages() {
        let connect = ClientMessage::Connect {
            version: DDP_VERSION,
            support: DDP_SUPPORT,
        };
        assert_eq!(
            serde_json::to_value(&connect).unwrap(),
            json!({"msg":"connect","version":"1","support":["1","pre2","pre1"]})
        );
        assert_eq!(
            serde_json::to_value(ClientMessage::Pong { id: None }).unwrap(),
            json!({"msg":"pong"})
        );
        let params = [json!(1)];
        assert_eq!(
            serde_json::to_value(ClientMessage::Method {
                method: "m",
                params: &params,
                id: "3"
            })
            .unwrap(),
            json!({"msg":"method","method":"m","params":[1],"id":"3"})
        );
    }

    #[test]
    fn parses_server_messages() {
        let m = ServerMessage::from_value(json!({"msg":"result","id":"1"})).unwrap();
        assert!(matches!(
            m,
            ServerMessage::Result {
                result: None,
                error: None,
                ..
            }
        ));

        let m = ServerMessage::from_value(json!({
            "msg":"result","id":"2",
            "error":{"isClientSafe":true,"error":403,"reason":"User not found","message":"User not found [403]","errorType":"Meteor.Error"}
        }))
        .unwrap();
        let ServerMessage::Result { error: Some(e), .. } = m else {
            panic!("expected error");
        };
        assert_eq!(e.code(), "403");
        assert!(e.is("403"));
        assert_eq!(e.to_string(), "User not found [403]");

        let m = ServerMessage::from_value(json!({
            "msg":"changed","collection":"stream-room-messages","id":"id",
            "fields":{"eventName":"GENERAL","args":[{"msg":"hi"}]}
        }))
        .unwrap();
        let ServerMessage::Changed(raw) = m else {
            panic!("expected changed");
        };
        let data = raw.into_data(DataKind::Changed);
        assert_eq!(data.event_name(), Some("GENERAL"));
        assert_eq!(data.args().unwrap()[0]["msg"], "hi");

        assert!(ServerMessage::from_value(json!({"msg":"weird"})).is_err());
    }

    /// How a frame is taken: a message, or the log line of a refusal (a
    /// syntax warning, the trace line without `msg`, the debug line naming it).
    #[derive(Debug, PartialEq)]
    enum Taken {
        Message(String),
        Syntax,
        NoMsg,
        Kind(String),
    }

    /// The old path: the derived parse of the text, and on a refusal what
    /// the driver's log line was made of (a second parse into a `Value`).
    fn oracle(text: &str) -> Taken {
        match serde_json::from_str::<ServerMessage>(text) {
            Ok(m) => Taken::Message(format!("{m:?}")),
            Err(_) => match serde_json::from_str::<Value>(text) {
                Err(_) => Taken::Syntax,
                Ok(v) => match v.get("msg").and_then(Value::as_str) {
                    None => Taken::NoMsg,
                    Some(k) => Taken::Kind(k.to_owned()),
                },
            },
        }
    }

    /// The new path: one parse into a `Value`, then [`ServerMessage::from_value`].
    fn single(text: &str) -> Taken {
        match serde_json::from_str::<Value>(text) {
            Err(_) => Taken::Syntax,
            Ok(v) => match ServerMessage::from_value(v) {
                Ok(m) => Taken::Message(format!("{m:?}")),
                Err(Unparsed { msg: None }) => Taken::NoMsg,
                Err(Unparsed { msg: Some(k) }) => Taken::Kind(k),
            },
        }
    }

    /// Every JSON file under `dir`, and each element of a file that is an
    /// array of frames.
    fn fixture_texts(dir: &std::path::Path, out: &mut Vec<String>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                fixture_texts(&path, out);
            } else if path.extension().is_some_and(|e| e == "json") {
                let text = std::fs::read_to_string(&path).unwrap();
                if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&text) {
                    out.extend(items.iter().map(Value::to_string));
                }
                out.push(text);
            }
        }
    }

    /// One frame of each variant, every frame the driver's tests send, and
    /// the edge cases of the reader.
    fn edge_frames() -> Vec<String> {
        let deep = |k: usize| format!("{}{}", "[".repeat(k), "]".repeat(k));
        let mut frames: Vec<String> = [
            // One frame per variant.
            r#"{"msg":"connected","session":"s1"}"#,
            r#"{"msg":"failed","version":"1"}"#,
            r#"{"msg":"ping","id":"7"}"#,
            r#"{"msg":"pong","id":"7"}"#,
            r#"{"msg":"result","id":"1","result":{"token":"t","n":[1,2.5,null]}}"#,
            r#"{"msg":"updated","methods":["1","2"]}"#,
            r#"{"msg":"ready","subs":["a","b"]}"#,
            r#"{"msg":"nosub","id":"3","error":{"error":"not-allowed","reason":"No","message":"No [not-allowed]","errorType":"Meteor.Error","details":{"timeToReset":1234}}}"#,
            r#"{"msg":"added","collection":"users","id":"u1","fields":{"username":"bob"}}"#,
            r#"{"msg":"changed","collection":"c","id":"1","fields":{"eventName":"e","args":[{"a":1}]},"cleared":["x","y"]}"#,
            r#"{"msg":"removed","collection":"users","id":"u1"}"#,
            r#"{"msg":"addedBefore","collection":"c","id":"2","fields":{"a":1},"before":"3"}"#,
            r#"{"msg":"addedBefore","collection":"c","id":"2","before":null}"#,
            r#"{"msg":"movedBefore","collection":"c","id":"2","before":"1"}"#,
            r#"{"msg":"error","reason":"Bad request","offendingMessage":{"msg":"x"}}"#,
            // The driver's tests (`tests/mock.rs`, `tests/redaction.rs`).
            r#"{"server_id":"0"}"#,
            r#"{"msg":"connected","session":"s1"}"#,
            r#"[1,2,3]"#,
            r#"{"foo":"bar"}"#,
            r#"{"msg":"weird","id":"1"}"#,
            r#"{"msg":"result"}"#,
            r#"{"msg":"result","id":"999","result":1}"#,
            r#"{"msg":"added","id":"x"}"#,
            r#"{"msg":"ready","subs":["nope"]}"#,
            r#"{"msg":"nosub","id":"nope"}"#,
            r#"{"msg":"error","reason":"Bad request"}"#,
            r#"{"msg":"result","id":"5","error":{"isClientSafe":true,"error":403,"reason":"User not found","message":"User not found [403]","errorType":"Meteor.Error"}}"#,
            r#"{"msg":"changed","collection":"c","id":"1","fields":{"pad":"xx"}}"#,
            r#""MARKER message body" x"#,
            r#"{"msg":"MARKER", "x": }"#,
            // `msg` last, missing or of another type; unknown and near names.
            r#"{"id":"1","result":2,"msg":"result"}"#,
            r#"{"id":"1"}"#,
            r#"{"msg":null,"id":"1"}"#,
            r#"{"msg":4,"id":"1"}"#,
            r#"{"msg":["result"],"id":"1"}"#,
            r#"{"msg":"RESULT","id":"1"}"#,
            r#"{"msg":"added_before","collection":"c","id":"1"}"#,
            r#"{"msg":"res\u0075lt","id":"1"}"#,
            r#"{"m\u0073g":"ping"}"#,
            r#"{"msg":""}"#,
            // Not an object, not JSON, trailing text.
            r#"{}"#,
            r#"[]"#,
            r#""ping""#,
            r#"5"#,
            r#"null"#,
            r#"true"#,
            r#""#,
            r#"not json {"#,
            r#"{"msg":"ping"} x"#,
            r#"{"msg":"ping"}{"msg":"ping"}"#,
            // Missing optional fields and `null` ones.
            r#"{"msg":"connected"}"#,
            r#"{"msg":"failed"}"#,
            r#"{"msg":"ping"}"#,
            r#"{"msg":"ping","id":null}"#,
            r#"{"msg":"pong"}"#,
            r#"{"msg":"updated"}"#,
            r#"{"msg":"ready"}"#,
            r#"{"msg":"error"}"#,
            r#"{"msg":"result","id":"1","result":null}"#,
            r#"{"msg":"result","id":"1","error":null}"#,
            r#"{"msg":"nosub","id":"1","error":null}"#,
            r#"{"msg":"changed","collection":"c","id":"1","fields":{}}"#,
            r#"{"msg":"changed","collection":"c","id":"1","fields":null,"cleared":[]}"#,
            r#"{"msg":"result","id":"1","result":[],"error":{"error":"e"}}"#,
            r#"{"msg":"result","id":"1","result":{"a":1},"error":{"error":500,"reason":"r"}}"#,
            // Wrong types of every field.
            r#"{"msg":"connected","session":null}"#,
            r#"{"msg":"connected","session":5}"#,
            r#"{"msg":"failed","version":5}"#,
            r#"{"msg":"ping","id":7}"#,
            r#"{"msg":"pong","id":[]}"#,
            r#"{"msg":"result","id":1}"#,
            r#"{"msg":"result","id":null}"#,
            r#"{"msg":"result","id":"1","error":"oops"}"#,
            r#"{"msg":"result","id":"1","error":[]}"#,
            r#"{"msg":"result","id":"1","error":["e","r","m","t",{"d":1}]}"#,
            r#"{"msg":"result","id":"1","error":["e","r","m","t",{"d":1},6]}"#,
            r#"{"msg":"result","id":"1","error":{"reason":5}}"#,
            r#"{"msg":"updated","methods":null}"#,
            r#"{"msg":"updated","methods":"1"}"#,
            r#"{"msg":"ready","subs":[1]}"#,
            r#"{"msg":"ready","subs":{"a":"b"}}"#,
            r#"{"msg":"nosub","error":{}}"#,
            r#"{"msg":"nosub","id":"1","error":5}"#,
            r#"{"msg":"added","collection":5,"id":"1"}"#,
            r#"{"msg":"added","collection":"c"}"#,
            r#"{"msg":"added","collection":"c","id":"1","fields":[]}"#,
            r#"{"msg":"added","collection":"c","id":"1","fields":"x"}"#,
            r#"{"msg":"changed","collection":"c","id":"1","cleared":null}"#,
            r#"{"msg":"changed","collection":"c","id":"1","cleared":[1]}"#,
            r#"{"msg":"changed","collection":"c","id":"1","cleared":"x"}"#,
            r#"{"msg":"movedBefore","collection":"c","id":"1","before":5}"#,
            r#"{"msg":"error","reason":{}}"#,
            // Numbers, strings and depth.
            r#"{"msg":"result","id":"1","result":[0,-0,-0.0,0.0,1.5,1e2,1E-2,0.1,18446744073709551615,18446744073709551616,-9223372036854775808,-9223372036854775809,1.7976931348623157e308,5e-324,123456789012345678901234567890]}"#,
            r#"{"msg":"result","id":"1","result":1e400}"#,
            r#"{"msg":"result","id":"1","result":-1e400}"#,
            r#"{"msg":"result","id":"1","result":["\ud83d\ude00","\u0000\n\"\\/","é⚡"]}"#,
            r#"{"msg":"result","id":"1","result":"\ud800"}"#,
            r#"{"msg":"result","id":"1","result":"\x"}"#,
            r#"{"msg":"changed","collection":"c","id":"1","fields":{"a":1,"a":2}}"#,
        ]
        .map(str::to_owned)
        .to_vec();
        for k in [125, 126, 127, 128, 129] {
            frames.push(format!(
                r#"{{"msg":"result","id":"1","result":{}}}"#,
                deep(k)
            ));
            frames.push(format!(
                r#"{{"msg":"changed","collection":"c","id":"1","fields":{{"a":{}}}}}"#,
                deep(k)
            ));
        }
        frames
    }

    /// The single parse gives what the derived parse gave, for every frame of
    /// the fixtures (the session's recorded frames and every other recorded
    /// body, which the old parse refused) and every edge case: the same
    /// message (compared in full by `Debug`, so numbers keep their kind and
    /// sign), and for a refusal the same log line.
    #[test]
    fn single_parse_equals_the_derived_parse() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut texts = Vec::new();
        fixture_texts(&root.join("rocketchat/tests/fixtures"), &mut texts);
        fixture_texts(&root.join("rustket-ffi/tests/fixtures"), &mut texts);
        let fixtures = texts.len();
        texts.extend(edge_frames());
        let mut messages = std::collections::BTreeMap::<String, usize>::new();
        for text in &texts {
            let old = oracle(text);
            assert_eq!(single(text), old, "{}", &text[..text.len().min(300)]);
            if let Taken::Message(m) = old {
                let kind = m.split([' ', '(', '{']).next().unwrap().to_owned();
                *messages.entry(kind).or_default() += 1;
            }
        }
        // The driver's parse, with no reader and with a reader that parses
        // as `serde_json` does, gives the same messages.
        let plain: crate::FrameReader =
            std::sync::Arc::new(|t| serde_json::from_str(t).map(|v| Some((v, 1))));
        for text in &texts {
            let want = match single(text) {
                Taken::Message(m) => Some(m),
                _ => None,
            };
            for reader in [None, Some(&plain)] {
                let got = match crate::driver::parse_frame(reader, text) {
                    crate::driver::Parsed::Message(m, _) => Some(format!("{m:?}")),
                    crate::driver::Parsed::Ignored => None,
                    crate::driver::Parsed::Refused => panic!("refused"),
                };
                assert_eq!(got, want, "{}", &text[..text.len().min(300)]);
            }
        }
        // The corpus reaches every variant and the fixtures' frames.
        assert!(fixtures > 400, "{fixtures}");
        assert_eq!(messages.len(), 14, "{messages:?}");
        assert!(messages["Changed"] > 100, "{messages:?}");
    }

    /// The stated differences from the derived parse: a repeated key (the
    /// derive refuses it, a `Value` keeps the last), and an array frame (the
    /// derive reads it as the fields in order, tag first).
    #[test]
    fn single_parse_differs_only_as_stated() {
        let read = |text: &str| ServerMessage::from_value(serde_json::from_str(text).unwrap());
        let derived = |text: &str| serde_json::from_str::<ServerMessage>(text);

        let text = r#"{"msg":"result","id":"1","id":"2","result":3}"#;
        assert!(derived(text).is_err());
        assert_eq!(
            read(text).unwrap(),
            ServerMessage::Result {
                id: "2".into(),
                result: Some(json!(3)),
                error: None
            }
        );
        let text = r#"{"msg":"ping","msg":"pong","id":"1"}"#;
        assert!(derived(text).is_err());
        assert_eq!(
            read(text).unwrap(),
            ServerMessage::Pong {
                id: Some("1".into())
            }
        );
        let text = r#"{"msg":"nosub","id":"1","error":{"reason":"a","reason":"b"}}"#;
        assert!(derived(text).is_err());
        let ServerMessage::Nosub { error: Some(e), .. } = read(text).unwrap() else {
            panic!("expected nosub")
        };
        assert_eq!(e.reason.as_deref(), Some("b"));

        for text in [r#"["ping"]"#, r#"["result","1"]"#] {
            assert!(derived(text).is_ok(), "{text}");
            assert_eq!(read(text).unwrap_err(), Unparsed { msg: None });
        }
        assert_eq!(
            derived(r#"["result","1",[5]]"#).unwrap(),
            ServerMessage::Result {
                id: "1".into(),
                result: Some(json!([5])),
                error: None
            }
        );
    }

    /// The payload is moved out of the frame, not copied: `result` and
    /// `fields` keep the very allocations the frame's `Value` made.
    #[test]
    fn the_payload_is_moved_not_copied() {
        let frame: Value =
            serde_json::from_str(r#"{"msg":"result","id":"1","result":["a long enough string"]}"#)
                .unwrap();
        let at = frame["result"][0].as_str().unwrap().as_ptr();
        let ServerMessage::Result {
            result: Some(result),
            ..
        } = ServerMessage::from_value(frame).unwrap()
        else {
            panic!("expected result")
        };
        assert_eq!(result[0].as_str().unwrap().as_ptr(), at);

        let frame: Value = serde_json::from_str(
            r#"{"msg":"changed","collection":"c","id":"1","fields":{"args":["a long enough string"]}}"#,
        )
        .unwrap();
        let at = frame["fields"]["args"][0].as_str().unwrap().as_ptr();
        let ServerMessage::Changed(raw) = ServerMessage::from_value(frame).unwrap() else {
            panic!("expected changed")
        };
        let data = raw.into_data(DataKind::Changed);
        assert_eq!(data.args().unwrap()[0].as_str().unwrap().as_ptr(), at);
    }

    /// The envelope of a refused frame: `msg` and `id` when each is a string
    /// of at most 1 KiB given once, wherever it stands; otherwise none.
    #[test]
    fn the_envelope_is_read_without_the_payload() {
        let env = |msg: Option<&str>, id: Option<&str>| {
            Some(Envelope {
                msg: msg.map(str::to_owned),
                id: id.map(str::to_owned),
            })
        };
        let heavy = format!("[{}0]", "0,".repeat(1000));
        let long = "x".repeat(ENVELOPE_FIELD_MAX + 1);
        let max = "x".repeat(ENVELOPE_FIELD_MAX);
        let cases: Vec<(String, Option<Envelope>)> = vec![
            (
                format!(r#"{{"msg":"result","id":"7","result":{heavy}}}"#),
                env(Some("result"), Some("7")),
            ),
            // After the heavy key, escaped, at the length limit.
            (
                format!(r#"{{"result":{heavy},"id":"7","msg":"res\u0075lt"}}"#),
                env(Some("result"), Some("7")),
            ),
            (
                format!(r#"{{"msg":"changed","id":"{max}"}}"#),
                env(Some("changed"), Some(&max)),
            ),
            // Missing.
            (format!(r#"{{"fields":{heavy}}}"#), env(None, None)),
            (
                format!(r#"{{"msg":"changed","fields":{heavy}}}"#),
                env(Some("changed"), None),
            ),
            // Too long, another type, twice: no envelope.
            (format!(r#"{{"msg":"result","id":"{long}"}}"#), None),
            (format!(r#"{{"msg":"{long}","id":"7"}}"#), None),
            (format!(r#"{{"msg":"result","id":{{"a":{heavy}}}}}"#), None),
            (format!(r#"{{"msg":"result","id":{heavy}}}"#), None),
            (r#"{"msg":"result","id":7}"#.to_owned(), None),
            (r#"{"msg":"result","id":null}"#.to_owned(), None),
            (r#"{"msg":"result","id":"7","id":"7"}"#.to_owned(), None),
            (
                r#"{"msg":"result","msg":"result","id":"7"}"#.to_owned(),
                None,
            ),
            // Not an object, or not JSON.
            (heavy.clone(), None),
            (r#""result""#.to_owned(), None),
            (r#"{"msg":"result","id":"7""#.to_owned(), None),
            (String::new(), None),
            (format!("{}{}", "[".repeat(200), "]".repeat(200)), None),
        ];
        for (text, want) in cases {
            assert_eq!(Envelope::of(&text), want, "{}", &text[..text.len().min(80)]);
        }
        // A 16 MiB `id`, escaped or not, and a 16 MiB key.
        let big = "y".repeat(16 << 20);
        assert_eq!(
            Envelope::of(&format!(r#"{{"msg":"result","id":"{big}"}}"#)),
            None
        );
        let escaped = "\\n".repeat(4 << 20);
        assert_eq!(
            Envelope::of(&format!(r#"{{"msg":"result","id":"{escaped}"}}"#)),
            None
        );
        assert_eq!(
            Envelope::of(&format!(r#"{{"{big}":1,"msg":"ping"}}"#)),
            env(Some("ping"), None)
        );
    }
}
