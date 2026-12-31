import RustketCore
import XCTest

@testable import RustketKit

/// The sentences come from the core's table, which has its own tests: here that they arrive.
final class SentencesTests: XCTestCase {
    /// One error of each kind.
    private let errors: [(FfiError, String)] = [
        (.Internal(reason: "r"), "mobile.error.internal"),
        (.InvalidArgument(reason: "r"), "mobile.error.internal"),
        (.Unsupported(reason: "r"), "mobile.error.internal"),
        (.NotInitialized(reason: "r"), "mobile.error.not_initialized"),
        (.InvalidUrl(reason: "r"), "mobile.error.invalid_url_reason"),
        (.InvalidUrl(reason: " "), "mobile.error.invalid_url"),
        (.Network(reason: "r"), "errors.network"),
        (.Timeout, "errors.timeout"),
        (.Certificate(host: "h"), "errors.certificate"),
        (.Certificate(host: nil), "mobile.error.certificate"),
        (.Tls(reason: "r"), "mobile.error.tls_reason"),
        (.NotRocketChat, "errors.not_rocketchat"),
        (.RateLimited(retryAfterMs: nil), "errors.rate_limited"),
        (.RateLimited(retryAfterMs: 119_000), "mobile.error.rate_limited_seconds"),
        (.RateLimited(retryAfterMs: 120_000), "mobile.error.rate_limited_minutes"),
        (.Unauthorized(rejection: .invalidCredentials), "errors.unauthorized"),
        (.Unauthorized(rejection: .loginBlocked), "errors.login_blocked"),
        (.Unauthorized(rejection: .signInsRefused), "errors.sign_ins_refused"),
        (.Unauthorized(rejection: .twoFactorAttemptsExceeded), "mobile.error.two_factor_attempts"),
        (.Unauthorized(rejection: .other), "mobile.error.unauthorized_other"),
        (.TwoFactorInvalid, "errors.two_factor_invalid"),
        (.Server(reason: "r"), "mobile.error.server"),
        (.NoLoginInProgress, "mobile.error.no_login"),
        (.NotSignedIn, "mobile.error.not_signed_in"),
        (.NotConnected, "mobile.error.not_connected"),
        (.UnknownServer, "mobile.error.unknown_server"),
        (.UnknownRoom, "mobile.error.internal"),
        (.ServerExists(serverId: "s"), "add_server.duplicate"),
        (.EncryptionRequired, "mobile.error.internal"),
        (.MessageTooLong(max: 5), "mobile.error.internal"),
        (.Cancelled, "mobile.error.cancelled"),
        (.AccountStopped, "mobile.error.account_stopped"),
        (.CleartextNotAllowed(reason: "r"), "mobile.add_server.https_only"),
        (.Refused(refusal: .notAllowed), "admin.not_allowed"),
        (.Refused(refusal: .messageIdRefused), "mobile.refusal.message_id_refused"),
        (.Storage(failure: .full), "room_timeline.dl_error_disk_full"),
    ]

    func testEveryKindHasItsSentenceInEveryLanguage() {
        for language in TextLanguage.allCases {
            // An unknown key or a missing argument is logged.
            let texts = Texts(directory: KitFiles.strings, language: language) {
                XCTFail("\(language.rawValue): \($0)")
            }
            for (error, key) in errors {
                let sentence = Sentences.text(error)
                XCTAssertEqual(sentence.key, key)
                XCTAssertEqual(Sentences.text(error.info()), sentence)
                XCTAssertNotEqual(texts.resolve(sentence), key)
            }
        }
    }

    func testTheServersReasonIsInTheSentence() {
        let texts = Texts(directory: KitFiles.strings, language: .en) { XCTFail($0) }
        XCTAssertTrue(texts.resolve(Sentences.text(FfiError.Server(reason: "50% %{x}"))).contains("50% %{x}"))
    }

    func testOnlyACancelIsNotTold() {
        for (error, _) in errors {
            let told = error != .Cancelled
            XCTAssertEqual(Sentences.worthTelling(error), told)
            XCTAssertEqual(Sentences.worthTelling(error.info()), told)
            XCTAssertEqual(Sentences.told(error), told ? Sentences.text(error) : nil)
        }
    }

    func testWhatIsNoErrorOfTheCoreIsTheGeneralSentence() {
        let general = L10n.mobile_error_internal
        XCTAssertEqual(Sentences.told(NoFfiError()), general)
        XCTAssertEqual(Sentences.afterSignOut(NoFfiError()), general)
    }

    /// Android's `ErrorText.afterLogout`.
    func testAfterASignOutThatThrew() {
        for (error, _) in errors {
            switch error {
            case .NotSignedIn, .AccountStopped, .Cancelled: XCTAssertNil(Sentences.afterSignOut(error))
            default: XCTAssertEqual(Sentences.afterSignOut(error), L10n.app_revoke_failed)
            }
        }
    }

    func testTheNameForTheLogHoldsNoValue() {
        let named: [(any Error, String)] = [
            (FfiError.Timeout, "timeout"),
            (FfiError.Server(reason: "secret 4711"), "server"),
            (FfiError.Certificate(host: "private.example.com"), "certificate"),
            (FfiError.Certificate(host: nil), "certificate"),
            (FfiError.ServerExists(serverId: "4711"), "serverExists"),
            (FfiError.Unauthorized(rejection: .loginBlocked), "unauthorized"),
            (FfiError.RateLimited(retryAfterMs: 5), "rateLimited"),
            (NoFfiError(), "NoFfiError"),
        ]
        for (error, name) in named {
            XCTAssertEqual(ErrorName.of(error), name)
        }
        for (error, _) in errors {
            XCTAssertNotNil(ErrorName.of(error).range(of: "^[a-zA-Z]{3,}$", options: .regularExpression))
        }
    }

    /// The server's reason is English there.
    func testAServersReasonIsNotShownInARoom() {
        XCTAssertEqual(Sentences.inRoom(FfiError.Server(reason: "r")), L10n.mobile_error_server_generic)
        XCTAssertEqual(Sentences.inRoom(FfiError.Tls(reason: "r")), L10n.mobile_error_tls)
        // The general ones speak of the sign-in.
        XCTAssertEqual(Sentences.inRoom(FfiError.NotConnected), L10n.mobile_invite_not_connected)
        XCTAssertEqual(Sentences.inRoom(FfiError.Unauthorized(rejection: .other)), L10n.mobile_refusal_other)
        XCTAssertEqual(Sentences.inRoom(FfiError.Timeout), Sentences.text(FfiError.Timeout))
        XCTAssertEqual(Sentences.inRoom(CancellationError()), L10n.mobile_error_internal)
    }

    func testAPhotoThatIsNotSentSaysWhyWhereThereIsAText() {
        XCTAssertEqual(Sentences.whyNotSent(.unreadable)?.key, "mobile.send_files.read_failed")
        for error in PlaceError.allCases where error != .unreadable { XCTAssertNil(Sentences.whyNotSent(error)) }
    }
}
