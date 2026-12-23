//! The sentence for each error, as a key with its arguments. The iOS app takes
//! its error sentences from here; the Android app has the same table in Kotlin
//! (`ErrorText` in `Texts.kt`), and `RuleParityTest.kt` compares the two.
//!
//! No `match` over an enum of the facade has a default branch: a new variant
//! does not compile until it has a sentence.

use crate::dto::text::LocalizedText;
use crate::error::{AuthRejection, ErrorInfo, ErrorKind, FfiError, Refusal, StorageFailure};

#[uniffi::export]
impl FfiError {
    /// This error as the value that records carry: its kind and its reason.
    pub fn info(&self) -> ErrorInfo {
        self.into()
    }
}

#[uniffi::export]
impl ErrorInfo {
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
            ErrorKind::InvalidUrl => reasoned("add_server.invalid_url", "mobile.error.invalid_url"),
            ErrorKind::Network => key("errors.network"),
            ErrorKind::Timeout => key("errors.timeout"),
            ErrorKind::Certificate { host: Some(host) } => {
                key("errors.certificate").text("host", host)
            }
            ErrorKind::Certificate { host: None } => key("mobile.error.certificate"),
            ErrorKind::Tls => reasoned("errors.tls", "mobile.error.tls"),
            ErrorKind::NotRocketChat => key("errors.not_rocketchat"),
            ErrorKind::ServerExists { .. } => key("add_server.duplicate"),
            ErrorKind::RateLimited { retry_after_ms } => rate_limited(*retry_after_ms),
            ErrorKind::Unauthorized { rejection } => key(match rejection {
                AuthRejection::InvalidCredentials => "errors.unauthorized",
                AuthRejection::LoginBlocked => "errors.login_blocked",
                AuthRejection::TwoFactorAttemptsExceeded => "mobile.error.two_factor_attempts",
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
            | ErrorKind::MessageTooLong { .. } => key("app.error"),
        }
    }

    /// Whether the user needs to hear about this error at all: a cancel is
    /// their own doing.
    pub fn worth_telling(&self) -> bool {
        self.kind != ErrorKind::Cancelled
    }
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
        Refusal::EditPlaintextRefused => "e2e.edit_plaintext_refused",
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
        Refusal::Other => "mobile.refusal.other",
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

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
        all!(AuthRejection: InvalidCredentials, LoginBlocked, TwoFactorAttemptsExceeded, Other)
    }

    fn failures() -> impl IntoIterator<Item = StorageFailure> {
        all!(StorageFailure: Full, Denied, Other)
    }

    fn refusals() -> impl IntoIterator<Item = Refusal> {
        all!(Refusal: NotAllowed, MessageLocked, RoomNotWritable, CommandNotSent, MessageGone,
            NotSent, Encrypted, UnknownEmoji, FileTooLarge, UploadsOff, FileEmpty,
            FileTypeNotAllowed, TooManyUploads, ThreadsOff, NameTaken, NameInvalid,
            WrongJoinCode, UnknownUser, LastOwner, UnknownCommand, AppCommand, NotInRoom,
            NoChange, PasswordRejected, SecondFactorRequired, EncryptionNotWaiting,
            EncryptionPassphraseWrong, EncryptedTooLarge, EditUnreadable, EditUnavailable,
            EditPlaintextRefused, EncryptionPassphraseWeak, EncryptionRoomNoKey,
            FileHashMismatch, FileKeyMissing, ImageTooLarge, FilesMustBeEncrypted,
            CallsNoProvider, CallsNotEnabled, CallOver, CallLinkRefused, Other)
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
        assert!(!keys.contains(&"app.error".to_owned()));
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
            LocalizedText::new("app.error")
        );
    }

    #[test]
    fn a_blank_reason_is_none() {
        use ErrorKind as K;
        for (kind, with, without) in [
            (
                K::InvalidUrl,
                "add_server.invalid_url",
                "mobile.error.invalid_url",
            ),
            (K::Tls, "errors.tls", "mobile.error.tls"),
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
