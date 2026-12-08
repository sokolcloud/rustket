//! A `serde_json::Error` rendered without anything taken from the parsed
//! payload, for logs and error texts.
//!
//! serde's messages quote the offending value (`invalid type: string "…"`),
//! name unknown fields and variants as the server sent them, and carry the
//! text of custom errors that `Deserialize` impls may build from a value.
//! [`SafeJsonError`] keeps only what comes from our own types and from
//! serde: the kind of mismatch, the kind of the unexpected value, the
//! expected type, our field and variant names, serde's category and the
//! position.
//!
//! The rule trusts two things to be ours: the visitor's `expecting` text and
//! a field name in `missing field`/`duplicate field`. A `Deserialize` impl on
//! server data must therefore never build a custom error that mimics serde's
//! own shapes from a value (`invalid type: …, expected <value>`,
//! ``missing field `<value>` ``): use a fixed text.

use std::fmt;

use serde_json::error::Category;

/// Messages without payload text: serde_json's syntax and EOF errors, the
/// fixed custom errors of serde and of our own `Deserialize` impls.
const FIXED: &[&str] = &[
    "EOF while parsing a list",
    "EOF while parsing an object",
    "EOF while parsing a string",
    "EOF while parsing a value",
    "expected `:`",
    "expected `,` or `]`",
    "expected `,` or `}`",
    "expected ident",
    "expected value",
    "expected `\"`",
    "invalid escape",
    "invalid number",
    "number out of range",
    "invalid unicode code point",
    "control character (\\u0000-\\u001F) found while parsing a string",
    "key must be a string",
    "invalid value: expected key to be a number in quotes",
    "float key must be finite (got NaN or +/-inf)",
    "lone leading surrogate in hex escape",
    "trailing comma",
    "trailing characters",
    "unexpected end of hex escape",
    "recursion limit exceeded",
    "value is missing",
    "can only flatten structs and maps",
    "i128 is not supported",
    "u128 is not supported",
    "cannot deserialize `!`",
    "overflow deserializing Duration",
    "overflow deserializing SystemTime",
    "overflow deserializing SystemTime epoch offset",
    // `bound::GateError::fixed_text`.
    "record refused",
    "invalid record",
    // `RcDate`, `TextObject`.
    "invalid date",
    "timestamp out of range",
    "timestamp is not finite",
    "expected a text object",
];

/// The kinds of `serde::de::Unexpected` as serde (and serde_json, `null`)
/// print them; what follows a kind is the value.
const UNEXPECTED: &[&str] = &[
    "boolean",
    "integer",
    "floating point",
    "character",
    "string",
    "byte array",
    "unit value",
    "null",
    "Option value",
    "newtype struct",
    "sequence",
    "map",
    "enum",
    "unit variant",
    "newtype variant",
    "tuple variant",
    "struct variant",
];

/// Longest name of ours that is kept (a field, a type).
const NAME_LIMIT: usize = 64;
/// Longest "expected …" text kept.
const EXPECTED_LIMIT: usize = 200;

/// Renders a [`serde_json::Error`] without payload text (see the module
/// docs): `error = %SafeJsonError(&e)`.
#[derive(Clone, Copy)]
pub struct SafeJsonError<'a>(pub &'a serde_json::Error);

impl fmt::Display for SafeJsonError<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let e = self.0;
        let category = match e.classify() {
            Category::Io => "io",
            Category::Syntax => "syntax",
            Category::Data => "data",
            Category::Eof => "eof",
        };
        if e.classify() == Category::Io {
            match e.io_error_kind() {
                Some(kind) => write!(f, "I/O error: {kind}")?,
                None => f.write_str("I/O error")?,
            }
        } else {
            let full = e.to_string();
            let msg = if e.line() == 0 {
                full.as_str()
            } else {
                let suffix = format!(" at line {} column {}", e.line(), e.column());
                full.strip_suffix(suffix.as_str()).unwrap_or(&full)
            };
            write_message(f, msg)?;
        }
        write!(f, " ({category}")?;
        if e.line() != 0 {
            write!(f, " at line {} column {}", e.line(), e.column())?;
        }
        f.write_str(")")
    }
}

impl fmt::Debug for SafeJsonError<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// The message of a data, syntax or EOF error, shape by shape.
fn write_message(f: &mut fmt::Formatter<'_>, msg: &str) -> fmt::Result {
    if FIXED.contains(&msg) {
        return f.write_str(msg);
    }
    // `invalid type: {unexpected}, expected {expected}`; the unexpected
    // value may itself hold ", expected ", ours does not.
    for what in ["invalid type", "invalid value"] {
        if let Some(rest) = msg.strip_prefix(what).and_then(|r| r.strip_prefix(": ")) {
            return match rest.rsplit_once(", expected ") {
                Some((unexpected, expected)) => write!(
                    f,
                    "{what}: {}, expected {}",
                    unexpected_kind(unexpected),
                    capped(expected)
                ),
                None => f.write_str(what),
            };
        }
    }
    // `invalid length {n}, expected {expected}`.
    if let Some(rest) = msg.strip_prefix("invalid length ") {
        return with_expected(f, "invalid length", rest);
    }
    // `unknown variant `{sent}`, expected {ours}` or `…, there are no
    // variants`; the same for fields.
    for (what, none) in [
        ("unknown variant", "there are no variants"),
        ("unknown field", "there are no fields"),
    ] {
        if let Some(rest) = msg.strip_prefix(what).and_then(|r| r.strip_prefix(" `")) {
            if rest.ends_with(&format!("`, {none}")) {
                return write!(f, "{what}, {none}");
            }
            return with_expected(f, what, rest);
        }
    }
    // `missing field `{ours}``, `duplicate field `{ours}``.
    for what in ["missing field", "duplicate field"] {
        if let Some(name) = msg
            .strip_prefix(what)
            .and_then(|r| r.strip_prefix(" `"))
            .and_then(|r| r.strip_suffix('`'))
        {
            return if is_name(name) {
                write!(f, "{what} `{name}`")
            } else {
                f.write_str(what)
            };
        }
    }
    // serde's messages that name one of our types.
    if let Some(name) = msg.strip_prefix("data did not match any variant of untagged enum ") {
        return if is_name(name) {
            write!(f, "data did not match any variant of untagged enum {name}")
        } else {
            f.write_str("data did not match any variant of an untagged enum")
        };
    }
    if let Some(name) = msg
        .strip_prefix("no variant of enum ")
        .and_then(|r| r.strip_suffix(" found in flattened data"))
    {
        return if is_name(name) {
            write!(f, "no variant of enum {name} found in flattened data")
        } else {
            f.write_str("no variant of an enum found in flattened data")
        };
    }
    // Any other custom error may have been built from a value.
    f.write_str("custom error")
}

/// `{what}, expected {expected}` from `{payload}, expected {expected}`.
fn with_expected(f: &mut fmt::Formatter<'_>, what: &str, rest: &str) -> fmt::Result {
    match rest.rsplit_once(", expected ") {
        Some((_, expected)) => write!(f, "{what}, expected {}", capped(expected)),
        None => f.write_str(what),
    }
}

/// The kind of an unexpected value, without the value.
fn unexpected_kind(unexpected: &str) -> &'static str {
    UNEXPECTED
        .iter()
        .find(|k| {
            unexpected == **k
                || unexpected
                    .strip_prefix(**k)
                    .is_some_and(|r| r.starts_with(' '))
        })
        .copied()
        .unwrap_or("value")
}

/// A field or type name as our definitions spell them.
fn is_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= NAME_LIMIT
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '$' | '-' | '.' | '@'))
}

/// `expected` comes from our visitors; capped and without control
/// characters all the same.
fn capped(expected: &str) -> String {
    expected
        .chars()
        .take(EXPECTED_LIMIT)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// Test support: what the events logged inside `f` (on this thread) record,
/// one line per event (its level, then `field=value` pairs), so tests can
/// check a log site quotes no payload.
///
/// One subscriber for the whole test binary, set once as the global default
/// and keeping only the events of threads inside this function. A scoped
/// subscriber per test let a callsite first reached on another thread, while
/// that subscriber was the only one, cache "never interested" and lose the
/// test's lines.
#[cfg(test)]
pub(crate) fn captured_logs(f: impl FnOnce()) -> String {
    use std::fmt::Write;
    use std::sync::{Mutex, Once};
    use std::thread::{self, ThreadId};

    use tracing::span;

    /// The lines of each thread inside `captured_logs`.
    static LINES: Mutex<Vec<(ThreadId, String)>> = Mutex::new(Vec::new());
    static INSTALL: Once = Once::new();

    struct Capture;
    struct Fields<'a>(&'a mut String);

    impl tracing::field::Visit for Fields<'_> {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            let _ = write!(self.0, "{}={value:?} ", field.name());
        }
    }

    impl tracing::Subscriber for Capture {
        fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
            true
        }
        fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
            span::Id::from_u64(1)
        }
        fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
        fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
        fn event(&self, event: &tracing::Event<'_>) {
            let me = thread::current().id();
            if let Ok(mut lines) = LINES.lock()
                && let Some((_, out)) = lines.iter_mut().find(|(t, _)| *t == me)
            {
                let _ = write!(out, "{} ", event.metadata().level());
                event.record(&mut Fields(out));
                out.push('\n');
            }
        }
        fn enter(&self, _: &span::Id) {}
        fn exit(&self, _: &span::Id) {}
    }

    INSTALL.call_once(|| {
        let _ = tracing::subscriber::set_global_default(Capture);
    });
    // A registration that raced the installation may have cached "never".
    tracing::callsite::rebuild_interest_cache();
    let me = thread::current().id();
    if let Ok(mut lines) = LINES.lock() {
        lines.push((me, String::new()));
    }
    f();
    let Ok(mut lines) = LINES.lock() else {
        return String::new();
    };
    match lines.iter().position(|(t, _)| *t == me) {
        Some(i) => lines.swap_remove(i).1,
        None => String::new(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::BTreeMap;

    use serde::Deserialize;
    use serde_json::{Value, json};

    use super::*;
    use crate::RcDate;

    const MARK: &str = "SECRETMARK";

    fn render(e: &serde_json::Error) -> String {
        let text = SafeJsonError(e).to_string();
        assert!(!text.contains(MARK), "{text:?} (from {e})");
        assert!(!text.contains("4242"), "{text:?} (from {e})");
        text
    }

    fn from_value<T: serde::de::DeserializeOwned>(v: Value) -> String {
        render(&serde_json::from_value::<T>(v).err().unwrap())
    }

    fn from_str<T: serde::de::DeserializeOwned>(s: &str) -> String {
        render(&serde_json::from_str::<T>(s).err().unwrap())
    }

    #[derive(Debug, Deserialize)]
    #[allow(dead_code)]
    struct Msg {
        #[serde(rename = "_id")]
        id: String,
        count: u32,
        kind: Kind,
        #[serde(default)]
        ts: Option<RcDate>,
    }

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "lowercase")]
    enum Kind {
        Text,
        Image,
    }

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct Strict {
        a: u32,
    }

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Empty {}

    #[derive(Debug, Deserialize)]
    #[allow(dead_code)]
    struct Pair(u32, u32);

    #[derive(Debug, Deserialize)]
    #[serde(untagged)]
    #[allow(dead_code)]
    enum Either {
        A(u32),
        B { b: bool },
    }

    #[derive(Debug, Deserialize)]
    enum NoVariants {}

    #[derive(Debug, Deserialize)]
    #[serde(tag = "t")]
    #[allow(dead_code)]
    enum Tagged {
        One { x: u32 },
    }

    #[test]
    fn invalid_type_keeps_the_kinds_not_the_value() {
        let text = from_value::<Msg>(json!({"_id": "x", "count": MARK, "kind": "text"}));
        assert_eq!(text, "invalid type: string, expected u32 (data)");
        // A string that looks like the end of the message.
        let tricky = format!("{MARK}\", expected {MARK}");
        let text = from_value::<Msg>(json!({"_id": "x", "count": tricky, "kind": "text"}));
        assert_eq!(text, "invalid type: string, expected u32 (data)");
        let text = from_value::<Msg>(json!({"_id": 4242, "count": 1, "kind": "text"}));
        assert_eq!(text, "invalid type: integer, expected a string (data)");
        let text = from_value::<u32>(json!(4242.5));
        assert_eq!(text, "invalid type: floating point, expected u32 (data)");
        let text = from_value::<String>(json!(true));
        assert_eq!(text, "invalid type: boolean, expected a string (data)");
        let text = from_value::<String>(json!({ MARK: [MARK] }));
        assert_eq!(text, "invalid type: map, expected a string (data)");
        let text = from_value::<String>(Value::Null);
        assert_eq!(text, "invalid type: null, expected a string (data)");
        // From text: with a position.
        let text = from_str::<Msg>(&format!(r#"{{"_id": "x", "count": "{MARK}"}}"#));
        assert_eq!(
            text,
            "invalid type: string, expected u32 (data at line 1 column 34)"
        );
        let text = from_str::<char>(&format!("\"{MARK}\""));
        assert_eq!(
            text,
            "invalid value: string, expected a character (data at line 1 column 12)"
        );
    }

    #[test]
    fn invalid_value_keeps_the_expected_text() {
        let text = from_value::<u8>(json!(4242));
        assert_eq!(text, "invalid value: integer, expected u8 (data)");
        let text = from_value::<char>(json!(MARK));
        assert_eq!(text, "invalid value: string, expected a character (data)");
    }

    #[test]
    fn invalid_length_drops_the_length() {
        let text = from_value::<Pair>(json!([MARK.len()]));
        assert_eq!(
            text,
            "invalid length, expected tuple struct Pair with 2 elements (data)"
        );
        let text = from_value::<[u8; 2]>(json!([1, 2, 3, 4242]));
        assert!(text.starts_with("invalid length, expected"), "{text}");
    }

    #[test]
    fn unknown_variant_drops_what_the_server_sent() {
        let text = from_value::<Kind>(json!(MARK));
        assert_eq!(text, "unknown variant, expected `text` or `image` (data)");
        let tricky = format!("{MARK}`, expected {MARK}");
        let text = from_value::<Kind>(json!(tricky));
        assert_eq!(text, "unknown variant, expected `text` or `image` (data)");
        let text = from_value::<NoVariants>(json!(MARK));
        assert_eq!(text, "unknown variant, there are no variants (data)");
        // Inside a struct, and in an internally tagged enum.
        let text = from_value::<Msg>(json!({"_id": "x", "count": 1, "kind": MARK}));
        assert_eq!(text, "unknown variant, expected `text` or `image` (data)");
        let text = from_value::<Tagged>(json!({"t": MARK, "x": 1}));
        assert_eq!(text, "unknown variant, expected `One` (data)");
    }

    #[test]
    fn unknown_field_drops_what_the_server_sent() {
        let text = from_value::<Strict>(json!({"a": 1, MARK: 2}));
        assert_eq!(text, "unknown field, expected `a` (data)");
        let text = from_value::<Empty>(json!({ MARK: 1 }));
        assert_eq!(text, "unknown field, there are no fields (data)");
        let text = from_str::<Strict>(&format!(r#"{{"a": 1, "{MARK}`, expected {MARK}": 2}}"#));
        assert!(
            text.starts_with("unknown field, expected `a` (data at line 1"),
            "{text}"
        );
    }

    #[test]
    fn missing_and_duplicate_fields_keep_our_names() {
        let text = from_value::<Msg>(json!({"_id": MARK, "kind": "text"}));
        assert_eq!(text, "missing field `count` (data)");
        let text = from_value::<RcDate>(json!({ MARK: 1 }));
        assert_eq!(text, "missing field `$date` (data)");
        let text = from_str::<Strict>(r#"{"a": 1, "a": 4242}"#);
        assert_eq!(text, "duplicate field `a` (data at line 1 column 12)");
        let text = from_value::<Tagged>(json!({ "x": MARK }));
        assert_eq!(text, "missing field `t` (data)");
    }

    #[test]
    fn custom_errors_keep_only_fixed_texts() {
        // RcDate's own errors.
        let text = from_value::<RcDate>(json!(MARK));
        assert_eq!(text, "invalid date (data)");
        let text = from_value::<RcDate>(json!({"$date": f64::MAX}));
        assert_eq!(text, "timestamp out of range (data)");
        // ServerUrl builds its error from the value.
        let text = from_value::<crate::ServerUrl>(json!(format!("ftp://{MARK}:{MARK}@x")));
        assert_eq!(text, "custom error (data)");
        let text = from_value::<Either>(json!(MARK));
        assert_eq!(
            text,
            "data did not match any variant of untagged enum Either (data)"
        );
        // Any custom message.
        #[derive(Debug)]
        struct Custom;
        impl<'de> Deserialize<'de> for Custom {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let s = String::deserialize(d)?;
                Err(serde::de::Error::custom(format!("bad {s}")))
            }
        }
        assert_eq!(from_value::<Custom>(json!(MARK)), "custom error (data)");
        // A custom text that ends like a position.
        let s = format!("{MARK} at line 3 column 4");
        assert_eq!(
            from_value::<Custom>(json!(s)),
            "custom error (data at line 3 column 4)"
        );
    }

    #[test]
    fn syntax_and_eof_errors_keep_their_text_and_position() {
        let text = from_str::<Value>(&format!("{{\"{MARK}\": 1,}}"));
        assert_eq!(text, "trailing comma (syntax at line 1 column 18)");
        let text = from_str::<Value>(&format!("[\"{MARK}\" \"{MARK}\"]"));
        assert_eq!(text, "expected `,` or `]` (syntax at line 1 column 15)");
        let text = from_str::<Value>(&format!("\"{MARK}"));
        assert_eq!(text, "EOF while parsing a string (eof at line 1 column 11)");
        let text = from_str::<Value>(&format!("\"{MARK}\\q\""));
        assert_eq!(text, "invalid escape (syntax at line 1 column 13)");
        let text = from_str::<Value>(&format!("\"{MARK}\\ud800\""));
        assert!(text.contains("(syntax at line 1"), "{text}");
        let text = from_str::<Value>("1e999999");
        assert!(text.starts_with("number out of range (syntax"), "{text}");
        let text = from_str::<Value>(&format!("{} {MARK}", "1"));
        assert!(text.starts_with("trailing characters (syntax"), "{text}");
        let deep = "[".repeat(200);
        let text = from_str::<Value>(&deep);
        assert!(
            text.starts_with("recursion limit exceeded (syntax"),
            "{text}"
        );
        let text = from_str::<BTreeMap<u32, u32>>(&format!("{{\"{MARK}\": 1}}"));
        assert!(
            text.starts_with("invalid value: expected key to be a number in quotes")
                || text.starts_with("invalid number"),
            "{text}"
        );
    }

    #[test]
    fn nested_and_long_payloads_stay_out() {
        let long = MARK.repeat(10_000);
        let text = from_value::<Msg>(json!({"_id": "x", "count": long, "kind": "text"}));
        assert_eq!(text, "invalid type: string, expected u32 (data)");
        let text =
            from_value::<Vec<Msg>>(json!([{"_id": "x", "count": 1, "kind": [MARK, {MARK: MARK}]}]));
        assert_eq!(
            text,
            "invalid type: sequence, expected string or map (data)"
        );
        // Control and escaped non-ASCII characters in the value.
        let text = from_str::<u32>(&format!("\"{MARK}\\u0000\\u202e\\n\""));
        assert_eq!(
            text,
            "invalid type: string, expected u32 (data at line 1 column 26)"
        );
        let text = from_value::<Kind>(json!(format!("{MARK}\u{202e}\n")));
        assert_eq!(text, "unknown variant, expected `text` or `image` (data)");
    }

    #[test]
    fn io_errors_keep_only_the_kind() {
        struct Failing;
        impl std::io::Read for Failing {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other(MARK))
            }
        }
        let e = serde_json::from_reader::<_, Value>(Failing).err().unwrap();
        assert_eq!(render(&e), "I/O error: other error (io)");
    }

    /// The log sites of `models::lenient` quote nothing of the payload.
    #[test]
    fn lenient_logs_quote_no_payload() {
        use crate::models::lenient::{Counted, counted, vec_from_value};
        let logged = captured_logs(|| {
            let list: Counted<u32> = counted(json!([{"_id": "a1", "x": MARK}, MARK, 7]));
            assert_eq!(list.items, [7]);
            assert!(vec_from_value::<u32>(json!([MARK, 7])) == [7]);
            assert!(vec_from_value::<u32>(json!(MARK)).is_empty());
        });
        assert!(!logged.contains(MARK), "{logged}");
        assert!(logged.contains("skipping invalid list element"), "{logged}");
        assert!(logged.contains("dropping invalid value"), "{logged}");
        assert!(logged.contains("kind=\"string\""), "{logged}");
        assert!(
            logged.contains("invalid type: string, expected u32"),
            "{logged}"
        );
    }
}
