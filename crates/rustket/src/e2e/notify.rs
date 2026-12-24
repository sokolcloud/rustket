//! Desktop notifications of encrypted messages (§6, §7.7): the server sends
//! `text: "<sender>: "` and the encrypted `content`; the text is replaced by
//! the decrypted message, or by "Encrypted message" when it cannot be read.

use crate::i18n::t;
use rocketchat::session::DesktopNotification;
use rustket_core::Workspace;

/// The notification with its text decrypted (unchanged when it is not
/// encrypted).
pub fn prepare(ws: &Workspace, mut n: Box<DesktopNotification>) -> Box<DesktopNotification> {
    let Some(content) = n.payload.message.content.clone() else {
        // The gate removed an envelope over its bound: "Encrypted message"
        // where the server sent only the "<sender>:" prefix (it sends its own
        // text for the web's confirm-upload edge with an image).
        let bare = n.text.trim().is_empty() || n.text.trim_end().ends_with(':');
        if n.payload.message.t.as_deref() == Some("e2e") && bare {
            set_body(&mut n, t!("e2e.encrypted_message").into_owned());
        }
        return n;
    };
    let decrypted = ws.e2e().and_then(|m| {
        m.decrypt_notification(&n.payload.rid, &serde_json::json!({ "content": content }))
    });
    let body = match decrypted {
        Some(text) if !text.trim().is_empty() => cut(text),
        _ => t!("e2e.encrypted_message").into_owned(),
    };
    set_body(&mut n, body);
    n
}

/// `body` in place of the text of `n`, after the server's "<sender>: "
/// prefix (group rooms).
fn set_body(n: &mut DesktopNotification, body: String) {
    let prefix = n.text.trim_end();
    n.text = if prefix.is_empty() {
        body.clone()
    } else if prefix.ends_with(':') {
        format!("{prefix} {body}")
    } else {
        format!("{prefix}: {body}")
    };
    n.payload.message.msg = body;
    n.payload.message.content = None;
}

/// Longest decrypted body a notification carries, in bytes.
const BODY_MAX: usize = 4096;

/// `text` cut to [`BODY_MAX`] bytes at a character boundary, with "…" when
/// cut.
fn cut(mut text: String) -> String {
    if text.len() > BODY_MAX {
        let mut end = BODY_MAX;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push('\u{2026}');
        text.shrink_to_fit();
    }
    text
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn undecryptable_notifications_say_encrypted() {
        let ws = Workspace::new();
        let mut n = DesktopNotification {
            text: "bob: ".into(),
            ..Default::default()
        };
        n.payload.rid = "r".into();
        n.payload.message.t = Some("e2e".into());
        n.payload.message.content = Some(serde_json::json!({"algorithm": "rc.v2.aes-sha2"}));
        let n = prepare(&ws, Box::new(n));
        assert_eq!(n.text, format!("bob: {}", t!("e2e.encrypted_message")));
        assert!(n.payload.message.content.is_none());
        // Plain notifications are untouched.
        let p = DesktopNotification {
            text: "hello".into(),
            ..Default::default()
        };
        assert_eq!(prepare(&ws, Box::new(p)).text, "hello");
    }

    /// A message whose envelope the gate removed (a stub) says "Encrypted
    /// message" where the server sent only the "<sender>:" prefix; a text of
    /// the server's own and a plain notification stay as sent.
    #[test]
    fn a_removed_envelope_says_encrypted() {
        rust_i18n::set_locale("en");
        let ws = Workspace::new();
        let stub = |text: &str, t: Option<&str>| {
            let mut n = DesktopNotification {
                text: text.into(),
                ..Default::default()
            };
            n.payload.rid = "r".into();
            n.payload.message.t = t.map(Into::into);
            n.payload.message.msg = String::new();
            prepare(&ws, Box::new(n)).text
        };
        let encrypted = t!("e2e.encrypted_message").into_owned();
        assert_eq!(stub("bob: ", Some("e2e")), format!("bob: {encrypted}"));
        assert_eq!(stub("", Some("e2e")), encrypted);
        assert_eq!(
            stub("bob: User uploaded an image", Some("e2e")),
            "bob: User uploaded an image"
        );
        assert_eq!(stub("bob: ", None), "bob: ");
    }

    #[tokio::test]
    async fn decrypted_notifications_show_the_text() {
        let (mgr, key, _) = crate::e2e::shown::tests::manager_with_key("r-n").await;
        let mut ws = Workspace::new();
        ws.set_e2e(Some(mgr));
        let mut n = DesktopNotification {
            text: "bob:".into(),
            ..Default::default()
        };
        n.payload.rid = "r-n".into();
        n.payload.message.t = Some("e2e".into());
        n.payload.message.content = Some(
            key.encrypt_json(&serde_json::json!({"msg": "hello there"}))
                .unwrap()
                .to_json(),
        );
        let n = prepare(&ws, Box::new(n));
        assert_eq!(n.text, "bob: hello there");
        assert_eq!(n.payload.message.msg, "hello there");
    }

    /// A decrypted body over 4 KiB is cut at a character boundary, with "…",
    /// in the text and in the payload; one of exactly 4 KiB is kept whole.
    #[tokio::test]
    async fn long_decrypted_bodies_are_cut() {
        let (mgr, key, _) = crate::e2e::shown::tests::manager_with_key("r-l").await;
        let mut ws = Workspace::new();
        ws.set_e2e(Some(mgr));
        let notify = |msg: &str| {
            let mut n = DesktopNotification {
                text: "bob:".into(),
                ..Default::default()
            };
            n.payload.rid = "r-l".into();
            n.payload.message.t = Some("e2e".into());
            n.payload.message.content = Some(
                key.encrypt_json(&serde_json::json!({ "msg": msg }))
                    .unwrap()
                    .to_json(),
            );
            prepare(&ws, Box::new(n))
        };
        let long = format!("{}\u{e9}", "a".repeat(4095));
        assert_eq!(long.len(), 4097);
        let n = notify(&long);
        let want = format!("{}\u{2026}", "a".repeat(4095));
        assert_eq!(n.payload.message.msg, want);
        assert_eq!(n.text, format!("bob: {want}"));
        let exact = "b".repeat(4096);
        let n = notify(&exact);
        assert_eq!(n.payload.message.msg, exact);
        let n = notify("short \u{e9}");
        assert_eq!(n.text, "bob: short \u{e9}");
    }

    /// A cut text gives back the memory of the rest.
    #[test]
    fn cut_texts_give_the_memory_back() {
        let cut = cut("a".repeat(1 << 20));
        assert_eq!(cut.len(), BODY_MAX + '\u{2026}'.len_utf8());
        assert!(cut.capacity() < 2 * BODY_MAX, "{}", cut.capacity());
    }
}
