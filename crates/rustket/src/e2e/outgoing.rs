//! Sending into encrypted rooms (§7.6, §7.8): when to encrypt, when to block,
//! and the encrypted forms of messages, edits and uploads.

use rocketchat::RestClient;
use rocketchat::e2e::DecryptedMessage;
use rocketchat::models::{Message, UploadedFile};
use rocketchat::rest::EncryptedMediaConfirm;
use rust_i18n::t;
use rustket_core::Workspace;
use rustket_core::e2e::outgoing::room_encrypted;
pub use rustket_core::e2e::outgoing::{
    Mode, mode, room_known, settings, settings_loaded, slash_commands_blocked,
};
use rustket_core::e2e::{E2eManager, E2eManagerError, OutgoingEncrypted, PreparedUpload};

/// Why sending to `rid` is refused ([`Mode::Blocked`]), for a toast.
pub fn blocked_text(ws: &Workspace, rid: &str) -> String {
    if !settings_loaded(ws) {
        t!("e2e.composer_settings_unknown").into_owned()
    } else if !room_known(ws, rid) {
        t!("e2e.composer_room_unknown").into_owned()
    } else {
        t!("e2e.send_blocked").into_owned()
    }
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
    match mode(ws, &m.rid) {
        Mode::Plain | Mode::Unencrypted => None,
        Mode::Blocked => Some(Err(local_error(blocked_text(ws, &m.rid)))),
        Mode::Encrypt(mgr) => Some(encrypt_text(&mgr, m, &is_group(ws)).map_err(local_error)),
    }
}

/// Whether `text` sent to `rid` now would be encrypted into an envelope too
/// large to keep ([`E2eManagerError::TooLarge`]). The composer asks before it
/// lets the text go, so a refused text stays in the editor.
pub fn too_large(ws: &Workspace, rid: &str, text: &str) -> bool {
    match mode(ws, rid) {
        Mode::Encrypt(mgr) => matches!(
            mgr.encrypt_outgoing(rid, text),
            Err(E2eManagerError::TooLarge)
        ),
        _ => false,
    }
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
    let encrypted = original.t.as_deref() == Some("e2e") || original.content.is_some();
    if !encrypted {
        // A plaintext message cannot become encrypted (the server refuses
        // `content` unless the message is `t: 'e2e'`); a plaintext edit goes
        // out only where unencrypted messages may (§7.6).
        return plain_edit_refusal(ws, rid).map(Err);
    }
    if let Err(e) = super::room::check_edit(ws, original) {
        return Some(Err(e));
    }
    // A copy from another room never decides how this room is written to.
    if original.rid != rid {
        return Some(Err(t!("e2e.edit_unavailable").into_owned()));
    }
    Some(match mode(ws, rid) {
        Mode::Encrypt(mgr) => encrypt_edit(&mgr, original, text, &is_group(ws)),
        _ => Err(t!("e2e.edit_unavailable").into_owned()),
    })
}

/// Why a plaintext message of `rid` cannot be edited (with plaintext), if it
/// cannot: the room must stay encrypted, or its state is unknown.
pub fn plain_edit_refusal(ws: &Workspace, rid: &str) -> Option<String> {
    rustket_core::actions::plain_edit_block(ws, rid).map(|b| edit_block_text(ws, rid, b))
}

/// The toast text of the core's refusal of a plaintext edit in `rid`.
pub fn edit_block_text(ws: &Workspace, rid: &str, b: rustket_core::actions::EditBlock) -> String {
    use rustket_core::actions::EditBlock;
    match b {
        EditBlock::Bound(r) => t!(r.i18n_key()).into_owned(),
        EditBlock::Blocked => blocked_text(ws, rid),
        EditBlock::PlaintextRefused => t!("e2e.edit_plaintext_refused").into_owned(),
        EditBlock::Unreadable => t!("e2e.edit_unreadable").into_owned(),
        EditBlock::Unavailable => t!("e2e.edit_unavailable").into_owned(),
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

/// Whether `name` is one of the account's mention groups (their expansions
/// list users, not the group, in an encrypted message's plaintext mentions).
pub fn is_group(ws: &Workspace) -> impl Fn(&str) -> bool + '_ {
    |name| ws.mention_groups().get(name).is_some()
}

/// Encrypts an outbox message (text, thread fields stay plaintext).
pub fn encrypt_text(
    mgr: &E2eManager,
    m: &Message,
    is_group: &dyn Fn(&str) -> bool,
) -> Result<OutgoingEncrypted, String> {
    mgr.encrypt_edit(&m.rid, &m.msg, None, is_group)
        .map_err(|e| super::error_text(&e))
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

/// An edit of `original` (an encrypted message as shown): re-encrypts
/// `{msg, attachments, files, file}` of the original decrypted payload with
/// the current key (never quote attachments added locally, never `text`).
pub fn encrypt_edit(
    mgr: &E2eManager,
    original: &Message,
    text: &str,
    is_group: &dyn Fn(&str) -> bool,
) -> Result<OutgoingEncrypted, String> {
    let raw = super::shown::raw_view(original);
    let payload = match mgr.decrypt_message(&raw) {
        rustket_core::e2e::DecryptResult::Decrypted(d) => Some(d.message.clone()),
        _ => None,
    };
    if payload.is_none() && original.content.is_some() {
        // Never drop the file keys of a message that could not be read.
        return Err(t!("e2e.edit_unreadable").into_owned());
    }
    mgr.encrypt_edit(&original.rid, text, payload.as_ref(), is_group)
        .map_err(|e| super::error_text(&e))
}

/// What the upload path does in `rid` (§2.1 `E2E_Enable_Encrypt_Files`).
#[derive(Debug, Clone)]
pub enum UploadMode {
    Plain,
    Encrypt(E2eManager),
    /// Refused, with the reason.
    Refused(String),
}

pub fn upload_mode(ws: &Workspace, rid: &str) -> UploadMode {
    let s = settings(ws);
    match mode(ws, rid) {
        Mode::Plain | Mode::Unencrypted => {
            // Files are refused even with E2E off when the room is encrypted
            // and files must not be sent unencrypted (web behaviour).
            if room_encrypted(ws, rid) && !s.encrypt_files && !s.allow_unencrypted {
                UploadMode::Refused(t!("e2e.files_unencrypted_refused").into_owned())
            } else {
                UploadMode::Plain
            }
        }
        Mode::Encrypt(m) if s.encrypt_files => UploadMode::Encrypt(m),
        Mode::Encrypt(_) if s.allow_unencrypted => UploadMode::Plain,
        Mode::Encrypt(_) => UploadMode::Refused(t!("e2e.files_unencrypted_refused").into_owned()),
        Mode::Blocked => UploadMode::Refused(blocked_text(ws, rid)),
    }
}

/// Pixel size of an image (for the encrypted attachment's dimensions).
fn image_dimensions(mime: &str, data: &[u8]) -> Option<(u32, u32)> {
    if !mime.starts_with("image/") {
        return None;
    }
    ::image::ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

/// The decrypted payload of an uploaded file's message (the alt text of an
/// image also on its attachment).
fn payload_for(
    prepared: &PreparedUpload,
    uploaded: &UploadedFile,
    caption: &str,
    dims: Option<(u32, u32)>,
) -> DecryptedMessage {
    let mut payload = rustket_core::e2e::upload_payload(prepared, uploaded, caption, dims);
    if let (Some(alt), Some(a)) = (
        prepared.metadata.alt_text.clone(),
        payload.attachments.as_mut().and_then(|a| a.first_mut()),
    ) && a.image_url.is_some()
    {
        a.image_alt = Some(alt);
    }
    payload
}

/// Bytes of [`placeholder`]'s address: more than the server's
/// `/file-upload/<id>/<name>` of a hashed name, so the size probe before the
/// upload does not under-count.
const PLACEHOLDER_URL_LEN: usize = 512;

/// A stand-in for the upload's record, at least as long as the real one, to
/// size the message before the file goes out.
fn placeholder(prepared: &PreparedUpload) -> UploadedFile {
    let id = "x".repeat(24);
    let mut url = format!("/file-upload/{id}/{}", prepared.hashed_name);
    if url.len() < PLACEHOLDER_URL_LEN {
        url.push_str(&"x".repeat(PLACEHOLDER_URL_LEN - url.len()));
    }
    UploadedFile { id, url }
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
) -> Result<Message, String> {
    let dims = image_dimensions(&mime, &data);
    let mut prepared = mgr
        .prepare_upload_async(&rid, name, mime, data)
        .await
        .map_err(|e| super::error_text(&e))?;
    if let Some(alt) = alt.filter(|a| !a.trim().is_empty()) {
        prepared.metadata.alt_text = Some(alt);
        let meta = serde_json::to_value(&prepared.metadata)
            .map_err(|_| t!("e2e.err_internal").into_owned())?;
        prepared.file_content = mgr
            .encrypt_value(&rid, &meta)
            .map_err(|e| super::error_text(&e))?;
    }
    // A message too large to keep is refused before anything is uploaded (a
    // refused confirm would leave an unconfirmed file on the server).
    mgr.encrypt_payload(
        &rid,
        &payload_for(&prepared, &placeholder(&prepared), &caption, dims),
    )
    .map_err(|e| super::error_text(&e))?;
    let uploaded: UploadedFile = rest
        .e2e_upload_media(
            &rid,
            prepared.hashed_name.clone(),
            rocketchat::rest::UploadSource::Bytes(prepared.encrypted.clone()),
            &prepared.file_content,
            progress,
        )
        .await
        .map_err(|e| crate::error::user_text(&e))?;
    let content = mgr
        .encrypt_payload(&rid, &payload_for(&prepared, &uploaded, &caption, dims))
        .map_err(|e| super::error_text(&e))?;
    rest.e2e_confirm_media(
        &rid,
        &uploaded.id,
        &EncryptedMediaConfirm {
            tmid,
            content,
            file_content: prepared.file_content,
        },
    )
    .await
    .map_err(|e| crate::error::user_text(&e))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use rocketchat::models::{Room, RoomType, Setting, Subscription};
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
    fn modes() {
        assert!(matches!(mode(&ws(false, false, true), "g"), Mode::Plain));
        assert!(matches!(mode(&ws(true, false, false), "g"), Mode::Plain));
        assert!(matches!(mode(&ws(true, false, true), "g"), Mode::Blocked));
        assert!(matches!(
            mode(&ws(true, true, true), "g"),
            Mode::Unencrypted
        ));
        assert!(slash_commands_blocked(&ws(true, false, true), "g"));
        assert!(!slash_commands_blocked(&ws(true, true, true), "g"));
        assert!(!slash_commands_blocked(&ws(false, false, true), "g"));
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
        assert!(super::super::room::composer_block::<()>(&w, "g").is_some());
        // Rooms that are not encrypted are not affected.
        assert!(matches!(mode(&w, "p"), Mode::Plain));
        assert!(prepare_send(&w, &text("p")).is_none());
        assert!(!slash_commands_blocked(&w, "p"));
        assert!(matches!(upload_mode(&w, "p"), UploadMode::Plain));
        assert!(prepare_edit(&w, "p", &text("p"), "edited").is_none());
        // Once the settings arrive (E2E off), the encrypted room is writable.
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
        assert!(matches!(mode(&w, "g"), Mode::Plain));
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
        assert!(matches!(
            prepare_edit(&w, "s", &text, "edited"),
            Some(Err(_))
        ));
        assert!(slash_commands_blocked(&w, "s"));
        assert!(super::super::room::composer_block::<()>(&w, "s").is_some());
        // A subscription with a room key is an encrypted room.
        let w = ws_sub_only(true, Some("key"));
        assert!(room_encrypted(&w, "s"));
        assert!(matches!(mode(&w, "s"), Mode::Blocked));
        assert!(matches!(upload_mode(&w, "s"), UploadMode::Refused(_)));
        // E2E off on the server: nothing to protect.
        let w = ws_sub_only(false, None);
        assert!(matches!(mode(&w, "s"), Mode::Plain));
        assert!(matches!(upload_mode(&w, "s"), UploadMode::Plain));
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
        // Allowed: a plaintext message stays plaintext (`chat.update {text}`).
        let mut w = ws(true, true, true);
        w.set_e2e(Some(mgr));
        assert!(matches!(mode(&w, "g"), Mode::Encrypt(_)));
        assert!(prepare_edit(&w, "g", &plain, "x").is_none());
        assert!(super::super::room::check_edit(&w, &plain).is_ok());
    }

    #[test]
    fn edits_never_go_out_as_plaintext() {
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
        // Unencrypted messages allowed: a plaintext message may be edited as
        // plaintext, an encrypted one (not decrypted here) never.
        let allowed = ws(true, true, true);
        assert!(matches!(
            prepare_edit(&allowed, "g", &e2e, "x"),
            Some(Err(_))
        ));
        assert!(prepare_edit(&allowed, "g", &plain, "x").is_none());
        // E2E off on the server: encrypted messages stay read-only.
        let off = ws(false, false, true);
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
            )
        };
        assert_eq!(up("a".repeat(800_000)).await.err(), Some(refused.clone()));
        let sent = up("short".into()).await.err();
        assert!(sent.is_some() && sent != Some(refused), "{sent:?}");
    }
}
