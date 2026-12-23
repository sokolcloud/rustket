import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class AppModelTests: XCTestCase {
    private typealias Outcome = FakeLife.Outcome

    private let log = FakeLog()
    private let begun = ["beginSuspended", "start"]

    private func model(_ core: FakeCore) -> AppModel {
        let log = log
        return AppModel(core: core, log: { log.write($0) })
    }

    /// Launched, its start over.
    private func started(_ core: FakeCore) async throws -> AppModel {
        let app = model(core)
        app.launch()
        try await waitUntil("started") { app.lifecycle.state == .started && core.life.calls.count >= begun.count }
        return app
    }

    private func add(_ app: AppModel) async throws {
        app.openAddServer()
        app.addServer.setAddress("https://chat.example.com")
        app.addServer.probe()
        try await waitUntil("found") { if case .found = app.addServer.phase { true } else { false } }
        app.addServer.add()
    }

    private func ids(_ app: AppModel) -> [String] { app.accounts.map(\.id) }

    // The accounts

    func testTheAccountsComeInTheCoresOrderAfterTheStart() async throws {
        let core = FakeCore([FakeAccount("b"), FakeAccount("a")])
        let app = model(core)
        XCTAssertEqual(ids(app), [])
        XCTAssertNil(app.selectedAccount)
        app.launch()
        try await waitUntil("started") { app.lifecycle.state == .started }
        XCTAssertEqual(ids(app), ["b", "a"])
        XCTAssertEqual(app.selectedAccount?.id, "b")
        try await closeInTime(app)
    }

    func testAnAddedServerIsSelectedAndTheOtherModelsStay() async throws {
        let (a, b, new) = (FakeAccount("a"), FakeAccount("b"), FakeAccount("new"))
        let core = FakeCore([a, b])
        let app = try await started(core)
        let before = app.accounts
        core.servers.onAdd { _ in
            core.set([a, new, b])
            return new
        }
        // The calls that the add returned are used: asking for the account would throw.
        core.breakAccount("new")
        try await add(app)
        XCTAssertEqual(app.screen, .addServer(cancellable: true))
        try await waitUntil("added") { app.accounts.count == 3 }
        XCTAssertEqual(ids(app), ["a", "new", "b"])
        XCTAssertTrue(app.accounts[0] === before[0])
        XCTAssertTrue(app.accounts[2] === before[1])
        XCTAssertEqual(app.navigator, Navigator(selected: "new"))
        XCTAssertEqual(app.selectedAccount?.id, "new")
        XCTAssertEqual(app.screen, .login(id: "new"))
        XCTAssertEqual(log.lines, [])
        try await closeInTime(app)
    }

    func testAnAccountTheCoreNoLongerHasIsClosed() async throws {
        let (gone, new) = (FakeAccount("gone"), FakeAccount("new"))
        let core = FakeCore([gone])
        let app = try await started(core)
        XCTAssertNotNil(gone.observer)
        core.servers.onAdd { _ in
            core.set([])
            return new
        }
        try await add(app)
        try await waitUntil("added") { ids(app) == ["new"] }
        XCTAssertNil(gone.observer)
        XCTAssertNotNil(new.observer)
        try await closeInTime(app)
    }

    func testAnAccountThatThrowsIsLeftOut() async throws {
        let core = FakeCore([FakeAccount("a"), FakeAccount("bad"), FakeAccount("b")])
        core.breakAccount("bad")
        let app = try await started(core)
        XCTAssertEqual(ids(app), ["a", "b"])
        XCTAssertEqual(log.lines, ["account left out: unknownServer"])
        try await closeInTime(app)
    }

    // The screen and the ways between

    func testTheScreenOfAFreshInstall() async throws {
        let core = FakeCore(pending: true)
        core.life.failNext(.start, with: NoFfiError())
        let app = model(core)
        XCTAssertEqual(app.screen, .starting)
        app.launch()
        let sentence = L10n.mobile_app_start_failed(error: LocalizedText(key: "app.error", args: []))
        try await waitUntil("failed") { app.screen == .startFailed(sentence) }
        app.lifecycle.retryStart()
        XCTAssertEqual(app.screen, .starting)
        try await waitUntil("the terms") { app.screen == .terms }
        app.terms.accept()
        // The first server has no way back.
        try await waitUntil("accepted") { app.screen == .addServer(cancellable: false) }
        XCTAssertFalse(app.back())
        let account = FakeAccount("a")
        core.servers.onAdd { _ in account }
        try await add(app)
        try await waitUntil("added") { app.screen == .login(id: "a") }
        await app.selectedAccount?.signIn(user: "alice", password: "secret")
        XCTAssertEqual(app.screen, .home(id: "a"))
        try await closeInTime(app)
    }

    func testSelectAndBack() async throws {
        let core = FakeCore([FakeAccount("a"), FakeAccount("b")])
        let app = try await started(core)
        XCTAssertFalse(app.back())
        app.select("nobody")
        XCTAssertEqual(app.navigator, Navigator())
        app.openAddServer()
        app.addServer.setAddress("https://chat")
        XCTAssertEqual(app.screen, .addServer(cancellable: true))
        XCTAssertTrue(app.back())
        XCTAssertEqual(app.addServer.address, "")
        XCTAssertEqual(app.screen, .login(id: "a"))
        // Going to an account leaves "add server" too.
        app.openAddServer()
        app.addServer.setAddress("https://chat")
        app.select("b")
        XCTAssertEqual(app.navigator, Navigator(selected: "b"))
        XCTAssertEqual(app.addServer.address, "")
        XCTAssertEqual(app.selectedAccount?.id, "b")
        try await closeInTime(app)
    }

    func testAnAddRefusedAfterTheScreenWasLeftIsNotShownLater() async throws {
        let core = FakeCore([FakeAccount("a")])
        let gate = Gate()
        core.servers.onAdd { _ in
            await gate.pass()
            throw FfiError.Timeout
        }
        let app = try await started(core)
        try await add(app)
        // The add goes on: the screen opened again meanwhile still shows it.
        XCTAssertTrue(app.back())
        app.openAddServer()
        guard case .found(_, adding: true) = app.addServer.phase else { return XCTFail("not adding") }
        XCTAssertTrue(app.back())
        gate.open()
        try await waitUntil("refused") { if case .edit = app.addServer.phase { true } else { false } }
        XCTAssertEqual(app.screen, .login(id: "a"))
        app.openAddServer()
        XCTAssertEqual(app.addServer.phase, .edit(error: nil, adding: false))
        XCTAssertEqual(app.addServer.address, "")
        // Asked for again while it is open: what was typed stays.
        app.addServer.setAddress("https://chat")
        app.openAddServer()
        XCTAssertEqual(app.addServer.address, "https://chat")
        try await closeInTime(app)
    }

    func testWhileTheTermsArePendingNothingMovesAndTheOutsideIsDropped() async throws {
        let core = FakeCore([FakeAccount("a"), FakeAccount("b")], pending: true)
        let app = try await started(core)
        app.select("b")
        app.openAddServer()
        XCTAssertEqual(app.navigator, Navigator())
        XCTAssertFalse(app.fromOutside("link"))
        XCTAssertEqual(log.lines, ["link dropped: the terms are pending"])
        app.terms.accept()
        try await waitUntil("accepted") { app.screen == .login(id: "a") }
        XCTAssertTrue(app.fromOutside("link"))
        XCTAssertEqual(log.lines.count, 1)
        app.select("b")
        XCTAssertEqual(app.navigator, Navigator(selected: "b"))
        try await closeInTime(app)
    }

    /// The config could not be opened when the app model was made: the terms accepted long ago read as
    /// pending until the core has started.
    func testTermsThatCouldNotBeReadAtFirstAreReadAgainOnceStarted() async throws {
        let core = FakeCore([FakeAccount("a")], pending: true)
        let gate = Gate()
        core.life.hold(.start, at: gate)
        let app = model(core)
        XCTAssertTrue(app.terms.state.pending)
        app.launch()
        app.scene(.active)
        try await waitUntil("the start") { core.life.calls == begun }
        core.set(pending: false)
        XCTAssertTrue(app.terms.state.pending)
        gate.open()
        try await waitUntil("started") { app.screen != .starting }
        XCTAssertEqual(app.screen, .login(id: "a"))
        XCTAssertEqual(app.terms.state, TermsState(pending: false))
        // The move to the front, made before the start, resumes without a tap.
        try await waitUntil("resumed") { core.life.calls.count > begun.count }
        XCTAssertEqual(core.life.calls, begun + ["resume"])
        XCTAssertEqual(core.termsSaves, 0)
        try await closeInTime(app)
    }

    // Links

    /// The parts of the link that no log line may have; all invented.
    private let linkParts = ["rocketchat", "chat.invented.example", "inventedToken0123", "inventedUser45"]
    private var link: String {
        "\(linkParts[0])://auth?host=\(linkParts[1])&token=\(linkParts[2])&userId=\(linkParts[3])"
    }

    /// What the core and its account were asked for so far.
    private func asked(_ core: FakeCore, _ account: FakeAccount) -> [[String]] {
        [
            core.life.calls, core.servers.probed, core.servers.added, account.calls,
            ["\(core.termsSaves) \(core.settingsRead) \(core.networkReports)"],
        ]
    }

    private func assertNoPartOfTheLinkIsLogged(line: UInt = #line) {
        for part in linkParts {
            XCTAssertFalse(log.lines.contains { $0.contains(part) }, part, line: line)
        }
    }

    func testALinkIsDroppedWhileTheTermsArePendingAndAfter() async throws {
        let account = FakeAccount("a")
        let core = FakeCore([account], pending: true)
        let app = try await started(core)
        var before = asked(core, account)
        app.handleLink(link)
        let pending = "link dropped: the terms are pending"
        XCTAssertEqual(log.lines, [pending])
        XCTAssertEqual(asked(core, account), before)

        app.terms.accept()
        try await waitUntil("accepted") { app.screen == .login(id: "a") }
        // Not kept: the acceptance brings nothing of it back.
        XCTAssertEqual(log.lines, [pending])
        before = asked(core, account)
        app.handleLink(link)
        XCTAssertEqual(log.lines, [pending, "link dropped: no screen for it yet"])
        XCTAssertEqual(asked(core, account), before)
        XCTAssertEqual(app.navigator, Navigator())
        XCTAssertEqual(app.addServer.address, "")
        assertNoPartOfTheLinkIsLogged()
        try await closeInTime(app)
    }

    func testALinkAfterTheCloseDoesNothing() async throws {
        let account = FakeAccount("a")
        let core = FakeCore([account])
        let app = try await started(core)
        try await closeInTime(app)
        let before = asked(core, account)
        app.handleLink(link)
        XCTAssertEqual(log.lines, [])
        XCTAssertEqual(asked(core, account), before)
        assertNoPartOfTheLinkIsLogged()
    }

    // The scene, the network, the settings

    func testTheSceneMovesTheCoreInOrder() async throws {
        let core = FakeCore()
        let app = try await started(core)
        let gate = Gate()
        core.life.hold(.suspend, at: gate)
        XCTAssertNil(app.scene(.active))
        XCTAssertNil(app.scene(.inactive))
        XCTAssertNil(app.scene(.active))
        let task = try XCTUnwrap(app.scene(.background))
        XCTAssertNil(app.scene(.background))
        app.scene(.active)
        let done = Outcome { await task.value }
        let moved = begun + ["resume", "suspend"]
        try await waitUntil("the suspend") { core.life.calls.count >= moved.count }
        XCTAssertEqual(core.life.calls, moved)
        XCTAssertNil(done.value)
        gate.open()
        try await waitUntil("the background's task") { done.value != nil }
        let back = moved + ["resume"]
        try await waitUntil("back in front") { core.life.calls.count >= back.count }
        XCTAssertEqual(core.life.calls, back)
        try await closeInTime(app)
    }

    func testTheAcceptanceInFrontResumes() async throws {
        let core = FakeCore(pending: true)
        let app = try await started(core)
        app.scene(.active)
        // A trip to the background shows that the move to the front was handled.
        await app.scene(.background)?.value
        XCTAssertEqual(core.life.calls, begun + ["suspend"])
        app.scene(.active)
        app.terms.accept()
        let resumed = begun + ["suspend", "resume"]
        try await waitUntil("resumed") { core.life.calls.count >= resumed.count }
        XCTAssertEqual(core.life.calls, resumed)
        try await closeInTime(app)
    }

    func testTheNetworkAndTheSettingsGoThrough() async throws {
        let core = FakeCore()
        let app = model(core)
        core.set(.thai)
        XCTAssertEqual(app.settings.language, .thai)
        // As the app does, from the queue of the system's announcements.
        let reporter = NetworkReporter<Int>(initial: 1) { app.networkChanged(online: $0) }
        await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
            DispatchQueue.global().async {
                reporter.lost(1)
                reporter.available(1)
                done.resume()
            }
        }
        XCTAssertEqual(core.networkReports, [false, true])
        try await closeInTime(app)
    }

    // The end

    func testCloseEndsEverythingAndLaterCallsDoNothing() async throws {
        let (a, b) = (FakeAccount("a"), FakeAccount("b"))
        let core = FakeCore([a, b])
        let app = try await started(core)
        app.select("b")
        core.set(.russian)
        XCTAssertEqual(app.settings.language, .russian)
        try await closeInTime(app)
        XCTAssertNil(a.observer)
        XCTAssertNil(b.observer)
        core.set(.thai)
        let (calls, reads) = (core.life.calls, core.settingsRead)
        app.launch()
        app.lifecycle.retryStart()
        XCTAssertNil(app.scene(.active))
        XCTAssertNil(app.scene(.background))
        app.networkChanged(online: true)
        app.select("a")
        app.openAddServer()
        XCTAssertFalse(app.back())
        XCTAssertFalse(app.fromOutside("link"))
        app.addServer.setAddress("https://chat")
        app.addServer.probe()
        await app.accounts[0].signIn(user: "alice", password: "secret")
        try await closeInTime(app)
        XCTAssertEqual(core.life.calls, calls)
        XCTAssertEqual(core.networkReports, [])
        XCTAssertEqual(app.navigator, Navigator(selected: "b"))
        XCTAssertEqual(app.settings.language, .russian)
        XCTAssertEqual(core.settingsRead, reads)
        XCTAssertEqual(core.servers.probed, [])
        XCTAssertEqual(a.signIns, [])
        XCTAssertEqual(log.lines, [])
    }

    func testCloseWaitsForACallUnderWayAndLetsGoOfTheCore() async throws {
        let (gate, account) = (Gate(), FakeAccount("a"))
        account.onLogin { _, _ in
            await gate.pass()
            return .signedIn
        }
        var core: FakeCore? = FakeCore([account])
        let held = FakeLife.Weak(object: core)
        let app = try await started(try XCTUnwrap(core))
        core = nil
        // Outlives the close and holds the app model, not the core.
        let reporter = NetworkReporter<Int>(initial: 1) { app.networkChanged(online: $0) }
        let signIn = Outcome { await app.accounts[0].signIn(user: "alice", password: "secret") }
        try await waitUntil("the sign-in") { account.signIns.count == 1 }
        let first = Outcome { await app.close() }
        let second = Outcome { await app.close() }
        // The observer goes at once, the end waits.
        try await waitUntil("closing") { account.observer == nil }
        try await quietWindow(0.2)
        XCTAssertNil(first.value)
        XCTAssertNil(second.value)
        gate.open()
        try await waitUntil("both closed") { first.value != nil && second.value != nil }
        try await waitUntil("the core gone") { held.object == nil }
        reporter.lost(1)
        try await waitUntil("the sign-in's end") { signIn.value != nil }
        XCTAssertEqual(account.signIns, ["alice"])
    }

    func testCloseWaitsForTheDriversLoop() async throws {
        let core = FakeCore()
        let gate = Gate()
        core.life.hold(.start, at: gate)
        let app = model(core)
        app.launch()
        try await waitUntil("the start") { core.life.calls.count == 2 }
        let done = Outcome { await app.close() }
        try await quietWindow(0.2)
        XCTAssertNil(done.value)
        gate.open()
        try await waitUntil("closed") { done.value != nil }
        XCTAssertEqual(app.accounts.count, 0)
        XCTAssertEqual(app.lifecycle.state, .starting)
    }

    func testTheModelIsNotHeldByItsClosures() async throws {
        let core = FakeCore([FakeAccount("a")])
        var app: AppModel? = try await started(core)
        let held = FakeLife.Weak(object: app)
        try await closeInTime(try XCTUnwrap(app))
        app = nil
        try await waitUntil("the model gone") { held.object == nil }
    }
}
