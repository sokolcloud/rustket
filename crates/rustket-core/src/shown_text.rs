//! The rules for every text that is shown and that somebody else may have
//! written. The desktop applies them where a text is drawn
//! (`rustket_ui::widget::text`), the mobile facade where a record is built.
//!
//! - [`shown_text`]: what people write (messages, code, topics).
//! - [`shown_label`]: names, titles, labels and the text of a link.
//! - [`shown_name`]: a label on one line, as it stands in a sentence.
//! - [`is_blank`]: whether nothing of it would be seen.

use std::borrow::Cow;

use crate::files::is_format_char;

/// The controls that set the direction of the text after them: embeddings
/// and overrides (U+202A to U+202E), isolates (U+2066 to U+2069).
pub fn is_direction_control(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// The marks U+200E, U+200F and U+061C. Each counts as one letter of its
/// direction and is not seen. Hebrew and Arabic sentences need them beside
/// numbers and punctuation, so [`shown_text`] keeps them; but the first
/// letter of a line sets the direction of the whole line, so a name, a label
/// or the text of a link is shown without them ([`shown_label`]).
pub fn is_direction_mark(c: char) -> bool {
    matches!(c, '\u{200E}' | '\u{200F}' | '\u{061C}')
}

/// `text` as it is shown: without direction controls
/// ([`is_direction_control`]) and other control characters, and with a plain
/// `\n` for every other line or paragraph separator among the controls
/// (`\r\n`, `\r`, U+000B, U+000C, U+001C to U+001E, U+0085) and for U+2029.
/// Everything else stays: tabs, joiners, variation selectors, the marks of
/// [`is_direction_mark`]. A text that holds none of them is given back as it
/// came, not copied.
pub fn shown_text(text: &str) -> Cow<'_, str> {
    shown_cow(Cow::Borrowed(text))
}

/// [`shown_text`] of a text that may be owned: it is moved, not copied, when
/// nothing changes.
pub fn shown_cow(text: Cow<'_, str>) -> Cow<'_, str> {
    clean(text, false)
}

/// [`shown_text`] without the marks of [`is_direction_mark`] too: a name, a
/// title, a label, the text of a link.
pub fn shown_label(text: &str) -> Cow<'_, str> {
    label_cow(Cow::Borrowed(text))
}

/// [`shown_label`] of a text that may be owned, as [`shown_cow`].
pub fn label_cow(text: Cow<'_, str>) -> Cow<'_, str> {
    clean(text, true)
}

/// [`shown_label`] on one line: runs of white space are one space, none at
/// the ends. For a name inside a sentence or beside other words.
pub fn shown_name(name: &str) -> Cow<'_, str> {
    let label = shown_label(name);
    let mut after_space = true;
    let folds = label.chars().any(|c| {
        let folds = c.is_whitespace() && (after_space || c != ' ');
        after_space = c == ' ';
        folds
    });
    if folds || label.ends_with(' ') {
        return Cow::Owned(label.split_whitespace().collect::<Vec<_>>().join(" "));
    }
    label
}

/// Whether nothing of `text` is seen: white space, control and format
/// characters, and the letters that are drawn as nothing or as a gap.
pub fn is_blank(text: &str) -> bool {
    text.chars().all(|c| {
        c.is_whitespace()
            || c.is_control()
            || is_unseen(c)
            // The empty Braille pattern.
            || c == '\u{2800}'
    })
}

/// Whether `c` by itself is drawn as nothing: format characters and
/// Unicode's default-ignorable code points (`DerivedCoreProperties.txt`),
/// among them the Hangul fillers, some of which fonts draw as a gap.
pub fn is_unseen(c: char) -> bool {
    is_format_char(c)
        || matches!(c,
            '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{115F}' | '\u{1160}'
            | '\u{17B4}' | '\u{17B5}' | '\u{180B}'..='\u{180F}' | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{3164}'
            | '\u{FE00}'..='\u{FE0F}' | '\u{FEFF}' | '\u{FFA0}' | '\u{FFF0}'..='\u{FFF8}'
            | '\u{1BCA0}'..='\u{1BCA3}' | '\u{1D173}'..='\u{1D17A}'
            | '\u{E0000}'..='\u{E0FFF}')
}

fn clean(text: Cow<'_, str>, marks: bool) -> Cow<'_, str> {
    match first_change(text.as_bytes(), marks) {
        None => text,
        Some(at) => Cow::Owned(changed(&text, at, marks)),
    }
}

/// Where the first character stands that is replaced or left out (`marks`:
/// those of [`is_direction_mark`] too). One pass over the bytes: it runs for
/// every label on every rebuild of a view.
fn first_change(bytes: &[u8], marks: bool) -> Option<usize> {
    bytes.iter().enumerate().find_map(|(i, b)| {
        let hit = match b {
            b'\t' | b'\n' => false,
            0..=0x1F | 0x7F => true,
            0xC2 => matches!(bytes.get(i + 1), Some(0x80..=0x9F)),
            0xD8 => marks && bytes.get(i + 1) == Some(&0x9C),
            0xE2 => match (bytes.get(i + 1), bytes.get(i + 2)) {
                (Some(0x80), Some(0xA9..=0xAE)) | (Some(0x81), Some(0xA6..=0xA9)) => true,
                (Some(0x80), Some(0x8E | 0x8F)) => marks,
                _ => false,
            },
            _ => false,
        };
        hit.then_some(i)
    })
}

/// `text` with the characters from byte `at` on replaced or left out.
fn changed(text: &str, at: usize, marks: bool) -> String {
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..at]);
    let mut chars = text[at..].chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                chars.next_if_eq(&'\n');
                out.push('\n');
            }
            '\u{B}' | '\u{C}' | '\u{1C}'..='\u{1E}' | '\u{85}' | '\u{2029}' => out.push('\n'),
            '\t' | '\n' => out.push(c),
            c if c.is_control() || is_direction_control(c) => {}
            c if marks && is_direction_mark(c) => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shown_text_table() {
        for (raw, shown) in [
            ("a\u{202E}b", "ab"),
            ("\u{202A}\u{202B}\u{202C}\u{202D}\u{202E}", ""),
            ("\u{2066}a\u{2067}b\u{2068}c\u{2069}", "abc"),
            ("a\u{2029}b\u{85}c\u{1C}d\u{1D}e\u{1E}f", "a\nb\nc\nd\ne\nf"),
            ("a\r\nb\rc\r\r\n", "a\nb\nc\n\n"),
            ("é\u{202E}\u{2029}ж", "é\nж"),
            ("\u{2029}", "\n"),
            ("a\u{1B}[31mb\u{8}\u{3}c\u{7F}\u{9B}d\0", "a[31mbcd"),
            ("a\u{B}b\u{C}c\td", "a\nb\nc\td"),
        ] {
            assert_eq!(shown_text(raw), shown, "{raw:?}");
            assert_eq!(shown_cow(raw.to_owned().into()), shown, "{raw:?}");
            assert_eq!(shown_text(shown), shown, "stable: {raw:?}");
        }
        // Every character by itself: only these change.
        for c in '\0'..=char::MAX {
            let s = c.to_string();
            let expected = match c {
                c if is_direction_control(c) => "",
                '\u{B}'..='\r' | '\u{1C}'..='\u{1E}' | '\u{85}' | '\u{2029}' => "\n",
                '\t' | '\n' => &s,
                c if c.is_control() => "",
                _ => &s,
            };
            assert_eq!(shown_text(&s), expected, "{:X}", u32::from(c));
            let expected = if is_direction_mark(c) { "" } else { expected };
            assert_eq!(shown_label(&s), expected, "{:X}", u32::from(c));
        }
    }

    #[test]
    fn names_are_one_line_without_marks() {
        for (raw, shown) in [
            ("\u{200F}Mallory\u{200F}", "Mallory"),
            ("\u{61C}a\u{200E}b", "ab"),
            ("  a \n\u{2029}\t b  c ", "a b c"),
            ("a\u{A0}b", "a b"),
            ("a ", "a"),
            ("\u{200F}", ""),
        ] {
            assert_eq!(shown_name(raw), shown, "{raw:?}");
        }
        for same in [
            "",
            "Alice Smith",
            "שלום עולם",
            "👩\u{200D}💻 dev",
            "می\u{200C}خواهم",
        ] {
            assert!(
                matches!(shown_name(same), Cow::Borrowed(s) if s == same),
                "{same:?}"
            );
            assert!(
                matches!(shown_label(same), Cow::Borrowed(s) if s == same),
                "{same:?}"
            );
        }
    }

    #[test]
    fn blank_is_what_nobody_sees() {
        for blank in [
            "",
            " \t\n",
            "\u{202E}",
            "\u{200B}",
            "\u{3164}",
            "\u{115F}\u{1160}",
            "\u{FFA0}",
            "\u{2800} \u{2800}",
            "\u{200F}\u{FEFF}",
            "\u{1B}",
            "\u{FE0F}",
            "\u{FFF0}\u{FFF8}",
            "\u{E0080}\u{E01F0}\u{E0FFF}",
        ] {
            assert!(is_blank(blank), "{blank:?}");
        }
        for seen in [
            "a",
            ".",
            "\u{200B}ש",
            "👍",
            "1\u{FE0F}\u{20E3}",
            "ก",
            "\u{E000}",
        ] {
            assert!(!is_blank(seen), "{seen:?}");
        }
    }

    /// Texts people write come back as they are, in the same memory.
    #[test]
    fn honest_texts_are_not_copied() {
        for s in [
            "",
            "plain text, two\nlines",
            "fn main() {\n\tlet x = 1;\n}\n",
            "שלום 123 world, מה שלומך? (abc) 45%",
            "مرحبا 123 world، كيف حالك؟ (abc)",
            "می\u{200C}خواهم",
            "abc\u{200E}, אבג\u{200F}! \u{061C}123",
            "👩\u{200D}💻 ❤\u{FE0F} 👨\u{200D}👩\u{200D}👧 🏳\u{FE0F}\u{200D}🌈 1\u{FE0F}\u{20E3}",
            "สวัสดีครับ ภาษาไทย",
            "你好，世界。「引号」“quotes” — dash…",
            "नमस्ते दुनिया",
            "Привет\u{A0}мир «ёлка» 25 °C €",
            "a\u{2028}b",
        ] {
            let Cow::Borrowed(same) = shown_text(s) else {
                panic!("copied: {s:?}");
            };
            assert_eq!(same, s);
            let owned = s.to_owned();
            let at = owned.as_ptr();
            let Cow::Owned(same) = shown_cow(owned.into()) else {
                panic!("not moved: {s:?}");
            };
            assert_eq!(same.as_ptr(), at, "copied: {s:?}");
        }
    }
}
