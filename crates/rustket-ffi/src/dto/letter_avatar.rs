//! Rocket.Chat's picture of a user or room without one: a square of one
//! colour with a letter, served as a small SVG whatever format is asked for.
//! Neither system decodes it, and no SVG of a server goes to a decoder: two
//! colours and the letter are read from it here, for the apps to draw.
//!
//! The Android app has the same rule in Kotlin (`LetterAvatars` in
//! `LetterAvatar.kt`); `mobile/rules/letter-avatar.json` tests both.

/// The letter picture of a user or room (`Asset.letter`). No `Debug`: the
/// letter begins a name.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct LetterAvatar {
    /// The square's colour, `0xAARRGGBB`, always opaque.
    pub background: u32,
    /// The letter's colour, `0xAARRGGBB`, always opaque.
    pub foreground: u32,
    /// One to three letters or digits.
    pub text: String,
}

/// Larger than any letter avatar the server makes (about 400 bytes).
const MAX_BYTES: usize = 2_048;

const WHITE: u32 = 0xFFFF_FFFF;

impl LetterAvatar {
    /// The letter avatar in `bytes`, `None` for anything else (a picture,
    /// another SVG): a small SVG of one `rect` and one `text` and no other
    /// element. Bytes that are no UTF-8 are replaced, not refused.
    pub(crate) fn read(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX_BYTES {
            return None;
        }
        let svg = String::from_utf8_lossy(bytes);
        if !svg.trim_start_matches(is_blank).starts_with("<svg") || !one_rect_and_one_text(&svg) {
            return None;
        }
        let (_, rect) = svg.split_once("<rect")?;
        let background = fill(rect.split('>').next()?)?;
        let (_, text) = svg.split_once("<text")?;
        let (attributes, rest) = text.split_once('>')?;
        let (letters, rest) = rest.split_once('<')?;
        let letters = letters.trim_matches(is_blank);
        if !rest.starts_with("/text>")
            || !(1..=3).contains(&letters.chars().count())
            || !letters.chars().all(char::is_alphanumeric)
        {
            return None;
        }
        Some(Self {
            background,
            foreground: fill(attributes).unwrap_or(WHITE),
            text: letters.to_owned(),
        })
    }
}

/// Whether the elements that begin in `svg` are one `rect`, one `text` and
/// `svg`s only. A `<` followed by no name begins none (an end tag).
fn one_rect_and_one_text(svg: &str) -> bool {
    let (mut rects, mut texts) = (0, 0);
    for (at, _) in svg.match_indices('<') {
        let name = svg[at + 1..].trim_start_matches(is_space);
        if !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
            continue;
        }
        let in_name = |c: char| c.is_alphanumeric() || matches!(c, ':' | '_' | '-');
        let name = name.split(|c| !in_name(c)).next().unwrap_or(name);
        if name.eq_ignore_ascii_case("rect") {
            rects += 1;
        } else if name.eq_ignore_ascii_case("text") {
            texts += 1;
        } else if !name.eq_ignore_ascii_case("svg") {
            return false;
        }
    }
    (rects, texts) == (1, 1)
}

/// The first `fill="#rrggbb"` among `attributes`, opaque.
fn fill(attributes: &str) -> Option<u32> {
    attributes.match_indices("fill").find_map(|(at, word)| {
        let before = attributes[..at].chars().next_back()?;
        if before.is_alphanumeric() || before == '_' {
            return None;
        }
        let value = attributes[at + word.len()..].trim_start_matches(is_space);
        let value = value.strip_prefix('=')?.trim_start_matches(is_space);
        let value = value.strip_prefix("\"#")?;
        let hex = value.get(..6)?;
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) || !value[6..].starts_with('"') {
            return None;
        }
        Some(0xFF00_0000 | u32::from_str_radix(hex, 16).ok()?)
    })
}

/// The white space around the file and the letter: what Kotlin's `trim` takes
/// off, which is not quite Unicode's.
fn is_blank(c: char) -> bool {
    matches!(c, '\u{1C}'..='\u{1F}') || (c.is_whitespace() && c != '\u{85}')
}

/// The white space of markup.
fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t'..='\r')
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::BTreeSet;

    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use serde::Deserialize;

    use super::*;

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Table {
        letter: Vec<Case>,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Case {
        name: String,
        svg: Option<String>,
        base64: Option<String>,
        /// `Value`: a member left out is an error, a null is not.
        shows: serde_json::Value,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Shown {
        background: String,
        foreground: String,
        text: String,
    }

    /// `AARRGGBB`, as the table writes a colour.
    fn colour(hex: &str) -> u32 {
        assert!(hex.len() == 8 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F')));
        u32::from_str_radix(hex, 16).unwrap()
    }

    /// `mobile/rules/letter-avatar.json`, which `LetterAvatarTest.kt` reads too.
    #[test]
    fn the_rule_table_holds() {
        let path = rustket_l10n::repo_root().join("mobile/rules/letter-avatar.json");
        let table: Table = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert!(!table.letter.is_empty());
        let mut names = BTreeSet::new();
        for case in table.letter {
            assert!(names.insert(case.name.clone()), "twice: {}", case.name);
            let bytes = match (case.svg, case.base64) {
                (Some(svg), None) => svg.into_bytes(),
                (None, Some(base64)) => STANDARD.decode(base64).unwrap(),
                _ => panic!("{}: not one of svg and base64", case.name),
            };
            let wanted = serde_json::from_value::<Option<Shown>>(case.shows).unwrap();
            let wanted = wanted.map(|s| LetterAvatar {
                background: colour(&s.background),
                foreground: colour(&s.foreground),
                text: s.text,
            });
            assert!(LetterAvatar::read(&bytes) == wanted, "{}", case.name);
        }
    }

    fn text_of(letters: &str) -> Option<String> {
        let svg = format!("<svg><rect fill=\"#6C727A\"/><text>{letters}</text></svg>");
        LetterAvatar::read(svg.as_bytes()).map(|l| l.text)
    }

    /// What counts as a letter or digit is Unicode's "alphanumeric". Java's
    /// differs for the first five, so they stand in no table.
    #[test]
    fn what_a_letter_is() {
        for letter in ["²", "½", "Ⅷ", "Ⓐ", "ั", "Ж", "ห", "中", "7", "٣", "éàü"] {
            assert_eq!(text_of(letter).as_deref(), Some(letter));
        }
        for none in [
            "\u{301}", "-", "_", "😀", "\u{202E}", "\u{200B}", "\u{FFFD}", "A B",
        ] {
            assert_eq!(text_of(none), None, "{none:?}");
        }
    }
}
