import Foundation
import RustketCore
import XCTest

@testable import RustketKit

/// What goes from the Notification Center by itself, and what is said when a server may go on sending: with the
/// notifications that the mock server's gateway writes.
@MainActor
final class PushShelfFlowTests: FlowTestCase {
    private var push = FakePush(.granted, answer: .token(FakePush.bytes()))
    private var app: AppModel { phone.app }

    override func setUp() async throws {
        try await super.setUp()
        phone.push = push
        phone.passingLog.formUnion(["push token given", "push token cleared"])
    }

    private func add(_ mock: MockServer) async throws -> AccountModel {
        let account = try await phone.add(mock.url)
        try await phone.signIn(account, user: "maya", password: "maya-pass")
        try await registered(account)
        return account
    }

    /// The server has the phone's address, and the core knows it.
    private func registered(_ account: AccountModel) async throws {
        try await waitUntil("registered", timeout: 30) {
            account.state.push.status == .registered && account.rooms.latest.caughtUp
        }
    }

    private func put(_ infos: String...) {
        push.shelf = infos.enumerated().map { DeliveredPush(id: "\($0.offset)", date: .now, userInfo: $0.element) }
    }

    private var left: [String] { push.shelf.map(\.id) }

    /// Nothing went with a look that has just been asked for.
    private func stays(_ ids: String..., line: UInt = #line) async throws {
        let looks = push.shelfLooks
        app.push.check()
        try await waitUntil("looked, line \(line)") { push.shelfLooks > looks }
        try await quietWindow(0.3)
        XCTAssertEqual(left, ids, line: line)
    }

    /// Two workspaces with a user each; two notifications of the first and one of the second stand there. The scenes
    /// with rooms all have one user, with one id, so the second is of another kind and its notification is made here.
    private func two() async throws -> (mock: MockServer, accounts: [AccountModel]) {
        try await phone.start()
        try await phone.acceptTerms()
        let mocks = [try await MockServer.start(scene: "sign-in"), try await MockServer.start(scene: "fixtures")]
        let first = try await add(mocks[0])
        let second = try await phone.add(mocks[1].url)
        try await phone.signIn(second)
        let user = try XCTUnwrap(second.state.me?.userId)
        XCTAssertNotEqual(user, first.state.me?.userId)
        let payload = try await mocks[0].push(.message, in: "demo-design", from: "leo", "Leaves on the path")
        put(
            payload, try await mocks[0].push(.idOnly, in: "demo-design", from: "leo", "Still wet"),
            try PushPayload.changed(payload, [".host": mocks[1].url, "userId": user]))
        let ids = push.shelf.map { phone.core.pushNoteApple($0.userInfo)?.accountId }
        XCTAssertEqual(ids, [first.id, first.id, second.id])
        return (mocks[0], [first, second])
    }

    /// The room is not open here; the list tells of the reading.
    func testARoomThatIsReadElsewhereTakesItsNotifications() async throws {
        try await phone.start()
        try await phone.acceptTerms()
        let mock = try await MockServer.start(scene: "rooms")
        let account = try await phone.add(mock.url)
        try await phone.signIn(account, user: "maya", password: "any")
        try await registered(account)
        let room = "demo-design"
        let thread = try await mock.push(.thread, in: room, from: "leo", "In the thread")
        put(
            try await mock.push(.message, in: room, from: "leo", "Leaves on the path"),
            try await mock.push(.message, in: room, from: "leo", "Still wet"), thread)
        let notes = push.shelf.compactMap { phone.core.pushNoteApple($0.userInfo) }
        XCTAssertEqual(notes.compactMap(\.sentMs).count, 3)
        XCTAssertNotNil(notes.last?.threadId)
        try await stays("0", "1", "2")
        try await mock.read(room)
        try await waitUntil("gone", timeout: 30) { left == ["2"] }
        // One that comes after the reading.
        let next = try await mock.push(.message, in: room, from: "leo", "Dry again")
        push.shelf.append(DeliveredPush(id: "3", date: .now, userInfo: next))
        try await stays("2", "3")
        try await mock.read(room)
        try await waitUntil("gone", timeout: 30) { left == ["2"] }
        XCTAssertEqual(push.clearings, 0)
    }

    /// Read elsewhere, then marked unread there while the app is away; its notification came late. The list from before
    /// says that the room is read, and must not count at the return.
    func testARoomMarkedUnreadWhileTheAppWasAwayKeepsItsNotification() async throws {
        try await phone.start()
        try await phone.acceptTerms()
        let mock = try await MockServer.start(scene: "rooms")
        let account = try await phone.add(mock.url)
        try await phone.signIn(account, user: "maya", password: "any")
        try await registered(account)
        let room = "demo-design"
        let payload = try await mock.push(.message, in: room, from: "leo", "Leaves on the path")
        let note = try XCTUnwrap(phone.core.pushNoteApple(payload))
        let (id, sent) = (try XCTUnwrap(note.messageId), try XCTUnwrap(note.sentMs))
        try await mock.read(room)
        try await waitUntil("read here", timeout: 30) { (account.rooms.readUpTo[room] ?? 0) >= sent }
        await app.scene(.background)?.value
        XCTAssertEqual(account.rooms.readUpTo, [:])
        try await mock.markUnread(from: id, in: room)
        put(payload)
        app.scene(.active)
        try await waitUntil("caught up", timeout: 30) { !account.rooms.readUpTo.isEmpty }
        XCTAssertNil(account.rooms.readUpTo[room])
        try await stays("0")
        // Read once more, it goes.
        try await mock.read(room)
        try await waitUntil("gone", timeout: 30) { left.isEmpty }
    }

    /// Another process on what this one left.
    private func again() {
        push = FakePush(.granted, answer: .token(FakePush.bytes()))
        phone.push = push
    }

    // 7b

    func testASessionThatTheServerEndsTakesItsNotifications() async throws {
        let (mock, accounts) = try await two()
        try await stays("0", "1", "2")
        try await mock.forceLogout()
        try await waitUntil("gone", timeout: 30) { left == ["2"] }
        XCTAssertEqual(accounts[0].state.phase, .signedOut(reason: .forceLogout))
        XCTAssertEqual(accounts[1].state.phase, .signedIn)
        try await stays("2")
        XCTAssertEqual(push.clearings, 0)
    }

    /// The server is asked only then; before its answer the app does not know who is still there.
    func testASessionThatEndedWhileTheAppWasGoneTakesThemAtTheNextStart() async throws {
        let (mock, _) = try await two()
        let shelf = push.shelf
        try await phone.stop()
        try await mock.revoke()
        again()
        push.shelf = shelf
        phone.store.holdReads()
        try await phone.start()
        try await waitUntil("looked") { app.accounts.count == 2 && push.shelfLooks > 0 }
        try await stays("0", "1", "2")
        phone.store.releaseReads()
        try await waitUntil("gone", timeout: 60) { left == ["2"] }
        XCTAssertFalse(PushRules.isIn(app.accounts[0].state.phase))
        try await stays("2")
    }

    /// Added under another address than its server's own, so the core reads nothing in what it sends.
    func testWhatNamesAUserWhoIsHereStays() async throws {
        let (mock, accounts) = try await two()
        let payload = try await mock.push(.message, in: "demo-design", from: "leo", "Leaves on the path")
        let foreign = [".host": "https://chat.invented.example/"]
        put(try PushPayload.changed(payload, foreign))
        XCTAssertNil(phone.core.pushNoteApple(push.shelf[0].userInfo))
        try await stays("0")
        for account in accounts { await account.signOut() }
        try await waitUntil("gone", timeout: 30) { left.isEmpty }
    }

    /// The keychain has lost the token: the app shows the sign-in, and the user is still the one who will sign in. The
    /// name does not tell that from a sign-out.
    func testWhoWaitsForANewSignInKeepsTheirs() async throws {
        try await phone.start()
        try await phone.acceptTerms()
        let mock = try await MockServer.start(scene: "sign-in")
        _ = try await add(mock)
        let payload = try await mock.push(.message, in: "demo-design", from: "leo", "Leaves on the path")
        try await phone.stop()
        phone.store.loseAll()
        again()
        put(
            payload, try PushPayload.changed(payload, [".host": "https://chat.invented.example/"]),
            try PushPayload.changed(payload, ["userId": "somebody"]))
        try await phone.start()
        let account = try XCTUnwrap(app.accounts.first)
        try await waitUntil("the sign-in", timeout: 30) { account.state.phase == .signedOut(reason: nil) }
        XCTAssertNil(account.state.me)
        XCTAssertTrue(phone.core.pushExpected())
        let name = account.info.username
        XCTAssertNotNil(name)
        try await waitUntil("gone", timeout: 30) { left == ["0", "1"] }
        try await stays("0", "1")
        // Signed in and out again.
        try await phone.signIn(account, user: "maya", password: "maya-pass")
        try await registered(account)
        try await phone.signOut(account)
        XCTAssertFalse(phone.core.pushExpected())
        XCTAssertEqual(account.info.username, name)
        try await waitUntil("gone", timeout: 30) { left.isEmpty }
    }

    // 7c

    private func silent(_ mock: MockServer) async throws {
        try await mock.port(open: false)
        try await mock.kill()
    }

    /// One sentence and no other.
    private func isSaidOnce(line: UInt = #line) async throws {
        try await waitUntil("the sentence, line \(line)", timeout: 60) { app.messages.current != nil }
        XCTAssertEqual(app.messages.current?.text, L10n.mobile_push_may_still_come, line: line)
        phone.closeMessages()
        try await quietWindow(0.5)
        XCTAssertNil(app.messages.current?.text.key, line: line)
    }

    func testASignOutThatNoServerConfirms() async throws {
        let (mock, accounts) = try await two()
        phone.expectedLog = [Self.unconfirmed]
        try await silent(mock)
        await accounts[0].signOut()
        try await isSaidOnce()
        XCTAssertEqual(accounts[0].state.phase, .signedOut(reason: nil))
        try await waitUntil("gone", timeout: 30) { left == ["2"] }
    }

    func testARemovalThatNoServerConfirms() async throws {
        let (mock, accounts) = try await two()
        phone.expectedLog = [Self.unconfirmed]
        try await silent(mock)
        app.select(accounts[0].id)
        try await phone.leave(.remove, accounts[0], reaches: .confirm)
        app.leave.confirmed()
        try await waitUntil("removed", timeout: 60) { app.accounts.count == 1 }
        try await isSaidOnce()
        try await waitUntil("gone", timeout: 30) { left == ["2"] }
    }

    static let unconfirmed = "sign-out not confirmed: network"
}
