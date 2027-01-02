import RustketCore
import SwiftUI
import UIKit
import XCTest

@testable import RustketApp
@testable import RustketKit

/// The questions before a sign-out and a removal, as the system's alerts show them.
@MainActor
final class LeaveDialogsTests: XCTestCase {
    private struct Page: View {
        let app: AppModel
        let texts: Texts
        let early: Duration

        var body: some View {
            Color.clear.modifier(LeaveDialogs(app: app, early: early)).environment(\.texts, texts)
        }
    }

    /// Every alert that was on screen, with all the words that it ever had.
    @MainActor
    private final class Watch: NSObject {
        struct Words: Equatable {
            let title: String
            let message: String
        }

        private(set) var alerts: [(alert: UIAlertController, words: [Words])] = []
        private let window: UIWindow
        private var link: CADisplayLink?

        init(_ window: UIWindow) {
            self.window = window
            super.init()
            link = CADisplayLink(target: self, selector: #selector(look))
            link?.add(to: .main, forMode: .common)
        }

        func stop() { link?.invalidate() }

        var last: Words? { alerts.last?.words.last }
        /// Told of the alert at each frame.
        var sees: (UIAlertController) -> Void = { _ in }

        private(set) var frames = 0

        @objc private func look() {
            frames += 1
            guard let alert = shown else { return }
            sees(alert)
            let words = Words(title: alert.title ?? "", message: alert.message ?? "")
            if alerts.last?.alert !== alert { alerts.append((alert, [])) }
            if alerts[alerts.count - 1].words.last != words { alerts[alerts.count - 1].words.append(words) }
        }

        var shown: UIAlertController? {
            var next = window.rootViewController
            while let page = next {
                if let alert = page as? UIAlertController { return alert }
                next = page.presentedViewController
            }
            return nil
        }
    }

    private let texts = Texts(directory: KitFiles.strings, language: .en) { XCTFail($0) }
    private var dirs: TempDirs!
    private var account: FakeAccount!
    private var app: AppModel!
    private var window: UIWindow!
    private var watch: Watch!

    override func tearDown() async throws { try await end() }

    /// `early`: these tests answer as soon as a question is there.
    private func start(_ lost: Set<LeaveLoss>, waits: Bool, early: Duration = .zero) async throws {
        dirs = try TempDirs()
        let kept = KeptTexts(
            user: "maya",
            drafts: lost.contains(.drafts) ? [Chat(rid: "general"): .init(text: "x", quotes: [], at: 1)] : [:],
            messages: lost.contains(.messages)
                ? [.init(chat: Chat(rid: "general"), id: "m1", text: "y", quotes: [], at: 1)] : [])
        try kept.encoded()?.write(to: dirs.texts.appendingPathComponent("a.json"))
        account = FakeAccount("a")
        account.set(Records.state(2, phase: .signedIn, connection: .online, user: "maya"))
        account.set(Records.list(2, loaded: true, Records.section("all", Records.row("general"))))
        account.onPending { waits }
        app = AppModel(core: FakeCore([account]), texts: TextFolder(dirs.texts), log: { _ in })
        app.launch()
        app.scene(.active)
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        window = UIWindow(windowScene: try XCTUnwrap(scene))
        window.rootViewController = UIHostingController(rootView: Page(app: app, texts: texts, early: early))
        window.makeKeyAndVisible()
        watch = Watch(window)
        try await waitUntil("the file") {
            self.app.screen == .home(id: "a") && self.app.accounts[0].lostTexts() == lost
        }
    }

    private func end() async throws {
        guard app != nil else { return }
        app.leave.cancel()
        try await waitAway("no alert")
        watch.stop()
        window.leave()
        await app.close()
        dirs.remove()
        app = nil
    }

    /// SwiftUI does not take an alert away that came right after another one: UIKit does, as at a tap on a button.
    private func waitAway(_ what: String) async throws {
        if watch.alerts.count > 1 { watch.shown?.presentingViewController?.dismiss(animated: true) }
        try await waitUntil(what) { self.watch.shown == nil }
    }

    private func words(_ key: LocalizedText) -> String { texts.resolve(key) }

    /// The last alert says exactly this, and has never said anything else.
    private func expect(_ number: Int, _ title: LocalizedText, _ sentences: [String], _ what: String) async throws {
        try await waitUntil("\(what): alert \(number)") {
            self.watch.alerts.count == number && self.watch.shown?.isBeingPresented == false
        }
        // SwiftUI is not done with an alert as soon as UIKit is.
        let frames = watch.frames
        try await waitUntil("\(what): alert \(number) at rest") { self.watch.frames > frames + 30 }
        XCTAssertEqual(
            watch.last, Watch.Words(title: words(title), message: sentences.joined(separator: "\n\n")), what)
    }

    /// As a finger does it: the button's own way through UIKit.
    private func tap(_ label: LocalizedText) throws {
        let alert = try XCTUnwrap(watch.shown)
        let title = words(label)
        let action = try XCTUnwrap(alert.actions.first { $0.title == title }, "no button")
        let way = NSSelectorFromString("_dismissWithAction:")
        XCTAssertTrue(alert.responds(to: way))
        alert.perform(way, with: action)
    }

    /// To the next question. It is asked once this one is off the screen: what SwiftUI shall show while another alert
    /// is up or still goes, iOS 26 loses for good.
    private func goOn(by label: LocalizedText, _ what: String) async throws {
        let asked = Asked()
        withObservationTracking {
            _ = app.leave.ask
        } onChange: { [watch] in
            MainActor.assumeIsolated { asked.under = watch?.shown != nil }
        }
        try tap(label)
        try await waitUntil("\(what): the next question") { asked.under != nil }
        XCTAssertEqual(asked.under, false, "\(what): asked while the last alert is on screen")
    }

    @MainActor
    private final class Asked {
        /// Whether an alert was on screen.
        var under: Bool?
    }

    /// What comes while a question is up has a warning of its own, right behind the tap that would have deleted it.
    func testWhatComesUnderAQuestionIsNamedInAnother() async throws {
        let password = L10n.mobile_e2e_sign_out_unsure
        let drafts = L10n.mobile_leave_unsent(what: L10n.mobile_leave_drafts)
        // The core tells of a password; without it, the texts alone are new.
        for (kind, isPassword) in [(Leave.signOut, true), (.signOut, false), (.remove, true)] {
            let what = "\(kind), a password \(isPassword)"
            try await start(isPassword ? [.drafts] : [], waits: !isPassword)
            let server = app.label(app.accounts[0])
            app.open(.room(rid: "general"))
            let composer = try XCTUnwrap(app.room("general")).writing.composer
            app.leave.ask(kind, serverId: "a")
            if kind == .remove {
                let body = L10n.app_remove_body(server: server)
                try await expect(1, L10n.app_remove_title, [words(body), words(drafts)], what)
            } else {
                let title =
                    isPassword
                    ? L10n.mobile_leave_unsent_title(what: L10n.mobile_leave_drafts) : L10n.e2e_sign_out_warning_title
                try await expect(1, title, [server, words(isPassword ? drafts : password)], what)
            }
            if isPassword { account.onPending { true } } else { composer.typed("x", base: composer.version) }
            let anyway = kind == .remove ? L10n.e2e_remove_anyway : L10n.e2e_sign_out_anyway
            try await goOn(by: kind == .remove ? L10n.app_remove_confirm : anyway, what)
            if isPassword {
                let unsure = kind == .remove ? L10n.mobile_e2e_remove_unsure : password
                try await expect(2, L10n.e2e_sign_out_warning_title, [server, words(unsure)], what)
            } else {
                let title = L10n.mobile_leave_unsent_title(what: L10n.mobile_leave_drafts)
                try await expect(2, title, [server, words(drafts)], what)
            }
            for (_, words) in watch.alerts { XCTAssertEqual(words.count, 1, "\(what): it changed its words") }
            try tap(anyway)
            try await waitUntil("\(what): left") {
                self.app.leave.ask == nil && self.watch.shown == nil
                    && (kind == .remove ? self.app.accounts.isEmpty : self.account.calls.contains("logout"))
            }
            try await end()
        }
    }

    /// The yes can lie where the button was that has asked. A tap on it that comes at once closes the question, and
    /// nobody leaves; asked anew it is the same question.
    func testAQuickSecondTapLeavesNobody() async throws {
        for (kind, waits, yes) in [
            (Leave.signOut, true, L10n.e2e_sign_out_anyway), (.remove, true, L10n.e2e_remove_anyway),
            (.remove, false, L10n.app_remove_confirm),
        ] {
            let what = "\(kind), a password \(waits)"
            try await start([], waits: waits, early: .seconds(3600))
            for number in 1...2 {
                app.leave.ask(kind, serverId: "a")
                try await waitUntil("\(what): alert \(number)") {
                    self.watch.alerts.count == number && self.watch.shown?.isBeingPresented == false
                }
                try tap(yes)
                try await waitUntil("\(what): it goes") { self.app.leave.ask == nil && self.watch.shown == nil }
            }
            XCTAssertFalse(account.calls.contains("logout"), what)
            XCTAssertEqual(app.accounts.count, 1, what)
            try await end()
        }
    }

    /// The rest begins when the question can be seen, which on a slow phone is later than it was asked. After it the yes
    /// is one.
    func testTheRestBeginsInSight() async throws {
        let clock = stopRests()
        try await start([], waits: true, early: QuestionGate.delay)
        var isComing = false
        watch.sees = { alert in
            guard alert.isBeingPresented, !isComing else { return }
            isComing = true
            clock.advance(by: .seconds(10))
        }
        /// Whether the yes was one.
        func answer(_ number: Int, after rest: Duration) async throws -> Bool {
            app.leave.ask(.signOut, serverId: "a")
            try await waitUntil("alert \(number)") {
                self.watch.alerts.count == number && self.watch.shown?.isBeingPresented == false
            }
            try await frames("alert \(number) at rest")
            clock.advance(by: rest)
            try tap(L10n.e2e_sign_out_anyway)
            try await waitUntil("alert \(number) goes") { self.app.leave.ask == nil && self.watch.shown == nil }
            // The sign-out begins a moment after the yes.
            try await frames("what follows alert \(number)")
            return app.accounts[0].signingOut || account.calls.contains("logout")
        }
        func frames(_ what: String) async throws {
            let frames = watch.frames
            try await waitUntil(what) { self.watch.frames > frames + 30 }
        }
        let wasTooEarly = try await !answer(1, after: .zero)
        XCTAssertTrue(isComing, "nobody saw it come")
        XCTAssertTrue(wasTooEarly, "the time before it was in sight counts")
        // The app may have seen it only after the clock went on: then it is asked once more.
        var hasLeft = !wasTooEarly
        for number in 2...5 where !hasLeft { hasLeft = try await answer(number, after: QuestionGate.delay) }
        try await waitUntil("signed out") { self.account.calls.contains("logout") }
    }

    /// A password that the person can be shown has a button of its own, which signs nobody out.
    func testAPasswordThatCanBeShownHasAButton() async throws {
        for (kind, body) in [
            (Leave.signOut, L10n.e2e_sign_out_warning_body), (.remove, L10n.e2e_remove_warning_body),
        ] {
            try await start([.drafts], waits: true)
            account.set(.passphraseToSave)
            app.accounts[0].readState()
            app.leave.ask(kind, serverId: "a")
            let all = [body, L10n.e2e_sign_out_warning_hint, L10n.mobile_leave_unsent(what: L10n.mobile_leave_drafts)]
            try await expect(
                1, L10n.e2e_sign_out_warning_title, [app.label(app.accounts[0])] + all.map(words), "\(kind)")
            XCTAssertEqual(watch.shown?.actions.count, 3)
            try tap(L10n.e2e_banner_save_password_action)
            try await waitUntil("the page") { self.app.saving != nil }
            XCTAssertNil(app.leave.ask)
            XCTAssertFalse(account.calls.contains("logout"))
            XCTAssertEqual(app.accounts.count, 1)
            app.closeKeys()
            try await end()
        }
    }

    func testEachQuestionSaysWhatIsLost() async throws {
        let named: [(Set<LeaveLoss>, LocalizedText?)] = [
            ([], nil), ([.drafts], L10n.mobile_leave_drafts), ([.messages], L10n.mobile_leave_messages),
            (
                [.drafts, .messages],
                L10n.mobile_leave_two(first: L10n.mobile_leave_drafts, second: L10n.mobile_leave_messages)
            ),
        ]
        for kind in [Leave.signOut, .remove] {
            for waits in [false, true] {
                for (lost, name) in named where kind == .remove || waits || name != nil {
                    try await start(lost, waits: waits)
                    let what = "\(kind), password \(waits), \(lost.count) kinds"
                    let server = app.label(app.accounts[0])
                    let unsent = name.map { words(L10n.mobile_leave_unsent(what: $0)) }.map { [$0] } ?? []
                    let isWarned = kind == .signOut || waits
                    app.leave.ask(kind, serverId: "a")
                    if isWarned {
                        let password =
                            kind == .signOut ? L10n.mobile_e2e_sign_out_unsure : L10n.mobile_e2e_remove_unsure
                        let title = waits ? nil : name.map { L10n.mobile_leave_unsent_title(what: $0) }
                        try await expect(
                            1, title ?? L10n.e2e_sign_out_warning_title,
                            [server] + (waits ? [words(password)] : []) + unsent, what)
                    }
                    if kind == .remove {
                        if isWarned { try await goOn(by: L10n.e2e_remove_anyway, what) }
                        try await expect(
                            isWarned ? 2 : 1, L10n.app_remove_title,
                            [words(L10n.app_remove_body(server: server))] + (isWarned ? [] : unsent), what)
                    }
                    app.leave.cancel()
                    try await waitAway("\(what): it goes")
                    for (_, words) in watch.alerts { XCTAssertEqual(words.count, 1, "\(what): it changed its words") }
                    try await end()
                }
            }
        }
    }
}
