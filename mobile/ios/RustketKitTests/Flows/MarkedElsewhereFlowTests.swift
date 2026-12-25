import XCTest

@testable import RustketKit

/// A room that is open here is marked as unread on another device. A failure names no message and no room.
@MainActor
final class MarkedElsewhereFlowTests: TimelineFlowTestCase {
    /// Everything was seen by the finger once. The core counts anew from the mark on, and a fling passes the message
    /// that it begins with.
    func testAFlingOverTheFirstOfThem() async throws {
        try await start()
        let room = try await read("demo-long")
        let list = ScreenList(room)
        func h(_ number: Int) -> String { "demo-long-h\(number)" }
        func marks() async throws -> Int { try await mock.reads().filter { $0.rid == room.rid }.count }
        try await list.stand()
        while list.index(h(270)) == nil {
            let before = messages(room).count
            room.topReached(room.view.number)
            try await waitUntil("the next page", timeout: 30) {
                messages(room).count > before && room.top != .loading
            }
        }
        try await list.drag(to: h(281))
        try await mock.heard(1, "POST", "/api/v1/subscriptions.read")
        try await waitUntil("nothing waits", timeout: 30) {
            phone.core.timelines.last { $0.rid == room.rid }?.reading == .notWaiting
        }

        try await mock.markUnread(from: h(340), in: room.rid)
        try await waitUntil("the message is waited for", timeout: 30) {
            let newest = phone.core.timelines.last { $0.rid == room.rid }
            return newest?.firstUnreadId == h(340) && newest?.viewing == room.view.viewing
        }
        try await list.stand()
        try list.fling(to: h(400))
        try await list.stand()
        XCTAssertFalse(list.shown.contains(h(340)))
        // The core undoes the mark with the next message only.
        let next = try await mock.message(in: room.rid, from: "leo", "One more thing")
        try await waitUntil("the message", timeout: 30) { list.index(next) != nil }
        list.toEnd()
        try await list.stand()
        try await quietWindow(0.6)
        let before = try await marks()
        XCTAssertEqual(before, 1, "marked, and the first of them did not come back")
        try await list.drag(to: h(341))
        try await mock.heard(2, "POST", "/api/v1/subscriptions.read")
        let after = try await marks()
        XCTAssertEqual(after, 2)
    }
}
