import RustketCore
import XCTest

@testable import RustketKit

/// The first unread message is seen while the core catches up, so its mark has to wait. What comes until the mark goes
/// out was not seen by that, and the room waits for the first of it. A failure names no message and no room.
@MainActor
final class HeldMarkFlowTests: MissedFlowTestCase {
    /// The core has caught up: `count` marks as before, and the room waits for this message until it is seen.
    private func waits(for first: String, last: String, marks count: Int, line: UInt = #line) async throws {
        try await waitUntil("caught up", timeout: 30) { living.list.index(last) != nil }
        try await online()
        try await quietWindow(1)
        XCTAssertFalse(living.stood.contains(first), "it stood on screen", line: line)
        let before = try await marks()
        XCTAssertEqual(before, count, "marked, and what came later stood nowhere", line: line)
        XCTAssertEqual(newest?.reading, .firstUnread, line: line)
        XCTAssertTrue(newest?.firstUnreadId == first, "it waits for another one", line: line)
        // The core moves the line with the room shown again, as after the way to that message.
        living.follows = false
        room.reading.jumpToFirstUnread()
        try await waitUntil("found", timeout: 30) { room.reading.target != nil }
        try await living.list.go()
        try await waitUntil("the line above it", timeout: 30) { newest?.unreadDividerId == first }
        try await mock.heard(count + 1, "POST", "/api/v1/subscriptions.read")
        try await waitUntil("nothing waits", timeout: 30) { newest?.reading == .notWaiting }
    }

    /// The room is read to its end in a tunnel, and more comes before the train is out of it.
    private func readInATunnel(follows: Bool) async throws {
        let first = try await enterLongRoom()
        let end = try XCTUnwrap(messages(room).last)
        try await cut()
        try await waitUntil("catching up", timeout: 30) { newest?.reading == .catchingUp }
        try await living.list.drag(to: first)
        try await living.list.drag(to: end)
        let missed = try await miss(30)
        living.follows = follows
        try await connect()
        try await waits(for: missed[0], last: missed[29], marks: 0)
    }

    func testMissedAfterItWasReadInATunnel() async throws { try await readInATunnel(follows: false) }

    func testMissedAfterItWasReadInATunnelWithAListThatFollows() async throws { try await readInATunnel(follows: true) }

    /// Nothing is missed in the first cut. One message comes live and is seen before the sync is in, then the second cut.
    func testTwoCuts() async throws {
        try await enterReadRoom()
        try await cut()
        try await mock.answer(.sync, .hold)
        try await connect()
        let live = try await mock.message(in: room.rid, from: "leo", "Live")
        try await waitUntil("told", timeout: 30) { phone.core.calls.contains("shown " + live) }
        try await cut()
        let missed = try await miss(30)
        try await mock.answer(.sync, .ok)
        try await connect()
        try await waits(for: missed[0], last: missed[29], marks: 1)
    }

    /// Nothing is missed at all: the sync takes its time, and the person goes up after the first live message.
    func testLiveMessagesBelow() async throws {
        try await enterReadRoom()
        let up = try XCTUnwrap(messages(room).dropFirst(9).first)
        try await background()
        try await mock.answer(.sync, .hold)
        let before = try await syncs()
        phone.app.scene(.active)
        try await asksForWhatWasMissed(after: before)
        let live = try await mock.message(in: room.rid, from: "leo", "Live")
        try await waitUntil("told", timeout: 30) { phone.core.calls.contains("shown " + live) }
        living.follows = false
        try await living.list.drag(to: up)
        let more = try await miss(20)
        try await waitUntil("live", timeout: 30) { living.list.index(more[19]) != nil }
        try await living.list.stand()
        try await mock.answer(.sync, .ok)
        try await waits(for: more[0], last: more[19], marks: 1)
    }

    /// The person goes to the first unread message at once, while the sync is under way.
    func testTheWayToTheFirstUnreadMessage() async throws {
        let first = try await enterLongRoom()
        try await background()
        let missed = try await miss(30)
        try await mock.answer(.sync, .hold)
        phone.app.scene(.active)
        try await waitUntil("catching up", timeout: 30) {
            account.state.connection == .online && newest?.reading == .catchingUp
        }
        try await living.list.stand()
        room.reading.jumpToFirstUnread()
        try await waitUntil("found", timeout: 30) { room.reading.target != nil }
        try await living.list.go()
        XCTAssertTrue(living.stood.contains(first) || living.list.shown.contains(first))
        try await mock.answer(.sync, .ok)
        try await waits(for: missed[0], last: missed[29], marks: 0)
    }

    /// The mark of a direct message fails. The server tells of the next one by its count before the message itself, and
    /// that count sends no mark: the message was not seen.
    func testAFailedMarkInADirectMessage() async throws {
        try await start()
        try await enterRoom("demo-dm-priya")
        living.follows = false
        try await living.list.stand()
        XCTAssertEqual(newest?.reading, .firstUnread)
        let first = try XCTUnwrap(newest?.firstUnreadId)
        let path = "/api/v1/subscriptions.read"
        try await mock.answer(.read, .error)
        try await living.list.drag(to: first)
        try await living.list.stand()
        try await mock.heard(1, "POST", path)
        try await quietWindow(1)
        try await mock.answer(.read, .ok)
        let refused = try await mock.count("POST", path)

        let new = try await mock.message(in: room.rid, from: "priya", "New")
        try await waitUntil("it is there", timeout: 30) { living.list.index(new) != nil }
        try await quietWindow(2)
        XCTAssertFalse(living.stood.contains(new), "it stood on screen")
        let asked = try await mock.count("POST", path)
        XCTAssertEqual(asked, refused, "marked, and the new message stood nowhere")
        XCTAssertEqual(newest?.reading, .firstUnread)

        living.list.toEnd()
        try await living.list.stand()
        XCTAssertTrue(living.stood.contains(new) || living.list.shown.contains(new))
        try await waitUntil("nothing waits", timeout: 30) { newest?.reading == .notWaiting }
        let marks = try await marks()
        XCTAssertEqual(marks, 1)
    }
}
