use rocketchat::session::log_safe;

/// Errors returned to the Swift and Kotlin code. Every `reason` is safe to log
/// and to show: it never holds a secret, and never echoes user input.
///
/// The variants follow the desktop's error texts (`errors.*`), so the host can
/// pick a localised sentence by variant. Inside snapshots the same error
/// travels as [`ErrorInfo`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiError {
    // Not `message`: in Kotlin that field would clash with Throwable.message.
    /// A bug or an unexpected answer (after a write: one the server may have
    /// carried out).
    #[error("internal error: {reason}")]
    Internal { reason: String },
    /// The host passed a value the call does not accept.
    #[error("invalid argument: {reason}")]
    InvalidArgument { reason: String },
    /// Not available on this platform or in this version.
    #[error("unsupported: {reason}")]
    Unsupported { reason: String },
    /// A required initialisation has not run (Android: `NativeBridge.initTls`;
    /// `Rustket.start` for calls that need the config).
    #[error("not initialized: {reason}")]
    NotInitialized { reason: String },
    /// The server address cannot be used.
    #[error("invalid server address: {reason}")]
    InvalidUrl { reason: String },
    /// The server could not be reached, or the connection broke off before
    /// its answer was read whole (worth retrying a read; after a write, the
    /// write may have happened).
    #[error("network error: {reason}")]
    Network { reason: String },
    /// The server did not answer in time.
    #[error("timed out")]
    Timeout,
    /// The server certificate is not trusted.
    #[error("certificate not trusted{}", .host.as_deref().map(|h| format!(" for {h}")).unwrap_or_default())]
    Certificate { host: Option<String> },
    /// The TLS handshake failed for another reason.
    #[error("TLS error: {reason}")]
    Tls { reason: String },
    /// The address answers, but not as a Rocket.Chat server.
    #[error("not a Rocket.Chat server")]
    NotRocketChat,
    /// The server asks to slow down; `retry_after_ms` when it said for how long.
    #[error("rate limited")]
    RateLimited { retry_after_ms: Option<u64> },
    /// The credentials or the session token were rejected; with
    /// `TwoFactorAttemptsExceeded`, too many wrong two-factor codes, and the
    /// prompt stays.
    #[error("unauthorized ({rejection:?})")]
    Unauthorized { rejection: AuthRejection },
    /// The two-factor code was wrong or expired, or the current password
    /// that confirms a call was wrong (`Account.delete_own_account`: also
    /// the user name typed by a user without a password); the prompt stays.
    #[error("invalid two-factor code")]
    TwoFactorInvalid,
    /// The server refused the request; `reason` is its message. For an
    /// action (a send, a history page, a read mark) only a failure of the
    /// server (HTTP 5xx), with the fixed reason "the server failed (HTTP
    /// <status>)": its refusals are `Refused`. `Account.delete_own_account`:
    /// also any other failure the server reports (HTTP 400), with the fixed
    /// reason "the server failed during the deletion"; the outcome is not
    /// known.
    #[error("server error: {reason}")]
    Server { reason: String },
    /// A two-factor code or a confirmation came with no login waiting for it.
    #[error("no login in progress")]
    NoLoginInProgress,
    /// The account is signed out.
    #[error("not signed in")]
    NotSignedIn,
    /// The call needs a live connection (suspended, or not connected yet).
    #[error("not connected")]
    NotConnected,
    /// No configured server has this id.
    #[error("unknown server")]
    UnknownServer,
    /// The room is not (or no longer) in the account's room list.
    #[error("unknown room")]
    UnknownRoom,
    /// The server is configured already, as `server_id`.
    #[error("server already added")]
    ServerExists { server_id: String },
    /// The room is end-to-end encrypted and nothing can be encrypted for
    /// it now (`RoomHeader.send` says why), or the encryption of a send
    /// failed (a failed row's error): never sent as plain text.
    #[error("the room requires encryption")]
    EncryptionRequired,
    /// The message is longer than the server's limit of `max` UTF-16 units,
    /// or over the client's bound of 1 MiB of UTF-8, given as `max` =
    /// 349,525 units (a text of at most that many always fits).
    #[error("message longer than {max}")]
    MessageTooLong { max: u32 },
    /// The operation was cancelled (a newer login, `cancel_login`, shutdown).
    #[error("cancelled")]
    Cancelled,
    /// The account stopped after an internal failure; `Account.reconnect`
    /// restarts it while its `Rustket` exists.
    #[error("account stopped")]
    AccountStopped,
    /// The server's address is `http://` and not this device (loopback),
    /// and the host does not allow cleartext (`Rustket.set_allow_cleartext`):
    /// nothing was sent. A screen can say that the app connects only over
    /// HTTPS. `reason` never quotes the address.
    #[error("cleartext not allowed: {reason}")]
    CleartextNotAllowed { reason: String },
    /// The server or one of the facade's rules refused this action; nothing
    /// was done. No text: the server's would repeat what the user typed,
    /// so a screen puts its own sentence to `refusal`.
    #[error("refused ({refusal:?})")]
    Refused { refusal: Refusal },
    /// A file could not be written or read on this device (a download into
    /// the cache directory). No text: the system's would name the path.
    #[error("storage error ({failure:?})")]
    Storage { failure: StorageFailure },
}

/// Why the device's storage failed (`FfiError::Storage`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum StorageFailure {
    /// No space left, or the user's or app's quota is used up. Sentence:
    /// "There is not enough space on this device."
    Full,
    /// The system refused access (permissions, a read-only file system).
    Denied,
    /// Any other failure of the file system.
    Other,
}

/// Why an action was refused (`FfiError::Refused`). Later versions add kinds;
/// the bindings come with the library, so a new kind breaks an exhaustive
/// `when`/`switch` at compile time: give each its own sentence (no `else`
/// branch that would hide one).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum Refusal {
    /// The user may not do this here: a permission is missing or a server
    /// rule forbids it (Rocket.Chat's `error-not-allowed`,
    /// `error-action-not-allowed`, `error-not-authorized`, an HTTP 403, or
    /// an HTTP 401 that is not about the session).
    NotAllowed,
    /// The message can no longer be edited or deleted: the server's time
    /// limit passed (`error-message-editing-blocked`). A delete past the
    /// limit is answered as `NotAllowed`: the server does not tell them apart.
    MessageLocked,
    /// The room does not take the user's messages now (read-only, archived,
    /// muted, blocked; not a member when the facade knows it first: the
    /// server answers that as `NotAllowed`): the room header's `send` says
    /// why once the room's state has arrived.
    RoomNotWritable,
    /// The text is a slash command (`/leave`, `/topic …`), which `send`,
    /// `retry_send` and `edit_message` never post as a message (it may
    /// carry private parameters). Nothing was sent: keep the text in the
    /// field and run it with `Room.run_command` (when there were no quotes).
    CommandNotSent,
    /// The message is not one this room shows (deleted meanwhile, never
    /// loaded, or an id of another room), or the server no longer has it
    /// (`error-message-not-found`, `error-invalid-message`, "No message
    /// found"). Refresh the screen: the timeline shows what is left.
    MessageGone,
    /// The message is not on the server yet: `Sending`, `Failed`, or a
    /// message only this client sees (a reply of the server to a command).
    /// Retry or discard a failed message instead.
    NotSent,
    /// The message is end-to-end encrypted, and its link is never given
    /// (`message_link`); or the room is, and the server cannot search it
    /// (`Room.search`, `Room.thread_list` and `Room.files` with a text).
    Encrypted,
    /// A text to search the room for (as `Encrypted`) was not sent: the room
    /// was or may have been encrypted, and the person has not agreed to
    /// readable text in it (`RoomEncryption.search`, `Room.write_unencrypted`).
    MaybeEncrypted,
    /// A text to search the room for was not sent: whether the room is
    /// encrypted is not known yet.
    EncryptionUnknown,
    /// The reaction is neither one the message carries nor an emoji this
    /// server knows. Nothing was sent.
    UnknownEmoji,
    /// The file is larger than allowed: for a download, larger than the
    /// `max_bytes` the host passed (by the server's `Content-Length` before
    /// anything is read, or by the body once it passes the limit); for an
    /// upload, larger than the server's `FileUpload_MaxFileSize`
    /// (`RoomHeader.upload_max_bytes`; the server's `error-file-too-large`).
    /// Sentence: "This file is too large."
    FileTooLarge,
    /// The server takes no files here: uploads are off
    /// (`FileUpload_Enabled`), or off in direct messages
    /// (`FileUpload_Enabled_Direct`) and this is one (`RoomHeader.upload`
    /// says which). Sentence: "Files cannot be sent here."
    UploadsOff,
    /// The file is empty. Sentence: "This file is empty."
    FileEmpty,
    /// The server does not accept files of this type
    /// (`FileUpload_MediaTypeWhiteList`, `FileUpload_MediaTypeBlackList`;
    /// the server's `error-invalid-file-type`). Sentence: "Files of this
    /// type cannot be sent here."
    FileTypeNotAllowed,
    /// The account has 50 uploads that are waiting, running or failed:
    /// let some finish, or retry or discard the failed ones. Sentence: "Too
    /// many files are waiting to be sent."
    TooManyUploads,
    /// Threads are turned off on this server (`Threads_enabled`): checked
    /// by the facade before a thread call (opening a thread, a reply, its
    /// paging). A refusal of a thread call by the server stays
    /// `NotAllowed`. Sentence: "Threads are turned off on this server."
    ThreadsOff,
    /// A room of that name exists already, possibly archived
    /// (`Account.create_room`; the server's `error-duplicate-channel-name`,
    /// `error-archived-duplicate-name`). Sentence: "This name is taken."
    NameTaken,
    /// The server's name rules refuse the name (`Account.create_room`:
    /// checked first as `check_room_name` reads them, then the server's
    /// `error-invalid-room-name`). Sentence: "This name cannot be used."
    NameInvalid,
    /// The room asks for a join code and the one given was missing or
    /// wrong (`Room.join`; the server's `error-code-required`,
    /// `error-code-invalid`). Sentence: "The code is wrong."
    WrongJoinCode,
    /// The server knows no user of that name or id, or does not show them
    /// (`Account.user_card`, the server's "User not found."; `Room.member_action`
    /// and a name of `Room.invite`, the server's `error-invalid-user`,
    /// `error-user-not-found`, `invalid-user`). Sentence: "This user was not
    /// found."
    UnknownUser,
    /// The room would be left without an owner: the user is its last owner
    /// and leaves it (`Room.leave`, `/leave` through `Room.run_command`; the
    /// server's `error-you-are-last-owner`), or a member action takes the
    /// owner role from the room's last owner or removes them
    /// (`Room.member_action`; `error-remove-last-owner`,
    /// `error-you-are-last-owner`). Name another owner first. Sentence:
    /// "The room would be left without an owner." (the guide gives one for
    /// leaving and one for a member action).
    LastOwner,
    /// `Room.run_command`: the server has no such command (it is not in
    /// `commands.list`; the server's "The command provided does not exist
    /// (or is disabled)."). Nothing was run: keep the text.
    /// Sentence: "There is no such command."
    UnknownCommand,
    /// `Room.run_command`: the command belongs to an app installed on the
    /// server, which may answer with a dialog this version cannot show.
    /// Nothing was run: keep the text. Sentence: "This command cannot be
    /// run in this app yet."
    AppCommand,
    /// The person is not a member of the room (`Room.member_action`; the
    /// server's `error-user-not-in-room`): they left or were removed
    /// meanwhile. Sentence: "This user is not a member of this room."
    NotInRoom,
    /// `Room.member_action`: the member has the role already, or has not
    /// the role being taken away (the server's `error-user-already-owner`,
    /// `error-user-not-moderator`, …): nothing changed. Read the card again.
    /// Sentence: "Nothing changed: the member's roles are already so."
    NoChange,
    /// `Account.change_password`: the server refused the new password: it
    /// is the current one (`error-password-same-as-current`), one used
    /// before (`error-password-in-history`) or does not meet the server's
    /// policy (`error-password-policy-not-met`; the kept policy is dropped,
    /// read it again). Sentence: "This password cannot be used. Choose
    /// another one."
    PasswordRejected,
    /// `Account.change_password`, `change_email`: the change needs another
    /// second factor than the one the host passed (checked before sending),
    /// or the server asked for another one than the one sent (its
    /// wrong-code answer names another method, or it challenged a change
    /// sent without one): the user's factors or the server's settings
    /// changed meanwhile. Nothing was changed: read `Account.profile()`
    /// again (the facade read the own record again first) and ask for the
    /// factor it names. Sentence: "Confirm the change again."
    SecondFactorRequired,
    /// A call on the account's encryption keys does not fit their state
    /// (`AccountSnapshot.encryption`): `encryption_unlock` while no
    /// passphrase is asked for, `encryption_passphrase` or
    /// `encryption_passphrase_saved` while none waits to be saved,
    /// `encryption_retry` while nothing failed, `encryption_change_passphrase`
    /// while the keys are not loaded or a change runs, `encryption_reset_keys`
    /// while encryption is off or a reset runs, `Room.reset_encryption_key`
    /// while the keys are not loaded. Nothing was done: follow the state.
    /// Sentence: "Your encryption keys are not loaded."
    EncryptionNotWaiting,
    /// `Account.encryption_unlock`: the passphrase is wrong; the state
    /// already says so (`PassphraseNeeded { last_wrong: true }`). Sentence:
    /// "Incorrect E2E password".
    EncryptionPassphraseWrong,
    /// `Room.send`, `retry_send`, `edit`: in an end-to-end encrypted room,
    /// the encrypted form of the text would be larger than a client keeps
    /// of a message (about 786 KiB of JSON). Nothing was sent: keep the
    /// text. Sentence: "This message is too long to send."
    /// (`room_composer.cannot_send_too_long`).
    EncryptedTooLarge,
    /// `edit`, `edit_source`: the encrypted message is not shown decrypted,
    /// or its stored envelope cannot be decrypted now (its files' keys
    /// would be lost). Sentence: "This encrypted message cannot be edited
    /// here" (`e2e.edit_unreadable`).
    EditUnreadable,
    /// `edit`, `edit_source`: the encrypted message cannot be written
    /// encrypted now (the room's key is not usable, encryption went off, or
    /// a copy from another room). Sentence: "Encrypted messages can't be
    /// edited until the room's encryption key is available"
    /// (`e2e.edit_unavailable`).
    EditUnavailable,
    /// `edit` of an unencrypted message in a room that was encrypted: this
    /// process does not know what the message was as the edit began (the app
    /// was restarted under it). Nothing was sent: keep the text, and let the
    /// person copy it and begin the edit again (`edit_source`). Sentence:
    /// `mobile.refusal.edit_start_unknown`.
    EditStartUnknown,
    /// Only from `edit`: the message's text is another than `base` says, so
    /// somebody changed it since the edit began. Nothing was sent: keep the
    /// text, show the sentence, and call again without `base` to replace what
    /// is there now. Sentence: "This message was changed elsewhere meanwhile.
    /// Saving again replaces that text." (`mobile.composer.edit_changed`).
    ChangedMeanwhile,
    /// Only from `edit`: connected, but this device's copy of the message may
    /// still be an old one (the account's first load, the room's saved rows, or
    /// what a lost connection missed is on its way), so the edit cannot be
    /// judged yet. Nothing was sent: keep the text and the `base`, and let the
    /// person save again. Sentence: "The newest messages are still being
    /// loaded: nothing was changed. Save again in a moment."
    /// (`mobile.composer.edit_catching_up`).
    CatchingUp,
    /// `edit`, `edit_source`: a message sent unencrypted, in a room that
    /// must stay encrypted (it cannot become an encrypted one). Sentence:
    /// "This message was sent unencrypted and cannot be edited in an
    /// encrypted room" (`e2e.edit_plaintext_refused`).
    EditPlaintextRefused,
    /// `Room.write_unencrypted`: the reason the person agreed to is not the
    /// open question any more. Nothing was agreed to; the header says what
    /// holds now. `Room.send_file`, `retry_upload` and a failed upload's row:
    /// the file would go out readable although the room is encrypted, and
    /// `FileOptions.readable` did not say that the person agreed. Sentence:
    /// `mobile.refusal.encryption_changed`. `Room.send` and `retry_send` with
    /// `only_encrypted`: the text would go out readable now. Nothing was sent:
    /// keep the text. Sentence: `mobile.composer.less_secret`.
    EncryptionChanged,
    /// `Account.encryption_change_passphrase`: the new passphrase misses a
    /// rule of `encryption_passphrase_rules`. Nothing was sent. Sentence:
    /// "The passphrase does not meet the rules."
    /// (`mobile.refusal.encryption_passphrase_weak`).
    EncryptionPassphraseWeak,
    /// `Room.reset_encryption_key`: the room has no encryption key yet,
    /// nothing to reset. Sentence: "The room has no encryption key yet"
    /// (`e2e.reset_no_key`).
    EncryptionRoomNoKey,
    /// `Account.download`: the decrypted encrypted file does not match the
    /// hash its message names (a damaged or replaced file). Nothing is kept.
    /// Sentence: "The decrypted file does not match its checksum"
    /// (`e2e.file_hash_mismatch`).
    FileHashMismatch,
    /// `Account.download`, `fetch_asset`: an encrypted file's address whose
    /// key this account does not hold (now): another account's address, or
    /// one from before a sign-out. Ask again from the message's current
    /// row. Sentence: "The key of this encrypted file is not available"
    /// (`e2e.file_key_missing`).
    FileKeyMissing,
    /// `Account.fetch_asset` of an encrypted picture larger than it
    /// decrypts in memory (8 MiB): use `Account.download`. Sentence: "The
    /// image is too large" (`e2e.image_too_large`).
    ImageTooLarge,
    /// `Room.send_file`, `retry_upload`: files may not go unencrypted into
    /// this encrypted room and this device cannot encrypt them now (the
    /// server keeps files unencrypted, or the room's key is not usable).
    /// Nothing was sent. Sentence: "Files cannot be sent unencrypted in an
    /// encrypted room" (`e2e.files_unencrypted_refused`).
    FilesMustBeEncrypted,
    /// `Account.video_call_options`, `start_video_call`, `join_video_call`:
    /// the server has no app for video calls (`no-videoconf-provider-app`); a
    /// server that has just started says so too, until its apps run. Nothing
    /// was started. Sentence: "Conference call apps can be installed
    /// in the Rocket.Chat marketplace by a workspace admin."
    /// (`videoconf.no_provider_body`).
    CallsNoProvider,
    /// The same calls: the server's app for video calls is not chosen, not
    /// configured or not available, or, for a join, its apps are still
    /// starting. Nothing was started. Sentence: "A workspace admin needs to
    /// enable the conference call feature first."
    /// (`videoconf.not_configured_body`).
    CallsNotEnabled,
    /// `Account.join_video_call`: the call ended, or the server does not
    /// know it or does not show it to the user. Sentence: "This call has
    /// ended or is no longer available."
    CallOver,
    /// `Account.join_video_call`: the address the call's provider gave is
    /// not one this app opens (not `https://`, or too long). Sentence: "The
    /// call link is not a secure web address." (`videoconf.bad_url`).
    CallLinkRefused,
    /// `Account.open_target_for` with `TargetRooms::Forward`, `Room.send`
    /// with `SendOptions.forwarding`: no message can be forwarded to this
    /// room (it is encrypted, or not one the user may write in). Nothing was
    /// sent. Sentence: "Messages can't be forwarded to this room"
    /// (`quick_switcher.forward_refused`).
    ForwardRefused,
    /// `Room.send` with `SendOptions.id`: not an id `new_message_id` makes,
    /// or one of a message of somebody else or in another room. Nothing was
    /// made: send it with a new id. Sentence: "The message was not sent. Send
    /// it again."
    MessageIdRefused,
    /// Another refusal of the server, without a kind of its own;
    /// `Account.delete_own_account` while another deletion runs.
    Other,
}

/// Why the server refused credentials or a token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum AuthRejection {
    /// Wrong user name or password, or a token the server does not accept.
    InvalidCredentials,
    /// Too many failed attempts: the server blocks this user or address for a
    /// while (`error-login-blocked-for-user`, `error-login-blocked-for-ip`).
    LoginBlocked,
    /// Too many wrong two-factor codes (`totp-max-attempts`; Rocket.Chat
    /// counts the wrong answers to an e-mailed code, five by default, and
    /// sets no limit for authenticator codes). The code was refused and the
    /// prompt stays (`LoginScreen.two_factor`), as after `TwoFactorInvalid`,
    /// but the code mailed before can no longer be counted on: tell the user
    /// to get a new code. `resend_email_code` has the server mail a new one
    /// at once. Otherwise the next code submitted makes the server mail a
    /// new code; that submission is still checked against the code mailed
    /// before, so a wrong one is refused and the new mailed code is the one
    /// to enter. With a limit of two or more (the default five) that refusal
    /// is `TwoFactorInvalid` and the prompt shows `code_sent`; a server that
    /// allows a single wrong code answers `TwoFactorAttemptsExceeded` again,
    /// and the mail it sent does not show in the prompt.
    TwoFactorAttemptsExceeded,
    /// The server refuses every sign-in over the live connection, whoever it
    /// is (`error-invalid-login-attempt`: it cannot tell the caller's address).
    /// Its administrator has to set it right; the token stays and the
    /// connection is tried again.
    SignInsRefused,
    /// Another refusal (for example a request that needs a session).
    Other,
}

/// The error code of too many wrong two-factor codes. The REST login answers
/// it with status 401 (`rocketchat::Error::Unauthorized`); a DDP method or
/// another status leaves it in `Error::Method` or `Error::Api`.
const TOTP_MAX_ATTEMPTS: &str = "totp-max-attempts";

impl AuthRejection {
    /// From the code of `rocketchat::Error::Unauthorized` (`errorType` or
    /// `error` of the answer).
    fn classify(code: Option<&str>) -> Self {
        match code {
            Some("error-login-blocked-for-user" | "error-login-blocked-for-ip") => {
                Self::LoginBlocked
            }
            Some(TOTP_MAX_ATTEMPTS) => Self::TwoFactorAttemptsExceeded,
            Some(rocketchat::SIGN_INS_REFUSED) => Self::SignInsRefused,
            None => Self::InvalidCredentials,
            Some(c)
                if c.eq_ignore_ascii_case("unauthorized")
                    || c == "error-invalid-credentials"
                    || c == "error-login-failed" =>
            {
                Self::InvalidCredentials
            }
            Some(_) => Self::Other,
        }
    }
}

impl FfiError {
    pub(crate) fn internal(reason: impl Into<String>) -> Self {
        Self::Internal {
            reason: reason.into(),
        }
    }

    pub(crate) fn invalid_argument(reason: impl Into<String>) -> Self {
        Self::InvalidArgument {
            reason: reason.into(),
        }
    }

    pub(crate) fn not_initialized(reason: impl Into<String>) -> Self {
        Self::NotInitialized {
            reason: reason.into(),
        }
    }
}

/// [`FfiError`] without its `reason` text: the variant and its structured
/// fields. Used inside snapshots and notices through [`ErrorInfo`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum ErrorKind {
    /// See `FfiError::Internal`.
    Internal,
    /// See `FfiError::InvalidArgument`.
    InvalidArgument,
    /// See `FfiError::Unsupported`.
    Unsupported,
    /// See `FfiError::NotInitialized`.
    NotInitialized,
    /// See `FfiError::InvalidUrl`.
    InvalidUrl,
    /// See `FfiError::Network`.
    Network,
    /// See `FfiError::Timeout`.
    Timeout,
    Certificate {
        host: Option<String>,
    },
    Tls,
    NotRocketChat,
    RateLimited {
        retry_after_ms: Option<u64>,
    },
    Unauthorized {
        rejection: AuthRejection,
    },
    TwoFactorInvalid,
    Server,
    NoLoginInProgress,
    NotSignedIn,
    NotConnected,
    UnknownServer,
    UnknownRoom,
    ServerExists {
        server_id: String,
    },
    EncryptionRequired,
    MessageTooLong {
        max: u32,
    },
    Cancelled,
    AccountStopped,
    /// See `FfiError::CleartextNotAllowed`.
    CleartextNotAllowed,
    /// See `FfiError::Refused`.
    Refused {
        refusal: Refusal,
    },
    /// See `FfiError::Storage`.
    Storage {
        failure: StorageFailure,
    },
}

/// An [`FfiError`] as a value, for records (snapshots, notices, failed sends):
/// `reason` is the variant's text field when it has one. Log-safe like
/// `FfiError`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, uniffi::Record)]
pub struct ErrorInfo {
    pub kind: ErrorKind,
    pub reason: Option<String>,
}

impl From<&FfiError> for ErrorInfo {
    fn from(e: &FfiError) -> Self {
        use ErrorKind as K;
        use FfiError as F;
        let (kind, reason) = match e {
            F::Internal { reason } => (K::Internal, Some(reason)),
            F::InvalidArgument { reason } => (K::InvalidArgument, Some(reason)),
            F::Unsupported { reason } => (K::Unsupported, Some(reason)),
            F::NotInitialized { reason } => (K::NotInitialized, Some(reason)),
            F::InvalidUrl { reason } => (K::InvalidUrl, Some(reason)),
            F::Network { reason } => (K::Network, Some(reason)),
            F::Timeout => (K::Timeout, None),
            F::Certificate { host } => (K::Certificate { host: host.clone() }, None),
            F::Tls { reason } => (K::Tls, Some(reason)),
            F::NotRocketChat => (K::NotRocketChat, None),
            F::RateLimited { retry_after_ms } => (
                K::RateLimited {
                    retry_after_ms: *retry_after_ms,
                },
                None,
            ),
            F::Unauthorized { rejection } => (
                K::Unauthorized {
                    rejection: *rejection,
                },
                None,
            ),
            F::TwoFactorInvalid => (K::TwoFactorInvalid, None),
            F::Server { reason } => (K::Server, Some(reason)),
            F::NoLoginInProgress => (K::NoLoginInProgress, None),
            F::NotSignedIn => (K::NotSignedIn, None),
            F::NotConnected => (K::NotConnected, None),
            F::UnknownServer => (K::UnknownServer, None),
            F::UnknownRoom => (K::UnknownRoom, None),
            F::ServerExists { server_id } => (
                K::ServerExists {
                    server_id: server_id.clone(),
                },
                None,
            ),
            F::EncryptionRequired => (K::EncryptionRequired, None),
            F::MessageTooLong { max } => (K::MessageTooLong { max: *max }, None),
            F::Cancelled => (K::Cancelled, None),
            F::AccountStopped => (K::AccountStopped, None),
            F::CleartextNotAllowed { reason } => (K::CleartextNotAllowed, Some(reason)),
            F::Refused { refusal } => (K::Refused { refusal: *refusal }, None),
            F::Storage { failure } => (K::Storage { failure: *failure }, None),
        };
        Self {
            kind,
            reason: reason.cloned(),
        }
    }
}

impl From<FfiError> for ErrorInfo {
    fn from(e: FfiError) -> Self {
        Self::from(&e)
    }
}

impl From<&rocketchat::Error> for ErrorInfo {
    fn from(e: &rocketchat::Error) -> Self {
        Self::from(&FfiError::from(e))
    }
}

/// Why a session could not start (`Connection::Reconnecting`), in the
/// variants of [`FfiError`]. The failure's text is already log-safe.
impl From<&rocketchat::ConnectFailure> for ErrorInfo {
    fn from(f: &rocketchat::ConnectFailure) -> Self {
        use rocketchat::ConnectFailureKind as K;
        let reason = f.text.clone();
        Self::from(match f.kind {
            // `FfiError::Network` says "network error" itself.
            K::Network => FfiError::Network {
                reason: f
                    .text
                    .strip_prefix("network error: ")
                    .map_or(reason, str::to_owned),
            },
            K::Timeout => FfiError::Timeout,
            K::Proxy(failure) => FfiError::Network {
                reason: failure.to_string(),
            },
            K::RateLimited => FfiError::RateLimited {
                retry_after_ms: None,
            },
            K::SignInsRefused => FfiError::Unauthorized {
                rejection: AuthRejection::SignInsRefused,
            },
            // A WebSocket handshake answered with an HTTP status: the
            // server (or its proxy) refused the connection.
            K::HttpStatus(_) | K::Server => FfiError::Server { reason },
            K::Other => FfiError::Internal { reason },
        })
    }
}

/// The reason of an unexpected foreign exception. Kotlin passes the whole stack
/// trace: only its first line (class and message) is kept, escaped and capped.
pub(crate) fn callback_reason(e: &uniffi::UnexpectedUniFFICallbackError) -> String {
    log_safe(e.reason.lines().next().unwrap_or_default())
}

/// A foreign callback that throws something other than `FfiError` (or breaks the
/// FFI contract) becomes `Internal` instead of a panic in the generated code.
impl From<uniffi::UnexpectedUniFFICallbackError> for FfiError {
    fn from(e: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::internal(format!("foreign callback failed: {}", callback_reason(&e)))
    }
}

/// The classification of the desktop's `user_text` (crates/rustket/src/error.rs).
/// Texts go through `log_safe`: server-controlled text is escaped and capped.
impl From<&rocketchat::Error> for FfiError {
    fn from(e: &rocketchat::Error) -> Self {
        use rocketchat::Error as E;
        match e {
            E::Unauthorized { code, .. } => Self::Unauthorized {
                rejection: AuthRejection::classify(code.as_deref()),
            },
            E::TwoFactorInvalid(_) => Self::TwoFactorInvalid,
            E::Method(m) if m.code().as_deref() == Some(TOTP_MAX_ATTEMPTS) => Self::Unauthorized {
                rejection: AuthRejection::TwoFactorAttemptsExceeded,
            },
            E::Api { .. } if e.api_error_code() == Some(TOTP_MAX_ATTEMPTS) => Self::Unauthorized {
                rejection: AuthRejection::TwoFactorAttemptsExceeded,
            },
            // Login turns a challenge into `LoginOutcome::TwoFactorRequired`
            // before it could get here.
            E::TwoFactorRequired(_) => Self::internal("unexpected two-factor challenge"),
            E::Certificate { host, .. } => Self::Certificate { host: host.clone() },
            E::Tls(m) => Self::Tls {
                reason: log_safe(m),
            },
            E::Timeout(_) => Self::Timeout,
            E::RateLimited { retry_after, .. } => Self::RateLimited {
                retry_after_ms: retry_after
                    .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX)),
            },
            E::Url(m) => Self::InvalidUrl {
                reason: log_safe(m),
            },
            // A fixed text, without the proxy's address.
            E::Proxy(failure) => Self::Network {
                reason: failure.to_string(),
            },
            E::Destination => Self::Network {
                reason: "the address is not allowed from this network".into(),
            },
            // A transport failure; also an answer whose body broke off while
            // it was read (its connection dropped after the headers): the
            // core does not retry that one, but it is the network's all the
            // same. An answer read whole that does not parse is `Json`
            // (`Internal` below).
            E::Http(h) if e.is_transient() || h.is_body() || h.is_decode() => Self::Network {
                reason: crate::logging::redact_urls(&log_safe(e)).into_owned(),
            },
            E::Status { status: 404, .. } => Self::NotRocketChat,
            // Fixed texts: neither error carries anything the server sent.
            E::Refused => Self::Server {
                reason: "the server sent a record that is too large to load".into(),
            },
            E::BodyTooLarge => Self::Server {
                reason: "the server's response is too large to load".into(),
            },
            E::Api { message, error, .. } => Self::Server {
                reason: message
                    .as_deref()
                    .or(error.as_deref())
                    .map_or_else(|| log_safe(e), log_safe),
            },
            // reqwest's texts quote the request's address.
            _ => Self::internal(crate::logging::redact_urls(&log_safe(e)).into_owned()),
        }
    }
}

impl From<rocketchat::Error> for FfiError {
    fn from(e: rocketchat::Error) -> Self {
        Self::from(&e)
    }
}

/// Whether `e` is a connection that could not be made: nothing was sent, so
/// a write did not happen and may be asked again (`NotConnected`). Any other
/// transport failure (a timeout, also one while connecting, or a failure
/// after the request was written) leaves the outcome of a write unknown.
/// A proxy that let nothing through: the same.
pub(crate) fn never_sent(e: &rocketchat::Error) -> bool {
    use rocketchat::proxy::ProxyFailure;
    match e {
        rocketchat::Error::Http(h) => h.is_connect() && !h.is_timeout(),
        rocketchat::Error::Proxy(failure) => *failure != ProxyFailure::Timeout,
        _ => false,
    }
}

/// Rocket.Chat's failure without a reason: status 400 with neither
/// `errorType`, `error` nor `message` (the bare `{"success":false}` of
/// `API.v1.failure()`). Never a proxy's page or JSON body.
pub(crate) fn is_bare_failure(e: &rocketchat::Error) -> bool {
    matches!(
        e,
        rocketchat::Error::Api {
            status: 400,
            error: None,
            error_type: None,
            message: None,
            ..
        }
    )
}

/// Rocket.Chat's own answer that a message does not exist: a failure
/// without a reason ([`is_bare_failure`], as `chat.getMessage` gives), or a
/// code that names a missing message. Never a proxy's page or JSON body, a
/// rate limit, a rejected session or the network.
pub(crate) fn is_message_gone(e: &rocketchat::Error) -> bool {
    is_bare_failure(e)
        || matches!(e, rocketchat::Error::Api { .. })
            && refusal_of(e.api_error_code()) == Refusal::MessageGone
}

/// The refusal a Rocket.Chat error code names (`errorType`, else `error`, of
/// a REST answer; a DDP method error's `error`).
fn refusal_of(code: Option<&str>) -> Refusal {
    let Some(code) = code.map(str::trim) else {
        return Refusal::Other;
    };
    match code {
        "error-not-allowed"
        | "error-action-not-allowed"
        | "error-not-authorized"
        | "not-authorized"
        | "error-unauthorized"
        | "unauthorized"
        | "error-forbidden"
        | "forbidden"
        | "error-app-prevented-deleting"
        // Invisible is off on the server (`users.setStatus`).
        | "error-status-not-allowed" => Refusal::NotAllowed,
        "error-message-editing-blocked" | "error-message-deleting-blocked" => {
            Refusal::MessageLocked
        }
        "room_is_archived" | "error-room-archived" | "room_is_blocked" | "You_have_been_muted" => {
            Refusal::RoomNotWritable
        }
        c if c.ends_with("[error-unauthorized]") || c.ends_with("[error-not-allowed]") => {
            Refusal::NotAllowed
        }
        "error-message-not-found" | "error-invalid-message" => Refusal::MessageGone,
        "error-file-upload-disabled" | "error-direct-message-file-upload-not-allowed" => {
            Refusal::UploadsOff
        }
        "error-file-too-large" => Refusal::FileTooLarge,
        "error-duplicate-channel-name" | "error-archived-duplicate-name" => Refusal::NameTaken,
        "error-invalid-room-name" => Refusal::NameInvalid,
        "error-code-required" | "error-code-invalid" => Refusal::WrongJoinCode,
        "error-you-are-last-owner" => Refusal::LastOwner,
        // `users.updateOwnBasicInfo` with a new password.
        "error-password-same-as-current" | "error-password-in-history" => {
            Refusal::PasswordRejected
        }
        c if c.starts_with("error-password-policy-not-met") => Refusal::PasswordRejected,
        // A workspace that requires encrypted private groups: this version
        // creates none.
        "error-encrypted-private-rooms-enforced"
        | "error-encrypted-private-rooms-enforced-discussion" => Refusal::NotAllowed,
        "error-invalid-file-type" => Refusal::FileTypeNotAllowed,
        // An app installed on the server refused the file.
        "error-app-prevented" => Refusal::NotAllowed,
        c if c.starts_with("No message found with the id of") => Refusal::MessageGone,
        c if c.starts_with("You can't send messages because the room is readonly")
            || c.starts_with("You can't delete messages because the room is readonly") =>
        {
            Refusal::RoomNotWritable
        }
        _ => Refusal::Other,
    }
}

impl FfiError {
    /// The error of an action on the server (a send, a history page, a read
    /// mark): as [`From<&rocketchat::Error>`], except that nothing of the
    /// server's text crosses and that a refusal is told from a rejected
    /// session where the answer tells them apart.
    ///
    /// - A REST refusal (HTTP 4xx with Rocket.Chat's error body) or a DDP
    ///   method error is `Refused` with its kind (`Other` when the code has
    ///   none), never `Server` with the server's text.
    /// - An HTTP 401 whose answer is JSON and not "You must be logged in" is
    ///   a missing permission (`API.v1.unauthorized()`, e.g. `rooms.hide` of a
    ///   room the user cannot see): `Refused { NotAllowed }`. "You must be
    ///   logged in" stays `Unauthorized { Other }` (the session is gone), and
    ///   so does a 401 whose body is not JSON (a proxy's): it cannot be told.
    /// - An HTTP 5xx answer is `Server` with a fixed reason naming the
    ///   status; any other error answer that is not Rocket.Chat's (a proxy's
    ///   page, whose text may quote the request) is `Refused { Other }`.
    pub(crate) fn of_action(e: &rocketchat::Error) -> Self {
        use rocketchat::Error as E;
        let refused = |refusal| Self::Refused { refusal };
        match e {
            E::Unauthorized { code, .. } => {
                if e.is_not_logged_in() || code.is_none() {
                    Self::from(e)
                } else {
                    refused(Refusal::NotAllowed)
                }
            }
            E::Api { status, .. } | E::Status { status, .. } if *status >= 500 => Self::Server {
                reason: format!("the server failed (HTTP {status})"),
            },
            E::Status { .. } => refused(Refusal::Other),
            E::Api { status: 403, .. } => refused(Refusal::NotAllowed),
            E::Api { .. } => match e.api_error_code() {
                Some(c) if c == TOTP_MAX_ATTEMPTS => Self::from(e),
                code => refused(refusal_of(code)),
            },
            E::Method(m) => match m.code().as_deref() {
                Some(TOTP_MAX_ATTEMPTS) => Self::from(e),
                code => refused(refusal_of(code)),
            },
            _ => Self::from(e),
        }
    }

    /// The error of a write that says whether it may have happened: on a
    /// message (react, edit, delete, pin, star, follow, mark unread), a
    /// report, a member's action, a block. As [`Self::of_action`], except that a request
    /// that is known not to have been carried out never ends in a kind for
    /// which [`Self::may_have_happened`] is `true`: it is `NotConnected`
    /// when it did not reach the server (also a connection that timed out or
    /// failed in TLS while it was made), and `Refused { Other }` when the
    /// server answered with a two-factor challenge.
    ///
    /// So `may_have_happened` of the error is the core's
    /// `Error::may_have_arrived`, but for an answer below 500 that is not
    /// Rocket.Chat's (a proxy's page): `Refused { Other }`, as for every
    /// action.
    pub(crate) fn of_write(e: &rocketchat::Error) -> Self {
        let error = Self::of_action(e);
        if e.may_have_arrived() || !error.may_have_happened() {
            return error;
        }
        match e {
            rocketchat::Error::TwoFactorRequired(_) => Self::Refused {
                refusal: Refusal::Other,
            },
            _ => Self::NotConnected,
        }
    }

    /// Whether the server answered a change of the own e-mail address or
    /// password that carried the factor of method `sent` by asking for
    /// another one: a challenge, or a wrong-code answer that names another
    /// method than the one sent (the server checks a code against the
    /// user's first active method when the one named is not active).
    pub(crate) fn factor_moved(
        e: &rocketchat::Error,
        sent: Option<&rocketchat::TwoFactorMethod>,
    ) -> bool {
        match e {
            rocketchat::Error::TwoFactorRequired(_) => true,
            rocketchat::Error::TwoFactorInvalid(c) => sent != Some(&c.method),
            _ => false,
        }
    }

    /// The error of a change of the own e-mail address or password
    /// (`users.updateOwnBasicInfo` with the second factor of method
    /// `sent`): as [`Self::of_action`], except that the server asking for
    /// another factor ([`Self::factor_moved`]) is `Refused
    /// { SecondFactorRequired }`. A wrong code for the method sent stays
    /// `TwoFactorInvalid`, too many wrong codes `Unauthorized
    /// { TwoFactorAttemptsExceeded }`.
    pub(crate) fn of_credentials(
        e: &rocketchat::Error,
        sent: Option<&rocketchat::TwoFactorMethod>,
    ) -> Self {
        if Self::factor_moved(e, sent) {
            return Self::Refused {
                refusal: Refusal::SecondFactorRequired,
            };
        }
        Self::of_action(e)
    }

    /// The error of the deletion of the own account
    /// (`users.deleteOwnAccount`): as [`Self::of_action`], except that
    ///
    /// - a connection never made is `NotConnected`, also one that timed out
    ///   ([`never_sent`] leaves that out): reqwest calls only the connecting
    ///   phase so, before the request is written;
    /// - a wrong confirmation (`error-invalid-password`, or
    ///   `error-invalid-username` of a user without a password) is
    ///   `TwoFactorInvalid`;
    /// - any other refusal of the server but `NotAllowed` is `Server`, the
    ///   outcome not known: the server answers whatever fails in the middle
    ///   of a deletion (rooms given away or erased, perhaps the user too)
    ///   with the same HTTP 400, with or without a code. An answer of its
    ///   own that did not parse (cut at the size an error is read to, an
    ///   unexpected field) is told by its first bytes, as it writes them.
    pub(crate) fn of_deletion(e: &rocketchat::Error) -> Self {
        use rocketchat::Error as E;
        const FAILURE: &str = r#"{"success":false"#;
        // A proxy's failure of any kind comes before the request is passed on.
        if never_sent(e) || matches!(e, E::Proxy(_)) || matches!(e, E::Http(h) if h.is_connect()) {
            return Self::NotConnected;
        }
        let api = match e {
            E::Api { status, .. } => *status < 500,
            E::Status { status, body } => *status < 500 && body.starts_with(FAILURE),
            _ => false,
        };
        let code = e.api_error_code();
        if api
            && matches!(
                code,
                Some("error-invalid-password" | "error-invalid-username")
            )
        {
            return Self::TwoFactorInvalid;
        }
        match Self::of_action(e) {
            Self::Refused { refusal } if api && refusal != Refusal::NotAllowed => Self::Server {
                reason: "the server failed during the deletion".into(),
            },
            other => other,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod tests {
    use super::*;
    use rocketchat::{Error as E, TwoFactorChallenge, TwoFactorMethod};

    /// A connect failure keeps its kind; a network one does not repeat
    /// "network error" in its reason.
    #[test]
    fn connect_failures() {
        let refused = rocketchat::ConnectFailure::of(&E::Io(std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            "refused",
        )));
        let info = ErrorInfo::from(&refused);
        assert_eq!(info.kind, ErrorKind::Network);
        assert_eq!(info.reason.as_deref(), Some("connection refused"));
        let status = rocketchat::ConnectFailure::of(&E::Status {
            status: 404,
            body: String::new(),
        });
        let info = ErrorInfo::from(&status);
        assert_eq!(info.kind, ErrorKind::Server);
        assert_eq!(
            info.reason.as_deref(),
            Some("WebSocket handshake answered with HTTP 404")
        );
        let shut = rocketchat::ConnectFailure::of(&E::Method(Box::new(rocketchat::MethodError {
            error: Some(rocketchat::SIGN_INS_REFUSED.into()),
            ..Default::default()
        })));
        assert_eq!(
            ErrorInfo::from(&shut).kind,
            ErrorKind::Unauthorized {
                rejection: AuthRejection::SignInsRefused
            }
        );
    }

    /// What a proxy did is the network's failure, in a fixed text, for a
    /// request and for the live connection; a write it ended is known not to
    /// be done, except when no answer came through it in time. A deletion is
    /// known not to be done then either, as with a direct connection.
    #[test]
    fn a_proxys_failure_is_the_networks() {
        use rocketchat::proxy::ProxyFailure as F;
        for failure in [
            F::Unusable,
            F::Unreachable,
            F::NoAnswer,
            F::Timeout,
            F::SignIn { refused: false },
            F::SignIn { refused: true },
            F::NoBasic,
            F::Refused,
            F::BadAnswer,
        ] {
            let e = E::Proxy(failure);
            let network = FfiError::Network {
                reason: failure.to_string(),
            };
            assert_eq!(FfiError::from(&e), network);
            assert_eq!(FfiError::of_action(&e), network);
            let info = ErrorInfo::from(&rocketchat::ConnectFailure::of(&e));
            assert_eq!(info, ErrorInfo::from(&network));
            assert_eq!(never_sent(&e), failure != F::Timeout);
            assert_eq!(FfiError::of_deletion(&e), FfiError::NotConnected);
        }
    }

    /// A connection attempt that timed out sent nothing: a deletion says so,
    /// the other writes leave it open. (A TLS handshake nobody answers.)
    #[tokio::test]
    async fn a_deletion_whose_connection_timed_out_was_not_sent() {
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let e = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(std::time::Duration::from_millis(100))
            .build()
            .unwrap()
            .post(format!("https://{}/", silent.local_addr().unwrap()))
            .send()
            .await
            .unwrap_err();
        assert!(e.is_connect() && e.is_timeout(), "{e:?}");
        let e = E::from(e);
        assert!(!never_sent(&e));
        assert_eq!(FfiError::of_deletion(&e), FfiError::NotConnected);
    }

    /// The error a request to a server that does `serve` with its connection
    /// ends in.
    async fn http_error(serve: impl FnOnce(std::net::TcpStream) + Send + 'static) -> E {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", server.local_addr().unwrap());
        std::thread::spawn(move || serve(server.accept().unwrap().0));
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let sent = client
            .post(url)
            .timeout(std::time::Duration::from_millis(500))
            .send()
            .await;
        E::from(match sent {
            Ok(r) => r.bytes().await.unwrap_err(),
            Err(e) => e,
        })
    }

    /// Every kind of error, with whether a write that ended in it may have
    /// been carried out.
    async fn every_error() -> Vec<(E, bool)> {
        use std::io::{Read as _, Write as _};
        let client = reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(std::time::Duration::from_millis(100))
            .build()
            .unwrap();
        // A port nobody listens on, and a TLS handshake nobody answers.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        let refused = client.post(format!("http://{port}/")).send().await;
        let refused = E::from(refused.unwrap_err());
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("https://{}/", silent.local_addr().unwrap());
        let connecting = E::from(client.post(url).send().await.unwrap_err());
        // Plain HTTP where TLS was expected (a network's login page).
        let plain = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("https://{}/", plain.local_addr().unwrap());
        std::thread::spawn(move || {
            let mut s = plain.accept().unwrap().0;
            let _ = s.read(&mut [0; 4096]);
            let _ = s.write_all(b"HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\n\r\n");
            let _ = s.read_to_end(&mut Vec::new());
        });
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let handshake = E::from(client.post(url).send().await.unwrap_err());
        assert!(matches!(handshake, E::Tls(_)), "{handshake:?}");
        // The request arrives: no answer, in time or at all, or half of one.
        let slow = http_error(|mut s| {
            let _ = s.read_to_end(&mut Vec::new());
        })
        .await;
        let cut = http_error(|mut s| {
            let _ = s.read(&mut [0; 4096]);
        })
        .await;
        let half = http_error(|mut s| {
            let _ = s.read(&mut [0; 4096]);
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 9\r\n\r\n{");
        })
        .await;
        for e in [&refused, &connecting, &slow, &cut, &half] {
            assert!(matches!(e, E::Http(_)), "{e:?}");
        }
        let status = |status| E::Api {
            status,
            error: None,
            error_type: None,
            message: None,
            details: None,
        };
        let page = |status| E::Status {
            status,
            body: String::new(),
        };
        let method = rocketchat::MethodError {
            error: Some(serde_json::json!("error-not-allowed")),
            reason: None,
            message: None,
            error_type: None,
            details: None,
        };
        let mut table = vec![
            (refused, false),
            (connecting, false),
            (handshake, false),
            (slow, true),
            (cut, true),
            (half, true),
            (status(400), false),
            (status(403), false),
            (status(499), false),
            (status(500), true),
            (status(503), true),
            (page(400), true),
            (page(404), true),
            (page(502), true),
            (E::TwoFactorRequired(challenge()), false),
            (E::TwoFactorInvalid(challenge()), false),
            (
                E::Unauthorized {
                    message: None,
                    code: None,
                },
                false,
            ),
            (
                E::RateLimited {
                    retry_after: None,
                    message: None,
                },
                false,
            ),
            (E::Method(Box::new(method)), false),
            (E::Url("x".into()), false),
            (
                E::Certificate {
                    host: None,
                    reason: String::new(),
                },
                false,
            ),
            (
                E::Redirect {
                    location: String::new(),
                    cross_origin: true,
                },
                true,
            ),
            (E::Timeout("x"), true),
            (E::Json(serde_json::from_str::<u8>("{").unwrap_err()), true),
            (E::Tls("".into()), true),
            (E::Io(std::io::ErrorKind::ConnectionRefused.into()), true),
            (E::Protocol(String::new()), true),
            (E::Refused, true),
            (E::ServiceDataUnreadable, true),
            (E::BodyTooLarge, true),
            (E::Destination, false),
        ];
        use rocketchat::proxy::ProxyFailure as F;
        for failure in [F::Unreachable, F::Timeout, F::Refused] {
            table.push((E::Proxy(failure), false));
        }
        table
    }

    /// Only the server's own answer and a request that never left say that a
    /// message was not stored.
    #[tokio::test]
    async fn which_errors_leave_a_send_open() {
        for (e, open) in every_error().await {
            assert_eq!(e.may_have_arrived(), open, "{e:?}");
        }
    }

    /// The error that `map`, a write's own mapping, makes of every error says
    /// whether the write may have happened, as the core knows it. The one
    /// difference: a page below 500 that is not Rocket.Chat's is a refusal.
    pub(crate) async fn says_whether_it_may_have_happened(map: impl Fn(&E) -> FfiError) {
        for (e, open) in every_error().await {
            let error = map(&e);
            let page = matches!(e, E::Status { status, .. } if status < 500);
            assert_eq!(error.may_have_happened(), open && !page, "{e:?}: {error:?}");
            assert_eq!(
                ErrorInfo::from(&error).may_have_happened(),
                error.may_have_happened()
            );
        }
    }

    #[tokio::test]
    async fn a_write_says_whether_it_may_have_happened() {
        says_whether_it_may_have_happened(FfiError::of_write).await;
        let other = FfiError::Refused {
            refusal: Refusal::Other,
        };
        for (e, open) in every_error().await {
            let error = FfiError::of_write(&e);
            if matches!(e, E::Status { status, .. } if status < 500) {
                assert_eq!(error, other, "{e:?}");
                continue;
            }
            match e {
                E::TwoFactorRequired(_) => assert_eq!(error, other),
                E::Http(_) | E::Tls(_) | E::Proxy(_) | E::Destination if !open => {
                    assert_eq!(error, FfiError::NotConnected, "{e:?}");
                }
                _ => assert_eq!(error, FfiError::of_action(&e), "{e:?}"),
            }
        }
    }

    fn challenge() -> TwoFactorChallenge {
        TwoFactorChallenge {
            method: TwoFactorMethod::Email,
            available_methods: vec![TwoFactorMethod::Email],
            email_or_username: None,
            code_generated: None,
            code_expires: None,
        }
    }

    fn api(message: Option<&str>, error: Option<&str>) -> E {
        E::Api {
            status: 400,
            error: error.map(str::to_owned),
            error_type: None,
            message: message.map(str::to_owned),
            details: None,
        }
    }

    /// Only Rocket.Chat's bare failure ends a thread, not a gateway's JSON
    /// 400 that carries a `message` (review F4m finding 3).
    #[test]
    fn message_gone_is_only_rocket_chats_bare_failure() {
        let bare = E::from_response(400, None, br#"{"success":false}"#);
        assert!(is_message_gone(&bare));
        let gateway = E::from_response(400, None, br#"{"message":"Bad Request"}"#);
        assert!(!is_message_gone(&gateway));
        assert!(!is_message_gone(&E::from_response(
            400,
            None,
            b"<html>bad</html>"
        )));
    }

    // `Network` needs a real `reqwest::Error`: the server_info tests cover it.
    #[test]
    fn maps_every_class() {
        assert_eq!(
            FfiError::from(E::Unauthorized {
                message: Some("Blocked".into()),
                code: Some("error-login-blocked-for-user".into()),
            }),
            FfiError::Unauthorized {
                rejection: AuthRejection::LoginBlocked
            }
        );
        assert_eq!(
            FfiError::from(E::Unauthorized {
                message: Some("Blocked".into()),
                code: Some("error-login-blocked-for-ip".into()),
            }),
            FfiError::Unauthorized {
                rejection: AuthRejection::LoginBlocked
            }
        );
        // login_unauthorized.json and a body that is not JSON.
        for code in [Some("Unauthorized"), None] {
            assert_eq!(
                FfiError::from(E::Unauthorized {
                    message: Some("Unauthorized".into()),
                    code: code.map(str::to_owned),
                }),
                FfiError::Unauthorized {
                    rejection: AuthRejection::InvalidCredentials
                }
            );
        }
        // error_not_logged_in.json
        assert_eq!(
            FfiError::from(E::Unauthorized {
                message: Some("You must be logged in to do this.".into()),
                code: Some("You must be logged in to do this.".into()),
            }),
            FfiError::Unauthorized {
                rejection: AuthRejection::Other
            }
        );
        assert!(matches!(
            FfiError::from(E::TwoFactorRequired(challenge())),
            FfiError::Internal { reason } if reason.contains("two-factor")
        ));
        assert_eq!(
            FfiError::from(E::TwoFactorInvalid(challenge())),
            FfiError::TwoFactorInvalid
        );
        assert_eq!(
            FfiError::from(E::Certificate {
                host: Some("chat.example.com".into()),
                reason: "UnknownIssuer".into(),
            }),
            FfiError::Certificate {
                host: Some("chat.example.com".into())
            }
        );
        assert_eq!(
            FfiError::from(E::Certificate {
                host: None,
                reason: "UnknownIssuer".into()
            }),
            FfiError::Certificate { host: None }
        );
        assert_eq!(
            FfiError::from(E::Tls("handshake failure".into())),
            FfiError::Tls {
                reason: "handshake failure".into()
            }
        );
        assert_eq!(FfiError::from(E::Timeout("request")), FfiError::Timeout);
        assert_eq!(
            FfiError::from(E::RateLimited {
                retry_after: None,
                message: Some("slow down".into())
            }),
            FfiError::RateLimited {
                retry_after_ms: None
            }
        );
        assert_eq!(
            FfiError::from(E::RateLimited {
                retry_after: Some(std::time::Duration::from_millis(1500)),
                message: None
            }),
            FfiError::RateLimited {
                retry_after_ms: Some(1500)
            }
        );
        assert_eq!(
            FfiError::from(E::RateLimited {
                retry_after: Some(std::time::Duration::MAX),
                message: None
            }),
            FfiError::RateLimited {
                retry_after_ms: Some(u64::MAX)
            }
        );
        assert_eq!(
            FfiError::from(E::Url("missing host".into())),
            FfiError::InvalidUrl {
                reason: "missing host".into()
            }
        );
        assert_eq!(
            FfiError::from(E::Status {
                status: 404,
                body: "Not Found".into()
            }),
            FfiError::NotRocketChat
        );
        assert!(matches!(
            FfiError::from(E::Status {
                status: 502,
                body: "Bad gateway".into()
            }),
            FfiError::Internal { .. }
        ));
        assert_eq!(
            FfiError::from(api(Some("Room not found"), Some("error-room"))),
            FfiError::Server {
                reason: "Room not found".into()
            }
        );
        assert_eq!(
            FfiError::from(api(None, Some("error-room"))),
            FfiError::Server {
                reason: "error-room".into()
            }
        );
        assert!(matches!(
            FfiError::from(api(None, None)),
            FfiError::Server { reason } if reason.contains("unknown error")
        ));
        assert!(matches!(
            FfiError::from(E::Protocol("unexpected".into())),
            FfiError::Internal { reason } if reason.contains("unexpected")
        ));
        assert!(matches!(
            FfiError::from(E::Redirect {
                location: "https://other.example".into(),
                cross_origin: true
            }),
            FfiError::Internal { .. }
        ));
    }

    /// The transport's bounds are the server's doing: fixed texts, nothing
    /// the server sent.
    #[test]
    fn bounds_are_server_errors() {
        assert_eq!(
            FfiError::from(E::Refused),
            FfiError::Server {
                reason: "the server sent a record that is too large to load".into()
            }
        );
        assert_eq!(
            FfiError::from(E::BodyTooLarge),
            FfiError::Server {
                reason: "the server's response is too large to load".into()
            }
        );
    }

    /// Too many wrong two-factor codes, in the forms the facade may get it:
    /// the REST login's 401 (as Rocket.Chat 8.9.1 answered a live probe),
    /// a DDP method error, and another status. Only that code.
    #[test]
    fn too_many_wrong_codes_is_its_own_rejection() {
        let exceeded = FfiError::Unauthorized {
            rejection: AuthRejection::TwoFactorAttemptsExceeded,
        };
        let rest = br#"{"success":false,"error":"totp-max-attempts","status":"error","message":"TOTP Maximun Failed Attempts Reached","details":{"method":"email","codeGenerated":false,"codeExpires":"2026-12-01T10:00:00.000Z","availableMethods":["email"]}}"#;
        let parsed = E::from_response(401, None, rest);
        assert!(matches!(parsed, E::Unauthorized { .. }), "{parsed:?}");
        assert_eq!(FfiError::from(&parsed), exceeded);
        let ddp = E::from_method_error(rocketchat::MethodError {
            error: Some(serde_json::json!("totp-max-attempts")),
            reason: Some("TOTP Maximun Failed Attempts Reached".into()),
            details: Some(serde_json::json!({"method": "email"})),
            ..Default::default()
        });
        assert_eq!(FfiError::from(&ddp), exceeded);
        assert_eq!(
            FfiError::from(api(
                Some("TOTP Maximun Failed Attempts Reached"),
                Some("totp-max-attempts")
            )),
            exceeded
        );
        // Other codes are not this one.
        for code in [
            "totp-invalid-attempts",
            "totp-max",
            "error-too-many-attempts",
        ] {
            assert_eq!(
                FfiError::from(E::Unauthorized {
                    message: None,
                    code: Some(code.into()),
                }),
                FfiError::Unauthorized {
                    rejection: AuthRejection::Other
                },
                "{code}"
            );
        }
        assert!(matches!(
            FfiError::from(E::from_method_error(rocketchat::MethodError {
                error: Some(serde_json::json!("error-not-allowed")),
                ..Default::default()
            })),
            FfiError::Internal { .. }
        ));
        assert_eq!(
            ErrorInfo::from(&exceeded).kind,
            ErrorKind::Unauthorized {
                rejection: AuthRejection::TwoFactorAttemptsExceeded
            }
        );
    }

    #[test]
    fn unexpected_callback_keeps_the_first_line() {
        let e = FfiError::from(uniffi::UnexpectedUniFFICallbackError {
            reason: "java.lang.IllegalStateException: x\u{202e}\n\tat a.b(C.kt:1)\nCaused by: y"
                .into(),
        });
        let FfiError::Internal { reason } = &e else {
            panic!("{e:?}");
        };
        assert!(reason.contains("IllegalStateException: x"), "{reason:?}");
        assert!(!reason.contains("at a.b"), "{reason:?}");
        assert!(!reason.contains("Caused by"), "{reason:?}");
        assert!(!reason.chars().any(char::is_control), "{reason:?}");
        assert!(!reason.contains('\u{202e}'), "{reason:?}");
    }

    #[test]
    fn server_text_is_escaped() {
        let e = FfiError::from(api(Some("line\nbreak\u{202e}"), None));
        let FfiError::Server { reason } = &e else {
            panic!("{e:?}");
        };
        assert!(!reason.chars().any(char::is_control), "{reason:?}");
        assert!(!reason.contains('\u{202e}'), "{reason:?}");
    }

    #[test]
    fn error_info_keeps_kind_fields_and_reason() {
        assert_eq!(
            ErrorInfo::from(FfiError::Server {
                reason: "Room not found".into()
            }),
            ErrorInfo {
                kind: ErrorKind::Server,
                reason: Some("Room not found".into())
            }
        );
        assert_eq!(
            ErrorInfo::from(&FfiError::ServerExists {
                server_id: "s1".into()
            }),
            ErrorInfo {
                kind: ErrorKind::ServerExists {
                    server_id: "s1".into()
                },
                reason: None
            }
        );
        assert_eq!(
            ErrorInfo::from(&E::RateLimited {
                retry_after: Some(std::time::Duration::from_secs(2)),
                message: Some("slow down".into())
            }),
            ErrorInfo {
                kind: ErrorKind::RateLimited {
                    retry_after_ms: Some(2000)
                },
                reason: None
            }
        );
        assert_eq!(
            ErrorInfo::from(FfiError::Unauthorized {
                rejection: AuthRejection::InvalidCredentials
            })
            .kind,
            ErrorKind::Unauthorized {
                rejection: AuthRejection::InvalidCredentials
            }
        );
        assert_eq!(
            ErrorInfo::from(FfiError::MessageTooLong { max: 5000 }).kind,
            ErrorKind::MessageTooLong { max: 5000 }
        );
        assert_eq!(
            ErrorInfo::from(FfiError::Cancelled),
            ErrorInfo {
                kind: ErrorKind::Cancelled,
                reason: None
            }
        );
    }

    /// A captured answer of the dev server (`tests/fixtures/f1/refusal_*`,
    /// `tests/fixtures/f2/refusal_*`).
    fn captured(name: &str) -> E {
        let dir = if name.starts_with("f2/") { "" } else { "f1" };
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(dir)
            .join(name);
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let status = u16::try_from(v["status"].as_u64().unwrap()).unwrap();
        E::from_response(status, None, v["body"].to_string().as_bytes())
    }

    /// Each refusal kind from the server answer that causes it; no server
    /// text in any of them, and the session's own 401 stays what it was.
    #[test]
    fn actions_are_refused_without_the_servers_text() {
        let refused = |refusal| FfiError::Refused { refusal };
        for (file, want) in [
            ("refusal_read_only.json", Refusal::RoomNotWritable),
            ("refusal_not_member.json", Refusal::NotAllowed),
            ("refusal_permission.json", Refusal::NotAllowed),
            ("refusal_forbidden.json", Refusal::NotAllowed),
            ("refusal_unauthorized_hide.json", Refusal::NotAllowed),
            ("refusal_edit_other.json", Refusal::NotAllowed),
            ("refusal_delete_other.json", Refusal::NotAllowed),
            // 8.9's answers to an action on a message it does not have, and
            // to a reaction whose emoji it does not know (also to remove it).
            ("f2/refusal_update_gone.json", Refusal::MessageGone),
            ("f2/refusal_delete_gone.json", Refusal::MessageGone),
            ("f2/refusal_react_gone.json", Refusal::MessageGone),
            ("f2/refusal_react_invalid_emoji.json", Refusal::NotAllowed),
        ] {
            let e = captured(file);
            let mapped = FfiError::of_action(&e);
            assert_eq!(mapped, refused(want), "{file}");
            assert_eq!(ErrorInfo::from(&mapped).reason, None, "{file}");
            assert_eq!(format!("{mapped}"), format!("refused ({want:?})"), "{file}");
            assert_eq!(
                format!("{mapped:?}"),
                format!("Refused {{ refusal: {want:?} }}")
            );
        }
        // The same 401 of `rooms.hide` read as before: a rejected login.
        assert_eq!(
            FfiError::from(&captured("refusal_unauthorized_hide.json")),
            FfiError::Unauthorized {
                rejection: AuthRejection::InvalidCredentials
            }
        );
        // Formed as the server forms them (`api.failure` of a Meteor error,
        // `server/meteor-methods/messages/updateMessage.ts`,
        // `server/lib/authorization/canSendMessage.ts`); the dev server's
        // settings do not produce them.
        for (body, want) in [
            (
                r#"{"success":false,"error":"Message editing is blocked [error-message-editing-blocked]","errorType":"error-message-editing-blocked"}"#,
                Refusal::MessageLocked,
            ),
            (
                r#"{"success":false,"error":"room_is_archived"}"#,
                Refusal::RoomNotWritable,
            ),
            (
                r#"{"success":false,"error":"You_have_been_muted"}"#,
                Refusal::RoomNotWritable,
            ),
            (
                r#"{"success":false,"error":"room_is_blocked"}"#,
                Refusal::RoomNotWritable,
            ),
            (
                r#"{"success":false,"error":"You can't delete messages because the room is readonly."}"#,
                Refusal::RoomNotWritable,
            ),
            (
                r#"{"success":false,"error":"User does not have the permissions required for this action [error-unauthorized]"}"#,
                Refusal::NotAllowed,
            ),
            (
                r#"{"success":false,"error":"A channel with name 'secret plans' exists [error-duplicate-channel-name]","errorType":"error-duplicate-channel-name"}"#,
                Refusal::NameTaken,
            ),
            (
                r#"{"success":false,"error":"There's an archived channel with name secret [error-archived-duplicate-name]","errorType":"error-archived-duplicate-name"}"#,
                Refusal::NameTaken,
            ),
            (
                r#"{"success":false,"error":"secret plans is not a valid room name. [error-invalid-room-name]","errorType":"error-invalid-room-name"}"#,
                Refusal::NameInvalid,
            ),
            (
                r#"{"success":false,"error":"Invalid code [error-code-invalid]","errorType":"error-code-invalid","details":{"method":"joinRoom"}}"#,
                Refusal::WrongJoinCode,
            ),
            (
                r#"{"success":false,"error":"Code required [error-code-required]","errorType":"error-code-required"}"#,
                Refusal::WrongJoinCode,
            ),
            (
                r#"{"success":false,"error":"You are the last owner of secret plans. [error-you-are-last-owner]","errorType":"error-you-are-last-owner","details":{"method":"leaveRoom"}}"#,
                Refusal::LastOwner,
            ),
        ] {
            let mapped = FfiError::of_action(&E::from_response(400, None, body.as_bytes()));
            assert_eq!(mapped, refused(want), "{body}");
            assert!(!format!("{mapped} {mapped:?}").contains("secret"), "{body}");
        }
        // A DDP method error: its code only.
        assert_eq!(
            FfiError::of_action(&E::from_method_error(rocketchat::MethodError {
                error: Some(serde_json::json!("error-action-not-allowed")),
                reason: Some("Not allowed to touch 'secret plans'".into()),
                ..Default::default()
            })),
            refused(Refusal::NotAllowed)
        );
        // The session is gone: unchanged.
        let logged_out = E::from_response(
            401,
            None,
            fixture_body("error_not_logged_in.json").as_bytes(),
        );
        assert_eq!(
            FfiError::of_action(&logged_out),
            FfiError::from(&logged_out)
        );
        assert_eq!(
            FfiError::of_action(&logged_out),
            FfiError::Unauthorized {
                rejection: AuthRejection::Other
            }
        );
        // A 401 that is not JSON (a proxy's) cannot be told: unchanged.
        let proxy = E::from_response(401, None, b"Authorization Required");
        assert_eq!(FfiError::of_action(&proxy), FfiError::from(&proxy));
        // A failure of the server: a fixed text with the status.
        let failed = E::from_response(
            500,
            None,
            br#"{"success":false,"error":"boom with 'secret plans'"}"#,
        );
        assert_eq!(
            FfiError::of_action(&failed),
            FfiError::Server {
                reason: "the server failed (HTTP 500)".into()
            }
        );
        // An answer that is not Rocket.Chat's (a proxy's or a firewall's
        // page, which may quote the request): no text either.
        for status in [404, 413] {
            let page = E::from_response(status, None, b"<html>blocked: 'secret plans'</html>");
            assert_eq!(
                FfiError::of_action(&page),
                refused(Refusal::Other),
                "{status}"
            );
        }
        let page = E::from_response(502, None, b"<html>bad gateway: 'secret plans'</html>");
        assert_eq!(
            FfiError::of_action(&page),
            FfiError::Server {
                reason: "the server failed (HTTP 502)".into()
            }
        );
        // Transport errors keep their mapping.
        assert_eq!(
            FfiError::of_action(&E::Timeout("request")),
            FfiError::Timeout
        );
    }

    fn fixture_body(name: &str) -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../rocketchat/tests/fixtures")
            .join(name);
        std::fs::read_to_string(path).unwrap()
    }
}
