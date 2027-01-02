import RustketCore
import XCTest

@testable import RustketKit

final class SendFailureTests: XCTestCase {
    private func info(_ kind: ErrorKind) -> ErrorInfo { ErrorInfo(kind: kind, reason: "their-own-words") }

    func testWhyAMessageWasNotSent() throws {
        for one in try ComposerTable.read().failure {
            let text = SendFailure.text(
                info(one.kind), send: one.send, quoting: one.quoting, notLoaded: one.notLoaded)
            XCTAssertEqual(text.key, one.key, one.name)
            assertResolvable([text])
        }
    }

    /// As Android's `theFailuresHoldEveryWord`.
    func testTheTableHoldsEveryWord() throws {
        let cases = try ComposerTable.read().failure
        let held = cases.map(\.kind)
        for (word, kind) in FailureCase.kinds { XCTAssertTrue(held.contains(kind), word) }
        for kind in [ErrorKind.encryptionRequired, .refused(refusal: .roomNotWritable)] {
            let sends = cases.filter { $0.kind == kind }.map(\.send)
            XCTAssertTrue(sends.contains(nil))
            for send in ComposerLineTests.sends { XCTAssertTrue(sends.contains(send), "\(send)") }
        }
    }

    /// Here the two apps differ.
    func testWhatTheTableLeavesOut() {
        for kind in [ErrorKind.notConnected, .notSignedIn] {
            XCTAssertEqual(SendFailure.text(info(kind), send: .allowed), L10n.mobile_composer_not_connected)
        }
        XCTAssertEqual(SendFailure.text(info(.unknownRoom), send: .allowed), L10n.room_timeline_not_sent)
        XCTAssertEqual(SendFailure.text(info(.unknownRoom), send: .allowed, isGone: true), L10n.mobile_room_closed_gone)
        // It would promise what the app cannot do to name the quotes.
        XCTAssertEqual(
            SendFailure.text(info(.refused(refusal: .commandNotSent)), send: .allowed, quoting: true),
            L10n.mobile_refusal_command_not_sent)
        // Never "Wrong username or password".
        XCTAssertEqual(
            SendFailure.text(info(.unauthorized(rejection: .invalidCredentials)), send: .allowed),
            L10n.mobile_error_unauthorized_other)
        XCTAssertEqual(SendFailure.text(CancellationError(), send: .allowed), L10n.mobile_error_internal)
    }

    func testAServerThatWasNotThereIsToldAsItWas() {
        let error = ErrorInfo(kind: .server, reason: "the server failed (HTTP 502)")
        XCTAssertEqual(SendFailure.text(error, send: .allowed), L10n.errors_send_unavailable(status: "502"))
        XCTAssertEqual(Sentences.inRoom(error), L10n.mobile_error_server_generic)
    }

    func testAFailedRowNeverSaysNotSentWhenItMayBe() {
        for kind in FailureCase.kinds.values {
            let maybe = SendFailure.lines(info(kind), maybeSent: true, send: .allowed, sending: .encrypted)
            XCTAssertEqual([maybe.text, maybe.why], [L10n.mobile_room_maybe_sent, L10n.mobile_room_maybe_sent_why])
        }
        for kind in Array(FailureCase.kinds.values) + [.unknownRoom, .notConnected] {
            let lines = SendFailure.lines(info(kind), maybeSent: false, send: .allowed, sending: .encrypted)
            XCTAssertEqual(lines.text, L10n.room_timeline_not_sent)
            XCTAssertNotEqual(lines.why, lines.text)
        }
    }

    func testAMessageThatEndsWithTheAppSaysSoAlsoWhereNobodyCanWrite() {
        let closed = ComposerLine.closed(L10n.mobile_refusal_room_not_writable)
        XCTAssertEqual(SendFailure.lines(.roomKey, line: closed, sending: .agreed, isLost: false).why, closed.why)
        for line in [closed, .field] {
            XCTAssertEqual(
                SendFailure.lines(.roomKey, line: line, sending: .agreed, isLost: true).why,
                L10n.mobile_composer_kept_until_closed)
        }
    }

    /// "Send now" sends such a row unencrypted: only under a yes of the person's.
    func testWhatWaitsForTheRoomsKeyIsOfferedOnlyAfterAYes() {
        for line in [ComposerLine.field, .held, .question(.roomOff), .unknown] {
            for sending in [SendEncryption.off, .encrypted, .agreed, .notEncrypted] {
                let isOffered = line == .field && sending == .agreed
                let name = "\(line == .field), \(sending)"
                XCTAssertEqual(SendFailure.takesNow(.roomKey, line: line, sending: sending), isOffered, name)
                XCTAssertEqual(
                    SendFailure.lines(.roomKey, line: line, sending: sending, isLost: false).text,
                    isOffered ? L10n.cache_waiting_key_plain : L10n.cache_waiting_key, name)
                XCTAssertFalse(SendFailure.takesNow(.encryption, line: line, sending: sending), name)
                XCTAssertEqual(
                    SendFailure.lines(.encryption, line: line, sending: sending, isLost: false).text,
                    L10n.cache_waiting_key)
            }
        }
    }

    /// As Android's `TimelineText.failed`.
    func testAMessageThatWasWrittenToGoOutEncryptedSaysSo() {
        let required = info(.encryptionRequired)
        let sends: [(SendAvailability, SendEncryption, Bool)] = [
            (.allowed, .encrypted, false), (.allowed, .agreed, true), (.allowed, .off, true),
            (.askUnencrypted(why: .roomOff, keyLocked: false), .off, true),
            (.encryptionRequired(block: .keysLoading), .off, false), (.encryptionRequired(block: .locked), .off, false),
            (.muted, .off, false),
        ]
        for (send, sending, isSealed) in sends {
            XCTAssertEqual(SendFailure.isSealed(required, send: send, sending: sending), isSealed, "\(send)")
            XCTAssertFalse(SendFailure.isSealed(info(.network), send: send, sending: sending))
            for maybe in [false, true] {
                let lines = SendFailure.lines(required, maybeSent: maybe, send: send, sending: sending)
                XCTAssertEqual(lines.why == L10n.mobile_e2e_only_encrypted, isSealed, "\(send)")
                XCTAssertEqual(lines.text, maybe ? L10n.mobile_room_maybe_sent : L10n.room_timeline_not_sent)
            }
        }
        assertResolvable([L10n.mobile_e2e_only_encrypted, L10n.cache_waiting_key_plain])
    }

    func testOnlyARefusalOfTheCoreIsCertain() {
        let certain: [FfiError] = [
            .UnknownRoom, .NotSignedIn, .NotConnected, .InvalidArgument(reason: ""), .EncryptionRequired,
            .MessageTooLong(max: 1), .Refused(refusal: .roomNotWritable), .Refused(refusal: .commandNotSent),
        ]
        for error in certain { XCTAssertTrue(SendFailure.isCertain(error), ErrorName.of(error)) }
        let unsure: [any Error] = [
            FfiError.Internal(reason: ""), FfiError.AccountStopped, FfiError.Network(reason: ""), FfiError.Timeout,
            FfiError.Server(reason: ""), CancellationError(),
        ]
        for error in unsure { XCTAssertFalse(SendFailure.isCertain(error), ErrorName.of(error)) }
    }
}
