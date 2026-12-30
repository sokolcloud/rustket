import QuartzCore
import XCTest

/// Pass 17: what marks a room as read, and what does not. One sequence per test, each from a fresh start on a
/// server of its own. Of every read but those of a room without anything to see, a frame that is earlier shows the
/// message it is about.
final class ReadingWalk: WalkCase {
    private static let long = "demo-long"
    private static let direct = "demo-dm-priya"
    /// Read, and long enough to be scrolled.
    private static let blocks = "demo-blocks"

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    // Opened

    /// All that is unread stands on screen when the room opens.
    @MainActor
    func testOpened() async throws { try await opened(try Walk(self)) }

    @MainActor
    func testOpenedAnimated() async throws {
        let walk = try Walk(self)
        walk.isAnimated = true
        try await opened(walk)
    }

    @MainActor
    private func opened(_ walk: Walk) async throws {
        let server = try await walk.enterReading()
        try await walk.needMark("demo-short", true)
        try await walk.openRoom("demo-short", "standup")
        let read = try await walk.needRead(server, "demo-short")
        try walk.expectSeen("m:demo-short-h009", before: read, since: 0)
        try await walk.needNoBar()
        try await walk.goBack()
        try await walk.needMark("demo-short", false)
        try await walk.expectOnlyRead(server, ["demo-short"])
    }

    /// The first unread message is far above: opening the room does not read it, the way there does.
    @MainActor
    func testJump() async throws { try await jump(try Walk(self)) }

    @MainActor
    func testJumpAnimated() async throws {
        let walk = try Walk(self)
        walk.isAnimated = true
        try await jump(walk)
    }

    @MainActor
    private func jump(_ walk: Walk) async throws {
        let server = try await walk.enterReading()
        try await walk.needMark(Self.long, true)
        try await walk.openRoom(Self.long, "release-planning")
        try await walk.needRest()
        try walk.expectAtBottom(Walk.message(400))
        let shown = try walk.frame.messages.compactMap { TimelineShown.number($0.id) }
        XCTAssertGreaterThan(try XCTUnwrap(shown.min()), 280, "the first unread message is on screen")
        // The server counts only mentions in a channel.
        try await walk.needBar(nil)
        try await walk.expectNoRead(server, after: 0, "opened at its end")
        try await walk.shoot("jump-01-bar", audited: walk.isAnimated)

        let mark = try await walk.needRest()
        walk.button("bar.jump").tap()
        let read = try await walk.needRead(server, Self.long)
        try await walk.needRest()
        let (first, divider) = (Walk.message(280), "unread:demo-long-h280")
        try walk.expectSeen(first, before: read, since: mark)
        let frame = try walk.frame
        XCTAssertTrue(frame.showsWhole(first), "the first unread message is not wholly on screen")
        XCTAssertTrue(frame.showsWhole(divider), "the line above it is not wholly on screen")
        XCTAssertEqual(
            try XCTUnwrap(frame.line(divider)).bottom, try XCTUnwrap(frame.line(first)).top, accuracy: 1,
            "the line does not stand right above the message")
        try await walk.needNoBar()
        try await walk.shoot("jump-02-first", audited: walk.isAnimated)
        try await walk.goBack()
        try await walk.needMark(Self.long, false)
        try await walk.expectOnlyRead(server, [Self.long])
    }

    // Moved by a finger

    /// A fling goes past the first unread message, which is not read by that, nor by the way back to the end; the
    /// button of the bar reads it.
    @MainActor
    func testFling() async throws {
        let (walk, server) = try await flungPastFirst()
        walk.button("button.newest").tap()
        try await walk.needBar(30)
        try await walk.needRest()
        try walk.expectAtBottom(Walk.message(130, in: Self.direct))
        try await walk.expectNoRead(server, after: 0, "from above the unread messages to the end")
        try await walk.shoot("fling-01-bar")
        walk.button("bar.read").tap()
        try await walk.needRead(server, Self.direct)
        try await walk.needNoBar()
        try await walk.goBack()
        try await walk.needMark(Self.direct, false)
        try await walk.expectOnlyRead(server, [Self.direct])
    }

    /// The same fling, and then a finger brings the message on screen.
    @MainActor
    func testDragged() async throws {
        let (walk, server) = try await flungPastFirst()
        let first = Walk.message(101, in: Self.direct)
        // A list mostly runs on after the finger, and now and then does not: in small steps until the message is right
        // below what is seen, so that only the finger can bring it on screen.
        var mark = try await walk.needRest()
        for _ in 0..<40 where try walk.frame.line(first) == nil {
            walk.drag(by: -80, in: walk.free, velocity: 60)
            mark = try await walk.needRest()
        }
        XCTAssertNotNil(try walk.frame.line(first), "the first unread message is not near")
        XCTAssertFalse(try walk.frame.shows(first), "the first unread message is on screen already")
        try await walk.expectNoRead(server, after: 0, "before the finger brings the message", for: 1)
        walk.drag(by: -300, in: walk.free)
        let read = try await walk.needRead(server, Self.direct)
        try walk.expectSeen(first, before: read, since: mark, underFinger: true)
        try await walk.needNoBar()
        try await walk.expectOnlyRead(server, [Self.direct])
    }

    /// Quick flicks, the first of which brings the first unread message on screen under the finger.
    @MainActor
    func testFlicked() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterReading()
        try await walk.openRoom(Self.direct, "Priya Raman")
        let first = Walk.message(101, in: Self.direct)
        try await walk.bring(Walk.message(112, in: Self.direct), to: 60...450)
        // In small steps until its lower edge is seen: a slow machine shows the finger of a flick for only three frames,
        // and in those it has to bring the message on screen.
        var mark = try await walk.needRest()
        for _ in 0..<40 {
            let frame = try walk.frame
            if let line = frame.line(first), let free = frame.free, line.bottom > free.lowerBound { break }
            walk.drag(by: frame.line(first) == nil ? 80 : 40, in: walk.free, velocity: 60)
            mark = try await walk.needRest()
        }
        XCTAssertFalse(try walk.frame.shows(first), "the first unread message is on screen already")
        try await walk.expectNoRead(server, after: 0, "before the flicks", for: 1)
        for _ in 0..<5 { walk.flick() }
        try await walk.needRest()
        let ends = try walk.frame.messages.compactMap { TimelineShown.number($0.id) }
        guard let newest = ends.max(), newest < 101 else {
            throw Walk.Stuck(what: "the flicks came to rest at \(ends), not above the unread messages")
        }
        let seen = try walk.seen(since: mark)
        let isUnderFinger = seen.contains { $0.movement == "finger" && $0.shows(first) }
        XCTAssertTrue(isUnderFinger, "no finger brought the first unread message on screen")
        try await walk.expectNoRead(server, after: 0, "flicks past the first unread message", for: 5)
        try await walk.expectOnlyRead(server, [])
    }

    /// One hard fling from the end of the room, which ends above all that is unread.
    @MainActor
    private func flungPastFirst() async throws -> (Walk, Mock.Server) {
        let walk = try Walk(self)
        let server = try await walk.enterReading()
        try await walk.openRoom(Self.direct, "Priya Raman")
        let mark = try await walk.needRest()
        try walk.expectAtBottom(Walk.message(130, in: Self.direct))
        try await walk.needBar(30)
        walk.fling()
        try await walk.needRest()
        let first = Walk.message(101, in: Self.direct)
        let ends = try walk.frame.messages.compactMap { TimelineShown.number($0.id) }
        guard let newest = ends.max(), newest < 101, try !walk.stood(first, since: mark) else {
            throw Walk.Stuck(what: "the fling came to rest at \(ends), not above the unread messages")
        }
        XCTAssertTrue(
            try walk.seen(since: mark).contains { $0.line(first) != nil }, "the first unread message did not pass by")
        try await walk.expectNoRead(server, after: 0, "a fling past the first unread message", for: 5)
        // It is below what is seen, where the button leads.
        XCTAssertFalse(walk.element("bar.unread").exists, "a bar for what is below")
        XCTAssertTrue(walk.button("button.newest").exists, "no way to the newest message")
        return (walk, server)
    }

    // At the end of the list

    /// A message that comes is read where the person stands at the end, and further up only once they go there. A
    /// room that was left is not read.
    @MainActor
    func testArrivals() async throws {
        let (walk, server) = try await atEnd(of: Self.blocks, "formatting")
        var mark = try await walk.needRest()
        let new = "m:\(try await walk.mock.message(server, in: Self.blocks, from: "leo", "One more thing"))"
        var read = try await walk.needRead(server, Self.blocks)
        try walk.expectSeen(new, before: read, since: mark)

        try await scrollAway(walk, from: new)
        let below = "m:\(try await walk.mock.message(server, in: Self.blocks, from: "leo", "And another"))"
        try await walk.needNewest(1)
        try await walk.expectNoRead(server, after: 1, "a message below what is seen")
        XCTAssertFalse(walk.element("bar.unread").exists, "a bar for a message below")
        // Without the audit: it changes the text size, and that can bring the message below on screen.
        try await walk.shoot("arrivals-01-button", audited: true)
        mark = try await walk.needRest()
        walk.button("button.newest").tap()
        read = try await walk.needRead(server, Self.blocks, after: 1)
        try walk.expectSeen(below, before: read, since: mark)
        try await walk.needRest()
        try walk.expectAtBottom(below)
        try await walk.need("the button stays at the end") { !walk.button("button.newest").exists }

        try await walk.goBack()
        try await walk.needMark(Self.blocks, false)
        try await walk.mock.message(server, in: Self.blocks, from: "leo", "Nobody is there")
        try await walk.needMark(Self.blocks, true)
        try await walk.expectNoRead(server, after: 2, "a room that was left")
        try await walk.expectOnlyRead(server, [Self.blocks, Self.blocks])
    }

    @MainActor
    private func atEnd(of rid: String, _ name: String) async throws -> (Walk, Mock.Server) {
        let walk = try Walk(self)
        let server = try await walk.enterReading()
        try await walk.openRoom(rid, name)
        try await walk.needRest()
        let frame = try walk.frame
        try walk.expectAtBottom(try XCTUnwrap(frame.messages.last).id)
        try await walk.expectNoRead(server, after: 0, "a room that was read before", for: 1)
        return (walk, server)
    }

    /// Up until the line has left the screen.
    @MainActor
    private func scrollAway(_ walk: Walk, from line: String) async throws {
        for _ in 0..<5 where try walk.frame.line(line) != nil {
            walk.scroll(older: true)
            try await walk.needRest()
        }
        XCTAssertNil(try walk.frame.line(line), "the end is still on screen")
    }

    // A lost connection

    /// What was missed is read once it is seen, at the end of the room.
    @MainActor
    func testCut() async throws {
        let (walk, server) = try await atEnd(of: "demo-quiet", "quiet-corner")
        let mark = try await walk.needRest()
        try await walk.loseServer(server)
        try await walk.needCountdown(atLeast: 1)
        let missed = "m:\(try await walk.mock.message(server, in: "demo-quiet", from: "ines", "You missed this"))"
        try await walk.mock.refuse(server, false)
        let read = try await walk.needRead(server, "demo-quiet")
        try walk.expectSeen(missed, before: read, since: mark)
        try await walk.needLiveRoom()
        try await walk.expectOnlyRead(server, ["demo-quiet"])
    }

    /// While what was missed is still on its way another message comes, right below those that were seen before the
    /// cut: seeing them all says nothing about the many between them, which come later and do not fit on screen.
    @MainActor
    func testCatchingUp() async throws {
        let (walk, server) = try await atEnd(of: "demo-quiet", "quiet-corner")
        try await walk.loseServer(server)
        try await walk.needCountdown(atLeast: 1)
        let missed = "m:\(try await walk.mock.message(server, in: "demo-quiet", from: "ines", "You missed this"))"
        for _ in 1..<40 { try await walk.mock.message(server, in: "demo-quiet", from: "ines", "And this") }
        try await walk.mock.answer(server, on: .sync, how: .hold)
        try await walk.mock.refuse(server, false)
        try await walk.needSockets(server, live: 1)
        try await walk.needTyping(server, in: "demo-quiet", "leo")
        let new = "m:\(try await walk.mock.message(server, in: "demo-quiet", from: "leo", "Something else"))"
        try await walk.need("the new message is not shown") { (try? walk.frame.shows(new)) == true }
        try await walk.needRest()
        XCTAssertNil(try walk.frame.line(missed), "the missed messages are there already")
        XCTAssertTrue(try walk.frame.shows("m:demo-quiet-h005"), "what was seen before is not on screen")
        try await walk.expectNoRead(server, after: 0, "while the app catches up")

        let mark = try await walk.needRest()
        try await walk.mock.answer(server, on: .sync, how: .ok)
        try await walk.needBar(nil)
        try await walk.expectNoRead(server, after: 0, "the first missed message is above what is seen")
        XCTAssertFalse(try walk.stood(missed, since: mark), "the first missed message is on screen")
        try await walk.shoot("catching-up-bar", audited: true)
        walk.button("bar.jump").tap()
        let read = try await walk.needRead(server, "demo-quiet")
        try walk.expectSeen(missed, before: read, since: mark)
        try await walk.expectOnlyRead(server, ["demo-quiet"])
    }

    /// Further up what was missed waits below.
    @MainActor
    func testCutAbove() async throws {
        let (walk, server) = try await atEnd(of: Self.blocks, "formatting")
        try await scrollAway(walk, from: try XCTUnwrap(try walk.frame.messages.last).id)
        try await walk.loseServer(server)
        try await walk.needCountdown(atLeast: 1)
        try await walk.mock.message(server, in: Self.blocks, from: "ines", "You missed this")
        try await walk.mock.refuse(server, false)
        try await walk.needLiveRoom()
        try await walk.needNewest(1)
        try await walk.expectNoRead(server, after: 0, "a missed message below what is seen")
        try await walk.goBack()
        try await walk.needMark(Self.blocks, true)
        try await walk.expectOnlyRead(server, [])
    }

    // Something lies over the list

    /// Notification Center covers the whole app. iOS 27 then takes it to the background, iOS 26 leaves it where it
    /// is: the app itself tells that it is covered, and in the background the last that it told holds.
    @MainActor
    func testUnderNotifications() async throws {
        let (walk, server) = try await atEnd(of: "demo-quiet", "quiet-corner")
        let mark = try await walk.needRest()
        for _ in 0..<5 {
            walk.pullDown(at: 0.3, to: 0.8)
            if try await walk.wait(3, { (try? walk.frame.isActive) == false }) { break }
        }
        try await walk.need("Notification Center does not open", timeout: 1) {
            (try? walk.frame.isActive) == false
        }
        let new = "m:\(try await walk.mock.message(server, in: "demo-quiet", from: "leo", "Under it"))"
        try await walk.expectNoRead(server, after: 0, "under Notification Center", for: 5)
        XCTAssertFalse(try walk.frame.isActive, "Notification Center closed by itself")
        try await walk.shootSystem("notifications-01")
        try await walk.uncover("Notification Center")
        let read = try await walk.needRead(server, "demo-quiet")
        try walk.expectSeen(new, before: read, since: mark)
        try await walk.expectOnlyRead(server, ["demo-quiet"])
    }

    /// A finger holds Notification Center over the upper part of the app, which goes on: its connection lives, and
    /// the list shows what comes. Only while the finger is there the looks tell anything: on a slow machine another
    /// message comes under a finger that stays longer.
    @MainActor
    func testUnderHeldNotifications() async throws {
        let (walk, server) = try await atEnd(of: "demo-quiet", "quiet-corner")
        let holds: [TimeInterval] = [8, 14, 24]
        for (reads, hold) in holds.enumerated() {
            let late = try await held(walk, server, for: hold, after: reads)
            guard late > 0 else {
                return try await walk.expectOnlyRead(server, Array(repeating: "demo-quiet", count: reads + 1))
            }
            guard reads + 1 < holds.count else {
                throw Walk.Stuck(
                    what: "this machine is too slow: the finger was lifted \(late) s before the last look, "
                        + "the last of \(holds.count) times")
            }
        }
    }

    /// One message under a finger that holds for so long. Gives how many seconds the last look came after the finger: more
    /// than 0, and nothing was proved. `before`: the reads so far; there is one more after this.
    @MainActor
    private func held(
        _ walk: Walk, _ server: Mock.Server, for hold: TimeInterval, after before: Int
    ) async throws -> Double {
        let (mark, mock) = (try await walk.needRest(), walk.mock)
        let watch = try XCTUnwrap(walk.frames).watch
        // The finger keeps the test's own thread.
        let meanwhile = Task.detached { () -> (id: String, live: [Int], reads: [Int], end: Double) in
            try await watch.needInactive(timeout: 20)
            let id = try await mock.message(server, in: "demo-quiet", from: "leo", "Under it")
            var (live, reads): ([Int], [Int]) = ([], [])
            for _ in 0..<10 {
                try await Task.sleep(nanoseconds: 300_000_000)
                live.append(try await mock.sockets(server).live)
                reads.append(try await mock.reads(server).count)
            }
            return (id, live, reads, CACurrentMediaTime())
        }
        walk.pullDown(at: 0.3, to: 0.45, holding: hold)
        let (id, live, reads, end) = try await meanwhile.value
        try await walk.need("Notification Center stays") { (try? walk.frame.isActive) == true }
        let covered = try walk.seen(since: mark).drop(while: \.isActive)
        let lifted = try XCTUnwrap(covered.first(where: \.isActive)).time
        let (alive, unread) = (Array(repeating: 1, count: 10), Array(repeating: before, count: 10))
        guard lifted > end else {
            // The room is read once the finger has gone: other numbers of reads can be right here.
            try walk.note(
                "held", "too slow", "held for \(Int(hold)) s, the last look \(Int((end - lifted) * 1000)) ms after it",
                live == alive && reads == unread
                    ? "every number as it should be" : "other numbers: connections \(live), reads \(reads)")
            try await walk.needRead(server, "demo-quiet", after: before)
            return end - lifted
        }
        try walk.note("held", "the last look", "\(Int((lifted - end) * 1000)) ms before the finger was lifted")
        XCTAssertEqual(live, alive, "the connections meanwhile")
        XCTAssertEqual(reads, unread, "the reads meanwhile")
        let read = try await walk.needRead(server, "demo-quiet", after: before)
        try walk.expectSeen("m:\(id)", before: read, since: mark)
        // Seconds before, not frames: it was there all the time that the finger held.
        XCTAssertGreaterThan(try walk.sinceShown("m:\(id)", read, since: mark), 2, "the list did not show it")
        return 0
    }

    /// Control Center lies over the app and stays, and the app goes on under it.
    @MainActor
    func testUnderControls() async throws {
        let (walk, server) = try await atEnd(of: "demo-quiet", "quiet-corner")
        walk.pullDown(at: 0.93, to: 0.5)
        try await covered(walk, server, "Control Center") {
            let live = try await walk.mock.sockets(server).live
            XCTAssertEqual(live, 1, "the connections under Control Center")
            XCTAssertFalse(try walk.frame.isActive, "Control Center closed by itself")
            try await walk.uncover("Control Center")
        }
    }

    /// The app's own, about a link from outside that names another address of the workspace.
    @MainActor
    func testUnderAlert() async throws {
        let (walk, server) = try await atEnd(of: "demo-quiet", "quiet-corner")
        try await walk.openOtherAddress(server)
        try await covered(walk, server, "an alert") {
            try await walk.answer("app.close")
            try await walk.needNoAlert()
        }
    }

    /// The menu of a message. The room counts as shown all the while: the line over the unread messages stays.
    @MainActor
    func testUnderMenu() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterReading()
        let room = "demo-short"
        try await walk.openRoom(room, "standup")
        try await walk.needRead(server, room)
        let mark = try await walk.needRest()
        let (divider, first) = ("unread:demo-short-h009", "m:demo-short-h009")
        func expectDivider(_ what: String) throws {
            let frame = try walk.frame
            let (above, below) = (frame.line(divider), frame.line(first))
            XCTAssertNotNil(above, "no line over the unread messages \(what)")
            XCTAssertEqual(above?.bottom ?? 0, below?.top ?? 0, accuracy: 1, "the line stands elsewhere \(what)")
        }
        try expectDivider("before the menu")
        try await walk.openMenu("m:demo-short-h011")
        try await covered(walk, server, "the menu of a message", in: room, after: 1) {
            try expectDivider("under the menu")
            try await walk.closeMenu()
        }
        try expectDivider("after the menu")
        try walk.expectNeverHidden(try walk.seen(since: mark), "a menu was opened and closed")
    }

    /// The page of "Select text…".
    @MainActor
    func testUnderSheet() async throws {
        let (walk, server) = try await atEnd(of: "demo-quiet", "quiet-corner")
        try await walk.openTextPage("m:demo-quiet-h004")
        try await covered(walk, server, "the page of a text") { try await walk.closeTextPage() }
    }

    /// A message comes meanwhile: the list shows it, and it is read only once `uncover` has done its work.
    @MainActor
    private func covered(
        _ walk: Walk, _ server: Mock.Server, _ what: String, in rid: String = "demo-quiet", after reads: Int = 0,
        uncover: () async throws -> Void
    ) async throws {
        let mark = walk.frames?.mark ?? 0
        let new = "m:\(try await walk.mock.message(server, in: rid, from: "leo", "Under it"))"
        try await walk.need("the message is not shown under \(what)") { (try? walk.frame.shows(new)) == true }
        try await walk.expectNoRead(server, after: reads, "under \(what)")
        try await walk.shootSystem("\(walk.method)")
        try await walk.expectNoRead(server, after: reads, "under \(what)", for: 0)
        try await uncover()
        let read = try await walk.needRead(server, rid, after: reads)
        try walk.expectSeen(new, before: read, since: mark)
        try await walk.expectOnlyRead(server, Array(repeating: rid, count: reads + 1))
    }

    // Nothing that one could see

    /// Rooms that are read by opening them, since no message of theirs says where to begin, and two that stay as
    /// they are.
    @MainActor
    func testNothingToSee() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterReading()
        // Read before, and without a message.
        try await walk.openRoom("demo-empty", "new-room")
        try await walk.goBack()
        // Only two of its threads are unread, and they stay so.
        try await walk.needMark("demo-threads", true)
        try await walk.openRoom("demo-threads", "roadmap")
        try await walk.needRest()
        // Longer than the app waits before it asks the server why a room is unread.
        try await walk.expectNoRead(server, after: 0, "a room with unread threads alone", for: 6)
        XCTAssertFalse(walk.element("bar.unread").exists, "a bar for threads")
        try await walk.goBack()
        try await walk.needMark("demo-threads", true)

        // Nobody of the account was ever there.
        try await walk.needMark("demo-invited", true)
        try await walk.openRoom("demo-invited", "offsite")
        try await walk.needRead(server, "demo-invited")
        try await walk.goBack()
        try await walk.needMark("demo-invited", false)

        // The room hides what is new. The app may ask twice.
        try await walk.needMark("demo-hidden", true)
        try await walk.openRoom("demo-hidden", "arrivals")
        let times = try await walk.needReads(server, after: 1).count
        try await walk.goBack()
        try await walk.needMark("demo-hidden", false)
        try await walk.expectOnlyRead(server, ["demo-invited"] + Array(repeating: "demo-hidden", count: times))
    }

    /// An invitation: a room without a message that is unread all the same.
    @MainActor
    func testInvitation() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterRooms("rooms", state: Walk.freshState())
        try await walk.needLiveRooms()
        try await walk.needMark("demo-offsite", true)
        try await walk.openRoom("demo-offsite", "offsite")
        XCTAssertFalse(walk.element("timeline").exists, "a list without messages")
        try await walk.needRead(server, "demo-offsite")
        try await walk.goBack()
        try await walk.needMark("demo-offsite", false)
        try await walk.expectOnlyRead(server, ["demo-offsite"])
    }

    // The server refuses

    /// The app says that the room is still unread, and does it later.
    @MainActor
    func testRefused() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterReading()
        try await walk.openRoom(Self.long, "release-planning")
        try await walk.needBar(nil)
        try await walk.mock.answer(server, on: .read, how: .error)
        walk.button("bar.read").tap()
        try await walk.need(walk.element("message.text"), "message.text")
        let beginning = try walk.beginning("mobile.room.mark_read_failed")
        XCTAssertTrue(walk.element("message.text").label.hasPrefix(beginning), "another message")
        try await walk.shoot("refused-01-message", audited: true)
        try await walk.needMessageToGo()
        // The person has done with it: the bar does not come back, and the list still has the mark.
        XCTAssertFalse(walk.element("bar.unread").exists, "the bar over the messages after \"Mark as read\"")
        try await walk.mock.answer(server, on: .read, how: .ok)
        try await walk.expectNoRead(server, after: 0, "nothing has changed", for: 5)
        // A new connection brings it about.
        try await walk.mock.kill(server)
        try await walk.needRead(server, Self.long)
        try await walk.goBack()
        try await walk.needMark(Self.long, false)
        try await walk.expectOnlyRead(server, [Self.long])
    }

    override func tearDown() { Walk.end() }
}
