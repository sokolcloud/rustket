import RustketCore
import XCTest

@testable import RustketKit

/// Two links; the older one is answered when the newer one has led somewhere.
@MainActor
final class LateLinkTests: XCTestCase {
    private let log = FakeLog()
    private let (a, b) = (FakeAccount("a"), FakeAccount("b"))
    private let window = FakeWindow()
    private var core: FakeCore!
    private var app: AppModel!

    override func setUp() async throws {
        core = FakeCore([a, b])
        app = AppModel(core: core, window: window, log: { [log] in log.write($0) })
        window.goesOnClose = false
        app.launch()
        app.scene(.active)
        try await waitUntil("started") { app.lifecycle.state == .started }
    }

    override func tearDown() async throws {
        try await closeInTime(app)
        app = nil
    }

    private var message: String? { app.messages.current?.text.key }

    private func warning(_ id: String, _ host: String) -> LinkOutcome {
        .otherOrigin(serverId: id, url: "http://\(host).example.com")
    }

    /// Returns once both are answered, the older one last; `between` runs before that.
    private func follow(
        older: @escaping @Sendable () throws -> LinkOutcome, newer: LinkOutcome,
        _ between: () async throws -> Void = {}
    ) async throws {
        let gate = Gate()
        core.onLink { link in
            guard link.hasSuffix("1") else { return newer }
            await gate.pass()
            return try older()
        }
        app.handleLink("rocketchat://1")
        try await waitUntil("the first") { core.links.count == 1 }
        app.handleLink("rocketchat://2")
        try await waitUntil("the second") { core.links.count == 2 && app.browser.linksUnderWay == 1 }
        try await between()
        gate.open()
        try await waitUntil("both") { app.browser.linksUnderWay == 0 }
    }

    func testAWarning() async throws {
        let warning = warning("a", "old")
        try await follow(older: { warning }, newer: .authError(serverId: "b", reason: "x"))
        XCTAssertNotNil(app.warning)
        XCTAssertEqual(app.selectedAccount?.id, "b")
    }

    /// The one that nobody has read yet stays.
    func testAWarningAfterANewerOne() async throws {
        let old = warning("a", "old")
        var id: Int?
        try await follow(older: { old }, newer: warning("b", "new"), { id = app.warning?.id })
        XCTAssertNotNil(id)
        XCTAssertEqual(app.warning?.id, id)
    }

    /// The person has asked for a sign-in in the browser since: its window opens.
    func testAWarningUnderASignInInTheBrowser() async throws {
        let begin = Gate()
        a.onBegin { [a] _ in
            await begin.pass()
            a.show(Records.login(browser: .polling))
            return Records.request()
        }
        let login = app.accounts[0].login
        var run: Task<Void, Never>?
        let old = warning("b", "old")
        let taps = {
            run = Task { await login.begin(nil) }
            try await waitUntil("the call") { self.a.begun.count == 1 }
        }
        try await follow(older: { old }, newer: .authError(serverId: "a", reason: "x"), taps)
        XCTAssertNil(app.warning)
        begin.open()
        await run?.value
        XCTAssertTrue(app.browser.isUp)
        window.finish(.closed)
    }

    func testASignIn() async throws {
        try await follow(
            older: { .login(serverId: "a", outcome: .signedIn) }, newer: .authError(serverId: "b", reason: "x"))
        XCTAssertEqual(message, "mobile.link.auth_error")
        app.messages.close(try XCTUnwrap(app.messages.current).id)
        XCTAssertEqual(message, "mobile.notice.workspace_ready")
        XCTAssertEqual(app.selectedAccount?.id, "b")
    }

    /// Of the workspace that is selected, but under the page of a new one.
    func testASignInUnderANewWorkspace() async throws {
        try await follow(
            older: { .confirmAccount(confirmation: Records.confirmation()) },
            newer: .offerAddServer(url: "https://x.example.com"))
        XCTAssertEqual(app.selectedAccount?.id, "a")
        XCTAssertEqual(app.screen, .addServer(cancellable: true))
        XCTAssertEqual(message, "mobile.notice.workspace_ready")
    }

    /// It was the one of the sign-in in the browser, and is no good.
    func testASignInThatHasFailed() async throws {
        a.onBegin { [a] _ in
            a.show(Records.login(browser: .polling))
            return Records.request(Records.page, .polling)
        }
        await app.accounts[0].login.begin(nil)
        window.finish(.closed)
        XCTAssertFalse(app.isInBrowser)
        let before = a.calls.filter { $0 == "cancel" }.count
        try await follow(
            older: { throw FfiError.InvalidArgument(reason: "x") },
            newer: .openRoom(serverId: "b", rid: "r", path: nil, messageId: nil))
        try await waitUntil("cancelled") { a.calls.filter { $0 == "cancel" }.count == before + 1 }
        XCTAssertNotNil(message)
        XCTAssertEqual(app.selectedAccount?.id, "b")
        _ = log.taken()
    }
}
