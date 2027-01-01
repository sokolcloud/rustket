import XCTest

/// The steps around the changes of a message: its menu, the sheets over the room, the ring, the sentence of a change that
/// failed. The rooms and the messages are the mock's invented ones: a failure names them by id and holds no word of them.
extension Walk {
    /// A room of the mock's scenes `changes` and `threads`.
    struct Place {
        let rid: String
        let name: String

        /// "demo-owner-leo" for `leo`.
        func id(_ word: String) -> String { "\(rid)-\(word)" }
        func line(_ word: String) -> String { "m:\(rid)-\(word)" }

        /// She may do everything there, to everybody's messages.
        static let workshop = Place(rid: "demo-owner", name: "workshop")
        static let kitchen = Place(rid: "demo-member", name: "kitchen")
        static let cellar = Place(rid: "demo-late", name: "cellar")
        static let bulletin = Place(rid: "demo-ro-react", name: "bulletin")
        static let rules = Place(rid: "demo-ro", name: "house-rules")
        static let leo = Place(rid: "demo-dm-leo", name: "Leo Fischer")
        static let long = Place(rid: "demo-long", name: "release-planning")
        static let blocks = Place(rid: "demo-blocks", name: "formatting")
        /// Of `threads`: with a thread of every kind.
        static let roadmap = Place(rid: "demo-threads", name: "roadmap")

        // Of the scene `people`: she owns the first.
        static let desk = Place(rid: "demo-people", name: "front-desk")
        static let crew = Place(rid: "demo-crew", name: "Crew")
        static let priya = Place(rid: "demo-dm-priya", name: "Priya Raman")
    }

    /// In a room of a new server, at its lower end. The app draws its animations: the frames are those that a person sees.
    static func inTalk(
        _ test: XCTestCase, _ place: Place, scene: String = "changes", state: String? = nil
    ) async throws -> (Walk, Mock.Server) {
        let walk = try Walk(test)
        walk.isAnimated = true
        let server = try await walk.enterReading(scene, state: state)
        try await walk.enter(place)
        return (walk, server)
    }

    func enter(_ place: Place) async throws {
        try await openRoom(place.rid, place.name)
        try await needPageRest()
    }

    /// A finger on a place of the window, whatever is there.
    func tapWindow(at point: CGPoint) {
        app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
            .withOffset(CGVector(dx: point.x, dy: point.y)).tap()
    }

    // The menu

    /// The system's menu in one snapshot.
    struct Menu {
        fileprivate(set) var choices: [Choice] = []
        /// The quick reactions: whether each is the person's own.
        fileprivate(set) var quick: [Bool] = []
        /// "Add reaction" behind them.
        fileprivate(set) var hasPicker = false
        /// Entries that share one file of several, by its name.
        fileprivate(set) var named = 0
        /// Entries that no text of the app has.
        fileprivate(set) var others = 0

        var isOpen: Bool { !choices.isEmpty || !quick.isEmpty || named + others > 0 }
    }

    func menu() throws -> Menu {
        var menu = Menu()
        let choices = try Dictionary(uniqueKeysWithValues: Choice.allCases.map { (try words($0.rawValue), $0) })
        let picker = try words("room_timeline.act_react")
        let share = try beginning("mobile.files.share_named")
        let (react, given) = (
            try beginning("mobile.room.quick_reaction"), try beginning("mobile.room.quick_reaction_given")
        )
        for label in Shown(try app.snapshot()).menu.map(\.label) {
            if let choice = choices[label] {
                menu.choices.append(choice)
            } else if label == picker {
                menu.hasPicker = true
            } else if label.hasPrefix(given) {
                menu.quick.append(true)
            } else if label.hasPrefix(react) {
                menu.quick.append(false)
            } else if label.hasPrefix(share) {
                menu.named += 1
            } else {
                menu.others += 1
            }
        }
        return menu
    }

    /// The open menu offers exactly these, and the reactions where one may react.
    func expectMenu(
        _ choices: [Choice], reacts: Bool, given: Int = 0, _ what: String, file: StaticString = #filePath,
        line: UInt = #line
    ) async throws {
        let menu = isLargest ? try await menuToItsEnd() : try menu()
        XCTAssertEqual(menu.choices, choices, "\(what): the entries", file: file, line: line)
        XCTAssertEqual(menu.quick.count, reacts ? 6 : 0, "\(what): the quick reactions", file: file, line: line)
        XCTAssertEqual(menu.quick.count { $0 }, given, "\(what): one's own among them", file: file, line: line)
        XCTAssertEqual(menu.hasPicker, reacts, "\(what): \"Add reaction\"", file: file, line: line)
        XCTAssertEqual(menu.named, 0, "\(what): one of several files", file: file, line: line)
        XCTAssertEqual(menu.others, 0, "\(what): entries without a text of the app", file: file, line: line)
    }

    /// At a large text the menu is higher than its place: a finger draws it up, by half of that place or by `part` of it
    /// (down below zero). `false`: that was its end. On iOS 26 the menu can roll on after a quick finger, however long that
    /// waits at the end.
    private func drawMenuUp(_ part: CGFloat = 0.5, speed: CGFloat = 500) async throws -> Bool {
        let before = Shown(try app.snapshot())
        let all = before.menuPlace.intersection(window)
        let origin = app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
        let half = all.height * part / 2
        // A finger is lost now and then: the end of the menu is where a second one does not move it either.
        for round in 1...2 {
            origin.withOffset(CGVector(dx: all.midX, dy: all.midY + half)).press(
                forDuration: 0.05, thenDragTo: origin.withOffset(CGVector(dx: all.midX, dy: all.midY - half)),
                withVelocity: XCUIGestureVelocity(speed), thenHoldForDuration: 0.2)
            try await Task.sleep(nanoseconds: 500_000_000)
            guard Shown(try app.snapshot()).menu != before.menu else { continue }
            if round > 1 { try note("menu", "lost touch", "drawn again") }
            return true
        }
        return false
    }

    /// From its first to its last entry. The tree has only those that are near the screen.
    func menuToItsEnd() async throws -> Menu {
        var all = try menu()
        while try await drawMenuUp() {
            let now = try menu()
            all.choices += now.choices.filter { !all.choices.contains($0) }
            all.others = max(all.others, now.others)
        }
        return all
    }

    func reachEntry(_ choice: Choice) async throws {
        let entry = try entry(choice)
        // Each time that the menu went past the entry the finger goes less far, and slower.
        var (last, share): (CGFloat, CGFloat) = (0, 1)
        for _ in 0..<20 {
            let place = Shown(try app.snapshot()).menuPlace
            if entry.exists, place.contains(entry.frame) { return }
            // An entry that a finger drew too far, over the edge of a low place, comes back.
            let way = entry.exists ? (entry.frame.midY - place.midY) / max(place.height, 1) : 0.5
            if way * last < 0 { share /= 2 }
            last = way
            let part = max(0.15, min(abs(way) * share, 0.5)) * (way < 0 ? -1 : 1)
            guard try await drawMenuUp(part, speed: 500 * share) else { break }
        }
        throw Stuck(what: "\(choice.rawValue) cannot be reached in the menu")
    }

    func change(_ line: String, _ choice: Choice) async throws {
        try await openMenu(line)
        try await choose(choice)
    }

    /// A quick reaction of the open menu.
    func choose(quick emoji: String, given: Bool = false) async throws {
        let key = given ? "mobile.room.quick_reaction_given" : "mobile.room.quick_reaction"
        try await touch(app.buttons[try words(key, ["emoji": emoji])].firstMatch, "a quick reaction")
        try await needMenuGone()
    }

    // The sheets

    enum Sheet: String {
        case menu = "sheet.menu"
        case picker = "sheet.picker"
        case who = "sheet.reacted"
    }

    func needSheet(_ sheet: Sheet) async throws {
        try await need(element(sheet.rawValue), sheet.rawValue)
        try await restingFrame(of: button("sheet.close"), "sheet.close")
    }

    func needNoSheet() async throws {
        try await need("a sheet stays") { !button("sheet.close").exists }
        try await needPageRest()
    }

    func closeSheet() async throws {
        try await touch(button("sheet.close"), "sheet.close")
        try await needNoSheet()
    }

    /// By the menu's last small button.
    func openPicker(_ line: String) async throws {
        try await openMenu(line)
        try await touch(app.buttons[try words("room_timeline.act_react")].firstMatch, "\"Add reaction\"")
        try await needSheet(.picker)
    }

    func openWho(_ line: String) async throws {
        try await change(line, .reactions)
        try await needSheet(.who)
    }

    // The reactions

    private static func bare(_ words: String) -> String {
        String(String.UnicodeScalarView(words.unicodeScalars.filter { $0 != "\u{FE0F}" }))
    }

    /// The button of a reaction in its row, by what it shows.
    func chip(_ id: String, _ emoji: String) -> XCUIElement {
        app.buttons.matching(
            // The app adds a selector to some, which makes another character of it.
            NSPredicate(
                format: "identifier BEGINSWITH %@ AND (label CONTAINS %@ OR label CONTAINS %@)",
                "row.\(id).reaction.", emoji, "\(emoji)\u{FE0F}")
        ).firstMatch
    }

    /// The row says that so many have reacted so, with the person or without; 0: nobody.
    func needReaction(_ id: String, _ emoji: String, _ count: Int, mine: Bool = false) async throws {
        let values = ["emoji": emoji, "count": "\(count)"]
        let (any, own) = (try words("mobile.room.reaction", values), try words("mobile.room.reaction_mine", values))
        try await need("\(id) does not say \(count) of a reaction, \(mine ? "with" : "without") one's own") {
            let row = element("row.\(id)")
            guard row.exists else { return false }
            let label = Self.bare(row.label)
            if count == 0 { return !label.contains(Self.bare(emoji)) }
            return label.contains(Self.bare(mine ? own : any)) && (mine || !label.contains(Self.bare(own)))
        }
    }

    // A change under way

    /// The ring at the row, and the word for it.
    func needRing(at id: String) async throws {
        try await need("no ring at \(id)") { hasRing(at: id) }
    }

    func hasRing(at id: String) -> Bool {
        guard let busy = try? words("mobile.details.busy") else { return false }
        return element("row.\(id).busy").exists && element("row.\(id)").value as? String == busy
    }

    func needNoRing(at id: String) async throws {
        try await need("the ring stays at \(id)") {
            !element("row.\(id).busy").exists && (element("row.\(id)").value as? String ?? "").isEmpty
        }
    }

    // How a change ended

    /// What is said of a change that failed. `why`: a key.
    func failure(_ choice: Choice, _ why: String) throws -> String {
        try words("mobile.report.failed_why", ["failed": words(choice.rawValue), "why": words(why)])
    }

    /// `room`: it is not on screen, and stands before the sentence. `asked`: before the deed that brings it.
    func needSentence(
        _ sentence: String, room: String? = nil, _ what: String, since asked: Date? = nil
    ) async throws {
        let whole = try room.map { try words("mobile.notice.in_room", ["room": $0, "text": sentence]) } ?? sentence
        if try await needMessage("\(what): no message", since: asked) == whole { return }
        try await need("\(what): another sentence than \"\(whole)\"", timeout: 0) { false }
    }

    /// Nothing is said: what was asked for has ended before.
    func expectNoSentence(_ what: String, file: StaticString = #filePath, line: UInt = #line) async throws {
        if try await wait(2, { element("message.text").exists }) {
            XCTFail("\(what): a message", file: file, line: line)
        }
    }

    /// The server was asked for exactly these changes, in this order: each once for each tap. `done`: it changed
    /// something.
    func expectChanges(
        _ server: Mock.Server, _ expected: [Asked], file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        let end = Date().addingTimeInterval(20)
        while try await mock.changes(server).count < expected.count, Date() < end {
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        // One too many would come on the heels of what the walk did last.
        try await Task.sleep(nanoseconds: 1_000_000_000)
        let asked = try await mock.changes(server).map { Asked($0) }
        XCTAssertEqual(asked, expected, "what the server was asked to change", file: file, line: line)
    }

    struct Asked: Equatable, CustomStringConvertible {
        let what: Mock.Change.What
        let id: String
        let on: Bool?
        /// Of an edit's text: how long it is, and its digest.
        let text: String?
        let done: Bool

        /// `text`: of an edit.
        init(_ what: Mock.Change.What, _ id: String, on: Bool? = nil, text: String? = nil, done: Bool = true) {
            (self.what, self.id, self.on, self.done) = (what, id, on, done)
            self.text = text.map { Self.print($0.utf16.count, Mock.digest($0)) }
        }

        fileprivate init(_ came: Mock.Change) {
            (what, id, done) = (came.what, came.id ?? "no id", came.done)
            on = came.what == .react ? came.on : nil
            text = came.what == .update ? Self.print(came.length ?? -1, came.digest ?? "no digest") : nil
        }

        private static func print(_ length: Int, _ digest: String) -> String { "\(length) units, \(digest)" }

        var description: String {
            "\(what.rawValue)\(on.map { $0 ? " on" : " off" } ?? "") \(id)\(text.map { ", \($0)" } ?? "")"
                + (done ? "" : ", not done")
        }
    }

    // The question

    /// The question before a message is deleted.
    func askToDelete(_ line: String) async throws {
        try await change(line, .delete)
        try await needAlert("room_timeline.delete_title")
    }

    func confirmDelete() async throws { try await agree(to: "room_timeline.delete_confirm") }

    /// The yes of a question, by the key of its words. It works once the question was in sight for a while.
    func agree(to key: String) async throws {
        try await needYes(key).tap()
        try await needNoAlert()
    }

    @discardableResult
    func needYes(_ key: String) async throws -> XCUIElement {
        let yes = app.alerts.buttons[try words(key)].firstMatch
        try await need("the yes stays off") { yes.exists && yes.isEnabled }
        return yes
    }
}
