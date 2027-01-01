import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The page that shows the password which this phone made, over the app's own root.
final class SaveSheetTests: KeysPageTestCase {
    /// As long as the longest that the core makes: twelve words of at most eight letters.
    private nonisolated static let long = Array(repeating: "mushroom", count: 11).joined(separator: " ") + " elephant"
    private let largest = UIContentSizeCategory.accessibilityExtraExtraExtraLarge

    override func tearDown() async throws {
        Clipboard.heard = nil
        try await super.tearDown()
    }

    private func text(_ text: LocalizedText) -> String { stage.shown.texts.resolve(text) }

    private func begin(_ size: UIContentSizeCategory = .large, _ language: TextLanguage = .en) async throws {
        try await start(size, language)
        stage.account.onWords { Self.long }
        core(says: .passphraseToSave)
        try await keeps(.platform)
    }

    /// What the phone keeps the keys in.
    private func keeps(_ backend: SecretsBackend) async throws {
        stage.core.life.set(backend)
        stage.app.scene(.background)
        stage.app.scene(.active)
        try await waitUntil("known") { self.stage.app.showsSecretsInMemory == (backend != .platform) }
    }

    @discardableResult
    private func opened(line: UInt = #line) async throws -> SaveModel {
        try await tap("rooms.keys.act", line: line)
        return try await page(line: line)
    }

    private func page(line: UInt = #line) async throws -> SaveModel {
        try await waitUntil("the page", line: line) { self.isThere("save.sheet") }
        try await waitUntil("the words", line: line) { self.element("save.words") != nil }
        return try XCTUnwrap(stage.app.saving, line: line)
    }

    private func scene(_ name: Notification.Name) {
        NotificationCenter.default.post(name: name, object: stage.window.windowScene)
    }

    private var box: CGFloat { scroll?.contentSize.height ?? 0 }
    private var scroll: UIScrollView? {
        func find(_ view: UIView) -> UIScrollView? {
            (view as? UIScrollView) ?? view.subviews.lazy.compactMap(find).first
        }
        return sheet.flatMap { find($0.view) }
    }

    /// So many times the screen was drawn: what had changed before is on it.
    private func frames(_ number: Int) async throws {
        final class Counter: NSObject {
            var left: Int
            init(_ left: Int) { self.left = left }
            @objc func tick() { left -= 1 }
        }
        let counter = Counter(number)
        let link = CADisplayLink(target: counter, selector: #selector(Counter.tick))
        link.add(to: .main, forMode: .common)
        defer { link.invalidate() }
        try await waitUntil("\(number) frames") { counter.left <= 0 }
    }

    /// Scrolled to them, as a person does who reads them.
    private func sees(line: UInt = #line) async throws {
        let list = try XCTUnwrap(scroll, line: line)
        let most = max(0, list.contentSize.height - list.bounds.height)
        for y in stride(from: 0, through: most + 60, by: 60) where !isOn("save.done") {
            list.contentOffset.y = min(y, most)
            try await frames(2)
        }
        try await waitUntil("it can be saved", line: line) { self.isOn("save.done") }
    }

    /// One element has them, as its label, and nothing else names them.
    func testTheWordsAreOneElement() async throws {
        try await begin()
        try await opened()
        XCTAssertEqual(sheet?.modalPresentationStyle, .overFullScreen)
        XCTAssertEqual(sheet?.view.accessibilityViewIsModal, true, "VoiceOver leaves it for what lies under it")
        let all = ([stage.window.rootViewController].compactMap { $0 } + over).flatMap { Ear.elements($0.view) }
        let with = all.filter {
            $0.label.contains("mushroom") || ($0.object.accessibilityValue ?? "").contains("mushroom")
        }
        XCTAssertEqual(with.count, 1)
        XCTAssertTrue(element("save.words")?.label == Self.long)
        XCTAssertEqual(element("save.here")?.label, text(L10n.mobile_e2e_only_here))
        XCTAssertNil(element("save.memory"))
    }

    /// It has no field of its own: who has the keyboard under it gives it up.
    private func takesTheKeyboard(line: UInt = #line, _ opens: () async throws -> Void) async throws {
        func first(_ view: UIView) -> UIView? {
            view.isFirstResponder ? view : view.subviews.lazy.compactMap(first).first
        }
        try await waitUntil("the keyboard", line: line) { first(self.stage.window) != nil }
        try await frames(30)
        try await opens()
        _ = try await page(line: line)
        let page = try XCTUnwrap(sheet, line: line)
        try await waitUntil("no keyboard", line: line) {
            first(self.stage.window) == nil
                && page.view.keyboardLayoutGuide.layoutFrame.height <= page.view.safeAreaInsets.bottom + 1
        }
        try await frames(30)
        XCTAssertNil(first(stage.window), "it has been taken back", line: line)
        stage.app.closeKeys()
        try await nothing("closed", line: line)
    }

    func testASearchUnderItGivesTheKeyboardUp() async throws {
        try await begin()
        stage.app.accounts[0].rooms.openSearch()
        try await takesTheKeyboard { stage.app.openKeys(of: "a") }
        XCTAssertNotNil(stage.app.accounts[0].rooms.searchText, "the search has ended")
    }

    func testAMessageUnderItGivesTheKeyboardUp() async throws {
        try await begin()
        try await stage.open(Records.timeline([]).with(header: Records.header()))
        try await stage.openKeyboard()
        let room = try XCTUnwrap(stage.model)
        try await takesTheKeyboard { stage.app.openKeys(in: room) }
    }

    /// Its own scene alone counts, and the page keeps its height.
    func testTheWordsAreAwayWithTheSceneAndWhileTheKeysLoad() async throws {
        try await begin()
        try await opened()
        let height = box
        NotificationCenter.default.post(name: UIScene.willDeactivateNotification, object: nil)
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertNotNil(element("save.words"), "another scene")
        scene(UIScene.willDeactivateNotification)
        try await frames(2)
        XCTAssertNil(element("save.words"))
        XCTAssertFalse(isShown("mushroom"))
        XCTAssertEqual(box, height, accuracy: 1)
        scene(UIScene.didActivateNotification)
        try await waitUntil("back") { self.element("save.words") != nil }
        core(says: .loading)
        try await waitUntil("away") { self.element("save.words") == nil }
        XCTAssertFalse(isShown("mushroom"))
        XCTAssertEqual(box, height, accuracy: 1)
        try await waitUntil("it says so") { self.element("save.waits") != nil }
        XCTAssertFalse(isOn("save.copy"))
        XCTAssertFalse(isOn("save.done"))
        XCTAssertTrue(isOn("save.later"))
        core(says: .passphraseToSave)
        try await waitUntil("loaded") { self.element("save.words") != nil }
        XCTAssertEqual(stage.account.calls.count { $0 == "words" }, 3)
    }

    func testNothingIsShownInARecording() async throws {
        try await begin()
        let model = try await opened()
        let scene = try XCTUnwrap(stage.window.windowScene)
        scene.traitOverrides.sceneCaptureState = .active
        defer { scene.traitOverrides.remove(UITraitSceneCaptureState.self) }
        try await waitUntil("hidden") { self.element("save.words") == nil }
        XCTAssertEqual(element("save.words.hidden")?.label, text(L10n.mobile_e2e_hidden_while_recorded))
        XCTAssertFalse(isShown("mushroom"))
        NotificationCenter.default.post(name: UIApplication.userDidTakeScreenshotNotification, object: nil)
        XCTAssertEqual(model.pictures, 0, "there was nothing on the picture")
        scene.traitOverrides.sceneCaptureState = .inactive
        try await waitUntil("the recording is over") { self.element("save.words") != nil }
    }

    /// Recorded from before the page: nobody has seen the words, so nobody has saved them.
    func testNothingIsSavedInARecording() async throws {
        try await begin()
        let scene = try XCTUnwrap(stage.window.windowScene)
        scene.traitOverrides.sceneCaptureState = .active
        defer { scene.traitOverrides.remove(UITraitSceneCaptureState.self) }
        try await tap("rooms.keys.act")
        try await waitUntil("hidden") { self.isThere("save.sheet") && self.element("save.words.hidden") != nil }
        try await waitUntil("it can be copied") { self.isOn("save.copy") }
        XCTAssertFalse(isOn("save.done"))
        let model = try XCTUnwrap(stage.app.saving)
        model.saved()
        XCTAssertFalse(model.isAsked)
        scene.traitOverrides.sceneCaptureState = .inactive
        try await press("save.done")
        try await waitUntil("the question") { self.alert?.viewIfLoaded?.window != nil }
        scene.traitOverrides.sceneCaptureState = .active
        try await waitUntil("no question") { self.alert == nil }
        XCTAssertFalse(model.isAsked)
        try await waitUntil("off") { !self.isOn("save.done") }
        XCTAssertFalse(stage.account.calls.contains("saved"))
    }

    func testAPictureIsTold() async throws {
        try await begin()
        let model = try await opened()
        said = []
        NotificationCenter.default.post(name: UIApplication.userDidTakeScreenshotNotification, object: nil)
        try await waitUntil("told") { self.element("save.pictured") != nil }
        try await waitUntil("said") { !self.said.isEmpty }
        XCTAssertEqual(said, [L10n.mobile_e2e_screenshot_taken])
        XCTAssertEqual(model.pictures, 1)
        scene(UIScene.willDeactivateNotification)
        NotificationCenter.default.post(name: UIApplication.userDidTakeScreenshotNotification, object: nil)
        XCTAssertEqual(model.pictures, 1, "the words were away")
    }

    /// At the largest text the words begin below the screen.
    func testAPictureWithoutTheWordsIsNotTold() async throws {
        try await begin(largest, .th)
        let model = try await opened()
        let scroll = try XCTUnwrap(scroll)
        XCTAssertFalse(isInSight("save.words"))
        XCTAssertTrue(isOn("save.copy"))
        XCTAssertFalse(isOn("save.done"), "nobody has seen them")
        NotificationCenter.default.post(name: UIApplication.userDidTakeScreenshotNotification, object: nil)
        XCTAssertEqual(model.pictures, 0)
        scroll.contentOffset.y = scroll.contentSize.height / 2
        try await waitUntil("in sight") { self.isInSight("save.words") }
        NotificationCenter.default.post(name: UIApplication.userDidTakeScreenshotNotification, object: nil)
        XCTAssertEqual(model.pictures, 1)
        try await waitUntil("seen") { self.isOn("save.done") }
    }

    func testACopyStaysHereForTenMinutes() async throws {
        try await begin()
        try await opened()
        var copies: [Clipboard.Copy] = []
        Clipboard.heard = { copies.append($0) }
        said = []
        let before = Date()
        try await press("save.copy")
        try await waitUntil("it says so") { self.element("save.copied") != nil }
        XCTAssertEqual(copies.count, 1)
        XCTAssertTrue(copies.first?.words == Self.long)
        let options = try XCTUnwrap(copies.first?.options)
        XCTAssertEqual(options.count, 2)
        XCTAssertEqual(options[.localOnly] as? Bool, true)
        let end = try XCTUnwrap(options[.expirationDate] as? Date)
        XCTAssertTrue((before.addingTimeInterval(600)...Date().addingTimeInterval(600)).contains(end))
        try await waitUntil("told") { !self.said.isEmpty }
        XCTAssertEqual(said, [L10n.e2e_copied])
    }

    /// Its yes can lie where "I saved my password" is: a second tap there is none.
    func testTheYesWaits() async throws {
        try await begin(largest)
        let model = try await opened()
        try await sees()
        for _ in 1...2 {
            let start = ContinuousClock.now
            try await press("save.done")
            try await waitUntil("the question") { self.alert?.viewIfLoaded?.window != nil }
            let yes = try XCTUnwrap(alert?.actions.first { $0.style != .cancel })
            XCTAssertEqual(yes.title, text(L10n.e2e_i_saved))
            XCTAssertEqual(alert?.title, text(L10n.e2e_save_password_title))
            XCTAssertEqual(alert?.message, text(L10n.mobile_e2e_saved_confirm_body))
            XCTAssertEqual(alert?.actions.first { $0.style == .cancel }?.isEnabled, true)
            try await waitUntil("the yes works") { yes.isEnabled }
            XCTAssertGreaterThanOrEqual(start.duration(to: .now), QuestionGate.delay)
            try await say(yes: false)
            try await waitUntil("no") { self.alert == nil && !model.isAsked }
        }
        XCTAssertFalse(stage.account.calls.contains("saved"))
    }

    /// The question waits until the page has come, and both go with the state: an alert that is taken away with a page on
    /// its way would end the app.
    func testAskedWhileThePageComes() async throws {
        for pause in [0, 100, 300] {
            try await begin()
            stage.app.openKeys(of: "a")
            let model = try XCTUnwrap(stage.app.saving)
            try await waitUntil("the words") { model.takesSaved }
            let page = try XCTUnwrap(sheet)
            XCTAssertTrue(page.isBeingPresented, "too late to try it")
            model.saved()
            XCTAssertTrue(model.isAsked)
            let end = ContinuousClock.now + .milliseconds(pause)
            while ContinuousClock.now < end {
                XCTAssertTrue(alert == nil || !page.isBeingPresented, "an alert over a page on its way")
                try await frames(1)
            }
            core(says: .passphraseNeeded(lastWrong: false))
            try await nothing("gone")
            XCTAssertFalse(stage.account.calls.contains("saved"))
            try await stage.close()
            stage = nil
        }
    }

    /// Whatever takes the words away takes the question too, and the page comes back without it.
    func testTheQuestionGoesWithTheWords() async throws {
        try await begin()
        let model = try await opened()
        for goes in [{ self.scene(UIScene.willDeactivateNotification) }, { self.core(says: .loading) }] {
            try await press("save.done")
            try await waitUntil("the question") { self.alert?.viewIfLoaded?.window != nil }
            goes()
            XCTAssertFalse(model.isAsked)
            try await waitUntil("no question") { self.alert == nil }
            scene(UIScene.didActivateNotification)
            core(says: .passphraseToSave)
            _ = try await page()
            XCTAssertNil(alert)
        }
        // The page goes with its question, and nothing stays over the rooms.
        try await press("save.done")
        try await waitUntil("the question") { self.alert?.viewIfLoaded?.window != nil }
        stage.app.closeKeys()
        try await nothing("closed")
        XCTAssertFalse(stage.account.calls.contains("saved"))
    }

    /// On the narrowest phone the longest word is wider than a line of the largest text.
    func testNoWordIsBrokenOnANarrowPhone() async throws {
        try await begin()
        func height(_ word: String) async throws -> CGFloat {
            var height: CGFloat = 0
            let words = Secret(Array(repeating: word, count: 12).joined(separator: " "))
            let host = UIHostingController(
                rootView: SecretWords(secret: words, measured: { height = $0 }, hide: {})
                    .environment(\.texts, stage.shown.texts).environment(\.dynamicTypeSize, .accessibility5)
                    .fixedSize(horizontal: false, vertical: true))
            host.view.frame = CGRect(x: 0, y: 0, width: 256, height: 2000)
            stage.window.addSubview(host.view)
            defer { host.view.removeFromSuperview() }
            try await waitUntil("measured") { height > 0 }
            try await frames(3)
            return height
        }
        let (short, long) = (try await height("cabin"), try await height("mushroom"))
        XCTAssertLessThanOrEqual(long, short, "more than a line for a word")
        XCTAssertGreaterThan(long, short * 0.8)
    }

    func testSavedAfterAQuestion() async throws {
        try await begin()
        let model = try await opened()
        try await press("save.done")
        try await say(yes: false)
        try await waitUntil("no") { self.alert == nil && !model.isAsked }
        XCTAssertFalse(stage.account.calls.contains("saved"))
        let (gate, account) = (gate(), stage.account)
        account.onSaved { [weak account] in
            await gate.pass()
            account?.set(.ready)
        }
        try await press("save.done")
        try await say(yes: true)
        try await waitUntil("it says what it does") {
            self.element("save.done")?.label == self.text(L10n.mobile_settings_saving)
        }
        XCTAssertFalse(isOn("save.later"))
        XCTAssertFalse(isOn("save.close"))
        XCTAssertTrue(sheet?.accessibilityPerformEscape() ?? true)
        XCTAssertNotNil(stage.app.saving, "the gesture closes it")
        gate.open()
        try await nothing("saved")
        XCTAssertEqual(stage.app.messages.current?.text, L10n.e2e_enabled_toast)
        try await waitUntil("no banner") { self.there("rooms.keys") == nil }
    }

    func testSavingThatFailsIsInSight() async throws {
        for size in [UIContentSizeCategory.large, largest] {
            try await begin(size)
            let model = try await opened()
            stage.account.onSaved { throw FfiError.Internal(reason: "x") }
            spoken = []
            try await sees()
            model.saved()
            try await say(yes: true)
            try await waitUntil("told") { !self.spoken.isEmpty }
            let words = [L10n.e2e_save_failed, L10n.mobile_error_internal].map(text).joined(separator: " ")
            XCTAssertEqual(spoken, [words])
            try await waitUntil("in sight") { self.isInSight("save.unsaved") }
            try await waitUntil("once more") { self.element("save.done")?.label == self.text(L10n.e2e_retry) }
            XCTAssertNotNil(element("save.words"))
            stage.app.closeKeys()
            try await nothing("closed")
            try await stage.close()
            stage = nil
        }
    }

    func testWordsThatCannotBeRead() async throws {
        try await begin()
        stage.account.onWords { throw FfiError.NotConnected }
        try await tap("rooms.keys.act")
        try await waitUntil("told") { self.isThere("save.sheet") && self.element("save.unread") != nil }
        XCTAssertEqual(
            spoken, [[L10n.mobile_e2e_show_failed, L10n.mobile_admin_not_connected].map(text).joined(separator: " ")])
        XCTAssertFalse(isOn("save.done"))
        XCTAssertFalse(isOn("save.copy"))
        stage.account.onWords { Self.long }
        try await press("save.again")
        try await waitUntil("the words") { self.element("save.words") != nil }
    }

    /// A store that refuses the keys: they end with the app.
    func testThePasswordThatGoesWithTheApp() async throws {
        try await begin()
        try await keeps(.memory)
        try await opened()
        let memory = try XCTUnwrap(element("save.memory")).object.accessibilityFrame
        let words = try XCTUnwrap(element("save.words")).object.accessibilityFrame
        XCTAssertLessThan(memory.maxY, words.minY)
        XCTAssertEqual(element("save.memory.goes")?.label, text(L10n.mobile_composer_kept_until_closed))
        XCTAssertNil(element("save.here"))
        try await press("save.later")
        try await nothing("later")
        XCTAssertNotNil(there("rooms.keys"), "the banner stays")
    }

    /// The page opens once the alert has gone.
    func testTheQuestionBeforeLeavingLeadsToIt() async throws {
        try await begin()
        stage.account.onPending { true }
        stage.app.leave.ask(.signOut, serverId: "a")
        try await waitUntil("the question") {
            self.alert.map { $0.view.window != nil && !$0.isBeingPresented } ?? false
        }
        let title = text(L10n.e2e_banner_save_password_action)
        let action = try XCTUnwrap(alert?.actions.first { $0.title == title })
        alert?.perform(NSSelectorFromString("_dismissWithAction:"), with: action)
        _ = try await page()
        XCTAssertFalse(stage.account.calls.contains("logout"))
        try await press("save.later")
        try await nothing("later")
        XCTAssertNil(stage.app.leave.ask)
    }

    /// At the largest text, upright and turned: no word is cut or split, and every button can be reached.
    func testEverythingCanBeReached() async throws {
        for language in TextLanguage.allCases {
            try await begin(largest, language)
            stage.app.openKeys(of: "a")
            _ = try await page()
            for isTurned in [false, true] {
                if isTurned { try await stage.turn(.landscapeRight) }
                let list = try XCTUnwrap(scroll)
                try await waitUntil("it lies so") { (list.bounds.width > list.bounds.height) == isTurned }
                try await frames(3)
                XCTAssertLessThanOrEqual(list.contentSize.width, list.bounds.width + 1)
                let least = -list.adjustedContentInset.top
                let most = max(least, list.contentSize.height - list.bounds.height + list.adjustedContentInset.bottom)
                // The lower edge of the words, where the last one stands, and every button whole or by its two edges.
                for id in ["save.words", "save.copy", "save.done", "save.later"] {
                    var (top, bottom) = (false, false)
                    for y in stride(from: least, through: most + 60, by: 60) {
                        list.contentOffset.y = min(y, most)
                        try await frames(1)
                        let frame = element(id)?.object.accessibilityFrame ?? .zero
                        guard !frame.isEmpty, frame.minX >= -1, frame.maxX <= stage.window.bounds.maxX + 1 else {
                            continue
                        }
                        let seen = stage.window.bounds
                        top = top || (frame.minY >= 0 && frame.minY < seen.maxY)
                        bottom = bottom || (frame.maxY <= seen.maxY + 1 && frame.maxY > 0)
                    }
                    XCTAssertTrue(top && bottom, "\(id), \(language), turned \(isTurned)")
                }
            }
            // The longest word that the core has is narrower than the box.
            let font = UIFont.preferredFont(
                forTextStyle: .body, compatibleWith: UITraitCollection(preferredContentSizeCategory: largest))
            let mono = UIFont.monospacedSystemFont(ofSize: font.pointSize, weight: .regular)
            let widest = ("mushroom" as NSString).size(withAttributes: [.font: mono]).width
            try await stage.turn(.portrait)
            XCTAssertLessThan(widest, stage.window.bounds.width - 64)
            stage.app.closeKeys()
            try await nothing("closed")
            try await stage.close()
            stage = nil
        }
    }
}
