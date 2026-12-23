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
        await account.login.signIn(user: "alice", password: "wrong")
        XCTAssertEqual(account.login.error?.key, "errors.unauthorized")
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

    func testFromTwoWrongPasswordsToTheSignOut() async throws {
        let mock = try await MockServer.start(scene: "sign-in")
        try await phone.start()
        try await phone.acceptTerms()
        var account = try await phone.add(mock.url)
        for tries in 1...2 {
            await account.login.signIn(user: "maya", password: "wrong")
            XCTAssertEqual(account.login.error?.key, "errors.unauthorized")
            XCTAssertEqual(account.login.tries, tries)
        }
        try await phone.signIn(account, user: " maya ", password: "maya-pass")
        XCTAssertEqual(account.login.tries, 2)
        try await phone.loaded(account, holds: Self.demo)
        let logins = try await mock.count("POST", "/api/v1/login")
        try await phone.stop()

        try await phone.start()
        account = try XCTUnwrap(phone.app.selectedAccount)
        try await waitUntil("signed in", timeout: 30) { account.state.phase == .signedIn }
        XCTAssertNil(account.login.error)
        let after = try await mock.count("POST", "/api/v1/login")
        XCTAssertEqual(after, logins)
        try await phone.signOut(account)
        let logouts = try await mock.count("POST", "/api/v1/logout")
        XCTAssertEqual(logouts, 1)
        phone.expectedLog = ["sign-in failed: unauthorized", "sign-in failed: unauthorized"]
    }

    func testASignInWithoutAConnectionIsTold() async throws {
        let mock = try await MockServer.start(scene: "sign-in")
        try await phone.start()
        try await phone.acceptTerms()
        let account = try await phone.add(mock.url)
        try await mock.answer(.login, .cut)
        await account.login.signIn(user: "maya", password: "maya-pass")
        XCTAssertEqual(account.login.error?.key, "errors.network")
        XCTAssertFalse(LoginRules.refusesField(.form, account.login.error))
        try await mock.answer(.login, .ok)
        try await phone.signIn(account)
        phone.expectedLog = ["sign-in failed: network"]
    }

    func testTheOptionsThatFailAndComeBack() async throws {
        let mock = try await MockServer.start(scene: "sign-in")
        try await phone.start()
        try await phone.acceptTerms()
        let account = try await phone.add(mock.url)
        let login = account.login
        XCTAssertNil(account.state.login?.optionsError)
        for (how, tries) in [(MockServer.Answer.cut, 1), (.notFound, 2)] {
            try await mock.answer(.options, how)
            await login.reloadOptions()
            // Those of the first time stay beside the error.
            XCTAssertNotNil(account.state.login?.optionsError, how.rawValue)
            XCTAssertNotNil(account.state.login?.options, how.rawValue)
            XCTAssertNil(login.error)
            XCTAssertEqual(login.optionsTries, tries)
        }
        try await mock.answer(.options, .hold)
        let reload = Task { await login.reloadOptions() }
        try await waitUntil("under way") { login.reloading }
        XCTAssertEqual(login.inFlight, 1)
        try await mock.answer(.options, .ok)
        try await FakeLife.returns("the reload", timeout: 30) { await reload.value }
        XCTAssertNil(account.state.login?.optionsError)
        XCTAssertEqual(login.optionsTries, 3)
        XCTAssertEqual(login.inFlight, 0)
        phone.expectedLog = ["login options not loaded: network", "login options not loaded: notRocketChat"]
    }

    func testTheServerEndsTheSessionAndSaysWhy() async throws {
        let mock = try await MockServer.start(scene: "sign-in")
        let account = try await phone.setUp(mock.url, user: "maya", password: "maya-pass", rooms: Self.demo).account
        try await waitUntil("online", timeout: 30) { account.state.connection == .online }
        try await mock.forceLogout()
        try await waitUntil("signed out", timeout: 30) { account.state.phase == .signedOut(reason: .forceLogout) }
        XCTAssertEqual(phone.app.screen, .login(id: account.id))
        // The screen says it: no message besides.
        XCTAssertNil(phone.app.messages.current)
        try await phone.signIn(account)
    }
}
