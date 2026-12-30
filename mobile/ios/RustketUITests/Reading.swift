import QuartzCore
import XCTest

/// Which rooms the app has marked as read, and what stood on screen before it did. The rooms are the mock's
/// invented ones: a failure may name them and their messages by id.
extension Walk {
    // What the server heard

    /// No room was opened: nothing is marked as read, and no messages are fetched.
    func expectNothingRead(
        _ server: Mock.Server, file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        try await expectRead(
            server, [], never: ["read", "history", "messages", "sync", "openroom", "chat."], file: file, line: line)
    }

    /// Exactly these rooms are read, each as often as it stands here and in this order, and none by its threads.
    /// Rooms were opened.
    func expectOnlyRead(
        _ server: Mock.Server, _ rooms: [String], file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        let asked = try await mock.requests(server).contains("/api/v1/rooms.history")
        XCTAssertTrue(asked, "no room was opened", file: file, line: line)
        try await expectRead(server, rooms, never: ["unread", "readthread"], file: file, line: line)
    }

    private func expectRead(
        _ server: Mock.Server, _ rooms: [String], never: [String], file: StaticString, line: UInt
    ) async throws {
        let end = Date().addingTimeInterval(20)
        while try await mock.reads(server).count < rooms.count, Date() < end {
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        // One too many would come on the heels of what the walk did last.
        try await Task.sleep(nanoseconds: 1_000_000_000)
        let reads = try await mock.reads(server)
        XCTAssertEqual(reads.map(\.rid), rooms, "the rooms marked as read", file: file, line: line)
        XCTAssertFalse(reads.contains(where: \.readThreads), "threads marked as read", file: file, line: line)
        let paths = Set(try await mock.requests(server))
        XCTAssertTrue(paths.contains("/api/v1/rooms.get"), "the server was not asked", file: file, line: line)
        // An avatar's address has the name of its room.
        for path in paths where !path.hasPrefix("/avatar/") && never.contains(where: path.lowercased().contains) {
            XCTFail("the app asked for \(path)", file: file, line: line)
        }
    }

    /// Nothing more than `reads` is marked as read within `seconds`.
    func expectNoRead(
        _ server: Mock.Server, after reads: Int, _ what: String, for seconds: TimeInterval = 3,
        file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        let end = Date().addingTimeInterval(seconds)
        repeat {
            let now = try await mock.reads(server)
            guard now.count == reads else {
                return XCTFail(
                    "\(what): marked as read: \(now.dropFirst(reads).map(\.rid))", file: file, line: line)
            }
            try await Task.sleep(nanoseconds: 100_000_000)
        } while Date() < end
    }

    /// The read after the first `reads` ones; it is of the room `rid`, and no other comes with it.
    @discardableResult
    func needRead(
        _ server: Mock.Server, _ rid: String, after reads: Int = 0, file: StaticString = #filePath, line: UInt = #line
    ) async throws -> Mock.Read {
        let new = try await needReads(server, after: reads)
        XCTAssertEqual(new.map(\.rid), [rid], "marked as read", file: file, line: line)
        return new[0]
    }

    /// Those after the first `reads` ones: one at least.
    func needReads(_ server: Mock.Server, after reads: Int) async throws -> [Mock.Read] {
        let end = Date().addingTimeInterval(20)
        while try await mock.reads(server).count <= reads {
            if Date() >= end { try await need("nothing is marked as read", timeout: 0) { false } }
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        try await Task.sleep(nanoseconds: 1_000_000_000)
        return Array(try await mock.reads(server).dropFirst(reads))
    }

    // What stood on screen before

    /// A frame's time by the clock of the mock's `atMs`. The frames have the Mac's time since its start, which the
    /// simulator shares.
    private static func at(_ frame: FrameLog.Frame) -> Double {
        Date().timeIntervalSince1970 - CACurrentMediaTime() + frame.time
    }

    /// The message was where one sees it in a frame since `mark`, and only then the read came. A frame's time is the
    /// one at which the screen shows it, and a list at rest is told of only after some. `underFinger`: a line that
    /// goes with the finger counts in the very frame that is being drawn, which the screen shows one later; the read
    /// comes before the finger is lifted.
    func expectSeen(
        _ id: String, before read: Mock.Read, since mark: Int, underFinger: Bool = false,
        file: StaticString = #filePath, line: UInt = #line
    ) throws {
        let seconds = try sinceShown(id, read, since: mark)
        XCTAssertGreaterThan(
            seconds, underFinger ? -1.0 / 60 : 0, "read before \(id) was on screen, s", file: file, line: line)
        if underFinger {
            let frames = try seen(since: mark).drop { !$0.shows(id) }
            let lifted = try XCTUnwrap(frames.first { $0.finger == nil }, "the finger is still there")
            XCTAssertLessThan(
                read.atMs / 1000, Self.at(lifted), "\(id) was read only without the finger", file: file, line: line)
        }
        try note("read", id, "\(Int(seconds * 1000)) ms after the first frame that shows it")
    }

    /// How many seconds before the read the first frame since `mark` came that shows the message.
    func sinceShown(_ id: String, _ read: Mock.Read, since mark: Int) throws -> Double {
        let seen = try seen(since: mark)
        // A list tells a frame twice a second at least: else the two clocks are not the same.
        let age = Date().timeIntervalSince1970 - (seen.last.map(Self.at) ?? 0)
        guard (-0.1...3).contains(age) else { throw Stuck(what: "the last frame is \(age) s old") }
        guard let first = seen.first(where: { $0.shows(id) }) else {
            throw Stuck(what: "\(id) was never on screen")
        }
        return read.atMs / 1000 - Self.at(first)
    }

    /// Where the list came to rest since `mark`, the message was on screen: the app has to take it for seen. A finger
    /// that flicks the list does not count.
    func stood(_ id: String, since mark: Int) throws -> Bool {
        let seen = try seen(since: mark)
        return zip(seen, seen.dropFirst()).contains { frame, next in
            guard frame.shows(id) else { return false }
            return next.number - frame.number > 2 && frame.finger == nil
        }
    }

    // The bar and the button

    /// The bar over the messages is there and says how many are unread; nil: that some are.
    func needBar(_ count: Int?, file: StaticString = #filePath, line: UInt = #line) async throws {
        try await need(element("bar.unread"), "bar.unread")
        let said =
            try count.map { try words("room_timeline.unread_count", count: $0) } ?? words("room_timeline.unread")
        // The words are a button where there is a place to jump to.
        let shown = [element("bar.jump"), element("bar.words")].first { $0.exists }
        XCTAssertTrue(
            shown?.label.hasPrefix(said) ?? false, "the bar does not say: \(said)", file: file, line: line)
    }

    func needNoBar() async throws {
        try await need("the bar over the messages stays") { !element("bar.unread").exists }
    }

    /// The button says that so many new messages wait below.
    func needNewest(_ count: Int) async throws {
        let label = try words("room_timeline.new_messages", ["count": "\(count)"])
        try await need("the button does not count \(count)") {
            button("button.newest").exists && button("button.newest").label == label
        }
    }

    /// The number that the button says, 0 without one.
    private func newest() throws -> Int {
        let button = button("button.newest")
        guard button.exists else { return 0 }
        let label = button.label
        return try (1...9).first { try label == words("room_timeline.new_messages", ["count": "\($0)"]) } ?? 0
    }

    /// The bar with a number and without one, and the button with a number, over the messages of rooms that stay
    /// unread. With `turned` also on a turned phone.
    func shootUnread(_ server: Mock.Server, turned: Bool = false) async throws {
        try await openRoom("demo-dm-priya", "Priya Raman")
        try await needBar(30)
        try await needRest()
        expectTargets(["bar.jump", "bar.read"])
        try await shoot("unread-01-number")
        // What comes stays below, and what is unread already far above.
        for _ in 0..<5 where try frame.line(Self.message(130, in: "demo-dm-priya")) != nil {
            scroll(older: true)
            try await needRest()
        }
        try await mock.message(server, in: "demo-dm-priya", from: "priya", "One more thing")
        try await needNewest(1)
        try await needBar(31)
        expectTargets(["bar.jump", "bar.read", "button.newest"])
        try await shoot("unread-02-button")
        if turned {
            try await turn()
            try await needRest()
            // The audit can have shown the end of the list in small text: what stood there does not count any more.
            let before = try newest()
            try await mock.message(server, in: "demo-dm-priya", from: "priya", "And another")
            try await needNewest(before + 1)
            expectTargets(["button.newest"])
            try await shoot("unread-03-turned")
            try await turn(to: .portrait)
        }
        try await goBack()
        try await openRoom("demo-long", "release-planning")
        try await needBar(nil)
        try await needRest()
        expectTargets(["bar.jump", "bar.read"])
        try await shoot("unread-04-plain")
        // Of neither room the first unread message was on screen.
        try await expectOnlyRead(server, [])
    }

    /// Wide and high enough for a finger.
    private func expectTargets(_ ids: [String], file: StaticString = #filePath, line: UInt = #line) {
        for id in ids {
            let size = button(id).frame.size
            XCTAssertGreaterThanOrEqual(min(size.width, size.height), 43.99, "\(id): \(size)", file: file, line: line)
        }
    }

    // What the system lays over the app

    /// From the screen's upper edge, `x` and `y` in parts of the screen: Notification Center, or Control Center near
    /// the right end.
    func pullDown(at x: CGFloat, to y: CGFloat, holding: TimeInterval = 0) {
        let screen = Self.springboard
        screen.coordinate(withNormalizedOffset: CGVector(dx: x, dy: 0.002)).press(
            forDuration: 0.1, thenDragTo: screen.coordinate(withNormalizedOffset: CGVector(dx: x, dy: y)),
            withVelocity: .default, thenHoldForDuration: holding)
    }

    /// Pushes either of them off the app. One that is still loading on a slow machine can stay: then once more, but only
    /// while the app says that it is covered, since with none there it would leave the app.
    func uncover(_ what: String) async throws {
        for _ in 1...3 {
            pushUp()
            if try await wait(10, { (try? frame.isActive) == true }) { return }
            try note(what, "lost drag", "it still lies over the app")
        }
        try await need("\(what) stays", timeout: 0) { false }
    }

    /// From the lower edge.
    func pushUp() {
        let screen = Self.springboard
        screen.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.995)).press(
            forDuration: 0.05, thenDragTo: screen.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.2)))
    }

    // The list of the rooms

    /// The room's line says that something is unread, or that nothing is.
    func needMark(_ rid: String, _ isUnread: Bool) async throws {
        try await reachRow("room.\(rid)")
        try await need("\(rid) is \(isUnread ? "read" : "unread") in the list") {
            (element("room.\(rid)").value as? String ?? "").isEmpty != isUnread
        }
    }
}

extension RoomsShown.Line {
    /// The same line without anything unread.
    var asRead: Self { Self(id: id, label: label, value: "", frame: frame, badge: nil) }
}
