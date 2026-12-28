import RustketCore
import XCTest

@testable import RustketKit

/// What comes in an unlucky order around a sign-in in the browser: the answer of a link, the state, the
/// window, another workspace and the questions.
@MainActor
final class BrowserOrderTests: XCTestCase {
    private let (a, b) = (FakeAccount("a"), FakeAccount("b"))
    private let window = FakeWindow()
    private let log = FakeLog()
    private var core: FakeCore!
    private var app: AppModel!

    /// Never printed.
    private let link = "rocketchat://auth?host=chat.invented.example&token=inventedToken0123"
    private let refused = FfiError.Unauthorized(rejection: .invalidCredentials)
    private let signedIn = AccountNotice.loginProgress(outcome: .signedIn)
    private let dropped = "link dropped: a sign-in is in the browser"

    override func setUp() async throws {
        core = FakeCore([a, b])
        let log = log
        app = AppModel(core: core, window: window, log: { log.write($0) })
        window.goesOnClose = false
        app.launch()
        app.scene(.active)
        try await waitUntil("started") { app.lifecycle.state == .started }
        // An address that the window and the core's state agree on.
        for account in [a, b] {
            account.onBegin { [account] _ in
                account.show(Records.login(browser: .polling))
                return Records.request()
            }
        }
    }

    override func tearDown() async throws {
        try await closeInTime(app)
        for line in log.lines {
            XCTAssertFalse(line.contains("invented") || line.contains("rocketchat"), "an address in the log")
        }
        app = nil
    }

    private var login: LoginModel { app.accounts[0].login }
    private var other: LoginModel { app.accounts[1].login }
    private var panel: LoginPanel? { app.accounts[0].state.login.map { LoginRules.panel($0, login) } }
    private var locked: Bool? { app.accounts[0].state.login.map { LoginRules.locked($0, login) } }
    private var asks: LoginScreen { Records.login(browser: .deepLink, confirmation: Records.confirmation()) }

    /// The state comes through the observer.
    private func shown(_ account: FakeAccount, _ change: (FakeAccount) -> Void) async throws {
        change(account)
        try account.publish()
        let revision = account.state().revision
        try await waitUntil("the state") {
            app.accounts.first { $0.id == account.id }?.state.revision == revision
        }
    }

    /// `b` is signed in by itself; returns once the app has heard of it.
    private func otherSignsIn() async throws {
        try b.notify(signedIn)
        try b.notify(.tokenNotSaved(error: ErrorInfo(kind: .server, reason: nil)))
        try await waitUntil("the notices") { app.messages.current != nil }
        app.messages.close(try XCTUnwrap(app.messages.current).id)
    }

    /// The core's answer to every link from now on waits at the gate.
    private func holdLinks(_ answer: @escaping @Sendable () throws -> LinkOutcome) -> Gate {
        let gate = Gate()
        core.onLink { _ in
            await gate.pass()
            return try answer()
        }
        return gate
    }

    /// The window gives its link back and goes; the answer is not there yet.
    private func comesBack() async throws {
        let before = core.links.count
        window.finish(.returned(link))
        try await waitUntil("the link") { core.links.count == before + 1 }
    }

    /// `a` begins, and the core answers only when the gate opens.
    private func tapThatWaits() async throws -> (gate: Gate, run: Task<Void, Never>) {
        let gate = Gate()
        a.onBegin { [a] _ in
            await gate.pass()
            a.show(Records.login(browser: .polling))
            return Records.request()
        }
        let begun = a.begun.count
        let run = Task { await login.begin(nil) }
        try await waitUntil("the call") { a.begun.count == begun + 1 }
        return (gate, run)
    }

    private func add(_ id: String) async throws -> Gate { try await add(FakeAccount(id)) }

    /// `leaves`: the person goes back before it is added.
    private func add(_ account: FakeAccount, leaves: Bool = true) async throws -> Gate {
        let gate = Gate()
        core.servers.onAdd { _ in
            await gate.pass()
            return account
        }
        app.openAddServer()
        app.addServer.setAddress("https://chat.example.com")
        app.addServer.probe()
        try await waitUntil("found") { if case .found = app.addServer.phase { true } else { false } }
        app.addServer.add()
        if leaves { XCTAssertTrue(app.back()) }
        return gate
    }

    // The end of the look at a link

    /// The core shows what follows before its call returns.
    func testAnAnswerAfterItsStateLocksNothing() async throws {
        await login.begin(nil)
        let gate = holdLinks { .ignored }
        window.end(.returned(link))
        try await waitUntil("the link") { core.links.count == 1 }
        try await shown(a) { $0.show(asks) }
        window.leave()
        XCTAssertFalse(login.returning)
        XCTAssertFalse(app.isInBrowser)
        gate.open()
        await login.confirm(1, accept: false)
        XCTAssertEqual(panel, .form)
        XCTAssertEqual(locked, false)
        try await otherSignsIn()
        XCTAssertEqual(app.navigator.selected, "b")
    }

    func testAnAnswerToAnOlderWindowDoesNotCount() async throws {
        await login.begin(nil)
        let (first, second) = (holdLinks { .ignored }, Gate())
        try await comesBack()
        login.cancel()
        await login.begin(nil)
        core.onLink { _ in
            await second.pass()
            return .ignored
        }
        try await comesBack()
        first.open()
        try await quietWindow(0.05)
        XCTAssertTrue(login.returning)
        XCTAssertNil(login.error)
        second.open()
        try await waitUntil("the answer") { !login.returning }
        XCTAssertNotNil(login.error)
    }

    /// Also when another workspace had a window meanwhile.
    func testTheLookAtALinkKeepsOthersOut() async throws {
        await login.begin(nil)
        let gate = holdLinks { .ignored }
        try await comesBack()
        app.handleLink(link)
        XCTAssertEqual(log.lines, [dropped])
        app.select("b")
        await other.begin(nil)
        window.finish(.closed)
        XCTAssertFalse(app.browser.isBusy)
        XCTAssertTrue(app.isInBrowser)
        app.handleLink(link)
        XCTAssertEqual(log.lines, [dropped, dropped])
        XCTAssertEqual(core.links.count, 1)
        gate.open()
        try await waitUntil("the answer") { !app.isInBrowser }
    }

    /// The core's work on it goes on: nothing may end under it.
    func testTheEndOfTheAppWaitsForTheWindowsLink() async throws {
        await login.begin(nil)
        let gate = holdLinks { .ignored }
        try await comesBack()
        let app = app!
        let closed = FakeLife.Outcome { await app.close() }
        try await quietWindow(0.1)
        XCTAssertNil(closed.value)
        gate.open()
        try await waitUntil("closed") { closed.value != nil }
    }

    /// The observer brings the state later than the call returns.
    func testTheAnswerShowsWhatFollowsBeforeTheWindowIsGone() async throws {
        await login.begin(nil)
        let asks = asks
        core.onLink { [a] _ in
            a.show(asks)
            return .confirmAccount(confirmation: Records.confirmation())
        }
        window.end(.returned(link))
        try await waitUntil("the answer") { !login.returning }
        XCTAssertTrue(app.browser.isUp)
        XCTAssertEqual(panel, .confirmation)
        window.leave()
    }

    // The window and its panel

    func testACancelClosesTheWindowAndItsPanelDoesNotFlashUp() async throws {
        await login.begin(nil)
        window.finish(.closed)
        XCTAssertEqual(panel, .browser)
        login.openAgain()
        a.holdsCancel = true
        login.cancel()
        // The core has not said yet that it is over.
        XCTAssertEqual(window.closes, 1)
        XCTAssertNotNil(app.accounts[0].state.login?.browser)
        XCTAssertEqual(panel, .form)
        window.leave()
        XCTAssertEqual(panel, .form)
        XCTAssertFalse(app.isInBrowser)
        a.holdsCancel = false
        // The same before the window could open.
        try await shown(a) { $0.show(Records.login()) }
        await login.begin(nil)
        window.finish(.closed)
        XCTAssertEqual(panel, .browser)
        app.scene(.inactive)
        login.openAgain()
        a.holdsCancel = true
        login.cancel()
        XCTAssertEqual(panel, .form)
        XCTAssertFalse(app.isInBrowser)
        a.holdsCancel = false
    }

    /// The account was signed in while the core began.
    func testAnEndedBeginLeavesNothingHidden() async throws {
        for fails in [false, true] {
            let refused = refused
            let gate = Gate()
            a.onBegin { _ in
                await gate.pass()
                if fails { throw refused }
                return Records.request()
            }
            let begun = a.begun.count
            let run = Task { await login.begin(nil) }
            try await waitUntil("the call") { a.begun.count == begun + 1 }
            try await otherSignsIn()
            try await shown(a) { $0.move(to: .signedIn) }
            XCTAssertNotNil(app.waiting)
            gate.open()
            try await FakeLife.returns("the begin") { await run.value }
            XCTAssertNil(app.waiting)
            XCTAssertFalse(login.hidesBrowser)
            XCTAssertNil(login.choice)
            try await shown(a) { $0.show(Records.login()) }
        }
    }

    func testNoWindowOverWhatIsAskedAlready() async throws {
        // A code asked for by the time the call returns.
        a.onBegin { [a] _ in
            a.show(Records.login(prompt: Records.prompt(), browser: .polling))
            return Records.request()
        }
        await login.begin(nil)
        XCTAssertEqual(window.opened.count, 0)
        XCTAssertNil(login.choice)
        XCTAssertEqual(panel, .code)
        login.openAgain()
        XCTAssertEqual(window.opened.count, 0)
        XCTAssertFalse(app.isInBrowser)
    }

    func testNoWindowUnderTheWarningOfALink() async throws {
        core.onLink { _ in .otherOrigin(serverId: "b", url: "http://b.example.com") }
        app.handleLink(link)
        try await waitUntil("the warning") { app.warning != nil }
        await login.begin(nil)
        XCTAssertEqual(window.opened.count, 0)
        XCTAssertEqual(panel, .browser)
        app.dismissWarning()
        login.openAgain()
        XCTAssertEqual(window.opened.count, 1)
        window.finish(.closed)
    }

    /// A link from outside was taken just before: its answer would close the window under the person.
    func testOpenAgainWaitsForALinkFromOutside() async throws {
        let (asks, refused) = (asks, refused)
        for isRefused in [false, true] {
            await keepsSignIn("a")
            let opened = window.opened.count
            let gate = holdLinks { [a] in
                a.show(isRefused ? Records.login() : asks)
                if isRefused { throw refused }
                return .confirmAccount(confirmation: Records.confirmation())
            }
            let links = core.links.count
            app.handleLink(link)
            try await waitUntil("the link") { core.links.count == links + 1 }
            XCTAssertFalse(login.canOpenAgain)
            XCTAssertEqual(locked, false)
            login.openAgain()
            XCTAssertEqual(window.opened.count, opened)
            gate.open()
            try await waitUntil("the answer") { panel == (isRefused ? .form : .confirmation) }
            XCTAssertEqual(window.closes, 0)
            if isRefused {
                try await waitUntil("the message") { app.messages.current != nil }
                XCTAssertEqual(app.messages.current?.text.key, "mobile.link.browser_login_failed")
            } else {
                XCTAssertNil(app.messages.current)
                login.cancel()
            }
        }
        // It is on again after any answer.
        await keepsSignIn("a")
        for fails in [false, true] {
            core.onLink { _ in if fails { throw FfiError.Timeout } else { .ignored } }
            app.handleLink(link)
            XCTAssertTrue(login.canOpenAgain)
            let links = core.links.count
            try await waitUntil("the answer") { core.links.count > links && login.canOpenAgain }
        }
        let opened = window.opened.count
        login.openAgain()
        XCTAssertEqual(window.opened.count, opened + 1)
        window.finish(.closed)
    }

    /// The core looks for a window's link among the sign-ins of all workspaces.
    func testOpenAgainWaitsForTheLinkOfAnotherOnesWindow() async throws {
        await keepsSignIn("a")
        app.select("b")
        await other.begin(nil)
        let refused = refused
        let gate = holdLinks { [a] in
            a.show(Records.login())
            throw refused
        }
        try await comesBack()
        app.select("a")
        let opened = window.opened.count
        XCTAssertEqual(panel, .browser)
        XCTAssertFalse(login.canOpenAgain)
        login.openAgain()
        XCTAssertEqual(window.opened.count, opened)
        gate.open()
        try await waitUntil("the answer") { other.error != nil }
        try a.publish()
        try await waitUntil("the state") { panel == .form }
        XCTAssertNil(app.messages.current)
        // And after it, any sign-in can be opened again.
        await keepsSignIn("a")
        XCTAssertTrue(login.canOpenAgain)
    }

    /// The core got the link before the tap and looked at it after: it ends the new sign-in under its window.
    func testASignInThatALinkEndsUnderItsWindowIsNoTimeout() async throws {
        let refused = refused
        a.onBegin { [a] _ in
            a.show(Records.login(browser: .deepLink))
            return Records.request()
        }
        for stateComesFirst in [false, true] {
            let gate = holdLinks { [a] in
                if !stateComesFirst { a.show(Records.login()) }
                throw refused
            }
            let (links, closes) = (core.links.count, window.closes)
            app.handleLink(link)
            try await waitUntil("the link") { core.links.count == links + 1 }
            await login.begin(nil)
            XCTAssertTrue(app.browser.isUp)
            if stateComesFirst {
                try await shown(a) { $0.show(Records.login()) }
                XCTAssertNil(app.messages.current)
            }
            gate.open()
            try await waitUntil("the message") { app.messages.current != nil }
            XCTAssertEqual(window.closes, closes + 1)
            window.leave()
            XCTAssertEqual(app.messages.current?.text.key, "mobile.link.browser_login_failed")
            app.messages.close(try XCTUnwrap(app.messages.current).id)
            XCTAssertNil(app.messages.current)
        }
    }

    // A workspace that waits

    /// Where the person stands nothing has changed: signed in there all along, or a code is asked for.
    func testAWorkspaceWaitsForSomebodyWhoWentElsewhere() async throws {
        let c = FakeAccount("c")
        try await add(c).open()
        try await waitUntil("added") { app.accounts.count == 3 }
        let asked = Records.login(prompt: Records.prompt())
        // Asked never, all the time, or only since the workspace waits.
        for (before, after) in [(false, false), (true, true), (false, true)] {
            app.select("a")
            try await shown(b) {
                if before { $0.show(asked) } else { $0.move(to: .signedIn) }
            }
            await login.begin(nil)
            let gate = holdLinks { .ignored }
            try await comesBack()
            app.select("b")
            try c.notify(signedIn)
            try await waitUntil("waits") { app.waiting?.id == "c" }
            if after { try await shown(b) { $0.show(asked) } }
            gate.open()
            try await waitUntil("the answer") { !app.isInBrowser }
            XCTAssertEqual(app.navigator.selected, after ? "b" : "c")
            XCTAssertNil(app.waiting)
        }
    }

    /// Nobody is taken away from a page.
    func testAWorkspaceThatWaitedTakesNobodyFromAPage() async throws {
        let c = FakeAccount("c")
        try await add(c).open()
        try await waitUntil("added") { app.accounts.count == 3 }
        app.select("a")
        try await shown(b) { $0.move(to: .signedIn) }
        await login.begin(nil)
        let gate = holdLinks { .ignored }
        try await comesBack()
        app.select("b")
        app.open(.account)
        XCTAssertEqual(app.places, [.account])
        try c.notify(signedIn)
        try await waitUntil("waits") { app.waiting?.id == "c" }
        gate.open()
        try await waitUntil("the answer") { app.messages.current != nil }
        XCTAssertEqual(app.messages.current?.text.key, "mobile.notice.workspace_ready")
        XCTAssertEqual(app.navigator.selected, "b")
        XCTAssertEqual(app.places, [.account])
    }

    /// They were signed in when the other one came, and sign in anew while the link is still looked at.
    func testAWorkspaceDoesNotTakeSomebodyWhoSignedInAnew() async throws {
        let c = FakeAccount("c")
        try await add(c).open()
        try await waitUntil("added") { app.accounts.count == 3 }
        app.select("a")
        try await shown(b) { $0.move(to: .signedIn) }
        await login.begin(nil)
        let gate = holdLinks { .ignored }
        try await comesBack()
        app.select("b")
        try c.notify(signedIn)
        try await waitUntil("waits") { app.waiting?.id == "c" }
        try await shown(b) { $0.show(Records.login()) }
        try await shown(b) { $0.move(to: .signedIn) }
        gate.open()
        try await waitUntil("the answer") { !app.isInBrowser }
        XCTAssertEqual(app.navigator.selected, "b")
        XCTAssertNil(app.waiting)
    }

    /// The window that signed the person in is still going.
    func testAWorkspaceDoesNotFollowAFreshSignIn() async throws {
        await login.begin(nil)
        try await shown(a) { $0.move(to: .signedIn) }
        XCTAssertTrue(app.browser.isUp)
        try await otherSignsIn()
        window.leave()
        XCTAssertFalse(app.isInBrowser)
        XCTAssertNotEqual(app.navigator.selected, "b")
        XCTAssertNil(app.waiting)
    }

    func testAnAddInFrontOfThePersonIsShownAtOnce() async throws {
        await login.begin(nil)
        let gate = holdLinks { .ignored }
        try await comesBack()
        try await add(FakeAccount("c"), leaves: false).open()
        try await waitUntil("added") { app.accounts.count == 3 }
        XCTAssertTrue(app.isInBrowser)
        XCTAssertEqual(app.screen, .login(id: "c"))
        XCTAssertNil(app.waiting)
        gate.open()
        try await waitUntil("the answer") { !app.isInBrowser }
        XCTAssertEqual(app.screen, .login(id: "c"))
    }

    func testAWorkspaceWaitsForTheLookAtTheLink() async throws {
        for cancels in [false, true] {
            await login.begin(nil)
            let gate = holdLinks { throw FfiError.Timeout }
            try await comesBack()
            try await otherSignsIn()
            XCTAssertNotEqual(app.navigator.selected, "b")
            if cancels {
                login.cancel()
            } else {
                gate.open()
                try await waitUntil("the answer") { !login.returning }
            }
            XCTAssertEqual(app.navigator.selected, "b")
            XCTAssertNil(app.waiting)
            gate.open()
            app.select("a")
        }
    }

    /// Between the tap and the window.
    func testNothingTakesThePersonFromTheirTap() async throws {
        let link = holdLinks { .openRoom(serverId: "b", rid: "R", path: nil, messageId: nil) }
        app.handleLink(self.link)
        try await waitUntil("the link") { core.links.count == 1 }
        let (gate, run) = try await tapThatWaits()
        link.open()
        try await waitUntil("dropped") { log.lines == [dropped] }
        try await otherSignsIn()
        XCTAssertNil(app.navigator.selected)
        gate.open()
        try await FakeLife.returns("the begin") { await run.value }
        XCTAssertEqual(window.opened.count, 1)
        window.finish(.closed)
        // The room is not kept, the sign-in is.
        XCTAssertEqual(app.navigator.selected, "b")
    }

    func testAWorkspaceThatWaitedForATapThatFailsIsShown() async throws {
        let gate = Gate()
        let refused = refused
        a.onBegin { _ in
            await gate.pass()
            throw refused
        }
        let run = Task { await login.begin(nil) }
        try await waitUntil("the call") { a.begun.count == 1 }
        try await otherSignsIn()
        XCTAssertNil(app.navigator.selected)
        gate.open()
        try await FakeLife.returns("the begin") { await run.value }
        XCTAssertEqual(app.navigator.selected, "b")
    }

    func testAnAddedWorkspaceWaitsForTheWindow() async throws {
        for asks in [false, true] {
            let gate = try await add(asks ? "d" : "c")
            let count = app.accounts.count
            await login.begin(nil)
            gate.open()
            try await waitUntil("added") { app.accounts.count == count + 1 }
            XCTAssertEqual(app.screen, .login(id: "a"))
            if asks { try await shown(a) { $0.show(self.asks) } }
            window.finish(.closed)
            XCTAssertEqual(app.screen, .login(id: asks ? "a" : "c"))
            XCTAssertNil(app.waiting)
            app.select("a")
        }
    }

    func testAQuestionKeepsThePerson() async throws {
        let questions = [asks, Records.login(prompt: Records.prompt())]
        for question in questions {
            // Answered with no, with yes, or left by the person.
            for (end, shows) in [("no", "b"), ("yes", "a"), ("left", "a")] {
                try await shown(a) { $0.show(question) }
                try await otherSignsIn()
                XCTAssertNotEqual(app.navigator.selected, "b", end)
                // Another state of the same question.
                try await shown(a) { $0.show(question) }
                XCTAssertNotEqual(app.navigator.selected, "b", end)
                switch end {
                case "no": login.cancel()
                case "yes": try await shown(a) { $0.move(to: .signedIn) }
                default:
                    app.openAddServer()
                    login.cancel()
                    XCTAssertEqual(app.screen, .addServer(cancellable: true))
                    app.back()
                }
                XCTAssertEqual(app.selectedAccount?.id, shows, end)
                XCTAssertNil(app.waiting, end)
                app.select("a")
                try await shown(a) { $0.show(Records.login()) }
            }
        }
    }

    func testAWindowThatMayNotOpenLeavesNothingWaiting() async throws {
        let (gate, run) = try await tapThatWaits()
        try await otherSignsIn()
        app.leave.ask(.remove, serverId: "a")
        gate.open()
        try await FakeLife.returns("the begin") { await run.value }
        XCTAssertEqual(window.opened.count, 0)
        XCTAssertNil(app.waiting)
        XCTAssertNotNil(app.leave.ask)
    }

    /// Where the person went meanwhile is their choice.
    func testAWorkspaceDoesNotWaitForSomebodyWhoWentBack() async throws {
        let (gate, run) = try await tapThatWaits()
        app.openAddServer()
        try await otherSignsIn()
        XCTAssertEqual(app.waiting?.id, "b")
        app.back()
        gate.open()
        try await FakeLife.returns("the begin") { await run.value }
        window.finish(.closed)
        XCTAssertEqual(app.screen, .login(id: "a"))
    }

    func testARemovedQuestionLetsTheWaitingWorkspaceShow() async throws {
        let first = try await add("c")
        first.open()
        try await waitUntil("added") { app.accounts.count == 3 }
        app.select("a")
        try await shown(a) { $0.show(asks) }
        try b.notify(.loginProgress(outcome: .signedIn))
        try await waitUntil("waits") { app.waiting?.id == "b" }
        app.leave.ask(.remove, serverId: "a")
        try await waitUntil("the question") { app.leave.ask?.step == .confirm }
        app.leave.confirmed()
        try await waitUntil("removed") { app.accounts.count == 2 && app.removing.isEmpty }
        XCTAssertEqual(app.navigator.selected, "b")
        XCTAssertNil(app.waiting)
    }

    func testAQuestionAboutLeavingKeepsThePerson() async throws {
        await login.begin(nil)
        let gate = holdLinks { throw FfiError.Timeout }
        try await comesBack()
        try await otherSignsIn()
        app.leave.ask(.remove, serverId: "a")
        gate.open()
        try await waitUntil("the answer") { !login.returning }
        XCTAssertNotNil(app.leave.ask)
        XCTAssertNotEqual(app.navigator.selected, "b")
        // It does not come back.
        app.leave.cancel()
        try await shown(a) { $0.show(Records.login(busy: true, browser: .polling)) }
        XCTAssertNotEqual(app.navigator.selected, "b")
        XCTAssertNil(app.waiting)
    }

    func testNothingTakesThePersonFromTheQuestionWhetherToLeave() async throws {
        app.select("a")
        app.leave.ask(.remove, serverId: "a")
        try await waitUntil("the question") { app.leave.ask?.step == .confirm }
        try b.notify(.loginProgress(outcome: .signedIn))
        try await quietWindow(0.05)
        XCTAssertNotNil(app.leave.ask)
        XCTAssertEqual(app.selectedAccount?.id, "a")
        XCTAssertNil(app.waiting)
    }

    // A link from outside that fails

    private func keepsSignIn(_ id: String) async {
        app.select(id)
        await (id == "a" ? login : other).begin(nil)
        window.finish(.closed)
    }

    func testAFailedLinkTouchesNobodyElsesSignIn() async throws {
        await keepsSignIn("a")
        await keepsSignIn("b")
        // The core ends the one that the link was for, and its observer has not said so yet.
        let refused = refused
        core.onLink { [a] _ in
            a.show(Records.login())
            throw refused
        }
        app.handleLink(link)
        try await waitUntil("the answer") { login.browser == nil }
        try await quietWindow(0.05)
        XCTAssertNotNil(other.browser)
        XCTAssertFalse(b.calls.contains("cancel"))
        XCTAssertFalse(a.calls.contains("cancel"))
        XCTAssertNil(app.messages.current)
        XCTAssertEqual(app.navigator.selected, "b")
        // The only one, ended by the core as well.
        core.onLink { [b] _ in
            b.show(Records.login())
            throw refused
        }
        app.select("a")
        app.handleLink(link)
        try await waitUntil("the answer") { other.browser == nil }
        try await quietWindow(0.05)
        XCTAssertFalse(b.calls.contains("cancel"))
        XCTAssertEqual(app.messages.current?.text.key, "mobile.link.browser_login_failed")
        XCTAssertEqual(app.navigator.selected, "a")
    }

    /// The sign-in of now is not the one from before the link.
    func testAFailedLinkEndsNoLaterSignIn() async throws {
        await keepsSignIn("a")
        let refused = refused
        let gate = holdLinks { throw refused }
        app.handleLink(link)
        try await waitUntil("the link") { core.links.count == 1 }
        login.cancel()
        await keepsSignIn("a")
        let cancels = a.calls.filter { $0 == "cancel" }.count
        gate.open()
        try await waitUntil("the answer") { log.lines.count == 1 }
        try await quietWindow(0.05)
        XCTAssertNotNil(login.browser)
        XCTAssertEqual(a.calls.filter { $0 == "cancel" }.count, cancels)
        XCTAssertNil(app.messages.current)
    }

    /// Before the window and under it: the sign-in goes on.
    func testAFailedLinkSaysNothingOverASignInThatGoesOn() async throws {
        await keepsSignIn("a")
        for isOpen in [false, true] {
            let refused = refused
            let link = holdLinks { throw refused }
            let (links, lines) = (core.links.count, log.lines.count)
            app.handleLink(self.link)
            try await waitUntil("the link") { core.links.count == links + 1 }
            let (gate, run) = try await tapThatWaits()
            if isOpen {
                gate.open()
                try await FakeLife.returns("the begin") { await run.value }
                XCTAssertTrue(app.browser.isUp)
            }
            link.open()
            try await waitUntil("the answer") { log.lines.count == lines + 1 }
            try await quietWindow(0.05)
            XCTAssertNil(app.messages.current)
            XCTAssertFalse(a.calls.contains("cancel"))
            gate.open()
            try await FakeLife.returns("the begin") { await run.value }
            window.finish(.closed)
        }
    }
}
