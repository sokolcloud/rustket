import RustketCore
import XCTest

@testable import RustketKit

/// Links that the system hands to the app.
@MainActor
final class LinkTests: XCTestCase {
    private let log = FakeLog()
    private let (a, b) = (FakeAccount("a"), FakeAccount("b"))

    /// The parts of the link that no log line may have; all invented.
    private let linkParts = ["rocketchat", "chat.invented.example", "inventedToken0123", "inventedUser45"]
    private var link: String {
        "\(linkParts[0])://auth?host=\(linkParts[1])&token=\(linkParts[2])&userId=\(linkParts[3])"
    }

    override func tearDown() async throws {
        for part in linkParts {
            XCTAssertFalse(log.lines.contains { $0.contains(part) }, "a part of the link in the log")
        }
    }

    private func model(_ core: FakeCore) -> AppModel {
        let log = log
        return AppModel(core: core, log: { log.write($0) })
    }

    private func started(_ core: FakeCore) async throws -> AppModel {
        let app = model(core)
        app.launch()
        try await waitUntil("started") { app.lifecycle.state == .started }
        return app
    }

    /// Hands over the link and waits until the answer shows: `shows`; nil: nothing may happen.
    private func open(
        _ app: AppModel, _ core: FakeCore, until shows: @autoclosure @MainActor () -> Bool? = nil,
        _ answer: @escaping @Sendable () throws -> LinkOutcome
    ) async throws {
        let before = core.links.count
        core.onLink { _ in try answer() }
        app.handleLink(link)
        try await waitUntil("the link") { core.links.count == before + 1 }
        if shows() == nil { return try await quietWindow(0.05) }
        try await waitUntil("the answer") { shows() == true }
    }

    // The terms and the start

    func testALinkIsDroppedInEveryPhaseOfTheTerms() async throws {
        let core = FakeCore([a], pending: true)
        let saving = Gate()
        core.holdTerms(at: saving)
        let app = model(core)
        let pending = "link dropped: the terms are pending"
        // Before the start.
        app.handleLink(link)
        app.launch()
        try await waitUntil("started") { app.lifecycle.state == .started }
        app.handleLink(link)
        app.terms.accept()
        try await waitUntil("saving") { core.termsSaves == 1 }
        app.handleLink(link)
        XCTAssertEqual(log.lines, [pending, pending, pending])
        saving.open()
        try await waitUntil("accepted") { app.screen == .login(id: "a") }
        // Not kept: the acceptance brings nothing of it back.
        try await quietWindow(0.05)
        XCTAssertEqual(core.links.count, 0)
        try await open(app, core, until: app.screen == .addServer(cancellable: true)) {
            .offerAddServer(url: "https://x.example.com")
        }
        XCTAssertEqual(app.screen, .addServer(cancellable: true))
        XCTAssertEqual(log.lines.count, 3)
        try await closeInTime(app)
    }

    func testALinkBeforeTheStartWaitsForIt() async throws {
        let core = FakeCore([a, b])
        let gate = Gate()
        core.life.hold(.start, at: gate)
        core.onLink { _ in .openRoom(serverId: "b", rid: "R", path: nil, messageId: nil) }
        let app = model(core)
        app.launch()
        app.handleLink(link)
        try await quietWindow(0.05)
        XCTAssertEqual(core.links.count, 0)
        gate.open()
        try await waitUntil("the room's workspace") { app.navigator.selected == "b" }
        XCTAssertTrue(core.links == [link], "another link")
        XCTAssertEqual(log.lines, [])
        try await closeInTime(app)
    }

    /// Whatever comes behind it before the start, as long as that leads nowhere.
    func testALinkToARoomBeforeTheStartIsNotLostBehindAnother() async throws {
        let core = FakeCore([a, b])
        let gate = Gate()
        core.life.hold(.start, at: gate)
        core.onLink { link in
            link.hasSuffix("room") ? .openRoom(serverId: "b", rid: "R", path: nil, messageId: nil) : .ignored
        }
        let app = model(core)
        app.launch()
        app.handleLink("rocketchat://room")
        app.handleLink("rocketchat://other")
        gate.open()
        try await waitUntil("both") { core.links.count == 2 && app.browser.linksUnderWay == 0 }
        XCTAssertEqual(app.navigator.selected, "b")
        try await closeInTime(app)
    }

    func testALinkThatWaitedGoesWithTheClosedApp() async throws {
        let core = FakeCore([a])
        let gate = Gate()
        core.life.hold(.start, at: gate)
        let app = model(core)
        app.launch()
        app.handleLink(link)
        try await waitUntil("the start") { core.life.calls.contains("start") }
        gate.open()
        try await closeInTime(app)
        try await quietWindow(0.05)
        XCTAssertEqual(core.links.count, 0)
        app.handleLink(link)
        try await quietWindow(0.05)
        XCTAssertEqual(core.links.count, 0)
        XCTAssertEqual(log.lines, [])
    }

    // What it leads to

    func testAnUnknownServerFillsInAddAWorkspace() async throws {
        let core = FakeCore([a])
        let app = try await started(core)
        try await open(app, core, until: app.screen == .addServer(cancellable: true)) {
            .offerAddServer(url: "https://x.example.com")
        }
        XCTAssertEqual(app.screen, .addServer(cancellable: true))
        XCTAssertEqual(app.addServer.address, "https://x.example.com")
        XCTAssertEqual(app.addServer.linkNotice, L10n.mobile_add_server_link_notice(server: "https://x.example.com"))
        XCTAssertEqual(core.servers.probed, [])
        XCTAssertTrue(app.back())
        XCTAssertNil(app.addServer.linkNotice)
        app.openAddServer()
        XCTAssertNil(app.addServer.linkNotice)
        XCTAssertEqual(app.addServer.address, "")
        try await closeInTime(app)
    }

    func testAnAddUnderWayIsLeftAlone() async throws {
        let core = FakeCore([a])
        let gate = Gate()
        core.servers.onAdd { _ in
            await gate.pass()
            throw FfiError.Timeout
        }
        let app = try await started(core)
        app.openAddServer()
        app.addServer.setAddress("https://chat.example.com")
        app.addServer.probe()
        try await waitUntil("found") { if case .found = app.addServer.phase { true } else { false } }
        app.addServer.add()
        XCTAssertTrue(app.back())
        try await open(app, core) { .offerAddServer(url: "https://x.example.com") }
        XCTAssertEqual(app.screen, .login(id: "a"))
        XCTAssertNil(app.addServer.linkNotice)
        XCTAssertEqual(app.addServer.address, "https://chat.example.com")
        gate.open()
        try await closeInTime(app)
    }

    func testAnotherAddressOfAKnownServerOnlyWarns() async throws {
        let core = FakeCore([a, b])
        let app = try await started(core)
        for id in 1...2 {
            try await open(app, core, until: app.warning?.id == id) {
                .otherOrigin(serverId: "b", url: "http://b.example.com")
            }
            let warning = try XCTUnwrap(app.warning)
            XCTAssertEqual(warning.id, id)
            XCTAssertEqual(warning.title, L10n.deeplink_other_origin_title)
            XCTAssertEqual(
                warning.body,
                L10n.deeplink_other_origin_body(link: "http://b.example.com", server: "https://b.example.com"))
        }
        XCTAssertEqual(app.navigator, Navigator())
        XCTAssertNil(app.messages.current)
        app.dismissWarning()
        XCTAssertNil(app.warning)
        try await closeInTime(app)
    }

    func testMessagesAndNothing() async throws {
        let core = FakeCore([a, b])
        let app = try await started(core)
        try await open(app, core) { .ignored }
        XCTAssertEqual(app.navigator, Navigator())
        XCTAssertNil(app.messages.current)
        let told: [(LinkOutcome, String, selected: String?)] = [
            (.unsupported, "app.url_refused", nil),
            (.authError(serverId: "b", reason: "denied"), "mobile.link.auth_error", "b"),
            (.loginCancelled(serverId: "a"), "deeplink.duplicate_token", "a"),
        ]
        for (outcome, key, selected) in told {
            try await open(app, core, until: app.messages.current != nil) { outcome }
            XCTAssertEqual(app.messages.current?.text.key, key)
            app.messages.close(try XCTUnwrap(app.messages.current).id)
            XCTAssertEqual(app.navigator.selected, selected)
        }
        XCTAssertEqual(a.calls, ["setObserver"])
        try await closeInTime(app)
    }

    /// The observer has not brought the state yet when the call returns.
    func testTheStateOfALinkIsReadBeforeItsAccountIsShown() async throws {
        let core = FakeCore([a, b])
        let app = try await started(core)
        try await open(app, core, until: app.navigator.selected == "b") { [b] in
            b.show(Records.login(browser: .deepLink, confirmation: Records.confirmation(server: "b")))
            return .confirmAccount(confirmation: Records.confirmation(server: "b"))
        }
        XCTAssertEqual(app.navigator.selected, "b")
        XCTAssertNotNil(app.selectedAccount?.state.login?.confirmation)
        try await closeInTime(app)
    }

    func testALinkRefusedForGoodEndsTheOnlyPendingSignIn() async throws {
        let window = FakeWindow()
        let core = FakeCore([b, a])
        let log = log
        let app = AppModel(core: core, window: window, log: { log.write($0) })
        app.launch()
        app.scene(.active)
        try await waitUntil("started") { app.lifecycle.state == .started }
        app.select("a")
        a.onBegin { [a] _ in
            a.show(Records.login(browser: .polling))
            return Records.request()
        }
        await app.accounts[1].login.begin(nil)
        window.finish(.closed)
        app.select("b")
        // For now, then for good.
        try await open(app, core, until: app.messages.current != nil) { throw FfiError.Timeout }
        XCTAssertNotNil(app.accounts[1].login.browser)
        XCTAssertEqual(app.navigator.selected, "b")
        try await open(app, core, until: app.navigator.selected == "a") {
            throw FfiError.Unauthorized(rejection: .invalidCredentials)
        }
        XCTAssertNil(app.accounts[1].login.browser)
        XCTAssertEqual(a.calls.last, "cancel")
        XCTAssertEqual(app.navigator.selected, "a")
        app.messages.close(try XCTUnwrap(app.messages.current).id)
        XCTAssertEqual(app.messages.current?.text.key, "mobile.link.browser_login_failed")
        XCTAssertEqual(log.lines, ["link failed: timeout", "link failed: unauthorized"])
        try await closeInTime(app)
    }
}
