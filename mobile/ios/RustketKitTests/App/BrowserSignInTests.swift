import RustketCore
import XCTest

@testable import RustketKit

/// A sign-in in the browser through the whole app: the account's model, the window and the links.
@MainActor
final class BrowserSignInTests: XCTestCase {
    private let (a, b) = (FakeAccount("a"), FakeAccount("b"))
    private let window = FakeWindow()
    private let log = FakeLog()
    private var core: FakeCore!
    private var app: AppModel!

    /// Never printed.
    private let link = "rocketchat://auth?host=chat.invented.example&token=inventedToken0123&userId=inventedUser45"
    private let network = FfiError.Network(reason: "x")

    override func setUp() async throws {
        core = FakeCore([a, b])
        let log = log
        app = AppModel(core: core, window: window, log: { log.write($0) })
        window.goesOnClose = false
        app.launch()
        app.scene(.active)
        try await waitUntil("started") { app.lifecycle.state == .started }
    }

    override func tearDown() async throws {
        try await closeInTime(app)
        for line in log.lines {
            XCTAssertFalse(line.contains("invented") || line.contains("rocketchat"), "an address in the log")
        }
        app = nil
    }

    private var login: LoginModel { app.accounts[0].login }
    private var panel: LoginPanel? { app.accounts[0].state.login.map { LoginRules.panel($0, login) } }
    private var locked: Bool? { app.accounts[0].state.login.map { LoginRules.locked($0, login) } }

    private func count(_ call: String) -> Int { a.calls.filter { $0 == call }.count }

    /// The account's state says this now.
    private func show(_ login: LoginScreen, _ account: FakeAccount? = nil) async throws {
        try await shown(account ?? a) { $0.show(login) }
    }

    private func move(_ account: FakeAccount, to phase: AccountPhase) async throws {
        try await shown(account) { $0.move(to: phase) }
    }

    private func shown(_ account: FakeAccount, _ change: (FakeAccount) -> Void) async throws {
        change(account)
        try account.publish()
        let revision = account.state().revision
        try await waitUntil("the state") {
            app.accounts.first { $0.id == account.id }?.state.revision == revision
        }
    }

    /// The core begins a sign-in that ends so.
    private func begins(_ completion: BrowserCompletion) {
        a.onBegin { [a] _ in
            a.show(Records.login(browser: completion))
            return Records.request(Records.page, completion)
        }
    }

    /// The window gives the link back and the core answers it.
    private func returns(_ answer: @escaping @Sendable () async throws -> LinkOutcome) async throws {
        core.onLink { _ in try await answer() }
        window.end(.returned(link))
        try await waitUntil("the answer") { !login.returning }
        window.leave()
    }

    // The tap

    func testTheFormStaysLockedUntilTheWindowIsGone() async throws {
        let gate = Gate()
        a.onBegin { [a] _ in
            await gate.pass()
            a.show(Records.login(browser: .polling))
            return Records.request()
        }
        let run = Task { await login.begin(Records.service("cas", .cas)) }
        try await waitUntil("the call") { a.begun.count == 1 }
        XCTAssertEqual(a.begun, ["cas"])
        XCTAssertEqual(login.choice, .service("cas"))
        XCTAssertEqual(login.inFlight, 1)
        // The state may come before the call returns: no panel flashes up.
        try await show(Records.login(browser: .polling))
        XCTAssertEqual(panel, .form)
        await login.begin(nil)
        await login.signIn(user: "maya", password: "pw")
        XCTAssertEqual(a.begun.count, 1)
        XCTAssertEqual(a.signIns.count, 0)
        gate.open()
        try await FakeLife.returns("the begin") { await run.value }
        XCTAssertTrue(window.opened == [Records.page], "another address")
        XCTAssertTrue(app.browser.isUp)
        XCTAssertEqual(login.inFlight, 0)
        XCTAssertNotNil(login.browser)
        XCTAssertEqual(panel, .form)
        XCTAssertEqual(locked, true)
        window.end(.closed)
        XCTAssertEqual(login.choice, .service("cas"))
        XCTAssertEqual(panel, .form)
        window.leave()
        XCTAssertNil(login.choice)
        XCTAssertEqual(panel, .browser)
        XCTAssertEqual(locked, false)
        XCTAssertNil(login.error)
        XCTAssertEqual(count("cancel"), 0)
    }

    func testAPanelStaysWhenTheWindowOpensAgain() async throws {
        begins(.polling)
        await login.begin(nil)
        window.finish(.closed)
        XCTAssertEqual(panel, .browser)
        login.openAgain()
        XCTAssertTrue(window.opened == [Records.page, Records.page], "another address")
        XCTAssertEqual(panel, .browser)
        XCTAssertEqual(locked, true)
        XCTAssertNil(login.choice)
        // Only one window.
        login.openAgain()
        XCTAssertEqual(window.opened.count, 2)
        window.finish(.closed)
        XCTAssertEqual(panel, .browser)
        XCTAssertEqual(a.begun, [nil])
    }

    func testABeginThatFailsLeavesTheForm() async throws {
        a.onBegin { _ in throw FfiError.InvalidArgument(reason: "inventedReason") }
        for tries in 1...2 {
            await login.begin(Records.service("unfinished"))
            XCTAssertEqual(login.error?.key, "mobile.error.internal")
            XCTAssertEqual(login.tries, tries)
        }
        XCTAssertEqual(panel, .form)
        XCTAssertEqual(locked, false)
        XCTAssertNil(login.choice)
        XCTAssertNil(login.browser)
        XCTAssertFalse(login.lastInBrowser)
        XCTAssertEqual(window.opened.count, 0)
        XCTAssertEqual(log.lines, Array(repeating: "browser sign-in not begun: invalidArgument", count: 2))
    }

    func testALateBeginOpensNothing() async throws {
        for signsIn in [false, true] {
            let gate = Gate()
            a.onBegin { [a] _ in
                await gate.pass()
                // Begun after the cancelling reached the core.
                if !signsIn { a.show(Records.login(browser: .deepLink)) }
                return Records.request()
            }
            let (begun, cancels) = (a.begun.count, count("cancel"))
            let run = Task { await login.begin(nil) }
            try await waitUntil("the call") { a.begun.count == begun + 1 }
            if signsIn { try await move(a, to: .signedIn) } else { login.cancel() }
            gate.open()
            try await FakeLife.returns("the begin") { await run.value }
            XCTAssertEqual(window.opened.count, 0)
            XCTAssertNil(login.browser)
            XCTAssertNil(login.choice)
            XCTAssertNil(login.error)
            // The one nobody waits for ends too.
            XCTAssertEqual(count("cancel") - cancels, signsIn ? 0 : 2)
        }
    }

    func testAWindowThatCannotOpenOrFailsEndsTheSignIn() async throws {
        window.refuses = true
        await login.begin(nil)
        XCTAssertEqual(login.error, L10n.mobile_login_no_browser)
        XCTAssertEqual(login.tries, 1)
        XCTAssertEqual(count("cancel"), 1)
        XCTAssertEqual(locked, false)
        XCTAssertEqual(panel, .form)
        window.refuses = false
        await login.begin(nil)
        XCTAssertNil(login.error)
        window.end(.failed)
        XCTAssertNil(login.error)
        window.leave()
        XCTAssertEqual(login.error, L10n.mobile_login_no_browser)
        XCTAssertEqual(count("cancel"), 2)
        XCTAssertEqual(panel, .form)
    }

    // Where a window may open

    func testAWindowOpensOnlyOverItsOwnWorkspace() async throws {
        let leaves: [(AppModel) -> Void] = [
            { $0.select("b") }, { $0.openAddServer() }, { $0.leave.ask(.remove, serverId: "a") },
        ]
        a.onPending { false }
        for leave in leaves {
            let gate = Gate()
            a.onBegin { [a] _ in
                await gate.pass()
                a.show(Records.login(browser: .deepLink))
                return Records.request()
            }
            let begun = a.begun.count
            let run = Task { await login.begin(nil) }
            try await waitUntil("the call") { a.begun.count == begun + 1 }
            leave(app)
            gate.open()
            try await FakeLife.returns("the begin") { await run.value }
            XCTAssertEqual(window.opened.count, 0)
            XCTAssertNil(login.choice)
            XCTAssertEqual(panel, .browser)
            XCTAssertNotNil(login.browser)
            // From its panel it opens.
            app.leave.cancel()
            app.select("a")
            login.openAgain()
            XCTAssertEqual(window.opened.count, 1)
            window.finish(.closed)
            XCTAssertEqual(panel, .form)
            window.forget()
        }
    }

    func testAWindowWaitsForTheActiveScene() async throws {
        app.scene(.inactive)
        await login.begin(nil)
        XCTAssertEqual(window.opened.count, 0)
        XCTAssertEqual(login.choice, .webApp)
        app.scene(.active)
        XCTAssertEqual(window.opened.count, 1)
        window.finish(.closed)
        // The sign-in ended meanwhile: the button does not stay busy.
        app.scene(.inactive)
        await login.begin(nil)
        try await show(Records.login())
        XCTAssertNil(login.choice)
        app.scene(.active)
        XCTAssertEqual(window.opened.count, 1)
        XCTAssertEqual(locked, false)
    }

    func testNothingIsAskedUnderTheWindow() async throws {
        await login.begin(nil)
        app.leave.ask(.remove, serverId: "a")
        XCTAssertNil(app.leave.ask)
        window.finish(.closed)
        app.leave.ask(.remove, serverId: "a")
        XCTAssertNotNil(app.leave.ask)
    }

    // The state closes the window

    func testTheStateClosesTheWindow() async throws {
        let next: [LoginScreen?] = [
            Records.login(), Records.login(prompt: Records.prompt(), browser: .polling),
            Records.login(browser: .polling, confirmation: Records.confirmation()), nil,
        ]
        begins(.polling)
        for (number, state) in next.enumerated() {
            await login.begin(nil)
            XCTAssertEqual(window.opened.count, number + 1)
            // Another state of the same sign-in, and one of another account.
            try await show(Records.login(busy: true, browser: .polling))
            try await show(Records.login(prompt: Records.prompt()), b)
            XCTAssertEqual(window.closes, number)
            if let state { try await show(state) } else { try await move(a, to: .signedIn) }
            XCTAssertEqual(window.closes, number + 1)
            XCTAssertTrue(app.browser.isUp)
            window.leave()
            XCTAssertFalse(app.browser.isUp)
            XCTAssertNil(login.choice)
            XCTAssertNil(login.error)
            XCTAssertEqual(count("cancel"), 0)
            try await show(Records.login())
        }
    }

    func testARemovedAccountTakesItsWindowAlong() async throws {
        await login.begin(nil)
        // The accounts are read again after an add.
        core.servers.onAdd { [core, b] _ in
            let new = FakeAccount("new")
            core?.set([b, new])
            return new
        }
        app.openAddServer()
        app.addServer.setAddress("https://chat.example.com")
        app.addServer.probe()
        try await waitUntil("found") { if case .found = app.addServer.phase { true } else { false } }
        app.addServer.add()
        try await waitUntil("added") { app.accounts.map(\.id) == ["b", "new"] }
        XCTAssertEqual(window.closes, 1)
        window.leave()
        XCTAssertFalse(app.browser.isUp)
    }

    func testTheEndOfTheAppClosesTheWindowAndWaitsForNothing() async throws {
        await login.begin(nil)
        try await closeInTime(app)
        XCTAssertEqual(window.closes, 1)
        window.end(.returned(link))
        window.leave()
        XCTAssertEqual(core.links.count, 0)
        XCTAssertEqual(count("cancel"), 0)
    }

    // The link of the window

    func testTheLinkIsHandledAtOnceAndShownAfterTheWindow() async throws {
        await login.begin(nil)
        let gate = Gate()
        core.onLink { _ in
            await gate.pass()
            return .ignored
        }
        window.end(.returned(link))
        XCTAssertTrue(login.returning)
        try await waitUntil("the link") { core.links.count == 1 }
        XCTAssertTrue(core.links == [link], "another link")
        window.leave()
        // Gone, and not known yet what it was.
        XCTAssertNil(login.choice)
        XCTAssertEqual(panel, .browser)
        XCTAssertEqual(locked, true)
        gate.open()
        try await waitUntil("the answer") { !login.returning }
        XCTAssertEqual(login.error, L10n.mobile_login_not_returned(server: "https://a.example.com"))
        XCTAssertEqual(login.tries, 1)
        XCTAssertEqual(panel, .form)
        XCTAssertEqual(count("cancel"), 1)
        XCTAssertEqual(locked, false)

        // The answer first: nothing is seen before the window is gone.
        await login.begin(nil)
        window.end(.returned(link))
        try await waitUntil("the answer") { !login.returning }
        XCTAssertNil(login.error)
        XCTAssertEqual(count("cancel"), 1)
        window.leave()
        XCTAssertEqual(login.tries, 2)
    }

    func testTheWindowsAnswerNeverNavigates() async throws {
        let outcomes: [LinkOutcome] = [
            .openRoom(serverId: "b", rid: "R", path: nil, messageId: nil),
            .offerAddServer(url: "https://x.example.com"),
            .otherOrigin(serverId: "b", url: "http://b.example.com"), .unsupported, .ignored,
        ]
        for (number, outcome) in outcomes.enumerated() {
            await login.begin(nil)
            try await returns { outcome }
            XCTAssertEqual(login.tries, number + 1)
            XCTAssertEqual(login.error?.key, "mobile.login.not_returned")
        }
        XCTAssertEqual(app.navigator, Navigator())
        XCTAssertNil(app.warning)
        XCTAssertNil(app.messages.current)
        XCTAssertEqual(app.addServer.address, "")
    }

    func testAPassingFailureKeepsThePanel() async throws {
        let network = network
        await login.begin(nil)
        try await returns { throw network }
        XCTAssertEqual(login.error, Sentences.text(network))
        XCTAssertEqual(panel, .browser)
        XCTAssertEqual(count("cancel"), 0)
        login.openAgain()
        XCTAssertNil(login.error)
        // The failure ended it: told at the form.
        let refused = FfiError.Unauthorized(rejection: .invalidCredentials)
        try await returns { [a] in
            a.show(Records.login())
            throw refused
        }
        XCTAssertEqual(login.error, L10n.mobile_link_browser_login_failed(error: Sentences.text(refused)))
        XCTAssertEqual(panel, .form)
        XCTAssertEqual(log.lines, ["link of the window failed: network", "link of the window failed: unauthorized"])
    }

    func testAnErrorOfAnEarlierLinkGoesWithTheNextStep() async throws {
        let network = network
        let next = [
            Records.login(), Records.login(browser: .deepLink, confirmation: Records.confirmation()),
        ]
        for state in next {
            await login.begin(nil)
            try await returns { throw network }
            XCTAssertNotNil(login.error)
            try await show(Records.login(busy: true, browser: .deepLink))
            XCTAssertNotNil(login.error)
            try await show(state)
            XCTAssertNil(login.error)
        }
    }

    func testCancelWhileTheLinkIsLookedAt() async throws {
        await login.begin(nil)
        let gate = Gate()
        core.onLink { _ in
            await gate.pass()
            throw FfiError.Timeout
        }
        window.finish(.returned(link))
        try await waitUntil("the link") { core.links.count == 1 }
        login.cancel()
        XCTAssertFalse(login.returning)
        XCTAssertEqual(locked, false)
        XCTAssertEqual(panel, .form)
        gate.open()
        try await waitUntil("the answer") { log.lines.count == 1 }
        try await quietWindow(0.05)
        XCTAssertNil(login.error)
        XCTAssertEqual(login.tries, 0)
    }

    /// The core ends a sign-in a moment after `cancelLogin()`: its panel does not flash up.
    func testTheFormIsBackBeforeTheStateSaysSo() async throws {
        await login.begin(nil)
        a.holdsCancel = true
        window.finish(.closed)
        XCTAssertNotNil(app.accounts[0].state.login?.browser)
        XCTAssertEqual(panel, .form)
        a.holdsCancel = false
        try await show(Records.login())
        // The next one is not hidden.
        begins(.polling)
        await login.begin(nil)
        window.finish(.closed)
        XCTAssertEqual(panel, .browser)
    }

    // "Continue from browser"

    func testContinueFromBrowser() async throws {
        begins(.deepLinkOrPolling)
        await login.begin(Records.service("saml", .saml, offersContinue: true))
        window.finish(.closed)
        XCTAssertEqual(panel, .browser)
        XCTAssertEqual(login.browser?.offerContinue, true)
        a.onBegin { [a] _ in
            a.show(Records.login(browser: .deepLink))
            return Records.request("https://a.example.com/home")
        }
        await login.continueFromBrowser()
        XCTAssertEqual(a.begun, ["saml", nil])
        XCTAssertTrue(window.opened.last == "https://a.example.com/home", "another address")
        XCTAssertEqual(login.choice, .webApp)
        XCTAssertEqual(panel, .browser)
        XCTAssertEqual(login.browser?.offerContinue, false)
        window.finish(.closed)
        XCTAssertEqual(panel, .form)
        // Not without the flag.
        await login.begin(nil)
        window.end(.closed)
        await login.continueFromBrowser()
        XCTAssertEqual(a.begun.count, 3)
    }

    // The confirmation

    func testTheConfirmationLooksOnlyAtOurOwnCalls() async throws {
        for accept in [false, true] {
            // `busy` keeps nobody from refusing.
            try await show(Records.login(busy: true, browser: .deepLink, confirmation: Records.confirmation(7)))
            XCTAssertEqual(panel, .confirmation)
            await login.confirm(7, accept: accept)
            XCTAssertNil(login.error)
            XCTAssertEqual(login.tries, 0)
            XCTAssertEqual(count(accept ? "accept" : "refuse"), 1)
            XCTAssertEqual(app.accounts[0].state.phase, accept ? .signedIn : .signedOut(reason: nil))
        }
        XCTAssertEqual(log.lines, [])
        try await show(Records.login(browser: .deepLink, confirmation: Records.confirmation(8)))
        let gate = Gate()
        a.onConfirm { _, _ in
            await gate.pass()
            throw FfiError.Timeout
        }
        let run = Task { await login.confirm(8, accept: true) }
        try await waitUntil("the call") { login.inFlight == 1 }
        try await FakeLife.returns("the second") { [login] in await login.confirm(8, accept: false) }
        XCTAssertEqual(count("refuse"), 1)
        gate.open()
        try await FakeLife.returns("the answer") { await run.value }
        XCTAssertEqual(login.error, Sentences.text(FfiError.Timeout))
    }

    // Notices

    func testTheTimeoutOfAPollIsTheBrowsers() async throws {
        let timeout = AccountNotice.loginFailed(error: ErrorInfo(kind: .timeout, reason: nil))
        await login.begin(nil)
        window.finish(.closed)
        try a.notify(timeout)
        try await waitUntil("the message") { app.messages.current != nil }
        XCTAssertEqual(app.messages.current?.text.key, "mobile.notice.browser_login_timeout")
        app.messages.close(try XCTUnwrap(app.messages.current).id)
        a.onLogin { _, _ in throw FfiError.Timeout }
        await login.signIn(user: "maya", password: "pw")
        try a.notify(timeout)
        try await waitUntil("the message") { app.messages.current != nil }
        XCTAssertEqual(app.messages.current?.text.key, "mobile.notice.login_failed")
    }

    /// No notice of the core says so of a sign-in that comes back by a link.
    func testASignInByLinkThatRunsOutUnderItsWindowIsTold() async throws {
        begins(.deepLink)
        await login.begin(nil)
        try await show(Records.login())
        XCTAssertEqual(window.closes, 1)
        XCTAssertEqual(
            app.messages.current?.text, L10n.mobile_notice_browser_login_timeout(server: "https://a.example.com"))
        window.leave()
        try await show(Records.login())
        app.messages.close(try XCTUnwrap(app.messages.current).id)
        XCTAssertNil(app.messages.current)
        XCTAssertNil(login.error)
        // Not when the person ended it, by the panel or the window, nor when something follows.
        await login.begin(nil)
        login.cancel()
        try await show(Records.login())
        window.leave()
        await login.begin(nil)
        window.end(.closed)
        try await show(Records.login())
        window.leave()
        await login.begin(nil)
        try await move(a, to: .signedIn)
        window.leave()
        XCTAssertNil(app.messages.current)
        // A poll has its notice.
        try await show(Records.login())
        begins(.polling)
        await login.begin(nil)
        try await show(Records.login())
        window.leave()
        XCTAssertNil(app.messages.current)
    }

    func testAnOutcomeOfAnotherWorkspaceIsShownAfterTheWindow() async throws {
        let signedIn = AccountNotice.loginProgress(outcome: .signedIn)
        try b.notify(signedIn)
        try await waitUntil("shown at once") { app.navigator.selected == "b" }
        app.select("a")
        // Then the window's own account has something to show, or not.
        let ends: [(LoginScreen?, shows: String)] = [
            (Records.login(browser: .deepLink), "b"), (Records.login(prompt: Records.prompt()), "a"),
            (Records.login(browser: .deepLink, confirmation: Records.confirmation()), "a"), (nil, "a"),
        ]
        for (state, shows) in ends {
            await login.begin(nil)
            try b.notify(signedIn)
            // The notice has been taken once a later one's message is there.
            try b.notify(.tokenNotSaved(error: ErrorInfo(kind: .server, reason: nil)))
            try await waitUntil("the notices") { app.messages.current != nil }
            app.messages.close(try XCTUnwrap(app.messages.current).id)
            XCTAssertEqual(app.navigator.selected, "a")
            if let state { try await show(state) } else { try await move(a, to: .signedIn) }
            window.finish(.closed)
            XCTAssertEqual(app.navigator.selected, shows)
            app.select("a")
            try await show(Records.login())
        }
    }

    // Links from outside

    func testALinkFromOutsideIsDroppedUntilTheWindowIsGone() async throws {
        let line = "link dropped: a sign-in is in the browser"
        let gate = Gate()
        a.onBegin { [a] _ in
            await gate.pass()
            a.show(Records.login(browser: .deepLink))
            return Records.request()
        }
        let run = Task { await login.begin(nil) }
        try await waitUntil("the call") { a.begun.count == 1 }
        app.handleLink(link)
        XCTAssertEqual(log.lines, [line])
        gate.open()
        try await FakeLife.returns("the begin") { await run.value }
        app.handleLink(link)
        window.end(.closed)
        app.handleLink(link)
        XCTAssertEqual(log.lines, [line, line, line])
        XCTAssertEqual(core.links.count, 0)
        window.leave()
        app.handleLink(link)
        try await waitUntil("taken") { core.links.count == 1 }
        XCTAssertEqual(log.lines.count, 3)
    }

    /// Taken, and the tap came before it reached the core.
    func testALinkIsLookedAtOnceMoreBeforeItGoesOn() async throws {
        app.handleLink(link)
        await login.begin(nil)
        try await waitUntil("dropped") { log.lines.count == 1 }
        XCTAssertEqual(log.lines, ["link dropped: a sign-in is in the browser"])
        XCTAssertEqual(core.links.count, 0)
        window.finish(.closed)
    }

    /// Asked for just before the tap.
    func testALinkWhoseAnswerComesUnderTheWindowChangesNothing() async throws {
        let refused = FfiError.Unauthorized(rejection: .invalidCredentials)
        let answers: [@Sendable () throws -> LinkOutcome] = [
            { .offerAddServer(url: "https://x.example.com") }, { .otherOrigin(serverId: "b", url: "x") },
            { throw refused },
        ]
        for (number, answer) in answers.enumerated() {
            let gate = Gate()
            core.onLink { _ in
                await gate.pass()
                return try answer()
            }
            app.handleLink(link)
            try await waitUntil("the link") { core.links.count == number + 1 }
            await login.begin(nil)
            let lines = log.lines.count
            gate.open()
            try await waitUntil("the answer") { log.lines.count == lines + 1 }
            XCTAssertNotNil(login.browser)
            XCTAssertTrue(app.browser.isUp)
            XCTAssertNil(app.warning)
            XCTAssertFalse(app.navigator.addServer)
            window.finish(.closed)
        }
    }

    // Nothing printed

    func testThePrintedModelsHoldNoAddress() async throws {
        await login.begin(Records.service("inventedService"))
        window.end(.returned(link))
        // The app model leads to the fakes, which keep what they got: `NoSecretFlowTests` prints a real one.
        let models: [Any] = [app.browser, login, app.addServer]
        for model in models {
            var printed = "\(model)" + String(reflecting: model)
            dump(model, to: &printed)
            XCTAssertFalse(printed.contains("invented"), "\(type(of: model))")
        }
        window.leave()
    }
}
