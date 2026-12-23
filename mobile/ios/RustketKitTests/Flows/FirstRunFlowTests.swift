import Foundation
import XCTest

@testable import RustketKit

/// A fresh install up to the room list and out again, on the mock and on a real server.
@MainActor
final class FirstRunFlowTests: FlowTestCase {
    private func freshInstall(_ url: String, rooms: Set<String>) async throws -> [String] {
        let (account, names) = try await phone.setUp(url, rooms: rooms)
        try await phone.signOut(account)
        return names
    }

    func testAFreshInstall() async throws {
        let mock = try await MockServer.start(scene: "demo")
        let names = try await freshInstall(mock.url, rooms: Self.demo)
        XCTAssertEqual(names.sorted(), Self.demo.sorted())
        let logouts = try await mock.count("POST", "/api/v1/logout")
        XCTAssertEqual(logouts, 1)
    }

    /// `dev/seed.sh` gives alice the room; the other tests change her rooms, so nothing is counted.
    func testLive() async throws {
        let url = try orSkip(
            ProcessInfo.processInfo.environment["RUSTKET_TEST_SERVER"], "RUSTKET_TEST_SERVER is not set")
        _ = try await freshInstall(url, rooms: ["dev-public"])
    }
}
