import XCTest

@testable import RustketKit

/// The end of a flow that stopped between its sign-in and its sign-out.
@MainActor
final class CleanUpFlowTests: FlowTestCase {
    private func signedIn() async throws -> MockServer {
        let mock = try await MockServer.start(scene: "empty")
        try await phone.setUp(mock.url, rooms: [])
        return mock
    }

    private func assertSignedOut(_ mock: MockServer) async throws {
        try await phone.remove()
        let logouts = try await mock.count("POST", "/api/v1/logout")
        XCTAssertEqual(logouts, 1)
    }

    func testASignedInAccountIsSignedOut() async throws {
        try await assertSignedOut(try await signedIn())
    }

    func testASuspendedAccountIsSignedOut() async throws {
        let mock = try await signedIn()
        let app = phone.app!
        try await FakeLife.returns("the background") { await app.scene(.background)?.value }
        try await waitUntil("suspended") { app.selectedAccount?.state.phase == .suspended }
        try await assertSignedOut(mock)
    }
}
