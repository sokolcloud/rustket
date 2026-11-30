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

// Used by the room list and timeline conversions of later slices.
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
