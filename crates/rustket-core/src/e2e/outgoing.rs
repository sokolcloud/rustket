//! Sending into encrypted rooms (§7.6, §7.8): when to encrypt, when to block,
//! and the encrypted forms of messages and edits. Refusals are kinds; the
//! apps word them.

use rocketchat::models::Message;

use crate::Workspace;
use crate::actions::{EditBlock, check_edit, plain_edit_block};
use crate::e2e::{
    AccountE2eState, DecryptResult, E2eManager, E2eManagerError, E2eSettings, OutgoingEncrypted,
    RoomE2eState, UploadSealer,
};
use crate::timeline::WaitFor;

/// How a message to a room goes out.
#[derive(Debug, Clone)]
pub enum Mode {
    /// Not an encrypted room (or E2E is off on the server): plaintext.
    Plain,
    /// Encrypt with the room key.
    Encrypt(E2eManager),
    /// The room key is missing and unencrypted messages are not allowed.
    Blocked,
    /// The room key is missing but the server allows unencrypted messages:
    /// plaintext, with the composer hint shown.
    Unencrypted,
}

impl Mode {
    pub fn manager(&self) -> Option<&E2eManager> {
        match self {
            Mode::Encrypt(m) => Some(m),
            _ => None,
        }
    }
}

/// Whether `rid` is encrypted; `None` while only its subscription is known
/// (the room object was dropped as unparsable, or a subscription insert
/// arrived before the room). A subscription holding a room key means an
/// encrypted room.
fn encrypted_state(ws: &Workspace, rid: &str) -> Option<bool> {
    let Some(e) = ws.room(rid) else {
        return Some(false);
    };
    match &e.room {
        Some(_) => Some(e.is_encrypted()),
        None if e.sub.as_ref().is_some_and(|s| s.e2e_key.is_some()) => Some(true),
        None => None,
    }
}

pub fn room_encrypted(ws: &Workspace, rid: &str) -> bool {
    encrypted_state(ws, rid) == Some(true)
}

/// Whether the room object of `rid` is loaded (see [`encrypted_state`]).
pub fn room_known(ws: &Workspace, rid: &str) -> bool {
    encrypted_state(ws, rid).is_some()
}

/// E2E settings as published by the server.
pub fn settings(ws: &Workspace) -> E2eSettings {
    E2eSettings::from_settings(ws.settings())
}

/// Whether the server's E2E settings are known (`settings.public` may have
/// failed during the load; until they are, encrypted rooms fail closed).
pub fn settings_loaded(ws: &Workspace) -> bool {
    E2eSettings::loaded(ws.settings())
}

/// The send mode of `rid`.
pub fn mode(ws: &Workspace, rid: &str) -> Mode {
    let state = encrypted_state(ws, rid);
    if state == Some(false) {
        return Mode::Plain;
    }
    if !settings_loaded(ws) {
        return Mode::Blocked;
    }
    let s = settings(ws);
    if !s.enabled {
        return Mode::Plain;
    }
    if state.is_none() {
        // Whether the room is encrypted is not known yet: fail closed.
        return Mode::Blocked;
    }
    if let Some(m) = ws.e2e().filter(|m| m.can_encrypt(rid)) {
        return Mode::Encrypt(m.clone());
    }
    if s.allow_unencrypted {
        Mode::Unencrypted
    } else {
        Mode::Blocked
    }
}

/// How pending message `m` goes out: as its room asks, except that a sealed
/// one ([`Workspace::is_sealed`]) goes out encrypted or not at all, and one
/// that asks first ([`Workspace::asks_before_plain`]) is [`Mode::Unencrypted`]
/// also once its room is plain.
pub fn message_mode(ws: &Workspace, m: &Message) -> Mode {
    match mode(ws, &m.rid) {
        Mode::Plain | Mode::Unencrypted if ws.is_sealed(&m.id) => Mode::Blocked,
        Mode::Plain if ws.asks_before_plain(&m.id) => Mode::Unencrypted,
        mode => mode,
    }
}

/// Whether only what holds for message `m` itself ([`message_mode`]) keeps it
/// back: others of its room go out as they are, and do not wait for it.
pub fn held_by_seal(ws: &Workspace, m: &Message) -> bool {
    match mode(ws, &m.rid) {
        Mode::Plain => ws.is_sealed(&m.id) || ws.asks_before_plain(&m.id),
        Mode::Unencrypted => ws.is_sealed(&m.id),
        _ => false,
    }
}

/// What message `m` with [`message_mode`] [`Mode::Blocked`] waits for.
pub fn held_for(ws: &Workspace, m: &Message) -> WaitFor {
    if matches!(mode(ws, &m.rid), Mode::Plain) {
        WaitFor::Encryption
    } else {
        WaitFor::Room(blocked(ws, &m.rid))
    }
}

/// Slash commands are not run in rooms that must stay encrypted (§2.1:
/// `isSlashCommandAllowed`).
pub fn slash_commands_blocked(ws: &Workspace, rid: &str) -> bool {
    let s = settings(ws);
    encrypted_state(ws, rid) != Some(false)
        && (!settings_loaded(ws) || (s.enabled && !s.allow_unencrypted))
}

/// Why sending to a room is refused ([`Mode::Blocked`]), checked in this
/// order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Blocked {
    /// The server's E2E settings are not loaded.
    SettingsUnknown,
    /// Whether the room is encrypted is not known.
    RoomUnknown,
    /// The room key is not usable and unencrypted messages are not allowed.
    NoKey,
}

/// The reason of a [`Mode::Blocked`] room `rid`.
pub fn blocked(ws: &Workspace, rid: &str) -> Blocked {
    if !settings_loaded(ws) {
        Blocked::SettingsUnknown
    } else if !room_known(ws, rid) {
        Blocked::RoomUnknown
    } else {
        Blocked::NoKey
    }
}

/// Why an outgoing message must not go out (never downgraded to plaintext).
#[derive(Debug)]
pub enum SendRefusal {
    /// The room is [`Mode::Blocked`].
    Blocked(Blocked),
    /// The message only goes out encrypted and encryption is off
    /// ([`WaitFor::Encryption`]).
    EncryptionOff,
    /// Encryption failed (no text of the message in it).
    Encrypt(E2eManagerError),
}

/// Why an edit must not go out: the core's [`EditBlock`] with the reason of a
/// blocked room resolved, or the failure of the encryption.
#[derive(Debug)]
pub enum EditRefusal {
    /// The gate shortened the message (`permissions::bound_edit_refusal`).
    Bound(crate::permissions::BoundEditRefusal),
    /// The room is [`Mode::Blocked`].
    Blocked(Blocked),
    /// A plaintext message in a room that must stay encrypted.
    PlaintextRefused,
    /// An encrypted message that is not shown decrypted, or whose stored
    /// payload cannot be decrypted now.
    Unreadable,
    /// An encrypted message that cannot be written encrypted now (no usable
    /// key, or a copy from another room).
    Unavailable,
    /// Encryption failed.
    Encrypt(E2eManagerError),
}

/// The [`EditRefusal`] of the core's `block` for a message of `rid`.
pub fn edit_refusal(ws: &Workspace, rid: &str, block: EditBlock) -> EditRefusal {
    match block {
        EditBlock::Bound(r) => EditRefusal::Bound(r),
        EditBlock::Blocked => EditRefusal::Blocked(blocked(ws, rid)),
        EditBlock::PlaintextRefused => EditRefusal::PlaintextRefused,
        EditBlock::Unreadable => EditRefusal::Unreadable,
        EditBlock::Unavailable => EditRefusal::Unavailable,
    }
}

/// What the upload path does in a room (§2.1 `E2E_Enable_Encrypt_Files`).
#[derive(Debug, Clone)]
pub enum UploadMode {
    Plain,
    Encrypt(E2eManager),
    /// Refused, with the reason.
    Refused(UploadRefusal),
}

/// Why a file must not go into a room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadRefusal {
    /// The room is [`Mode::Blocked`].
    Blocked(Blocked),
    /// Files may not go unencrypted into this room and this device does not
    /// encrypt them: the server's `E2E_Enable_Encrypt_Files` is off, or the
    /// room key is not usable, and unencrypted messages are not allowed.
    FilesMustBeEncrypted,
}

/// The upload mode of `rid` (the web's rules).
pub fn upload_mode(ws: &Workspace, rid: &str) -> UploadMode {
    upload_mode_with(ws, rid, mode(ws, rid))
}

/// [`upload_mode`] for a send mode of `rid` the caller decided
/// (`mode` itself, or a stricter one).
pub fn upload_mode_with(ws: &Workspace, rid: &str, mode: Mode) -> UploadMode {
    let s = settings(ws);
    match mode {
        Mode::Plain | Mode::Unencrypted => {
            // Files are refused even with E2E off when the room is encrypted
            // and files must not be sent unencrypted (web behaviour).
            if room_encrypted(ws, rid) && !s.encrypt_files && !s.allow_unencrypted {
                UploadMode::Refused(UploadRefusal::FilesMustBeEncrypted)
            } else {
                UploadMode::Plain
            }
        }
        Mode::Encrypt(m) if s.encrypt_files => UploadMode::Encrypt(m),
        Mode::Encrypt(_) if s.allow_unencrypted => UploadMode::Plain,
        Mode::Encrypt(_) => UploadMode::Refused(UploadRefusal::FilesMustBeEncrypted),
        Mode::Blocked => UploadMode::Refused(UploadRefusal::Blocked(blocked(ws, rid))),
    }
}

/// Whether an upload to `rid` that [`upload_mode`] refuses as
/// [`Blocked::NoKey`] may start with `key`, which it took when it was
/// accepted: files go encrypted by the settings, and nothing but a running
/// manager is missing ([`only_the_manager_is_missing`]).
pub fn kept_key_serves(ws: &Workspace, rid: &str, key: &UploadSealer) -> bool {
    settings(ws).encrypt_files && only_the_manager_is_missing(ws, rid, key)
}

/// The key under which an upload whose file is at the server confirms it,
/// as the web client does: the room's current one. `held`, the key it began
/// with, stands in for it only where `suspended` (the app was suspended
/// since the upload was accepted, which stopped the manager) and nothing but
/// a running manager is missing. `None`: the upload fails, also under a
/// current key the workspace knows to be old.
pub fn confirm_key(
    ws: &Workspace,
    rid: &str,
    held: UploadSealer,
    suspended: bool,
) -> Option<UploadSealer> {
    if !settings(ws).enabled || !room_encrypted(ws, rid) {
        return None;
    }
    match ws.e2e().and_then(|m| m.upload_sealer(rid).ok()) {
        Some(key) => (!newer_key_known(ws, rid, &key)).then_some(key),
        None => (suspended && only_the_manager_is_missing(ws, rid, &held)).then_some(held),
    }
}

/// Encryption is on, the room is encrypted and has no newer key than `key`
/// by its `e2eKeyId`, and the manager is not there (stopped by a suspension)
/// or still loads the account's or this room's keys. A manager that found
/// the keys locked, read-only or unusable, or the room without a key, has
/// decided: no.
fn only_the_manager_is_missing(ws: &Workspace, rid: &str, key: &UploadSealer) -> bool {
    blocked(ws, rid) == Blocked::NoKey
        && settings(ws).enabled
        && room_encrypted(ws, rid)
        && !newer_key_known(ws, rid, key)
        && ws.e2e().is_none_or(|m| still_loading(m, rid))
}

/// Whether the room names another key than `key` (it was reset), or one
/// whose id is too long to read. A manager may give `key` still: it learns
/// of the reset a moment after the workspace; and the workspace a moment after
/// a manager that made the new key itself (`E2eManager::replaced_by`).
pub fn newer_key_known(ws: &Workspace, rid: &str, key: &UploadSealer) -> bool {
    ws.room(rid).and_then(|e| e.room.as_ref()).is_some_and(|r| {
        r.bounded.e2e_key_id_over
            || r.e2e_key_id.as_deref().is_some_and(|kid| {
                !kid.is_empty()
                    && !key.is(kid)
                    && !ws.e2e().is_some_and(|m| m.replaced_by(rid, kid, key))
            })
    })
}

fn still_loading(m: &E2eManager, rid: &str) -> bool {
    match m.account_state() {
        AccountE2eState::Disabled | AccountE2eState::LoadingKeys => true,
        AccountE2eState::Ready | AccountE2eState::SavePassword => matches!(
            m.room_state(rid),
            RoomE2eState::NotStarted | RoomE2eState::Establishing
        ),
        _ => false,
    }
}

/// Whether `m` is an end-to-end encrypted message (`t: e2e`, or an envelope).
pub fn is_encrypted_message(m: &Message) -> bool {
    m.t.as_deref() == Some("e2e") || m.content.is_some()
}

/// Whether an edit of `m` would save over what the client never received
/// whole (the rule is `permissions::bound_edit_refusal`).
pub fn too_long_to_edit(m: &Message) -> bool {
    crate::permissions::bound_edit_refusal(m).is_some()
}

/// Whether `name` is one of the account's mention groups (their expansions
/// list users, not the group, in an encrypted message's plaintext mentions).
pub fn is_group(ws: &Workspace) -> impl Fn(&str) -> bool + '_ {
    |name| ws.mention_groups().get(name).is_some()
}

/// Encrypts the text of a new message for `rid` (the thread fields stay
/// plaintext beside it).
pub fn encrypt_text(
    mgr: &E2eManager,
    rid: &str,
    text: &str,
    is_group: &dyn Fn(&str) -> bool,
) -> Result<OutgoingEncrypted, E2eManagerError> {
    mgr.encrypt_edit(rid, text, None, is_group)
}

/// The encrypted form of pending message `m`: `None` to send it as is,
/// `Some(Err)` when it must not go out.
pub fn prepare_send(ws: &Workspace, m: &Message) -> Option<Result<OutgoingEncrypted, SendRefusal>> {
    match message_mode(ws, m) {
        Mode::Plain | Mode::Unencrypted => None,
        Mode::Blocked => Some(Err(match held_for(ws, m) {
            WaitFor::Room(b) => SendRefusal::Blocked(b),
            _ => SendRefusal::EncryptionOff,
        })),
        Mode::Encrypt(mgr) => {
            Some(encrypt_text(&mgr, &m.rid, &m.msg, &is_group(ws)).map_err(SendRefusal::Encrypt))
        }
    }
}

/// Whether `text` sent to `rid` now would be encrypted into an envelope too
/// large to keep ([`E2eManagerError::TooLarge`]). Asked before the text
/// leaves the composer, so a refused text stays with the writer.
pub fn too_large(ws: &Workspace, rid: &str, text: &str) -> bool {
    match mode(ws, rid) {
        Mode::Encrypt(mgr) => matches!(
            mgr.encrypt_outgoing(rid, text),
            Err(E2eManagerError::TooLarge)
        ),
        _ => false,
    }
}

/// The encrypted form of an edit of `original` (the message as shown when
/// the edit started, `decrypted` when it is shown decrypted, which the
/// caller knows) in `rid`: `None` for a plain edit, `Some(Err)` when the edit
/// must not be sent (an encrypted message is never edited with plaintext).
pub fn prepare_edit(
    ws: &Workspace,
    rid: &str,
    original: &Message,
    text: &str,
    decrypted: bool,
) -> Option<Result<OutgoingEncrypted, EditRefusal>> {
    if !is_encrypted_message(original) {
        // A plaintext message cannot become encrypted (the server refuses
        // `content` unless the message is `t: 'e2e'`); a plaintext edit goes
        // out only where unencrypted messages may.
        return plain_edit_block(ws, rid).map(|b| Err(edit_refusal(ws, rid, b)));
    }
    if let Err(b) = check_edit(ws, original, decrypted) {
        return Some(Err(edit_refusal(ws, &original.rid, b)));
    }
    // A copy from another room never decides how this room is written to.
    if original.rid != rid {
        return Some(Err(EditRefusal::Unavailable));
    }
    Some(match mode(ws, rid) {
        Mode::Encrypt(mgr) => encrypt_edit(&mgr, original, text, &is_group(ws)),
        // Not reached: `check_edit` refused every other mode of this room
        // above. Kept so that a change there fails closed, never plain.
        _ => Err(EditRefusal::Unavailable),
    })
}

/// An edit of `original` (an encrypted message as shown): re-encrypts
/// `{msg, attachments, files, file}` of the original decrypted payload with
/// the current key (never quote attachments added locally, never `text`).
/// Refused when the stored payload cannot be decrypted: its file keys are
/// never dropped.
pub fn encrypt_edit(
    mgr: &E2eManager,
    original: &Message,
    text: &str,
    is_group: &dyn Fn(&str) -> bool,
) -> Result<OutgoingEncrypted, EditRefusal> {
    let raw = super::shown::raw_view(original);
    let payload = match mgr.decrypt_message(&raw) {
        DecryptResult::Decrypted(d) => Some(d.message.clone()),
        _ => None,
    };
    if payload.is_none() && original.content.is_some() {
        return Err(EditRefusal::Unreadable);
    }
    mgr.encrypt_edit(&original.rid, text, payload.as_ref(), is_group)
        .map_err(EditRefusal::Encrypt)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use rocketchat::models::{Room, RoomType, Setting, Subscription};

    use super::*;
    use crate::workspace::Change;

    #[derive(Clone, Copy, Debug)]
    enum RoomIs {
        Plain,
        Encrypted,
        /// Only a subscription, without a room key.
        SubOnly,
        /// Only a subscription holding a room key.
        SubWithKey,
        /// Not in the workspace at all.
        Absent,
    }

    /// The E2E settings as loaded: `None` when `settings.public` failed.
    fn ws(settings: Option<(bool, bool)>, room: RoomIs) -> Workspace {
        let mut w = Workspace::new();
        if let Some((enabled, allow)) = settings {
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
        }
        let (room_object, e2e_key) = match room {
            RoomIs::Plain => (Some(false), None),
            RoomIs::Encrypted => (Some(true), None),
            RoomIs::SubOnly => (None, None),
            RoomIs::SubWithKey => (None, Some("key".to_owned())),
            RoomIs::Absent => return w,
        };
        if let Some(encrypted) = room_object {
            w.apply_room(
                Change::Inserted,
                Room {
                    id: "r".into(),
                    t: RoomType::Private,
                    encrypted: Some(encrypted),
                    ..Default::default()
                },
            );
        }
        w.apply_subscription(
            Change::Inserted,
            Subscription {
                rid: "r".into(),
                t: RoomType::Private,
                e2e_key,
                ..Default::default()
            },
        );
        w
    }

    fn new(text: &str) -> Message {
        Message {
            id: "n".into(),
            rid: "r".into(),
            msg: text.into(),
            ..Default::default()
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    enum M {
        Plain,
        Blocked,
        Unencrypted,
    }

    fn kind(m: Mode) -> M {
        match m {
            Mode::Plain => M::Plain,
            Mode::Blocked => M::Blocked,
            Mode::Unencrypted => M::Unencrypted,
            Mode::Encrypt(_) => panic!("no E2E manager in these workspaces"),
        }
    }

    /// The send gate without an E2E manager (no usable room key): an
    /// encrypted room, or one whose state or settings are unknown, never
    /// gives plaintext unless the server allows unencrypted messages.
    #[test]
    fn mode_decision_table() {
        use RoomIs::*;
        let loaded = |enabled, allow| Some((enabled, allow));
        #[rustfmt::skip]
        let table = [
            // settings,         room,        mode,           slash blocked, known, encrypted
            (None,               Plain,       M::Plain,       false, true,  false),
            (None,               Absent,      M::Plain,       false, true,  false),
            (None,               Encrypted,   M::Blocked,     true,  true,  true),
            (None,               SubOnly,     M::Blocked,     true,  false, false),
            (None,               SubWithKey,  M::Blocked,     true,  true,  true),
            (loaded(false, false), Encrypted, M::Plain,       false, true,  true),
            (loaded(false, false), SubOnly,   M::Plain,       false, false, false),
            (loaded(true, false), Plain,      M::Plain,       false, true,  false),
            (loaded(true, false), Encrypted,  M::Blocked,     true,  true,  true),
            (loaded(true, false), SubOnly,    M::Blocked,     true,  false, false),
            (loaded(true, false), SubWithKey, M::Blocked,     true,  true,  true),
            (loaded(true, true), Encrypted,   M::Unencrypted, false, true,  true),
            (loaded(true, true), SubWithKey,  M::Unencrypted, false, true,  true),
            // Unknown room state fails closed even where plaintext is allowed.
            (loaded(true, true), SubOnly,     M::Blocked,     false, false, false),
        ];
        for (settings, room, want, slash, known, encrypted) in table {
            let w = ws(settings, room);
            let case = format!("{settings:?} {room:?}");
            assert_eq!(settings_loaded(&w), settings.is_some(), "{case}");
            assert_eq!(kind(mode(&w, "r")), want, "{case}");
            assert!(mode(&w, "r").manager().is_none(), "{case}");
            assert_eq!(slash_commands_blocked(&w, "r"), slash, "{case}");
            assert_eq!(room_known(&w, "r"), known, "{case}");
            assert_eq!(room_encrypted(&w, "r"), encrypted, "{case}");
        }
    }

    /// The refusals without a manager, in the desktop's order of checks.
    #[test]
    fn refusals_without_keys_are_kinds() {
        use RoomIs::*;
        let blocked_of = |settings, room| blocked(&ws(settings, room), "r");
        assert_eq!(blocked_of(None, Encrypted), Blocked::SettingsUnknown);
        assert_eq!(blocked_of(None, SubOnly), Blocked::SettingsUnknown);
        assert_eq!(
            blocked_of(Some((true, false)), SubOnly),
            Blocked::RoomUnknown
        );
        assert_eq!(blocked_of(Some((true, false)), Encrypted), Blocked::NoKey);
        let send = |settings, room| prepare_send(&ws(settings, room), &new("secret"));
        assert!(send(None, Plain).is_none());
        assert!(send(Some((true, true)), Encrypted).is_none());
        for (settings, room, want) in [
            (None, Encrypted, Blocked::SettingsUnknown),
            (Some((true, false)), SubOnly, Blocked::RoomUnknown),
            (Some((true, false)), Encrypted, Blocked::NoKey),
        ] {
            assert!(
                matches!(send(settings, room), Some(Err(SendRefusal::Blocked(b))) if b == want),
                "{settings:?} {room:?}"
            );
        }
        let e2e = Message {
            id: "m".into(),
            rid: "r".into(),
            t: Some("e2e".into()),
            content: Some(serde_json::json!({"algorithm": "rc.v2.aes-sha2"})),
            ..Default::default()
        };
        let plain = Message {
            id: "p".into(),
            rid: "r".into(),
            msg: "hello".into(),
            ..Default::default()
        };
        let edit = |w: &Workspace, m: &Message, decrypted| prepare_edit(w, "r", m, "x", decrypted);
        let w = ws(None, Encrypted);
        assert!(matches!(
            edit(&w, &plain, false),
            Some(Err(EditRefusal::Blocked(Blocked::SettingsUnknown)))
        ));
        let w = ws(Some((true, false)), Encrypted);
        assert!(matches!(
            edit(&w, &plain, false),
            Some(Err(EditRefusal::Blocked(Blocked::NoKey)))
        ));
        assert!(matches!(
            edit(&w, &e2e, false),
            Some(Err(EditRefusal::Unreadable))
        ));
        assert!(matches!(
            edit(&w, &e2e, true),
            Some(Err(EditRefusal::Unavailable))
        ));
        let mut cut = plain.clone();
        cut.bounded.text_cut = Some(1);
        let mut cut_e2e = e2e.clone();
        cut_e2e.bounded = cut.bounded.clone();
        assert!(too_long_to_edit(&cut) && !too_long_to_edit(&plain));
        assert!(matches!(
            edit(&w, &cut_e2e, true),
            Some(Err(EditRefusal::Bound(_)))
        ));
        // Allowed unencrypted: a plaintext message stays plaintext.
        let w = ws(Some((true, true)), Encrypted);
        assert!(edit(&w, &plain, false).is_none());
        assert!(is_encrypted_message(&e2e) && !is_encrypted_message(&plain));
        let envelope_only = Message {
            t: None,
            ..e2e.clone()
        };
        assert!(is_encrypted_message(&envelope_only));
    }

    /// A local HTTP server answering every request with `body` (JSON).
    async fn stub_server(body: String) -> rocketchat::ServerUrl {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let body = body.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        match sock.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });
        rocketchat::ServerUrl::parse(&format!("http://127.0.0.1:{port}")).unwrap()
    }

    /// A ready manager (cached key matching the server's) holding a room
    /// key for each of the encrypted groups `r` and `other`.
    async fn ready_manager() -> E2eManager {
        use crate::secrets::SecretStore;
        use rocketchat::e2e::{RoomKey, UserPublicKey};
        let path = format!(
            "{}/../rocketchat/tests/fixtures/e2e/keychain_pwdv2web.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let kc: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let body = serde_json::json!({"public_key": kc["public_key"], "private_key": kc["persisted"],
            "success": true});
        let server = stub_server(body.to_string()).await;
        let tls = rocketchat::TlsConfig::new().build().unwrap();
        let store = std::sync::Arc::new(crate::secrets::MemoryStore::new());
        let sid = crate::ServerId("s-outgoing".into());
        store
            .set(
                &crate::e2e::private_key_secret(&sid, "me"),
                kc["private_key"].as_str().unwrap(),
            )
            .unwrap();
        let mgr = E2eManager::new(
            rocketchat::RestClient::new(server, &tls).unwrap(),
            store,
            &sid,
            "me",
            E2eSettings {
                enabled: true,
                ..Default::default()
            },
            crate::e2e::E2eConfig {
                auto_distribution: false,
                ..Default::default()
            },
        );
        mgr.start().await.unwrap();
        let public = UserPublicKey::from_jwk_str(kc["public_key"].as_str().unwrap()).unwrap();
        for rid in ["r", "other"] {
            let key = RoomKey::generate();
            mgr.update_room(&Room {
                id: rid.into(),
                t: RoomType::Private,
                encrypted: Some(true),
                e2e_key_id: Some(key.kid.clone()),
                ..Default::default()
            })
            .await;
            mgr.update_subscription(&Subscription {
                id: format!("sub-{rid}"),
                rid: rid.into(),
                t: RoomType::Private,
                e2e_key: Some(key.wrap_for(&public).unwrap()),
                ..Default::default()
            })
            .await;
            assert!(mgr.can_encrypt(rid));
        }
        mgr
    }

    /// The upload modes as the web decides them, refusals as kinds: blocked
    /// rooms say why, files that may not go unencrypted are refused where
    /// this device does not encrypt them, and a ready key encrypts unless the
    /// server keeps files unencrypted.
    #[tokio::test]
    async fn upload_modes_are_kinds() {
        let set = |w: &mut Workspace, id: &str, v: bool| {
            w.apply_setting(
                Change::Updated,
                Setting {
                    id: id.into(),
                    value: serde_json::json!(v),
                    ..Default::default()
                },
            );
        };
        let refusal = |m: UploadMode| match m {
            UploadMode::Refused(r) => Some(r),
            _ => None,
        };
        assert!(matches!(
            upload_mode(&ws(Some((true, true)), RoomIs::Plain), "r"),
            UploadMode::Plain
        ));
        assert_eq!(
            refusal(upload_mode(&ws(None, RoomIs::Encrypted), "r")),
            Some(UploadRefusal::Blocked(Blocked::SettingsUnknown))
        );
        assert_eq!(
            refusal(upload_mode(
                &ws(Some((true, false)), RoomIs::Encrypted),
                "r"
            )),
            Some(UploadRefusal::Blocked(Blocked::NoKey))
        );
        assert!(matches!(
            upload_mode(&ws(Some((true, true)), RoomIs::Encrypted), "r"),
            UploadMode::Plain
        ));
        // E2E off on the server, files kept from going unencrypted.
        let mut w = ws(Some((false, false)), RoomIs::Encrypted);
        set(&mut w, "E2E_Enable_Encrypt_Files", false);
        assert_eq!(
            refusal(upload_mode(&w, "r")),
            Some(UploadRefusal::FilesMustBeEncrypted)
        );
        let mgr = ready_manager().await;
        let mut w = ws(Some((true, false)), RoomIs::Encrypted);
        w.set_e2e(Some(mgr));
        assert!(matches!(upload_mode(&w, "r"), UploadMode::Encrypt(_)));
        // A stricter mode decided by the caller wins.
        assert_eq!(
            refusal(upload_mode_with(&w, "r", Mode::Blocked)),
            Some(UploadRefusal::Blocked(Blocked::NoKey))
        );
        set(&mut w, "E2E_Enable_Encrypt_Files", false);
        assert_eq!(
            refusal(upload_mode(&w, "r")),
            Some(UploadRefusal::FilesMustBeEncrypted)
        );
        set(&mut w, "E2E_Allow_Unencrypted_Messages", true);
        assert!(matches!(upload_mode(&w, "r"), UploadMode::Plain));
    }

    /// The key an upload took serves only where nothing but a running
    /// manager is missing: not against the settings, the room or a newer key
    /// of the room, nor against a manager that has decided.
    #[tokio::test]
    async fn a_kept_key_serves_only_without_a_manager() {
        use AccountE2eState as A;
        let mgr = ready_manager().await;
        let key = mgr.upload_sealer("r").unwrap();
        let kid = key.key.kid.clone();
        let set = |w: &mut Workspace, id: &str, v: bool| {
            w.apply_setting(
                Change::Updated,
                Setting {
                    id: id.into(),
                    value: serde_json::json!(v),
                    ..Default::default()
                },
            );
        };
        let named = |w: &mut Workspace, room: serde_json::Value| {
            let mut v = serde_json::json!({"_id": "r", "t": "p", "encrypted": true});
            v.as_object_mut()
                .unwrap()
                .extend(room.as_object().unwrap().clone());
            w.apply_room(Change::Updated, serde_json::from_value(v).unwrap());
        };
        let serves = |w: &Workspace| kept_key_serves(w, "r", &key);

        // The settings and the room, without a manager.
        for allow in [false, true] {
            assert!(serves(&ws(Some((true, allow)), RoomIs::Encrypted)));
            assert!(serves(&ws(Some((true, allow)), RoomIs::SubWithKey)));
            assert!(!serves(&ws(Some((false, allow)), RoomIs::Encrypted)));
            for room in [RoomIs::Plain, RoomIs::SubOnly, RoomIs::Absent] {
                assert!(!serves(&ws(Some((true, allow)), room)), "{room:?}");
            }
            let mut w = ws(Some((true, allow)), RoomIs::Encrypted);
            set(&mut w, "E2E_Enable_Encrypt_Files", false);
            assert!(!serves(&w), "files go as they are");
        }
        assert!(!serves(&ws(None, RoomIs::Encrypted)), "settings unknown");

        // The room's key id.
        for (room, want) in [
            (serde_json::json!({"e2eKeyId": kid}), true),
            (serde_json::json!({"e2eKeyId": "another"}), false),
            (
                serde_json::json!({"e2eKeyId": "k".repeat(rocketchat::bound::MAX_KEY_ID + 1)}),
                false,
            ),
            (serde_json::json!({"encrypted": false}), false),
        ] {
            let mut w = ws(Some((true, false)), RoomIs::Encrypted);
            named(&mut w, room.clone());
            assert_eq!(serves(&w), want, "{room}");
        }

        // The manager's states; `r`'s own key counts once the account's do.
        let mut w = ws(Some((true, false)), RoomIs::Encrypted);
        w.set_e2e(Some(mgr.clone()));
        for (state, want) in [
            (A::Disabled, true),
            (A::LoadingKeys, true),
            (A::DisabledReadOnly, false),
            (A::EnterPassword { failed: false }, false),
            (A::EnterPassword { failed: true }, false),
            (A::Error("x".into()), false),
        ] {
            mgr.set_account_state(state.clone());
            assert_eq!(serves(&w), want, "{state:?}");
        }
        for (room, want) in [
            (RoomE2eState::NotStarted, true),
            (RoomE2eState::Establishing, true),
            (RoomE2eState::CreatingKeys, false),
            (RoomE2eState::WaitingKeys, false),
            (RoomE2eState::KeysReceived, false),
            (RoomE2eState::Disabled, false),
            (RoomE2eState::Error("x".into()), false),
        ] {
            crate::e2e::write(&mgr.inner.summaries)
                .get_mut("r")
                .unwrap()
                .state = room.clone();
            for account in [A::Ready, A::SavePassword] {
                mgr.set_account_state(account);
                assert_eq!(serves(&w), want, "{room:?}");
            }
        }
    }

    /// The key of a confirm: the manager's current one; the held one only
    /// after a suspension and while a manager is missing; none under a key
    /// known to be old, in a room or on a server that no longer encrypts, or
    /// where the manager has decided.
    #[tokio::test]
    async fn the_confirm_takes_the_newest_key() {
        let mgr = ready_manager().await;
        let kid = mgr.upload_sealer("r").unwrap().key.kid;
        let of = |kid: &str| {
            let mut key = rocketchat::e2e::RoomKey::generate();
            key.kid = kid.into();
            UploadSealer { key }
        };
        let key = |w: &Workspace, held: &str, suspended| {
            confirm_key(w, "r", of(held), suspended).map(|k| k.key.kid.clone())
        };
        let named = |w: &mut Workspace, kid: &str| {
            let room =
                serde_json::json!({"_id": "r", "t": "p", "encrypted": true, "e2eKeyId": kid});
            w.apply_room(Change::Updated, serde_json::from_value(room).unwrap());
        };
        for suspended in [false, true] {
            // The manager gives the current key.
            let mut w = ws(Some((true, false)), RoomIs::Encrypted);
            w.set_e2e(Some(mgr.clone()));
            assert_eq!(key(&w, "held", suspended), Some(kid.clone()));
            named(&mut w, &kid);
            assert_eq!(key(&w, "held", suspended), Some(kid.clone()));
            // It has not heard of a reset yet.
            named(&mut w, "newer");
            assert_eq!(key(&w, "held", suspended), None);
            for (settings, room) in [
                (Some((false, false)), RoomIs::Encrypted),
                (Some((true, true)), RoomIs::Plain),
                (Some((true, true)), RoomIs::Absent),
                (None, RoomIs::Encrypted),
            ] {
                let mut w = ws(settings, room);
                w.set_e2e(Some(mgr.clone()));
                assert_eq!(key(&w, "held", suspended), None, "{room:?}");
            }
        }
        // No manager.
        let mut w = ws(Some((true, false)), RoomIs::Encrypted);
        named(&mut w, "held");
        assert_eq!(key(&w, "held", false), None);
        assert_eq!(key(&w, "held", true), Some("held".into()));
        assert_eq!(key(&w, "older", true), None);
        // One that loads, then one that found the keys locked.
        w.set_e2e(Some(mgr.clone()));
        for (state, want) in [
            (AccountE2eState::LoadingKeys, true),
            (AccountE2eState::EnterPassword { failed: false }, false),
        ] {
            mgr.set_account_state(state);
            assert_eq!(key(&w, "held", true).is_some(), want);
        }
    }

    /// This device reset the room's key and the room's change is still on its
    /// way: the new key is not taken for an old one.
    #[tokio::test]
    async fn an_own_reset_the_workspace_has_not_heard_of_gives_the_new_key() {
        let mgr = ready_manager().await;
        let old = mgr.upload_sealer("r").unwrap().key.kid;
        let mut w = ws(Some((true, false)), RoomIs::Encrypted);
        let room = serde_json::json!({"_id": "r", "t": "p", "encrypted": true, "e2eKeyId": old});
        w.apply_room(Change::Updated, serde_json::from_value(room).unwrap());
        w.set_e2e(Some(mgr.clone()));
        let held = mgr.upload_sealer("r").unwrap();
        mgr.reset_room_key("r").await.unwrap();
        let new = mgr.upload_sealer("r").unwrap().key.kid;
        assert_ne!(new, old);
        assert_eq!(
            confirm_key(&w, "r", held, false).map(|k| k.key.kid.clone()),
            Some(new)
        );
    }

    /// Only the manager's own current key passes for newer than the one the
    /// workspace names: a key held since before that one does not.
    #[tokio::test]
    async fn a_held_key_older_than_the_rooms_is_known_to_be_old() {
        let mgr = ready_manager().await;
        let held = mgr.upload_sealer("r").unwrap();
        mgr.reset_room_key("r").await.unwrap();
        let named = mgr.upload_sealer("r").unwrap().key.kid;
        mgr.reset_room_key("r").await.unwrap();
        let mut w = ws(Some((true, false)), RoomIs::Encrypted);
        let room = serde_json::json!({"_id": "r", "t": "p", "encrypted": true, "e2eKeyId": named});
        w.apply_room(Change::Updated, serde_json::from_value(room).unwrap());
        w.set_e2e(Some(mgr.clone()));
        assert!(newer_key_known(&w, "r", &held));
        assert!(!newer_key_known(&w, "r", &mgr.upload_sealer("r").unwrap()));
    }

    /// A message accepted or sent once while its room encrypted never gets a
    /// plaintext form, whatever takes the encryption away; its seal lasts as
    /// long as the message is pending or scheduled.
    #[tokio::test]
    async fn a_sealed_message_has_no_plaintext_form() {
        let mgr = ready_manager().await;
        let set = |w: &mut Workspace, id: &str, v: bool| {
            let value = serde_json::json!(v);
            let id = id.into();
            let setting = Setting {
                id,
                value,
                ..Default::default()
            };
            w.apply_setting(Change::Updated, setting);
        };
        let room = |w: &mut Workspace, encrypted: bool| {
            let room = Room {
                id: "r".into(),
                t: RoomType::Private,
                encrypted: Some(encrypted),
                ..Default::default()
            };
            w.apply_room(Change::Updated, room);
        };
        let encrypting = || {
            let mut w = ws(Some((true, true)), RoomIs::Encrypted);
            w.set_e2e(Some(mgr.clone()));
            w
        };
        let refusal = |w: &Workspace, m: &Message| match prepare_send(w, m) {
            None => "plain",
            Some(Ok(_)) => "encrypted",
            Some(Err(SendRefusal::EncryptionOff)) => "off",
            Some(Err(SendRefusal::Blocked(Blocked::NoKey))) => "no key",
            Some(Err(_)) => "other",
        };
        let m = new("secret");
        let plain = Message {
            id: "p".into(),
            ..new("readable")
        };
        for how in ["accepted", "sent", "scheduled"] {
            let mut w = encrypting();
            match how {
                "accepted" => w.add_pending(m.clone()),
                "sent" => {
                    room(&mut w, false);
                    w.add_pending(m.clone());
                    assert!(!w.is_sealed("n"), "accepted by a plain room");
                    room(&mut w, true);
                    w.mark_pending_sending("r", None, "n");
                }
                _ => w.schedule_message(m.clone(), 1),
            }
            assert_eq!(refusal(&w, &m), "encrypted", "{how}");
            assert!(!held_by_seal(&w, &m));
            // The key went; the server allows plaintext.
            w.set_e2e(None);
            assert_eq!(refusal(&w, &m), "no key", "{how}");
            assert_eq!(held_for(&w, &m), WaitFor::Room(Blocked::NoKey));
            assert_eq!(refusal(&w, &plain), "plain");
            // Off on the server, off in the room.
            set(&mut w, "E2E_Enable", false);
            assert_eq!(refusal(&w, &m), "off", "{how}");
            set(&mut w, "E2E_Enable", true);
            room(&mut w, false);
            assert_eq!(refusal(&w, &m), "off", "{how}");
            assert!(held_by_seal(&w, &m) && !held_by_seal(&w, &plain));
            assert_eq!(held_for(&w, &m), WaitFor::Encryption);
            assert_eq!(refusal(&w, &plain), "plain");
        }
        // Due, sent now, back as failed: the seal stays.
        let mut w = encrypting();
        w.schedule_message(m.clone(), 1);
        room(&mut w, false);
        for back in [false, true] {
            if back {
                w.return_failed_scheduled(m.clone(), "refused");
                assert!(w.pending_messages("r").is_empty() && w.is_sealed("n"));
                // The server names its id: the entry is still there.
                w.apply_message(m.clone());
                assert!(w.is_sealed("n"));
                assert!(w.take_scheduled_now("n", 1).is_some());
            } else {
                assert_eq!(w.take_due_scheduled(1, true).send.len(), 1);
            }
            assert!(w.is_sealed("n"));
            w.add_pending(m.clone());
            assert_eq!(refusal(&w, &m), "off");
        }
        // Gone with the message.
        w.discard_pending("r", None, "n");
        assert!(!w.is_sealed("n"));
        let mut w = encrypting();
        w.add_pending(m.clone());
        w.apply_message(m.clone());
        assert!(!w.is_sealed("n"));
        w.schedule_message(m, 1);
        w.remove_scheduled("n");
        assert!(!w.is_sealed("n"));
    }

    /// A new text of a scheduled message is written when it is saved: what the
    /// room asks then stays, and is never weakened by a later edit.
    #[tokio::test]
    async fn a_new_text_of_a_scheduled_message_is_sealed_as_its_room_is() {
        let mgr = ready_manager().await;
        let room = |w: &mut Workspace, encrypted: bool| {
            let room = Room {
                id: "r".into(),
                t: RoomType::Private,
                encrypted: Some(encrypted),
                ..Default::default()
            };
            w.apply_room(Change::Updated, room);
        };
        for (allowed, key, sealed) in [
            (true, true, true),
            (false, true, true),
            (false, false, true),
            (true, false, false),
        ] {
            let at = format!("{allowed} {key}");
            let mut w = ws(Some((true, allowed)), RoomIs::Encrypted);
            room(&mut w, false);
            w.schedule_message(new("plain"), 1);
            room(&mut w, true);
            if key {
                w.set_e2e(Some(mgr.clone()));
            }
            assert!(!w.set_scheduled_text("n", "plain"), "the same text");
            assert!(!w.is_sealed("n") && !w.asks_before_plain("n"), "{at}");
            assert!(w.set_scheduled_text("n", "secret"));
            assert_eq!(w.is_sealed("n"), sealed, "{at}");
            assert_eq!(w.asks_before_plain("n"), !sealed, "{at}");
            room(&mut w, false);
            let m = w.scheduled().get("n").unwrap().message.clone();
            assert!(w.set_scheduled_text("n", "other"));
            assert_eq!(w.is_sealed("n"), sealed, "{at}");
            assert!(held_by_seal(&w, &m), "{at}");
            match message_mode(&w, &m) {
                Mode::Blocked => assert!(sealed, "{at}"),
                Mode::Unencrypted => assert!(!sealed, "{at}"),
                mode => panic!("{at}: {mode:?}"),
            }
        }
        // The room is not known: it may be a plain one.
        let mut w = ws(Some((true, false)), RoomIs::SubOnly);
        w.schedule_message(new("plain"), 1);
        assert!(w.set_scheduled_text("n", "text"));
        assert!(w.asks_before_plain("n"));
    }

    /// With the keys ready: sends and edits are encrypted, a text too large
    /// for the gate is told before, and an edit refuses what it cannot keep.
    #[tokio::test]
    async fn sends_and_edits_with_the_keys() {
        let mgr = ready_manager().await;
        let mut w = ws(Some((true, false)), RoomIs::Encrypted);
        w.set_e2e(Some(mgr.clone()));
        assert!(mode(&w, "r").manager().is_some());
        let out = match prepare_send(&w, &new("secret word")) {
            Some(Ok(out)) => out,
            other => panic!("not encrypted: {}", other.is_some()),
        };
        assert!(!out.content.to_string().contains("secret"));
        let long = "a".repeat(800_000);
        assert!(too_large(&w, "r", &long));
        assert!(!too_large(&w, "r", "short"));
        assert!(!too_large(
            &ws(Some((false, false)), RoomIs::Encrypted),
            "r",
            &long
        ));
        assert!(matches!(
            prepare_send(&w, &new(&long)),
            Some(Err(SendRefusal::Encrypt(E2eManagerError::TooLarge)))
        ));
        let sent = Message {
            id: "e".into(),
            rid: "r".into(),
            t: Some("e2e".into()),
            content: Some(out.content.clone()),
            ..Default::default()
        };
        let edited = match prepare_edit(&w, "r", &sent, "edited", true) {
            Some(Ok(e)) => e,
            other => panic!("not encrypted: {}", other.is_some()),
        };
        assert_ne!(edited.content, out.content);
        assert!(matches!(
            prepare_edit(&w, "r", &sent, &long, true),
            Some(Err(EditRefusal::Encrypt(E2eManagerError::TooLarge)))
        ));
        // Shown decrypted but the stored envelope does not decrypt.
        let broken = Message {
            content: Some(
                serde_json::json!({"algorithm": "rc.v2.aes-sha2", "kid": "k",
                "iv": "AAAA", "ciphertext": "AAAA"}),
            ),
            id: "b".into(),
            ..sent.clone()
        };
        assert!(matches!(
            prepare_edit(&w, "r", &broken, "x", true),
            Some(Err(EditRefusal::Unreadable))
        ));
        // Another room's copy, though that room is encrypted with a key too.
        w.apply_room(
            Change::Inserted,
            Room {
                id: "other".into(),
                t: RoomType::Private,
                encrypted: Some(true),
                ..Default::default()
            },
        );
        assert!(mode(&w, "other").manager().is_some());
        assert!(matches!(
            prepare_edit(&w, "other", &sent, "x", true),
            Some(Err(EditRefusal::Unavailable))
        ));
        // A plaintext message in a room that must stay encrypted.
        let plain = Message {
            id: "p".into(),
            rid: "r".into(),
            msg: "old".into(),
            ..Default::default()
        };
        assert!(matches!(
            prepare_edit(&w, "r", &plain, "x", false),
            Some(Err(EditRefusal::PlaintextRefused))
        ));
    }
}
