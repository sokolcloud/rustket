//! Localisable text. The core computes i18n keys, not sentences; the facade
//! passes the key and its named arguments (named as in the desktop locale
//! files, `%{text}`, `%{author}`, …), and the host looks the key up.
//!
//! A plural group crosses as its base key plus a [`TextValue::Count`]
//! argument (`typing.and_others` with `count`), never with a `_one`/`_many`
//! suffix: the host's plural rules pick the form.

use std::borrow::Cow;
use std::fmt;

/// An i18n key with its arguments. An argument may itself be localised ("You:
/// %{text}" wraps the key of the body).
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct LocalizedText {
    pub key: String,
    pub args: Vec<TextArg>,
}

/// A named argument of a [`LocalizedText`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct TextArg {
    pub name: String,
    pub value: TextValue,
}

/// The value of a [`TextArg`]. Recursive through [`LocalizedText`].
#[derive(Clone, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum TextValue {
    /// Text inserted as is (a name, a message preview).
    Text { value: String },
    /// A number; the argument that selects the plural form.
    Count { value: i64 },
    /// Another localised text.
    Localized { value: LocalizedText },
}

/// Debug output never shows inserted text: it may be a message body.
impl fmt::Debug for TextValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text { value } => write!(f, "Text(<{} chars>)", value.chars().count()),
            Self::Count { value } => write!(f, "Count({value})"),
            Self::Localized { value } => f.debug_tuple("Localized").field(value).finish(),
        }
    }
}

/// A title that is either localised (a fixed section) or the server's own
/// text (a user-defined group name).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum TextLabel {
    Localized { text: LocalizedText },
    Verbatim { text: String },
}

// Not every builder is used by every conversion.
#[allow(dead_code)]
impl LocalizedText {
    pub(crate) fn new(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            args: Vec::new(),
        }
    }

    pub(crate) fn arg(mut self, name: impl Into<String>, value: TextValue) -> Self {
        self.args.push(TextArg {
            name: name.into(),
            value,
        });
        self
    }

    /// Adds a text argument.
    pub(crate) fn text(self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.arg(
            name,
            TextValue::Text {
                value: value.into(),
            },
        )
    }

    /// Adds the count argument of a plural group.
    pub(crate) fn count(self, name: impl Into<String>, value: i64) -> Self {
        self.arg(name, TextValue::Count { value })
    }

    /// Adds a localised argument.
    pub(crate) fn localized(self, name: impl Into<String>, value: LocalizedText) -> Self {
        self.arg(name, TextValue::Localized { value })
    }
}

#[allow(dead_code)]
impl TextLabel {
    pub(crate) fn key(key: impl Into<String>) -> Self {
        Self::Localized {
            text: LocalizedText::new(key),
        }
    }

    /// The server's text, with bidi controls removed ([`sanitize_bidi`]).
    pub(crate) fn verbatim(text: &str) -> Self {
        Self::Verbatim {
            text: sanitize_bidi(text).into_owned(),
        }
    }
}

/// The longest name or one-line label a record carries, in characters (a
/// user's or room's name, an attachment's title); see [`label`].
pub(crate) const MAX_LABEL: usize = 300;

/// The longest line of server text a record carries, in characters (a
/// room's topic, a system message's text argument); see [`label`].
pub(crate) const MAX_LINE: usize = 1000;

/// The longest identifier a record carries, in bytes (a message, user or
/// reaction key). Rocket.Chat's own ids have 17 characters, ObjectIds 24;
/// an id cannot be cut, so a longer one is not used at all.
pub(crate) const MAX_ID_LEN: usize = 255;

/// `s` as a one-line label: bidi controls removed, runs of white space
/// collapsed to one space, trimmed, and at most `max_chars` characters, the
/// last of them `…` when it was cut. It reads at most `16 * max_chars` bytes
/// of `s`; what lies past that counts as cut. A label of which nothing is
/// shown (white space and bidi controls only, as far as it reads) is empty,
/// even when it was cut.
pub(crate) fn label(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let read = max_chars.saturating_mul(16);
    let mut cut = s.len() > read;
    let head = if cut { cut_at(s, read) } else { s };
    let mut out = String::new();
    let mut count = 0;
    'words: for word in head.split_whitespace() {
        let mut chars = word.chars().filter(|c| !is_bidi_control(*c)).peekable();
        if chars.peek().is_none() {
            continue;
        }
        if !out.is_empty() {
            if count == max_chars {
                cut = true;
                break;
            }
            out.push(' ');
            count += 1;
        }
        for c in chars {
            if count == max_chars {
                cut = true;
                break 'words;
            }
            out.push(c);
            count += 1;
        }
    }
    // Nothing shown is nothing cut: a label of only white space or bidi
    // controls is empty, however long.
    if cut && !out.is_empty() {
        if count == max_chars {
            out.pop();
        }
        out.push('…');
    }
    out
}

/// `s` cut to at most `max` bytes, at a character boundary.
pub(crate) fn cut_at(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// How much of a value a blank test or a trim reads: the most a text can
/// show (`rich::MAX_TEXT_WEIGHT`). A value whose first this many bytes are
/// white space counts as blank, whatever follows.
pub(crate) const BLANK_READ: usize = 256 * 1024;

/// Whether `s` is blank as far as [`BLANK_READ`] reaches: a megabyte of
/// white space is not trimmed whole.
pub(crate) fn is_blank_text(s: &str) -> bool {
    cut_at(s, BLANK_READ).trim().is_empty()
}

/// `s` without its leading white space, of which at most [`BLANK_READ`]
/// bytes are read (more of it stays).
pub(crate) fn trim_start_bounded(s: &str) -> &str {
    let head = cut_at(s, BLANK_READ);
    &s[head.len() - head.trim_start().len()..]
}

/// `s` without the white space at its ends, reading at most [`BLANK_READ`]
/// bytes at each end (more of it stays).
pub(crate) fn trim_bounded(s: &str) -> &str {
    let s = trim_start_bounded(s);
    let mut from = s.len().saturating_sub(BLANK_READ);
    while !s.is_char_boundary(from) {
        from += 1;
    }
    let tail = &s[from..];
    &s[..s.len() - (tail.len() - tail.trim_end().len())]
}

pub(crate) fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// Removes bidi embedding, override and isolate controls, which can make a
/// name or a preview render reversed or spoof another text ("\u{202E}gnp.exe").
/// Apply it to server-controlled single-line labels: names, site names,
/// previews. The same filter as the desktop's `rustket_ui::widget::sanitize_bidi`
/// (that crate pulls in iced, so it is not a dependency here).
pub(crate) fn sanitize_bidi(text: &str) -> Cow<'_, str> {
    if text.chars().any(is_bidi_control) {
        Cow::Owned(text.chars().filter(|c| !is_bidi_control(*c)).collect())
    } else {
        Cow::Borrowed(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bidi_controls_are_removed() {
        assert_eq!(sanitize_bidi("\u{202E}gnp.exe"), "gnp.exe");
        assert_eq!(sanitize_bidi("a\u{2066}b\u{2069}c\u{202A}"), "abc");
        assert!(matches!(sanitize_bidi("plain ✓ שלום"), Cow::Borrowed(_)));
        assert_eq!(
            TextLabel::verbatim("\u{202D}Team"),
            TextLabel::Verbatim {
                text: "Team".into()
            }
        );
    }

    /// `attachment::label` before this round: the whole input flattened,
    /// then cut.
    fn old_label(s: &str) -> String {
        let flat = sanitize_bidi(s)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if flat.chars().count() <= MAX_LABEL {
            flat
        } else {
            let mut t: String = flat.chars().take(MAX_LABEL - 1).collect();
            t.push('…');
            t
        }
    }

    /// A label of only white space or bidi controls is empty, also when it
    /// is longer than `label` reads.
    #[test]
    fn long_blank_labels_are_empty() {
        for blank in [" ", "\u{202E}", " \u{2066}\t"] {
            let long = blank.repeat(16 * MAX_LABEL + 1);
            assert_eq!(label(&long, MAX_LABEL), "", "{blank:?}");
            assert_eq!(label(&format!("{long}x"), MAX_LABEL), "", "{blank:?}");
        }
        assert_eq!(label(&format!(" {}", "x".repeat(16 * MAX_LABEL)), 3), "xx…");
    }

    #[test]
    fn labels_are_one_bounded_line() {
        assert_eq!(label("abcdef", 4), "abc…");
        assert_eq!(label("abcd", 4), "abcd");
        assert_eq!(label("ab cd", 4), "ab …");
        assert_eq!(label(" \n\t  \u{3000}", 10), "");
        assert_eq!(label("\u{202E}ab\u{2066}  \n c\u{202C}", 10), "ab c");
        assert_eq!(label("\u{2067} \u{2069}", 10), "");
        assert_eq!(label("x", 0), "");
        // Far longer than what is read (160 bytes for 10 characters).
        assert_eq!(label(&"x".repeat(4 << 20), 10), "xxxxxxxxx…");
        let spaced = format!("ab{}cd", " ".repeat(1000));
        assert_eq!(
            label(&spaced, 10),
            "ab…",
            "what lies past the read limit counts as cut"
        );
        let wide = "é".repeat(4 << 20);
        assert_eq!(label(&wide, 3).chars().count(), 3);
        // Under the read limit, exactly what the old label gave.
        let inputs = [
            String::new(),
            "a".into(),
            "  a  b  ".into(),
            "\u{202E} x".into(),
            "a\u{202E} b\nc\td".into(),
            "x".repeat(299),
            "x".repeat(300),
            "x".repeat(301),
            "é".repeat(400),
            "🎉 ".repeat(160),
            format!("{} {}", "y".repeat(299), "z"),
            format!("{}\u{2066}", "w".repeat(300)),
            " ".repeat(4000) + "q",
        ];
        for s in &inputs {
            assert!(s.len() <= 16 * MAX_LABEL, "{}", s.len());
            assert_eq!(label(s, MAX_LABEL), old_label(s), "{s:?}");
        }
    }

    #[test]
    fn nested_text_and_redacted_debug() {
        let body = LocalizedText::new("preview.body").text("text", "secret body 4711");
        let you = LocalizedText::new("preview.you")
            .localized("text", body.clone())
            .count("count", 3);
        assert_eq!(you.args.len(), 2);
        assert_eq!(
            you.args[0].value,
            TextValue::Localized {
                value: body.clone()
            }
        );
        let debug = format!("{you:?}");
        assert!(!debug.contains("4711"), "{debug}");
        assert!(debug.contains("preview.body"), "{debug}");
        assert!(debug.contains("Count(3)"), "{debug}");
        assert_eq!(
            TextLabel::key("rooms.favorites"),
            TextLabel::Localized {
                text: LocalizedText::new("rooms.favorites")
            }
        );
    }
}
