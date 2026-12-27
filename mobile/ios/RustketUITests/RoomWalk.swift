import XCTest

/// Pass 12: a room and its messages, one sequence per test, each from a fresh start on a server of its own. What
/// stays in its place is looked at in every frame that the app draws.
final class RoomWalk: WalkCase {
    private static let long = "demo-long"

    @MainActor
    override func setUp() async throws {
        continueAfterFailure = true
        XCUIDevice.shared.orientation = .portrait
    }

    /// A short room from the list and back; the bar of a direct message says who is there.
    @MainActor
    func testThereAndBack() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterReading()
        let before = try walk.rooms.lines
        try await walk.openRoom("demo-quiet", "quiet-corner")
        XCTAssertEqual(walk.element("room.title").value as? String, try walk.words("create_room.kind_channel"))
        try await walk.needRest()
        let rows = (1...5).map { "row.demo-quiet-h00\($0)" }
        let lines = try walk.timeline.lines
        XCTAssertEqual(
            lines.map(\.id),
            ["timeline.top", "day.2026-12-19"] + rows[..<2] + ["day.2026-12-20"] + rows[2...])
        XCTAssertEqual(lines.first { $0.id == "day.2026-12-20" }?.label, try walk.words("room_timeline.yesterday"))
        XCTAssertTrue(
            walk.element("timeline.top").staticTexts[try walk.words("room_timeline.start_of_conversation")].exists,
            "not the start of the conversation")
        XCTAssertTrue(
            walk.element("timeline.top").staticTexts[try walk.words("mobile.room.only_reading")].exists,
            "the start does not say what is missing")
        try await walk.shoot("quiet-01")
        try await walk.goBack()
        XCTAssertEqual(try walk.rooms.lines, before, "the list after the room")

        try await walk.reachRow("room.demo-dm-priya")
        let further = try walk.rooms.lines
        try await walk.openRoom("demo-dm-priya", "Priya Raman")
        let value = walk.element("room.title").value as? String ?? ""
        XCTAssertTrue(value.hasSuffix(try walk.words("status_menu.online")), "the bar does not say who is there")
        try await walk.shoot("direct-01")
        try await walk.goBack()
        XCTAssertEqual(try walk.rooms.lines, further, "the list after the second room")
        // The first room was read before, and in the second the first unread message is far above.
        try await walk.expectOnlyRead(server, [])
    }

    /// The first page above comes while the list rests with its oldest message on screen, the next ones under
    /// flings. Every message is shown once, in its order.
    @MainActor
    func testPages() async throws {
        let (walk, server) = try await Walk.inLongRoom(self)
        try await walk.mock.answer(server, on: .history, how: .hold)
        let beginning = walk.frames?.mark ?? 0
        try await walk.reachTop(dragging: true)
        try await walk.needRing()
        let mark = try await walk.needRest()
        let (old, next) = (Walk.message(351), Walk.message(352))
        let before = try walk.frame
        let height = try XCTUnwrap(before.line(old).map { $0.bottom - $0.top }, "the oldest message is not on screen")
        XCTAssertNotNil(before.line(next), "the second message is not on screen")
        let drags = try walk.expectSmooth(try walk.seen(since: beginning), "drags")
        XCTAssertGreaterThan(drags.fingers, 0, "no frame under a finger")
        try await walk.shoot("pages-01-ring", audited: true, still: false)
        try await walk.mock.answer(server, on: .history, how: .ok)
        try await walk.need("the page does not come") { (try? walk.frame.line(Walk.message(350))) != nil }
        try await walk.needRest()
        let after = try XCTUnwrap(try walk.frame.line(old))
        XCTAssertLessThan(after.bottom - after.top, height - 1, "the message keeps the name above it")
        let moving = Set((before.lines ?? []).map(\.id).filter { !$0.hasPrefix("m:") })
        walk.expectStill(try walk.seen(since: mark), after: "a page above", bottoms: [old], changed: moving)
        try await walk.shoot("pages-02-page")
        try await walk.needRest()
        try await flingPages(walk, since: beginning, to: 151)
        try await walk.expectOnlyRead(server, try readByFlings(walk, since: beginning))
    }

    /// The judge of the flings, on frames made up by UIKit's rule: one that hangs, draws one late and then two in
    /// one, or stands in the middle of its frames after that is as good as any. One that is shifted by 3 points for
    /// good or for a frame, or that is slowed, is not. Two shifts it cannot tell: forward by less than a frame's way
    /// in the last frames from a frame that was skipped, and back where the list met its end from UIKit's own turn.
    @MainActor
    func testWhatIsAFling() throws {
        for (hangs, name) in [([:], "none"), ([20: 2], "20: 2"), ([20: 10.4], "20: 10.4"), ([2: 10], "2: 10")]
            + [([20: 1.4, 21: 0.6], "20: 1.4"), ([12: 3, 40: 40], "12: 3, 40: 40")]
        {
            XCTAssertLessThanOrEqual(try fling(hangs: hangs), 1, name)
        }
        // One frame's way after the time of three, and then two in one twice, until the list is where it belongs.
        for place in [12, 20, 45, 60, 70] {
            let late = [place: 3.0, place + 1: 1, place + 2: 1]
            let ways = [place + 1: 2.0, place + 2: 2]
            XCTAssertLessThanOrEqual(try fling(hangs: ways, late: late), 1, "late at \(place)")
            for by in [3.0, -3, 30, -30] {
                let shifted = try fling(hangs: ways, late: late, shift: (place + 5, by), back: true)
                XCTAssertGreaterThan(shifted, 1, "late at \(place), a frame after it: \(by)")
            }
        }
        // Two in one three times, each in the time of one frame, and then one: nothing is out of place.
        for place in [5, 12, 20, 45] {
            let late = [place: 4.0, place + 1: 1, place + 2: 1, place + 3: 1]
            let ways = [place + 1: 2.0, place + 2: 2, place + 3: 2]
            XCTAssertLessThanOrEqual(try fling(hangs: ways, late: late), 1, "three times after \(place)")
            for by in [3.0, -3, 30, -30] {
                let shifted = try fling(hangs: ways, late: late, shift: (place + 6, by), back: true)
                XCTAssertGreaterThan(shifted, 1, "three times after \(place), a frame after it: \(by)")
            }
        }
        // One frame's way after the time of six, and the rest in the next one, also in the last frames of all.
        for place in [12, 45, 70, 80, 84, 88] {
            let made = try fling(hangs: [place + 1: 6], late: [place: 6, place + 1: 1])
            XCTAssertLessThanOrEqual(made, 1, "made up after \(place)")
            guard place < 88 else { continue }
            XCTAssertGreaterThan(try fling(late: [place: 6]), 1, "never made up after \(place)")
        }
        // Where the list goes a pixel in a frame, ten frames in time tell nothing of the clock.
        for place in 125...170 {
            let made = try fling(place + 12, hangs: [place + 1: 6], late: [place: 5.3, place + 1: 1.7])
            XCTAssertLessThanOrEqual(made, 1, "late at \(place), near its end")
        }
        for by in [3.0, -3, 30, -30] {
            for place in [3, 5, 8, 15, 20, 21, 30, 45, 75] {
                XCTAssertGreaterThan(try fling(shift: (place, by)), 1, "\(place): \(by)")
                XCTAssertGreaterThan(try fling(shift: (place, by), back: true), 1, "a frame at \(place): \(by)")
            }
            for place in [15, 20, 21, 30, 45] {
                XCTAssertGreaterThan(try fling(hangs: [20: 10.4], shift: (place, by)), 1, "\(place): \(by), a hang")
            }
        }
        for place in 82...84 { XCTAssertGreaterThan(try fling(shift: (place, 30)), 1, "\(place): 30") }
        XCTAssertGreaterThan(try fling(slowed: (30, 0.98)), 1, "a fling that is slowed")
        // The oldest message, alone on screen, loses the name above it when a page comes.
        XCTAssertLessThanOrEqual(try fling(shrinks: 30), 1, "a message that gets lower")
        // A page changes nothing, also when its frame or the next one is late.
        for hangs in [[:], [25: 2], [26: 3]] as [[Int: Double]] {
            XCTAssertLessThanOrEqual(try fling(hangs: hangs, page: 25), 1, "a page, \(hangs)")
            for by in [3.0, -3, 10, -10, 20, -20, 40, -40] {
                let shifted = try fling(hangs: hangs, shift: (25, by), page: 25)
                XCTAssertGreaterThan(shifted, 1, "a page that moves the lines by \(by), \(hangs)")
            }
            let slowed = try fling(hangs: hangs, slowed: (25, 0.98), page: 25)
            XCTAssertGreaterThan(slowed, 1, "a page that slows the list, \(hangs)")
        }
        // The list went 22 points in the frame before. From nearer to its end UIKit may turn it round before the page
        // is there, and only then a loss is no fault.
        let ends: [(hangs: [Int: Double], near: Double, far: Double)] =
            [([:], 21, 26), ([25: 2], 43, 52), ([26: 3], 21, 26)]
        for (hangs, near, far) in ends {
            for by in [0.97, 0.9, 0.5] {
                let turned = try fling(hangs: hangs, slowed: (25, by), page: 25, room: near, turned: true)
                XCTAssertLessThanOrEqual(turned, 1, "\(near) points from its end, \(by), \(hangs)")
            }
            let shifted = try fling(hangs: hangs, shift: (25, 40), page: 25, room: near, turned: true)
            XCTAssertGreaterThan(shifted, 1, "\(near) points from its end, shifted, \(hangs)")
            for by in [0.98, 0.9, 0.5] {
                let slowed = try fling(hangs: hangs, slowed: (25, by), page: 25, room: far)
                XCTAssertGreaterThan(slowed, 1, "\(far) points from its end, \(by), \(hangs)")
            }
        }
    }

    /// The worst that the judge finds in `count` frames, 3,000 points a second at the beginning. `hangs`: how many frames long one is;
    /// `late`: how many it took, where that is not the same; from the frame of `shift` on all are off by so much, or
    /// that one alone; before `page` the oldest message is the first, and its upper end `room` points away at last.
    /// `turned`: the judge has to say that it met the end.
    @MainActor
    private func fling(
        _ count: Int = 90, hangs: [Int: Double] = [:], late: [Int: Double] = [:], shift: (at: Int, by: Double) = (0, 0),
        back: Bool = false, slowed: (at: Int, by: Double) = (0, 1), shrinks: Double = 0, page: Int? = nil,
        room: Double? = nil, turned: Bool = false
    ) throws -> Double {
        var (frames, time, place, speed) = ([FrameLog.Frame](), 0.0, 0.0, 3.0)
        for number in 0..<count {
            let long = hangs[number] ?? 1
            let left = pow(0.998, long * 1000 / 60)
            place += speed / -log(0.998) * (1 - left)
            speed *= left * (number == slowed.at ? slowed.by : 1)
            time += late[number] ?? long
            let isOff = back ? number == shift.at : number >= shift.at
            let bottom = ((place + (isOff ? shift.by : 0)) * 3).rounded() / 3
            let top = bottom - (number >= 30 ? 900 - shrinks : 900)
            let above = page.map { number < $0 ? "top" : "m:l" } ?? "d:d"
            let highest = room.flatMap { number + 1 == page ? 100 - $0 : nil } ?? top - 40
            let frame = """
                {"number": \(number), "time": \(time / 60), "movement": "fling", "isActive": true,
                "free": [100, 800], "lines": [{"id": "\(above)", "top": \(highest), "bottom": \(top)},
                {"id": "m:m", "top": \(top), "bottom": \(bottom)}, {"id": "end", "top": 5000, "bottom": 5020}]}
                """
            frames.append(try JSONDecoder().decode(FrameLog.Frame.self, from: Data(frame.utf8)))
        }
        let motion = ListMotion(frames)
        XCTAssertEqual(motion.flings.count, 1)
        XCTAssertEqual(motion.pages, page == nil ? 0 : 1)
        XCTAssertEqual(motion.flings.first?.isTurned, turned)
        let judged = try XCTUnwrap(motion.flings.first?.judged)
        return max(judged.jump, judged.flash, judged.ahead / 2, judged.behind / 4)
    }

    /// A late frame of a fling excuses what the list passed in its time, not what it jumped over.
    @MainActor
    func testWhatAFlingPasses() throws {
        // Messages of 100 points in a list of 700; the third frame is late, and the fourth, which takes `next`, shows
        // what it has `owed`.
        func passed(
            speed: Double, late: Double, jump: Double = 0, owed: Double = 0, next: Double = 1 / 60
        ) throws -> Set<Int> {
            var (frames, time, place) = ([FrameLog.Frame](), 0.0, 0.0)
            for number in 0..<6 {
                let long = number == 2 ? late : number == 3 ? next : 1.0 / 60
                time += long
                place += number == 2 && owed > 0 ? 0 : speed * min(long, 0.5)
                place += number == 2 ? jump : number == 3 ? owed : 0
                let lines = (1...400).compactMap { message -> String? in
                    let bottom = 800 + place - Double(400 - message) * 100
                    guard bottom > 100, bottom < 900 else { return nil }
                    return #"{"id": "m:long-h\#(message)", "top": \#(bottom - 100), "bottom": \#(bottom)}"#
                }
                let frame = #"""
                    {"number": \#(number), "time": \#(time), "movement": "fling", "isActive": true,
                    "free": [100, 800], "lines": [\#(lines.joined(separator: ","))]}
                    """#
                frames.append(try JSONDecoder().decode(FrameLog.Frame.self, from: Data(frame.utf8)))
            }
            return Walk.passed(in: frames)
        }
        XCTAssertEqual(try passed(speed: 6000, late: 1 / 60), [], "no late frame")
        XCTAssertGreaterThan(try passed(speed: 12_000, late: 0.13).count, 5, "a quick fling")
        XCTAssertEqual(try passed(speed: 3000, late: 0.13, jump: 6000), [], "it jumped")
        XCTAssertEqual(try passed(speed: 3000, late: 0.07, jump: 20_000), [], "it jumped far")
        for next in [1.0 / 60, 0.09] {
            let caughtUp = try passed(speed: 5000, late: 2.4, owed: 2400, next: next)
            XCTAssertGreaterThan(caughtUp.count, 17, "17 were never seen: it stood still, then caught up")
            let jumped = try passed(speed: 5000, late: 2.4, owed: 6000, next: next)
            XCTAssertEqual(jumped, [], "it stood still, then jumped")
            let prompt = try passed(speed: 5000, late: 1 / 60, owed: 2400, next: next)
            XCTAssertEqual(prompt, [], "it did not stand still")
        }
    }

    /// The same flings while the app draws its animations.
    @MainActor
    func testPagesAnimated() async throws {
        let walk = try Walk(self)
        walk.isAnimated = true
        let server = try await walk.enterReading()
        try await walk.openRoom(Self.long, "release-planning")
        let mark = try await walk.needRest()
        try await flingPages(walk, since: mark, to: 201)
        try await walk.expectOnlyRead(server, try readByFlings(walk, since: mark))
    }

    /// The flings go past the first unread message, and it is as it is whether one of them ends with it on screen:
    /// then, and only then, the room is read.
    @MainActor
    private func readByFlings(_ walk: Walk, since mark: Int) throws -> [String] {
        let isSeen = try walk.stood(Walk.message(280), since: mark)
        try walk.note("read", walk.method, isSeen ? "a fling ended at the first unread message" : "none did")
        return isSeen ? [Self.long] : []
    }

    @MainActor
    private func flingPages(_ walk: Walk, since beginning: Int, to oldest: Int) async throws {
        let mark = walk.frames?.mark ?? 0
        for _ in 0..<60 {
            walk.fling()
            try await walk.needRest()
            let shown = try walk.timeline
            XCTAssertEqual(shown.faults, [])
            if let first = shown.messages.compactMap(TimelineShown.number).min(), first <= oldest { break }
        }
        let flings = try walk.expectSmooth(try walk.seen(since: mark), "flings")
        XCTAssertGreaterThan(flings.pages, 0, "no page came under a fling")
        walk.expectWhole(try walk.seen(since: beginning), oldest...400)
    }

    /// At the lower end a new message is seen at once. Further up nothing moves, whatever comes, changes or goes.
    @MainActor
    func testLive() async throws {
        let (walk, server) = try await Walk.inLongRoom(self)
        let new = "m:\(try await walk.mock.message(server, in: Self.long, from: "leo", "One more thing\nand another"))"
        try await walk.need("the message is not shown") { (try? walk.frame.line(new)) != nil }
        try await walk.needRest()
        try walk.expectAtBottom(new)
        try await walk.shoot("live-01-new")

        // The tall `h365` begins above what is seen.
        let (tall, anchor) = (Walk.message(365), Walk.message(366))
        try await walk.bring(anchor, to: 60...220)
        var mark = try await walk.needRest()
        let place = try walk.frame
        XCTAssertLessThan(try XCTUnwrap(place.line(tall)).top, try XCTUnwrap(place.free).lowerBound)
        _ = try await walk.mock.message(server, in: Self.long, from: "leo", "And one that nobody sees yet")
        // What the server tells after the message comes after it.
        try await walk.mock.typing(server, in: Self.long, "leo", true)
        try await walk.need(walk.element("room.typing"), "room.typing")
        try await walk.shoot("live-02-typing", audited: true)
        try await walk.mock.typing(server, in: Self.long, "leo", false)
        try await walk.need("somebody still types") { !walk.element("room.typing").exists }
        walk.expectStill(try walk.seen(since: mark), after: "a message below and somebody who typed")

        mark = try await walk.needRest()
        try await walk.mock.edit(server, "demo-long-h365", in: Self.long, "Shorter")
        try await walk.need("the message above does not change") {
            (try? walk.frame.line(tall)).flatMap { $0 }.map { $0.bottom - $0.top < 100 } ?? false
        }
        try await walk.needRest()
        let above = Set(try walk.seen(since: mark)[0].messages.map(\.id).prefix { $0 != tall })
        walk.expectStill(
            try walk.seen(since: mark), after: "a shorter message above", bottoms: [tall],
            changed: above.union((place.lines ?? []).map(\.id).filter { !$0.hasPrefix("m:") }))

        mark = try await walk.needRest()
        let frame = try walk.frame
        let uppermost = try XCTUnwrap(frame.uppermost).id
        let gone = frame.messages.map(\.id).prefix { $0 != uppermost } + [uppermost]
        let stays = try XCTUnwrap(frame.messages.dropFirst(gone.count).first).id
        try await walk.mock.delete(server, String(uppermost.dropFirst(2)), in: Self.long)
        try await walk.need("the message stays") { (try? walk.frame).map { $0.line(uppermost) == nil } ?? false }
        try await walk.needRest()
        // The next one may get the name above it.
        walk.expectStill(
            try walk.seen(since: mark), after: "the uppermost message was deleted", bottoms: [stays],
            changed: Set(gone).union((frame.lines ?? []).map(\.id).filter { !$0.hasPrefix("m:") }))
        try await walk.shoot("live-03-deleted")
        // What came is not the first unread message, which is far above.
        try await walk.expectOnlyRead(server, [])
    }

    /// Few messages stand at the lower end, and stay there under the strip.
    @MainActor
    func testShort() async throws {
        let walk = try Walk(self)
        let server = try await walk.enterReading()
        try await walk.openRoom("demo-quiet", "quiet-corner")
        let mark = try await walk.needRest()
        try walk.expectAtBottom("m:demo-quiet-h005")
        let free = try XCTUnwrap(try walk.frame.free)
        XCTAssertGreaterThan(
            try XCTUnwrap(try walk.frame.line("top")).top, free.lowerBound + 20, "the messages fill the list")
        try await walk.loseServer(server)
        try await walk.needCountdown(atLeast: 6)
        try await walk.needRest()
        XCTAssertGreaterThan(
            try XCTUnwrap(try walk.frame.free).lowerBound, free.lowerBound + 10, "the strip covers nothing")
        walk.expectStill(try walk.seen(since: mark), after: "the strip came")
        try walk.expectAtBottom("m:demo-quiet-h005")
        try await walk.shoot("short-01-strip", still: false)
        // It was read before.
        try await walk.expectOnlyRead(server, [])
    }

    /// In the middle of the history: the home screen and back, a turn and back.
    @MainActor
    func testBackground() async throws {
        let (walk, server) = try await Walk.inLongRoom(self)
        try await walk.bring(Walk.message(380), to: 60...300)
        var mark = try await walk.needRest()
        let process = walk.process
        try await walk.leaveApp(server)
        _ = try await walk.mock.message(server, in: Self.long, from: "leo", "While you were away")
        walk.app.activate()
        try await walk.needSockets(server, live: 1)
        // What the server tells now comes after what came meanwhile.
        try await walk.needTyping(server, in: Self.long, "leo")
        XCTAssertEqual(walk.process, process, "the app started anew")
        walk.expectStill(try walk.seen(since: mark), after: "the home screen")
        try await walk.shoot("background-01-back")

        mark = try await walk.needRest()
        // The uppermost one that begins on screen: only for one line there is room enough on a turned phone.
        let row = try XCTUnwrap(try walk.frame.uppermost).id
        for orientation in [UIDeviceOrientation.landscapeLeft, .portrait] {
            try await walk.turn(to: orientation)
            try await walk.needRest()
            let frame = try walk.frame
            let (line, free) = (try XCTUnwrap(frame.line(row)), try XCTUnwrap(frame.free))
            XCTAssertTrue(free.contains(line.top + 1), "the message is not in its place after a turn")
        }
        let away = try walk.seen(since: mark).first { $0.line(row) == nil }
        XCTAssertNil(away, "the message left the screen on the way")
        // Only now: the audit goes through the sizes of the text, which is not a part of a turn.
        try await walk.turn(to: .landscapeLeft)
        try await walk.shoot("background-02-turned")
        try await walk.turn(to: .portrait)
        // The first unread message is far above.
        try await walk.expectOnlyRead(server, [])
    }

    /// A page of nothing but messages that were deleted while it was loading shows nothing: the next one comes in its
    /// place without a touch, and nothing moves.
    @MainActor
    func testEmptyPage() async throws {
        let (walk, server) = try await Walk.inLongRoom(self)
        try await walk.mock.answer(server, on: .history, how: .hold)
        let asked = try await walk.mock.requests(server).filter { $0.hasSuffix("rooms.history") }.count
        try await walk.reachTop()
        try await walk.needHistory(server, more: asked)
        for number in 301...350 {
            try await walk.mock.delete(server, String(Walk.message(number).dropFirst(2)), in: Self.long)
        }
        // What the server tells comes in its order: after this the deletions are known.
        try await walk.needTyping(server, in: Self.long, "leo")
        let mark = try await walk.needRest()
        let old = Walk.message(351)
        let before = try walk.frame
        try await walk.mock.answer(server, on: .history, how: .ok)
        try await walk.need("nothing comes in place of the empty page") {
            (try? walk.frame.line(Walk.message(300))) != nil
        }
        try await walk.needRest()
        let moving = Set((before.lines ?? []).map(\.id).filter { !$0.hasPrefix("m:") })
        walk.expectStill(try walk.seen(since: mark), after: "an empty page", bottoms: [old], changed: moving)
        try await walk.shoot("empty-page")
        // The first unread message is far above.
        try await walk.expectOnlyRead(server, [])
    }

    override func tearDown() { Walk.end() }
}
