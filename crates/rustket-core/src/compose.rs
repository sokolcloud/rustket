//! What a typed message text becomes when it is sent: the composer's rules
//! shared by the desktop and the mobile facade (slash commands, unclosed code
//! blocks, the length limit, quote links and message permalinks), and what
//! it suggests while the user types ([`suggest`]).

pub mod suggest;

use std::ops::Range;

use rocketchat::ServerUrl;
use rocketchat::models::RoomType;

use crate::Workspace;

/// Result of an edit: the new text and the new selection (`start == end` for a
/// plain cursor).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edited {
    pub text: String,
    pub selection: Range<usize>,
}

/// `sel` inside `text`, both ends moved back to a character boundary and
/// put in order.
pub fn clamp(text: &str, sel: Range<usize>) -> Range<usize> {
    let fix = |mut i: usize| {
        i = i.min(text.len());
        while !text.is_char_boundary(i) {
            i -= 1;
        }
        i
    };
    let (a, b) = (fix(sel.start), fix(sel.end));
    a.min(b)..a.max(b)
}

/// `/name params` → `(name, params)` (params trimmed), as the web client's
/// `^/([^\s]+)(.*)` parse.
pub fn parse_slash(text: &str) -> Option<(String, String)> {
    let rest = text.strip_prefix('/')?;
    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let name = &rest[..end];
    if name.is_empty() || name.contains('/') {
        return None;
    }
    Some((name.to_owned(), rest[end..].trim().to_owned()))
}

/// Closes an unclosed ```` ``` ```` block (`closeUnclosedCodeBlock`).
pub fn close_code_block(text: &str) -> String {
    if text.matches("```").count() % 2 == 1 {
        format!("{text}\n```")
    } else {
        text.to_owned()
    }
}

/// Whether the final message text exceeds `Message_MaxAllowedSize`; the
/// server counts UTF-16 code units (`msg.length`).
pub fn too_long(text: &str, max: usize) -> bool {
    text.encode_utf16().count() > max
}

/// Whether `text` is over the most UTF-8 bytes a sent text may have: the
/// gate cuts a message's `msg` past `rocketchat::bound::MAX_TEXT` (1 MiB),
/// so a longer one would come back cut and could no longer be edited.
pub fn too_many_bytes(text: &str) -> bool {
    text.len() > rocketchat::bound::MAX_TEXT
}

/// The text as the composer takes it from its field: trimmed, an unclosed
/// code block closed.
pub fn typed(raw: &str) -> String {
    close_code_block(raw.trim())
}

/// The message text with quote links before it (`prependReplies`): one
/// `[ ](permalink)` line per quoted message, then the text.
pub fn with_quotes(text: &str, permalinks: &[String]) -> String {
    let mut parts: Vec<String> = permalinks.iter().map(|l| format!("[ ]({l})")).collect();
    if !text.is_empty() {
        parts.push(text.to_owned());
    }
    parts.join("\n")
}

/// [`with_quotes`], refused (with the limit) when the whole text that goes
/// out is longer than `max` UTF-16 units: the limit counts the quote links.
pub fn outgoing(text: &str, permalinks: &[String], max: usize) -> Result<String, usize> {
    let full = if permalinks.is_empty() {
        text.to_owned()
    } else {
        with_quotes(text, permalinks)
    };
    if too_long(&full, max) {
        Err(max)
    } else {
        Ok(full)
    }
}

/// The client's byte bound ([`too_many_bytes`]) as a number of UTF-16 units
/// to tell a user: a text of at most this many units has at most
/// [`rocketchat::bound::MAX_TEXT`] bytes (three per unit at most), and every
/// text over that many bytes has more units.
pub const MAX_TEXT_UNITS: usize = rocketchat::bound::MAX_TEXT / 3;

/// Why [`message_text`] sends nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Nothing to send (only white space).
    Empty,
    /// The text is a slash command (`/name …`): it is never posted as a
    /// message, since it may carry private parameters. Running commands is
    /// the caller's business.
    Command,
    /// The text that would go out is too long. `max` is the limit in UTF-16
    /// units the text must keep: the server's, or the client's bound of
    /// [`rocketchat::bound::MAX_TEXT`] bytes expressed so ([`MAX_TEXT_UNITS`]).
    TooLong { max: usize },
}

/// The text a plain send posts for `raw` with the quote links `permalinks`
/// (the composer's rules without running commands or expanding mention
/// groups): trimmed, an unclosed code block closed, a slash command refused
/// (also with quotes: a command text is never posted), the quote links put
/// before it, and the limit checked on the whole text.
pub fn message_text(raw: &str, permalinks: &[String], max: usize) -> Result<String, Refused> {
    if typed(raw).is_empty() {
        return Err(Refused::Empty);
    }
    quoting_text(raw, permalinks, max)
}

/// [`message_text`] that may be quotes alone (a forwarded message sent
/// without a word of one's own).
pub fn quoting_text(raw: &str, permalinks: &[String], max: usize) -> Result<String, Refused> {
    let text = typed(raw);
    if text.is_empty() && permalinks.is_empty() {
        return Err(Refused::Empty);
    }
    if parse_slash(&text).is_some() {
        return Err(Refused::Command);
    }
    let full = outgoing(&text, permalinks, max).map_err(|max| Refused::TooLong { max })?;
    // After the server's limit, so a smaller one is the number named.
    if too_many_bytes(&full) {
        return Err(Refused::TooLong {
            max: MAX_TEXT_UNITS,
        });
    }
    Ok(full)
}

/// Permalink of a message as the web client builds it (`getPermaLink`):
/// `{site}/channel/{name}?msg={mid}`, `/group/{name}`, `/direct/{rid}`,
/// `/live/{rid}`. A channel or group without a known name is linked by its
/// id.
pub fn permalink(site: &str, t: RoomType, name: &str, rid: &str, mid: &str) -> String {
    let site = site.trim_end_matches('/');
    let target = if name.is_empty() { rid } else { name };
    let path = match t {
        RoomType::Channel => format!("channel/{}", encode(target)),
        RoomType::Private => format!("group/{}", encode(target)),
        RoomType::Livechat => format!("live/{}", encode(rid)),
        _ => format!("direct/{}", encode(rid)),
    };
    format!("{site}/{path}?msg={}", encode(mid))
}

/// Percent-encodes one path segment (spaces as `%20`).
pub fn encode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

/// Base of links shared with others: the `Site_Url` setting (the server
/// turns only links containing it into quotes) when it is an `http(s)` URL,
/// else the connection URL; without a trailing slash.
pub fn site_base(server: &ServerUrl, ws: &Workspace) -> String {
    ws.settings()
        .str("Site_Url")
        .map(str::trim)
        .filter(|s| s.starts_with("https://") || s.starts_with("http://"))
        .filter(|s| url::Url::parse(s).is_ok())
        .map_or_else(|| server.join(""), str::to_owned)
        .trim_end_matches('/')
        .to_owned()
}

/// The permalink of message `mid` of room `rid` on this workspace: what a
/// quote reply puts before its text and what "copy link" copies.
pub fn message_link(ws: &Workspace, server: &ServerUrl, rid: &str, mid: &str) -> String {
    let entry = ws.room(rid);
    let kind = entry.map(|e| e.room_type()).unwrap_or_default();
    let name = entry.map(|e| e.name().to_owned()).unwrap_or_default();
    permalink(&site_base(server, ws), kind, &name, rid, mid)
}

/// The user's `alsoSendThreadToChannel` preference (`default`, `always`,
/// `never`; the server default when unset).
pub fn also_send_preference(ws: &Workspace) -> String {
    ws.me()
        .and_then(|u| u.preferences())
        .and_then(|p| p.get("alsoSendThreadToChannel"))
        .and_then(|v| v.as_str())
        .or_else(|| {
            ws.settings()
                .str("Accounts_Default_User_Preferences_alsoSendThreadToChannel")
        })
        .unwrap_or("default")
        .to_owned()
}

/// Initial "Also send to channel" state like the web's `ThreadChat`:
/// `always`/`never` as set, otherwise on for the first reply of a thread.
pub fn also_send_default(ws: &Workspace, tcount: Option<u64>) -> bool {
    match also_send_preference(ws).as_str() {
        "always" => true,
        "never" => false,
        _ => tcount.unwrap_or(0) == 0,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn also_send_ws(preference: Option<&str>) -> Workspace {
        let mut me = serde_json::json!({"_id": "me", "username": "me", "roles": ["user"]});
        if let Some(p) = preference {
            me["settings"] = serde_json::json!({"preferences": {"alsoSendThreadToChannel": p}});
        }
        let mut ws = Workspace::new();
        ws.apply_initial(crate::sync::InitialData {
            me: serde_json::from_value(me).unwrap(),
            ..Default::default()
        });
        ws
    }

    #[test]
    fn also_send_defaults_follow_the_preference() {
        let ws = also_send_ws(None);
        assert!(also_send_default(&ws, None), "first reply");
        assert!(also_send_default(&ws, Some(0)));
        assert!(!also_send_default(&ws, Some(3)));
        let ws = also_send_ws(Some("always"));
        assert!(also_send_default(&ws, Some(3)));
        let ws = also_send_ws(Some("never"));
        assert!(!also_send_default(&ws, Some(0)));
        // Unset: the server's default user preference.
        let mut ws = also_send_ws(None);
        ws.apply_setting(
            crate::workspace::Change::Inserted,
            rocketchat::models::Setting {
                id: "Accounts_Default_User_Preferences_alsoSendThreadToChannel".into(),
                value: serde_json::json!("always"),
                ..Default::default()
            },
        );
        assert_eq!(also_send_preference(&ws), "always");
        assert!(also_send_default(&ws, Some(5)));
    }

    #[test]
    fn code_blocks_are_closed_and_length_counts_utf16() {
        assert_eq!(close_code_block("```\nfn x()"), "```\nfn x()\n```");
        assert_eq!(close_code_block("```a```"), "```a```");
        assert!(!too_long("abc", 3));
        assert!(
            too_long("\u{1F600}\u{1F600}", 3),
            "emoji are two UTF-16 units"
        );
    }

    #[test]
    fn slash_parsing() {
        assert_eq!(
            parse_slash("/giphy  cats "),
            Some(("giphy".into(), "cats".into()))
        );
        assert_eq!(parse_slash("/leave"), Some(("leave".into(), String::new())));
        assert_eq!(parse_slash("/ x"), None);
        assert_eq!(parse_slash("hello /x"), None);
        assert_eq!(parse_slash("/usr/bin/ls"), None);
        assert_eq!(
            parse_slash("/msg @bob hi\nthere"),
            Some(("msg".into(), "@bob hi\nthere".into()))
        );
    }

    #[test]
    fn quotes_and_permalinks() {
        let l = permalink(
            "https://chat.example/",
            RoomType::Channel,
            "dev team",
            "R1",
            "M1",
        );
        assert_eq!(l, "https://chat.example/channel/dev%20team?msg=M1");
        assert_eq!(
            permalink("http://h", RoomType::Direct, "bob", "R2", "M2"),
            "http://h/direct/R2?msg=M2"
        );
        assert_eq!(
            permalink("http://h", RoomType::Private, "ops", "R3", "M3"),
            "http://h/group/ops?msg=M3"
        );
        assert_eq!(
            with_quotes("hello", &["L1".into(), "L2".into()]),
            "[ ](L1)\n[ ](L2)\nhello"
        );
        assert_eq!(with_quotes("hello", &[]), "hello");
        // Forwarded quotes without a comment: no trailing line break.
        assert_eq!(
            with_quotes("", &["L1".into(), "L2".into()]),
            "[ ](L1)\n[ ](L2)"
        );
    }

    /// A channel or group whose name is not known is linked by its id (the
    /// composer's builder gave `/channel/?msg=` before the two were one).
    #[test]
    fn unnamed_rooms_are_linked_by_id() {
        assert_eq!(
            permalink("http://h", RoomType::Channel, "", "R1", "M1"),
            "http://h/channel/R1?msg=M1"
        );
        assert_eq!(
            permalink("http://h", RoomType::Livechat, "x", "R4", "M4"),
            "http://h/live/R4?msg=M4"
        );
    }

    /// The facade's send rules: what is posted, what is refused.
    #[test]
    fn message_text_rules() {
        let q = |raw: &str| message_text(raw, &[], 50);
        assert_eq!(q("  hi  "), Ok("hi".into()));
        assert_eq!(q(" \n "), Err(Refused::Empty));
        for cmd in [
            "/leave",
            "  /leave",
            "\n/remind me x",
            "/msg @bob hi\nthere",
        ] {
            assert_eq!(q(cmd), Err(Refused::Command), "{cmd:?}");
        }
        // Not commands: the desktop posts them as text, and so does this.
        for text in [
            "//leave",
            "\\/leave",
            "hello\n/leave",
            "/ leave",
            "/usr/bin/ls",
        ] {
            assert_eq!(q(text), Ok(text.trim().to_owned()), "{text:?}");
        }
        assert_eq!(q("```\nx"), Ok("```\nx\n```".into()));
        // A command after quote links is refused too.
        assert_eq!(
            message_text("/leave", &["L".into()], 50),
            Err(Refused::Command)
        );
        // The limit counts the quote links and the closed block.
        assert_eq!(
            message_text("abc", &["L".into()], 10),
            Ok("[ ](L)\nabc".into())
        );
        assert_eq!(
            message_text("abcd", &["L".into()], 10),
            Err(Refused::TooLong { max: 10 })
        );
        assert_eq!(
            message_text("```", &[], 6),
            Err(Refused::TooLong { max: 6 })
        );
        assert_eq!(message_text("```", &[], 7), Ok("```\n```".into()));
    }

    /// Past 1 MiB of UTF-8 the facade's send is refused, named as the
    /// client's limit in UTF-16 units; the bytes count the quote links.
    #[test]
    fn message_text_refuses_past_the_byte_bound() {
        use rocketchat::bound::MAX_TEXT;
        assert_eq!(MAX_TEXT_UNITS, 349_525);
        let over = "x".repeat(MAX_TEXT + 1);
        assert_eq!(
            message_text(&over, &[], usize::MAX),
            Err(Refused::TooLong {
                max: MAX_TEXT_UNITS
            })
        );
        let fits = "x".repeat(MAX_TEXT);
        assert_eq!(message_text(&fits, &[], usize::MAX), Ok(fits));
        // The quote line (`[ ](L)` and a line break) is 7 bytes.
        let text = "x".repeat(MAX_TEXT - 7);
        assert!(message_text(&text, &["L".into()], usize::MAX).is_ok());
        let text = "x".repeat(MAX_TEXT - 6);
        assert_eq!(
            message_text(&text, &["L".into()], usize::MAX),
            Err(Refused::TooLong {
                max: MAX_TEXT_UNITS
            })
        );
        // A smaller server limit is the one named.
        assert_eq!(
            message_text(&over, &[], 10),
            Err(Refused::TooLong { max: 10 })
        );
        // The number told is true at both ends: as many three-byte
        // characters fit, one more does not.
        let wide = "\u{2603}".repeat(MAX_TEXT_UNITS);
        assert!(message_text(&wide, &[], usize::MAX).is_ok());
        let wide = "\u{2603}".repeat(MAX_TEXT_UNITS + 1);
        assert_eq!(
            message_text(&wide, &[], usize::MAX),
            Err(Refused::TooLong {
                max: MAX_TEXT_UNITS
            })
        );
    }
}
