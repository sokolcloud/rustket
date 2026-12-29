//! The sentence for each error, for each state of the connection and the sync,
//! and for each reason of a sign-out, as a key with its arguments. The iOS app
//! takes its sentences from here; the Android app has the same tables in Kotlin
//! (`ErrorText`, `StatusText` and `Countdown` in `Texts.kt`), and
//! `RuleParityTest.kt` compares the two.
//!
//! No `match` over an enum of the facade has a default branch: a new variant
//! does not compile until it has a sentence.

use crate::dto::account::{Connection, SignedOutReason, SyncStatus};
use crate::dto::text::LocalizedText;
use crate::error::{AuthRejection, ErrorInfo, ErrorKind, FfiError, Refusal, StorageFailure};

/// One line about the connection or the sync (`Connection.line`,
/// `SyncStatus.line`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct StatusLine {
    pub text: LocalizedText,
    /// At a lost connection's first attempt, whose reason `text` leaves out:
    /// the sentence with the reason, as it stands from the second attempt on.
    /// A host keeps the room for it, neither shown nor read aloud, so that the
    /// line has one height from try to try. `None`: `text` takes its own.
    #[uniffi(default = None)]
    pub text_room: Option<LocalizedText>,
    /// When the next attempt follows, in whole seconds. When none is waited
    /// for: "Connecting…" for a lost connection, whose line so keeps its
    /// height while a try runs; `None` for the sync.
    pub detail: Option<LocalizedText>,
    /// Whether the line offers `Account.reconnect`.
    pub retry: bool,
}

impl StatusLine {
    fn new(text: LocalizedText) -> Self {
        Self {
            text,
            text_room: None,
            detail: None,
            retry: false,
        }
    }
}

#[uniffi::export]
impl Connection {
    /// The line that says it. `suspended`: the account's phase is
    /// `Suspended`, which is all there is to say then. `elapsed_ms`: the time
    /// since the state arrived, by a monotonic clock (`retry_in_ms` counts
    /// from then); a negative one counts as 0. A lost connection always has a
    /// detail: the countdown, or that a try runs. The reason of a lost connection
    /// is given from the second attempt on: a failure that passes at once
    /// flashes no error. That the server refuses every sign-in is said at
    /// once.
    pub fn line(&self, suspended: bool, elapsed_ms: i64) -> StatusLine {
        let key = LocalizedText::new;
        if suspended {
            return StatusLine::new(key("mobile.connection.suspended"));
        }
        match self {
            Connection::Offline => StatusLine::new(key("connection.offline")),
            Connection::Connecting => StatusLine::new(key("connection.connecting")),
            Connection::Online => StatusLine::new(key("mobile.connection.online")),
            Connection::Reconnecting {
                attempt,
                retry_in_ms,
                reason,
            } => {
                let because = |reason: &ErrorInfo, attempt: u32| {
                    key("connection.reconnecting_reason")
                        .text("attempt", attempt.to_string())
                        .localized("error", reason.text())
                };
                let plain = || key("connection.reconnecting").text("attempt", attempt.to_string());
                let (text, text_room) = match reason {
                    Some(r) if *attempt >= 2 || standing(r) => (because(r, *attempt), None),
                    Some(r) => (plain(), Some(because(r, 2))),
                    None => (plain(), None),
                };
                StatusLine {
                    text,
                    text_room,
                    detail: retry_in_ms
                        .and_then(|ms| next_attempt(ms, elapsed_ms))
                        .or_else(|| Some(key("connection.connecting"))),
                    retry: true,
                }
            }
            Connection::Failed { error } => StatusLine {
                text: key("connection.failed").localized("error", error.text()),
                text_room: None,
                detail: None,
                retry: true,
            },
        }
    }
}

#[uniffi::export]
impl SyncStatus {
    /// The line that says it, `None` when there is nothing to say: idle
    /// without a live connection. `online`: the connection of the same state
    /// is `Online`. `elapsed_ms` as in `Connection.line`. It never offers a
    /// retry.
    pub fn line(&self, online: bool, elapsed_ms: i64) -> Option<StatusLine> {
        let key = LocalizedText::new;
        match self {
            SyncStatus::Idle => online.then(|| StatusLine::new(key("mobile.sync.idle"))),
            SyncStatus::Loading => Some(StatusLine::new(key("app.loading_rooms"))),
            SyncStatus::Retrying {
                attempt: _,
                retry_in_ms,
                error,
            } => Some(StatusLine {
                text: key("mobile.sync.failed").localized("error", error.text()),
                text_room: None,
                detail: next_attempt(*retry_in_ms, elapsed_ms),
                retry: false,
            }),
        }
    }
}

#[uniffi::export]
impl SignedOutReason {
    /// Why the server ended the session, for above the login form.
    pub fn text(&self) -> LocalizedText {
        LocalizedText::new(match self {
            SignedOutReason::SessionExpired => "app.session_expired",
            SignedOutReason::ForceLogout => "app.force_logout",
            SignedOutReason::Rejected => "mobile.login.rejected",
        })
    }
}

/// Whether the failure does not pass by itself.
fn standing(reason: &ErrorInfo) -> bool {
    matches!(
        reason.kind,
        ErrorKind::Unauthorized {
            rejection: AuthRejection::SignInsRefused
        }
    )
}

/// The whole seconds left of `retry_in_ms` after `elapsed_ms`, rounded up;
/// `None` once it has passed.
fn next_attempt(retry_in_ms: u64, elapsed_ms: i64) -> Option<LocalizedText> {
    // Both are 0 or more, so the difference fits. A time beyond `i64` counts
    // as `i64::MAX`, as in the Kotlin table.
    let left = i64::try_from(retry_in_ms).unwrap_or(i64::MAX) - elapsed_ms.max(0);
    let seconds = left / 1000 + i64::from(left % 1000 > 0);
    (seconds > 0)
        .then(|| LocalizedText::new("mobile.connection.next_attempt").count("count", seconds))
}

#[uniffi::export]
impl FfiError {
    /// This error as the value that records carry: its kind and its reason.
    pub fn info(&self) -> ErrorInfo {
        self.into()
    }

    /// Whether a write that failed with this error may have been carried out
    /// all the same: the server did not confirm it. `false`: the server
    /// refused it, or it never left. `AccountStopped` is `true` also for a
    /// call that was not begun. Holds for the calls on a message
    /// (`Room.react`, `Room.edit`, `Room.delete_message`, `Room.pin_message`,
    /// `Room.star_message`, `Room.follow_thread`, `ThreadList.follow_thread`
    /// and `Room.mark_unread`), the reports (`Room.report_message`,
    /// `Room.report_author`, `Account.report_user`), `Room.member_action` and
    /// `Account.block_person`; the other writes have their own rules
    /// (`docs/mobile.md`). An answer below 500 that is not Rocket.Chat's (a
    /// proxy's page) counts as a refusal.
    pub fn may_have_happened(&self) -> bool {
        self.info().may_have_happened()
    }
}

#[uniffi::export]
impl ErrorInfo {
    /// `FfiError.may_have_happened` of an error that a record carries: for
    /// `BlockOutcome.failed` alone.
    pub fn may_have_happened(&self) -> bool {
        match self.kind {
            ErrorKind::Internal
            | ErrorKind::Network
            | ErrorKind::Timeout
            | ErrorKind::Tls
            | ErrorKind::Server
            | ErrorKind::Cancelled
            | ErrorKind::AccountStopped => true,
            ErrorKind::InvalidArgument
            | ErrorKind::Unsupported
            | ErrorKind::NotInitialized
            | ErrorKind::InvalidUrl
            | ErrorKind::Certificate { .. }
            | ErrorKind::NotRocketChat
            | ErrorKind::RateLimited { .. }
            | ErrorKind::Unauthorized { .. }
            | ErrorKind::TwoFactorInvalid
            | ErrorKind::NoLoginInProgress
            | ErrorKind::NotSignedIn
            | ErrorKind::NotConnected
            | ErrorKind::UnknownServer
            | ErrorKind::UnknownRoom
            | ErrorKind::ServerExists { .. }
            | ErrorKind::EncryptionRequired
            | ErrorKind::MessageTooLong { .. }
            | ErrorKind::CleartextNotAllowed
            | ErrorKind::Refused { .. }
            | ErrorKind::Storage { .. } => false,
        }
    }

    /// The sentence to show. Of an address the user typed it says at most the
    /// scheme and the host, never a password or a query. A `RoomNotWritable`
    /// refusal reads the general sentence: the room's header
    /// (`RoomHeader.send`) may know a better one.
    pub fn text(&self) -> LocalizedText {
        let key = LocalizedText::new;
        let reason = self.reason.as_deref().filter(|r| !r.trim().is_empty());
        // `with` when there is a reason to give, else the sentence `without`.
        let reasoned = |with: &'static str, without: &'static str| match reason {
            Some(r) => key(with).text("reason", r),
            None => key(without),
        };
        match &self.kind {
            ErrorKind::InvalidUrl => reasoned(
                "mobile.error.invalid_url_reason",
                "mobile.error.invalid_url",
            ),
            ErrorKind::Network => key("errors.network"),
            ErrorKind::Timeout => key("errors.timeout"),
            ErrorKind::Certificate { host: Some(host) } => {
                key("errors.certificate").text("host", host)
            }
            ErrorKind::Certificate { host: None } => key("mobile.error.certificate"),
            ErrorKind::Tls => reasoned("mobile.error.tls_reason", "mobile.error.tls"),
            ErrorKind::NotRocketChat => key("errors.not_rocketchat"),
            ErrorKind::ServerExists { .. } => key("add_server.duplicate"),
            ErrorKind::RateLimited { retry_after_ms } => rate_limited(*retry_after_ms),
            ErrorKind::Unauthorized { rejection } => key(match rejection {
                AuthRejection::InvalidCredentials => "errors.unauthorized",
                AuthRejection::LoginBlocked => "errors.login_blocked",
                AuthRejection::TwoFactorAttemptsExceeded => "mobile.error.two_factor_attempts",
                AuthRejection::SignInsRefused => "errors.sign_ins_refused",
                AuthRejection::Other => "mobile.error.unauthorized_other",
            }),
            ErrorKind::TwoFactorInvalid => key("errors.two_factor_invalid"),
            ErrorKind::Server => reasoned("mobile.error.server", "mobile.error.server_generic"),
            ErrorKind::NoLoginInProgress => key("mobile.error.no_login"),
            ErrorKind::NotConnected => key("mobile.error.not_connected"),
            ErrorKind::NotInitialized => key("mobile.error.not_initialized"),
            ErrorKind::NotSignedIn => key("mobile.error.not_signed_in"),
            ErrorKind::UnknownServer => key("mobile.error.unknown_server"),
            ErrorKind::AccountStopped => key("mobile.error.account_stopped"),
            ErrorKind::Cancelled => key("mobile.error.cancelled"),
            ErrorKind::CleartextNotAllowed => key("mobile.add_server.https_only"),
            ErrorKind::Refused { refusal } => key(refused(*refusal)),
            ErrorKind::Storage { failure } => key(match failure {
                StorageFailure::Full => "room_timeline.dl_error_disk_full",
                StorageFailure::Denied => "room_timeline.dl_error_permission",
                StorageFailure::Other => "room_timeline.dl_error_disk",
            }),
            // The app's own mistake, or an error that the screen concerned
            // words itself: no detail to give.
            ErrorKind::Internal
            | ErrorKind::InvalidArgument
            | ErrorKind::Unsupported
            | ErrorKind::UnknownRoom
            | ErrorKind::EncryptionRequired
            | ErrorKind::MessageTooLong { .. } => key("mobile.error.internal"),
        }
    }

    /// The sentence of a message or a file that was not sent. Its row stays
    /// when the server is back, so what passes is said of then; every other
    /// error as [`Self::text`].
    pub fn unsent_text(&self) -> LocalizedText {
        let key = LocalizedText::new;
        match &self.kind {
            ErrorKind::Network => key("errors.send_network"),
            ErrorKind::RateLimited { .. } => key("errors.send_rate_limited"),
            ErrorKind::Server => match self.reason.as_deref().and_then(unavailable) {
                Some(status) => key("errors.send_unavailable").text("status", status),
                None => self.text(),
            },
            _ => self.text(),
        }
    }

    /// Whether the user needs to hear about this error at all: a cancel is
    /// their own doing.
    pub fn worth_telling(&self) -> bool {
        self.kind != ErrorKind::Cancelled
    }

    /// Whether the failure may pass by itself, so that the same call can
    /// succeed later. A link to an account that failed so in
    /// `Rustket.handle_url` can be opened again.
    pub fn transient(&self) -> bool {
        match &self.kind {
            ErrorKind::Network
            | ErrorKind::Timeout
            | ErrorKind::Server
            | ErrorKind::RateLimited { .. } => true,
            ErrorKind::Internal
            | ErrorKind::InvalidArgument
            | ErrorKind::Unsupported
            | ErrorKind::NotInitialized
            | ErrorKind::InvalidUrl
            | ErrorKind::Certificate { .. }
            | ErrorKind::Tls
            | ErrorKind::NotRocketChat
            | ErrorKind::Unauthorized { .. }
            | ErrorKind::TwoFactorInvalid
            | ErrorKind::NoLoginInProgress
            | ErrorKind::NotSignedIn
            | ErrorKind::NotConnected
            | ErrorKind::UnknownServer
            | ErrorKind::UnknownRoom
            | ErrorKind::ServerExists { .. }
            | ErrorKind::EncryptionRequired
            | ErrorKind::MessageTooLong { .. }
            | ErrorKind::Refused { .. }
            | ErrorKind::Storage { .. }
            | ErrorKind::Cancelled
            | ErrorKind::AccountStopped
            | ErrorKind::CleartextNotAllowed => false,
        }
    }
}

/// The HTTP status in `FfiError::of_action`'s fixed text about a server that
/// failed ("… (HTTP 503)").
fn unavailable(reason: &str) -> Option<&str> {
    let status = reason.strip_suffix(')')?.rsplit_once("(HTTP ")?.1;
    let is_status = status.len() == 3 && status.bytes().all(|b| b.is_ascii_digit());
    (is_status && status.starts_with('5')).then_some(status)
}

/// A wait under two minutes in seconds, a longer one in minutes, both rounded
/// up. A time beyond `i64` counts as `i64::MAX`, as in the Kotlin table.
fn rate_limited(retry_after_ms: Option<u64>) -> LocalizedText {
    let Some(ms) = retry_after_ms else {
        return LocalizedText::new("errors.rate_limited");
    };
    let seconds = ms.min(i64::MAX.unsigned_abs()).div_ceil(1000).max(1);
    let (key, count) = if seconds < 120 {
        ("mobile.error.rate_limited_seconds", seconds)
    } else {
        ("mobile.error.rate_limited_minutes", seconds.div_ceil(60))
    };
    LocalizedText::new(key).count("count", i64::try_from(count).unwrap_or(i64::MAX))
}

fn refused(refusal: Refusal) -> &'static str {
    match refusal {
        Refusal::NotAllowed => "admin.not_allowed",
        Refusal::MessageLocked => "mobile.refusal.message_locked",
        Refusal::RoomNotWritable => "mobile.refusal.room_not_writable",
        Refusal::CommandNotSent => "mobile.refusal.command_not_sent",
        Refusal::MessageGone => "mobile.refusal.message_gone",
        Refusal::NotSent => "mobile.refusal.not_sent",
        Refusal::Encrypted => "mobile.refusal.encrypted",
        Refusal::MaybeEncrypted => "e2e.search_asks",
        Refusal::EncryptionUnknown => "e2e.search_unknown",
        Refusal::UnknownEmoji => "mobile.refusal.unknown_emoji",
        Refusal::ThreadsOff => "mobile.refusal.threads_off",
        Refusal::FileTooLarge => "mobile.refusal.file_too_large",
        Refusal::UploadsOff => "room_composer.upload.disabled",
        Refusal::FileEmpty => "room_composer.upload.empty",
        Refusal::FileTypeNotAllowed => "mobile.refusal.file_type_not_allowed",
        Refusal::TooManyUploads => "mobile.refusal.too_many_uploads",
        Refusal::NameTaken => "create_room.err_name_taken",
        Refusal::NameInvalid => "create_room.err_name_invalid",
        Refusal::WrongJoinCode => "mobile.refusal.wrong_join_code",
        Refusal::UnknownUser => "mobile.refusal.unknown_user",
        Refusal::LastOwner => "mobile.refusal.last_owner",
        Refusal::NotInRoom => "mobile.refusal.not_in_room",
        Refusal::NoChange => "mobile.refusal.no_change",
        Refusal::UnknownCommand => "mobile.refusal.unknown_command",
        Refusal::AppCommand => "mobile.refusal.app_command",
        Refusal::PasswordRejected => "mobile.refusal.password_rejected",
        Refusal::SecondFactorRequired => "mobile.refusal.second_factor_required",
        Refusal::EncryptionNotWaiting => "e2e.err_not_ready",
        Refusal::EncryptionPassphraseWrong => "e2e.wrong_password",
        Refusal::EncryptedTooLarge => "room_composer.cannot_send_too_long",
        Refusal::EditUnreadable => "e2e.edit_unreadable",
        Refusal::EditUnavailable => "e2e.edit_unavailable",
        Refusal::EditStartUnknown => "mobile.refusal.edit_start_unknown",
        Refusal::ChangedMeanwhile => "mobile.composer.edit_changed",
        Refusal::CatchingUp => "mobile.composer.edit_catching_up",
        Refusal::EditPlaintextRefused => "e2e.edit_plaintext_refused",
        Refusal::EncryptionChanged => "mobile.refusal.encryption_changed",
        Refusal::EncryptionPassphraseWeak => "mobile.refusal.encryption_passphrase_weak",
        Refusal::EncryptionRoomNoKey => "e2e.reset_no_key",
        Refusal::FileHashMismatch => "e2e.file_hash_mismatch",
        Refusal::FileKeyMissing => "e2e.file_key_missing",
        Refusal::ImageTooLarge => "e2e.image_too_large",
        Refusal::FilesMustBeEncrypted => "e2e.files_unencrypted_refused",
        Refusal::CallsNoProvider => "videoconf.no_provider_body",
        Refusal::CallsNotEnabled => "videoconf.not_configured_body",
        Refusal::CallOver => "mobile.refusal.call_over",
        Refusal::CallLinkRefused => "videoconf.bad_url",
        Refusal::ForwardRefused => "quick_switcher.forward_refused",
        Refusal::MessageIdRefused => "mobile.refusal.message_id_refused",
        Refusal::Other => "mobile.refusal.other",
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use rustket_l10n::text::Token;
    use rustket_l10n::{Forms, LANGS};

    use super::*;
    use crate::dto::text::TextValue;

    /// Every variant of an enum without fields. The `match` makes the list
    /// complete: a variant missing here does not compile.
    macro_rules! all {
        ($ty:ident: $($v:ident),+ $(,)?) => {{
            fn _complete(v: $ty) {
                match v { $($ty::$v => {})+ }
            }
            [$($ty::$v),+]
        }};
    }

    fn rejections() -> impl IntoIterator<Item = AuthRejection> {
        all!(AuthRejection: InvalidCredentials, LoginBlocked, TwoFactorAttemptsExceeded, SignInsRefused, Other)
    }

    fn failures() -> impl IntoIterator<Item = StorageFailure> {
        all!(StorageFailure: Full, Denied, Other)
    }

    fn refusals() -> impl IntoIterator<Item = Refusal> {
        all!(Refusal: NotAllowed, MessageLocked, RoomNotWritable, CommandNotSent, MessageGone,
            NotSent, Encrypted, MaybeEncrypted, EncryptionUnknown, UnknownEmoji, FileTooLarge, UploadsOff, FileEmpty,
            FileTypeNotAllowed, TooManyUploads, ThreadsOff, NameTaken, NameInvalid,
            WrongJoinCode, UnknownUser, LastOwner, UnknownCommand, AppCommand, NotInRoom,
            NoChange, PasswordRejected, SecondFactorRequired, EncryptionNotWaiting,
            EncryptionPassphraseWrong, EncryptedTooLarge, EditUnreadable, EditUnavailable, EditStartUnknown,
            ChangedMeanwhile, CatchingUp,
            EditPlaintextRefused, EncryptionChanged, EncryptionPassphraseWeak, EncryptionRoomNoKey,
            FileHashMismatch, FileKeyMissing, ImageTooLarge, FilesMustBeEncrypted,
            CallsNoProvider, CallsNotEnabled, CallOver, CallLinkRefused, ForwardRefused,
            MessageIdRefused, Other)
    }

    /// The same for [`ErrorKind`]: the kinds without fields, then the others,
    /// each with the values to try.
    macro_rules! all_kinds {
        ($($unit:ident),+; $($kind:ident: $values:expr),+ $(,)?) => {{
            fn _complete(k: &ErrorKind) {
                match k {
                    $(ErrorKind::$unit => {})+
                    $(ErrorKind::$kind { .. } => {})+
                }
            }
            let mut kinds = vec![$(ErrorKind::$unit),+];
            $(kinds.extend($values);)+
            kinds
        }};
    }

    /// One of each kind, or more where a field changes the sentence.
    fn kinds() -> Vec<ErrorKind> {
        use ErrorKind as K;
        all_kinds!(Internal, InvalidArgument, Unsupported, NotInitialized, InvalidUrl, Network,
            Timeout, Tls, NotRocketChat, TwoFactorInvalid, Server, NoLoginInProgress, NotSignedIn,
            NotConnected, UnknownServer, UnknownRoom, EncryptionRequired, Cancelled,
            AccountStopped, CleartextNotAllowed;
            Certificate: [certificate(Some("chat.example.com")), certificate(None)],
            RateLimited: [limited(Some(5_000)), limited(Some(500_000)), limited(None)],
            ServerExists: [exists()],
            MessageTooLong: [K::MessageTooLong { max: 5000 }],
            Unauthorized: rejections().into_iter().map(unauthorized),
            Refused: refusals().into_iter().map(|refusal| K::Refused { refusal }),
            Storage: failures().into_iter().map(|failure| K::Storage { failure }))
    }

    fn certificate(host: Option<&str>) -> ErrorKind {
        ErrorKind::Certificate {
            host: host.map(str::to_owned),
        }
    }

    fn limited(retry_after_ms: Option<u64>) -> ErrorKind {
        ErrorKind::RateLimited { retry_after_ms }
    }

    fn unauthorized(rejection: AuthRejection) -> ErrorKind {
        ErrorKind::Unauthorized { rejection }
    }

    fn exists() -> ErrorKind {
        ErrorKind::ServerExists {
            server_id: "s1".into(),
        }
    }

    fn text(kind: ErrorKind, reason: Option<&str>) -> LocalizedText {
        let reason = reason.map(str::to_owned);
        ErrorInfo { kind, reason }.text()
    }

    fn key(kind: ErrorKind) -> String {
        text(kind, None).key
    }

    /// Every sentence is exported to the apps, and gets exactly the arguments
    /// that its texts use.
    #[test]
    fn every_sentence_is_exported_with_its_arguments() {
        let exported = rustket_l10n::load(&rustket_l10n::repo_root()).unwrap();
        for kind in kinds() {
            for reason in [None, Some("why")] {
                let t = text(kind.clone(), reason);
                let entry = exported
                    .get(&t.key)
                    .unwrap_or_else(|| panic!("{} is not exported ({kind:?})", t.key));
                let passed: Vec<_> = t.args.iter().map(|a| a.name.clone()).collect();
                assert_eq!(passed, entry.args, "{}", t.key);
                let count = matches!(
                    t.args.first().map(|a| &a.value),
                    Some(TextValue::Count { .. })
                );
                assert_eq!(count, entry.is_plural(), "{}", t.key);
            }
        }
    }

    /// `mobile.sync.failed` and `connection.reconnecting_reason` put another
    /// sentence after the error's. Thai ends none with a mark.
    #[test]
    fn a_sentence_ends_as_one_except_those_listed() {
        const OPEN: [&str; 17] = [
            "create_room.err_name_invalid",
            "create_room.err_name_taken",
            "e2e.edit_plaintext_refused",
            "e2e.edit_unavailable",
            "e2e.edit_unreadable",
            "e2e.err_not_ready",
            "e2e.file_hash_mismatch",
            "e2e.file_key_missing",
            "e2e.files_unencrypted_refused",
            "e2e.image_too_large",
            "e2e.reset_no_key",
            "e2e.wrong_password",
            "mobile.refusal.wrong_join_code",
            "quick_switcher.forward_refused",
            "room_timeline.dl_error_disk",
            "room_timeline.dl_error_disk_full",
            "room_timeline.dl_error_permission",
        ];
        let exported = rustket_l10n::load(&rustket_l10n::repo_root()).unwrap();
        let mut open = BTreeSet::new();
        for kind in kinds() {
            for reason in [None, Some("why")] {
                let key = text(kind.clone(), reason).key;
                let entries = [exported.get(&key), exported.twins.get(&key)];
                for entry in entries.into_iter().flatten() {
                    let texts: Vec<(usize, &Vec<Token>)> = match &entry.forms {
                        Forms::Single(langs) => langs.iter().enumerate().collect(),
                        Forms::Plural(langs) => langs
                            .iter()
                            .enumerate()
                            .flat_map(|(i, forms)| forms.iter().map(move |(_, t)| (i, t)))
                            .collect(),
                    };
                    let ends = texts
                        .into_iter()
                        .filter(|(lang, _)| LANGS[*lang].code != "th")
                        .all(|(_, t)| {
                            matches!(t.last(), Some(Token::Char('.' | '。' | '?' | '…')))
                        });
                    if !ends {
                        open.insert(key.clone());
                    }
                }
            }
        }
        assert_eq!(open, OPEN.map(str::to_owned).into());
    }

    #[test]
    fn the_errors_of_a_probe_and_a_login_each_have_their_own_sentence() {
        use ErrorKind as K;
        let mut own = vec![
            K::InvalidUrl,
            K::Network,
            K::Timeout,
            certificate(Some("h")),
            K::Tls,
            K::NotRocketChat,
            exists(),
            limited(None),
            K::TwoFactorInvalid,
            K::Server,
            K::NoLoginInProgress,
            K::NotConnected,
            K::NotInitialized,
            K::CleartextNotAllowed,
        ];
        own.extend(rejections().into_iter().map(unauthorized));
        let keys: Vec<_> = own
            .iter()
            .map(|k| text(k.clone(), Some("why")).key)
            .collect();
        assert_eq!(
            keys.iter().collect::<BTreeSet<_>>().len(),
            own.len(),
            "{keys:?}"
        );
        assert!(!keys.contains(&"mobile.error.internal".to_owned()));
    }

    #[test]
    fn specific_sentences() {
        use AuthRejection as R;
        use ErrorKind as K;
        for (kind, expected) in [
            (unauthorized(R::InvalidCredentials), "errors.unauthorized"),
            (unauthorized(R::LoginBlocked), "errors.login_blocked"),
            (
                unauthorized(R::TwoFactorAttemptsExceeded),
                "mobile.error.two_factor_attempts",
            ),
            (K::TwoFactorInvalid, "errors.two_factor_invalid"),
            (K::NotRocketChat, "errors.not_rocketchat"),
            (K::CleartextNotAllowed, "mobile.add_server.https_only"),
            (exists(), "add_server.duplicate"),
            (certificate(None), "mobile.error.certificate"),
        ] {
            assert_eq!(key(kind), expected);
        }
        assert_eq!(
            text(certificate(Some("chat.example.com")), None),
            LocalizedText::new("errors.certificate").text("host", "chat.example.com")
        );
        // Internal reasons are never shown.
        assert_eq!(
            text(K::Internal, Some("panic at x")),
            LocalizedText::new("mobile.error.internal")
        );
    }

    #[test]
    fn a_blank_reason_is_none() {
        use ErrorKind as K;
        for (kind, with, without) in [
            (
                K::InvalidUrl,
                "mobile.error.invalid_url_reason",
                "mobile.error.invalid_url",
            ),
            (K::Tls, "mobile.error.tls_reason", "mobile.error.tls"),
            (
                K::Server,
                "mobile.error.server",
                "mobile.error.server_generic",
            ),
        ] {
            for blank in [None, Some(""), Some("  \n"), Some("\u{a0}")] {
                assert_eq!(
                    text(kind.clone(), blank),
                    LocalizedText::new(without),
                    "{blank:?}"
                );
            }
            // Passed on as it is, not trimmed.
            assert_eq!(
                text(kind, Some(" why ")),
                LocalizedText::new(with).text("reason", " why ")
            );
        }
    }

    #[test]
    fn rate_limited_says_how_long_to_wait() {
        const S: &str = "mobile.error.rate_limited_seconds";
        const M: &str = "mobile.error.rate_limited_minutes";
        assert_eq!(key(limited(None)), "errors.rate_limited");
        for (ms, key, count) in [
            (0, S, 1),
            (1, S, 1),
            (1_000, S, 1),
            (1_001, S, 2),
            (1_500, S, 2),
            (119_000, S, 119),
            (119_001, M, 2),
            (120_000, M, 2),
            (120_001, M, 3),
            (121_000, M, 3),
            (86_400_000, M, 1440),
        ] {
            assert_eq!(
                text(limited(Some(ms)), None),
                LocalizedText::new(key).count("count", count),
                "{ms}"
            );
        }
    }

    /// The numbers of `TextsTest.aVeryLongWaitIsNeverNegative`.
    #[test]
    fn a_very_long_wait_is_never_negative() {
        let most = i64::MAX / 1000 + 1;
        let end = i64::MAX.unsigned_abs();
        for ms in [end, end + 1, u64::MAX] {
            assert_eq!(
                text(limited(Some(ms)), None),
                LocalizedText::new("mobile.error.rate_limited_minutes")
                    .count("count", (most + 59) / 60),
                "{ms}"
            );
        }
    }

    /// The exported entry has the arguments of `t`, in its order, and so have
    /// the texts inside it.
    fn assert_exported(exported: &rustket_l10n::Catalog, t: &LocalizedText) {
        let entry = exported
            .get(&t.key)
            .unwrap_or_else(|| panic!("{} is not exported", t.key));
        let passed: Vec<_> = t.args.iter().map(|a| a.name.clone()).collect();
        assert_eq!(passed, entry.args, "{}", t.key);
        let mut count = false;
        for a in &t.args {
            match &a.value {
                TextValue::Count { .. } => count = true,
                TextValue::Localized { value } => assert_exported(exported, value),
                TextValue::Text { .. } => {}
            }
        }
        assert_eq!(count, entry.is_plural(), "{}", t.key);
    }

    fn reconnecting(attempt: u32, retry_in_ms: Option<u64>, why: Option<ErrorKind>) -> Connection {
        Connection::Reconnecting {
            attempt,
            retry_in_ms,
            reason: why.map(info),
        }
    }

    fn info(kind: ErrorKind) -> ErrorInfo {
        ErrorInfo { kind, reason: None }
    }

    fn retrying(retry_in_ms: u64, error: ErrorKind) -> SyncStatus {
        SyncStatus::Retrying {
            attempt: 1,
            retry_in_ms,
            error: info(error),
        }
    }

    /// Every connection there is, with every error it can carry.
    fn connections() -> Vec<Connection> {
        fn _complete(c: &Connection) {
            match c {
                Connection::Offline
                | Connection::Connecting
                | Connection::Online
                | Connection::Reconnecting { .. }
                | Connection::Failed { .. } => {}
            }
        }
        let mut all = vec![
            Connection::Offline,
            Connection::Connecting,
            Connection::Online,
        ];
        for attempt in 0..4 {
            for retry in [None, Some(0), Some(5_000)] {
                all.push(reconnecting(attempt, retry, None));
                all.extend(
                    kinds()
                        .into_iter()
                        .map(|k| reconnecting(attempt, retry, Some(k))),
                );
            }
        }
        all.extend(
            kinds()
                .into_iter()
                .map(|k| Connection::Failed { error: info(k) }),
        );
        all
    }

    fn syncs() -> Vec<SyncStatus> {
        fn _complete(s: &SyncStatus) {
            match s {
                SyncStatus::Idle | SyncStatus::Loading | SyncStatus::Retrying { .. } => {}
            }
        }
        let mut all = vec![SyncStatus::Idle, SyncStatus::Loading];
        for retry in [0, 5_000] {
            all.extend(kinds().into_iter().map(|k| retrying(retry, k)));
        }
        all
    }

    fn signed_out() -> impl IntoIterator<Item = SignedOutReason> {
        all!(SignedOutReason: SessionExpired, ForceLogout, Rejected)
    }

    #[test]
    fn every_line_is_exported_with_its_arguments() {
        let exported = rustket_l10n::load(&rustket_l10n::repo_root()).unwrap();
        let connections = connections();
        let syncs = syncs();
        let lines = [false, true].into_iter().flat_map(|flag| {
            let connections = connections.iter().map(move |c| c.line(flag, 0));
            connections.chain(syncs.iter().filter_map(move |s| s.line(flag, 0)))
        });
        for line in lines {
            assert_exported(&exported, &line.text);
            if let Some(detail) = &line.detail {
                assert_exported(&exported, detail);
            }
        }
        for reason in signed_out() {
            assert_exported(&exported, &reason.text());
        }
    }

    #[test]
    fn the_line_of_each_connection() {
        use Connection as C;
        let failed = C::Failed {
            error: info(ErrorKind::Network),
        };
        for (connection, key, retry) in [
            (C::Offline, "connection.offline", false),
            (C::Connecting, "connection.connecting", false),
            (C::Online, "mobile.connection.online", false),
            (failed, "connection.failed", true),
        ] {
            let line = connection.line(false, 0);
            assert_eq!((line.text.key.as_str(), line.retry), (key, retry));
            assert_eq!(line.detail, None);
            // Suspended is all there is to say.
            assert_eq!(
                connection.line(true, 0),
                StatusLine::new(LocalizedText::new("mobile.connection.suspended"))
            );
        }
    }

    /// Its line keeps both parts and the button from the countdown through
    /// the try that follows.
    #[test]
    fn a_lost_connection_keeps_its_detail_while_a_try_runs() {
        let trying = Some(LocalizedText::new("connection.connecting"));
        let waiting = LocalizedText::new("mobile.connection.next_attempt").count("count", 1);
        for (retry, elapsed, wanted) in [
            (Some(1_000), 0, Some(waiting)),
            (Some(1_000), 1_000, trying.clone()),
            (None, 0, trying),
        ] {
            let line = reconnecting(1, retry, None).line(false, elapsed);
            assert_eq!(line.text.key, "connection.reconnecting");
            assert!(line.retry);
            assert_eq!(line.detail, wanted, "{retry:?} after {elapsed}");
        }
        assert_eq!(
            reconnecting(1, None, None).line(true, 0),
            StatusLine::new(LocalizedText::new("mobile.connection.suspended"))
        );
    }

    #[test]
    fn a_lost_connection_gives_its_reason_from_the_second_attempt_on() {
        for attempt in 0..4 {
            let line = reconnecting(attempt, None, Some(ErrorKind::Timeout)).line(false, 0);
            let number = attempt.to_string();
            let wanted = if attempt < 2 {
                LocalizedText::new("connection.reconnecting").text("attempt", number)
            } else {
                LocalizedText::new("connection.reconnecting_reason")
                    .text("attempt", number)
                    .localized("error", LocalizedText::new("errors.timeout"))
            };
            assert_eq!(line.text, wanted);
        }
    }

    /// The first attempt keeps the room of the sentence that the second one
    /// says, whether it is waited for or runs; the others say it.
    #[test]
    fn a_lost_connections_first_attempt_has_the_room_of_its_reason() {
        let exported = rustket_l10n::load(&rustket_l10n::repo_root()).unwrap();
        for retry in [Some(1_000), None] {
            for kind in kinds() {
                let said =
                    |attempt| reconnecting(attempt, retry, Some(kind.clone())).line(false, 0);
                let second = said(2);
                assert_eq!(second.text.key, "connection.reconnecting_reason");
                assert_eq!(second.text_room, None);
                let first = said(1);
                if first.text.key == "connection.reconnecting" {
                    assert_exported(&exported, first.text_room.as_ref().unwrap());
                    assert_eq!(first.text_room, Some(second.text));
                } else {
                    // Said at once.
                    assert_eq!(first.text_room, None);
                }
            }
            // Nothing will join the sentence.
            assert_eq!(reconnecting(1, retry, None).line(false, 0).text_room, None);
        }
        let timeout = reconnecting(1, None, Some(ErrorKind::Timeout));
        assert!(timeout.line(false, 0).text_room.is_some());
        assert_eq!(timeout.line(true, 0).text_room, None);
    }

    /// It does not pass by itself, and says whom to turn to.
    #[test]
    fn that_every_sign_in_is_refused_is_said_at_once() {
        let refused = unauthorized(AuthRejection::SignInsRefused);
        for attempt in 0..4 {
            assert_eq!(
                reconnecting(attempt, None, Some(refused.clone()))
                    .line(false, 0)
                    .text,
                LocalizedText::new("connection.reconnecting_reason")
                    .text("attempt", attempt.to_string())
                    .localized("error", LocalizedText::new("errors.sign_ins_refused"))
            );
        }
    }

    /// The row of what was not sent stays when the server is back: a failure
    /// that passes is told as it was, any other as ever.
    #[test]
    fn what_was_not_sent_says_how_it_was() {
        let exported = rustket_l10n::load(&rustket_l10n::repo_root()).unwrap();
        let of_action = |status| {
            ErrorInfo::from(&FfiError::of_action(&rocketchat::Error::Status {
                status,
                body: String::new(),
            }))
        };
        for (error, wanted) in [
            (
                info(ErrorKind::Network),
                LocalizedText::new("errors.send_network"),
            ),
            (
                info(limited(Some(5_000))),
                LocalizedText::new("errors.send_rate_limited"),
            ),
            (
                of_action(503),
                LocalizedText::new("errors.send_unavailable").text("status", "503"),
            ),
            (
                of_action(500),
                LocalizedText::new("errors.send_unavailable").text("status", "500"),
            ),
        ] {
            assert_eq!(error.unsent_text(), wanted);
            assert_exported(&exported, &wanted);
        }
        for error in kinds().into_iter().map(info).chain([of_action(400)]) {
            if !matches!(
                error.kind,
                ErrorKind::Network | ErrorKind::RateLimited { .. }
            ) {
                assert_eq!(error.unsent_text(), error.text());
            }
        }
    }

    #[test]
    fn the_line_of_each_sync() {
        let line = |key| Some(StatusLine::new(LocalizedText::new(key)));
        assert_eq!(SyncStatus::Idle.line(true, 0), line("mobile.sync.idle"));
        assert_eq!(SyncStatus::Idle.line(false, 0), None);
        for online in [false, true] {
            assert_eq!(
                SyncStatus::Loading.line(online, 0),
                line("app.loading_rooms")
            );
            let failed = StatusLine {
                text: LocalizedText::new("mobile.sync.failed")
                    .localized("error", LocalizedText::new("errors.network")),
                text_room: None,
                detail: next_attempt(4_000, 1_500),
                retry: false,
            };
            assert_eq!(
                retrying(4_000, ErrorKind::Network).line(online, 1_500),
                Some(failed)
            );
        }
    }

    /// Seconds are rounded up; at 0 nothing is counted.
    #[test]
    fn the_next_attempt_is_counted_down() {
        const MAX: i64 = i64::MAX;
        let end = MAX.unsigned_abs();
        for (retry, elapsed, seconds) in [
            (0, 0, None),
            (0, -5, None),
            (1, 0, Some(1)),
            (999, 0, Some(1)),
            (1_000, 0, Some(1)),
            (1_001, 0, Some(2)),
            (1_001, 1, Some(1)),
            (10_000, -5, Some(10)),
            (10_000, i64::MIN, Some(10)),
            (10_000, 2_500, Some(8)),
            (10_000, 9_999, Some(1)),
            (10_000, 10_000, None),
            (10_000, MAX, None),
            (end, 0, Some(MAX / 1000 + 1)),
            (end + 1, 0, Some(MAX / 1000 + 1)),
            (u64::MAX, 0, Some(MAX / 1000 + 1)),
            (u64::MAX, MAX, None),
        ] {
            let wanted = seconds
                .map(|s| LocalizedText::new("mobile.connection.next_attempt").count("count", s));
            let lost = reconnecting(1, Some(retry), None).line(false, elapsed);
            let trying = || Some(LocalizedText::new("connection.connecting"));
            assert_eq!(
                lost.detail,
                wanted.clone().or_else(trying),
                "{retry} after {elapsed}"
            );
            let sync = retrying(retry, ErrorKind::Network).line(true, elapsed);
            assert_eq!(sync.unwrap().detail, wanted, "{retry} after {elapsed}");
        }
    }

    #[test]
    fn each_reason_of_a_sign_out_has_its_own_sentence() {
        use SignedOutReason as R;
        for (reason, key) in [
            (R::SessionExpired, "app.session_expired"),
            (R::ForceLogout, "app.force_logout"),
            (R::Rejected, "mobile.login.rejected"),
        ] {
            assert_eq!(reason.text(), LocalizedText::new(key));
        }
    }

    #[test]
    fn a_thrown_error_keeps_its_kind_and_reason() {
        let info = FfiError::Server { reason: "r".into() }.info();
        assert_eq!(
            (info.kind, info.reason.as_deref()),
            (ErrorKind::Server, Some("r"))
        );
        for rejection in rejections() {
            let info = FfiError::Unauthorized { rejection }.info();
            assert_eq!((info.kind, info.reason), (unauthorized(rejection), None));
        }
        let info = FfiError::RateLimited {
            retry_after_ms: Some(3_000),
        }
        .info();
        assert_eq!(info.kind, limited(Some(3_000)));
    }

    #[test]
    fn only_a_cancel_is_not_worth_telling() {
        for kind in kinds() {
            let told = kind != ErrorKind::Cancelled;
            let info = ErrorInfo { kind, reason: None };
            assert_eq!(info.worth_telling(), told, "{info:?}");
        }
    }

    /// The kinds that pass, out of every kind there is.
    #[test]
    fn four_kinds_may_pass() {
        use ErrorKind as K;
        let mut passing = vec![K::Network, K::Timeout, K::Server];
        passing.extend([Some(5_000), Some(500_000), None].map(limited));
        for kind in kinds() {
            let passes = passing.contains(&kind);
            for reason in [None, Some("why".to_owned())] {
                let kind = kind.clone();
                let info = ErrorInfo { kind, reason };
                assert_eq!(info.transient(), passes, "{info:?}");
            }
        }
    }

    #[test]
    fn every_refusal_and_storage_failure_has_its_own_sentence() {
        let mut seen = BTreeMap::new();
        let refused = refusals()
            .into_iter()
            .map(|refusal| ErrorKind::Refused { refusal });
        let storage = failures()
            .into_iter()
            .map(|failure| ErrorKind::Storage { failure });
        for kind in refused.chain(storage) {
            if let Some(other) = seen.insert(key(kind.clone()), kind.clone()) {
                panic!("{kind:?} reads as {other:?}");
            }
        }
        let full = ErrorKind::Storage {
            failure: StorageFailure::Full,
        };
        assert_eq!(key(full), "room_timeline.dl_error_disk_full");
    }
}
