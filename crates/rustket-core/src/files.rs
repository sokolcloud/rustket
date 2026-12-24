//! Files: the rule that makes a file name from message content safe to show
//! and to create in a directory (downloads, save dialogs), a file's type from
//! its name, and the server's rules for an upload.

use rocketchat::models::RoomType;

use crate::settings::Settings;
use crate::workspace::Workspace;

/// Invisible formatting characters: bidi marks, embeddings, overrides and
/// isolates (which can show `invoice\u{202E}fdp.sh` as `invoicehs.pdf`),
/// zero-width characters and every other Unicode format (Cf) character,
/// plus the line and paragraph separators (Zl, Zp), U+180E, U+2065 and the
/// whole tag block (including its unassigned code points).
pub(crate) fn is_format_char(c: char) -> bool {
    use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};
    matches!(
        c.general_category(),
        GeneralCategory::Format
            | GeneralCategory::LineSeparator
            | GeneralCategory::ParagraphSeparator
    ) || matches!(c, '\u{180E}' | '\u{2065}' | '\u{E0000}'..='\u{E007F}')
}

/// The longest name [`clean_file_name`] gives, in characters.
const MAX_CLEAN_NAME_CHARS: usize = 200;
/// The longest file name [`safe_file_name`] gives, in bytes: file systems
/// take 255, and a `.part` or a number may be added.
pub const MAX_FILE_NAME_BYTES: usize = 240;
/// The longest extension kept when a name is cut, in bytes.
const MAX_EXTENSION_BYTES: usize = 16;

/// A file's name to show or to send: at most 200 characters, no separators,
/// no control or invisible formatting characters, no dots or spaces at its
/// start, no spaces at its end. A name that is cut keeps its extension; one
/// whose extension is too long to keep has none afterwards. A name for a
/// file on a disk goes through [`safe_file_name`].
pub fn clean_file_name(name: &str) -> String {
    let cleaned = strip_name(name);
    let cleaned = cleaned
        .trim_start_matches(|c: char| c == '.' || c.is_whitespace())
        .trim_end();
    if cleaned.is_empty() {
        return "download".to_owned();
    }
    cut_file_name(cleaned, MAX_CLEAN_NAME_CHARS, |_| 1)
}

/// A file name safe to create in a directory and to show in a file dialog,
/// the same on every system: as [`clean_file_name`], but at most
/// [`MAX_FILE_NAME_BYTES`] bytes, with none of the characters Windows keeps
/// for itself, no dots at its end either, and not the name of a Windows
/// device.
pub fn safe_file_name(name: &str) -> String {
    let cleaned = strip_name(name).replace(['%', ':', '*', '?', '"', '<', '>', '|'], "_");
    let cleaned = cleaned.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if cleaned.is_empty() {
        return "download".to_owned();
    }
    let cut = |name: &str| cut_file_name(name, MAX_FILE_NAME_BYTES, char::len_utf8);
    // Cutting can bring a device's name to the front of its extension.
    let short = cut(cleaned);
    if is_device_name(&short) {
        cut(&format!("_{short}"))
    } else {
        short
    }
}

/// `name` without invisible formatting characters, `_` for separators and
/// control characters.
fn strip_name(name: &str) -> String {
    name.chars()
        .filter(|c| !is_format_char(*c))
        .map(|c| match c {
            '/' | '\\' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect()
}

/// `name` in at most `max` as `size` counts its characters, cut before its
/// extension (after the last dot). An extension over [`MAX_EXTENSION_BYTES`]
/// is not kept; what is left then holds no dot, or an earlier part of the
/// name would become its type.
fn cut_file_name(name: &str, max: usize, size: fn(char) -> usize) -> String {
    let sum = |s: &str| s.chars().map(size).sum::<usize>();
    if sum(name) <= max {
        return name.to_owned();
    }
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e)
        .filter(|e| e.len() <= MAX_EXTENSION_BYTES);
    let mut room = max - ext.map_or(0, |e| sum(e) + 1);
    let end = name
        .char_indices()
        .find(|&(_, c)| {
            let full = size(c) > room;
            room = room.saturating_sub(size(c));
            full
        })
        .map_or(name.len(), |(i, _)| i);
    let stem = name[..end].trim_end();
    match ext {
        Some(e) => format!("{stem}.{e}"),
        None => stem.replace('.', "_"),
    }
}

/// Whether Windows reads `name` as a device, whatever its extension
/// (`CON`, `nul.txt`, `COM1`).
fn is_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"]
        .iter()
        .any(|d| stem.eq_ignore_ascii_case(d))
    {
        return true;
    }
    let Some((port, digit)) = stem.split_at_checked(3) else {
        return false;
    };
    (port.eq_ignore_ascii_case("COM") || port.eq_ignore_ascii_case("LPT"))
        && matches!(
            digit,
            "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
        )
}

/// MIME type from the file extension (`application/octet-stream` otherwise).
pub fn mime_for(name: &str) -> &'static str {
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" | "jfif" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "tif" | "tiff" => "image/tiff",
        "heic" => "image/heic",
        "avif" => "image/avif",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "flac" => "audio/flac",
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        "md" => "text/markdown",
        "csv" => "text/csv",
        "html" | "htm" => "text/html",
        "json" => "application/json",
        "xml" => "application/xml",
        "zip" => "application/zip",
        "gz" | "tgz" => "application/gzip",
        "tar" => "application/x-tar",
        "7z" => "application/x-7z-compressed",
        "rar" => "application/vnd.rar",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "odt" => "application/vnd.oasis.opendocument.text",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        _ => "application/octet-stream",
    }
}

/// Why the server's settings refuse a file ([`upload_block`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadBlock {
    /// Uploads are off (`FileUpload_Enabled`).
    Disabled,
    /// The file is empty.
    Empty,
    /// The file is larger than `FileUpload_MaxFileSize` (`max` bytes).
    TooLarge { max: u64 },
    /// The type is not accepted (`FileUpload_MediaTypeWhiteList`,
    /// `FileUpload_MediaTypeBlackList`).
    TypeNotAllowed,
}

/// Why a file of type `mime` and `size` bytes cannot be uploaded according
/// to the server settings (Rocket.Chat's `fileUploadIsValidContentType`,
/// `FileUpload_MaxFileSize`); `None` when it can.
pub fn upload_block(settings: &Settings, mime: &str, size: u64) -> Option<UploadBlock> {
    if !settings.file_upload_enabled() {
        return Some(UploadBlock::Disabled);
    }
    if size == 0 {
        return Some(UploadBlock::Empty);
    }
    if let Some(max) = settings.file_upload_max_size()
        && size > max
    {
        return Some(UploadBlock::TooLarge { max });
    }
    if !settings.is_upload_type_allowed(mime) {
        return Some(UploadBlock::TypeNotAllowed);
    }
    None
}

/// Whether the server takes no uploads in room `rid` because it is a direct
/// message and `FileUpload_Enabled_Direct` is off (the server's
/// `error-direct-message-file-upload-not-allowed`). A room the workspace
/// does not know is not taken for a direct message.
pub fn direct_uploads_off(ws: &Workspace, rid: &str) -> bool {
    !ws.settings().file_upload_direct_enabled()
        && ws
            .room(rid)
            .is_some_and(|e| e.room_type() == RoomType::Direct)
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

    #[test]
    fn names_hold_on_every_system() {
        for (name, safe) in [
            ("100% done: a*b?.pdf", "100_ done_ a_b_.pdf"),
            ("%NAME%x.txt", "_NAME_x.txt"),
            ("\"a\" <b> |c|.txt", "_a_ _b_ _c_.txt"),
            // Dots and spaces at the end are not kept by Windows.
            ("a.pdf.", "a.pdf"),
            ("a.pdf . .", "a.pdf"),
            (". . a.pdf", "a.pdf"),
            ("...", "download"),
            // The names of devices, whatever the extension.
            ("CON", "_CON"),
            ("con.txt", "_con.txt"),
            ("Nul .tar.gz", "_Nul .tar.gz"),
            ("com1.log", "_com1.log"),
            ("LPT\u{b9}", "_LPT\u{b9}"),
            ("conout$", "_conout$"),
            ("COM10.txt", "COM10.txt"),
            ("console.txt", "console.txt"),
            ("contract.pdf", "contract.pdf"),
            ("a.con", "a.con"),
        ] {
            assert_eq!(safe_file_name(name), safe, "{name:?}");
            assert_eq!(safe_file_name(safe), safe, "{safe:?} is kept");
        }
    }

    #[test]
    fn shown_and_sent_names_keep_their_characters() {
        for (name, clean) in [
            ("100%.pdf", "100%.pdf"),
            ("Is it: ok?.png", "Is it: ok?.png"),
            ("con.txt", "con.txt"),
            ("../../etc/passwd", "_.._etc_passwd"),
            ("a\nb", "a_b"),
            (" . .hidden ", "hidden"),
            ("invoice\u{202E}fdp.desktop", "invoicefdp.desktop"),
            ("..", "download"),
        ] {
            assert_eq!(clean_file_name(name), clean, "{name:?}");
            assert_eq!(clean_file_name(clean), clean, "{clean:?} is kept");
        }
        // Counted in characters, not bytes.
        let zh = |n: usize| "\u{436}".repeat(n);
        for (name, clean) in [
            (format!("{}.pdf", zh(196)), format!("{}.pdf", zh(196))),
            (format!("{}.pdf", zh(300)), format!("{}.pdf", zh(196))),
            (
                format!("{}.txt.{}", zh(190), "b".repeat(17)),
                format!("{}_txt_{}", zh(190), "b".repeat(5)),
            ),
        ] {
            assert_eq!(clean_file_name(&name), clean, "{name:?}");
        }
    }

    /// Names of two files that differ only at their end stay two names.
    #[test]
    fn ordinary_long_names_are_saved_whole() {
        for name in [
            "\u{e23}\u{e32}\u{e22}\u{e07}\u{e32}\u{e19}".repeat(11) + " 11.pdf",
            "\u{436}".repeat(115) + " 12.pdf",
        ] {
            assert!(name.len() > 200 && name.len() <= MAX_FILE_NAME_BYTES);
            assert_eq!(safe_file_name(&name), name);
        }
    }

    #[test]
    fn the_extension_survives_the_cut() {
        let a = |n: usize| "a".repeat(n);
        for (name, safe) in [
            (format!("{}.pdf", a(236)), format!("{}.pdf", a(236))),
            (format!("{}.pdf", a(237)), format!("{}.pdf", a(236))),
            (format!("{}.txt.pdf", a(236)), format!("{}.pdf", a(236))),
            (
                format!("{}.docx", "\u{436}".repeat(300)),
                format!("{}.docx", "\u{436}".repeat(117)),
            ),
            // Spaces before the extension go with the cut.
            (format!("a{}.pdf", " ".repeat(300)), "a.pdf".to_owned()),
            (format!("CON{}.pdf", " ".repeat(300)), "_CON.pdf".to_owned()),
            // An extension too long to keep: no other one takes its place.
            (
                format!("{}.txt.{}", a(236), "b".repeat(17)),
                format!("{}_txt", a(236)),
            ),
            (format!("{}.{}", a(250), "b".repeat(20)), a(240)),
            // No extension at all.
            ("\u{e9}".repeat(150), "\u{e9}".repeat(120)),
        ] {
            let got = safe_file_name(&name);
            assert_eq!(got, safe, "{name:?}");
            assert!(got.len() <= MAX_FILE_NAME_BYTES);
            assert_eq!(safe_file_name(&got), got, "{got:?} is kept");
        }
    }

    fn settings(pairs: &[(&str, serde_json::Value)]) -> Settings {
        let mut s = Settings::new();
        for (k, v) in pairs {
            s.set_value(*k, v.clone());
        }
        s
    }

    #[test]
    fn upload_blocks_follow_the_settings() {
        use serde_json::json;
        let s = settings(&[]);
        assert_eq!(upload_block(&s, "image/png", 10), None);
        assert_eq!(
            upload_block(&s, "image/svg+xml", 10),
            Some(UploadBlock::TypeNotAllowed)
        );
        assert_eq!(upload_block(&s, "image/png", 0), Some(UploadBlock::Empty));
        assert_eq!(
            upload_block(&s, "image/png", 200 * 1024 * 1024),
            Some(UploadBlock::TooLarge { max: 104_857_600 })
        );
        let s = settings(&[("FileUpload_Enabled", json!(false))]);
        assert_eq!(
            upload_block(&s, "image/png", 0),
            Some(UploadBlock::Disabled)
        );
        let s = settings(&[
            ("FileUpload_MaxFileSize", json!(-1)),
            (
                "FileUpload_MediaTypeWhiteList",
                json!("image/*,application/pdf"),
            ),
        ]);
        assert_eq!(upload_block(&s, "image/jpeg", u64::MAX / 2), None);
        assert_eq!(
            upload_block(&s, "text/plain", 5),
            Some(UploadBlock::TypeNotAllowed)
        );
        assert_eq!(mime_for("a.PNG"), "image/png");
        assert_eq!(mime_for("archive.tar.gz"), "application/gzip");
        assert_eq!(mime_for("noext"), "application/octet-stream");
    }

    #[test]
    fn direct_messages_follow_their_setting() {
        use crate::test_util::sub;
        use crate::workspace::Change;
        use rocketchat::models::Setting;
        let mut ws = Workspace::new();
        ws.apply_subscription(Change::Inserted, sub("d1", "bob", RoomType::Direct));
        ws.apply_subscription(Change::Inserted, sub("c1", "room", RoomType::Channel));
        assert!(!direct_uploads_off(&ws, "d1"));
        ws.apply_setting(
            Change::Updated,
            Setting {
                id: "FileUpload_Enabled_Direct".into(),
                value: serde_json::json!(false),
                ..Default::default()
            },
        );
        assert!(direct_uploads_off(&ws, "d1"));
        assert!(!direct_uploads_off(&ws, "c1"));
        assert!(!direct_uploads_off(&ws, "unknown"));
    }
}
