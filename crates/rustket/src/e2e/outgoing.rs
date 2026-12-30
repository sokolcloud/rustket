//! Sending into encrypted rooms (§7.6, §7.8): when to encrypt, when to block,
//! and the encrypted forms of messages, edits and uploads.

use crate::i18n::t;
use rocketchat::RestClient;
use rocketchat::models::Message;
use rustket_core::Workspace;
use rustket_core::e2e::files::{self, UploadError};
use rustket_core::e2e::memory::Why;
use rustket_core::e2e::outgoing::{self, Blocked, EditRefusal, SendRefusal, UploadRefusal};
pub use rustket_core::e2e::outgoing::{
    Mode, PlainNext, PlainStep, RoomSaid, SearchBlock, ask_plain, file_goes_readable, held_by_seal,
    held_for, is_group, message_mode, mode, open_question, room_known, room_search_block, settings,
    settings_loaded, slash_commands_blocked, takes_readable_text, typed_may_leave,
};
use rustket_core::e2e::{E2eManager, OutgoingEncrypted};
use rustket_core::posted_file::Confirming;

#[cfg(test)]
use rustket_core::e2e::files::{PLACEHOLDER_URL_LEN, payload_for, placeholder};
#[cfg(test)]
use rustket_core::e2e::outgoing::room_encrypted;

/// Why sending to `rid` is refused ([`Mode::Blocked`]), for a toast.
pub fn blocked_text(ws: &Workspace, rid: &str) -> String {
    blocked_kind_text(outgoing::blocked(ws, rid))
}

/// The toast text of a [`Blocked`] reason.
fn blocked_kind_text(b: Blocked) -> String {
    match b {
        Blocked::SettingsUnknown => t!("e2e.composer_settings_unknown").into_owned(),
        Blocked::RoomUnknown => t!("e2e.composer_room_unknown").into_owned(),
        Blocked::NoKey => t!("e2e.send_blocked").into_owned(),
        Blocked::Ask(why) => ask_text(why),
    }
}

/// The other way out of the question `why`: where the room's key comes from.
pub fn ask_help(ws: &Workspace, why: Why) -> Option<&'static str> {
    if why != Why::NoKey {
        return None;
    }
    Some(match ws.e2e().map(|m| m.account_state()) {
        Some(rustket_core::e2e::AccountE2eState::EnterPassword { .. }) => "e2e.ask_key_password",
        Some(s) if s.is_ready() => "e2e.ask_key_member",
        _ => "e2e.composer_unavailable",
    })
}

/// What happened to the room's encryption, and who can read what is written
/// there now: the question before readable text goes into it.
pub fn ask_text(why: Why) -> String {
    ask_text_in(why, &rust_i18n::locale())
}

/// [`ask_text`] in the language `locale`.
pub(crate) fn ask_text_in(why: Why, locale: &str) -> String {
    match why {
        Why::RoomOff => t!("e2e.ask_room_off", locale = locale),
        Why::ServerOff => t!("e2e.ask_server_off", locale = locale),
        Why::NoKey => t!("e2e.ask_no_key", locale = locale),
    }
    .into_owned()
}

/// [`ask_text`] followed by the sentence `help` of [`ask_help`].
pub(crate) fn ask_with_help(why: Why, help: Option<&'static str>, locale: &str) -> String {
    let mut text = ask_text_in(why, locale);
    if let Some(key) = help {
        // Chinese sentences end in a full-width stop, without a space.
        if locale != "zh" {
            text.push(' ');
        }
        text.push_str(&t!(key, locale = locale));
    }
    text
}

/// A local failure carried like a server error (shown with its text).
pub fn local_error(text: String) -> rocketchat::Error {
    rocketchat::Error::Api {
        status: 0,
        error: None,
        error_type: Some("e2e".into()),
        message: Some(text),
        details: None,
    }
}

/// The encrypted form of an outbox message: `None` to send it as is,
/// `Some(Err)` when it must not go out (never downgraded silently).
pub fn prepare_send(
    ws: &Workspace,
    m: &Message,
) -> Option<Result<OutgoingEncrypted, rocketchat::Error>> {
    outgoing::prepare_send(ws, m).map(|r| {
        r.map_err(|e| {
            local_error(match e {
                SendRefusal::Blocked(b) => blocked_kind_text(b),
                SendRefusal::EncryptionOff => t!("cache.waiting_encryption").into_owned(),
                SendRefusal::Encrypt(e) => super::error_text(&e),
            })
        })
    })
}

/// Whether `text` sent to `rid` now would be encrypted into an envelope too
/// large to keep ([`rustket_core::e2e::E2eManagerError::TooLarge`]). The composer asks before it
/// lets the text go, so a refused text stays in the editor.
pub fn too_large(ws: &Workspace, rid: &str, text: &str) -> bool {
    outgoing::too_large(ws, rid, text)
}

/// Sends an outbox message: encrypted when `enc` is given.
pub async fn send_outgoing(
    rest: RestClient,
    out: rocketchat::models::OutgoingMessage,
    enc: Option<Result<OutgoingEncrypted, rocketchat::Error>>,
) -> rocketchat::Result<Message> {
    match enc {
        None => rest.send_message(&out).await,
        Some(Err(e)) => Err(e),
        Some(Ok(enc)) => {
            let id = out.id.unwrap_or_else(rocketchat::ids::random_id);
            rest.e2e_send_message(
                &out.rid,
                &id,
                out.tmid.as_deref(),
                out.tshow == Some(true),
                &enc.content,
                enc.mentions.as_ref(),
            )
            .await
        }
    }
}

/// The encrypted form of an edit of `original` (the message as shown when
/// the edit started): `None` for a plain edit, `Some(Err)` when the edit must
/// not be sent (an encrypted message is never edited with plaintext, §8).
pub fn prepare_edit(
    ws: &Workspace,
    rid: &str,
    original: &Message,
    text: &str,
) -> Option<Result<OutgoingEncrypted, String>> {
    let decrypted = super::shown::is_decrypted(original);
    outgoing::prepare_edit(ws, rid, original, text, decrypted).map(|r| r.map_err(edit_refusal_text))
}

/// Why a plaintext message of `rid` cannot be edited (with plaintext), if it
/// cannot: the room must stay encrypted, or its state is unknown.
pub fn plain_edit_refusal(ws: &Workspace, rid: &str) -> Option<String> {
    rustket_core::actions::plain_edit_block(ws, rid).map(|b| edit_block_text(ws, rid, b))
}

/// The toast text of the core's refusal of a plaintext edit in `rid`.
pub fn edit_block_text(ws: &Workspace, rid: &str, b: rustket_core::actions::EditBlock) -> String {
    edit_refusal_text(outgoing::edit_refusal(ws, rid, b))
}

/// The toast text of an [`EditRefusal`].
fn edit_refusal_text(r: EditRefusal) -> String {
    match r {
        EditRefusal::Bound(r) => t!(r.i18n_key()).into_owned(),
        EditRefusal::Blocked(b) => blocked_kind_text(b),
        EditRefusal::PlaintextRefused => t!("e2e.edit_plaintext_refused").into_owned(),
        EditRefusal::Unreadable => t!("e2e.edit_unreadable").into_owned(),
        EditRefusal::Unavailable => t!("e2e.edit_unavailable").into_owned(),
        EditRefusal::Encrypt(e) => super::error_text(&e),
    }
}

/// Sends an edit: `chat.update` with `content` when encrypted.
pub async fn update_message(
    rest: RestClient,
    rid: String,
    mid: String,
    text: String,
    enc: Option<OutgoingEncrypted>,
) -> rocketchat::Result<Message> {
    match enc {
        None => rest.update_message(&rid, &mid, &text).await,
        Some(e) => {
            rest.e2e_update_message(&rid, &mid, &e.content, e.mentions.as_ref())
                .await
        }
    }
}

/// Sends an encrypted outbox message (`chat.sendMessage` with `t: 'e2e'`).
pub async fn send(
    rest: RestClient,
    m: Message,
    out: OutgoingEncrypted,
) -> rocketchat::Result<Message> {
    rest.e2e_send_message(
        &m.rid,
        &m.id,
        m.tmid.as_deref(),
        m.tshow == Some(true),
        &out.content,
        out.mentions.as_ref(),
    )
    .await
}

/// What the upload path does in `rid` (§2.1 `E2E_Enable_Encrypt_Files`).
#[derive(Debug, Clone)]
pub enum UploadMode {
    Plain,
    /// As it is although the room is encrypted: only by the warning's button
    /// (`outgoing::UploadMode::Readable`).
    Readable,
    Encrypt(E2eManager),
    /// Refused, with the reason.
    Refused(String),
}

pub fn upload_mode(ws: &Workspace, rid: &str) -> UploadMode {
    match outgoing::upload_mode(ws, rid) {
        outgoing::UploadMode::Plain => UploadMode::Plain,
        outgoing::UploadMode::Readable => UploadMode::Readable,
        outgoing::UploadMode::Encrypt(m) => UploadMode::Encrypt(m),
        outgoing::UploadMode::Refused(UploadRefusal::FilesMustBeEncrypted) => {
            UploadMode::Refused(t!("e2e.files_unencrypted_refused").into_owned())
        }
        outgoing::UploadMode::Refused(UploadRefusal::Blocked(b)) => {
            UploadMode::Refused(blocked_kind_text(b))
        }
    }
}

/// Whether a file that goes as it is may be sent to `rid`, or confirmed there
/// (`step`), now (`outgoing::plain_next`), else why not. `said`: what the server
/// just said of the room ([`PlainNext::ReadRoom`]).
pub fn goes_plain(
    ws: &mut Workspace,
    rid: &str,
    readable: bool,
    step: PlainStep,
    said: Option<RoomSaid>,
) -> Result<PlainNext, String> {
    let (mode, live) = (outgoing::upload_mode(ws, rid), ws.rooms_are_live());
    if let Some(next) = outgoing::plain_next(ws, rid, &mode, readable, step, said, live) {
        return Ok(next);
    }
    Err(match upload_mode(ws, rid) {
        UploadMode::Refused(why) => why,
        // It would go out encrypted now, or only after a warning.
        UploadMode::Encrypt(_) | UploadMode::Plain | UploadMode::Readable => {
            t!("e2e.upload_encryption_changed").into_owned()
        }
    })
}

/// Size of an image as it is shown (for the encrypted attachment's dimensions).
fn image_dimensions(mime: &str, data: &[u8]) -> Option<(u32, u32)> {
    if !mime.starts_with("image/") {
        return None;
    }
    crate::images::shown_size(data)
}

/// An [`UploadError`] with its text; the server's or the connection's as it
/// came.
fn upload_error(e: UploadError) -> rocketchat::Error {
    match e {
        UploadError::Encrypt(e) => local_error(super::error_text(&e)),
        UploadError::Internal => local_error(t!("e2e.err_internal").into_owned()),
        UploadError::Rest(e) => e,
    }
}

/// Encrypts and uploads a file, then confirms it as an encrypted message
/// (§7.8). The caption goes into the encrypted payload; `description` (alt
/// text) and the file name never reach the server in plaintext (§11.27).
#[allow(clippy::too_many_arguments)]
pub async fn upload(
    mgr: E2eManager,
    rest: RestClient,
    rid: String,
    tmid: Option<String>,
    name: String,
    mime: String,
    data: Vec<u8>,
    caption: String,
    alt: Option<String>,
    progress: Option<rocketchat::rest::ProgressFn>,
    confirming: &Confirming,
) -> rocketchat::Result<Message> {
    let dims = image_dimensions(&mime, &data);
    let mut prepared = mgr
        .prepare_upload_async(&rid, name, mime, data)
        .await
        .map_err(|e| local_error(super::error_text(&e)))?;
    files::finish_upload(&mgr, &rid, &mut prepared, alt, &caption, dims).map_err(upload_error)?;
    let source = rocketchat::rest::UploadSource::Bytes(prepared.encrypted.clone());
    files::send_upload(
        &mgr, &rest, &rid, tmid, &prepared, source, &caption, dims, progress, confirming,
    )
    .await
    .map_err(upload_error)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rocketchat::models::{Room, RoomType, Setting, Subscription};
    use rustket_core::e2e::E2eManagerError;
    use rustket_core::workspace::Change;

    fn ws(enabled: bool, allow: bool, encrypted: bool) -> Workspace {
        let mut w = Workspace::new();
        for (id, v) in [
            ("E2E_Enable", enabled),
            ("E2E_Allow_Unencrypted_Messages", allow),
        ] {
            w.apply_setting(
                Change::Updated,
                Setting {
                    id: id.into(),
                    value: serde_json::json!(v),
                    ..Default::default()
                },
            );
        }
        w.apply_room(
            Change::Inserted,
            Room {
                id: "g".into(),
                t: RoomType::Private,
                encrypted: Some(encrypted),
                ..Default::default()
            },
        );
        w.apply_subscription(
            Change::Inserted,
            Subscription {
                rid: "g".into(),
                t: RoomType::Private,
                ..Default::default()
            },
        );
        w
    }

    #[test]
    fn the_size_of_every_raster_format_is_read() {
        for (name, file) in crate::images::samples::one_of_each() {
            assert_eq!(
                image_dimensions("image/x", &file),
                Some(crate::images::samples::SIZE),
                "{name}"
            );
        }
        for (name, file) in crate::images::samples::turned() {
            let shown = Some(crate::images::samples::UPRIGHT);
            assert_eq!(image_dimensions("image/jpeg", &file), shown, "{name}");
        }
    }

    /// The person answered the open question of room `g`.
    fn agreed(mut w: Workspace) -> Workspace {
        let answered = Why::ALL
            .into_iter()
            .any(|why| w.agree_to_readable("g", why));
        assert!(answered);
        w
    }

    #[test]
    fn modes() {
        assert!(matches!(mode(&ws(false, false, true), "g"), Mode::Blocked));
        assert!(matches!(
            mode(&agreed(ws(false, false, true)), "g"),
            Mode::Plain
        ));
        assert!(matches!(mode(&ws(true, false, false), "g"), Mode::Plain));
        assert!(matches!(mode(&ws(true, false, true), "g"), Mode::Blocked));
        // The key may still come.
        assert!(matches!(mode(&ws(true, true, true), "g"), Mode::Blocked));
        assert!(matches!(
            upload_mode(&ws(true, false, true), "g"),
            UploadMode::Refused(_)
        ));
        assert!(matches!(
            upload_mode(&ws(false, false, false), "g"),
            UploadMode::Plain
        ));
    }

    #[test]
    fn mention_groups_are_known_to_the_plaintext_mentions() {
        use rustket_core::mention_groups::{MentionGroupBlob, MentionGroupEdit};
        let mut w = ws(true, false, true);
        let mut b = MentionGroupBlob::default();
        let e = MentionGroupEdit::Upsert {
            id: "g0".into(),
            name: "backend".into(),
            members: vec!["alice".into(), "bob".into()],
        };
        b.edit(&MentionGroupBlob::default(), &e, 1, "dev").unwrap();
        w.set_mention_group_overlay(b);
        let g = is_group(&w);
        assert!(g("backend") && g("Backend"));
        assert!(!g("alice"));
        let m = rocketchat::e2e::e2e_mentions_with_groups(
            "(@backend (@alice @bob))",
            rocketchat::e2e::DEFAULT_USERNAME_PATTERN,
            &g,
        );
        assert_eq!(m.e2e_user_mentions, ["@alice", "@bob"]);
    }

    /// `settings.public` failed during the load: no E2E settings at all.
    fn ws_without_settings() -> Workspace {
        let mut w = Workspace::new();
        for (id, encrypted) in [("g", true), ("p", false)] {
            w.apply_room(
                Change::Inserted,
                Room {
                    id: id.into(),
                    t: RoomType::Private,
                    encrypted: Some(encrypted),
                    ..Default::default()
                },
            );
            w.apply_subscription(
                Change::Inserted,
                Subscription {
                    rid: id.into(),
                    t: RoomType::Private,
                    ..Default::default()
                },
            );
        }
        w
    }

    #[test]
    fn unknown_settings_fail_closed_in_encrypted_rooms() {
        let w = ws_without_settings();
        assert!(!settings_loaded(&w));
        let text = |rid: &str| Message {
            id: format!("m-{rid}"),
            rid: rid.into(),
            msg: "secret".into(),
            ..Default::default()
        };
        // Text, slash commands, uploads and edits never go out in plaintext.
        assert!(matches!(mode(&w, "g"), Mode::Blocked));
        assert!(matches!(prepare_send(&w, &text("g")), Some(Err(_))));
        assert!(slash_commands_blocked(&w, "g"));
        assert!(matches!(upload_mode(&w, "g"), UploadMode::Refused(_)));
        assert!(matches!(
            prepare_edit(&w, "g", &text("g"), "edited"),
            Some(Err(_))
        ));
        assert!(super::super::room::check_edit(&w, &text("g")).is_err());
        assert!(super::super::room::composer_block(&w, "g", 0, |_| ()).is_some());
        // Rooms that are not encrypted are not affected.
        assert!(matches!(mode(&w, "p"), Mode::Plain));
        assert!(prepare_send(&w, &text("p")).is_none());
        assert!(!slash_commands_blocked(&w, "p"));
        assert!(matches!(upload_mode(&w, "p"), UploadMode::Plain));
        assert!(prepare_edit(&w, "p", &text("p"), "edited").is_none());
        // Once the settings arrive (E2E off), the person is asked first.
        let mut w = w;
        w.apply_setting(
            Change::Updated,
            Setting {
                id: "E2E_Enable".into(),
                value: serde_json::json!(false),
                ..Default::default()
            },
        );
        assert!(settings_loaded(&w));
        assert_eq!(blocked_text(&w, "g"), ask_text(Why::ServerOff));
        assert!(matches!(mode(&w, "g"), Mode::Blocked));
        assert!(matches!(mode(&agreed(w), "g"), Mode::Plain));
    }

    #[test]
    fn edit_refusals_keep_their_texts() {
        for (r, key) in [
            (EditRefusal::Unreadable, "e2e.edit_unreadable"),
            (EditRefusal::Unavailable, "e2e.edit_unavailable"),
            (EditRefusal::PlaintextRefused, "e2e.edit_plaintext_refused"),
        ] {
            assert_eq!(edit_refusal_text(r), t!(key).into_owned(), "{key}");
        }
    }

    #[test]
    fn unknown_settings_refusals_say_why() {
        let w = ws_without_settings();
        let text = Message {
            id: "m".into(),
            rid: "g".into(),
            msg: "plain".into(),
            ..Default::default()
        };
        let reason = t!("e2e.composer_settings_unknown").into_owned();
        assert!(matches!(upload_mode(&w, "g"), UploadMode::Refused(r) if r == reason));
        assert_eq!(plain_edit_refusal(&w, "g"), Some(reason.clone()));
        assert_eq!(
            prepare_edit(&w, "g", &text, "x").and_then(Result::err),
            Some(reason)
        );
    }

    /// A room entry with only a subscription (no room object).
    fn ws_sub_only(enabled: bool, e2e_key: Option<&str>) -> Workspace {
        let mut w = ws(enabled, false, false);
        w.apply_subscription(
            Change::Inserted,
            Subscription {
                rid: "s".into(),
                t: RoomType::Private,
                e2e_key: e2e_key.map(str::to_owned),
                ..Default::default()
            },
        );
        w
    }

    #[test]
    fn rooms_without_a_room_object_fail_closed() {
        let w = ws_sub_only(true, None);
        assert!(w.room("s").is_some_and(|e| e.room.is_none()));
        let text = Message {
            id: "m".into(),
            rid: "s".into(),
            msg: "secret".into(),
            ..Default::default()
        };
        assert!(matches!(mode(&w, "s"), Mode::Blocked));
        assert!(matches!(prepare_send(&w, &text), Some(Err(_))));
        let reason = t!("e2e.composer_room_unknown").into_owned();
        assert!(matches!(upload_mode(&w, "s"), UploadMode::Refused(r) if r == reason));
        let reason_unknown = reason;
        assert!(matches!(
            prepare_edit(&w, "s", &text, "edited"),
            Some(Err(_))
        ));
        assert!(slash_commands_blocked(&w, "s"));
        assert!(super::super::room::composer_block(&w, "s", 0, |_| ()).is_some());
        // A subscription with a room key is an encrypted room.
        let w = ws_sub_only(true, Some("key"));
        assert!(room_encrypted(&w, "s"));
        assert!(matches!(mode(&w, "s"), Mode::Blocked));
        assert!(matches!(upload_mode(&w, "s"), UploadMode::Refused(_)));
        // E2E off on the server and the room never seen encrypted: nothing to
        // protect. One that was stays closed until the room is known.
        let mut w = ws_sub_only(false, None);
        assert!(matches!(mode(&w, "s"), Mode::Plain));
        assert!(matches!(upload_mode(&w, "s"), UploadMode::Plain));
        let saved = rustket_core::e2e::memory::Saved {
            rooms: ["s".to_owned()].into(),
            ..Default::default()
        };
        w.restore_encryption_memory("me", Some(saved));
        assert_eq!(blocked_text(&w, "s"), reason_unknown);
        assert!(matches!(mode(&w, "s"), Mode::Blocked));
        assert!(matches!(upload_mode(&w, "s"), UploadMode::Refused(_)));
    }

    #[tokio::test]
    async fn plaintext_messages_are_not_edited_into_encrypted_ones() {
        use crate::room::timeline::Act;
        let (mgr, _, _) = super::super::shown::tests::ready_manager_with_key("g").await;
        let plain = Message {
            id: "p".into(),
            rid: "g".into(),
            msg: "sent before encryption".into(),
            ..Default::default()
        };
        // Unencrypted messages not allowed: refused before the composer
        // drops the edit, and the action is not offered.
        let mut w = ws(true, false, true);
        w.set_e2e(Some(mgr.clone()));
        assert!(matches!(mode(&w, "g"), Mode::Encrypt(_)));
        assert_eq!(
            prepare_edit(&w, "g", &plain, "x").and_then(Result::err),
            Some(t!("e2e.edit_plaintext_refused").into_owned())
        );
        assert!(super::super::room::check_edit(&w, &plain).is_err());
        let mut acts = vec![Act::Edit, Act::CopyText];
        super::super::room::filter_actions(&w, &plain, &mut acts);
        assert!(!acts.contains(&Act::Edit));
        assert!(acts.contains(&Act::CopyText));
        // Also where the server takes unencrypted messages: what the room
        // encrypts is not written readable by an edit.
        let mut w = ws(true, true, true);
        w.set_e2e(Some(mgr));
        assert!(matches!(mode(&w, "g"), Mode::Encrypt(_)));
        assert_eq!(
            prepare_edit(&w, "g", &plain, "x").and_then(Result::err),
            Some(t!("e2e.edit_plaintext_refused").into_owned())
        );
        assert!(super::super::room::check_edit(&w, &plain).is_err());
    }

    #[tokio::test]
    async fn edits_never_go_out_as_plaintext() {
        let e2e = Message {
            id: "m".into(),
            rid: "g".into(),
            t: Some("e2e".into()),
            content: Some(serde_json::json!({"algorithm": "rc.v2.aes-sha2"})),
            ..Default::default()
        };
        let plain = Message {
            id: "p".into(),
            rid: "g".into(),
            msg: "hello".into(),
            ..Default::default()
        };
        // Key missing, unencrypted messages not allowed: nothing goes out.
        let blocked = ws(true, false, true);
        assert!(matches!(
            prepare_edit(&blocked, "g", &e2e, "x"),
            Some(Err(_))
        ));
        assert!(matches!(
            prepare_edit(&blocked, "g", &plain, "x"),
            Some(Err(_))
        ));
        // Unencrypted messages allowed and agreed to: a plaintext message may
        // be edited as plaintext, an encrypted one (not decrypted here) never.
        let mut allowed = ws(true, true, true);
        allowed.set_e2e(Some(super::super::shown::tests::locked_manager().await));
        assert!(matches!(
            prepare_edit(&allowed, "g", &plain, "x"),
            Some(Err(_))
        ));
        let allowed = agreed(allowed);
        assert!(matches!(mode(&allowed, "g"), Mode::Unencrypted));
        assert!(matches!(
            prepare_edit(&allowed, "g", &e2e, "x"),
            Some(Err(_))
        ));
        assert!(prepare_edit(&allowed, "g", &plain, "x").is_none());
        // E2E off on the server: encrypted messages stay read-only.
        let off = ws(false, false, true);
        assert!(matches!(prepare_edit(&off, "g", &plain, "x"), Some(Err(_))));
        let off = agreed(off);
        assert!(matches!(prepare_edit(&off, "g", &e2e, "x"), Some(Err(_))));
        assert!(prepare_edit(&off, "g", &plain, "x").is_none());
        assert!(super::super::room::check_edit(&off, &e2e).is_err());
        assert!(super::super::room::check_edit(&off, &plain).is_ok());
    }

    /// A text whose encrypted form the message gate would remove is refused
    /// with the composer's "too long to send" text, on every path.
    #[tokio::test]
    async fn too_large_encrypted_texts_are_refused_with_the_send_text() {
        let (mgr, _, server) = super::super::shown::tests::ready_manager_with_key("g").await;
        let mut w = ws(true, false, true);
        w.set_e2e(Some(mgr.clone()));
        let refused = t!("room_composer.cannot_send_too_long").into_owned();
        assert_eq!(
            super::super::error_text(&E2eManagerError::TooLarge),
            refused
        );
        let long = "a".repeat(800_000);
        assert!(too_large(&w, "g", &long));
        assert!(!too_large(&w, "g", &"a".repeat(1_000)));
        // Not encrypted here: not this check's business.
        assert!(!too_large(&ws(false, false, true), "g", &long));
        let new = Message {
            id: "n".into(),
            rid: "g".into(),
            msg: long.clone(),
            ..Default::default()
        };
        match prepare_send(&w, &new) {
            Some(Err(e)) => assert_eq!(crate::error::user_text(&e), refused),
            other => panic!("not refused: {}", other.is_some()),
        }
        // An edit of an encrypted message, shown decrypted.
        let content = mgr.encrypt_outgoing("g", "short").unwrap().content;
        let mut list = [Message {
            id: "e".into(),
            rid: "g".into(),
            t: Some("e2e".into()),
            content: Some(content),
            ..Default::default()
        }];
        super::super::shown::process_list(&w, &server, &mut list);
        assert!(super::super::shown::is_decrypted(&list[0]));
        assert!(matches!(
            prepare_edit(&w, "g", &list[0], "edited"),
            Some(Ok(_))
        ));
        assert_eq!(
            prepare_edit(&w, "g", &list[0], &long).and_then(Result::err),
            Some(refused)
        );
    }

    /// The upload's size probe runs on a stand-in record at least as long as
    /// the server's, before any request.
    #[tokio::test]
    async fn encrypted_uploads_are_sized_before_the_file_goes_out() {
        let (mgr, _, _) = super::super::shown::tests::ready_manager_with_key("g").await;
        let prepared = mgr
            .prepare_upload("g", "a.png", "image/png", b"png")
            .unwrap();
        let stand_in = placeholder(&prepared);
        let real = format!("/file-upload/{}/{}", "x".repeat(17), prepared.hashed_name);
        assert!(stand_in.url.len() >= PLACEHOLDER_URL_LEN && stand_in.url.len() > real.len());
        assert!(stand_in.id.len() > 17);
        let probe = |caption: &str| {
            mgr.encrypt_payload(
                "g",
                &payload_for(&prepared, &stand_in, caption, Some((1, 1))),
            )
        };
        assert!(matches!(
            probe(&"a".repeat(800_000)),
            Err(E2eManagerError::TooLarge)
        ));
        assert!(probe("a caption").is_ok());
    }

    /// `upload` refuses a too-large caption before any request: nothing
    /// listens on the client's address, so a request ends in another error.
    #[tokio::test]
    async fn encrypted_upload_refuses_before_any_request() {
        let (mgr, _, _) = super::super::shown::tests::ready_manager_with_key("g").await;
        let server = rocketchat::ServerUrl::parse("http://127.0.0.1:1").unwrap();
        let rest = RestClient::new(server, &crate::session::tls_for(&[]).unwrap()).unwrap();
        let refused = t!("room_composer.cannot_send_too_long").into_owned();
        let confirming = Confirming::new(&Workspace::new(), "g", None, None);
        let up = |caption: String| {
            upload(
                mgr.clone(),
                rest.clone(),
                "g".into(),
                None,
                "a.txt".into(),
                "text/plain".into(),
                b"x".to_vec(),
                caption,
                None,
                None,
                &confirming,
            )
        };
        let text_of = |r: rocketchat::Result<Message>| r.err().map(|e| crate::error::user_text(&e));
        assert_eq!(
            text_of(up("a".repeat(800_000)).await),
            Some(refused.clone())
        );
        let sent = text_of(up("short".into()).await);
        assert!(sent.is_some() && sent != Some(refused), "{sent:?}");
    }
}
