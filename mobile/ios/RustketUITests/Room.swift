import XCTest

/// The steps of the walks through a room. The rooms are the mock's invented ones: a failure may name their
/// messages by id, but holds no link and no address.
extension Walk {
    // Getting there

    /// At the lower end of the room with 400 messages.
    static func inLongRoom(_ test: XCTestCase) async throws -> (Walk, Mock.Server) {
        let walk = try Walk(test)
        let server = try await walk.enterReading()
        try await walk.openRoom("demo-long", "release-planning")
        try await walk.needRest()
        try walk.expectAtBottom(message(400))
        return (walk, server)
    }

    /// The rooms of the scene, live, on a new server; every room that is opened then is recorded.
    func enterReading(_ scene: String = "reading", state: String? = nil) async throws -> Mock.Server {
        recordFrames()
        let server = try await enterRooms(scene, state: state ?? Self.freshState())
        try await needLiveRooms()
        return server
    }

    /// From the rooms; its messages or what stands in their place are there.
    func openRoom(_ rid: String, _ name: String) async throws {
        entered = Date()
        try await tapRow("room.\(rid)")
        try await needPlace(name)
        try await need("neither messages nor a sentence in the room") {
            (try? frame.messages.isEmpty) == false || element("timeline.state").exists
                || button("timeline.retry").exists
        }
        // At the largest text the reason is the list's last line.
        if !isLargest { try await needComposer() }
    }

    /// The field, or why there is none.
    func needComposer() async throws {
        try await need("neither a field nor why there is none") {
            element("composer.field").exists || element("room.bottom").exists
        }
    }

    // What shows

    var timeline: TimelineShown {
        get throws { TimelineShown(try app.snapshot(), free: frames?.last?.free) }
    }

    var isLargest: Bool { pass.contains("-largest-") || textSize == Self.largest }
    static let largest = "UICTContentSizeCategoryAccessibilityXXXL"

    /// The page's last line where it stands in the list, which can be scrolled, and not under it.
    var lastLine: XCUIElement? {
        let list = element("timeline").descendants(matching: .any)
        return ["room.note", "room.bottom", "timeline.state"].map { list[$0].firstMatch }.first(where: \.exists)
    }

    private var list: XCUIElement { app.collectionViews["timeline"].firstMatch }

    /// Of every picture with a room's list in it.
    /// One snapshot can fall into a change, of the strip for example: what is wrong in it is noted, and a fault is
    /// what is wrong in the next one.
    func checkTimeline(_ name: String, file: StaticString, line: UInt) async throws {
        var shown = try timeline
        if !shown.faults.isEmpty {
            for fault in shown.faults { try note(name, "in one snapshot", fault) }
            try await Task.sleep(nanoseconds: 300_000_000)
            shown = try timeline
        }
        for fault in shown.faults { XCTFail("\(name): \(fault)", file: file, line: line) }
        // At the largest text the last line can fill what is seen.
        XCTAssertTrue(
            !shown.lines.isEmpty || lastLine != nil, "\(name): a list without lines", file: file, line: line)
    }

    /// "m:demo-long-h351" of a message `number`, as the frames have it.
    static func message(_ number: Int, in rid: String = "demo-long") -> String {
        "m:\(rid)-h\(String(format: "%03d", number))"
    }

    /// The newest message is wholly seen, right above what lies over the list's lower end; at the largest text as
    /// much of it as there is room for, and the page's last line under it.
    func expectAtBottom(_ id: String, file: StaticString = #filePath, line: UInt = #line) throws {
        let frame = try frame
        XCTAssertEqual(frame.messages.last?.id, id, "the newest message", file: file, line: line)
        guard let shown = frame.line(id), let free = frame.free else { return }
        let last = frame.line("end") ?? shown
        XCTAssertEqual(
            last.bottom, free.upperBound, accuracy: 1, "\(last.id) and the lower end", file: file, line: line)
        let isHigher = last.bottom - shown.top > free.upperBound - free.lowerBound
        XCTAssertTrue(isHigher || shown.top >= free.lowerBound, "\(id) begins above", file: file, line: line)
    }

    // Moving in the list

    /// With momentum; `older`: to what lies above.
    func fling(older: Bool = true) {
        let (free, whole) = (free, list.frame)
        // A swipe begins in the middle of the list, where at the largest text the bar over unread messages can lie.
        guard !free.contains(CGPoint(x: whole.midX, y: whole.midY)) else {
            return older ? list.swipeDown(velocity: 6000) : list.swipeUp(velocity: 6000)
        }
        let origin = app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
        // Between that bar and the field for a message the way is short: a finger that is down for less than a
        // twentieth of a second moves nothing.
        let speed = min(6000, (free.height - 30) * 20)
        let ends = (upper: free.minY + 20, lower: free.maxY - 10)
        origin.withOffset(CGVector(dx: free.midX, dy: older ? ends.upper : ends.lower)).press(
            forDuration: 0,
            thenDragTo: origin.withOffset(CGVector(dx: free.midX, dy: older ? ends.lower : ends.upper)),
            withVelocity: XCUIGestureVelocity(speed), thenHoldForDuration: 0)
    }

    /// As a hand that wants to get on: 250 points in a tenth of a second.
    func flick() {
        let origin = app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
        let (x, y) = (free.midX, free.midY)
        origin.withOffset(CGVector(dx: x, dy: y - 125)).press(
            forDuration: 0, thenDragTo: origin.withOffset(CGVector(dx: x, dy: y + 125)), withVelocity: 2500,
            thenHoldForDuration: 0)
    }

    /// Without momentum, by almost a screen; `older`: to what lies above.
    func scroll(older: Bool) {
        let free = free
        drag(by: free.height * (older ? 0.7 : -0.7), in: free)
    }

    /// Drags until the line begins within `range`, measured from where the free part of the list begins, or the
    /// list ends and the line is wholly seen.
    func bring(_ id: String, to range: ClosedRange<CGFloat>, older: Bool = true) async throws {
        var last: [FrameLog.Frame.Line]?
        for _ in 0..<150 {
            try await needRest()
            let now = try frame
            defer { last = now.lines }
            guard let free = now.free, let line = now.line(id) else {
                scroll(older: older)
                continue
            }
            let place = line.top - free.lowerBound
            if range.contains(place) || now.lines == last && place >= 0 && line.bottom <= free.upperBound + 1 { return }
            let middle = (range.lowerBound + range.upperBound) / 2
            let most = (free.upperBound - free.lowerBound) * 0.7
            var distance = min(max(middle - place, -most), most)
            // Shorter ones are taps: first away from there.
            if abs(distance) < 60 {
                drag(by: distance < 0 ? 100 : -100, in: self.free)
                distance += distance < 0 ? -100 : 100
            }
            drag(by: distance, in: self.free)
        }
        throw Stuck(what: "\(id) cannot be brought to its place")
    }

    /// Until the line above the oldest message is wholly seen; without `dragging` by flings, which is quicker.
    func reachTop(dragging: Bool = false) async throws {
        for _ in 0..<150 {
            try await needRest()
            let now = try frame
            if let top = now.line("top"), let free = now.free, top.top >= free.lowerBound - 1 { return }
            if dragging || now.line("top") != nil { scroll(older: true) } else { fling() }
        }
        throw Stuck(what: "the list has no top")
    }

    /// The page above the oldest message is loading.
    func needRing() async throws {
        let loading = try words("room_timeline.loading_older")
        try await need("no ring above the oldest message") {
            element("timeline.top").descendants(matching: .any)[loading].exists
        }
    }

    /// The page above the oldest message has failed, and the line that says so is wholly seen.
    func needFailedTop() async throws {
        try await reachTop()
        try await need(button("timeline.retry"), "timeline.retry")
        // It is higher than the ring was.
        try await reachTop()
    }

    /// Taps "Retry" in the first line of the list. The button to the newest message can lie over its middle, and
    /// after a faster drag the list would take it under the bar over unread messages.
    func tapRetry() async throws {
        let (retry, newest) = (button("timeline.retry"), button("button.newest"))
        for _ in 0..<10 {
            try await needRest()
            let end = newest.exists ? min(newest.frame.minY, free.maxY) : free.maxY
            let middle = retry.frame.midY
            if middle > free.minY + 10, middle < end - 10 { return retry.tap() }
            drag(by: middle < end - 10 ? 70 : -70, in: free, velocity: 60)
        }
        throw Stuck(what: "\"Retry\" cannot be brought to where nothing covers it")
    }

    // What every frame shows

    /// While the list moves its lines go together, as far as the finger, and after it as UIKit lets a list run out.
    /// Gives how many pages came in a frame of a movement, and how many frames a finger moved it.
    @discardableResult
    func expectSmooth(
        _ seen: [FrameLog.Frame], _ what: String, file: StaticString = #filePath, line: UInt = #line
    ) throws -> (pages: Int, fingers: Int) {
        let motion = ListMotion(seen)
        let flings = motion.flings.compactMap(\.judged)
        func worst(_ part: KeyPath<ListMotion.Fling.Verdict, Double>) -> Double {
            flings.map { $0[keyPath: part] }.max() ?? 0
        }
        XCTAssertLessThanOrEqual(motion.spread, 1, "\(what): the lines do not go together", file: file, line: line)
        XCTAssertLessThanOrEqual(
            motion.offFinger, 1, "\(what): the list does not go with the finger", file: file, line: line)
        XCTAssertEqual(
            flings.count, motion.flings.count, "\(what): a fling without a calm part", file: file, line: line)
        XCTAssertLessThanOrEqual(worst(\.jump), 1, "\(what): a fling is disturbed", file: file, line: line)
        XCTAssertLessThanOrEqual(
            worst(\.flash), 1, "\(what): a frame of a fling is out of place", file: file, line: line)
        XCTAssertLessThanOrEqual(worst(\.ahead), 2, "\(what): a fling won frames", file: file, line: line)
        // On a Mac under load UIKit itself loses some frames of a fling.
        XCTAssertLessThanOrEqual(worst(\.behind), 4, "\(what): a fling lost frames", file: file, line: line)
        XCTAssertGreaterThan(motion.fingers + motion.flings.count, 0, "\(what): nothing moved", file: file, line: line)
        try note(
            "frames", what, "lines apart \(motion.spread) pt",
            "\(motion.fingers) under a finger, the worst \(motion.offFinger) pt",
            "\(flings.count) flings, the worst \(worst(\.jump)) pt, \(worst(\.flash)) pt, "
                + "\(worst(\.ahead)) frames ahead, \(worst(\.behind)) behind",
            "\(motion.pages) with a page, \(motion.flings.count(where: \.isTurned)) flings met the list's end")
        return (motion.pages, motion.fingers)
    }

    /// Each frame shows the messages of the room without one missing or twice, one right below the other, and no
    /// place is empty. Together the frames show all of `numbers`, but for what a fling `passed` between two frames: a
    /// Mac under load shows eight in a second, and the list goes further than its height from one to the next.
    func expectWhole(
        _ seen: [FrameLog.Frame], in rid: String = "demo-long", _ numbers: ClosedRange<Int>,
        file: StaticString = #filePath, line: UInt = #line
    ) {
        var all: Set<Int> = []
        for frame in seen {
            guard let lines = frame.lines, let free = frame.free else {
                return XCTFail("no list in frame \(frame.number)", file: file, line: line)
            }
            let shown = frame.messages.compactMap { TimelineShown.number($0.id) }
            all.formUnion(shown)
            let follows = zip(shown, shown.dropFirst()).allSatisfy { $1 == $0 + 1 }
            XCTAssertTrue(follows, "frame \(frame.number) shows \(shown)", file: file, line: line)
            let joins = zip(lines, lines.dropFirst()).allSatisfy { abs($1.top - $0.bottom) <= 1 }
            XCTAssertTrue(joins, "a gap between lines in frame \(frame.number)", file: file, line: line)
            guard let first = lines.first, let last = lines.last else {
                return XCTFail("an empty list in frame \(frame.number)", file: file, line: line)
            }
            let fills =
                frame.isPulled
                || (first.id == "top" || first.top <= free.lowerBound + 1) && last.bottom >= free.upperBound - 1
            XCTAssertTrue(fills, "an empty place in frame \(frame.number)", file: file, line: line)
            guard follows, joins, fills else { return }
        }
        let passed = Self.passed(in: seen)
        let missing = numbers.filter { !all.contains($0) && !passed.contains($0) }
        XCTAssertTrue(missing.isEmpty, "never seen: \(missing)", file: file, line: line)
    }

    /// The messages between two frames of a fling that are far apart in time, or that follow such a frame: a list that
    /// stood still for seconds shows only one frame later how far it is. A list that was let go only gets slower and
    /// goes no further than its speed for half a second: as many as it passes at its quickest, and one height of its
    /// own. Beyond that it jumped.
    static func passed(in seen: [FrameLog.Frame]) -> Set<Int> {
        let steps = zip(seen, seen.dropFirst()).filter { $1.movement == "fling" && $1.time > $0.time }
        let quickest =
            steps.compactMap { old, new -> CGFloat? in
                for line in old.messages {
                    if let same = new.line(line.id) { return abs(same.top - line.top) / CGFloat(new.time - old.time) }
                }
                return nil
            }.max() ?? 0
        var tall: [String: CGFloat] = [:]
        for line in seen.flatMap(\.messages) { tall[line.id] = line.bottom - line.top }
        let heights = tall.values.sorted()
        guard !heights.isEmpty else { return [] }
        let usual = heights[heights.count / 2]
        var (passed, late) = (Set<Int>(), 0.0)
        for (old, new) in steps {
            let time = new.time - old.time
            let owed = late
            late = time > 0.05 ? late + time : 0
            let before = old.messages.compactMap { TimelineShown.number($0.id) }
            let after = new.messages.compactMap { TimelineShown.number($0.id) }
            guard max(late, owed) > 0, let first = before.first, let last = after.last, last < first,
                let free = new.free
            else { continue }
            let most = quickest * CGFloat(min(max(late, owed), 0.5)) + free.upperBound - free.lowerBound
            if CGFloat(first - last - 1) * usual <= most { passed.formUnion(last...first) }
        }
        return passed
    }
}

extension Walk {
    /// The connection is back: no strip over the room.
    func needLiveRoom() async throws {
        try await need("the strip stays", timeout: 90) { !hasStrip }
    }

    /// The server was asked for more pages than `before`.
    func needHistory(_ server: Mock.Server, more before: Int) async throws {
        let end = Date().addingTimeInterval(40)
        while try await mock.requests(server).filter({ $0.hasSuffix("rooms.history") }).count <= before {
            if Date() >= end { try await need("no page was asked for", timeout: 0) { false } }
            try await Task.sleep(nanoseconds: 50_000_000)
        }
    }

    /// Until somebody is seen to type. What the server tells a connection that has not subscribed yet is lost: told
    /// again and again.
    func needTyping(_ server: Mock.Server, in rid: String, _ user: String) async throws {
        for _ in 0..<20 {
            try await mock.typing(server, in: rid, user, true)
            if try await wait(2, { element("room.typing").exists }) { return }
        }
        try await need(element("room.typing"), "room.typing")
    }

    /// What the server told before has come, and nobody is seen to type any more: the line would go by itself after 15
    /// seconds, while the audit looks at it.
    func needToldBefore(_ server: Mock.Server, in rid: String, _ user: String) async throws {
        try await needTyping(server, in: rid, user)
        try await mock.typing(server, in: rid, user, false)
        try await need("the line of who types stays") { !element("room.typing").exists }
    }
}

extension Walk {
    /// A link in the text of a message, by the end of its address, which reaches no failure.
    func link(in row: String, to end: String) throws -> XCUIElement {
        let links = element(row).links.matching(NSPredicate(format: "identifier ENDSWITH %@", end))
        guard links.count == 1 else { throw Stuck(what: "not one link of this kind in \(row)") }
        return links.firstMatch
    }

    /// A browser has asked the server for the page. Its address reaches no message.
    func needPage(_ server: Mock.Server, _ path: String, query: String = "") async throws {
        let end = Date().addingTimeInterval(60)
        while try await !mock.asked(server).contains(where: { $0.path == path && $0.query ?? "" == query }) {
            if Date() >= end { throw Stuck(what: "the browser does not ask for the address of the link") }
            try await Task.sleep(nanoseconds: 100_000_000)
        }
    }
}
