//! File names from message content: the rule that makes one safe to show
//! and to create in a directory (downloads, save dialogs).

/// Invisible formatting characters: bidi marks, embeddings, overrides and
/// isolates (which can show `invoice\u{202E}fdp.sh` as `invoicehs.pdf`),
/// zero-width characters and every other Unicode format (Cf) character,
/// plus the line and paragraph separators (Zl, Zp), U+180E, U+2065 and the
/// whole tag block (including its unassigned code points).
fn is_format_char(c: char) -> bool {
    use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};
    matches!(
        c.general_category(),
        GeneralCategory::Format
            | GeneralCategory::LineSeparator
            | GeneralCategory::ParagraphSeparator
    ) || matches!(c, '\u{180E}' | '\u{2065}' | '\u{E0000}'..='\u{E007F}')
}

/// A file name safe to create in a directory and to show in a file dialog:
/// no separators, no leading dots, no control or invisible formatting
/// characters.
pub fn safe_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| !is_format_char(*c))
        .map(|c| {
            if c == '/' || c == '\\' || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_start_matches('.').to_owned();
    if cleaned.is_empty() {
        "download".to_owned()
    } else {
        cleaned.chars().take(200).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names() {
        assert_eq!(safe_file_name("report.pdf"), "report.pdf");
        assert_eq!(safe_file_name("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(safe_file_name(".hidden"), "hidden");
        assert_eq!(safe_file_name("  "), "download");
        assert_eq!(safe_file_name("a\nb"), "a_b");
        // Bidi overrides would show `invoice\u{202E}fdp.desktop` as a PDF.
        assert_eq!(
            safe_file_name("invoice\u{202E}fdp.desktop"),
            "invoicefdp.desktop"
        );
        for c in [
            '\u{202A}',
            '\u{202B}',
            '\u{202C}',
            '\u{202D}',
            '\u{2066}',
            '\u{2067}',
            '\u{2068}',
            '\u{2069}',
            '\u{200E}',
            '\u{200F}',
            '\u{061C}',
            '\u{200B}',
            '\u{FEFF}',
            '\u{E0041}',
            '\u{2028}',
            '\u{2029}',
            '\u{0600}',
            '\u{06DD}',
            '\u{070F}',
            '\u{08E2}',
            '\u{110BD}',
            '\u{13430}',
            '\u{1BCA0}',
            '\u{1D173}',
            '\u{00AD}',
        ] {
            assert_eq!(safe_file_name(&format!("a{c}b.txt")), "ab.txt", "{c:?}");
        }
        assert_eq!(safe_file_name("\u{202E}.\u{202E}hidden"), "hidden");
        assert_eq!(safe_file_name("отчёт.pdf"), "отчёт.pdf");
    }
}
