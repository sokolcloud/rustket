import XCTest

/// The steps through a thread and the list of a room's threads. Threads and messages are the mock's invented ones: a
/// failure names them by id and holds no word of them.
extension Walk {
    /// A thread of the mock's room `roadmap`, by the word of its first message.
    struct Thread {
        let word: String
        /// What the bar says: the first message, or that it was removed.
        let title: String
        let replies: Int

        var id: String { Place.roadmap.id(word) }
        var line: String { Place.roadmap.line(word) }

        /// "demo-threads-one-r1" for 1.
        func reply(_ number: Int) -> String {
            "\(id)-r" + (word == "long" ? String(format: "%03d", number) : "\(number)")
        }

        static let far = Thread(word: "far", title: "Where did the old lanterns go?", replies: 2)
        static let long = Thread(word: "long", title: "Which shelf goes where?", replies: 120)
        static let one = Thread(word: "one", title: "Is the paint dry?", replies: 1)
        /// No reply yet.
        static let alone = Thread(word: "alone", title: "The ladder is back in the shed.", replies: 0)
        static let shown = Thread(word: "shown", title: "When do we open?", replies: 2)
        /// Unread, with a mention.
        static let mention = Thread(word: "mention", title: "The store room is locked.", replies: 1)
        /// The person's own, unread.
        static let own = Thread(word: "own", title: "I bring cake at three.", replies: 1)
        static let followed = Thread(word: "followed", title: "The plan hangs in the hall.", replies: 1)

        /// Of the list in its order, from the newest reply down.
        static let all =
            ["far", "followed", "own", "mention", "shown", "removed", "one", "long"]
            + (1...30).reversed().map { "t" + String(format: "%02d", $0) }
        static let following = all.filter { word in
            ["followed", "own", "mention", "long"].contains(word)
                || word.hasPrefix("t") && Int(word.dropFirst())?.isMultiple(of: 3) == true
        }
        static let unread = ["own", "mention"]
    }

    /// In the room with the threads, on a new server.
    static func inThreads(_ test: XCTestCase, state: String? = nil) async throws -> (Walk, Mock.Server) {
        try await inTalk(test, .roadmap, scene: "threads", state: state)
    }

    // A thread

    private var threadBar: XCUIElement { element("thread.bar") }

    /// The page of the thread, with so many replies, at rest.
    func needThread(_ thread: Thread, replies: Int? = nil) async throws {
        let count = try words("room_panel.thread_replies", count: replies ?? thread.replies)
        try await need("no page of \(thread.id) with \(replies ?? thread.replies) replies") {
            !element("room.title").exists && !element("threads.list").exists && threadBar.exists
                && threadBar.label == thread.title && threadBar.value as? String == count
        }
        try await needThreadRest()
    }

    /// The walk through notifications keeps no log of frames: there the page is only on screen.
    private func needThreadRest() async throws { if frames != nil { try await needPageRest() } }

    enum Way: String {
        /// Under a message, how many replies it has.
        case replies = "thread"
        /// Over a reply that the room shows.
        case inThread
    }

    /// The messages of today in `roadmap`, oldest first.
    private static let order = [
        "long", "one", "alone", "removed", "shown", "shown-r2", "mention", "own", "followed", "last",
    ].map(Place.roadmap.line)

    /// All of the line is seen, wherever. One that is not of the scene has come at the end.
    func reachWhole(_ line: String) async throws {
        try await reach(line, aim: { try self.middle(of: line) }, until: { try self.frame.showsWhole(line) })
    }

    /// At the largest text a line is higher than its place: so many points of it.
    func reachPart(_ line: String, least: CGFloat) async throws {
        let isThere = {
            let now = try self.frame
            guard let free = now.free, let shown = now.line(line) else { return false }
            return min(free.upperBound, shown.bottom) - max(free.lowerBound, shown.top) >= least
        }
        try await reach(line, aim: { try self.middle(of: line) }, until: isThere)
    }

    private func middle(of line: String) throws -> CGFloat? {
        try frame.line(line).map { ($0.top + $0.bottom) / 2 }
    }

    /// `aim`: the height at which that stands which is to be seen, nil while it is not built.
    private func reach(
        _ line: String, aim: () throws -> CGFloat?, until isThere: () throws -> Bool
    ) async throws {
        // A page that has just come tells of its list a moment later.
        try await need("no list with \(line)") { (try? frame) != nil }
        let first = try frame.lines?.lazy.compactMap { Self.order.firstIndex(of: $0.id) }.first
        let isOlder = Self.order.firstIndex(of: line).map { $0 < first ?? .max } ?? false
        for older in [isOlder, !isOlder] {
            for _ in 0..<30 {
                if try isThere() { return }
                let (before, free) = (try frame.lines, free)
                if let place = try aim() {
                    // It is near: slowly, for a flick goes past it.
                    let way = free.midY - place
                    let distance = min(max(abs(way), 30), free.height * 0.5)
                    drag(by: way < 0 ? -distance : distance, in: free, velocity: .slow)
                } else {
                    drag(by: free.height * (older ? 0.5 : -0.5), in: free)
                }
                try await needRest()
                if try frame.lines == before { break }
            }
        }
        throw Stuck(what: "\(line) cannot be reached")
    }

    /// The line of a message that leads to its thread, brought to where a finger finds it.
    func way(_ message: String, _ way: Way) async throws -> XCUIElement {
        let line = button("row.\(message).\(way.rawValue)")
        let isThere = { line.exists && self.free.insetBy(dx: 0, dy: -1).contains(line.frame) }
        try await reach("m:\(message)", aim: { line.exists ? line.frame.midY : nil }, until: isThere)
        return line
    }

    func enter(_ thread: Thread) async throws {
        try await touch(try await way(thread.id, .replies), "row.\(thread.id).thread")
        try await needThread(thread)
    }

    /// By the button in the bar, to the room.
    func leaveThread(to place: Place = .roadmap) async throws {
        try await tapBack()
        try await need("no way back to the room") {
            element("room.title").exists && element("room.title").label == place.name && !threadBar.exists
                && !element("threads.list").exists
        }
        try await needThreadRest()
    }

    private func tapBack() async throws {
        let back = app.navigationBars.buttons.firstMatch
        try await need(back, "way back")
        try await touch(back, "way back")
    }

    /// The lines of the list stand where they stood, by 1 point; not `except` these.
    func expectSamePlace(
        _ before: FrameLog.Frame, except: Set<String> = [], _ what: String, file: StaticString = #filePath,
        line: UInt = #line
    ) throws {
        let now = try frame
        for old in before.lines ?? [] where before.showsWhole(old.id) && !except.contains(old.id) {
            guard let new = now.line(old.id) else {
                XCTFail("\(what): \(old.id) is not on screen any more", file: file, line: line)
                continue
            }
            XCTAssertEqual(new.top, old.top, accuracy: 1, "\(what): the place of \(old.id)", file: file, line: line)
        }
    }

    // The box

    var also: XCUIElement { element("composer.also") }

    func needAlso(_ on: Bool, _ what: String) async throws {
        try await need("\(what): the box is not \(on ? "on" : "off")") {
            also.exists && also.value as? String == (on ? "1" : "0")
        }
    }

    /// The box changes with one tap.
    func setAlso(_ on: Bool) async throws {
        try await needAlso(!on, "before the tap")
        // It rests for 0.8 seconds after it came.
        try await Task.sleep(nanoseconds: 1_000_000_000)
        try await touch(also, "composer.also")
        try await needAlso(on, "after the tap")
    }

    // What the server has

    struct Sent: Equatable, CustomStringConvertible {
        let text: Int
        let thread: String?
        let shown: Bool
        let stored: Bool

        var description: String {
            "text \(text) to \(thread ?? "the room")\(shown ? " and the room" : "")\(stored ? "" : ", not stored")"
        }
    }

    /// Exactly these messages came in, in this order; `texts`: what they say, by number from 1.
    func expectSent(
        _ server: Mock.Server, _ texts: [String], _ expected: [Sent], file: StaticString = #filePath,
        line: UInt = #line
    ) async throws {
        let end = Date().addingTimeInterval(20)
        while try await mock.sent(server).count < expected.count, Date() < end {
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        // One too many would come on the heels of what the walk did last.
        try await Task.sleep(nanoseconds: 1_000_000_000)
        let sent = try await mock.sent(server).map { one in
            Sent(
                text: (texts.firstIndex(of: one.text) ?? -1) + 1, thread: one.tmid, shown: one.tshow == true,
                stored: one.stored)
        }
        XCTAssertEqual(sent, expected, "what was sent", file: file, line: line)
    }

    /// What was marked as read, in this order: threads by their id, rooms by theirs.
    func expectReads(
        _ server: Mock.Server, _ expected: [String], _ what: String, file: StaticString = #filePath,
        line: UInt = #line
    ) async throws {
        let end = Date().addingTimeInterval(20)
        while try await mock.reads(server).count < expected.count, Date() < end {
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        // One too many, for example of the room under the thread, may take the app's three seconds.
        try await Task.sleep(nanoseconds: 4_000_000_000)
        let reads = try await mock.reads(server)
        XCTAssertEqual(reads.map { $0.tmid ?? $0.rid }, expected, "\(what): marked as read", file: file, line: line)
        XCTAssertFalse(reads.contains(where: \.readThreads), "\(what): all threads", file: file, line: line)
    }

    // The bell

    var bell: XCUIElement { button("thread.bell") }

    /// What the bell says, and that it takes a tap.
    func needBell(following: Bool) async throws {
        let value = try words(following ? "room_panel.thread_following" : "room_panel.thread_not_following")
        try await need("the bell does not say \(following ? "" : "not ")followed") {
            bell.exists && bell.value as? String == value && bell.isEnabled
        }
    }

    // The list

    /// The list in one snapshot.
    @MainActor
    struct ThreadList: Equatable {
        struct Row: Equatable {
            let word: String
            let label: String
            let value: String
            let frame: CGRect
        }

        /// From top to bottom, those that are built.
        var rows: [Row] = []
        /// Of these which are there, by the ends of their identifiers.
        var parts: [String] = []

        var words: [String] { rows.map(\.word) }

        fileprivate init(_ element: any XCUIElementSnapshot) {
            add(element)
            rows.sort { $0.frame.minY < $1.frame.minY }
        }

        private mutating func add(_ element: any XCUIElementSnapshot) {
            let id = element.identifier
            let start = "threads.row.\(Place.roadmap.rid)-"
            if id.hasPrefix(start), !id.hasSuffix(".bell") {
                let word = String(id.dropFirst(start.count))
                if !rows.contains(where: { $0.word == word }) {
                    let value = element.value as? String ?? ""
                    rows.append(Row(word: word, label: element.label, value: value, frame: element.frame))
                }
            } else if id.hasPrefix("threads.") {
                parts.append(id)
            }
            for child in element.children { add(child) }
        }
    }

    var threadList: ThreadList {
        get throws { ThreadList(try app.snapshot()) }
    }

    /// The button in the room's bar opens it.
    func openThreads() async throws {
        try await touch(button("room.threads"), "room.threads")
        try await needThreadList()
    }

    func needThreadList() async throws {
        try await need("no list of the threads") {
            element("threads.list").exists && !element("room.title").exists && !threadBar.exists
        }
        try await needStillList()
    }

    /// The thread in which this text waits stands first, by the filter "Unread", which the list begins with here, and
    /// by "All", on which it is left.
    func needWaiting(_ thread: Thread, _ text: String, _ picture: String) async throws {
        try await needFilter("unread")
        try await needThreads([thread.word] + Thread.unread, alone: true, "\(picture), unread")
        let label = try threadList.rows.first?.label ?? ""
        XCTAssertTrue(label.contains(try words("mobile.thread.unsent", ["text": text])), "\(picture): the row's words")
        try await shoot(picture, audited: true)
        try await choose(filter: "all")
        let rest = Thread.all.filter { $0 != thread.word }
        try await needThreads([thread.word] + rest.prefix(2), "\(picture), all")
    }

    /// The list begins with these rows, or has these alone, and nothing is on its way.
    func needThreads(_ words: [String], alone: Bool = false, _ what: String) async throws {
        try await need("\(what): other threads than these") {
            guard let list = try? threadList, !list.parts.contains("threads.loading") else { return false }
            return alone ? list.words == words : Array(list.words.prefix(words.count)) == words
        }
    }

    func needFilter(_ name: String) async throws {
        try await need("the filter is not \(name)") {
            ["all", "following", "unread"].allSatisfy {
                let filter = button("threads.filter.\($0)")
                return filter.exists && filter.isSelected == ($0 == name)
            }
        }
    }

    func choose(filter: String) async throws {
        try await touch(button("threads.filter.\(filter)"), "threads.filter.\(filter)")
        try await needFilter(filter)
    }

    /// Until the list stands still.
    @discardableResult
    func needStillList() async throws -> ThreadList {
        var (last, since) = (try threadList, Date())
        try await need("the list does not come to rest") {
            guard let now = try? threadList else { return false }
            if now != last { (last, since) = (now, Date()) }
            return Date().timeIntervalSince(since) > 0.6
        }
        return last
    }

    /// By most of what is seen; false at an end of the list. A drag that moves nothing is made again, once.
    func dragThreads(down: Bool) async throws -> Bool {
        let before = try await needStillList()
        for isAgain in [false, true] {
            let free = free
            drag(by: free.height * (down ? -0.6 : 0.6), in: free)
            if try await needStillList() == before { continue }
            if isAgain { try note("threads.list", "lost drag", "the list has moved only with the second one") }
            return true
        }
        return false
    }

    /// Drags until the row is wholly seen, or at the largest text, where it is higher than its place, a good part of
    /// it.
    func reachThread(_ word: String) async throws {
        let first = try await needStillList().rows.lazy.compactMap { Thread.all.firstIndex(of: $0.word) }.first
        var (isBelow, ends) = (Thread.all.firstIndex(of: word) ?? .max > first ?? 0, 0)
        for _ in 0..<40 {
            let free = free
            let rows = try await needStillList().rows
            // On a turned phone a query for the row alone finds none at times, and the list's snapshot has it.
            if let all = rows.first(where: { $0.word == word })?.frame {
                let seen = all.intersection(free)
                if seen.height >= all.height - 1 || isLargest && seen.height >= min(150, free.height / 2) { return }
                // It is built, so it is near: slowly, for a flick goes past it.
                let way = max(min(free.midY - all.midY, free.height * 0.6), free.height * -0.6)
                drag(by: abs(way) < 30 ? (way < 0 ? -30 : 30) : way, in: free, velocity: .slow)
            } else {
                // One in which a text waits stands before the others, out of their order.
                if try await dragThreads(down: isBelow) { continue }
                ends += 1
                guard ends < 2 else { break }
                isBelow.toggle()
            }
        }
        throw Stuck(what: "\(word) cannot be reached in the list")
    }

    private func row(of word: String) throws -> ThreadList.Row? { try threadList.rows.first { $0.word == word } }

    /// A tap on the row, away from its bell.
    func tapThread(_ word: String) async throws {
        try await need("no threads.row.\(word)") { (try? row(of: word)) != nil }
        let before = fingers.count
        for _ in 1...3 {
            guard let seen = try row(of: word)?.frame.intersection(free) else { break }
            tapWindow(at: CGPoint(x: seen.minX + seen.width * 0.4, y: seen.midY))
            if try await wait(10, { fingers.count > before }) { return }
            try note("threads.row.\(word)", "lost tap", "no finger came down in the app")
        }
        try await need("no tap on a row comes to the app", timeout: 0) { false }
    }

    func bell(of word: String) -> XCUIElement { button("threads.row.\(Place.roadmap.id(word)).bell") }

    /// Back at the list from a thread that was opened there.
    func backToThreads() async throws {
        try await tapBack()
        try await needThreadList()
    }

    var searchOfThreads: XCUIElement { app.textFields["threads.search"].firstMatch }

    /// Puts the words into the field, which has the keyboard then.
    func searchThreads(_ words: String) async throws {
        let field = searchOfThreads
        try await need(field, "threads.search")
        if keyboard == nil { try await openKeyboard(field, "threads.search") }
        typedInto = "threads.search"
        field.typeText(words)
        try await need("the field does not hold what was typed", timeout: 10) { field.value as? String == words }
    }

    func clearSearchOfThreads() async throws {
        try await touch(button("threads.search.clear"), "threads.search.clear")
        try await need("the field is not empty") {
            !button("threads.search.clear").exists
        }
    }

    /// Of every picture with the list in it: each row is high enough and has words, and none lies over another.
    func checkThreads(_ name: String, file: StaticString, line: UInt) throws {
        let list = try threadList
        for row in list.rows {
            XCTAssertGreaterThanOrEqual(
                row.frame.height, 59.5, "\(name): the height of \(row.word)", file: file, line: line)
            XCTAssertFalse(row.label.isEmpty, "\(name): \(row.word) has no words", file: file, line: line)
        }
        for (one, next) in zip(list.rows, list.rows.dropFirst()) {
            XCTAssertGreaterThanOrEqual(
                next.frame.minY, one.frame.maxY - 1, "\(name): \(next.word) lies over \(one.word)", file: file,
                line: line)
        }
        let window = window.insetBy(dx: -1, dy: 0)
        for row in list.rows where row.frame.minX < window.minX || row.frame.maxX > window.maxX {
            XCTFail("\(name): \(row.word) is wider than the window", file: file, line: line)
        }
    }
}
