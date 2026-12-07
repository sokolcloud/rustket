//! Lenient deserialisers: one malformed nested value must not reject a whole
//! message, room or list. Invalid values are dropped (logged at debug level).

use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::SafeJsonError;

fn convert<T: DeserializeOwned>(v: Value) -> Option<T> {
    match serde_json::from_value(v) {
        Ok(t) => Some(t),
        Err(e) => {
            tracing::debug!(
                error = %SafeJsonError(&e),
                ty = std::any::type_name::<T>(),
                "dropping invalid value"
            );
            None
        }
    }
}

/// The JSON type of `v`, never its content.
fn json_kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Elements of a JSON array that deserialise as `T`; anything else yields an empty list.
pub fn vec_from_value<T: DeserializeOwned>(v: Value) -> Vec<T> {
    match v {
        Value::Array(items) => items.into_iter().filter_map(convert).collect(),
        Value::Null => Vec::new(),
        other => {
            tracing::debug!(kind = json_kind(&other), "expected an array");
            Vec::new()
        }
    }
}

/// Result of leniently parsing a top-level list.
#[derive(Debug)]
pub struct Counted<T> {
    pub items: Vec<T>,
    /// Elements in the server response, including dropped ones.
    pub raw_len: usize,
    /// Elements that failed to parse and were skipped.
    pub dropped: usize,
}

/// Longest element `_id` a drop log line quotes; a longer one is logged by
/// its length.
const LOGGED_ID_MAX: usize = 64;

/// The `_id` of a list element as its drop is logged, kept on the stack: the
/// element itself is consumed by the parse.
enum LoggedId {
    Missing,
    Short([u8; LOGGED_ID_MAX], usize),
    Long(usize),
}

impl LoggedId {
    fn of(item: &Value) -> Self {
        match item.get("_id").and_then(Value::as_str) {
            None => Self::Missing,
            Some(id) if id.len() > LOGGED_ID_MAX => Self::Long(id.len()),
            Some(id) => {
                let mut buf = [0; LOGGED_ID_MAX];
                buf[..id.len()].copy_from_slice(id.as_bytes());
                Self::Short(buf, id.len())
            }
        }
    }
}

/// Parses a top-level list (messages, rooms, …), skipping invalid elements.
/// Drops are logged at warn level with the element `_id` (its length when it
/// is over 64 bytes) and the error without payload text ([`SafeJsonError`]),
/// never content.
pub fn counted<T: DeserializeOwned>(v: Value) -> Counted<T> {
    let items = match v {
        Value::Array(items) => items,
        _ => Vec::new(),
    };
    let raw_len = items.len();
    let mut out = Vec::with_capacity(raw_len);
    for item in items {
        let id = LoggedId::of(&item);
        let e = match serde_json::from_value(item) {
            Ok(t) => {
                out.push(t);
                continue;
            }
            Err(e) => e,
        };
        let ty = std::any::type_name::<T>();
        let error = SafeJsonError(&e);
        match id {
            LoggedId::Long(id_len) => {
                tracing::warn!(id_len, ty, %error, "skipping invalid list element");
            }
            LoggedId::Short(buf, len) => {
                let id = std::str::from_utf8(&buf[..len]).unwrap_or("?");
                tracing::warn!(id, ty, %error, "skipping invalid list element");
            }
            LoggedId::Missing => {
                tracing::warn!(id = "?", ty, %error, "skipping invalid list element");
            }
        }
    }
    Counted {
        dropped: raw_len - out.len(),
        items: out,
        raw_len,
    }
}

/// `Option<T>`: invalid → `None`.
/// `Some(T)` if `v` converts, else `None` (logged at debug).
pub fn try_convert<T: DeserializeOwned>(v: Value) -> Option<T> {
    convert(v)
}

pub fn opt<'de, D: Deserializer<'de>, T: DeserializeOwned>(d: D) -> Result<Option<T>, D::Error> {
    Ok(Option::<Value>::deserialize(d)?.and_then(convert))
}

/// `T: Default`: invalid or null → default.
pub fn or_default<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(
    d: D,
) -> Result<T, D::Error> {
    Ok(Option::<Value>::deserialize(d)?
        .and_then(convert)
        .unwrap_or_default())
}

/// `Vec<T>`: invalid elements skipped.
pub fn vec<'de, D: Deserializer<'de>, T: DeserializeOwned>(d: D) -> Result<Vec<T>, D::Error> {
    Ok(vec_from_value(Value::deserialize(d)?))
}

/// `Option<Vec<T>>`: invalid elements skipped; null/non-array → `None`.
pub fn opt_vec<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    d: D,
) -> Result<Option<Vec<T>>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Array(items) => Some(items.into_iter().filter_map(convert).collect()),
        _ => None,
    })
}

/// `Option<BTreeMap<String, T>>`: invalid entries skipped.
pub fn opt_map<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    d: D,
) -> Result<Option<BTreeMap<String, T>>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Object(m) => Some(
            m.into_iter()
                .filter_map(|(k, v)| convert(v).map(|t| (k, t)))
                .collect(),
        ),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::{Arc, Mutex};

    use serde_json::json;

    use super::*;

    #[derive(Clone, Default)]
    struct Buf(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Buf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[derive(Debug, Deserialize)]
    struct E {
        #[serde(rename = "_id")]
        _id: String,
        _n: u32,
    }

    /// The warn lines `counted` writes for `v`. The subscriber takes every
    /// level: a lower maximum would make the callsites of concurrent tests
    /// that capture debug lines (`json_error`) skip them.
    fn logged(v: Value) -> (Counted<E>, Vec<String>) {
        let buf = Buf::default();
        let w = buf.clone();
        let sub = tracing_subscriber::fmt()
            .with_writer(move || w.clone())
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .without_time()
            .finish();
        let c = tracing::subscriber::with_default(sub, || counted::<E>(v));
        let out = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        let warn = out.lines().filter(|l| l.contains("WARN"));
        (c, warn.map(str::to_owned).collect())
    }

    /// A 4 MiB `_id` on an element that does not parse writes a short line
    /// with its length; a short id is logged itself.
    #[test]
    fn counted_logs_a_bounded_id() {
        let long = "i".repeat(4 << 20);
        let (c, lines) = logged(json!([
            {"_id": long, "_n": "bad"},
            {"_id": "short-id-1", "_n": "bad"},
            {"_id": "ok", "_n": 1},
            {"_n": "bad"},
        ]));
        assert_eq!((c.items.len(), c.raw_len, c.dropped), (1, 4, 3));
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines[0].len() < 200, "{} bytes", lines[0].len());
        assert!(lines[0].contains("id_len=4194304"), "{}", lines[0]);
        assert!(!lines[0].contains("iiii"), "{}", lines[0]);
        assert!(lines[1].contains("id=\"short-id-1\""), "{}", lines[1]);
        assert!(lines[2].contains("id=\"?\""), "{}", lines[2]);
        // At exactly 64 bytes the id is still logged; one byte more, only its length.
        let at = "j".repeat(64);
        let over = "k".repeat(65);
        let (_, lines) = logged(json!([{"_id": at, "_n": "x"}, {"_id": over, "_n": "x"}]));
        assert!(lines[0].contains(&format!("id=\"{at}\"")), "{}", lines[0]);
        assert!(
            lines[1].contains("id_len=65") && !lines[1].contains("kkk"),
            "{}",
            lines[1]
        );
    }
}
