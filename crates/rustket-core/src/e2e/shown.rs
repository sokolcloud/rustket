//! How an end-to-end encrypted message is shown after the app processed it.
//!
//! The app decrypts `t: 'e2e'` messages in place (`Workspace::rewrite_messages`):
//! `msg`, `md`, `attachments`, `file` and `files` are replaced by the decrypted
//! payload while `content` keeps the envelope, and `Message::e2e` gets one of
//! the markers below. The server's own `e2e` value is never trusted (§4): the
//! app overwrites it on every message it processes, before anything is drawn,
//! and checks its own record of processed messages before believing a marker.
//! Stored markers carry a random per-process nonce, so a marker the server
//! stored never matches (see [`stored`]).
//!
//! Two tests of "shown decrypted", for different callers:
//! - [`Shown::is_decrypted`] (verified): the marker carries this process's
//!   nonce *and* the account's [`Shown`] processed this version of the
//!   message. This is what decides whether a message's text is shown as
//!   decrypted; a new caller uses it (and [`Shown::undecrypted`],
//!   [`Shown::state`]).
//! - [`is_decrypted`] (nonce-only): any marker this process wrote. Kept for
//!   the callers that only tell processed rows from server rows (the cache's
//!   sanitizing, the room list's preview rule, the facade's present rows).
//!
//! [`Shown`] performs the in-place decryption (`process*`) and holds the
//! record of what it processed; one instance per account. One made by
//! [`Shown::keeping_texts`] also keeps the texts a manager opened (`kept`),
//! so that a copy of an open message opens while the keys are away, and what
//! none could open, so that its row says so meanwhile.

use std::sync::OnceLock;

mod kept;
mod pass;

pub use pass::{
    Env, Hooks, MarkAttachment, Quotes, Shown, State, WantedQuote, WorkspaceQuotes, find_local,
    quoted_ids, raw_view,
};

use rocketchat::bound::{Marks, MessageMarks};
use rocketchat::e2e::DecryptedMessage;
use rocketchat::models::Message;

/// Common prefix of every marker.
pub const PREFIX: &str = "rustket:";
/// Decrypted; `msg` and the attachments are the decrypted values.
pub const DECRYPTED: &str = "rustket:ok";
/// Decrypted, but the server message also carried plaintext `msg` (§11.14).
pub const DECRYPTED_PLAINTEXT: &str = "rustket:ok+plain";
/// The account keys are not loaded (passphrase not entered, E2E off).
pub const LOCKED: &str = "rustket:locked";
/// The account is ready but the room key has not arrived yet.
pub const WAITING: &str = "rustket:waiting";
/// No key for this message (`E2E_indecipherable`).
pub const NO_KEY: &str = "rustket:nokey";
/// A key was found but decryption failed (`E2E_Key_Error`).
pub const KEY_ERROR: &str = "rustket:keyerror";
/// An envelope that cannot be decrypted (e.g. megolm, malformed).
pub const UNSUPPORTED: &str = "rustket:unsupported";

const KINDS: [&str; 7] = [
    DECRYPTED,
    DECRYPTED_PLAINTEXT,
    LOCKED,
    WAITING,
    NO_KEY,
    KEY_ERROR,
    UNSUPPORTED,
];

/// A random tag of this process. Stored markers carry it
/// (`rustket:<nonce>:ok`), so a marker the server stored (any member can
/// send one) never matches.
fn nonce() -> &'static str {
    static N: OnceLock<String> = OnceLock::new();
    N.get_or_init(|| rocketchat::ids::random_id_len(16))
}

/// The stored form of a marker kind (one of the constants above).
pub fn stored(kind: &str) -> String {
    let suffix = kind.strip_prefix(PREFIX).unwrap_or(kind);
    format!("{PREFIX}{}:{suffix}", nonce())
}

/// The stored form of a marker kind written by the [`Shown`] instance
/// `tag` (`rustket:<nonce>.<tag>:ok`): [`marker`] reads it as any other
/// marker of this process, [`Shown`] tells its own from another's.
fn stored_by(kind: &str, tag: u64) -> String {
    let suffix = kind.strip_prefix(PREFIX).unwrap_or(kind);
    format!("{PREFIX}{}.{tag}:{suffix}", nonce())
}

/// Sets the marker of `m` (one of the constants above).
pub fn set_marker(m: &mut Message, kind: &str) {
    m.e2e = Some(stored(kind));
}

/// Whether the app shows `m` decrypted (its `msg`/attachments are plaintext).
///
/// Nonce-only: true for any marker this process wrote, whichever [`Shown`]
/// wrote it and for whichever version of the message. A caller that decides
/// whether to show a message's text as decrypted uses the verified
/// [`Shown::is_decrypted`] of the account's instance instead.
pub fn is_decrypted(m: &Message) -> bool {
    matches!(marker(m), Some(DECRYPTED | DECRYPTED_PLAINTEXT))
}

/// The marker kind of `m` (one of the constants above), if this process
/// wrote it.
pub fn marker(m: &Message) -> Option<&'static str> {
    marker_and_tag(m).map(|(kind, _)| kind)
}

/// The marker kind of `m` if this process wrote it, with the tag of the
/// [`Shown`] instance that wrote it (`None`: written by [`set_marker`]).
fn marker_and_tag(m: &Message) -> Option<(&'static str, Option<u64>)> {
    let rest = m
        .e2e
        .as_deref()?
        .strip_prefix(PREFIX)?
        .strip_prefix(nonce())?;
    let (tag, rest) = match rest.strip_prefix('.') {
        Some(tagged) => {
            let (tag, rest) = tagged.split_once(':')?;
            if tag.is_empty() || !tag.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (Some(tag.parse().ok()?), rest)
        }
        None => (None, rest.strip_prefix(':')?),
    };
    KINDS
        .iter()
        .copied()
        .find(|k| k.strip_prefix(PREFIX) == Some(rest))
        .map(|k| (k, tag))
}

/// An end-to-end encrypted message with nothing to decrypt (design §3.3.7):
/// `t: "e2e"`, no `content` and no legacy ciphertext in `msg` (the app moves
/// a legacy one into `content` when it processes the message). The gate
/// removes a `content` over its bound (`encrypted_too_large`); the web's
/// confirm-upload edge (`docs/e2e.md` §11, item 13) has none either. Shown
/// as the encrypted placeholder, never decrypted. Decided by the content
/// alone, whatever the marks say: `encrypted_too_large` only picks the
/// wording.
pub fn is_stub(m: &Message) -> bool {
    m.t.as_deref() == Some("e2e") && m.content.is_none() && m.msg.is_empty()
}

/// Whether `m` is a person's message (no system message, not removed) that did
/// not come encrypted: in an encrypted room its row carries an open lock. It
/// asks what the message is, never a marker: one decrypted here keeps its type
/// and envelope, so it is none of these.
pub fn came_unencrypted(m: &Message) -> bool {
    !m.is_encrypted() && !m.is_system() && m.t.as_deref() != Some("rm")
}

/// The marks of `b` that stay true of an encrypted message once its
/// decrypted payload replaced its text and attachments: the envelope's and
/// those of the membership and mention lists. What `cache::sanitize` keeps
/// of a processed row.
pub fn envelope_marks(b: &MessageMarks) -> MessageMarks {
    MessageMarks {
        more_reactions: b.more_reactions,
        reaction_totals: b.reaction_totals.clone(),
        replies_total: b.replies_total,
        starred_total: b.starred_total,
        encrypted_too_large: b.encrypted_too_large,
        mentions_cut: b.mentions_cut,
        ..MessageMarks::default()
    }
}

/// Merges the marks of a decrypted payload (the `PLAINTEXT` walk:
/// `payload_pruned`, and the cut text or attachments it describes) into the
/// message its parts replace. From an envelope the server's marks of the
/// replaced text and attachments are dropped first ([`envelope_marks`]); a
/// stub keeps them. Merging is idempotent, so a message decrypted again
/// keeps the same marks. The decrypted text gets its own tree, so
/// `md_dropped` (the server's tree) is cleared.
pub fn merge_payload_marks(m: &mut Message, payload: &DecryptedMessage) {
    // From an envelope the payload replaces the server's text and
    // attachments, and their marks go with them; a stub keeps the server's
    // attachments and their marks.
    if m.content.is_some() {
        m.bounded = envelope_marks(&m.bounded);
    }
    m.bounded.merge(&payload.bounded);
    m.bounded.md_dropped = false;
}

/// Whether `m` carries anything that looks like a marker (ours or forged).
pub fn has_marker_prefix(m: &Message) -> bool {
    m.e2e.as_deref().is_some_and(|s| s.starts_with(PREFIX))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn markers() {
        let mut m = Message::default();
        assert!(!is_decrypted(&m));
        m.e2e = Some("done".into());
        assert!(!is_decrypted(&m));
        assert_eq!(marker(&m), None);
        // A marker without this process's nonce (e.g. sent by a member).
        m.e2e = Some(DECRYPTED.into());
        assert!(!is_decrypted(&m));
        assert!(has_marker_prefix(&m));
        set_marker(&mut m, DECRYPTED_PLAINTEXT);
        assert!(is_decrypted(&m));
        assert_eq!(marker(&m), Some(DECRYPTED_PLAINTEXT));
        set_marker(&mut m, WAITING);
        assert!(!is_decrypted(&m));
        assert_eq!(marker(&m), Some(WAITING));
    }

    /// A marker of a `Shown` instance reads as any marker of this process
    /// and keeps its tag; a malformed tag or another nonce is no marker.
    #[test]
    fn tagged_markers() {
        let mut m = Message {
            e2e: Some(stored_by(DECRYPTED_PLAINTEXT, 42)),
            ..Message::default()
        };
        assert_eq!(marker(&m), Some(DECRYPTED_PLAINTEXT));
        assert_eq!(marker_and_tag(&m), Some((DECRYPTED_PLAINTEXT, Some(42))));
        assert!(is_decrypted(&m) && has_marker_prefix(&m));
        set_marker(&mut m, WAITING);
        assert_eq!(marker_and_tag(&m), Some((WAITING, None)));
        let n = nonce();
        for forged in [
            format!("{PREFIX}{n}.:ok"),
            format!("{PREFIX}{n}.4x:ok"),
            format!("{PREFIX}{n}.-1:ok"),
            format!("{PREFIX}{n}.+1:ok"),
            format!("{PREFIX}{n}.99999999999999999999999:ok"),
            format!("{PREFIX}{n}.1:okay"),
            format!("{PREFIX}{n}1:ok"),
            format!("{PREFIX}other.1:ok"),
        ] {
            m.e2e = Some(forged.clone());
            assert_eq!(marker(&m), None, "{forged}");
        }
    }

    /// The stub is decided by the content alone: a mark neither makes one
    /// nor unmakes one.
    #[test]
    fn stubs_are_decided_by_content() {
        use rocketchat::bound;
        let gated =
            |v: serde_json::Value| -> Message { bound::from_value(v, &bound::MESSAGE).unwrap() };
        let envelope = |ct: String| serde_json::json!({"algorithm": "rc.v2.aes-sha2", "kid": "k", "iv": "aXY=", "ciphertext": ct});
        let big = gated(
            serde_json::json!({"_id": "m", "rid": "r", "t": "e2e", "msg": "",
            "content": envelope("x".repeat((1 << 20) + 8192))}),
        );
        assert!(big.bounded.encrypted_too_large);
        assert!(is_stub(&big));
        let mut ok = gated(
            serde_json::json!({"_id": "m", "rid": "r", "t": "e2e", "msg": "",
            "content": envelope("Y2lwaGVy".into())}),
        );
        assert!(!is_stub(&ok));
        ok.bounded.encrypted_too_large = true;
        assert!(!is_stub(&ok), "a mark does not hide an envelope");
        let mut bare = big.clone();
        bare.bounded = Default::default();
        assert!(is_stub(&bare), "nor does its absence make one decryptable");
        // A legacy v1 ciphertext in `msg` is something to decrypt.
        let v1 =
            gated(serde_json::json!({"_id": "m", "rid": "r", "t": "e2e", "msg": "a2lkY2lwaGVy"}));
        assert!(!is_stub(&v1));
        let plain = gated(serde_json::json!({"_id": "m", "rid": "r", "msg": ""}));
        assert!(!is_stub(&plain));
    }

    #[test]
    fn payload_marks_reach_the_message() {
        let attachments: Vec<serde_json::Value> = (0..200)
            .map(|i| serde_json::json!({"text": format!("a{i}")}))
            .collect();
        let payload = DecryptedMessage::from_owned(
            serde_json::json!({"msg": "hi", "attachments": attachments}),
        )
        .unwrap();
        assert!(payload.bounded.payload_pruned);
        let mut m = Message::default();
        merge_payload_marks(&mut m, &payload);
        assert!(m.bounded.payload_pruned);
        assert_eq!(m.bounded.more_attachments, payload.bounded.more_attachments);
        let once = m.bounded.clone();
        merge_payload_marks(&mut m, &payload);
        assert_eq!(m.bounded, once, "idempotent");
        assert!(crate::permissions::bound_edit_refusal(&m).is_some());
    }

    /// The server's marks of the text and attachments a decrypted payload
    /// replaces go with them; the envelope's and the membership lists' stay.
    /// `md_dropped` goes in both cases: the decrypted text has its own tree.
    #[test]
    fn server_marks_of_replaced_parts_give_way() {
        let server = MessageMarks {
            md_dropped: true,
            text_cut: Some(9),
            cut_attachments: vec![0],
            more_attachments: 3,
            part_hidden: true,
            more_reactions: 2,
            reaction_totals: [(":a:".to_owned(), 12_000)].into(),
            replies_total: Some(30_000),
            starred_total: Some(40_000),
            mentions_cut: true,
            ..MessageMarks::default()
        };
        let kept = MessageMarks {
            more_reactions: 2,
            reaction_totals: [(":a:".to_owned(), 12_000)].into(),
            replies_total: Some(30_000),
            starred_total: Some(40_000),
            mentions_cut: true,
            ..MessageMarks::default()
        };
        let payload = DecryptedMessage::from_owned(serde_json::json!({"msg": "hi"})).unwrap();
        assert!(payload.bounded.is_empty());
        let mut m = Message {
            t: Some("e2e".into()),
            content: Some(serde_json::json!({"algorithm": "rc.v2.aes-sha2", "ciphertext": "x"})),
            bounded: server.clone(),
            ..Message::default()
        };
        merge_payload_marks(&mut m, &payload);
        assert_eq!(m.bounded, kept);
        assert_eq!(m.bounded, envelope_marks(&server));
        merge_payload_marks(&mut m, &payload);
        assert_eq!(m.bounded, kept, "a second merge changes nothing");
        let mut stub = Message {
            t: Some("e2e".into()),
            bounded: server.clone(),
            ..Message::default()
        };
        merge_payload_marks(&mut stub, &payload);
        let stub_kept = MessageMarks {
            md_dropped: false,
            ..server.clone()
        };
        assert_eq!(
            stub.bounded, stub_kept,
            "a stub keeps the server's marks but md_dropped"
        );
    }
}
