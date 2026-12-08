//! Lenient deserialisers: one malformed nested value must not reject a whole
//! message, room or list. Invalid values are dropped (logged at debug level).

use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::{RcDate, SafeJsonError};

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
    /// Elements in the server response, including refused and dropped ones.
    pub raw_len: usize,
    /// Elements the client's bounds kept out (never a reason to reset
    /// anything: the element was valid as far as it was read).
    pub refused: usize,
    /// Elements that failed to parse and were skipped.
    pub dropped: usize,
    /// The oldest `ts` of every element read, refused and dropped ones
    /// included ([`raw_time`]).
    pub raw_oldest_ts: Option<RcDate>,
    /// The newest `_updatedAt` of every element read, refused and dropped
    /// ones included ([`raw_time`]).
    pub raw_newest_updated: Option<RcDate>,
}

impl<T> Default for Counted<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            raw_len: 0,
            refused: 0,
            dropped: 0,
            raw_oldest_ts: None,
            raw_newest_updated: None,
        }
    }
}

impl<T> Counted<T> {
    /// Takes the raw times of one element into account.
    pub(crate) fn note_times(&mut self, ts: Option<RcDate>, updated: Option<RcDate>) {
        if let Some(ts) = ts {
            self.raw_oldest_ts = Some(self.raw_oldest_ts.map_or(ts, |o| o.min(ts)));
        }
        if let Some(u) = updated {
            self.raw_newest_updated = Some(self.raw_newest_updated.map_or(u, |o| o.max(u)));
        }
    }
}

/// Longest raw time taken from an element: a date string of at most this
/// many bytes, or `{"$date": ms}` of at most this JSON size.
pub(crate) const RAW_TIME_MAX: usize = 255;

/// A raw time (`ts`, `_updatedAt`) as the transport takes it from any
/// element: a string of at most [`RAW_TIME_MAX`] bytes or a small object
/// (`{"$date": ms}`) that [`RcDate`] reads; anything else is `None`.
pub(crate) fn raw_time(v: &Value) -> Option<RcDate> {
    let small = match v {
        Value::String(s) => s.len() <= RAW_TIME_MAX,
        Value::Object(_) => crate::bound::raw_json_size(v, RAW_TIME_MAX, 2).is_some(),
        _ => false,
    };
    if small {
        RcDate::deserialize(v).ok()
    } else {
        None
    }
}

/// Longest element `_id` a drop log line quotes; a longer one is logged by
/// its length.
const LOGGED_ID_MAX: usize = 64;

/// The `_id` of a list element as its drop is logged, kept on the stack: the
/// element itself is consumed by the parse.
pub(crate) enum LoggedId {
    Missing,
    Short([u8; LOGGED_ID_MAX], usize),
    Long(usize),
}

impl LoggedId {
    pub(crate) fn of(item: &Value) -> Self {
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

    /// Logs the drop of an element of type `T` that failed with `e`.
    pub(crate) fn log_skipped<T>(&self, e: &serde_json::Error) {
        let ty = std::any::type_name::<T>();
        let error = SafeJsonError(e);
        match self {
            LoggedId::Long(id_len) => {
                tracing::warn!(id_len, ty, %error, "skipping invalid list element");
            }
            LoggedId::Short(buf, len) => {
                let id = std::str::from_utf8(&buf[..*len]).unwrap_or("?");
                tracing::warn!(id, ty, %error, "skipping invalid list element");
            }
            LoggedId::Missing => {
                tracing::warn!(id = "?", ty, %error, "skipping invalid list element");
            }
        }
    }
}

/// Warn lines one list writes for its skipped elements before it sums the
/// rest up in one line ([`DropLog`]).
pub(crate) const LOGGED_DROPS: usize = 5;

/// The warn lines of one list's skipped elements: the first
/// [`LOGGED_DROPS`] get their own line, the others one summary line with the
/// list's counts ([`DropLog::finish`]). A refusal by the gate is logged by
/// the gate at debug level and takes no line here.
#[derive(Default)]
pub(crate) struct DropLog {
    lines: usize,
    unlogged: usize,
}

impl DropLog {
    /// Whether the next skipped element gets its own warn line.
    pub(crate) fn take_line(&mut self) -> bool {
        if self.lines < LOGGED_DROPS {
            self.lines += 1;
            true
        } else {
            self.unlogged += 1;
            false
        }
    }

    /// The summary line of a list of `T`, when lines were left out.
    pub(crate) fn finish<T>(&self, refused: usize, dropped: usize) {
        if self.unlogged > 0 {
            let ty = std::any::type_name::<T>();
            let unlogged = self.unlogged;
            tracing::warn!(ty, refused, dropped, unlogged, "skipped more list elements");
        }
    }
}

/// Parses a top-level list (messages, rooms, …), skipping invalid elements.
/// Drops are logged at warn level with the element `_id` (its length when it
/// is over 64 bytes) and the error without payload text ([`SafeJsonError`]),
/// never content; the first [`LOGGED_DROPS`] of the list, then one summary
/// line. An element the gate refuses (a nested `Message`'s
/// [`crate::bound::is_refusal`]) counts as `refused`; the raw times are taken
/// from every element.
pub fn counted<T: DeserializeOwned>(v: Value) -> Counted<T> {
    let items = match v {
        Value::Array(items) => items,
        _ => Vec::new(),
    };
    let mut out = Counted {
        raw_len: items.len(),
        items: Vec::with_capacity(items.len()),
        ..Counted::default()
    };
    let mut log = DropLog::default();
    for item in items {
        out.note_times(
            item.get("ts").and_then(raw_time),
            item.get("_updatedAt").and_then(raw_time),
        );
        let id = LoggedId::of(&item);
        match serde_json::from_value(item) {
            Ok(t) => out.items.push(t),
            Err(e) if crate::bound::is_refusal(&e) => out.refused += 1,
            Err(e) => {
                out.dropped += 1;
                if log.take_line() {
                    id.log_skipped::<T>(&e);
                }
            }
        }
    }
    log.finish::<T>(out.refused, out.dropped);
    out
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

    use serde_json::json;

    use super::*;

    #[derive(Debug, Deserialize)]
    struct E {
        #[serde(rename = "_id")]
        _id: String,
        _n: u32,
    }

    /// The warn lines `counted` writes for `v`, through the test binary's
    /// one capture subscriber (`json_error::captured_logs`).
    fn logged(v: Value) -> (Counted<E>, Vec<String>) {
        let mut c = None;
        let out = crate::json_error::captured_logs(|| c = Some(counted::<E>(v)));
        let warn = out.lines().filter(|l| l.starts_with("WARN"));
        (c.unwrap(), warn.map(str::to_owned).collect())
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

    /// The first five drops of a list get a warn line each, the rest one
    /// summary line with the counts.
    #[test]
    fn counted_logs_five_drops_then_a_summary() {
        let items: Vec<Value> = (0..12)
            .map(|i| json!({"_id": format!("bad{i}"), "_n": "x"}))
            .collect();
        let (c, lines) = logged(Value::Array(items));
        assert_eq!(c.dropped, 12);
        assert_eq!(lines.len(), 6, "{lines:?}");
        assert!(lines[5].contains("dropped=12"), "{}", lines[5]);
    }
}
