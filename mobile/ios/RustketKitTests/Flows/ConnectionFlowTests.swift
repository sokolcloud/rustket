import RustketCore
import XCTest

@testable import RustketKit

/// The live connection through the background, a revoked token and a server that is away.
@MainActor
final class ConnectionFlowTests: FlowTestCase {
    private var mock: MockServer!

    /// Signed in with one live socket.
    private func online() async throws -> AccountModel {
        mock = try await MockServer.start(scene: "empty")
        let account = try await phone.setUp(mock.url, rooms: []).account
        try await waitUntil("online", timeout: 30) { account.state.connection == .online }
        try await mock.waitForSockets("one") { $0 == .init(opened: 1, live: 1) }
        return account
    }

    func testTheBackgroundHasNoSocketAndTheWayBackOne() async throws {
        let account = try await online()
        let app = phone.app!
        try await FakeLife.returns("the background") { await app.scene(.background)?.value }
        try await mock.waitForSockets("none live") { $0.live == 0 }
        try await waitUntil("suspended") { account.state.phase == .suspended }
        XCTAssertEqual(app.screen, .home(id: account.id))
        app.scene(.active)
        try await waitUntil("online again", timeout: 30) { account.state.connection == .online }
        try await mock.waitForSockets("one live, two in all") { $0 == .init(opened: 2, live: 1) }
        XCTAssertEqual(account.state.phase, .signedIn)
        // No third one comes.
        try await quietWindow()
        let sockets = try await mock.sockets()
        XCTAssertEqual(sockets, .init(opened: 2, live: 1))
        XCTAssertEqual(phone.core.count("resume"), 2)
    }

    func testARevokedTokenSignsOutWithAReason() async throws {
        let account = try await online()
        try await mock.revoke()
        try await mock.kill()
        try await waitUntil("signed out", timeout: 30) {
            if case .signedOut(.some) = account.state.phase { true } else { false }
        }
        XCTAssertEqual(phone.app.screen, .login(id: account.id))
    }

    func testAServerThatWasAwayIsReconnected() async throws {
        let account = try await online()
        try await mock.refuse(true)
        try await mock.kill()
        // The first attempt is announced before it is made; the second says that one was refused.
        try await waitUntil("a second attempt", timeout: 30) {
            if case .reconnecting(let attempt, _, _) = account.state.connection { attempt >= 2 } else { false }
        }
        XCTAssertEqual(phone.app.screen, .home(id: account.id))
        try await mock.refuse(false)
        try await waitUntil("online again", timeout: 30) { account.state.connection == .online }
        try await mock.waitForSockets("one live") { $0.live == 1 }
    }
}
