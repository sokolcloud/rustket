import RustketCore
import XCTest

@testable import RustketKit

/// A saved account whose token the store cannot give yet, as before the first unlock of the phone.
@MainActor
final class WaitingForSecretsFlowTests: FlowTestCase {
    /// Signed in by an app before this one, whose store does not answer.
    private func waiting() async throws -> (account: AccountModel, mock: MockServer) {
        let mock = try await MockServer.start(scene: "empty")
        let id = try await phone.setUp(mock.url, rooms: []).account.id
        try await phone.stop()
        phone.store.failReads()
        try await phone.start()
        try await waitUntil("waiting") { phone.app.screen == .waitingForSecrets(id: id) }
        return (try XCTUnwrap(phone.app.selectedAccount), mock)
    }

    func testRetrySignsInOnceTheStoreAnswers() async throws {
        let (account, _) = try await waiting()
        account.reconnect()
        try await quietWindow()
        XCTAssertEqual(account.state.phase, .waitingForSecrets)
        XCTAssertTrue(phone.store.hasToken)
        phone.store.releaseReads()
        try await quietWindow()
        XCTAssertEqual(account.state.phase, .waitingForSecrets)
        account.reconnect()
        try await waitUntil("signed in", timeout: 30) { phone.app.screen == .home(id: account.id) }
    }

    func testASignOutThereLeavesNothingOnTheDevice() async throws {
        let (account, mock) = try await waiting()
        // The core cannot say whether a password waits, or says that none does.
        phone.app.leave.ask(.signOut, serverId: account.id)
        try await waitUntil("the answer") { phone.app.leave.ask?.step != .asking }
        phone.app.leave.goOn()
        try await waitUntil("signed out") { phone.app.screen == .login(id: account.id) && !account.signingOut }
        XCTAssertNil(phone.app.messages.current?.text.key)
        XCTAssertEqual(account.state.phase, .signedOut(reason: nil))
        // The token was never known: the server was not asked.
        let logouts = try await mock.count("POST", "/api/v1/logout")
        XCTAssertEqual(logouts, 0)
        try await waitUntil("nothing left on the device") { phone.store.secrets.isEmpty }
        account.reconnect()
        try await quietWindow()
        XCTAssertEqual(account.state.phase, .signedOut(reason: nil))
    }
}
