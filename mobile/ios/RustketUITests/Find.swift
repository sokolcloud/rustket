import XCTest

/// The steps of the walks through the search, the display's choices, the avatars and the links to rooms.
extension Walk {
    // The search

    var searchField: XCUIElement { app.searchFields.firstMatch }

    /// What is typed; an empty field has its prompt as its value.
    private var searched: String {
        get throws {
            let value = searchField.value as? String ?? ""
            return value == (try words("sidebar.search")) ? "" : value
        }
    }

    func openSearch() async throws {
        try await need(searchField, "search field")
        try await openKeyboard(searchField, "the search field")
        // It travels up with the keyboard. At the largest text iOS 26 leaves a little of its lower end under it.
        var (last, covered) = (CGRect.null, 0.0)
        try await need("the search field stays under the keyboard") {
            guard let keyboard else { return false }
            let field = searchField.frame
            defer { last = field }
            covered = max(0, field.maxY - keyboard.minY)
            return field == last && field.midY < keyboard.minY && covered <= field.height / 10
        }
        if covered > 0 { try note("search", "\(covered) points of the field's \(last.height) lie under the keyboard") }
    }

    /// Adds to what the open field holds.
    func search(_ text: String) async throws {
        let whole = try searched + text
        for attempt in 1...3 {
            searchField.typeText(attempt == 1 ? text : whole)
            if try await wait(5, { (try? searched) == whole }) { return }
            try note("typing", "attempt \(attempt): the search does not hold what was typed")
            if try !searched.isEmpty { try await clearSearch() }
        }
        try await need("the search does not hold what was typed", timeout: 0) { false }
    }

    /// The button in the field; the search stays open.
    func clearSearch() async throws {
        let clear = searchField.buttons.firstMatch
        try await need(clear, "button that clears the search")
        clear.tap()
        try await need("the search is not cleared") { (try? searched) == "" }
    }

    /// The round button beside the field. The system gives it no identifier: found by its place.
    func cancelSearch() async throws {
        var close: CGRect?
        try await need("no button beside the search field") {
            guard let search = (try? app.snapshot()).map({ Shown($0).search }) else { return false }
            let field = search.first { $0.type == .searchField }?.frame.maxX ?? .infinity
            close = search.first { $0.type == .button && $0.frame.minX >= field }?.frame
            return close != nil
        }
        guard let close else { return }
        app.windows.firstMatch.coordinate(withNormalizedOffset: .zero)
            .withOffset(CGVector(dx: close.midX, dy: close.midY)).tap()
        try await needNoSearch()
    }

    /// The field is there, closed and empty.
    func needNoSearch() async throws {
        try await need("the search stays open") {
            keyboard == nil && searchField.exists && (try? searched) == "" && searchField.buttons.count == 0
        }
    }

    /// The list holds these lines and no other one, from its top.
    func needLines(_ ids: [String]) async throws {
        try await need("the list has other rooms") { (try? rooms)?.lines.map(\.id) == ids }
    }

    /// The search still holds `text`, and the lines stand where they stood.
    func expectSearch(
        _ text: String, _ lines: [RoomsShown.Line], after what: String, file: StaticString = #filePath,
        line: UInt = #line
    ) async throws {
        let isBack = try await wait(20) { (try? searched) == text && (try? rooms)?.lines == lines }
        XCTAssertTrue(isBack, "another text or other rows after \(what)", file: file, line: line)
    }

    // The display

    var sheetBar: XCUIElement {
        app.navigationBars.containing(.button, identifier: "display.close").firstMatch
    }

    func openDisplay() async throws {
        if keyboard != nil { behindSheet = Shown(try app.snapshot()) }
        try await tap("rooms.display")
        try await need(button("display.close"), "display.close")
        hasSheet = true
    }

    func closeDisplay() async throws {
        button("display.close").tap()
        try await needNoDisplay()
    }

    func needNoDisplay() async throws {
        try await need("the sheet stays") { !button("display.close").exists }
        hasSheet = false
        behindSheet = nil
    }

    /// The lines of the list behind the open sheet, from the top. A snapshot leaves out what a sheet lies over,
    /// the description of the tree does not.
    var linesBehind: [String] {
        let found = app.debugDescription
            .matches(of: /\{\{[-\d.]+, ([-\d.]+)\}.*identifier: '((?:room|section)\.[^']+)'/)
        let lines: [(top: Double, id: String)] = found.map { (Double($0.1) ?? 0, String($0.2)) }
        return lines.sorted { $0.top < $1.top }.map(\.id)
    }

    /// One of several; the sheet is open.
    func choose(_ id: String, file: StaticString = #filePath, line: UInt = #line) async throws {
        let choice = button(id)
        try await reachChoice(choice, id, file: file, line: line)
        choice.tap()
        try await need("\(id) is not chosen") { choice.isSelected }
    }

    func turn(_ id: String, on: Bool, file: StaticString = #filePath, line: UInt = #line) async throws {
        let choice = app.switches[id].firstMatch
        try await reachChoice(choice, id, file: file, line: line)
        // The line is one switch, and the one that takes the tap lies in it.
        choice.switches.firstMatch.tap()
        try await need("\(id) does not turn") { choice.value as? String == (on ? "1" : "0") }
    }

    func reachChoice(
        _ choice: XCUIElement, _ id: String, file: StaticString = #filePath, line: UInt = #line
    ) async throws {
        // A line that is far below is not built.
        for _ in 0..<10 where !choice.exists {
            let free = free
            drag(by: free.height * -0.5, in: free)
        }
        try await need(choice, id)
        XCTAssertTrue(reach(choice), "\(id) cannot be reached by scrolling", file: file, line: line)
    }

    /// Every row of the sheet that is built is as high as its words at this text size.
    func expectWholeChoices(_ name: String, file: StaticString, line: UInt) {
        let size: UIContentSizeCategory = pass.hasPrefix("10") ? .accessibilityExtraExtraExtraLarge : .large
        let font = UIFont.preferredFont(
            forTextStyle: .body, compatibleWith: UITraitCollection(preferredContentSizeCategory: size))
        let ids = [
            "group-by-type", "unread-first", "newest", "oldest", "alphabetical", "server-names", "real-names",
            "usernames",
        ]
        let rows = ids.map { element("display.\($0)") }.filter(\.exists)
        XCTAssertFalse(rows.isEmpty, "\(name): the sheet has no rows", file: file, line: line)
        for row in rows {
            // The system draws the sheet at half height a little smaller; whole, the rows have 16 points beside them.
            let scale = row.frame.width / (window.width - 32)
            let words = row.staticTexts.firstMatch
            // The words of a choice are no element of their own; the row has 20 points on either side.
            let frame = words.exists ? words.frame : row.frame.insetBy(dx: 20, dy: 0)
            let needed = (row.label as NSString).boundingRect(
                with: CGSize(width: ceil(frame.width / scale) + 1, height: .greatestFiniteMagnitude),
                options: .usesLineFragmentOrigin, attributes: [.font: font], context: nil)
            XCTAssertGreaterThanOrEqual(
                frame.height / scale + 1, needed.height, "\(name): \(row.identifier) is cut", file: file, line: line)
        }
    }

    /// Every line of the list, from the top to the end.
    func wholeList() async throws -> [RoomsShown.Line] {
        var all: [RoomsShown.Line] = []
        var last: [RoomsShown.Line] = []
        for _ in 1...40 {
            let lines = try rooms.lines
            if lines == last { return all }
            last = lines
            for line in lines where !all.contains(where: { $0.id == line.id }) { all.append(line) }
            let free = free
            drag(by: free.height * -0.7, in: free)
        }
        throw Stuck(what: "the list has no end")
    }

    // The avatars

    /// Until every room that is wholly seen has the avatar that the server has for it.
    func needAvatars() async throws {
        guard let avatars, !hasSheet else { return }
        let end = Date().addingTimeInterval(60)
        var missing: [String] = []
        repeat {
            let asked = Set(try await mock.requests(avatars.server))
            let snapshot = try app.snapshot()
            let rooms = RoomsShown(snapshot)
            let lowest = free.maxY
            let letters = AvatarLetter.all(in: snapshot)
            let pixels = try Pixels(png: picture(), width: window.width)
            missing = rooms.lines.filter {
                RoomsShown.isRoom($0.id) && $0.frame.minY >= rooms.top && $0.frame.maxY <= lowest
                    && !avatars.shows($0.id, letters[$0.id], asked: asked, pixels: pixels)
            }.map(\.id)
            if missing.isEmpty { return }
            try await Task.sleep(nanoseconds: 100_000_000)
        } while Date() < end
        try await need("not the server's avatar: \(missing.joined(separator: ", "))", timeout: 0) { false }
    }

    // The links

    /// As from another app. What the link holds stands in no message.
    func openLink(to room: String, of server: Mock.Server) throws {
        try open(link: "rocketchat://room?host=\(server.address)&\(room)")
    }

    /// The page of the room named `name`.
    func needPlace(_ name: String) async throws {
        try await need("no page of the room") {
            element("room.title").exists && element("room.title").label == name
        }
    }
}

/// The letter of a room's avatar in the tree, whoever drew it.
struct AvatarLetter {
    let text: String
    let frame: CGRect

    @MainActor
    static func all(in snapshot: any XCUIElementSnapshot) -> [String: AvatarLetter] {
        var found: [String: AvatarLetter] = [:]
        func look(_ element: any XCUIElementSnapshot, in room: String?) {
            let room = RoomsShown.isRoom(element.identifier) ? element.identifier : room
            // The place of the picture, 44 points a side and 4 more with a dot: nothing else in a row is square.
            let size = element.frame.size
            if let room, element.elementType == .staticText, (43...49).contains(size.width),
                abs(size.width - size.height) < 1
            {
                found[room] = AvatarLetter(text: element.label, frame: element.frame)
            }
            for child in element.children { look(child, in: room) }
        }
        look(snapshot, in: nil)
        return found
    }
}

/// What the mock server draws for the rooms of its scenes.
struct ServerAvatars {
    let server: Mock.Server
    /// The people whose avatar is no letter.
    var looks: [String: Mock.Look] = ["leo": .png, "sam": .notFound]

    /// By the length of the name.
    private static let colours: [Pixels.Colour] = [
        [0x15, 0x8D, 0x65], [0x7F, 0x1B, 0x9F], [0xB6, 0x8D, 0x00], [0xE2, 0x6D, 0x0E], [0x10, 0x52, 0x9E],
        [0x6C, 0x72, 0x7A],
    ]
    private static let direct = "room.demo-dm-"

    /// Whether the line `id` of the scene `rooms` shows it. Of another scene only that it was asked for.
    func shows(_ id: String, _ letter: AvatarLetter?, asked: Set<String>, pixels: Pixels) -> Bool {
        let rid = String(id.dropFirst("room.".count))
        let user = id.hasPrefix(Self.direct) ? String(id.dropFirst(Self.direct.count)) : nil
        let isGroup = user?.contains("-") == true && user?.hasPrefix("person-") == false
        let isAsked = asked.contains(user.flatMap { isGroup ? nil : "/avatar/\($0)" } ?? "/avatar/room/\(rid)")
        guard isAsked else { return false }
        guard let row = SceneRow.sections.lazy.flatMap(\.rows).first(where: { $0.id == rid }) else { return true }
        let look = user.flatMap { looks[$0] } ?? .letter
        if look == .png { return letter == nil }
        guard let letter else { return false }
        // A discussion has the avatar of its room, a group the letter of its user names.
        let name =
            rid == "demo-thread-panel" ? "engineering" : isGroup ? "leo, priya" : user ?? row.name
        let ground = pixels.at(CGPoint(x: letter.frame.minX + 22, y: letter.frame.minY + 4))
        let wanted = Self.colours[name.utf16.count % Self.colours.count]
        let isServers = zip(ground, wanted).allSatisfy { abs(Int($0) - Int($1)) < 24 }
        return letter.text == name.prefix(1).uppercased() && isServers == (look == .letter)
    }
}

/// What "Room list display" can be set to, and what the scene `rooms` looks like then.
struct Display {
    enum Order { case newest, oldest, alphabetical }

    var groupsByType = true
    var unreadFirst = false
    var order = Order.newest

    /// Of every line, from the top.
    var ids: [String] {
        let rooms = SceneRow.sections.flatMap { section in section.rows.map { (section: section.id, row: $0) } }
        let placed = rooms.map { room in
            if unreadFirst, room.row.unread > 0 || room.row.mention != nil { return (section: "unread", row: room.row) }
            if !groupsByType, room.section != "favorites" { return (section: "conversations", row: room.row) }
            return room
        }
        let sections = ["unread"] + SceneRow.sections.map(\.id) + ["conversations"]
        return sections.flatMap { section in
            let rows = placed.filter { $0.section == section }.map(\.row).sorted(by: isBefore)
            return rows.isEmpty ? [] : ["section.\(section)"] + rows.map { "room.\($0.id)" }
        }
    }

    private func isBefore(_ one: SceneRow, _ other: SceneRow) -> Bool {
        let byName = one.name.lowercased() < other.name.lowercased()
        // The times are written so that their letters have their order.
        guard order != .alphabetical, one.at != other.at else { return byName }
        return order == .newest ? one.at > other.at : one.at < other.at
    }
}
