import Foundation
import RustketCore
import XCTest

@testable import RustketKit

#if canImport(FoundationNetworking)
    import FoundationNetworking
#endif

/// What the app marks as read on a real server: after each step the server's own unread state is asked for. In a
/// room of its own, which the test makes and deletes. A failure names a message by its number.
@MainActor
final class ReadingLiveTests: FlowTestCase {
    private var reader: RestUser?
    private var writer: RestUser?
    private var rid: String?

    override func tearDown() async throws {
        let (reader, writer, rid) = (reader, writer, rid)
        (self.reader, self.writer, self.rid) = (nil, nil, nil)
        if let writer, let rid { try? await writer.delete(rid) }
        for user in [reader, writer] { try? await user?.logout() }
        try await super.tearDown()
    }

    /// A room of the reader with sixty messages, open at its end; their ids.
    private func enterRoom(isRead: Bool) async throws -> (account: AccountModel, list: ScreenList, sent: [String]) {
        let url = try orSkip(
            ProcessInfo.processInfo.environment["RUSTKET_TEST_SERVER"], "RUSTKET_TEST_SERVER is not set")
        let reader = try await RestUser(url, "alice", "alicepass")
        self.reader = reader
        let writer = try await RestUser(url, "bob", "bobpass")
        self.writer = writer
        let rid = try await writer.makeRoom("kit-reading-\(UUID().uuidString.prefix(8).lowercased())", with: "alice")
        self.rid = rid
        // Without a last seen time the room would be read by opening alone.
        try await reader.read(rid)
        var sent: [String] = []
        for number in 1...60 { sent.append(try await writer.send("Line \(number)", in: rid)) }
        try await reader.waits("unread before", rid) { $0.alert }
        if isRead {
            try await reader.read(rid)
            try await reader.waits("read before", rid) { !$0.alert }
        }

        let (account, _) = try await phone.setUp(url, rooms: [])
        try await waitUntil("the room in the list", timeout: 30) {
            account.rooms.latest.sections.row(rid)?.indicator.marked == !isRead
                && account.state.connection == .online && account.state.sync == .idle
        }
        phone.app.open(.room(rid: rid))
        let room = try XCTUnwrap(phone.app.room(rid))
        room.draw(in: Records.setting())
        try await waitUntil("the first page", timeout: 30) { room.content == .lines && !room.savedRows }
        let list = ScreenList(room)
        try await waitUntil("the newest message", timeout: 30) { list.index(sent[59]) != nil }
        list.toEnd()
        return (account, list, sent)
    }

    func testTheServerAgrees() async throws {
        let (account, list, sent) = try await enterRoom(isRead: false)
        let room = list.room
        let reader = try XCTUnwrap(reader)
        let writer = try XCTUnwrap(writer)
        let rid = room.rid

        // Opened.
        try await list.stand()
        XCTAssertNotNil(room.reading.bar)
        try await quietWindow(1)
        var state = try await reader.subscription(rid)
        XCTAssertTrue(state.alert, "opened")

        // Scrolled.
        try await list.drag(to: sent[29])
        try await quietWindow(1)
        state = try await reader.subscription(rid)
        XCTAssertTrue(state.alert, "scrolled")

        // The first unread message seen.
        while list.index(sent[0]) == nil {
            room.topReached(room.view.number)
            try await waitUntil("the next page", timeout: 30) { room.top != .loading && list.index(sent[0]) != nil }
        }
        try await list.stand()
        try await list.drag(to: sent[8])
        XCTAssertTrue(list.shown.contains(sent[0]), "the first one is on screen")
        try await reader.waits("the first unread seen", rid) { !$0.alert && $0.unread == 0 }
        try await waitUntil("no bar") { room.reading.bar == nil }

        // A new message, at the end.
        room.reading.goToNewest()
        try await list.go()
        let next = try await writer.send("Line 61", in: rid)
        try await waitUntil("the new message", timeout: 30) { list.index(next) != nil }
        list.toEnd()
        try await list.stand()
        try await reader.waits("the new message", rid) { !$0.alert }

        // Another one below what is seen, marked by hand.
        try await list.drag(to: sent[39])
        let last = try await writer.send("Line 62", in: rid)
        try await waitUntil("the last message", timeout: 30) { list.index(last) != nil }
        try await list.stand()
        try await quietWindow(1)
        try await reader.waits("unread again", rid) { $0.alert }
        room.reading.markRead()
        try await reader.waits("marked by hand", rid) { !$0.alert }
        XCTAssertNil(phone.app.messages.current?.text.key)
        phone.app.setPath([], for: account.id)
    }

    /// Everything was seen by the finger, "mark unread" elsewhere goes back to one of those messages, and a fling
    /// passes it. The core does not undo that mark at once: it marks the room with the next message.
    func testAMarkUnreadElsewhere() async throws {
        let (account, list, sent) = try await enterRoom(isRead: true)
        let reader = try XCTUnwrap(reader)
        let writer = try XCTUnwrap(writer)
        let rid = list.room.rid
        try await list.stand()
        try await list.drag(to: sent[29])
        try await reader.markUnread(from: sent[39])
        try await waitUntil("something waits", timeout: 30) {
            let newest = phone.core.timelines.last { $0.rid == rid }
            return newest?.reading == .firstUnread && newest?.viewing == list.room.view.viewing
        }
        try await list.stand()
        try list.fling(to: sent[59])
        try await list.stand()
        XCTAssertFalse(list.shown.contains(sent[39]))
        let next = try await writer.send("Line 61", in: rid)
        try await waitUntil("the new message", timeout: 30) { list.index(next) != nil }
        list.toEnd()
        try await list.stand()
        try await quietWindow(1)
        let state = try await reader.subscription(rid)
        XCTAssertTrue(state.alert, "marked, and not on screen again")
        try await list.drag(to: sent[40])
        try await reader.waits("seen again", rid) { !$0.alert }
        phone.app.setPath([], for: account.id)
    }
}
