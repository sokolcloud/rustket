import RustketCore
import XCTest

@testable import RustketKit

/// What marks a room as read, on the mock server's scene `reading`, with a list that plays the screen: what it does
/// not show nobody has seen. A failure names a message by its number at most, a room not at all.
@MainActor
final class UnreadFlowTests: TimelineFlowTestCase {
    private var list: ScreenList!
    private var room: RoomModel!
    private var told = 0

    /// What the core was told since the last time.
    private func new() -> [String] {
        let calls = phone.core.calls.filter { $0 == "visible" || $0 == "hidden" || $0.hasPrefix("shown ") }
        defer { told = calls.count }
        return Array(calls[told...])
    }

    private func reads() async throws -> [MockServer.Read] { try await mock.reads() }

    /// The first page is there, and the list stands at its end; it has not laid out yet.
    private func enterRoom(_ rid: String) async throws {
        room = try await read(rid)
        list = ScreenList(room)
    }

    private func h(_ number: Int) -> String { "\(room.rid)-h" + String(1000 + number).dropFirst() }

    private var reading: RoomReading? { phone.core.timelines.last { $0.rid == room.rid }?.reading }

    /// The core's timeline as it is told: the message is loaded, and the room waits for it.
    private func waits(for first: Int, line: UInt = #line) async throws {
        try await waitUntil("the first unread message", timeout: 30) {
            let newest = phone.core.timelines.last { $0.rid == room.rid }
            return newest?.reading == .firstUnread && newest?.firstUnreadId == h(first)
        }
        XCTAssertNotNil(list.index(h(first)), "\(first) is not loaded", line: line)
    }

    /// One mark, of this room and never of its threads.
    private func isRead(_ times: Int = 1, line: UInt = #line) async throws {
        try await mock.heard(times, "POST", "/api/v1/subscriptions.read", line: line)
        let reads = try await reads()
        XCTAssertEqual(reads.filter { $0.rid == room.rid }.count, times, line: line)
        XCTAssertFalse(reads.contains { $0.rid != room.rid || $0.readThreads }, line: line)
        try await waitUntil("nothing waits", timeout: 30) { reading == .notWaiting }
    }

    /// After a connection the core may begin the timeline anew once more, and the list then lays it out.
    private func isReadWhileItStands() async throws {
        try await waitUntil("nothing waits", timeout: 30) {
            list.toEnd()
            list.lay()
            return reading == .notWaiting
        }
        try await isRead()
    }

    /// No request goes out, also not a moment later.
    private func isUnread(line: UInt = #line) async throws {
        try await quietWindow(0.4)
        let count = try await mock.count("POST", "/api/v1/subscriptions.read")
        XCTAssertEqual(count, 0, line: line)
    }

    /// "Older messages" by the top of the list, until this one is loaded.
    private func load(_ number: Int) async throws {
        while list.index(h(number)) == nil {
            let before = messages(room).count
            room.topReached(room.view.number)
            try await waitUntil("the next page", timeout: 30) {
                messages(room).count > before && room.top != .loading
            }
        }
    }

    // By the eyes

    func testAShortRoom() async throws {
        try await start()
        try await enterRoom("demo-short")
        try await waits(for: 9)
        try await isUnread()
        // On screen, and not told yet.
        list.lay()
        XCTAssertTrue(new() == ["visible"])
        try await isUnread()
        try await list.stand()
        XCTAssertTrue(new().contains("shown " + h(9)))
        try await isRead()
        try await waitUntil("no bar") { room.reading.bar == nil }
        try await waitRow("no badge", "demo-short") { !$0.indicator.marked }
    }

    func testALongRoomScrolledByScreens() async throws {
        try await start()
        try await enterRoom("demo-long")
        try await list.stand()
        XCTAssertNotNil(room.reading.bar)
        try await isUnread()
        try await load(280)
        try await waits(for: 280)
        // Ten lines to a screen: each begins with the last line of the one before.
        while let first = list.index(h(280)), first < list.last - 9 {
            try await isUnreadNow()
            list.scroll(by: -9)
            try await list.stand()
        }
        XCTAssertTrue(list.shown.contains(h(280)))
        XCTAssertFalse(new().contains("hidden"))
        try await isRead()
    }

    private func isUnreadNow(line: UInt = #line) async throws {
        let count = try await mock.count("POST", "/api/v1/subscriptions.read")
        XCTAssertEqual(count, 0, line: line)
    }

    /// The two pages above are there, the list still stands at the end, and the room waits for a message between.
    private func waitAtTheEnd() async throws {
        try await start()
        try await enterRoom("demo-long")
        try await list.stand()
        try await load(251)
        list.toEnd()
        try await list.stand()
        try await waits(for: 280)
        XCTAssertTrue(new().contains("shown " + h(400)))
        try await isUnread()
    }

    func testAFlingOverTheFirstUnreadMessage() async throws {
        try await waitAtTheEnd()
        try list.fling(to: h(270))
        try await list.stand()
        let calls = new()
        XCTAssertTrue(calls.prefix(2) == ["hidden", "visible"])
        XCTAssertTrue(calls.contains("shown " + h(270)))
        XCTAssertFalse(calls.contains("shown " + h(280)))
        try await isUnread()
        // Then it is really seen.
        try await list.drag(to: h(281))
        try await isRead()
    }

    /// The lines on both sides of the first unread message were seen, but not those next to it: a delete makes another
    /// one the first, between what was told.
    func testTheFirstUnreadMessageIsDeleted() async throws {
        try await waitAtTheEnd()
        try list.fling(to: h(279))
        try await list.stand()
        for number in 280...282 { try await mock.delete(h(number), in: room.rid) }
        try await waitUntil("gone", timeout: 30) { list.index(h(282)) == nil }
        try await waits(for: 283)
        try await list.stand()
        XCTAssertFalse(list.shown.contains(h(283)))
        try await isUnread()
        try await list.drag(to: h(284))
        try await isRead()
    }

    func testAFlingThatAFingerCatches() async throws {
        try await waitAtTheEnd()
        try list.fling(to: h(275))
        try await list.drag(to: h(268))
        let calls = new()
        XCTAssertEqual(calls.filter { $0 == "hidden" }.count, 1)
        XCTAssertFalse(calls.contains("shown " + h(280)))
        try await isUnread()
    }

    func testTheStatusBarOverTheFirstUnreadMessage() async throws {
        try await waitAtTheEnd()
        let number = room.reading.moves()
        try list.fling(to: h(262))
        try await list.stand()
        XCTAssertTrue(new() == [])
        room.reading.moved(number)
        try await list.stand()
        XCTAssertTrue(new().prefix(2) == ["hidden", "visible"])
        try await isUnread()
    }

    /// The end is told while the core catches up, then what stands far above it: the sync brings nothing, and what the
    /// fling passed was not seen.
    func testAFlingWhileTheCoreCatchesUp() async throws {
        try await waitAtTheEnd()
        try await mock.answer(.sync, .hold)
        try await mock.kill()
        try await waitUntil("the cut", timeout: 30) { account.state.connection != .online }
        try await waitUntil("catching up", timeout: 30) {
            account.state.connection == .online && reading == .catchingUp
        }
        XCTAssertNotNil(room.reading.bar)
        _ = new()
        try await waitUntil("the end is told", timeout: 30) {
            list.lay()
            return list.isCurrent && phone.core.calls.last == "shown " + h(400)
        }
        XCTAssertFalse(new().contains("hidden"))
        try list.fling(to: h(270))
        try await list.stand()
        let calls = new()
        XCTAssertTrue(calls.prefix(2) == ["hidden", "visible"])
        XCTAssertTrue(calls.last == "shown " + h(270))
        XCTAssertEqual(reading, .catchingUp)
        try await mock.answer(.sync, .ok)
        try await waits(for: 280)
        try await list.stand()
        XCTAssertFalse(new().contains("hidden"), "a new viewing for a sync that brought nothing")
        try await isUnread()
        try await list.drag(to: h(281))
        try await isRead()
    }

    /// A message came and went while the app was away: the room is unread, and nothing explains it.
    func testAFlingWhileTheCoreAsksTheServer() async throws {
        try await start()
        try await enterRoom("demo-long")
        try await list.stand()
        try await load(280)
        try list.put(h(281))
        try await list.stand()
        try await isRead()
        try await background()
        let id = try await mock.message(in: "demo-long", from: "leo", "Never mind")
        try await mock.delete(id, in: "demo-long")
        phone.app.scene(.active)
        try await online()
        list.toEnd()
        try await list.stand()
        try await waitUntil("asking", timeout: 30) { reading == .askingServer }
        try await list.stand()
        _ = new()
        // The question itself gets no answer, however slow this machine is.
        try await mock.answer(.sync, .hold)
        try list.fling(to: h(300))
        try await list.stand()
        try await quietWindow(0.2)
        XCTAssertTrue(new() == [])
        XCTAssertEqual(reading, .askingServer)
        try await mock.answer(.sync, .ok)
        // The core's own wait went on: it has asked, and nothing is unread.
        try await isRead(2)
        // What the fling passed was not seen: the viewing that is due begins once something waits.
        let next = try await mock.message(in: room.rid, from: "leo", "One more thing")
        try await waitUntil("the message", timeout: 30) { list.index(next) != nil && reading == .firstUnread }
        try await list.stand()
        let calls = new()
        XCTAssertTrue(calls.prefix(2) == ["hidden", "visible"])
        XCTAssertTrue(calls.last == "shown " + h(300))
        let count = try await reads().count
        XCTAssertEqual(count, 2)
    }

    /// Flung about in, a read room is left alone, and what comes then at its end is read at once.
    func testFlingsInARoomThatIsRead() async throws {
        try await start()
        try await enterRoom("demo-long")
        try await list.stand()
        try await load(280)
        try list.put(h(281))
        try await list.stand()
        try await isRead()
        _ = new()
        for number in [400, 300, 340] {
            try list.fling(to: h(number))
            try await list.stand()
        }
        let number = room.reading.moves()
        try list.fling(to: h(400))
        room.reading.moved(number)
        try await list.stand()
        try await quietWindow(0.3)
        XCTAssertTrue(new() == [])
        try await isRead()
        let id = try await mock.message(in: room.rid, from: "leo", "One more thing")
        try await waitUntil("the message", timeout: 30) { list.index(id) != nil }
        list.toEnd()
        try await list.stand()
        try await isRead(2)
        let calls = new()
        XCTAssertTrue(calls.prefix(2) == ["hidden", "visible"])
        XCTAssertTrue(calls.last == "shown " + id && calls.filter { $0 == "hidden" }.count == 1)
    }

    /// It has a number of its own, for both. What each of them was told stays its own.
    func testAnotherHandleOfTheRoom() async throws {
        try await waitAtTheEnd()
        let number = room.view.viewing
        let feed = RoomFeed()
        defer { feed.close() }
        let other = try await phone.core.account(account.id).openRoom(room.rid, observer: feed.relay)
        other.setVisible(true)
        try await waitUntil("another number", timeout: 30) { room.view.viewing != number }
        _ = new()
        list.lay()
        XCTAssertTrue(new() == list.shown.map { "shown \($0)" }, "not told once more")
        other.messageShown(h(260), viewing: other.snapshot().viewing)
        try await isUnread()
        // The core has kept what this one was told: a fling over the first unread message is still a gap.
        try list.fling(to: h(270))
        list.lay()
        XCTAssertTrue(new().suffix(2) == ["hidden", "visible"])
        try await list.stand()
        try await isUnread()
        try await list.drag(to: h(281))
        try await isRead()
        other.detach()
    }

    // The jump

    func testTheJump() async throws {
        try await start()
        try await enterRoom("demo-long")
        try await list.stand()
        try await isUnread()
        _ = new()
        XCTAssertEqual(room.reading.bar?.canJump, true)
        let pages = try await mock.count("GET", "/api/v1/rooms.history")
        room.reading.jumpToFirstUnread()
        XCTAssertTrue(room.reading.isJumping)
        try await waitUntil("found", timeout: 30) { room.reading.target != nil }
        let after = try await mock.count("GET", "/api/v1/rooms.history")
        XCTAssertEqual(after, pages + 2)
        XCTAssertTrue(room.reading.target?.place == .line("m:" + h(280)))
        try await isUnread()
        try await list.go()
        let calls = new()
        XCTAssertTrue(calls.prefix(2) == ["hidden", "visible"])
        XCTAssertTrue(Set(calls.dropFirst(2)) == Set(list.shown.map { "shown \($0)" }))
        XCTAssertTrue(list.shown.contains(h(280)))
        try await isRead()
        XCTAssertNil(phone.app.messages.current)
    }

    func testTheJumpWhenTheServerIsAskedTooMuch() async throws {
        try await start()
        try await enterRoom("demo-long")
        try await list.stand()
        try await load(310)
        XCTAssertNil(list.index(h(280)))
        list.toEnd()
        try await list.stand()
        try await mock.answer(.history, .limit)
        room.reading.jumpToFirstUnread()
        try await waitUntil("refused", timeout: 30) { !phone.log.lines.isEmpty }
        phone.expectedLog = ["older messages not loaded: rateLimited"]
        XCTAssertTrue(room.reading.isJumping)
        XCTAssertEqual(room.top, .loading)
        try await waitUntil("found", timeout: 30) { room.reading.target != nil }
        try await list.go()
        try await isRead()
        XCTAssertNil(phone.app.messages.current)
    }

    func testTheJumpThatFails() async throws {
        try await start()
        try await enterRoom("demo-long")
        try await list.stand()
        try await mock.answer(.history, .error)
        room.reading.jumpToFirstUnread()
        try await waitUntil("told", timeout: 30) { phone.app.messages.current != nil }
        XCTAssertEqual(phone.app.messages.current?.text, L10n.room_timeline_history_failed)
        phone.expectedLog = ["older messages not loaded: server"]
        phone.closeMessages()
        XCTAssertFalse(room.reading.isJumping)
        XCTAssertNil(room.reading.target)
        XCTAssertEqual(reading, .olderMessages)
        XCTAssertNotNil(room.reading.bar)
        try await isUnread()
    }

    // The background and the connection

    func testTheBackgroundBeforeTheReport() async throws {
        try await start()
        try await enterRoom("demo-short")
        try await waits(for: 9)
        // On screen, and the app goes before the list has told it.
        list.lay()
        try await background()
        try await list.stand()
        XCTAssertTrue(new() == ["visible", "hidden"])
        try await isUnread()
        phone.app.scene(.active)
        try await online()
        try await waits(for: 9)
        // The layout from before does not count.
        try await isUnread()
        try await list.stand()
        XCTAssertTrue(new().contains("shown " + h(9)))
        try await isReadWhileItStands()
    }

    func testAReconnectWhileTheMarkIsUnderWay() async throws {
        try await start()
        try await enterRoom("demo-short")
        try await waits(for: 9)
        try await mock.answer(.read, .hold)
        try await list.stand()
        try await waitUntil("asked", timeout: 30) { reading == .notWaiting }
        try await mock.kill()
        try await waitUntil("the cut", timeout: 30) { account.state.connection != .online }
        try await online()
        try await list.stand()
        try await mock.answer(.read, .ok)
        try await waitUntil("nothing waits", timeout: 30) {
            list.lay()
            return reading == .notWaiting
        }
        try await waitRow("no badge", "demo-short") { !$0.indicator.marked }
        let reads = try await reads()
        XCTAssertGreaterThanOrEqual(reads.count, 1)
        XCTAssertFalse(reads.contains { $0.rid != room.rid || $0.readThreads })
    }

    /// The saved messages stand on screen, and the server knows nothing of it.
    func testSavedMessagesAreNotRead() async throws {
        try await start()
        try await enterRoom("demo-short")
        try await background()
        account = nil
        try await phone.stop()
        try await mock.refuse(true)
        try await phone.start()
        told = 0
        account = try XCTUnwrap(phone.app.selectedAccount)
        try await waitUntil("the saved list", timeout: 30) { rooms.place("demo-short") != .waiting }
        room = try open("demo-short")
        try await waitUntil("the saved messages", timeout: 30) { room.savedRows && messages(room).count == 12 }
        list = ScreenList(room)
        try await list.stand()
        XCTAssertTrue(list.shown.contains(h(9)))
        XCTAssertNil(room.reading.bar)
        XCTAssertTrue(new() == [])
        try await mock.refuse(false)
        account.reconnect()
        try await online()
        try await waitUntil("the page", timeout: 60) {
            if case .failed = room.top { room.loadOlder() }
            return !room.savedRows
        }
        try await waits(for: 9)
        XCTAssertTrue(new().filter { $0.hasPrefix("shown") } == [])
        try await isReadWhileItStands()
    }

    // What comes

    func testAMessageThatComes() async throws {
        try await start()
        try await enterRoom("demo-short")
        try await list.stand()
        try await isRead()
        let id = try await mock.message(in: room.rid, from: "leo", "One more thing")
        try await waitUntil("the message", timeout: 30) { list.index(id) != nil && reading == .firstUnread }
        XCTAssertTrue(phone.core.timelines.last?.firstUnreadId == id)
        XCTAssertNil(room.reading.toNewest)
        list.toEnd()
        try await list.stand()
        try await isRead(2)

        // Scrolled up: it waits below, and the button counts it.
        try await list.drag(to: h(10))
        let second = try await mock.message(in: room.rid, from: "leo", "And another")
        try await waitUntil("the message", timeout: 30) { list.index(second) != nil && reading == .firstUnread }
        try await list.stand()
        XCTAssertEqual(room.reading.toNewest, L10n.room_timeline_new_messages(count: "1"))
        XCTAssertNil(room.reading.bar)
        try await quietWindow()
        var count = try await reads().count
        XCTAssertEqual(count, 2)
        room.reading.goToNewest()
        try await list.go()
        try await isRead(3)

        // Under Notification Center.
        phone.app.scene(.inactive)
        let third = try await mock.message(in: room.rid, from: "leo", "The last one")
        try await waitUntil("the message", timeout: 30) { list.index(third) != nil && reading == .firstUnread }
        list.toEnd()
        try await list.stand()
        try await quietWindow()
        count = try await reads().count
        XCTAssertEqual(count, 3)
        phone.app.scene(.active)
        try await list.stand()
        try await isRead(4)
    }

    // By hand

    func testAMarkThatIsCut() async throws {
        try await start()
        try await enterRoom("demo-long")
        try await list.stand()
        XCTAssertNotNil(room.reading.bar)
        try await mock.answer(.read, .cut)
        room.reading.markRead()
        try await waitUntil("told", timeout: 30) { phone.app.messages.current != nil }
        XCTAssertEqual(
            phone.app.messages.current?.text, L10n.mobile_room_mark_read_failed(error: L10n.errors_network))
        phone.closeMessages()
        phone.expectedLog = ["room not marked as read: network"]
        try await waitUntil("no bar") { room.reading.bar == nil }
        XCTAssertEqual(rooms.latest.sections.row("demo-long")?.indicator.marked, true)
        let before = try await reads().count
        XCTAssertEqual(before, 0)
        // At the next change it is marked.
        try await mock.answer(.read, .ok)
        let id = try await mock.message(in: room.rid, from: "leo", "Anybody here?")
        try await waitUntil("the message", timeout: 30) { list.index(id) != nil }
        list.toEnd()
        try await list.stand()
        try await waitRow("no badge", "demo-long") { !$0.indicator.marked }
        let reads = try await reads()
        XCTAssertFalse(reads.isEmpty || reads.contains { $0.rid != room.rid || $0.readThreads })
    }

    func testAMarkByHand() async throws {
        try await start()
        try await enterRoom("demo-long")
        try await list.stand()
        room.reading.markRead()
        try await isRead()
        try await waitUntil("said") { room.reading.said?.text == L10n.mobile_room_marked_read }
        XCTAssertNil(phone.app.messages.current)
        XCTAssertNil(room.reading.bar)
    }

    // Rooms that need no report

    func testUnreadThreadsAreLeftAlone() async throws {
        try await start()
        try await enterRoom("demo-threads")
        XCTAssertEqual(messages(room).count, 6)
        XCTAssertEqual(reading, .notWaiting)
        try await list.stand()
        XCTAssertTrue(new().contains("shown " + h(6)))
        XCTAssertNil(room.reading.bar)
        try await isUnread()
        XCTAssertEqual(rooms.latest.sections.row("demo-threads")?.indicator.marked, true)
    }

    /// Of a group that was never read only an error is on screen: the core would mark it by `setVisible(true)` alone,
    /// or with the setting any room.
    func testARoomWhosePageFailedIsNotRead() async throws {
        try await start()
        for (rid, marksOnOpen) in [("demo-invited", false), ("demo-short", true)] {
            phone.marksOnOpen(marksOnOpen)
            try await mock.answer(.history, .error)
            room = try open(rid)
            try await waitUntil("the error", timeout: 30) { if case .failed = room.top { true } else { false } }
            XCTAssertEqual(messages(room), [])
            XCTAssertEqual(room.content, .lines, "no list")
            list = ScreenList(room)
            try await list.stand()
            try await quietWindow(1)
            var count = try await reads().filter { $0.rid == rid }.count
            XCTAssertEqual(count, 0, "marked, and only an error was on screen")
            XCTAssertTrue(new() == [])
            // "Retry": the list stands there already, and nothing lays it out.
            try await mock.answer(.history, .ok)
            room.loadOlder()
            try await waitUntil("told", timeout: 30) { new().contains("visible") }
            XCTAssertFalse(messages(room).isEmpty)
            try await waitRow("no badge", rid) { !$0.indicator.marked }
            count = try await reads().filter { $0.rid == rid }.count
            XCTAssertGreaterThanOrEqual(count, 1)
            phone.app.setPath([], for: account.id)
            _ = new()
        }
        phone.marksOnOpen(false)
    }

    /// The core marks these by `setVisible(true)` alone: one without a last seen time, and one whose new messages
    /// are all hidden.
    func testRoomsThatAreReadByOpening() async throws {
        try await start()
        for rid in ["demo-invited", "demo-hidden"] {
            try await enterRoom(rid)
            try await quietWindow(0.3)
            var count = try await reads().filter { $0.rid == rid }.count
            XCTAssertEqual(count, 0)
            list.lay()
            XCTAssertEqual(new().last, "visible")
            try await waitRow("no badge", rid) { !$0.indicator.marked }
            let reads = try await reads()
            count = reads.filter { $0.rid == rid }.count
            XCTAssertGreaterThanOrEqual(count, 1)
            XCTAssertFalse(reads.contains(where: \.readThreads))
            phone.app.setPath([], for: account.id)
        }
        XCTAssertFalse(new().contains { $0.hasPrefix("shown") })
    }
}
