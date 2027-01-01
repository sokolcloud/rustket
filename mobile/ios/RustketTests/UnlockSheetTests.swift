import RustketCore
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The page for the encryption password on screen, opened from the banner over the rooms.
final class UnlockSheetTests: KeysPageTestCase {
    private func opened() async throws -> (model: UnlockModel, field: SecretField) {
        try await start()
        try await tap("rooms.keys.act")
        return try await unlockPage()
    }

    /// The answer comes when the gate opens.
    private func answers(_ answer: @escaping @Sendable (FakeAccount) throws -> Void) -> Gate {
        let gate = gate()
        stage.account.onUnlock { [weak account = stage.account] _ in
            await gate.pass()
            if let account { try answer(account) }
        }
        return gate
    }

    func testARightPasswordClosesIt() async throws {
        let (model, field) = try await opened()
        XCTAssertFalse(isOn("unlock.send"))
        // The whole box, so that a long finger at its edge brings "Paste" too.
        XCTAssertGreaterThanOrEqual(field.bounds.height, 48)
        XCTAssertGreaterThanOrEqual(field.bounds.width, field.window.map { $0.bounds.width - 41 } ?? .infinity)
        let gate = answers { $0.set(.ready) }
        field.insertText(Self.password)
        try await press("unlock.send")
        try await waitUntil("it says what it does") {
            self.element("unlock.send")?.label == Texts.english.resolve(L10n.mobile_e2e_checking_password)
        }
        XCTAssertEqual(field.text?.count, Self.password.count)
        gate.open()
        try await waitUntil("empty before the page has gone") { field.text?.isEmpty == true }
        try await nothing("done")
        XCTAssertTrue(model.isEmpty)
        try await waitUntil("no banner") { self.there("rooms.keys") == nil }
        XCTAssertEqual(stage.app.messages.current?.text, L10n.e2e_enabled_toast)
    }

    func testAWrongOneIsToldAndTakenOut() async throws {
        let (model, field) = try await opened()
        for _ in 0..<2 {
            spoken = []
            let gate = answers { account in
                account.set(.passphraseNeeded(lastWrong: true))
                throw FfiError.Refused(refusal: .encryptionPassphraseWrong)
            }
            field.insertText(Self.password)
            try await press("unlock.show")
            try await waitUntil("the words") { self.element("unlock.words")?.label == Self.password }
            try await press("unlock.send")
            gate.open()
            try await waitUntil("told") { !self.spoken.isEmpty }
            let words = [L10n.e2e_wrong_password, L10n.mobile_e2e_lost_password_hint].map(Texts.english.resolve)
            XCTAssertEqual(spoken, [words.joined(separator: " ")])
            try await waitUntil("an empty field") { field.text?.isEmpty == true }
            XCTAssertTrue(model.isEmpty)
            XCTAssertFalse(isShown())
            XCTAssertTrue(isInSight("unlock.said"))
            XCTAssertTrue(isThere("unlock.sheet"))
            // The next one is typed unseen.
            field.insertText("x")
            try await waitUntil("typed") { !model.isEmpty }
            try await quiet()
            XCTAssertNil(element("unlock.words"), "shown without a tap")
            field.deleteBackward()
            try await waitUntil("empty again") { model.isEmpty }
        }
    }

    /// At the largest text the sentence would come below the page's lower edge.
    func testWhatWentWrongComesIntoSight() async throws {
        try await start(.accessibilityExtraExtraExtraLarge, .ru)
        stage.app.openKeys(of: "a")
        let (model, field) = try await unlockPage()
        let gate = answers { account in
            account.set(.passphraseNeeded(lastWrong: true))
            throw FfiError.Refused(refusal: .encryptionPassphraseWrong)
        }
        field.insertText(Self.password)
        try await waitUntil("typed") { !model.isEmpty }
        model.unlock()
        gate.open()
        try await waitUntil("in sight") { self.isInSight("unlock.said") }
    }

    /// Time for something that must not come.
    private func quiet() async throws { try await Task.sleep(for: .milliseconds(300)) }

    func testLaterTakesItAwayWithWhatWasTyped() async throws {
        let (model, field) = try await opened()
        field.insertText(Self.password)
        try await waitUntil("typed") { !model.isEmpty }
        try await press("unlock.later")
        try await nothing("later")
        XCTAssertNil(stage.app.keysPage)
        XCTAssertTrue(model.isEmpty)
        XCTAssertEqual(field.text, "")
        XCTAssertNotNil(there("rooms.keys"), "the banner has its own")
        // And VoiceOver's gesture.
        try await tap("rooms.keys.act")
        _ = try await unlockPage()
        XCTAssertTrue(sheet?.accessibilityPerformEscape() ?? false)
        try await nothing("the gesture")
        XCTAssertNil(stage.app.keysPage)
    }

    /// As it also puts the keyboard away.
    private func dragDown() async throws {
        let places = stride(from: 130, through: 610, by: 30).map { CGPoint(x: 200, y: $0) }
        try await TestFinger.drag(places, in: stage.window)
    }

    func testNoDragTakesWhatWasTypedAway() async throws {
        let (model, field) = try await opened()
        // A space counts: it may be one of the password's.
        for text in [Self.password, " "] {
            field.insertText(text)
            try await waitUntil("typed") { !model.isEmpty }
            try await dragDown()
            // Only bounds the time in which the page may not go.
            try await Task.sleep(for: .milliseconds(900))
            XCTAssertTrue(isThere("unlock.sheet") && stage.app.unlocking === model)
            XCTAssertTrue(field.text == text, "another text")
            while !model.isEmpty { field.deleteBackward() }
        }
        try await dragDown()
        try await nothing("drawn down empty")
        XCTAssertNil(stage.app.keysPage)
    }

    /// What was sent goes on without the page, and a message tells how it went.
    func testADragTakesItAwayDuringACheck() async throws {
        let (model, field) = try await opened()
        let gate = answers { $0.set(.ready) }
        field.insertText(Self.password)
        try await press("unlock.send")
        try await waitUntil("asked") { model.isBusy }
        try await dragDown()
        try await nothing("drawn down")
        gate.open()
        try await waitUntil("told") { self.stage.app.messages.current?.text == L10n.e2e_enabled_toast }
    }

    /// The keyboard goes, and a tap brings it back before the answer.
    func testATapIntoItDuringACheckKeepsWhatWasTyped() async throws {
        let (model, field) = try await opened()
        let gate = answers { _ in throw FfiError.NotConnected }
        field.insertText(Self.password)
        try await press("unlock.send")
        try await waitUntil("it takes nothing") { field.isResting }
        field.resignFirstResponder()
        field.takeFocus()
        XCTAssertTrue(field.isFirstResponder)
        XCTAssertTrue(field.text == Self.password, "another text")
        gate.open()
        try await waitUntil("it takes text again") { !field.isResting }
        XCTAssertTrue(field.text == Self.password && model.secret.reveal() == Self.password, "another text at the end")
    }

    func testWhatIsBelowMakesNoSecondPage() async throws {
        let (first, _) = try await opened()
        stage.app.closeKeys()
        stage.app.openKeys(of: "a")
        try await waitUntil("the next one") {
            self.stage.app.unlocking.map { $0.number != first.number } == true && self.isThere("unlock.sheet")
                && self.over.count == 1
        }
        core(says: .off)
        try await nothing("off")
    }

    func testTheBackgroundEmptiesTheField() async throws {
        let (_, field) = try await opened()
        field.insertText(Self.password)
        try await waitUntil("typed") { self.isOn("unlock.send") }
        stage.app.scene(.background)
        try await waitUntil("empty") { field.text?.isEmpty == true }
        stage.app.scene(.active)
        try await waitUntil("it says so") { self.element("unlock.cleared") != nil }
        XCTAssertTrue(isThere("unlock.sheet"))
    }

    // The words

    private func leaves(_ scene: Any?) {
        NotificationCenter.default.post(name: UIScene.willDeactivateNotification, object: scene)
    }

    func testTheWordsGoWithTheScene() async throws {
        let (_, field) = try await opened()
        field.insertText(Self.password)
        XCTAssertFalse(isShown())
        XCTAssertNil(element("unlock.words"))
        try await press("unlock.show")
        try await waitUntil("the words") { self.element("unlock.words")?.label == Self.password }
        field.insertText(" fir")
        try await waitUntil("as they are typed") { self.element("unlock.words")?.label == Self.password + " fir" }
        XCTAssertTrue(field.isSecureTextEntry)
        // Another window's scene.
        leaves(nil)
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertNotNil(element("unlock.words"))
        leaves(stage.window.windowScene)
        // Within a frame or two: then the system takes its picture.
        try await Task.sleep(for: .milliseconds(34))
        XCTAssertNil(element("unlock.words"))
        XCTAssertFalse(isShown())
        NotificationCenter.default.post(name: UIScene.didActivateNotification, object: stage.window.windowScene)
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertNil(element("unlock.words"), "they came back by themselves")
        XCTAssertFalse(field.text?.isEmpty ?? true)
        try await press("unlock.show")
        try await waitUntil("another tap") { self.element("unlock.words") != nil }
    }

    func testNothingIsShownInARecording() async throws {
        let (_, field) = try await opened()
        field.insertText(Self.password)
        try await press("unlock.show")
        try await waitUntil("the words") { self.element("unlock.words") != nil }
        let scene = try XCTUnwrap(stage.window.windowScene)
        scene.traitOverrides.sceneCaptureState = .active
        defer { scene.traitOverrides.remove(UITraitSceneCaptureState.self) }
        try await waitUntil("hidden") { self.element("unlock.words") == nil }
        XCTAssertEqual(
            element("unlock.words.hidden")?.label, Texts.english.resolve(L10n.mobile_e2e_hidden_while_recorded))
        XCTAssertFalse(isShown())
        scene.traitOverrides.sceneCaptureState = .inactive
        try await waitUntil("the recording is over") { self.element("unlock.words") != nil }
    }

    // Its place

    /// With the keyboard, at the largest text and turned: everything can be brought into sight.
    func testEverythingCanBeReached() async throws {
        var keyboard = CGRect.zero
        let names = [
            UIResponder.keyboardDidShowNotification, UIResponder.keyboardDidChangeFrameNotification,
            UIResponder.keyboardDidHideNotification,
        ]
        let hears = names.map { name in
            NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { note in
                let frame = note.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect
                let isGone = name == UIResponder.keyboardDidHideNotification
                MainActor.assumeIsolated { keyboard = isGone ? .zero : frame ?? .zero }
            }
        }
        defer { hears.forEach(NotificationCenter.default.removeObserver) }
        for language in [TextLanguage.ru, .th] {
            try await start(.accessibilityExtraExtraExtraLarge, language)
            core(says: .passphraseNeeded(lastWrong: true), insecure: true)
            stage.app.openKeys(of: "a")
            let (_, field) = try await unlockPage()
            for isTurned in [false, true] {
                if isTurned { try await stage.turn(.landscapeRight) }
                field.keyboardType = .asciiCapable
                field.takeFocus()
                field.insertText("abc")
                try await waitUntil("the keyboard") {
                    keyboard.minY > 0 && keyboard.minY < self.stage.window.bounds.maxY
                }
                try await Task.sleep(for: .milliseconds(700))
                let list = try XCTUnwrap(scroll(try XCTUnwrap(sheet).view))
                let least = -list.adjustedContentInset.top
                let most = max(least, list.contentSize.height - list.bounds.height + list.adjustedContentInset.bottom)
                let edge = keyboard.minY
                for id in ["keys.insecure", "unlock.show", "unlock.said", "unlock.send"] {
                    var isSeen = false
                    for y in stride(from: least, through: most + 60, by: 60) where !isSeen {
                        list.contentOffset.y = min(y, most)
                        try await Task.sleep(for: .milliseconds(20))
                        let frame = element(id)?.object.accessibilityFrame ?? .zero
                        isSeen =
                            !frame.isEmpty && frame.minX >= -1 && frame.maxX <= stage.window.bounds.maxX + 1
                            && frame.maxY <= edge + 1 && frame.maxY > 0
                    }
                    XCTAssertTrue(isSeen, "\(id), \(language), turned \(isTurned)")
                }
                field.resignFirstResponder()
                // The next one is told only after this one has gone.
                try await waitUntil("no keyboard") {
                    keyboard == .zero || keyboard.minY >= self.stage.window.bounds.maxY
                }
            }
            try await stage.turn(.portrait)
            stage.app.closeKeys()
            try await nothing("closed")
            try await stage.close()
            stage = nil
        }
    }

    private func scroll(_ view: UIView) -> UIScrollView? {
        (view as? UIScrollView) ?? view.subviews.lazy.compactMap(scroll).first
    }
}
