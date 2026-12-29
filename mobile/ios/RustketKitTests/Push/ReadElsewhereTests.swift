import RustketCore
import XCTest

@testable import RustketKit

/// Which lists of the rooms have the shelf looked at, and what it then knows of them, in a whole app.
@MainActor
final class ReadElsewhereTests: XCTestCase {
    private let account = FakeAccount("a")
    private let push = FakePush()
    private var core: FakeCore!
    private var app: AppModel!
    private var revision: UInt64 = 2

    override func setUp() async throws {
        account.set(Records.state(2, id: "a", phase: .signedIn, connection: .online, user: "user-a"))
        core = FakeCore([account])
        core.onNote { _ in Records.note("a", "general", sent: 10) }
        let clock = ManualClock()
        app = AppModel(core: core, clock: clock.model, push: push, pushName: "app", log: { _ in })
        app.launch()
        app.scene(.active)
        try await waitUntil("started") { app.screen == .home(id: "a") && push.registered > 0 && push.shelfLooks > 0 }
        // Until the looks of the start are over.
        var looks = 0
        while looks != push.shelfLooks {
            looks = push.shelfLooks
            try await quietWindow(0.05)
        }
    }

    override func tearDown() async throws {
        try await closeInTime(app)
        app = nil
    }

    private var readUpTo: [String: Int64]? { app.accounts.first?.rooms.readUpTo }

    /// A list with the room, which was read until `seen`.
    private func list(_ seen: Int64, caughtUp: Bool = true, filter: String = "") async throws {
        revision += 1
        let next = revision
        let row = Records.row("general", lastSeen: seen, lastMessage: 1)
        account.set(
            Records.list(next, loaded: true, filter: filter, caughtUp: caughtUp, Records.section("channels", row)))
        try account.observer?.onRoomList(list: account.roomList())
        try await waitUntil("the list") { app.accounts[0].rooms.latest.revision == next }
    }

    private func put() { push.shelf = [DeliveredPush(id: "1", date: .now, userInfo: "x")] }

    /// Nobody looks because of what `change` does.
    private func isLeft(_ what: String, line: UInt = #line, _ change: () async throws -> Void) async throws {
        let looks = push.shelfLooks
        try await change()
        try await quietWindow(0.05)
        XCTAssertEqual(push.shelfLooks, looks, what, line: line)
    }

    func testOnlyALaterReadingHasTheShelfLookedAt() async throws {
        put()
        let looks = push.shelfLooks
        try await list(5)
        try await waitUntil("looked") { push.shelfLooks == looks + 1 }
        try await isLeft("the same") { try await list(5) }
        try await isLeft("an earlier one") { try await list(4) }
        XCTAssertEqual(push.shelf.count, 1)
        try await list(20)
        try await waitUntil("gone") { push.shelf.isEmpty }
    }

    func testAListThatIsNotWholeEmptiesWhatIsKnown() async throws {
        // Its own look finds nothing there, and is over before the next one is counted.
        let before = push.shelfLooks
        try await list(20)
        try await waitUntil("looked at the reading") { push.shelfLooks > before }
        for (caughtUp, filter) in [(false, ""), (true, "x")] {
            XCTAssertEqual(readUpTo, ["general": 20])
            put()
            try await isLeft("not whole") { try await list(30, caughtUp: caughtUp, filter: filter) }
            XCTAssertEqual(readUpTo, [:])
            // Nor with a look for something else.
            let looks = push.shelfLooks
            app.push.check()
            try await waitUntil("looked") { push.shelfLooks > looks }
            try await quietWindow(0.05)
            XCTAssertEqual(push.shelf.count, 1)
            try await list(20)
            try await waitUntil("gone") { push.shelf.isEmpty }
        }
    }

    func testWhatWasReadGoesWithTheOneWhoReadIt() async throws {
        try await list(20)
        XCTAssertEqual(readUpTo, ["general": 20])
        account.set(Records.state(3, id: "a", phase: .signedOut(reason: nil)))
        try account.observer?.onState(state: account.state())
        try await waitUntil("signed out") { app.accounts[0].state.revision == 3 }
        XCTAssertEqual(readUpTo, [:])
    }

    func testAReadingDuringALookHasAnotherOne() async throws {
        put()
        let gate = Gate()
        push.holdShelf(at: gate)
        let looks = push.shelfLooks
        app.push.check()
        try await waitUntil("looking") { push.shelfLooks == looks + 1 }
        try await list(20)
        gate.open()
        try await waitUntil("again") { push.shelfLooks == looks + 2 }
        XCTAssertEqual(push.shelf.count, 0)
    }
}
