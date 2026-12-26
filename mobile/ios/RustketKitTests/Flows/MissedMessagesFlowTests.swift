import RustketCore
import XCTest

@testable import RustketKit

/// What was missed while the connection was cut or the app away, with a list that lays out by itself whenever the
/// model draws. A failure names no message and no room.
@MainActor
final class MissedMessagesFlowTests: MissedFlowTestCase {
    /// Fifteen messages are missed, one comes live before the core has caught up; the list stands at its end.
    private func missMessages(_ cut: () async throws -> Void, back: () async throws -> Void) async throws {
        try await enterReadRoom()
        try await cut()
        let missed = try await miss(15)
        try await mock.answer(.sync, .hold)
        try await back()
        try await asksForWhatWasMissed()
        let live = try await mock.message(in: room.rid, from: "leo", "Live")
        try await waitUntil("the live one", timeout: 30) { living.list.index(live) != nil }
        try await waitUntil("told while the core catches up", timeout: 30) {
            phone.core.calls.contains("shown " + live)
        }
        XCTAssertNil(living.list.index(missed[0]))
        let before = try await marks()
        XCTAssertEqual(before, 1)
        try await mock.answer(.sync, .ok)
        try await waitUntil("caught up", timeout: 30) { living.list.index(missed[0]) != nil }
        try await online()
        try await quietWindow(0.6)
        XCTAssertFalse(living.stood.contains(missed[0]), "it stood on screen")
        XCTAssertFalse(living.stood.contains(missed[3]), "it stood on screen")
        let after = try await marks()
        XCTAssertEqual(after, 1, "the room is marked, and the first of what was missed stood nowhere")
        XCTAssertEqual(newest?.reading, .firstUnread)
        living.follows = false
        try await living.list.drag(to: missed[0])
        try await mock.heard(2, "POST", "/api/v1/subscriptions.read")
    }

    /// The sync brings messages between those that were told and others below them all.
    func testMissedMessagesBetweenAndBelow() async throws {
        try await enterReadRoom()
        living.follows = false
        let before = try XCTUnwrap(messages(room).last)
        try await cut()
        let between = try await miss(15)
        try await mock.answer(.sync, .hold)
        try await connect()
        let live = try await mock.message(in: room.rid, from: "leo", "Live")
        try await waitUntil("the live one", timeout: 30) { living.list.index(live) != nil }
        living.list.toEnd()
        living.lay()
        try await cut()
        let below = try await miss(15)
        try await connect()
        // Still nothing of what was missed, and all that is there is told.
        XCTAssertNil(living.list.index(between[0]))
        XCTAssertNil(living.list.index(below[0]))
        try await waitUntil("told while the core catches up", timeout: 30) {
            living.lay()
            return living.list.isCurrent && phone.core.calls.last == "shown " + live
        }
        try await mock.answer(.sync, .ok)
        try await waitUntil("caught up", timeout: 30) { living.list.index(below[14]) != nil }
        try await online()
        try await living.list.stand()
        try await quietWindow(0.4)
        XCTAssertFalse(living.stood.contains(between[0]), "it stood on screen")
        XCTAssertFalse(living.list.shown.contains(between[0]), "it stands on screen")
        var count = try await marks()
        XCTAssertEqual(count, 1, "marked, and the first of what was missed stood nowhere")
        // Those below are seen first.
        try await living.list.drag(to: below[14])
        // And then those from before the cut, past all that was missed.
        try living.list.fling(to: before)
        try await living.list.stand()
        XCTAssertFalse(living.list.shown.contains(between[0]), "it stands on screen")
        try await quietWindow(0.4)
        count = try await marks()
        XCTAssertEqual(count, 1, "marked, and the first of what was missed stood nowhere")
        try await living.list.drag(to: between[0])
        try await mock.heard(2, "POST", "/api/v1/subscriptions.read")
    }

    /// The missed message that made the room unread is gone again, so the app does not hear that something waits before
    /// the sync is in: what a fling passes until then is not read.
    func testAFlingOverLiveMessagesBeforeTheSyncIsIn() async throws {
        let live = try await readRoomWithLiveMessages(30)
        try living.list.fling(to: live[29])
        try await living.list.stand()
        XCTAssertEqual(newest?.reading, .notWaiting)
        XCTAssertFalse(living.list.shown.contains(live[0]))
        try await mock.answer(.sync, .ok)
        try await online()
        try await waitUntil("something waits", timeout: 30) { newest?.reading == .firstUnread }
        try await waitUntil("the new viewing", timeout: 30) {
            living.list.lay()
            return phone.core.calls.last == "shown " + live[29]
        }
        try await quietWindow(0.4)
        let count = try await marks()
        XCTAssertEqual(count, 1, "marked, and the first unread message stood nowhere")
        try await living.list.drag(to: live[0])
        try await mock.heard(2, "POST", "/api/v1/subscriptions.read")
    }

    /// The same way without a fling.
    func testLiveMessagesReadBeforeTheSyncIsIn() async throws {
        let live = try await readRoomWithLiveMessages(30)
        try await living.list.drag(to: live[29])
        XCTAssertFalse(living.list.shown.contains(live[0]))
        try await mock.answer(.sync, .ok)
        try await online()
        try await mock.heard(2, "POST", "/api/v1/subscriptions.read")
    }

    /// Read after a fling, line by line, and only then does the app hear that they were unread.
    func testLiveMessagesReadAfterAFlingBeforeTheSyncIsIn() async throws {
        let live = try await readRoomWithLiveMessages(30)
        try living.list.fling(to: live[29])
        try await living.list.stand()
        try await living.list.drag(to: live[0])
        try await living.list.drag(to: live[29])
        XCTAssertEqual(newest?.reading, .notWaiting)
        XCTAssertFalse(living.list.shown.contains(live[0]))
        try await mock.answer(.sync, .ok)
        try await online()
        try await mock.heard(2, "POST", "/api/v1/subscriptions.read")
    }

    /// The list stands above the messages that came live into the read room while the sync is held; those.
    private func readRoomWithLiveMessages(_ count: Int) async throws -> [String] {
        try await enterReadRoom()
        living.follows = false
        try await cut()
        let missed = try await miss(1)
        try await mock.delete(missed[0], in: room.rid)
        try await mock.answer(.sync, .hold)
        try await connect()
        try await living.list.stand()
        let live = try await miss(count)
        try await waitUntil("live", timeout: 30) { living.list.index(live[count - 1]) != nil }
        try await living.list.stand()
        return live
    }

    func testMissedMessagesAfterACut() async throws {
        try await missMessages {
            try await cut()
        } back: {
            try await mock.refuse(false)
            account.reconnect()
        }
    }

    func testMissedMessagesAfterTheBackground() async throws {
        try await missMessages {
            try await background()
        } back: {
            phone.app.scene(.active)
        }
    }

    /// After a connection that comes back all is told once more, and nothing is marked by that.
    func testAReconnectAloneMarksNothing() async throws {
        try await enterReadRoom()
        let before = phone.core.calls.count
        try await mock.refuse(true)
        try await mock.kill()
        try await waitUntil("the cut", timeout: 30) { account.state.connection != .online }
        try await mock.refuse(false)
        account.reconnect()
        try await online()
        try await waitUntil("told once more", timeout: 30) {
            phone.core.calls[before...].contains { $0.hasPrefix("shown") }
        }
        try await quietWindow()
        XCTAssertFalse(phone.core.calls[before...].contains { ["hidden", "renewed"].contains($0) })
        let marks = try await marks()
        XCTAssertEqual(marks, 1)
    }

    // What was read meanwhile

    /// Up to the first unread message and back to the end, line by line.
    private func readAll(from first: String) async throws {
        let end = try XCTUnwrap(messages(room).last)
        try await living.list.drag(to: first)
        try await living.list.drag(to: end)
        XCTAssertFalse(living.list.shown.contains(first))
        // The mark waits for the end of the catch-up, and the person for nothing.
        try await waitUntil("all is seen", timeout: 30) { newest?.reading == .notWaiting && room.reading.bar == nil }
        let marks = try await marks()
        XCTAssertEqual(marks, 0)
    }

    private func isReadAtTheEnd(_ first: String) async throws {
        try await online()
        try await mock.heard(1, "POST", "/api/v1/subscriptions.read")
        try await waitUntil("nothing waits", timeout: 30) { newest?.reading == .notWaiting }
        XCTAssertFalse(living.list.shown.contains(first), "it had to be seen once more")
    }

    /// In a tunnel.
    func testARoomReadToItsEndDuringACut() async throws {
        let first = try await enterLongRoom()
        try await cut()
        try await waitUntil("catching up", timeout: 30) { newest?.reading == .catchingUp }
        try await readAll(from: first)
        try await mock.refuse(false)
        account.reconnect()
        try await isReadAtTheEnd(first)
    }

    /// The app was away, and the sync takes its time.
    func testARoomReadWhileTheSyncIsSlow() async throws {
        let first = try await enterLongRoom()
        try await background()
        try await mock.answer(.sync, .hold)
        phone.app.scene(.active)
        try await waitUntil("catching up", timeout: 30) {
            account.state.connection == .online && newest?.reading == .catchingUp
        }
        try await readAll(from: first)
        try await mock.answer(.sync, .ok)
        try await isReadAtTheEnd(first)
    }

    /// The first unread message came before the person's eyes while the connection was cut.
    func testWhatWasSeenDuringACutIsRead() async throws {
        let first = try await enterLongRoom()
        try await cut()
        try await living.list.drag(to: first)
        XCTAssertTrue(living.list.shown.contains(first))
        let before = try await marks()
        XCTAssertEqual(before, 0)
        try await mock.refuse(false)
        account.reconnect()
        try await online()
        try await mock.heard(1, "POST", "/api/v1/subscriptions.read")
        try await waitUntil("nothing waits", timeout: 30) { newest?.reading == .notWaiting }
    }
}
