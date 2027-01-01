//! What the snapshots say about end-to-end encrypted rooms and messages
//! (`docs/mobile.md`, "End-to-end encryption"): a row's decrypted mark or
//! why it shows no text, why the composer may not send, a room's key and
//! what its body shows instead of messages. Every value is an enum or a
//! bool: no text.
//!
//! "Decrypted" is always the verified test of the account's
//! [`Shown`] (`Shown::is_decrypted`): the marker this instance wrote for
//! this version of the message, never a marker the server sent or another
//! account's.

use rocketchat::ServerUrl;
use rocketchat::models::{Message, MessageAttachment, RoomType};
use rustket_core::Workspace;
use rustket_core::e2e::files::{self as e2e_files, FileRegistry};
use rustket_core::e2e::memory::Why;
use rustket_core::e2e::outgoing::{self, Mode, UploadMode};
use rustket_core::e2e::room_menu;
use rustket_core::e2e::shown::{self, Hooks, MarkAttachment, Shown, State};
use rustket_core::e2e::status::{self, BodyState};
use rustket_core::e2e::{AccountE2eState, RoomE2eState};
use rustket_core::permissions;
use rustket_core::room_list::{Preview, PreviewKind};

use crate::error::{FfiError, Refusal};

/// A row whose text arrived end-to-end encrypted and was decrypted on this
/// device (`MessageRow.encrypted`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum EncryptedMark {
    /// Decrypted: draw a lock mark by the row.
    Decrypted,
    /// Decrypted, but the server's copy also carried unencrypted content
    /// (the message was edited in plain text, or the server holds
    /// attachments the encrypted message does not have): draw the lock and
    /// a note that part of the message was not encrypted
    /// (`e2e.msg_plaintext_edit`).
    DecryptedPlaintextEdited,
}

/// Why an encrypted row shows no text (`MessageBody::Encrypted`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum EncryptedReason {
    /// The account's keys are not loaded (the passphrase is not entered,
    /// encryption is off, or the keys are still loading and nothing is known
    /// of the message).
    Locked,
    /// The account is ready; the room's key has not arrived yet.
    Waiting,
    /// No key of this device opens the message. Also an earlier answer, shown
    /// while the keys are still to come: it may change by itself.
    NoKey,
    /// The key was found but the message did not decrypt. Also an earlier
    /// answer, as with `NoKey`.
    KeyError,
    /// A format this app does not read, or a malformed message.
    Unsupported,
    /// The encrypted part was larger than the app keeps: nothing to decrypt.
    TooLarge,
}

/// Why the composer may not send into an encrypted room
/// (`SendAvailability::EncryptionRequired`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum EncryptionBlock {
    /// The server's encryption settings are not known yet.
    SettingsUnknown,
    /// Whether the room is encrypted is not known yet.
    RoomUnknown,
    /// The account's keys are locked: enter the passphrase.
    Locked,
    /// The account is ready and the room's handshake has ended without a key:
    /// another member has to share it.
    WaitingKeys,
    /// Encryption is not available for this room now (the account's keys
    /// failed, or are disabled).
    Unavailable,
    /// What is missing comes by itself: the account's keys are being loaded
    /// (`Encryption::Loading`, after every return from the background), or
    /// the room's own handshake has not ended (`RoomKeyState::Establishing`)
    /// or not begun (encryption was just switched on in it). Not while keys
    /// that failed are tried again: they stay `Unavailable`.
    /// Nothing goes out. Keep the message field with what is typed in it and
    /// its keyboard, its buttons off, and say `e2e.account_state_loading`
    /// only when it lasts (`docs/mobile.md`, Writing in an encrypted room).
    KeysLoading,
}

/// Why the person is asked before readable text goes into a room that was
/// encrypted (`SendAvailability::AskUnencrypted`, the core's `Why`): show the
/// sentence and a button "Write unencrypted" (`e2e.ask_agree`) that calls
/// `Room.write_unencrypted` with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum UnencryptedReason {
    /// The room was encrypted and is not any more, or it cannot be said that
    /// it never was (`e2e.ask_room_off`).
    RoomOff,
    /// The room is encrypted and the server has encryption switched off
    /// (`e2e.ask_server_off`).
    ServerOff,
    /// The room is encrypted, this device has no key for it, and the server
    /// takes unencrypted messages there (`e2e.ask_no_key`).
    NoKey,
}

impl UnencryptedReason {
    pub(crate) fn why(self) -> Why {
        match self {
            Self::RoomOff => Why::RoomOff,
            Self::ServerOff => Why::ServerOff,
            Self::NoKey => Why::NoKey,
        }
    }
}

/// Why words typed to search a room are not sent to the server
/// (`RoomEncryption.search`): show the sentence in place of the search field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum SearchBlock {
    /// The room is encrypted: the server cannot read what it would search
    /// (`e2e.search_encrypted`, for file names `e2e.search_encrypted_files`).
    /// A call answers `Refused { Encrypted }`.
    Encrypted,
    /// The room was or may have been encrypted, and the person has not agreed
    /// to readable text in it (`e2e.search_asks`; the question stands over the
    /// composer). A call answers `Refused { MaybeEncrypted }`.
    Asks,
    /// As `Asks`, but the person may not write there, so nothing else asks:
    /// show `e2e.search_asks_here` with the button `e2e.search_allow`, which
    /// calls `Room.write_unencrypted(RoomOff)`.
    AsksHere,
    /// Whether the room is encrypted is not known yet, also while only saved
    /// data is shown (`e2e.search_unknown`). A call answers
    /// `Refused { EncryptionUnknown }`.
    Unknown,
}

impl SearchBlock {
    fn refusal(self) -> Refusal {
        match self {
            Self::Encrypted => Refusal::Encrypted,
            Self::Asks | Self::AsksHere => Refusal::MaybeEncrypted,
            Self::Unknown => Refusal::EncryptionUnknown,
        }
    }
}

/// Why room `rid` is not searched on the server now, if it is not (the core's
/// `outgoing::room_search_block`): the header's word and the calls'.
pub(crate) fn search_block(ws: &Workspace, rid: &str) -> Option<SearchBlock> {
    outgoing::room_search_block(ws, rid).map(|b| match b {
        outgoing::SearchBlock::Encrypted => SearchBlock::Encrypted,
        outgoing::SearchBlock::Asks if permissions::post_block(ws, rid).is_some() => {
            SearchBlock::AsksHere
        }
        outgoing::SearchBlock::Asks => SearchBlock::Asks,
        outgoing::SearchBlock::Unknown => SearchBlock::Unknown,
    })
}

/// The refusal of a request that carries words to search room `rid`; read at
/// each request.
pub(crate) fn check_search(ws: &Workspace, rid: &str) -> Result<(), FfiError> {
    match search_block(ws, rid) {
        Some(b) => Err(FfiError::Refused {
            refusal: b.refusal(),
        }),
        None => Ok(()),
    }
}

/// A room's end-to-end encryption (`RoomHeader.encryption`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Record)]
pub struct RoomEncryption {
    /// The room is end-to-end encrypted: offer what that brings (switching it
    /// off, `body`). The key mark follows `marked`.
    pub encrypted: bool,
    /// The state of the room's key on this device; `Off` when the room is
    /// not encrypted.
    pub key: RoomKeyState,
    /// What the room's body shows instead of its messages, when anything:
    /// an encrypted room on a server that does not allow unencrypted
    /// messages, while the account's keys are locked, the room's key has
    /// not arrived, or a generated passphrase waits to be saved.
    pub body: Option<EncryptedBody>,
    /// What happens to a text sent here now: say "messages you send here
    /// are encrypted" (`Encrypted`) or "are not encrypted" (`NotEncrypted`:
    /// the room's key is not usable and the server allows unencrypted
    /// messages; the desktop's hint above the composer).
    pub sending: SendEncryption,
    /// `Room.set_encrypted` may be called: offer "Disable encryption" when
    /// `encrypted`, else "Enable encryption" (the core's `toggle_offered`: a
    /// private group or direct message on a server with encryption on, the
    /// permissions in a group, the account's keys loaded unless the room is
    /// encrypted already, and not a federated room). Ask the person to
    /// confirm.
    #[uniffi(default = false)]
    pub can_toggle: bool,
    /// `Room.reset_encryption_key` may be called (the core's `can_reset`:
    /// the account's keys loaded, the room encrypted with a key, the
    /// permission, and its key not being set up right now). Ask the person
    /// to confirm.
    #[uniffi(default = false)]
    pub can_reset_key: bool,
    /// A file sent here now (`Room.send_file`) goes out encrypted on this
    /// device: its bytes, name, type and description only inside the
    /// ciphertext. False when files are refused (`RoomHeader.upload`) or go
    /// out as they are (not an encrypted room, or the server keeps files
    /// unencrypted and allows unencrypted messages). In an encrypted room
    /// whose `RoomHeader.upload` is `Allowed`, false means a file goes out
    /// unencrypted (also while texts go encrypted): warn before a file is
    /// picked (`docs/mobile.md`, Encrypted files).
    #[uniffi(default = false)]
    pub files_encrypted: bool,
    /// Draw the header's key mark: the room is encrypted and no readable text
    /// goes into it. False while the question before readable text is open
    /// (`SendAvailability::AskUnencrypted`) and after a yes to it.
    #[uniffi(default = false)]
    pub marked: bool,
    /// Why words typed to search the room, to filter its threads or the names
    /// of its files are not sent to the server; `None`: they may be. Those
    /// calls refuse by the same rule.
    #[uniffi(default = None)]
    pub search: Option<SearchBlock>,
}

impl RoomEncryption {
    /// A room that is not encrypted.
    pub(crate) const OFF: Self = Self {
        encrypted: false,
        key: RoomKeyState::Off,
        body: None,
        sending: SendEncryption::Off,
        can_toggle: false,
        can_reset_key: false,
        files_encrypted: false,
        marked: false,
        search: None,
    };
}

/// How a text sent into a room goes out (`RoomEncryption.sending`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum SendEncryption {
    /// Nothing to say: not an encrypted room, encryption is off on the
    /// server, or sending is refused (`RoomHeader.send` says why).
    Off,
    /// Encrypted on this device with the room's key.
    Encrypted,
    /// As plain text: the room is encrypted, its key is not usable here
    /// (the account's keys are loaded or known to be locked; never while
    /// they load or the app is suspended), the server allows unencrypted
    /// messages and the person agreed to it.
    NotEncrypted,
    /// As plain text into a room that was encrypted, because the person
    /// agreed to it (`Room.write_unencrypted`): the room's or the server's
    /// encryption is off. Say so in the empty composer
    /// (`room_composer.placeholder_room_readable`).
    Agreed,
}

/// The state of a room's key on this device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum RoomKeyState {
    /// The account's keys are not loaded: no room key can be.
    Locked,
    /// The key is being loaded or created.
    Establishing,
    /// Another member must hand this device the key.
    WaitingKeys,
    Ready,
    Failed,
    /// Not an encrypted room (or one whose type cannot be).
    Off,
}

/// What replaces an encrypted room's messages (`RoomEncryption.body`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum EncryptedBody {
    /// `Account.encryption_unlock` first.
    EnterPassphrase,
    /// A generated passphrase waits to be saved
    /// (`Account.encryption_passphrase`). Not while the room's key is
    /// `WaitingKeys` or `Failed`: saving does not bring it.
    SavePassphrase,
    /// The room's key has not arrived: another member has to share it. Never
    /// while the room's handshake runs (`RoomKeyState::Establishing`). Also
    /// while a passphrase waits to be saved, and then for a `Failed` key too,
    /// as the composer's block says.
    WaitingKeys,
}

/// The mark of row `m`: `None` unless `shown` decrypted this version of it.
pub(crate) fn mark(shown: &Shown, m: &Message) -> Option<EncryptedMark> {
    if shown::is_stub(m) {
        return None;
    }
    match shown.state(m) {
        Some(State::Decrypted { plaintext: false }) => Some(EncryptedMark::Decrypted),
        Some(State::Decrypted { plaintext: true }) => Some(EncryptedMark::DecryptedPlaintextEdited),
        _ => None,
    }
}

/// Why encrypted row `m` shows no text.
pub(crate) fn reason(ws: &Workspace, shown: &Shown, m: &Message) -> EncryptedReason {
    if shown::is_stub(m) {
        return if m.bounded.encrypted_too_large {
            EncryptedReason::TooLarge
        } else {
            EncryptedReason::Unsupported
        };
    }
    match shown.state(m) {
        Some(State::Locked) => EncryptedReason::Locked,
        Some(State::Waiting) => EncryptedReason::Waiting,
        Some(State::NoKey) => EncryptedReason::NoKey,
        Some(State::KeyError) => EncryptedReason::KeyError,
        Some(State::Unsupported) => EncryptedReason::Unsupported,
        // Not processed by this account (yet): by its keys.
        Some(State::Raw | State::Decrypted { .. }) => {
            if ws.e2e().is_some_and(|g| g.account_state().has_keys()) {
                EncryptedReason::Waiting
            } else {
                EncryptedReason::Locked
            }
        }
        // `content` on a message of another type: not a format read here.
        None => EncryptedReason::Unsupported,
    }
}

/// Whether `m` shows text: not encrypted, or decrypted by `shown` (and not
/// a stub, which has nothing to decrypt).
pub(crate) fn readable(shown: &Shown, m: &Message) -> bool {
    !m.is_encrypted() || (shown.is_decrypted(m) && !shown::is_stub(m))
}

/// `p`, the core's preview of `m`, as the encrypted placeholder when `shown`
/// has not decrypted `m` (the core's own rule believes any marker of this
/// process).
pub(crate) fn guard_preview(shown: &Shown, m: &Message, p: &mut Preview) {
    if p.kind == PreviewKind::Encrypted || readable(shown, m) {
        return;
    }
    p.kind = PreviewKind::Encrypted;
    p.i18n_key = "preview.encrypted".into();
    p.text = None;
    p.system_type = None;
}

/// How a text goes into `rid` now: the core's `outgoing::mode`, except that
/// `Unencrypted` ("this device cannot encrypt here and the server allows
/// plain text") holds only once this device knows it has no key for the
/// room ([`no_key_here`]). While the app is suspended (the manager is
/// stopped), after a session start until the keys are loaded, while loading
/// them failed, and while the room's own key is still being loaded, created
/// or accepted, an encrypted room is `Blocked`: the key may be on the
/// device, so nothing goes out as plain text. The one decision of `send`,
/// `retry_send`, the suggestions and the header.
pub(crate) fn send_mode(ws: &Workspace, rid: &str) -> Mode {
    match outgoing::mode(ws, rid) {
        Mode::Unencrypted if !no_key_here(ws, rid) => Mode::Blocked,
        m => m,
    }
}

/// The upload mode of `rid` (`outgoing::upload_mode`) under the send mode
/// [`send_mode`]: the one decision of `send_file`, `retry_upload` and the
/// header's `upload`.
pub(crate) fn upload_mode(ws: &Workspace, rid: &str) -> UploadMode {
    outgoing::upload_mode_with(ws, rid, send_mode(ws, rid))
}

/// The account's manager runs (the facade sets it in the workspace only
/// while it runs) and knows that it cannot encrypt in `rid`: its keys are
/// locked (`EnterPassword`), or they are loaded (`Ready`, `SavePassword`)
/// and the room's handshake ended without a key (`WaitingKeys`: another
/// member must provide it; `Error`). Not started, loading, read-only and a
/// failure of the account; a room not started, establishing, creating or
/// receiving its key, `Ready` and `Disabled` (the workspace says encrypted)
/// are not.
fn no_key_here(ws: &Workspace, rid: &str) -> bool {
    ws.e2e().is_some_and(|m| match m.account_state() {
        AccountE2eState::EnterPassword { .. } => true,
        AccountE2eState::Ready | AccountE2eState::SavePassword => matches!(
            m.room_state(rid),
            RoomE2eState::WaitingKeys | RoomE2eState::Error(_)
        ),
        _ => false,
    })
}

/// The question of `rid` that is open before readable text goes into it: the
/// core's, except that one for a missing key waits until this device knows
/// that it has none ([`no_key_here`]).
pub(crate) fn question(ws: &Workspace, rid: &str) -> Option<UnencryptedReason> {
    match outgoing::open_question(ws, rid)? {
        Why::RoomOff => Some(UnencryptedReason::RoomOff),
        Why::ServerOff => Some(UnencryptedReason::ServerOff),
        Why::NoKey => no_key_here(ws, rid).then_some(UnencryptedReason::NoKey),
    }
}

/// The block of an encrypted room whose send mode is `Blocked` (the
/// desktop's composer notice, `e2e::room::composer_block`, with a state of
/// its own while the keys come by themselves).
pub(crate) fn block(ws: &Workspace, rid: &str) -> EncryptionBlock {
    if !outgoing::settings_loaded(ws) {
        return EncryptionBlock::SettingsUnknown;
    }
    if !outgoing::room_known(ws, rid) {
        return EncryptionBlock::RoomUnknown;
    }
    let on = outgoing::settings(ws).enabled;
    let Some(m) = ws.e2e() else {
        return if on {
            EncryptionBlock::KeysLoading
        } else {
            EncryptionBlock::Unavailable
        };
    };
    match m.account_state() {
        AccountE2eState::EnterPassword { .. } => EncryptionBlock::Locked,
        // `Disabled` with encryption on: made, not started yet
        // (`Encryption::Loading` too). Tried again after a failure they are
        // failed until they are there.
        AccountE2eState::Disabled | AccountE2eState::LoadingKeys if on && !m.keys_failed() => {
            EncryptionBlock::KeysLoading
        }
        AccountE2eState::Ready | AccountE2eState::SavePassword => match m.room_state(rid) {
            RoomE2eState::WaitingKeys | RoomE2eState::Error(_) => EncryptionBlock::WaitingKeys,
            // The manager never makes a key for a room of another type.
            RoomE2eState::Disabled if !takes_key(ws, rid) => EncryptionBlock::WaitingKeys,
            // `Disabled`: the manager has not seen yet that the room is
            // encrypted now.
            _ => EncryptionBlock::KeysLoading,
        },
        AccountE2eState::Disabled
        | AccountE2eState::LoadingKeys
        | AccountE2eState::DisabledReadOnly
        | AccountE2eState::Error(_) => EncryptionBlock::Unavailable,
    }
}

/// Whether room `rid` is of a type that can be encrypted.
fn takes_key(ws: &Workspace, rid: &str) -> bool {
    ws.room(rid)
        .is_some_and(|e| matches!(e.room_type(), RoomType::Private | RoomType::Direct))
}

/// The key of a room in `state`, the account's keys being loaded.
fn key_state(state: &RoomE2eState) -> RoomKeyState {
    match state {
        RoomE2eState::NotStarted
        | RoomE2eState::Establishing
        | RoomE2eState::CreatingKeys
        | RoomE2eState::KeysReceived => RoomKeyState::Establishing,
        RoomE2eState::WaitingKeys => RoomKeyState::WaitingKeys,
        RoomE2eState::Ready => RoomKeyState::Ready,
        RoomE2eState::Disabled => RoomKeyState::Off,
        RoomE2eState::Error(_) => RoomKeyState::Failed,
    }
}

/// The encryption of room `rid` for its header.
pub(crate) fn room(ws: &Workspace, rid: &str) -> RoomEncryption {
    let can_toggle = room_menu::toggle_offered(ws, rid);
    let agreed = outgoing::readable_by_answer(ws, rid);
    if !outgoing::room_encrypted(ws, rid) {
        return RoomEncryption {
            can_toggle,
            sending: if agreed && permissions::post_block(ws, rid).is_none() {
                SendEncryption::Agreed
            } else {
                SendEncryption::Off
            },
            search: search_block(ws, rid),
            ..RoomEncryption::OFF
        };
    }
    let key = match ws.e2e() {
        Some(m) if m.account_state().has_keys() => key_state(&m.room_state(rid)),
        _ => RoomKeyState::Locked,
    };
    let sending = match send_mode(ws, rid) {
        _ if permissions::post_block(ws, rid).is_some() => SendEncryption::Off,
        Mode::Encrypt(_) => SendEncryption::Encrypted,
        Mode::Unencrypted => SendEncryption::NotEncrypted,
        Mode::Plain if agreed => SendEncryption::Agreed,
        Mode::Plain | Mode::Blocked => SendEncryption::Off,
    };
    let files_encrypted = permissions::post_block(ws, rid).is_none()
        && matches!(upload_mode(ws, rid), UploadMode::Encrypt(_));
    RoomEncryption {
        encrypted: true,
        marked: !agreed && question(ws, rid).is_none(),
        key,
        sending,
        files_encrypted,
        body: status::body_state(ws, rid).map(|b| match b {
            BodyState::EnterPassword => EncryptedBody::EnterPassphrase,
            BodyState::SavePassword => EncryptedBody::SavePassphrase,
            BodyState::WaitingKeys => EncryptedBody::WaitingKeys,
        }),
        can_toggle,
        can_reset_key: room_menu::can_reset(ws, rid),
        search: search_block(ws, rid),
    }
}

/// An attachment of a decrypted payload (`Hooks::mark_attachment`): an
/// encrypted file's key goes into the account's registry `files` and its
/// addresses are marked (`rustket_core::e2e::files`); the shown copy keeps
/// no key and no thumbnail. An address the registry could not mark (a key
/// it cannot read) is dropped, never shown as the ciphertext's; a marker an
/// unencrypted attachment of the payload brings is removed, and an address
/// that brings more than one is dropped.
fn mark_file(
    files: &FileRegistry,
    a: &mut MessageAttachment,
    server: &ServerUrl,
    rid: &str,
    mid: &str,
    index: usize,
) {
    if a.encryption.is_none() {
        for f in [
            &mut a.title_link,
            &mut a.image_url,
            &mut a.audio_url,
            &mut a.video_url,
        ] {
            if let Some(base) = f.as_deref().and_then(e2e_files::strip) {
                // A marker under the marker would still open another
                // message's file: no address then.
                *f = (!e2e_files::is_marked(base)).then(|| base.to_owned());
            }
        }
        return;
    }
    // Normalised first, as the rows give them (`own_asset`): the address a
    // host passes back is the one the key was recorded for. Another
    // server's address is dropped (it could not be fetched with the key).
    for f in [
        &mut a.title_link,
        &mut a.image_url,
        &mut a.audio_url,
        &mut a.video_url,
    ] {
        *f = f
            .as_deref()
            .map(|u| e2e_files::strip(u).unwrap_or(u))
            .and_then(|u| crate::dto::attachment::own_asset(server, u));
    }
    files.mark_attachment(a, server, rid, mid, index);
    for f in [
        &mut a.title_link,
        &mut a.image_url,
        &mut a.audio_url,
        &mut a.video_url,
    ] {
        if !f.as_deref().is_some_and(e2e_files::is_marked) {
            *f = None;
        }
    }
    a.encryption = None;
    a.hashes = None;
    a.thumb_url = None;
}

/// The hook of the passes that decrypt shown messages, bound to the
/// account's file registry.
pub(crate) fn marker(
    files: &FileRegistry,
) -> impl Fn(&mut MessageAttachment, &ServerUrl, &str, &str, usize) + '_ {
    move |a, server, rid, mid, index| mark_file(files, a, server, rid, mid, index)
}

pub(crate) fn hooks<'a>(mark: &'a MarkAttachment<'a>) -> Hooks<'a> {
    Hooks {
        mark_attachment: Some(mark),
        pinned_text: None,
    }
}

/// Decrypts `list` (messages outside the workspace) as the account's passes
/// do, the keys of their files going into `files`.
pub(crate) fn process_list(
    shown: &Shown,
    ws: &Workspace,
    server: &ServerUrl,
    files: &FileRegistry,
    list: &mut [Message],
) {
    let mark = marker(files);
    shown.process_list(ws, server, list, hooks(&mark));
}

/// A rule of a new encryption passphrase (`PassphraseRules.rules`), in the
/// order to list them. Sentences: the desktop's `e2e.account_rule_*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum PassphraseRuleKind {
    /// At least 30 characters (`e2e.account_rule_length`).
    Length,
    /// A lowercase letter (`e2e.account_rule_lower`).
    Lowercase,
    /// An uppercase letter (`e2e.account_rule_upper`).
    Uppercase,
    /// A digit (`e2e.account_rule_digit`).
    Digit,
    /// A special character (`e2e.account_rule_special`).
    Special,
    /// Latin letters, digits and symbols only (`e2e.account_rule_ascii`).
    Ascii,
}

/// One rule and whether the candidate meets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Record)]
pub struct PassphraseRuleCheck {
    pub rule: PassphraseRuleKind,
    pub met: bool,
}

/// `Account.encryption_passphrase_rules`: the six rules with their state,
/// and whether all are met (the passphrase may be set).
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct PassphraseRules {
    pub rules: Vec<PassphraseRuleCheck>,
    pub all_met: bool,
}
