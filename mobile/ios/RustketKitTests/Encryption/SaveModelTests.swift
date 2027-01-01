import RustketCore
import XCTest

@testable import RustketKit

/// The page that shows the password which this phone made. No failure names it.
@MainActor
final class SaveModelTests: KeysTestCase {
    private static let words = "maple cabin"

    override func setUp() async throws {
        try await super.setUp()
        core(says: .passphraseToSave)
    }

    override func tearDown() async throws {
        for line in log.lines { XCTAssertFalse(line.contains("maple"), "the log") }
        try await super.tearDown()
    }

    private var asked: Int { a.calls.count { $0 == "words" } }
    private var saves: Int { a.calls.count { $0 == "saved" } }

    /// Opened, and before the person's eyes.
    private func opens(line: UInt = #line) throws -> SaveModel {
        app.openKeys(of: "a")
        let page = try XCTUnwrap(app.saving, line: line)
        page.seen(true)
        return page
    }

    private func isShown(_ page: SaveModel) -> Bool { page.secret?.reveal() == Self.words }

    private func shown(line: UInt = #line) async throws -> SaveModel {
        let page = try opens(line: line)
        try await waitUntil("the words, line \(line)") { isShown(page) }
        page.inSight()
        return page
    }

    /// "I saved my password" and yes; the answer comes when the gate opens.
    private func saved(_ page: SaveModel, _ error: FfiError? = nil) async throws -> Gate {
        let gate = Gate()
        let a = a!
        a.onSaved { [weak a] in
            await gate.pass()
            if let error { throw error }
            a?.set(.ready)
        }
        let before = saves
        page.saved()
        page.agree()
        XCTAssertTrue(page.isBusy)
        try await waitUntil("asked") { saves == before + 1 }
        return gate
    }

    // The words

    func testTheyAreThereOnlyBeforeThePersonsEyes() async throws {
        app.openKeys(of: "a")
        let page = try XCTUnwrap(app.saving)
        XCTAssertNil(app.unlocking)
        try await quietWindow(0.05)
        XCTAssertEqual(asked, 0, "before the page is there")
        page.seen(true)
        try await waitUntil("the words") { isShown(page) }
        page.seen(true)
        XCTAssertEqual(asked, 1)
        page.seen(false)
        XCTAssertNil(page.secret)
        page.seen(true)
        try await waitUntil("again") { isShown(page) }
        core(says: .loading)
        XCTAssertNil(page.secret)
        XCTAssertNotNil(app.saving)
        core(says: .passphraseToSave)
        try await waitUntil("loaded") { isShown(page) }
        app.scene(.background)
        XCTAssertNil(page.secret)
        app.scene(.active)
        try await waitUntil("back") { isShown(page) }
        XCTAssertEqual(asked, 4)
        app.closeKeys()
        XCTAssertNil(page.secret)
        page.seen(true)
        try await quietWindow(0.05)
        XCTAssertEqual(asked, 4, "after it was closed")
    }

    func testTenReturnsAskTenTimes() async throws {
        let page = try await shown()
        for number in 1...10 {
            page.seen(false)
            app.scene(.background)
            core(says: .loading)
            XCTAssertNil(page.secret)
            app.scene(.active)
            page.seen(true)
            XCTAssertNil(page.secret)
            core(says: .passphraseToSave)
            try await waitUntil("return \(number)") { isShown(page) }
            XCTAssertEqual(asked, number + 1)
        }
        XCTAssertTrue(app.saving === page)
        XCTAssertTrue(page.takesTap)
    }

    /// Each question before the last one is answered with other words, after the last one.
    func testALateAnswerIsThrownAway() async throws {
        let (late, next) = (Gate(), Gate())
        let numbers = FakeLog()
        a.onWords {
            numbers.write("x")
            let isFirst = numbers.lines.count == 1
            await (isFirst ? late : next).pass()
            return isFirst ? "maple old" : Self.words
        }
        let page = try opens()
        try await waitUntil("asked") { asked == 1 }
        page.seen(false)
        page.seen(true)
        try await waitUntil("asked again") { numbers.lines.count == 2 }
        late.open()
        try await quietWindow(0.1)
        XCTAssertNil(page.secret, "the late answer counts")
        next.open()
        try await waitUntil("the words") { isShown(page) }
        // Nor does one that comes while nobody looks, or after the page.
        for goes in [{ page.seen(false) }, { self.app.closeKeys() }] {
            let gate = Gate()
            a.onWords {
                await gate.pass()
                return Self.words
            }
            let before = asked
            page.seen(false)
            page.seen(true)
            try await waitUntil("asked") { asked == before + 1 }
            goes()
            gate.open()
            try await quietWindow(0.1)
            XCTAssertNil(page.secret)
        }
    }

    /// The state changed while the core was asked, and nobody has told yet.
    func testTheStateIsReadWithTheAnswer() async throws {
        let a = a!
        a.onWords { [weak a] in
            a?.set(.loading)
            return Self.words
        }
        let page = try opens()
        try await waitUntil("read") { keys.isResting }
        XCTAssertNil(page.secret)
        a.onWords(nil)
        core(says: .passphraseToSave)
        try await waitUntil("the words") { isShown(page) }
    }

    func testWordsThatCannotBeRead() async throws {
        let cases: [(FfiError?, LocalizedText)] = [
            (.NotConnected, L10n.mobile_admin_not_connected), (.Internal(reason: "maple"), L10n.mobile_error_internal),
            (nil, L10n.e2e_err_internal),
        ]
        var number = 0
        for (error, why) in cases {
            a.onWords {
                if let error { throw error }
                return ""
            }
            let page = try opens()
            try await waitUntil("told") { page.unread != nil }
            XCTAssertEqual(page.unread?.text, L10n.mobile_e2e_show_failed)
            XCTAssertEqual(page.unread?.why, why)
            XCTAssertNil(page.secret)
            XCTAssertFalse(page.takesTap)
            XCTAssertNil(page.copy())
            page.inSight()
            page.saved()
            XCTAssertFalse(page.isAsked)
            let first = page.unread?.number
            page.readAgain()
            XCTAssertNil(page.unread)
            try await waitUntil("told again") { page.unread != nil }
            XCTAssertNotEqual(page.unread?.number, first)
            a.onWords(nil)
            page.readAgain()
            try await waitUntil("the words") { isShown(page) }
            XCTAssertTrue(page.takesTap)
            // A return asks anew by itself.
            a.onWords { throw FfiError.NotConnected }
            page.seen(false)
            page.seen(true)
            try await waitUntil("told once more") { page.unread != nil }
            a.onWords(nil)
            page.seen(false)
            XCTAssertNil(page.unread)
            page.seen(true)
            try await waitUntil("the words after a return") { isShown(page) }
            app.closeKeys()
            number += 1
        }
        XCTAssertEqual(number, 3)
    }

    /// A return of a moment does not show, one that lasts does.
    func testTheButtonsRestOnlyWhenItLasts() async throws {
        let page = try await shown()
        XCTAssertNil(page.waits)
        core(says: .loading)
        XCTAssertTrue(page.takesTap)
        XCTAssertNil(page.copy())
        try await waitUntil("counted") { clock.waits.contains(SaveModel.quiet) }
        clock.advance(by: SaveModel.quiet)
        try await waitUntil("off") { !page.takesTap }
        XCTAssertEqual(page.waits, L10n.e2e_account_state_loading)
        core(says: .passphraseToSave)
        try await waitUntil("on") { page.takesTap }
        XCTAssertNil(page.waits)
    }

    // The clipboard and pictures

    func testACopyIsToldForAsLongAsItLasts() async throws {
        let page = try await shown()
        XCTAssertFalse(page.isCopied)
        XCTAssertEqual(page.copy()?.reveal() == Self.words, true)
        XCTAssertTrue(page.isCopied)
        try await waitUntil("counted") { clock.waits.contains(SaveModel.copyLasts) }
        clock.advance(by: SaveModel.copyLasts)
        try await waitUntil("not told any more") { !page.isCopied }
        _ = page.copy()
        XCTAssertEqual(page.copies, 2)
        page.seen(false)
        XCTAssertFalse(page.isCopied, "said after a return")
        XCTAssertNil(page.copy())
        XCTAssertEqual(page.copies, 2)
    }

    func testAPictureCountsOnlyWithTheWords() async throws {
        let page = try await shown()
        page.pictured()
        XCTAssertEqual(page.pictures, 1)
        page.seen(false)
        page.pictured()
        XCTAssertEqual(page.pictures, 1)
    }

    // "I saved my password"

    /// Recorded from the first moment, or below the screen.
    func testNobodySavesWhatWasNeverToBeSeen() async throws {
        let page = try opens()
        page.inSight()
        try await waitUntil("the words") { isShown(page) }
        func rests(_ what: String) {
            XCTAssertFalse(page.takesSaved, what)
            page.saved()
            XCTAssertFalse(page.isAsked, what)
        }
        XCTAssertTrue(page.takesTap)
        rests("not in sight yet")
        page.hides(true)
        page.inSight()
        page.hides(false)
        rests("they were hidden")
        page.inSight()
        XCTAssertTrue(page.takesSaved)
        page.saved()
        XCTAssertTrue(page.isAsked)
        page.hides(true)
        XCTAssertFalse(page.isAsked, "asked while they are hidden")
        rests("hidden again")
        page.hides(false)
        // Seen once, also after a return.
        page.seen(false)
        page.seen(true)
        try await waitUntil("back") { isShown(page) }
        XCTAssertTrue(page.takesSaved)
        app.closeKeys()
        // A copy does as well, also of what is hidden.
        let next = try opens()
        next.hides(true)
        try await waitUntil("the words again") { isShown(next) }
        XCTAssertNotNil(next.copy())
        XCTAssertFalse(next.takesSaved)
        next.hides(false)
        XCTAssertTrue(next.takesSaved)
        XCTAssertEqual(saves, 0)
    }

    func testAnAnswerIsOfItsOwnQuestion() async throws {
        let page = try await shown()
        page.saved()
        let first = try XCTUnwrap(page.asks)
        page.decline()
        page.saved()
        page.answer(first, yes: true)
        XCTAssertTrue(page.isAsked)
        XCTAssertFalse(page.isBusy)
        XCTAssertEqual(saves, 0)
    }

    func testItIsAskedOnceMoreAndSavedOnce() async throws {
        let page = try await shown()
        page.agree()
        XCTAssertFalse(page.isBusy, "a yes without a question")
        page.saved()
        XCTAssertTrue(page.isAsked)
        page.decline()
        XCTAssertFalse(page.isAsked)
        page.agree()
        XCTAssertEqual(saves, 0)
        let gate = try await saved(page)
        page.saved()
        page.agree()
        XCTAssertFalse(page.isAsked)
        XCTAssertNil(page.copy())
        XCTAssertFalse(page.takesTap)
        gate.open()
        try await waitUntil("closed") { app.keysPage == nil }
        XCTAssertEqual(saves, 1)
        XCTAssertNil(keys.saving)
        XCTAssertNil(page.secret)
        XCTAssertNil(keys.banner)
        XCTAssertEqual(try said(), L10n.e2e_enabled_toast)
        XCTAssertNil(app.messages.current)
    }

    func testAQuestionGoesWithTheWords() async throws {
        let page = try await shown()
        page.saved()
        core(says: .loading)
        XCTAssertFalse(page.isAsked)
        page.agree()
        XCTAssertFalse(page.isBusy)
        XCTAssertEqual(saves, 0)
    }

    func testLaterWaitsForTenSeconds() async throws {
        let page = try await shown()
        XCTAssertTrue(page.mayClose)
        let gate = try await saved(page)
        XCTAssertFalse(page.mayClose)
        try await waitUntil("counted") { clock.waits.contains(EncryptionModel.hold) }
        clock.advance(by: .seconds(9))
        try await quietWindow(0.05)
        XCTAssertFalse(page.mayClose)
        clock.advance(by: .seconds(1))
        try await waitUntil("it may go") { page.mayClose }
        XCTAssertTrue(page.isBusy)
        app.closeKeys()
        // Opened once more, it is still the same call.
        let again = try opens()
        XCTAssertTrue(again.isBusy)
        XCTAssertTrue(again.mayClose)
        try await quietWindow(0.05)
        XCTAssertEqual(asked, 1, "what goes just now is not asked for")
        gate.open()
        try await waitUntil("closed") { app.keysPage == nil }
        XCTAssertEqual(saves, 1)
        XCTAssertEqual(try said(), L10n.e2e_enabled_toast)
    }

    func testSavingThatFails() async throws {
        let page = try await shown()
        let gate = try await saved(page, .Internal(reason: "maple"))
        gate.open()
        try await waitUntil("told") { page.unsaved != nil }
        XCTAssertEqual(page.unsaved?.text, L10n.e2e_save_failed)
        XCTAssertEqual(page.unsaved?.why, L10n.mobile_error_internal)
        XCTAssertTrue(app.saving === page)
        XCTAssertTrue(isShown(page))
        XCTAssertTrue(page.mayClose)
        XCTAssertTrue(page.takesTap)
        XCTAssertNotNil(keys.banner)
        XCTAssertNil(app.messages.current)
        // "Retry" does not ask again.
        let a = a!
        a.onSaved(nil)
        page.saved()
        XCTAssertFalse(page.isAsked)
        XCTAssertNil(page.unsaved)
        XCTAssertTrue(page.isBusy)
        try await waitUntil("closed") { app.keysPage == nil }
        XCTAssertEqual(saves, 2)
    }

    func testAnAnswerAfterThePageIsAMessage() async throws {
        for (error, text) in [
            (FfiError.Internal(reason: "maple"), L10n.e2e_save_failed), (nil, L10n.e2e_enabled_toast),
        ] {
            let page = try await shown()
            let gate = try await saved(page, error)
            app.closeKeys()
            gate.open()
            try await waitUntil("answered") { !keys.isSaving }
            XCTAssertEqual(try said(), text)
            XCTAssertNil(app.keysPage)
        }
    }

    /// A return while the phone forgets them asks for nothing; that it has failed brings them back.
    func testTheWordsComeBackAfterAFailure() async throws {
        let page = try await shown()
        let gate = try await saved(page, .Internal(reason: "x"))
        page.seen(false)
        page.seen(true)
        XCTAssertNil(page.secret)
        gate.open()
        try await waitUntil("told") { page.unsaved != nil }
        try await waitUntil("the words") { isShown(page) }
    }

    /// The sign-in says it, or the row in "My account".
    func testWhatIsNotTold() async throws {
        for (error, state) in [
            (FfiError.NotSignedIn, Encryption.passphraseToSave), (.AccountStopped, .passphraseToSave), (nil, .off),
        ] {
            core(says: .passphraseToSave)
            let page = try await shown()
            let a = a!
            a.onSaved { [weak a] in
                a?.set(state)
                if let error { throw error }
            }
            page.saved()
            page.agree()
            try await waitUntil("answered") { !keys.isSaving }
            XCTAssertNil(page.unsaved)
            XCTAssertNil(app.messages.current)
            app.closeKeys()
        }
    }

    /// Done, and the keys are loaded at that moment.
    func testItIsDoneAlsoWhileTheKeysLoad() async throws {
        let page = try await shown()
        let gate = Gate()
        let a = a!
        a.onSaved { [weak a] in
            await gate.pass()
            a?.set(.loading)
        }
        page.saved()
        page.agree()
        gate.open()
        try await waitUntil("closed") { app.keysPage == nil }
        XCTAssertEqual(try said(), L10n.e2e_enabled_toast)
    }

    func testWhoeverIsSignedOutHearsNothing() async throws {
        let page = try await shown()
        let gate = try await saved(page, .Internal(reason: "x"))
        a.move(to: .signedOut(reason: nil))
        account.readState()
        XCTAssertNil(app.keysPage)
        XCTAssertFalse(keys.isSaving)
        XCTAssertFalse(keys.holdsPage)
        // Signed in again, and another password waits: the answer is of the last session.
        a.set(Records.state(20, phase: .signedIn, connection: .online, user: "alice"))
        core(says: .passphraseToSave)
        gate.open()
        try await quietWindow(0.1)
        XCTAssertNil(app.messages.current)
        XCTAssertNotNil(keys.banner)
    }

    // Its place

    func testEachOtherStateClosesIt() async throws {
        for state in [
            Encryption.off, .readOnly, .ready, .passphraseNeeded(lastWrong: false),
            .failed(failure: .network, retrying: false),
        ] {
            core(says: .passphraseToSave)
            let page = try await shown()
            core(says: state)
            XCTAssertNil(app.keysPage)
            XCTAssertNil(page.secret)
            XCTAssertNil(app.messages.current)
        }
    }

    /// Only this phone has the password.
    func testNothingTakesTheBannerAway() async throws {
        XCTAssertEqual(keys.banner?.opens, .save)
        XCTAssertEqual(keys.banner?.hasLater, false)
        keys.later()
        let page = try await shown()
        app.closeKeys(page.number)
        XCTAssertEqual(keys.banner, EncryptionRules.banner(.passphraseToSave, laterTapped: false, ourRetry: false))
        XCTAssertEqual(keys.row, keys.banner)
    }

    func testEachPageHasItsOwnNumber() async throws {
        let first = try await shown()
        XCTAssertNil(keys.openSaving(), "a second one over it")
        XCTAssertTrue(app.saving === first)
        app.closeKeys(first.number)
        XCTAssertNil(app.keysPage)
        let second = try await shown()
        XCTAssertNotEqual(first.number, second.number)
        app.closeKeys(first.number)
        XCTAssertTrue(app.saving === second)
        XCTAssertEqual(app.keysNumber, second.number)
    }

    // What is printed

    func testThePasswordIsNotPrinted() async throws {
        let page = try await shown()
        _ = page.copy()
        var printed = ""
        for value in [page, keys, app!, app.keysPage as Any, page.secret as Any] as [Any] {
            printed += "\(value)" + String(reflecting: value)
            dump(value, to: &printed)
        }
        XCTAssertFalse(printed.contains("maple"), "printed")
    }
}
