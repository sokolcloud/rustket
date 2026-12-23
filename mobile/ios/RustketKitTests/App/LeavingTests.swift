import RustketCore
import XCTest

@testable import RustketKit

/// Signing out, removing and the messages of a whole app.
@MainActor
final class LeavingTests: XCTestCase {
    private let log = FakeLog()

    /// Launched, its start over.
    private func started(_ core: FakeCore) async throws -> AppModel {
        let log = log
        let app = AppModel(core: core, log: { log.write($0) })
        app.launch()
        try await waitUntil("started") { app.lifecycle.state == .started }
        return app
    }

    private func ids(_ app: AppModel) -> [String] { app.accounts.map(\.id) }

    private func confirmRemoval(of id: String, _ app: AppModel) async throws {
        app.leave.ask(.remove, serverId: id)
        try await waitUntil("the question") { app.leave.ask?.step == .confirm }
        app.leave.confirmed()
        try await waitUntil("the removal") { app.leave.ask == nil }
    }

    private func gone(_ id: String, _ app: AppModel) async throws {
        try await waitUntil("removed") { !app.removing.contains(id) }
    }

    // Signing out

    func testASignOutAsksTheAccountFirst() async throws {
        let a = FakeAccount("a", state: Records.state(phase: .signedIn))
        let app = try await started(FakeCore([a]))
        app.leave.ask(.signOut, serverId: "a")
        try await waitUntil("signed out") { app.screen == .login(id: "a") }
        XCTAssertEqual(a.calls.suffix(2), ["pending", "logout"])
        XCTAssertNil(app.messages.current)
        // Not confirmed by the server.
        a.move(to: .signedIn)
        try a.publish()
        try await waitUntil("signed in") { app.screen == .home(id: "a") }
        a.onLogout {
            a.move(to: .signedOut(reason: nil))
            throw FfiError.Timeout
        }
        a.onPending { true }
        app.leave.ask(.signOut, serverId: "a")
        try await waitUntil("the warning") { app.leave.ask?.step == .warning }
        app.leave.goOn()
        try await waitUntil("the message") { app.messages.current?.text == L10n.app_revoke_failed }
        try await closeInTime(app)
    }

    /// The store that kept nothing is asked again after a sign-in, and after a "Retry" that leads to one.
    func testASignInAsksAgainWhetherTheSecretsAreKept() async throws {
        let a = FakeAccount("a")
        let core = FakeCore([a])
        core.life.set(.memory)
        let app = try await started(core)
        try await waitUntil("memory only") { app.lifecycle.secretsInMemory }
        // A state without a sign-in asks nothing.
        a.move(to: .signedOut(reason: nil))
        try a.publish()
        try await quietWindow(0.05)
        XCTAssertEqual(core.life.secretsReads, 1)
        core.life.set(.platform)
        a.move(to: .signedIn)
        try a.publish()
        try await waitUntil("the platform's again") { !app.lifecycle.secretsInMemory }
        XCTAssertEqual(core.life.secretsReads, 2)
        // It works: no reason to ask.
        a.move(to: .signedOut(reason: nil))
        try a.publish()
        a.move(to: .signedIn)
        try a.publish()
        try await waitUntil("signed in") { app.screen == .home(id: "a") }
        try await quietWindow(0.05)
        XCTAssertEqual(core.life.secretsReads, 2)
    }

    func testTheQuestionGoesWithItsScreen() async throws {
        let core = FakeCore([FakeAccount("a"), FakeAccount("b")])
        let app = try await started(core)
        func ask() async throws {
            app.leave.ask(.remove, serverId: "a")
            try await waitUntil("the question") { app.leave.ask?.step == .confirm }
        }
        try await ask()
        app.select("b")
        XCTAssertNil(app.leave.ask)
        // Not on screen: not asked.
        app.leave.ask(.remove, serverId: "a")
        XCTAssertNil(app.leave.ask)
        app.select("a")
        try await ask()
        app.select("a")
        XCTAssertNotNil(app.leave.ask)
        app.openAddServer()
        XCTAssertNil(app.leave.ask)
        app.leave.ask(.remove, serverId: "a")
        XCTAssertNil(app.leave.ask)
        XCTAssertEqual(core.removals, [])
        try await closeInTime(app)
        XCTAssertEqual(core.removals, [])
    }

    /// By the server, while the warning stands.
    func testAQuestionAboutASignOutGoesWithTheSession() async throws {
        let a = FakeAccount("a", state: Records.state(phase: .signedIn))
        a.onPending { true }
        let app = try await started(FakeCore([a]))
        app.leave.ask(.signOut, serverId: "a")
        try await waitUntil("the warning") { app.leave.ask?.step == .warning }
        // Another state of the same session.
        a.move(to: .suspended)
        try a.publish()
        try await waitUntil("suspended") { app.selectedAccount?.state.phase == .suspended }
        XCTAssertEqual(app.leave.ask?.step, .warning)
        a.move(to: .signedOut(reason: .forceLogout))
        try a.publish()
        try await waitUntil("signed out") { app.screen == .login(id: "a") }
        XCTAssertNil(app.leave.ask)
        app.leave.goOn()
        XCTAssertFalse(a.calls.contains("logout"))
        try await closeInTime(app)
    }

    /// The core no longer has the workspace that is asked about.
    func testAQuestionGoesWhenItsWorkspaceIsNoLongerThere() async throws {
        let core = FakeCore([FakeAccount("a"), FakeAccount("b"), FakeAccount("c")])
        let gate = Gate()
        core.onRemove { await gate.pass() }
        let app = try await started(core)
        try await confirmRemoval(of: "a", app)
        try await waitUntil("asked") { core.removals == ["a"] }
        app.select("b")
        app.leave.ask(.remove, serverId: "b")
        try await waitUntil("the question") { app.leave.ask?.step == .confirm }
        core.set([FakeAccount("c")])
        gate.open()
        try await gone("a", app)
        XCTAssertEqual(ids(app), ["c"])
        XCTAssertNil(app.leave.ask)
        try await closeInTime(app)
    }

    // Removing

    func testTheRemovedWorkspaceGoesAndTheFirstLeftIsShown() async throws {
        let (a, b, c) = (FakeAccount("a"), FakeAccount("b"), FakeAccount("c"))
        let core = FakeCore([a, b, c])
        let gate = Gate()
        core.onRemove { await gate.pass() }
        let app = try await started(core)
        app.select("c")
        try await confirmRemoval(of: "c", app)
        try await waitUntil("asked") { core.removals == ["c"] }
        XCTAssertEqual(app.removing, ["c"])
        XCTAssertEqual(app.screen, .removing(id: "c"))
        // The core signs it out on the way: no sign-in form for that.
        c.move(to: .signedOut(reason: nil))
        try c.publish()
        try await waitUntil("the state") { app.selectedAccount?.state.revision == 2 }
        XCTAssertEqual(app.screen, .removing(id: "c"))
        app.select("a")
        XCTAssertEqual(app.screen, .login(id: "a"))
        app.select("c")
        XCTAssertEqual(ids(app), ["a", "b", "c"])
        // One at a time.
        app.leave.ask(.remove, serverId: "c")
        XCTAssertNil(app.leave.ask)
        gate.open()
        try await gone("c", app)
        XCTAssertEqual(ids(app), ["a", "b"])
        XCTAssertNil(c.observer)
        XCTAssertNotNil(a.observer)
        XCTAssertEqual(app.navigator, Navigator(selected: "a"))
        XCTAssertEqual(app.screen, .login(id: "a"))
        XCTAssertNil(app.messages.current)
        XCTAssertEqual(core.removals, ["c"])
        try await closeInTime(app)
    }

    func testARemovalRunsOnBehindAnotherScreen() async throws {
        let core = FakeCore([FakeAccount("a"), FakeAccount("b"), FakeAccount("c")])
        let gate = Gate()
        core.onRemove { await gate.pass() }
        let app = try await started(core)
        try await confirmRemoval(of: "a", app)
        app.select("c")
        gate.open()
        try await gone("a", app)
        XCTAssertEqual(ids(app), ["b", "c"])
        // Where the person has gone stays.
        XCTAssertEqual(app.selectedAccount?.id, "c")
        app.openAddServer()
        XCTAssertEqual(app.screen, .addServer(cancellable: true))
        try await closeInTime(app)
    }

    func testAfterTheLastWorkspaceAnEmptyAddServerShows() async throws {
        let core = FakeCore([FakeAccount("a")])
        let gate = Gate()
        core.servers.onAdd { _ in
            await gate.pass()
            throw FfiError.Timeout
        }
        let app = try await started(core)
        // An add that is refused after its screen was left keeps its address and error.
        app.openAddServer()
        app.addServer.setAddress("https://chat.example.com")
        app.addServer.probe()
        try await waitUntil("found") { if case .found = app.addServer.phase { true } else { false } }
        app.addServer.add()
        app.back()
        gate.open()
        try await waitUntil("refused") { if case .edit(.some, _) = app.addServer.phase { true } else { false } }
        try await confirmRemoval(of: "a", app)
        try await gone("a", app)
        XCTAssertEqual(app.screen, .addServer(cancellable: false))
        XCTAssertEqual(app.addServer.phase, .edit(error: nil, adding: false))
        XCTAssertEqual(app.addServer.address, "")
        try await closeInTime(app)
    }

    /// Two removals at once: the second finds the list empty already.
    func testARemovalThatEmptiedNothingLeavesAddServerAlone() async throws {
        let core = FakeCore([FakeAccount("a"), FakeAccount("b")])
        let (first, second) = (Gate(), Gate())
        core.onRemove { await first.pass() }
        let app = try await started(core)
        try await confirmRemoval(of: "a", app)
        try await waitUntil("asked") { core.removals == ["a"] }
        core.onRemove { await second.pass() }
        app.select("b")
        try await confirmRemoval(of: "b", app)
        try await waitUntil("asked again") { core.removals == ["a", "b"] }
        // The core has dropped both when the first call returns.
        core.set([])
        first.open()
        try await gone("a", app)
        XCTAssertEqual(app.screen, .addServer(cancellable: false))
        app.addServer.setAddress("https://chat")
        second.open()
        try await gone("b", app)
        XCTAssertEqual(app.addServer.address, "https://chat")
        try await closeInTime(app)
    }

    /// "Add a workspace" was open over the last one.
    func testWhatIsTypedStaysWhenTheLastWorkspaceGoesBehindIt() async throws {
        let core = FakeCore([FakeAccount("a")])
        let gate = Gate()
        core.onRemove { await gate.pass() }
        let app = try await started(core)
        try await confirmRemoval(of: "a", app)
        app.openAddServer()
        app.addServer.setAddress("https://chat")
        gate.open()
        try await gone("a", app)
        XCTAssertEqual(app.screen, .addServer(cancellable: false))
        XCTAssertEqual(app.addServer.address, "https://chat")
        try await closeInTime(app)
    }

    func testAFailedAccountIsRemovedButNotSignedOut() async throws {
        let failed = AccountPhase.failed(error: ErrorInfo(kind: .internal, reason: nil))
        let app = try await started(FakeCore([FakeAccount("a", state: Records.state(phase: failed))]))
        app.leave.ask(.signOut, serverId: "a")
        XCTAssertNil(app.leave.ask)
        app.leave.ask(.remove, serverId: "a")
        XCTAssertNotNil(app.leave.ask)
        try await closeInTime(app)
    }

    func testAFailedRemovalIsAMessageAndTheWorkspaceStays() async throws {
        let core = FakeCore([FakeAccount("a"), FakeAccount("b")])
        core.onRemove { throw FfiError.Internal(reason: "x") }
        let app = try await started(core)
        app.select("b")
        try await confirmRemoval(of: "b", app)
        try await waitUntil("the message") { app.messages.current != nil }
        XCTAssertEqual(app.messages.current?.text, Sentences.text(FfiError.Internal(reason: "x")))
        XCTAssertEqual(ids(app), ["a", "b"])
        XCTAssertEqual(app.selectedAccount?.id, "b")
        XCTAssertEqual(app.removing, [])
        XCTAssertEqual(app.screen, .login(id: "b"))
        XCTAssertEqual(log.lines, ["workspace not removed: internal"])
        // It can be tried again.
        core.onRemove {}
        try await confirmRemoval(of: "b", app)
        try await gone("b", app)
        XCTAssertEqual(ids(app), ["a"])
        try await closeInTime(app)
    }

    func testCloseWaitsForARemovalAndDropsWhatItBrings() async throws {
        let core = FakeCore([FakeAccount("a")])
        let gate = Gate()
        core.onRemove {
            await gate.pass()
            throw FfiError.Timeout
        }
        let app = try await started(core)
        try await confirmRemoval(of: "a", app)
        try await waitUntil("asked") { core.removals == ["a"] }
        let closed = FakeLife.Outcome { await app.close() }
        try await quietWindow(0.1)
        XCTAssertNil(closed.value)
        gate.open()
        try await waitUntil("closed") { closed.value != nil }
        XCTAssertNil(app.messages.current)
        XCTAssertEqual(ids(app), ["a"])
        app.leave.ask(.signOut, serverId: "a")
        XCTAssertNil(app.leave.ask)
    }

    // The messages

    func testANoticeNamesItsWorkspaceByItsLabel() async throws {
        let (a, b) = (FakeAccount("a"), FakeAccount("b"))
        a.set(Records.info("a", name: "Chat"))
        b.set(Records.info("b", name: "Chat"))
        let app = try await started(FakeCore([a, b]))
        XCTAssertEqual(app.label(app.accounts[1]), "https://b.example.com")
        let error = ErrorInfo(kind: .network, reason: nil)
        // From a workspace that is not on screen.
        try b.notify(.loginFailed(error: error))
        try await waitUntil("the message") { app.messages.current != nil }
        XCTAssertEqual(
            app.messages.current?.text,
            L10n.mobile_notice_login_failed(error: Sentences.text(error), server: "https://b.example.com"))
        try await closeInTime(app)
    }

    func testTheResentCodeIsAMessage() async throws {
        let a = FakeAccount("a", state: Records.state(login: Records.login(prompt: Records.prompt())))
        let app = try await started(FakeCore([a]))
        await app.accounts[0].login.resendCode()
        XCTAssertEqual(app.messages.current?.text, L10n.login_tfa_resent)
        try await closeInTime(app)
    }
}
