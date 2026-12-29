import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// Notifications against the mock server: what it holds of the phone, and what the section says. Apple is asked nothing.
@MainActor
final class PushFlowTests: FlowTestCase {
    private let push = FakePush(.granted, answer: .token(FakePush.bytes()))
    private var app: AppModel { phone.app }

    override func setUp() async throws {
        try await super.setUp()
        phone.push = push
        // Any other line fails the test, one with a token too.
        phone.passingLog.formUnion(["push token given", "push token cleared", "no push token from the system"])
    }

    private func start() async throws {
        try await phone.start()
        try await phone.acceptTerms()
    }

    private func add(_ mock: MockServer, _ url: String? = nil) async throws -> AccountModel {
        let account = try await phone.add(url ?? mock.url)
        try await phone.signIn(account, user: "maya", password: "maya-pass")
        return account
    }

    /// Asks the server until it holds so many records.
    private func records(
        _ count: Int, _ mock: MockServer, line: UInt = #line
    ) async throws -> [MockServer.PushRecord] {
        let end = Date().addingTimeInterval(30)
        while true {
            let records = try await mock.pushRecords()
            if records.count == count || Date() > end {
                XCTAssertEqual(records.count, count, line: line)
                return records
            }
            try await Task.sleep(nanoseconds: 50_000_000)
        }
    }

    private func says(_ account: AccountModel, _ lines: LocalizedText...) async throws {
        try await waitUntil("the section, it says \(app.push.lines(of: account).map(\.key))", timeout: 30) {
            app.push.lines(of: account) == lines
        }
    }

    private func returns() async throws {
        try await FakeLife.returns("the background") { await self.app.scene(.background)?.value }
        app.scene(.active)
    }

    func testASignInRegistersThePhoneOnceTheTermsAreAccepted() async throws {
        push.permitted = .never
        let mock = try await MockServer.start(scene: "sign-in")
        try await phone.start()
        XCTAssertEqual(app.screen, .terms)
        try await quietWindow()
        XCTAssertEqual(push.registered + push.asked + push.unregistered, 0)
        try await phone.acceptTerms()
        // Nobody is signed in.
        try await quietWindow()
        XCTAssertEqual(push.registered + push.asked, 0)
        let account = try await add(mock)
        try await waitUntil("the question") { push.asked == 1 }
        let record = try await records(1, mock)[0]
        XCTAssertEqual(record.app, "io.github.sokolcloud.rustket.sandbox")
        XCTAssertEqual(record.kind, "apn")
        XCTAssertTrue(record.token == FakePush.hex().prefix(8))
        try await says(account, L10n.mobile_push_state_registered)
        XCTAssertEqual(push.asked, 1)
    }

    func testADeniedPermissionThatIsGivenInTheSettings() async throws {
        push.permitted = .denied
        let mock = try await MockServer.start(scene: "sign-in")
        try await start()
        let account = try await add(mock)
        try await waitUntil("online", timeout: 30) {
            account.state.connection == .online && account.state.sync == .idle
        }
        XCTAssertEqual(app.push.blocked, L10n.mobile_push_blocked)
        try await says(account, L10n.mobile_push_state_no_token)
        XCTAssertEqual(push.registered + push.asked, 0)
        _ = try await records(0, mock)
        push.permitted = .granted
        try await returns()
        _ = try await records(1, mock)
        try await says(account, L10n.mobile_push_state_registered)
        XCTAssertNil(app.push.blocked)
    }

    /// The app sees it before its session goes on: the core keeps the token until then.
    func testAPermissionTakenAwayInTheSettingsTakesThePhoneFromTheServer() async throws {
        let mock = try await MockServer.start(scene: "sign-in")
        try await start()
        let account = try await add(mock)
        _ = try await records(1, mock)
        try await says(account, L10n.mobile_push_state_registered)
        await app.scene(.background)?.value
        push.permitted = .denied
        app.scene(.active)
        _ = try await records(0, mock)
        XCTAssertEqual(app.push.blocked, L10n.mobile_push_blocked)
        push.permitted = .granted
        try await returns()
        _ = try await records(1, mock)
        // Forbidden while the app is not there: the next process has no token that the core could take away, and what
        // makes the phone quiet is the system.
        try await phone.stop()
        push.permitted = .denied
        let before = push.unregistered
        try await phone.start()
        try await waitUntil("unregistered") { push.unregistered == before + 1 }
        XCTAssertEqual(app.push.blocked, L10n.mobile_push_blocked)
    }

    func testTheSwitchOffTakesThePhoneFromTheServer() async throws {
        let mock = try await MockServer.start(scene: "sign-in")
        try await start()
        let account = try await add(mock)
        _ = try await records(1, mock)
        try await says(account, L10n.mobile_push_state_registered)
        let before = push.unregistered
        app.push.set(on: false)
        _ = try await records(0, mock)
        XCTAssertEqual(push.unregistered, before + 1)
        try await says(account, L10n.mobile_push_state_no_token)
        app.push.set(on: true)
        _ = try await records(1, mock)
        // The server is not there: the phone is quiet all the same.
        try await says(account, L10n.mobile_push_state_registered)
        try await mock.port(open: false)
        try await mock.kill()
        app.push.set(on: false)
        try await waitUntil("unregistered") { push.unregistered == before + 2 }
        try await says(account, L10n.mobile_push_state_no_token)
        try await mock.port(open: true)
        account.reconnect()
        // The core has kept the token and takes it away now.
        _ = try await records(0, mock)
        // The next process finds the switch as it was left, and asks for nothing.
        try await phone.stop()
        let registered = push.registered
        try await phone.start()
        try await waitUntil("read") { app.push.isOn != nil }
        XCTAssertEqual(app.push.isOn, false)
        try await waitUntil("signed in", timeout: 30) { app.accounts.first?.state.phase == .signedIn }
        try await quietWindow()
        XCTAssertEqual(push.registered, registered)
    }

    func testEachStateOfAServerHasItsSentence() async throws {
        try await start()
        for (state, line) in [
            (MockServer.PushServer.on, L10n.mobile_push_state_registered), (.off, L10n.mobile_push_state_server_off),
            (.official, L10n.mobile_push_official_gateway), (.broken, L10n.mobile_push_state_failed),
        ] {
            let mock = try await MockServer.start(scene: "sign-in")
            try await mock.pushServer(state)
            let account = try await add(mock)
            try await says(account, line)
            _ = try await records(state == .on ? 1 : 0, mock)
        }
        XCTAssertEqual(app.pushAccounts.count, 4)
        push.answer = .failure
        app.push.set(on: false)
        try await says(app.accounts[0], L10n.mobile_push_state_no_token)
        app.push.set(on: true)
        try await says(app.accounts[0], L10n.mobile_push_no_address)
    }

    func testOneOfTwoServersLosesThePhoneWithItsSignOutThenTheLast() async throws {
        let mocks = [try await MockServer.start(scene: "sign-in"), try await MockServer.start(scene: "sign-in")]
        try await start()
        let first = try await add(mocks[0])
        let second = try await add(mocks[1])
        for mock in mocks { _ = try await records(1, mock) }
        let before = push.unregistered
        try await phone.signOut(second)
        _ = try await records(0, mocks[1])
        try await quietWindow()
        _ = try await records(1, mocks[0])
        XCTAssertEqual(push.unregistered, before)
        try await says(first, L10n.mobile_push_state_registered)
        XCTAssertEqual(app.pushAccounts.map(\.id), [first.id])
        app.select(first.id)
        try await phone.signOut(first)
        _ = try await records(0, mocks[0])
        try await waitUntil("unregistered") { push.unregistered == before + 1 }
        // The core hears of it after the system.
        try await waitUntil("forgotten") { first.state.push.status == .noToken }
    }

    /// The server keeps one record for the phone, that of the last who came.
    func testOfTwoAccountsOnOneServerTheOlderOneTakesOver() async throws {
        let mock = try await MockServer.start(scene: "sign-in")
        try await start()
        let first = try await add(mock)
        _ = try await records(1, mock)
        try await says(first, L10n.mobile_push_state_registered)
        // The same server under another address.
        let second = try await add(mock, mock.url.replacingOccurrences(of: "127.0.0.1", with: "localhost"))
        try await says(second, L10n.mobile_push_state_registered)
        _ = try await records(1, mock)
        let posts = try await mock.count("POST", "/api/v1/push.token")
        XCTAssertEqual(posts, 2)
        try await phone.signOut(second)
        try await mock.heard(3, "POST", "/api/v1/push.token")
        _ = try await records(1, mock)
        XCTAssertEqual(first.state.phase, .signedIn)
    }
}
