import RustketCore
import XCTest

@testable import RustketKit

/// Signing out and removing a workspace, with and without an encryption password that was not saved.
@MainActor
final class LeavingFlowTests: FlowTestCase {
    /// Signed in; the core has made keys and a password for them.
    private func withNewKeys() async throws -> (account: AccountModel, mock: MockServer) {
        let mock = try await MockServer.start(scene: "new-keys")
        let account = try await phone.setUp(mock.url, user: "maya", password: "maya-pass", rooms: []).account
        try await waitUntil("the unsaved password", timeout: 30) { account.state.encryption == .passphraseToSave }
        return (account, mock)
    }

    func testASignOutWarnsOfAnUnsavedPassword() async throws {
        let (account, mock) = try await withNewKeys()
        let kept = phone.store.secrets.count
        try await phone.leave(.signOut, account, reaches: .warning)
        phone.app.leave.cancel()
        XCTAssertEqual(account.state.phase, .signedIn)
        XCTAssertEqual(account.state.encryption, .passphraseToSave)
        XCTAssertEqual(phone.store.secrets.count, kept)
        try await phone.leave(.signOut, account, reaches: .warning)
        phone.app.leave.goOn()
        try await waitUntil("signed out") { phone.app.screen == .login(id: account.id) && !account.signingOut }
        XCTAssertNil(phone.app.messages.current?.text.key)
        let logouts = try await mock.count("POST", "/api/v1/logout")
        XCTAssertEqual(logouts, 1)
        try await waitUntil("nothing left on the device") { phone.store.secrets.isEmpty }
    }

    func testARemovalWarnsThenAsks() async throws {
        let (account, mock) = try await withNewKeys()
        try await phone.leave(.remove, account, reaches: .warning)
        phone.app.leave.goOn()
        XCTAssertEqual(phone.app.leave.ask?.step, .confirm)
        XCTAssertEqual(account.state.phase, .signedIn)
        phone.app.leave.confirmed()
        try await waitUntil("removed", timeout: 30) { phone.app.accounts.isEmpty }
        XCTAssertEqual(phone.app.screen, .addServer(cancellable: false))
        XCTAssertNil(phone.app.messages.current?.text.key)
        let logouts = try await mock.count("POST", "/api/v1/logout")
        XCTAssertEqual(logouts, 1)
        try await waitUntil("nothing left on the device") { phone.store.secrets.isEmpty }
    }

    /// Two workspaces without encryption: neither way warns, and the one that stays goes on.
    func testOneOfTwoWorkspacesIsRemoved() async throws {
        let mocks = [try await MockServer.start(scene: "sign-in"), try await MockServer.start(scene: "sign-in")]
        let first = try await phone.setUp(mocks[0].url, user: "maya", password: "maya-pass", rooms: Self.demo).account
        let second = try await phone.add(mocks[1].url)
        let app = phone.app!
        // Both have one name.
        XCTAssertEqual(app.label(first), first.info.url)
        XCTAssertEqual(app.label(second), second.info.url)
        try await phone.signIn(second, user: "maya", password: "maya-pass")
        try await phone.leave(.remove, second, reaches: .confirm)
        app.leave.confirmed()
        try await waitUntil("removed", timeout: 30) { app.accounts.count == 1 }
        XCTAssertEqual(app.navigator, Navigator(selected: first.id))
        XCTAssertEqual(app.screen, .home(id: first.id))
        XCTAssertEqual(app.label(first), first.info.name)
        XCTAssertEqual(app.removing, [])
        var logouts = try await mocks[1].count("POST", "/api/v1/logout")
        XCTAssertEqual(logouts, 1)
        logouts = try await mocks[0].count("POST", "/api/v1/logout")
        XCTAssertEqual(logouts, 0)
        // The sign-out asks nothing.
        app.leave.ask(.signOut, serverId: first.id)
        try await waitUntil("signed out", timeout: 30) { app.screen == .login(id: first.id) }
        XCTAssertNil(app.leave.ask)
    }
}
