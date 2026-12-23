import RustketCore
import XCTest

@testable import RustketKit

@MainActor
final class SignInFlowTests: FlowTestCase {
    func testAWrongPasswordIsToldAndTheNextTrySignsIn() async throws {
        let mock = try await MockServer.start(scene: "wrong-password")
        try await phone.start()
        try await phone.acceptTerms()
        let account = try await phone.add(mock.url)
        phone.expectedLog = ["sign-in failed: unauthorized"]
        await account.signIn(user: "alice", password: "wrong")
        XCTAssertEqual(account.signInError?.key, "errors.unauthorized")
        XCTAssertEqual(account.state.phase, .signedOut(reason: nil))
        XCTAssertEqual(phone.app.screen, .login(id: account.id))
        XCTAssertEqual(phone.core.errors.count, 1)
        guard case .Unauthorized? = phone.core.errors.first as? FfiError else {
            return XCTFail("\(phone.core.errors.map(ErrorName.of))")
        }
        try await phone.signIn(account)
    }

    /// The keychain that answers late shows the restoring screen; no password is asked for.
    func testARestartSignsInAgainWithoutAPassword() async throws {
        let mock = try await MockServer.start(scene: "demo")
        let id = try await phone.setUp(mock.url, rooms: Self.demo).account.id
        try await phone.stop()
        let logins = try await mock.count("POST", "/api/v1/login")

        phone.store.holdReads()
        try await phone.start()
        let account = try XCTUnwrap(phone.app.selectedAccount)
        XCTAssertEqual(account.id, id)
        try await waitUntil("restoring") { phone.app.screen == .restoring(id: id) }
        phone.store.releaseReads()
        try await waitUntil("signed in") { account.state.phase == .signedIn }
        XCTAssertEqual(phone.app.screen, .home(id: id))
        try await phone.loaded(account, holds: Self.demo)
        let after = try await mock.count("POST", "/api/v1/login")
        XCTAssertEqual(after, logins)
    }
}
