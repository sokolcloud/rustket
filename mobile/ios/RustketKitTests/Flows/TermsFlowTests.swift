import Foundation
import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class TermsFlowTests: FlowTestCase {
    /// A build that raises the terms' version: a person signed in under the old terms sees them
    /// again, and nothing reaches the server until they agree.
    func testRaisedTermsHoldASignedInAccount() async throws {
        let mock = try await MockServer.start(scene: "demo")
        let id = try await phone.setUp(mock.url, rooms: Self.demo).account.id
        try await phone.stop()
        try await mock.waitForSockets("none live") { $0.live == 0 }

        // The stored acceptance is now older than the build's version.
        let accepted = #"(?m)^accepted_terms = \d+$"#
        let config = phone.dirs.configText()
        XCTAssertNotNil(config.range(of: accepted, options: .regularExpression), config)
        try config.replacingOccurrences(of: accepted, with: "accepted_terms = 0", options: .regularExpression)
            .write(to: phone.dirs.configFile, atomically: true, encoding: .utf8)
        let requests = try await mock.requests().count

        try await phone.start()
        let app = phone.app!
        XCTAssertEqual(app.screen, .terms)
        let account = try XCTUnwrap(app.selectedAccount)
        XCTAssertEqual(account.id, id)
        // In front, then a trip to the background and back.
        try await waitUntil("suspended") { account.state.phase == .suspended }
        try await quietWindow()
        try await FakeLife.returns("the background") { await app.scene(.background)?.value }
        XCTAssertEqual(phone.core.count("suspend"), 1)
        app.scene(.active)
        try await quietWindow()
        XCTAssertEqual(app.screen, .terms)
        XCTAssertEqual(account.state.phase, .suspended)
        XCTAssertEqual(phone.core.count("resume"), 0)
        let held = try await (mock.requests().count, mock.sockets())
        XCTAssertEqual(held.0, requests)
        XCTAssertEqual(held.1, .init(opened: 1, live: 0))

        app.terms.accept()
        try await waitUntil("signed in") { app.screen == .home(id: id) && account.state.phase == .signedIn }
        try await waitUntil("online", timeout: 30) { account.state.connection == .online }
        try await mock.waitForSockets("one session") { $0 == .init(opened: 2, live: 1) }
        try await phone.loaded(account, holds: Self.demo)
        // No other session comes.
        try await quietWindow()
        let sockets = try await mock.sockets()
        XCTAssertEqual(sockets, .init(opened: 2, live: 1))
        XCTAssertEqual(phone.core.count("resume"), 1)
    }
}
