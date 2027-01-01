import RustketCore
import XCTest

@testable import RustketKit

/// The page for the encryption password, and what becomes of what was typed there.
@MainActor
final class UnlockModelTests: KeysTestCase {
    private func retyped(_ page: UnlockModel) { page.edit(Secret(Self.password)) }

    func testTheRightPasswordOpensTheKeys() async throws {
        let page = try opened()
        XCTAssertFalse(page.takesTap)
        page.unlock()
        XCTAssertFalse(a.calls.contains("unlock"))
        let (a, heard) = (a!, FakeLog())
        a.onUnlock { [weak a] in
            heard.write($0)
            a?.set(.ready)
        }
        retyped(page)
        XCTAssertTrue(page.takesTap)
        page.unlock()
        XCTAssertTrue(page.isBusy)
        page.unlock()
        page.edit(Secret("other"))
        try await answered()
        XCTAssertEqual(heard.lines, [Self.password])
        XCTAssertNil(app.keysPage)
        XCTAssertNil(keys.page)
        XCTAssertTrue(page.isEmpty)
        XCTAssertEqual(try said(), L10n.e2e_enabled_toast)
        XCTAssertNil(keys.banner)
    }

    func testAWrongPasswordIsTakenOutOfTheField() async throws {
        let page = try opened()
        XCTAssertNil(page.line)
        let gate = try await sent(page, Self.wrong)
        let empties = page.empties
        XCTAssertFalse(page.isEmpty, "it stays while it is checked")
        gate.open()
        try await answered()
        XCTAssertEqual(page.line?.text, L10n.e2e_wrong_password)
        XCTAssertEqual(page.line?.hint, L10n.mobile_e2e_lost_password_hint)
        XCTAssertTrue(page.isEmpty)
        XCTAssertEqual(page.empties, empties + 1)
        XCTAssertNotNil(app.keysPage)
        XCTAssertNil(app.messages.current)
        let number = page.line?.number
        let again = try await sent(page, Self.wrong)
        XCTAssertNil(page.line)
        again.open()
        try await answered()
        XCTAssertNotEqual(page.line?.number, number, "it is told anew")
        // Who comes back reads it at once.
        app.closeKeys()
        XCTAssertEqual(try opened().line?.text, L10n.e2e_wrong_password)
    }

    func testWhatIsTypedStaysWhenNothingWasChecked() async throws {
        let network = L10n.errors_network
        let ends: [(FfiError, LocalizedText, LocalizedText?)] = [
            (.NotConnected, L10n.mobile_admin_not_connected, nil),
            (.NotSignedIn, L10n.mobile_error_not_signed_in, nil),
            (.Network(reason: "x"), L10n.e2e_unlock_failed, network),
            (.Refused(refusal: .encryptionNotWaiting), L10n.e2e_unlock_failed, nil),
        ]
        for (error, text, why) in ends {
            let page = try opened()
            let gate = try await sent(page) { _ in throw error }
            gate.open()
            try await answered()
            XCTAssertEqual(page.line?.text, text)
            if let why { XCTAssertEqual(page.line?.why, why) }
            XCTAssertNil(page.line?.hint)
            XCTAssertFalse(page.isEmpty)
            XCTAssertTrue(page.takesTap)
            app.closeKeys()
        }
    }

    /// The session has stopped with the call, and the keys were opened before that.
    func testTheStateDecidesAndNotTheAnswer() async throws {
        let page = try opened()
        let gate = try await sent(page) {
            $0.set(.ready)
            throw FfiError.NotConnected
        }
        gate.open()
        try await answered()
        XCTAssertNil(app.keysPage)
        XCTAssertEqual(try said(), L10n.e2e_enabled_toast)
    }

    /// The administrator has switched it off in this moment: nothing is enabled.
    func testAnUnlockAfterWhichItIsOff() async throws {
        for state in [Encryption.off, .readOnly] {
            core(says: .passphraseNeeded(lastWrong: false))
            let gate = try await sent(try opened()) { $0.set(state) }
            gate.open()
            try await answered()
            XCTAssertNil(app.keysPage)
            XCTAssertNil(app.messages.current)
        }
    }

    func testTheReasonIsThereOnce() async throws {
        let page = try opened()
        let gate = try await sent(page) {
            $0.set(.failed(failure: .network, retrying: false))
            throw FfiError.NotConnected
        }
        gate.open()
        try await answered()
        XCTAssertEqual(page.line?.why, L10n.errors_network)
        XCTAssertEqual(page.waits, L10n.e2e_banner_error)
        XCTAssertNil(page.whyWaits)
        core(says: .failed(failure: .storage, retrying: false))
        XCTAssertEqual(page.whyWaits, L10n.e2e_err_secret)
    }

    func testAnAnswerThatDoesNotTellWaitsForTheState() async throws {
        for (state, isOpen) in [(Encryption.ready, true), (.passphraseNeeded(lastWrong: false), false)] {
            core(says: .passphraseNeeded(lastWrong: false))
            let page = try opened()
            let gate = try await sent(page) {
                $0.set(.loading)
                throw FfiError.NotConnected
            }
            gate.open()
            try await waitUntil("in doubt") { clock.waits.contains(EncryptionModel.doubt) }
            XCTAssertTrue(page.isBusy)
            XCTAssertNil(page.line)
            core(says: state)
            XCTAssertFalse(keys.isUnlocking)
            XCTAssertEqual(app.keysPage == nil, isOpen)
            if isOpen {
                XCTAssertEqual(try said(), L10n.e2e_enabled_toast)
            } else {
                XCTAssertEqual(page.line?.text, L10n.mobile_admin_not_connected)
                XCTAssertFalse(page.isEmpty)
            }
            app.closeKeys()
        }
    }

    func testTheDoubtHasAnEnd() async throws {
        let page = try opened()
        let gate = try await sent(page) {
            $0.set(.loading)
            throw FfiError.NotConnected
        }
        gate.open()
        try await waitUntil("in doubt") { clock.waits.contains(EncryptionModel.doubt) }
        clock.advance(by: EncryptionModel.doubt)
        try await answered()
        XCTAssertEqual(page.line?.text, L10n.mobile_admin_not_connected)
        XCTAssertFalse(page.isEmpty)
        // It had opened them after all.
        core(says: .ready)
        XCTAssertNil(app.keysPage)
        XCTAssertEqual(try said(), L10n.e2e_enabled_toast)
    }

    func testAnAnswerAfterThePageHasGoneIsAMessage() async throws {
        let ends: [(@Sendable (FakeAccount) throws -> Void, LocalizedText?)] = [
            (Self.wrong, L10n.e2e_wrong_password),
            ({ _ in throw FfiError.NotConnected }, L10n.mobile_admin_not_connected),
            ({ _ in throw FfiError.Timeout }, L10n.e2e_unlock_failed),
            ({ _ in throw FfiError.NotSignedIn }, nil),
            ({ $0.set(.ready) }, L10n.e2e_enabled_toast),
        ]
        for (answer, text) in ends {
            let page = try opened()
            let gate = try await sent(page, answer)
            app.closeKeys(page.number)
            XCTAssertNil(app.keysPage)
            XCTAssertTrue(page.isEmpty)
            gate.open()
            try await answered()
            XCTAssertEqual(app.messages.current?.text, text)
            if text != nil { _ = try said() }
            XCTAssertNil(page.line)
        }
    }

    /// A page that is opened while the password of the one before is checked waits with it.
    func testThePageAfterItGetsTheAnswer() async throws {
        let first = try opened()
        let gate = try await sent(first, Self.wrong)
        app.closeKeys()
        let page = try opened()
        XCTAssertNotEqual(page.number, first.number)
        XCTAssertTrue(page.isBusy)
        page.edit(Secret("other"))
        XCTAssertTrue(page.isEmpty)
        gate.open()
        try await answered()
        XCTAssertEqual(page.line?.text, L10n.e2e_wrong_password)
        XCTAssertNil(app.messages.current)
        // The first one closes late.
        app.closeKeys(first.number)
        XCTAssertNotNil(app.keysPage)
    }

    func testADragTakesNothingThatWasTyped() async throws {
        let page = try opened()
        XCTAssertTrue(page.mayGo)
        page.edit(Secret(" "))
        XCTAssertFalse(page.mayGo)
        let gate = try await sent(page) { _ in throw FfiError.NotConnected }
        XCTAssertTrue(page.mayGo, "it is checked without the page too")
        gate.open()
        try await answered()
        XCTAssertFalse(page.mayGo)
        page.edit(Secret())
        XCTAssertTrue(page.mayGo)
        app.closeKeys()
        XCTAssertTrue(page.mayGo)
    }

    func testTheBackgroundTakesWhatWasTyped() async throws {
        let page = try opened()
        app.scene(.background)
        XCTAssertFalse(page.isCleared, "nothing was typed")
        app.scene(.active)
        retyped(page)
        app.scene(.inactive)
        XCTAssertFalse(page.isEmpty)
        app.scene(.background)
        XCTAssertTrue(page.isEmpty)
        XCTAssertTrue(page.isCleared)
        app.scene(.active)
        XCTAssertNotNil(app.keysPage, "the password may be in another app")
        retyped(page)
        XCTAssertFalse(page.isCleared)
    }

    func testTheEndOfTheSessionTakesPageAndAnswer() async throws {
        let page = try opened()
        let gate = try await sent(page) { _ in throw FfiError.NotSignedIn }
        a.move(to: .signedOut(reason: nil))
        account.readState()
        XCTAssertNil(app.keysPage)
        XCTAssertTrue(page.isEmpty)
        XCTAssertFalse(keys.isUnlocking)
        gate.open()
        try await quietWindow(0.05)
        XCTAssertNil(app.messages.current)
    }

    /// Somebody has signed in again meanwhile: the answer is not theirs.
    func testAnAnswerForWhoeverWasSignedInBefore() async throws {
        let gate = try await sent(try opened()) { _ in throw FfiError.NotConnected }
        a.move(to: .signedOut(reason: nil))
        account.readState()
        a.move(to: .signedIn)
        core(says: .passphraseNeeded(lastWrong: false))
        let next = try await sent(try opened()) { _ in }
        gate.open()
        try await quietWindow(0.05)
        XCTAssertTrue(keys.isUnlocking, "ended by another answer")
        XCTAssertNil(page?.line)
        XCTAssertNil(app.messages.current)
        core(says: .ready)
        next.open()
        try await answered()
        XCTAssertEqual(app.messages.current?.text, L10n.e2e_enabled_toast)
    }

    func testAFailureOfTheKeysKeepsThePage() async throws {
        let page = try opened()
        retyped(page)
        core(says: .failed(failure: .server, retrying: false))
        XCTAssertNotNil(app.keysPage)
        XCTAssertFalse(page.takesTap)
        XCTAssertEqual(page.waits, L10n.e2e_banner_error)
        XCTAssertEqual(page.whyWaits, L10n.mobile_error_server_generic)
        core(says: .passphraseNeeded(lastWrong: false))
        XCTAssertNil(page.waits)
        XCTAssertTrue(page.takesTap)
    }

    func testTheButtonNamesALongLoad() async throws {
        let page = try opened()
        retyped(page)
        core(says: .loading)
        XCTAssertNil(page.waits)
        page.unlock()
        XCTAssertFalse(page.isBusy, "it rests")
        try await waitUntil("counted") { clock.waits.contains(EncryptionModel.quiet) }
        clock.advance(by: EncryptionModel.quiet)
        try await waitUntil("named") { page.waits == L10n.e2e_account_state_loading }
        XCTAssertFalse(page.takesTap)
        XCTAssertFalse(page.isEmpty)
    }

    /// Every type that has the password or comes near it.
    func testNothingPrintsThePassword() async throws {
        let page = try opened()
        retyped(page)
        let secret = Secret(Self.password)
        let end = UnlockEnd.of(FfiError.Refused(refusal: .encryptionPassphraseWrong), .ready)
        let all: [Any] = [secret, [secret], Optional(secret) as Any, page, keys, account, app!, end as Any]
        for one in all + [KeysPage.unlock(server: "x")] {
            var dumped = ""
            dump(one, to: &dumped)
            for text in [String(describing: one), String(reflecting: one), "\(one)", dumped] {
                XCTAssertFalse(text.contains("walnut"))
                XCTAssertFalse(text.contains("cedar"))
            }
        }
        XCTAssertFalse(secret as Any is any Encodable)
        XCTAssertFalse(secret as Any is any Equatable)
        for error in [FfiError.Network(reason: "x"), .Timeout, .Refused(refusal: .encryptionPassphraseWrong)] {
            let gate = try await sent(page) { _ in throw error }
            gate.open()
            try await answered()
            for text in [page.line?.text, page.line?.why].compactMap({ $0 }) {
                XCTAssertFalse(Texts.english.resolve(text).contains("walnut"))
            }
        }
        XCTAssertEqual(log.lines.count, 3)
    }
}
