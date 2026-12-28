import RustketCore
import XCTest

@testable import RustketKit

/// A room with a list that lays out by itself, whose connection is cut or whose app goes away.
@MainActor
class MissedFlowTestCase: TimelineFlowTestCase {
    var living: LivingList!
    var room: RoomModel!

    override func tearDown() async throws {
        living?.end()
        try await super.tearDown()
    }

    func enterRoom(_ rid: String) async throws {
        room = try await read(rid)
        living = LivingList(ScreenList(room))
        living.lay()
        living.lay()
    }

    /// As the core told it last. The room has it a moment later.
    var newest: TimelineSnapshot? { phone.core.timelines.last { $0.rid == room.rid } }

    /// How often the room was marked.
    func marks() async throws -> Int { try await mock.reads().filter { $0.rid == room.rid }.count }

    /// The short room, read to its end, with a list that follows it.
    func enterReadRoom() async throws {
        try await start()
        try await enterRoom("demo-short")
        try await mock.heard(1, "POST", "/api/v1/subscriptions.read")
        try await waitUntil("nothing waits", timeout: 30) { newest?.reading == .notWaiting }
    }

    /// The two pages above are there, and the list stands at the end, more than a hundred lines below the first unread
    /// message; that one's id.
    func enterLongRoom() async throws -> String {
        try await start()
        try await enterRoom("demo-long")
        living.follows = false
        while newest?.reading != .firstUnread {
            let before = messages(room).count
            room.topReached(room.view.number)
            try await waitUntil("the next page", timeout: 30) {
                messages(room).count > before && room.top != .loading
            }
        }
        living.list.toEnd()
        try await living.list.stand()
        let marks = try await marks()
        XCTAssertEqual(marks, 0)
        return try XCTUnwrap(newest?.firstUnreadId)
    }

    func cut() async throws {
        try await mock.refuse(true)
        try await mock.kill()
        try await waitUntil("the cut", timeout: 30) { account.state.connection != .online }
    }

    func connect() async throws {
        let before = try await syncs()
        try await mock.refuse(false)
        account.reconnect()
        try await asksForWhatWasMissed(after: before)
    }

    /// The core catches up, and the room has the timeline that says so. What a list shows before that counts for an
    /// earlier viewing, whose timeline can have the same version.
    func catchesUp() async throws {
        try await waitUntil("catching up", timeout: 30) {
            guard let told = newest, let taken = room.newest else { return false }
            return told.reading == .catchingUp && told.epoch == taken.epoch && told.version == taken.version
                && told.viewing == taken.viewing
        }
    }

    func syncs() async throws -> Int { try await mock.count("GET", "/api/v1/chat.syncMessages") }

    /// The core catches up from here on as long as the sync is held.
    func asksForWhatWasMissed(after before: Int = 0) async throws {
        try await waitUntil("connected", timeout: 30) { account.state.connection == .online }
        let end = Date().addingTimeInterval(30)
        while try await syncs() <= before, Date() < end { try await quietWindow(0.02) }
        // The room's stream is there again by then.
        try await quietWindow(0.2)
    }

    func miss(_ count: Int) async throws -> [String] {
        var missed: [String] = []
        for number in 1...count { missed.append(try await mock.message(in: room.rid, from: "leo", "Missed \(number)")) }
        return missed
    }
}
