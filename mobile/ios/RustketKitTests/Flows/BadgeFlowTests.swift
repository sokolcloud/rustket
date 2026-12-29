import RustketCore
import XCTest

@testable import RustketKit

/// The number on the icon over the lists that the core makes.
@MainActor
final class BadgeFlowTests: FlowTestCase {
    private var push = FakePush(.granted, answer: .token(FakePush.bytes()))
    private var app: AppModel { phone.app }

    override func setUp() async throws {
        try await super.setUp()
        phone.push = push
        phone.passingLog.formUnion(["push token given", "push token cleared"])
    }

    private func total(_ account: AccountModel) -> Int { Int(account.rooms.latest.unreadTotal) }

    private func isUpToDate(_ account: AccountModel) async throws {
        try await waitUntil("caught up", timeout: 30) { account.rooms.latest.caughtUp }
    }

    /// The sum of what the lists say, which is not nothing.
    private func shows(_ accounts: AccountModel..., line: UInt = #line) async throws {
        try await waitUntil("the number, line \(line)", timeout: 30) {
            accounts.allSatisfy(\.rooms.latest.caughtUp) && push.badges.last == accounts.map(total).reduce(0, +)
        }
        XCTAssertGreaterThan(push.badges.last ?? 0, 0, line: line)
    }

    // 15

    func testTheNumberOfTwoWorkspaces() async throws {
        try await phone.start()
        try await phone.acceptTerms()
        let mocks = [try await MockServer.start(scene: "rooms"), try await MockServer.start(scene: "rooms")]
        let first = try await phone.add(mocks[0].url)
        try await phone.signIn(first, user: "maya", password: "any")
        try await shows(first)
        let second = try await phone.add(mocks[1].url)
        try await phone.signIn(second, user: "maya", password: "any")
        try await shows(first, second)

        // Another message for the person, while a search hides its room.
        let before = total(first)
        first.rooms.openSearch()
        first.rooms.type("zzz")
        try await waitUntil("searched", timeout: 30) { first.rooms.latest.filter == "zzz" }
        try await mocks[0].message(in: "demo-design", from: "leo", "Leaves on the path", mention: .me)
        try await waitUntil("counted", timeout: 30) { total(first) > before }
        XCTAssertEqual(first.rooms.latest.filter, "zzz")
        try await shows(first, second)
        first.rooms.closeSearch()

        // The core is suspended with the number on the icon, and it is there again after the return.
        let number = push.badges.last
        try await FakeLife.returns("the background") { await self.app.scene(.background)?.value }
        let count = push.badges.count
        XCTAssertEqual(push.badges.last, number)
        app.scene(.active)
        try await waitUntil("set again", timeout: 30) { push.badges.count > count }
        XCTAssertEqual(push.badges.last, number)

        // Another process: nothing is known of anybody before the keychain has answered.
        try await phone.stop()
        push = FakePush(.granted, answer: .token(FakePush.bytes()))
        phone.push = push
        phone.store.holdReads()
        try await phone.start()
        try await waitUntil("read") { app.push.permission != nil && app.accounts.count == 2 }
        try await quietWindow(0.5)
        XCTAssertEqual(push.settings, 0)
        phone.store.releaseReads()
        let accounts = app.accounts
        for account in accounts { try await isUpToDate(account) }
        try await shows(accounts[0], accounts[1])
        XCTAssertFalse(push.badges.contains(0))

        await accounts[0].signOut()
        try await shows(accounts[1])
        await accounts[1].signOut()
        try await waitUntil("none") { push.badges.last == 0 }
    }

    /// One server is gone: its last list counts, and the other one's number goes on.
    func testAServerThatDoesNotAnswerHoldsNothingForLong() async throws {
        try await phone.start()
        try await phone.acceptTerms()
        let mocks = [try await MockServer.start(scene: "rooms"), try await MockServer.start(scene: "rooms")]
        let first = try await phone.add(mocks[0].url)
        try await phone.signIn(first, user: "maya", password: "any")
        let second = try await phone.add(mocks[1].url)
        try await phone.signIn(second, user: "maya", password: "any")
        try await shows(first, second)
        let last = total(second)
        try await mocks[1].port(open: false)
        try await mocks[1].kill()
        try await waitUntil("gone", timeout: 30) { !second.rooms.latest.caughtUp }
        try await mocks[0].message(in: "demo-design", from: "leo", "Leaves on the path", mention: .me)
        let before = total(first)
        try await waitUntil("counted", timeout: 30) { total(first) > before || total(first) + last > push.badges.last! }
        try await waitUntil("the number", timeout: 30) { push.badges.last == total(first) + last }
        try await mocks[1].port(open: true)
        second.reconnect()
        try await isUpToDate(second)
        try await shows(first, second)
    }
}
